// Descriptor duplication, dup(2), dup2(2), dup3(2) and fcntl(2), and the
// readiness of descriptors, poll(2), written from the Linux man pages.
//
// A duplicate is a second descriptor for the same open-file description: it
// takes a reference with `Files::retain`, so the offset (kept in the `RamFs`
// handle) and the status flags (`Io::status`) are shared, while the
// close-on-exec flag belongs to each descriptor. `fork`,
// `execve`, `close` and process exit already handle every descriptor on its
// own, so they need nothing more for duplicates.
use super::{block, drop_file, io, lookup, monotonic, proc, space, syslog, Kind, Sys, RESTART};
use super::{O_ACCMODE, O_APPEND, O_CLOEXEC, O_NONBLOCK};
use kcore::linux::{errno, Fd, MAX_FDS};

const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_DUPFD_CLOEXEC: u64 = 1030;
const FD_CLOEXEC: u64 = 1;

/// Descriptors and commands are `unsigned int` in the Linux system calls.
fn uint(v: u64) -> u64 {
    v & 0xFFFF_FFFF
}

/// A new reference to the description behind `fd`.
fn share(pid: usize, fd: u64) -> Result<usize, u64> {
    let (file, _) = lookup(pid, fd)?;
    io(|io| io.files.retain(file));
    Ok(file)
}

/// The lowest free descriptor at or above `min`; EMFILE when there is none.
fn dup_from(pid: usize, fd: u64, min: u64, cloexec: bool) -> Sys {
    let file = share(pid, fd)?;
    match proc(pid, |p| p.fds.insert_from(min, Fd { file, cloexec })) {
        Some(new) => Ok(new as u64),
        None => {
            drop_file(file);
            Err(errno::EMFILE)
        }
    }
}

/// Make `new` a duplicate of `old`, closing what `new` held without a report.
fn dup_to(pid: usize, old: u64, new: u64, cloexec: bool) -> Sys {
    if new >= MAX_FDS as u64 {
        return Err(errno::EBADF);
    }
    let file = share(pid, old)?;
    if let Some(closed) = proc(pid, |p| p.fds.insert_at(new, Fd { file, cloexec })) {
        drop_file(closed.file);
    }
    Ok(new)
}

pub(super) fn dup(pid: usize, fd: u64) -> Sys {
    dup_from(pid, uint(fd), 0, false)
}

pub(super) fn dup2(pid: usize, old: u64, new: u64) -> Sys {
    let (old, new) = (uint(old), uint(new));
    if old == new {
        // Nothing changes, not even close-on-exec; only the check remains.
        return lookup(pid, old).map(|_| new);
    }
    dup_to(pid, old, new, false)
}

pub(super) fn dup3(pid: usize, old: u64, new: u64, flags: u64) -> Sys {
    let (old, new) = (uint(old), uint(new));
    if flags & !O_CLOEXEC != 0 || old == new {
        return Err(errno::EINVAL);
    }
    dup_to(pid, old, new, flags & O_CLOEXEC != 0)
}

pub(super) fn fcntl(pid: usize, fd: u64, cmd: u64, arg: u64) -> Sys {
    let fd = uint(fd);
    let (file, _) = lookup(pid, fd)?;
    match uint(cmd) {
        // The lower bound is an `int`: a negative one is out of range.
        cmd @ (F_DUPFD | F_DUPFD_CLOEXEC) => {
            let min = uint(arg);
            if min >= MAX_FDS as u64 {
                return Err(errno::EINVAL);
            }
            dup_from(pid, fd, min, cmd == F_DUPFD_CLOEXEC)
        }
        F_GETFD => Ok(proc(pid, |p| p.fds.get(fd)).map_or(0, |e| u64::from(e.cloexec))),
        F_SETFD => {
            proc(pid, |p| p.fds.set_cloexec(fd, arg & FD_CLOEXEC != 0));
            Ok(0)
        }
        F_GETFL => Ok(io(|io| io.status[file])),
        // The access mode and the creation flags cannot change; other flags
        // RunuX does not implement are ignored, as Linux ignores unknown ones.
        F_SETFL => {
            const SETTABLE: u64 = O_APPEND | O_NONBLOCK;
            io(|io| io.status[file] = io.status[file] & O_ACCMODE | arg & SETTABLE);
            // `/dev/kmsg` reads O_NONBLOCK from its own copy of the flags.
            syslog::set_kmsg_status(file, arg, SETTABLE);
            Ok(0)
        }
        _ => Err(errno::EINVAL),
    }
}

