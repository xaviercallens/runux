// SPDX-License-Identifier: GPL-2.0-only
// Step G4b (docs/G4_OFFLOAD.md): one INT8 matrix product split by rows over
// CPU 0 and the application processors, to compare offloading to the host
// with local compute that uses every CPU of the guest.
//
// The H5b slot (`smp_job`) passes only numbers. A product needs its inputs,
// so each AP gets a second, separate slot holding the addresses of a block of
// rows: `a` rows `r0..r1`, all of `b`, and `c` rows `r0..r1`. The ownership
// rule is the slot protocol of `kcore::job::step`: from `POSTED` until CPU 0
// takes the slot back from `DONE`, the AP may read `a` and `b` and is the only
// writer of its rows of `c`, and CPU 0 does not write any of the three nor
// free them. Every AP block is disjoint from CPU 0's block and from the
// others. A job the AP has not started can be withdrawn (`POSTED -> EMPTY`);
// once it is `RUNNING`, CPU 0 waits for `DONE` with no time limit, because the
// AP is still writing into `c`. The buffers are identity-mapped frames (the
// first GiB is identity-mapped in the kernel page tables, which the APs use).
// The job is `kcore::int8::matmul_i8`, the code the guest's local benchmark
// runs, built here for the kernel target (no SSE).
use crate::{cpu, frames, smp};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::{AcqRel, Acquire, Relaxed}};
use kcore::job::{self, Side, DONE, EMPTY, POSTED, RUNNING};
use smp::MAX_CPUS;

struct RowSlot {
    state: AtomicU8,
    a: AtomicUsize,
    b: AtomicUsize,
    c: AtomicUsize,
    rows: AtomicUsize,
    k: AtomicUsize,
    n: AtomicUsize,
    ok: AtomicBool,
    cycles: AtomicU64,
}

impl RowSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            a: AtomicUsize::new(0),
            b: AtomicUsize::new(0),
            c: AtomicUsize::new(0),
            rows: AtomicUsize::new(0),
            k: AtomicUsize::new(0),
            n: AtomicUsize::new(0),
            ok: AtomicBool::new(false),
            cycles: AtomicU64::new(0),
        }
    }

    fn advance(&self, side: Side, from: u8, to: u8) -> bool {
        job::step(side, from, to) && self.state.compare_exchange(from, to, AcqRel, Acquire).is_ok()
    }
}

static SLOTS: [RowSlot; MAX_CPUS] = [const { RowSlot::new() }; MAX_CPUS];

/// Mailbox job: the block of rows posted in this AP's slot, if any.
fn run(index: usize) {
    let slot = &SLOTS[index];
    if !slot.advance(Side::Ap, POSTED, RUNNING) {
        return;
    }
    let (rows, k, n) = (slot.rows.load(Relaxed), slot.k.load(Relaxed), slot.n.load(Relaxed));
    // SAFETY: CPU 0 wrote these addresses and lengths before publishing
    // POSTED (Release in `advance`, Acquire above). By the protocol in the
    // file comment, `a` and `b` stay valid and unwritten, and this AP is the
    // only one accessing `c[..rows * n]`, until it publishes DONE.
    let (a, b, c) = unsafe {
        (
            core::slice::from_raw_parts(slot.a.load(Relaxed) as *const i8, rows * k),
            core::slice::from_raw_parts(slot.b.load(Relaxed) as *const i8, n * k),
            core::slice::from_raw_parts_mut(slot.c.load(Relaxed) as *mut i32, rows * n),
        )
    };
    let start = cpu::rdtsc();
    let ok = kcore::int8::matmul_i8(a, b, c, rows, k, n);
    slot.cycles.store(cpu::rdtsc().wrapping_sub(start), Relaxed);
    slot.ok.store(ok, Relaxed);
    slot.advance(Side::Ap, RUNNING, DONE);
}

