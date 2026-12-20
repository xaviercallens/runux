// SPDX-License-Identifier: GPL-2.0-only
// `syslog(2)` and `/dev/kmsg` over the kernel log. Behaviour follows Linux
// kernel/printk/printk.c; the formats are in `kcore::klog`. Every process is
// root, so nothing is refused for lack of privilege. The actions that set the
// console level (6, 7, 8) are not provided.

use super::{block, io, space, Kind, Sys, CHUNK, TSC_PER_SECOND};
use crate::serial::{self, Klog, KLOG_RECORDS};
use crate::sync::Global;
use crate::uspace::AddressSpace;
use crate::cpu::{self, irq_restore, irq_save};
use core::sync::atomic::{AtomicU64, Ordering};
use kcore::klog::{self, Record, Syslog, KMSG_MAX, SYSLOG_MAX};
use kcore::linux::errno;

const O_NONBLOCK: u64 = 0o4000;

/// The clock reading that record times count from.
static BOOT_TSC: AtomicU64 = AtomicU64::new(0);
/// Used only by system calls, so as `TABLE`: CPU 0 with interrupts masked.
static STATE: Global<Syslog> = Global::new(Syslog::new());

pub fn start_clock() {
    BOOT_TSC.store(cpu::rdtsc(), Ordering::Relaxed);
}

/// Microseconds since `start_clock`, once `linux::init` has calibrated.
fn micros(stamp: u64) -> u64 {
    let ticks = stamp.saturating_sub(BOOT_TSC.load(Ordering::Relaxed));
    let hz = TSC_PER_SECOND.load(Ordering::Relaxed).max(1);
    (u128::from(ticks) * 1_000_000 / u128::from(hz)) as u64
}

fn with<R>(f: impl FnOnce(&mut Syslog, &mut Klog) -> R) -> Result<R, u64> {
    let flags = irq_save();
    // SAFETY: interrupts are masked on the only CPU that runs processes, and
    // `f` neither yields nor calls `with`.
    let r = serial::with_klog(|log| f(unsafe { &mut *STATE.as_ptr() }, log));
    irq_restore(flags);
    r.ok_or(errno::EAGAIN)
}

/// A copy of record `seq`, if it is still kept.
fn record(seq: u64) -> Result<Option<Record>, u64> {
    with(|_, log| log.get(seq).copied())
}

pub fn syslog(pid: usize, action: u64, ptr: u64, len: u64) -> Sys {
    // The action and the length are C `int`s.
    let len = len as i32;
    match action as i32 {
        // Close and open do nothing.
        0 | 1 => Ok(0),
        2..=4 => {
            if ptr == 0 || len < 0 {
                return Err(errno::EINVAL);
            }
            let len = len as u64;
            if len == 0 {
                return Ok(0);
            }
            if !space(pid).check(ptr, len, true) {
                return Err(errno::EFAULT);
            }
            match action as i32 {
                2 => consume(pid, ptr, len),
                action => read_all(pid, ptr, len, action == 4),
            }
        }
        5 => with(|s, log| s.clear_seq = log.next_seq()).map(|()| 0),
        9 => with(|s, log| s.unread(log, micros) as u64),
        10 => Ok((KLOG_RECORDS * SYSLOG_MAX) as u64),
        _ => Err(errno::EINVAL),
    }
}

/// Action 2: unread text, waiting until there is some.
fn consume(pid: usize, ptr: u64, len: u64) -> Sys {
    let space = space(pid);
    let mut buf = [0; CHUNK];
    let mut done = 0;
    while done < len {
        let want = (len - done).min(CHUNK as u64) as usize;
        let n = with(|s, log| s.read(log, micros, &mut buf[..want]))?;
        if n == 0 {
            if done > 0 {
                break;
            }
            block(pid)?;
            continue;
        }
        if !space.copy_to_user(ptr + done, &buf[..n]) {
            return Err(errno::EFAULT);
        }
        done += n as u64;
    }
    Ok(done)
}

