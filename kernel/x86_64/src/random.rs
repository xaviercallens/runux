// SPDX-License-Identifier: GPL-2.0-only
// Kernel randomness: seeds the `kcore::random` ChaCha20 generator from RDSEED
// and RDRAND when CPUID reports them, and serves getrandom(2), /dev/random and
// /dev/urandom from it. Seeding and the RDRAND checks follow Linux
// drivers/char/random.c and arch/x86/{include/asm/archrandom.h,
// kernel/cpu/rdrand.c} (GPL-2.0). Written for RunuX: the rust-linux-mini-kernel
// driver (crates/driver_char_random, commit 2813b68) is an empty stub.
//
// Without hardware entropy the generator stays unseeded and every request is
// refused with EAGAIN; no clock or counter is ever used as a seed.
use crate::cpu::{self, irq_restore, irq_save};
use crate::sync::Global;
use crate::uspace::AddressSpace;
use core::arch::asm;
use core::sync::atomic::{AtomicU8, Ordering};
use kcore::linux::errno;
use kcore::random::{self as rng, Crng, MAX_RW_COUNT};

/// Retries per word, as Linux `RDRAND_RETRY_LOOPS`.
const RETRIES: usize = 10;
const CHUNK: usize = 512;

static CRNG: Global<Crng> = Global::new(Crng::new());
/// Bit 0: RDRAND usable, bit 1: RDSEED usable, bit 7: `init` ran.
static SOURCES: AtomicU8 = AtomicU8::new(0);
const RDRAND: u8 = 1;
const RDSEED: u8 = 2;
const INIT: u8 = 0x80;

/// What CPUID reports: (RDRAND, RDSEED).
pub fn cpuid_sources() -> (bool, bool) {
    let rdrand = cpu::cpuid(1)[2] & (1 << 30) != 0;
    let rdseed = cpu::cpuid(0)[0] >= 7 && cpu::cpuid(7)[1] & (1 << 18) != 0;
    (rdrand, rdseed)
}

fn rdrand_once() -> Option<u64> {
    let (v, ok): (u64, u8);
    // SAFETY: only called when CPUID reports RDRAND; no memory effects.
    unsafe { asm!("rdrand {v}", "setc {ok}", v = out(reg) v, ok = out(reg_byte) ok, options(nomem, nostack)) };
    (ok != 0).then_some(v)
}

fn rdseed_once() -> Option<u64> {
    let (v, ok): (u64, u8);
    // SAFETY: only called when CPUID reports RDSEED; no memory effects.
    unsafe { asm!("rdseed {v}", "setc {ok}", v = out(reg) v, ok = out(reg_byte) ok, options(nomem, nostack)) };
    (ok != 0).then_some(v)
}

fn retry(f: fn() -> Option<u64>) -> Option<u64> {
    (0..RETRIES).find_map(|_| {
        let v = f();
        if v.is_none() {
            core::hint::spin_loop();
        }
        v
    })
}

/// A source is used only if eight words arrive and they change enough.
fn sane(f: fn() -> Option<u64>) -> bool {
    let mut s = [0u64; 8];
    for w in s.iter_mut() {
        match retry(f) {
            Some(v) => *w = v,
            None => return false,
        }
    }
    rng::samples_plausible(&s)
}

/// Words from the usable sources, RDSEED first; None if neither delivers.
fn hardware_words(sources: u8, out: &mut [u64]) -> bool {
    for w in out.iter_mut() {
        let seed = if sources & RDSEED != 0 { retry(rdseed_once) } else { None };
        let rand = if sources & RDRAND != 0 { retry(rdrand_once) } else { None };
        *w = match (seed, rand) {
            (Some(a), Some(b)) => a ^ b.rotate_left(32),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return false,
        };
    }
    true
}

fn with<R>(f: impl FnOnce(&mut Crng) -> R) -> R {
    let flags = irq_save();
    // SAFETY: interrupts are masked and `f` does not call `with`.
    let r = f(unsafe { &mut *CRNG.as_ptr() });
    irq_restore(flags);
    r
}