/// `c = a * b^T` (`a` is `m x k`, `b` is `n x k`, `c` is `m x n`), rows split
/// into `cpus` contiguous blocks: block 0 on CPU 0, block `i` posted to AP
/// `i`. A block that cannot be posted, or that its AP has not started when
/// CPU 0 is done with its own, is computed by CPU 0. Returns false if a shape
/// is refused (as `matmul_i8`). Every slot is empty again on return.
pub fn matmul(a: &[i8], b: &[i8], c: &mut [i32], m: usize, k: usize, n: usize, cpus: usize) -> bool {
    if a.len() < m * k || b.len() < n * k || c.len() < m * n {
        return false;
    }
    let cpus = cpus.clamp(1, smp::online().min(MAX_CPUS)).min(m.max(1));
    let per = m.div_ceil(cpus.max(1)).max(1);
    let bounds = |i: usize| ((i * per).min(m), ((i + 1) * per).min(m));
    // Every block of `c` is reached through this one pointer, so the APs'
    // blocks and CPU 0's are disjoint views of the same borrow.
    let cp = c.as_mut_ptr();
    // SAFETY (both uses): rows `r0..r1` lie within `c` (`r1 <= m`,
    // `c.len() >= m * n`), and no other view of these rows is live: the other
    // blocks are disjoint, and an AP's block is touched here only after the AP
    // has finished (DONE) or never started (withdrawn from POSTED).
    let block = |r0: usize, r1: usize| unsafe { core::slice::from_raw_parts_mut(cp.add(r0 * n), (r1 - r0) * n) };
    let mut posted = [false; MAX_CPUS];
    for (i, flag) in posted.iter_mut().enumerate().take(cpus).skip(1) {
        let (r0, r1) = bounds(i);
        let slot = &SLOTS[i];
        if r0 == r1 || slot.state.load(Acquire) != EMPTY {
            continue;
        }
        slot.a.store(a[r0 * k..].as_ptr() as usize, Relaxed);
        slot.b.store(b.as_ptr() as usize, Relaxed);
        // SAFETY: `r0 < m`, so the offset stays inside `c`.
        slot.c.store(unsafe { cp.add(r0 * n) } as usize, Relaxed);
        slot.rows.store(r1 - r0, Relaxed);
        slot.k.store(k, Relaxed);
        slot.n.store(n, Relaxed);
        if !slot.advance(Side::Boot, EMPTY, POSTED) {
            continue;
        }
        if smp::post(i, run).is_some() || !slot.advance(Side::Boot, POSTED, EMPTY) {
            // Posted, or not delivered but already taken by the AP.
            *flag = true;
        }
    }
    let (r0, r1) = bounds(0);
    let mut ok = kcore::int8::matmul_i8(&a[r0 * k..r1 * k], b, block(r0, r1), r1 - r0, k, n);
    for (i, &was_posted) in posted.iter().enumerate().take(cpus).skip(1) {
        let (r0, r1) = bounds(i);
        if r0 == r1 {
            continue;
        }
        let slot = &SLOTS[i];
        // Take back a job the AP has not started, and do it here.
        if !was_posted || slot.advance(Side::Boot, POSTED, EMPTY) {
            ok &= kcore::int8::matmul_i8(&a[r0 * k..r1 * k], b, block(r0, r1), r1 - r0, k, n);
            continue;
        }
        // RUNNING or DONE: the AP writes into `c`; wait, however long.
        while slot.state.load(Acquire) != DONE {
            core::hint::spin_loop();
        }
        ok &= slot.ok.load(Relaxed);
        slot.advance(Side::Boot, DONE, EMPTY);
    }
    ok
}

fn micros(cycles: u64) -> u64 {
    cycles.saturating_mul(10_000) / smp::tsc_per_10ms().max(1)
}

const MAX_TRIALS: usize = 15;
const MAX_DIM: usize = 512;

/// Identity-mapped, physically contiguous frames, freed on drop.
struct Frames {
    addr: u64,
    count: usize,
}

impl Frames {
    fn new(bytes: usize) -> Option<Frames> {
        let count = bytes.div_ceil(4096);
        frames::alloc_contiguous(count).map(|addr| Frames { addr, count })
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        for i in 0..self.count {
            frames::free(self.addr + 4096 * i as u64);
        }
    }
}