const POLLIN: u16 = 1;
const POLLPRI: u16 = 2;
const POLLOUT: u16 = 4;
const POLLERR: u16 = 8;
const POLLHUP: u16 = 0x10;
const POLLNVAL: u16 = 0x20;

/// The events `kind` has now, or None when RunuX cannot tell without
/// consuming data (the UDP socket). Files and devices are always ready; the
/// console reads end of file at once, so it is ready too.
fn events(kind: Kind) -> Option<u16> {
    Some(match kind {
        Kind::File { .. } | Kind::Null | Kind::Zero | Kind::Random | Kind::Console => POLLIN | POLLOUT,
        Kind::PipeRead(p) => io(|io| {
            let data = if io.pipes[p].is_empty() { 0 } else { POLLIN };
            let hup = if io.files.any(|k| k == Kind::PipeWrite(p)) { 0 } else { POLLHUP };
            data | hup
        }),
        Kind::PipeWrite(p) => io(|io| {
            let room = if io.pipes[p].space() > 0 { POLLOUT } else { 0 };
            let err = if io.files.any(|k| k == Kind::PipeRead(p)) { 0 } else { POLLERR };
            room | err
        }),
        // As Linux devkmsg_poll: readable when a record waits, and an error
        // when the reader has been overtaken.
        Kind::Kmsg { next, .. } => match syslog::kmsg_ready(next)? {
            (_, true) => POLLIN | POLLERR | POLLPRI,
            (true, false) => POLLIN,
            (false, false) => 0,
        },
        Kind::Udp => return None,
    })
}

/// `poll`: fill in `revents` and count the descriptors that have any. With
/// no event, a zero timeout returns at once, a negative one waits, and a
/// positive one waits that many milliseconds. A set with the UDP socket never
/// waits, since its input cannot be seen in advance. A signal handler that
/// runs while it waits ends it with EINTR: as in Linux (signal(7)), poll is
/// never restarted, even with SA_RESTART.
pub(super) fn poll(pid: usize, fds: u64, count: u64, timeout: u64) -> Sys {
    if count > MAX_FDS as u64 {
        return Err(errno::EINVAL);
    }
    let timeout = i64::from(timeout as i32);
    let now = || {
        let (s, ns) = monotonic();
        s * 1000 + ns / 1_000_000
    };
    let deadline = now() + timeout.max(0) as u64;
    loop {
        let mut ready = 0;
        let mut known = true;
        for i in 0..count {
            let at = fds.checked_add(i * 8).ok_or(errno::EFAULT)?;
            let mut raw = [0u8; 8];
            space(pid).copy_from_user(at, 8, &mut raw).ok_or(errno::EFAULT)?;
            let fd = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            let wanted = u16::from_le_bytes([raw[4], raw[5]]);
            // A negative descriptor is skipped; a closed one is POLLNVAL.
            let revents = if fd < 0 {
                0
            } else {
                match lookup(pid, fd as u64) {
                    Err(_) => POLLNVAL,
                    Ok((_, kind)) => {
                        let has = events(kind);
                        known &= has.is_some();
                        has.unwrap_or(0) & (wanted | POLLERR | POLLHUP)
                    }
                }
            };
            ready += u64::from(revents != 0);
            if !space(pid).copy_to_user(at + 6, &revents.to_le_bytes()) {
                return Err(errno::EFAULT);
            }
        }
        if ready > 0 || timeout == 0 || !known || (timeout > 0 && now() >= deadline) {
            return Ok(ready);
        }
        block(pid).map_err(|e| if e == RESTART { errno::EINTR } else { e })?;
    }
}
