// SPDX-License-Identifier: GPL-2.0-only
// Step H5b: CPU 0 hands a pure-compute job to an application processor through
// a per-CPU slot, and collects the result.
//
// The slot holds only atomics: the request (seed, rounds), the result and the
// state, whose protocol is `kcore::job::step` (host-tested). The AP is woken
// through the C47 mailbox (`smp::post`) with `run`, which reads its own slot.
// The job (`kcore::job::matmul_job`) builds its inputs on the AP's stack from
// the seed, so it allocates nothing and touches no other shared state. It runs
// like every mailbox job, with interrupts masked on the AP; the AP's timer
// interrupt stays pending until the job returns.
use crate::{cpu, smp};
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering::{AcqRel, Acquire, Relaxed}};
use kcore::job::{self, Side, CELLS, DONE, EMPTY, POSTED, RUNNING};
use smp::MAX_CPUS;

struct Slot {
    state: AtomicU8,
    seed: AtomicU64,
    rounds: AtomicU32,
    ok: AtomicBool,
    /// TSC cycles the AP spent in the job.
    cycles: AtomicU64,
    result: [AtomicI32; CELLS],
}

impl Slot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            seed: AtomicU64::new(0),
            rounds: AtomicU32::new(0),
            ok: AtomicBool::new(false),
            cycles: AtomicU64::new(0),
            result: [const { AtomicI32::new(0) }; CELLS],
        }
    }

    /// Take the step `from -> to` for `side`, if the protocol has it and the
    /// slot is still in `from`.
    fn advance(&self, side: Side, from: u8, to: u8) -> bool {
        job::step(side, from, to) && self.state.compare_exchange(from, to, AcqRel, Acquire).is_ok()
    }
}

static SLOTS: [Slot; MAX_CPUS] = [const { Slot::new() }; MAX_CPUS];

/// What CPU 0 collects from a slot.
pub struct Outcome {
    pub ok: bool,
    pub cycles: u64,
    pub result: [i32; CELLS],
}

/// Mailbox job: run the job posted in this AP's slot, if any.
fn run(index: usize) {
    let slot = &SLOTS[index];
    if !slot.advance(Side::Ap, POSTED, RUNNING) {
        return;
    }
    let (seed, rounds) = (slot.seed.load(Relaxed), slot.rounds.load(Relaxed));
    let mut c = [0i32; CELLS];
    let start = cpu::rdtsc();
    let ok = job::matmul_job(seed, rounds, &mut c);
    slot.cycles.store(cpu::rdtsc().wrapping_sub(start), Relaxed);
    slot.ok.store(ok, Relaxed);
    for (dst, v) in slot.result.iter().zip(c) {
        dst.store(v, Relaxed);
    }
    // AcqRel: the result is visible to whoever sees DONE (Acquire).
    slot.advance(Side::Ap, RUNNING, DONE);
}

/// Post `matmul_job(seed, rounds)` to the online AP `index`. False if the slot
/// is busy or the AP cannot be woken; the slot is then left empty.
pub fn post(index: usize, seed: u64, rounds: u32) -> bool {
    if index == 0 || index >= MAX_CPUS {
        return false;
    }
    let slot = &SLOTS[index];
    if slot.state.load(Acquire) != EMPTY {
        return false;
    }
    // Only CPU 0 posts, so the slot stays EMPTY while it writes the request.
    slot.seed.store(seed, Relaxed);
    slot.rounds.store(rounds, Relaxed);
    if !slot.advance(Side::Boot, EMPTY, POSTED) {
        return false;
    }
    if smp::post(index, run).is_some() {
        return true;
    }
    // Not delivered. Withdraw it, unless the AP took it in the meantime (the
    // mailbox may still hold `run`, and its timer wakes it); then it runs.
    !slot.advance(Side::Boot, POSTED, EMPTY)
}

/// Wait (at most about `ms` milliseconds) for the job in slot `index` and take
/// its result. On a timeout, a job the AP has not started is withdrawn.
pub fn collect(index: usize, ms: u64) -> Option<Outcome> {
    let slot = SLOTS.get(index)?;
    let limit = smp::tsc_per_10ms().max(1) * ms.div_ceil(10);
    let start = cpu::rdtsc();
    while slot.state.load(Acquire) != DONE {
        if cpu::rdtsc().wrapping_sub(start) > limit {
            slot.advance(Side::Boot, POSTED, EMPTY);
            return None;
        }
        core::hint::spin_loop();
    }
    let mut result = [0i32; CELLS];
    for (v, src) in result.iter_mut().zip(&slot.result) {
        *v = src.load(Relaxed);
    }
    let out = Outcome { ok: slot.ok.load(Relaxed), cycles: slot.cycles.load(Relaxed), result };
    slot.advance(Side::Boot, DONE, EMPTY).then_some(out)
}