/// `multiboot2 <kernel> g4local=D:D:...`: for each square shape `D x D x D`
/// (`D <= 512`), inputs drawn by `kcore::job::fill` from a fixed seed and the
/// shape, `trials` alternated timings of the product on CPU 0 alone and on
/// every online CPU (which goes first alternates too). Every result must equal
/// the first one-CPU result bit for bit; its digest (`kcore::job::digest`) is
/// printed, and the host recomputes it (`offload-guest --job-digests`).
/// Lines start with `[tag]`: `G4B` for the boot mode, `SMP` for the small
/// shapes the C47 boot test runs (tests_smp.rs).
pub fn bench(dims: &str, trials: usize, tag: &str) -> bool {
    let trials = trials.clamp(1, MAX_TRIALS);
    let cpus = smp::online();
    let (Some(fa), Some(fb), Some(fc), Some(fr)) = (
        Frames::new(MAX_DIM * MAX_DIM),
        Frames::new(MAX_DIM * MAX_DIM),
        Frames::new(4 * MAX_DIM * MAX_DIM),
        Frames::new(4 * MAX_DIM * MAX_DIM),
    ) else {
        kprintln!("[{}] local: no contiguous frames for the buffers", tag);
        return false;
    };
    // SAFETY: each buffer is a run of frames just allocated for it alone,
    // identity-mapped (below 1 GiB), aligned to 4 KiB, freed only when its
    // `Frames` is dropped at the end of this function.
    let (a, b, c, want) = unsafe {
        (
            core::slice::from_raw_parts_mut(fa.addr as *mut i8, MAX_DIM * MAX_DIM),
            core::slice::from_raw_parts_mut(fb.addr as *mut i8, MAX_DIM * MAX_DIM),
            core::slice::from_raw_parts_mut(fc.addr as *mut i32, MAX_DIM * MAX_DIM),
            core::slice::from_raw_parts_mut(fr.addr as *mut i32, MAX_DIM * MAX_DIM),
        )
    };
    let mut all_ok = true;
    for word in dims.split(':') {
        let d: usize = match word.parse() {
            Ok(d) if (1..=MAX_DIM).contains(&d) => d,
            _ => {
                kprintln!("[{}] local: bad dimension {}", tag, word);
                return false;
            }
        };
        let (a, b) = (&mut a[..d * d], &mut b[..d * d]);
        let (c, want) = (&mut c[..d * d], &mut want[..d * d]);
        let seed = 0x6A4B_0000 + d as u64;
        job::fill(seed, a);
        job::fill(seed ^ 0xB5AD_4ECE_DA1C_E2A9, b);
        let mut equal = matmul(a, b, want, d, d, d, 1);
        let mut one = [0u64; MAX_TRIALS];
        let mut all = [0u64; MAX_TRIALS];
        for t in 0..trials {
            for variant in [t % 2, 1 - t % 2] {
                c.fill(0);
                let start = cpu::rdtsc();
                let ok = matmul(a, b, c, d, d, d, if variant == 0 { 1 } else { cpus });
                let took = cpu::rdtsc().wrapping_sub(start);
                if variant == 0 {
                    one[t] = took;
                } else {
                    all[t] = took;
                }
                equal &= ok && c == want;
            }
        }
        let spread = |v: &mut [u64]| {
            v.sort_unstable();
            (micros(v[v.len() / 2]), micros(v[0]), micros(v[v.len() - 1]))
        };
        let (o_med, o_lo, o_hi) = spread(&mut one[..trials]);
        let (p_med, p_lo, p_hi) = spread(&mut all[..trials]);
        kprintln!(
            "[{}] local shape={}x{}x{} cpus={} trials={} one_cpu_us med={} lo={} hi={} all_cpus_us med={} lo={} hi={} speedup_x1000={} digest={:#018x} equal={}",
            tag,
            d,
            d,
            d,
            cpus,
            trials,
            o_med,
            o_lo,
            o_hi,
            p_med,
            p_lo,
            p_hi,
            o_med.saturating_mul(1000) / p_med.max(1),
            job::digest(want),
            equal
        );
        all_ok &= equal;
    }
    all_ok
}