/// Actions 3 and 4: the latest records that fit, without consuming them.
fn read_all(pid: usize, ptr: u64, len: u64, clear: bool) -> Sys {
    let (start, end) = with(|s, log| (s.read_all_start(log, micros, len as usize), log.next_seq()))?;
    let space = space(pid);
    let mut done = 0;
    for seq in start..end {
        // Overwritten since `start` was chosen: skip it.
        let Some(r) = record(seq)? else { continue };
        let mut line = [0; SYSLOG_MAX];
        let n = klog::format_syslog(&r, micros(r.stamp), &mut line);
        if !space.copy_to_user(ptr + done, &line[..n]) {
            return Err(errno::EFAULT);
        }
        done += n as u64;
    }
    if clear {
        with(|s, _| s.clear_seq = end)?;
    }
    Ok(done)
}

// ---- /dev/kmsg ----------------------------------------------------------

pub(super) fn open_kmsg(flags: u64) -> Kind {
    let next = with(|_, log| log.first_seq()).unwrap_or(0);
    Kind::Kmsg { next, flags }
}

fn move_to(file: usize, next: u64, flags: u64) {
    io(|io| io.files.set(file, Kind::Kmsg { next, flags }));
}

/// `poll` on `/dev/kmsg` positioned at `next`: whether a record waits there,
/// and whether `next` has been overwritten (the next read is EPIPE). None if
/// the log could not be looked at.
pub(super) fn kmsg_ready(next: u64) -> Option<(bool, bool)> {
    with(|_, log| (log.get(next).is_some(), next < log.first_seq())).ok()
}

/// `fcntl(F_SETFL)`: the bits of `mask` take their value in `status`; the
/// read position stays.
pub(super) fn set_kmsg_status(file: usize, status: u64, mask: u64) {
    io(|io| {
        if let Some(Kind::Kmsg { next, flags }) = io.files.get(file) {
            io.files.set(file, Kind::Kmsg { next, flags: flags & !mask | status & mask });
        }
    });
}

/// One whole record per call.
pub(super) fn read_kmsg(pid: usize, file: usize, ptr: u64, len: u64) -> Sys {
    loop {
        // Read again each time: a fork shares this position.
        let Some(Kind::Kmsg { next, flags }) = io(|io| io.files.get(file)) else {
            return Err(errno::EBADF);
        };
        let (first, record) = with(|_, log| (log.first_seq(), log.get(next).copied()))?;
        if next < first {
            move_to(file, first, flags);
            return Err(errno::EPIPE);
        }
        let Some(r) = record else {
            if flags & O_NONBLOCK != 0 {
                return Err(errno::EAGAIN);
            }
            block(pid)?;
            continue;
        };
        let mut line = [0; KMSG_MAX];
        let n = klog::format_kmsg(next, &r, micros(r.stamp), &mut line);
        if len < n as u64 {
            return Err(errno::EINVAL);
        }
        if !space(pid).copy_to_user(ptr, &line[..n]) {
            return Err(errno::EFAULT);
        }
        move_to(file, next + 1, flags);
        return Ok(n as u64);
    }
}

/// A program's message; `write` has checked the access mode and the range.
pub(super) fn write_kmsg(space: &AddressSpace, ptr: u64, len: u64) -> Sys {
    if len > CHUNK as u64 {
        return Err(errno::EINVAL);
    }
    let mut buf = [0; CHUNK];
    let n = space.copy_from_user(ptr, len, &mut buf).ok_or(errno::EFAULT)?;
    let (prio, text) = klog::parse_prefix(&buf[..n]);
    with(|_, log| log.push(prio, cpu::rdtsc(), text))?;
    Ok(len)
}

/// `SEEK_SET` to the oldest record, `SEEK_DATA` to the last clear, `SEEK_END`
/// past the newest; only with offset 0.
pub(super) fn seek_kmsg(file: usize, flags: u64, offset: u64, whence: u64) -> Sys {
    if offset != 0 {
        return Err(errno::ESPIPE);
    }
    let next = with(|s, log| match whence {
        0 => Some(log.first_seq()),
        2 => Some(log.next_seq()),
        3 => Some(s.clear_seq.max(log.first_seq())),
        _ => None,
    })?
    .ok_or(errno::EINVAL)?;
    move_to(file, next, flags);
    Ok(0)
}