/// Probe the hardware and seed the generator. Logs what happened.
pub fn init() {
    if SOURCES.load(Ordering::Relaxed) & INIT != 0 {
        return;
    }
    let (has_rdrand, has_rdseed) = cpuid_sources();
    let mut sources = 0;
    if has_rdrand && sane(rdrand_once) {
        sources |= RDRAND;
    }
    if has_rdseed && sane(rdseed_once) {
        sources |= RDSEED;
    }
    // 512 bits for a 256-bit key, so a weak half does not decide it.
    let mut words = [0u64; 8];
    let seeded = sources != 0 && hardware_words(sources, &mut words);
    if seeded {
        let mut bytes = [0u8; 64];
        for (i, w) in words.iter().enumerate() {
            bytes[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
        }
        with(|c| c.mix(&bytes, true));
        bytes.fill(0);
        words.fill(0);
    }
    SOURCES.store(sources | INIT, Ordering::Relaxed);
    if seeded {
        kprintln!(
            "[RNG] ChaCha20 CRNG seeded from {}{}{}",
            if sources & RDSEED != 0 { "RDSEED" } else { "" },
            if sources == RDSEED | RDRAND { "+" } else { "" },
            if sources & RDRAND != 0 { "RDRAND" } else { "" }
        );
    } else {
        kprintln!(
            "[RNG] no usable hardware entropy (CPUID rdrand={} rdseed={}): getrandom and /dev/urandom refuse with EAGAIN",
            has_rdrand as u8,
            has_rdseed as u8
        );
    }
}

pub fn is_seeded() -> bool {
    with(|c| c.is_seeded())
}

/// The usable sources: (RDRAND, RDSEED).
pub fn sources() -> (bool, bool) {
    let s = SOURCES.load(Ordering::Relaxed);
    (s & RDRAND != 0, s & RDSEED != 0)
}

/// Kernel-internal bytes; false (and `out` untouched) when unseeded.
pub fn fill(out: &mut [u8]) -> bool {
    let mut stream = match take_stream() {
        Some(s) => s,
        None => return false,
    };
    stream.fill(out);
    true
}

fn take_stream() -> Option<rng::Stream> {
    let sources = SOURCES.load(Ordering::Relaxed);
    // Fresh hardware input on every request where RDRAND/RDSEED still works.
    let mut w = [0u64; 4];
    let fresh = sources & (RDRAND | RDSEED) != 0 && hardware_words(sources, &mut w);
    with(|c| {
        if fresh {
            let mut b = [0u8; 32];
            for (i, x) in w.iter().enumerate() {
                b[8 * i..8 * i + 8].copy_from_slice(&x.to_le_bytes());
            }
            c.mix(&b, false);
        }
        c.stream()
    })
}

/// Copy `len` generated bytes to user memory at `ptr`. `stop` runs after each
/// 4 KiB and ends a long request early (a pending signal), as Linux does.
pub fn to_user(space: AddressSpace, ptr: u64, len: u64, mut stop: impl FnMut() -> bool) -> Result<u64, u64> {
    let len = len.min(MAX_RW_COUNT);
    if len == 0 {
        return Ok(0);
    }
    let mut stream = take_stream().ok_or(errno::EAGAIN)?;
    let mut buf = [0u8; CHUNK];
    let mut done = 0u64;
    while done < len {
        let n = (len - done).min(CHUNK as u64) as usize;
        stream.fill(&mut buf[..n]);
        let ok = space.copy_to_user(ptr + done, &buf[..n]);
        buf.fill(0);
        if !ok {
            return if done > 0 { Ok(done) } else { Err(errno::EFAULT) };
        }
        done += n as u64;
        if done.is_multiple_of(4096) && done < len && stop() {
            break;
        }
    }
    Ok(done)
}

/// getrandom(2).
pub fn getrandom(space: AddressSpace, ptr: u64, len: u64, flags: u64, stop: impl FnMut() -> bool) -> Result<u64, u64> {
    rng::getrandom_check(flags, is_seeded())?;
    to_user(space, ptr, len, stop)
}

/// A write to /dev/random or /dev/urandom: mixed in, never credited.
pub fn mix_user(space: AddressSpace, ptr: u64, len: u64) -> Result<u64, u64> {
    let len = len.min(MAX_RW_COUNT);
    let mut buf = [0u8; CHUNK];
    let mut done = 0;
    while done < len {
        let want = (len - done).min(CHUNK as u64);
        space.copy_from_user(ptr + done, want, &mut buf).ok_or(errno::EFAULT)?;
        with(|c| c.mix(&buf[..want as usize], false));
        done += want;
    }
    Ok(done)
}