/// The same job on CPU 0, for comparison.
fn local(seed: u64, rounds: u32) -> Option<[i32; CELLS]> {
    let mut c = [0i32; CELLS];
    job::matmul_job(seed, rounds, &mut c).then_some(c)
}

fn seed_of(index: usize) -> u64 {
    0x5EED_0000 + index as u64
}

/// Every AP runs a job at the same time; each result must equal, bit for bit,
/// the same job computed on CPU 0. A post past the last online CPU must fail
/// and leave its slot empty.
pub fn check(cpus: usize, rounds: u32) -> bool {
    let posted = (1..cpus).all(|i| post(i, seed_of(i), rounds));
    let mut ok = posted;
    for i in 1..cpus {
        let mine = local(seed_of(i), rounds);
        let theirs = collect(i, 5000);
        let equal = matches!((&mine, &theirs), (Some(m), Some(t)) if t.ok && *m == t.result);
        kprintln!(
            "[SMP] job cpu={} matmul_i8 dim={} rounds={} digest={:#018x} cycles={} equal={}",
            i,
            job::DIM,
            rounds,
            theirs.as_ref().map_or(0, |t| job::digest(&t.result)),
            theirs.as_ref().map_or(0, |t| t.cycles),
            equal
        );
        ok &= equal;
    }
    let refused = !post(MAX_CPUS, 1, rounds)
        && (cpus >= MAX_CPUS || !post(cpus, 1, rounds))
        && SLOTS.iter().all(|s| s.state.load(Acquire) == EMPTY);
    if !refused {
        kprintln!("[SMP] job: a post that cannot run was accepted or left a slot busy");
    }
    ok && refused
}

fn micros(cycles: u64) -> u64 {
    cycles.saturating_mul(10_000) / smp::tsc_per_10ms().max(1)
}

/// Median, lowest and highest of `v` (sorted in place).
fn spread(v: &mut [u64]) -> (u64, u64, u64) {
    v.sort_unstable();
    (v[v.len() / 2], v[0], v[v.len() - 1])
}

const MAX_TRIALS: usize = 31;

/// Two independent jobs, timed on CPU 0 by the TSC: both on CPU 0 one after
/// the other ("serial"), or one on CPU 0 while AP 1 runs the other
/// ("parallel"). The two variants alternate, and which goes first alternates
/// too. Every parallel result must equal the serial one bit for bit. Prints
/// medians and ranges in microseconds; false if a job failed or differed.
pub fn bench(trials: usize, rounds: u32) -> bool {
    let trials = trials.clamp(1, MAX_TRIALS);
    if smp::online() < 2 {
        kprintln!("[SMP] bench two_jobs: needs 2 CPUs, online={}", smp::online());
        return false;
    }
    let (a, b) = (seed_of(10), seed_of(11));
    let mut serial = [0u64; MAX_TRIALS];
    let mut parallel = [0u64; MAX_TRIALS];
    let mut same = true;
    for t in 0..trials {
        for variant in [t % 2, 1 - t % 2] {
            let start = cpu::rdtsc();
            if variant == 0 {
                let first = local(a, rounds);
                let second = local(b, rounds);
                serial[t] = cpu::rdtsc().wrapping_sub(start);
                same &= first.is_some() && second.is_some();
            } else {
                let posted = post(1, b, rounds);
                let first = local(a, rounds);
                let second = collect(1, 60_000);
                parallel[t] = cpu::rdtsc().wrapping_sub(start);
                let reference = local(b, rounds);
                same &= posted
                    && first.is_some()
                    && matches!((&second, &reference), (Some(s), Some(r)) if s.ok && s.result == *r);
            }
        }
    }
    let (s_med, s_lo, s_hi) = spread(&mut serial[..trials]);
    let (p_med, p_lo, p_hi) = spread(&mut parallel[..trials]);
    kprintln!(
        "[SMP] bench two_jobs rounds={} trials={} serial_us med={} lo={} hi={} parallel_us med={} lo={} hi={} speedup_x1000={} equal={}",
        rounds,
        trials,
        micros(s_med),
        micros(s_lo),
        micros(s_hi),
        micros(p_med),
        micros(p_lo),
        micros(p_hi),
        s_med.saturating_mul(1000) / p_med.max(1),
        same
    );
    same
}
