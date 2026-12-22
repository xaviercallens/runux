// C47: a second CPU runs Rust code, on its own stack, and the state it shares
// with CPU 0 stays consistent under concurrent use. Each AP also runs a pure
// compute job posted through its slot (`smp_job`, H5b) and returns the same
// result as CPU 0, bit for bit. Every CPU then allocates and frees frames
// at once, and the frame accounting must come out exact (H6a).
use crate::smp::{self, MAX_CPUS, STACKS};
use crate::smp_job;
use crate::smp_rows;
use crate::sync::{Global, SpinLock};
use crate::{acpi, cpu, frames, idt, serial};
use alloc::vec::Vec;
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};

const INCREMENTS: u64 = 100_000;
/// The lock must change owner at least this often: there, back and again.
const HANDOVERS: u64 = 2;
/// TSC cycles (a few seconds) after which a CPU stops waiting for the others.
const OVERLAP_LIMIT: u64 = 10_000_000_000;
const ALLOC_ROUNDS: u64 = 2_000;
const LINES: usize = 6;
/// Rounds of the compute jobs (H5b) checked here: enough to overlap on CPUs,
/// short enough for the coverage boot. `smpjob=ROUNDS` times longer ones.
const JOB_ROUNDS: u32 = 32;
const JOB_TRIALS: usize = 3;
/// G4b's row-split product (`smp_rows`), on shapes small enough for every
/// boot: one with as many rows as CPUs could split evenly, one ragged.
const ROWS_SHAPES: &str = "16:37";

static SEEN_ID: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(u64::MAX) }; MAX_CPUS];
static SEEN_RSP: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static READY: AtomicUsize = AtomicUsize::new(0);
static BAD: AtomicBool = AtomicBool::new(false);
static COUNTED: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static LOCK: SpinLock = SpinLock::new();
/// (counter, last CPU to increment it, number of hand-overs), under `LOCK`.
static SHARED: Global<(u64, usize, u64)> = Global::new((0, 0, 0));

fn stack_pointer() -> u64 {
    let rsp: u64;
    // SAFETY: only reads the stack pointer.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    rsp
}

fn identify(cpu: usize) {
    SEEN_ID[cpu].store(u64::from(smp::current_apic_id()), SeqCst);
    SEEN_RSP[cpu].store(stack_pointer(), SeqCst);
}

/// Start the next phase together, so that the CPUs really overlap.
fn barrier() {
    READY.fetch_add(1, SeqCst);
    while READY.load(SeqCst) < smp::online() {
        core::hint::spin_loop();
    }
}

/// Increment the shared counter at least `INCREMENTS` times, and go on until
/// the CPUs have really contended: virtual CPUs can share one host CPU, and
/// then one can finish a fixed amount of work before the other runs at all.
fn count(cpu: usize) {
    barrier();
    let start = cpu::rdtsc();
    let mut mine = 0;
    loop {
        let handovers = LOCK.with(|| {
            let p = SHARED.as_ptr();
            // SAFETY: `LOCK` is held. A plain load and store: without mutual
            // exclusion, increments would be lost.
            unsafe {
                let (value, last, handovers) = read_volatile(p);
                let handovers = handovers + u64::from(last != cpu);
                write_volatile(p, (value + 1, cpu, handovers));
                handovers
            }
        });
        mine += 1;
        if mine >= INCREMENTS
            && (handovers >= HANDOVERS || cpu::rdtsc().wrapping_sub(start) > OVERLAP_LIMIT)
        {
            break;
        }
    }
    COUNTED[cpu].store(mine, SeqCst);
}

/// Allocate frames and heap blocks, fill them with a value unique to this CPU
/// and round, and check that nobody else wrote there.
fn allocate(cpu: usize) {
    barrier();
    for round in 0..ALLOC_ROUNDS {
        let tag = (cpu as u64 + 1) << 32 | round;
        let mut held = [0u64; 4];
        for slot in &mut held {
            let Some(frame) = frames::alloc() else {
                BAD.store(true, SeqCst);
                return;
            };
            // SAFETY: a frame just allocated to this CPU is identity-mapped,
            // aligned and not referenced elsewhere.
            unsafe { write_volatile(frame as *mut u64, tag) };
            *slot = frame;
        }
        let block: Vec<u64> = (0..8 + round % 32).map(|_| tag).collect();
        for frame in held {
            // SAFETY: still allocated to this CPU.
            if unsafe { read_volatile(frame as *const u64) } != tag {
                BAD.store(true, SeqCst);
            }
            frames::free(frame);
        }
        if core::hint::black_box(&block).iter().any(|&v| v != tag) {
            BAD.store(true, SeqCst);
        }
    }
}

fn chatter(cpu: usize) {
    barrier();
    for line in 0..LINES {
        kprintln!("[INFO] smp console cpu={} line={} abcdefghijklmnopqrstuvwxyz", cpu, line);
    }
}

/// Rounds of the frame stress (H6a); each round moves a CPU's holding to a
/// new random size between 0 and `STRESS_HELD` frames.
const STRESS_ROUNDS: u64 = 5_000;
const STRESS_HELD: usize = 24;
const FRAME_WORDS: usize = 1 << 12; // 2^18 frames, the allocator's range
/// One bit per frame index, set while some CPU of the stress holds it.
static OWNED: [AtomicU64; FRAME_WORDS] = [const { AtomicU64::new(0) }; FRAME_WORDS];
/// Frames handed out while another CPU already held them.
static DOUBLE: AtomicU64 = AtomicU64::new(0);
/// Frames whose tag was overwritten while this CPU held them.
static TORN: AtomicU64 = AtomicU64::new(0);
/// Frames freed that were not marked as held, or out of the range.
static UNOWNED: AtomicU64 = AtomicU64::new(0);
static EXHAUSTED: AtomicU64 = AtomicU64::new(0);
static STRESS_OPS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

fn frame_tag(cpu: usize, round: u64, frame: u64) -> u64 {
    (cpu as u64 + 1) << 56 ^ round << 32 ^ frame
}

fn stress_take(cpu: usize, round: u64) -> Option<(u64, u64)> {
    let Some(frame) = frames::alloc() else {
        EXHAUSTED.fetch_add(1, SeqCst);
        return None;
    };
    let i = (frame / frames::PAGE) as usize;
    if i / 64 >= FRAME_WORDS {
        UNOWNED.fetch_add(1, SeqCst);
        return None;
    }
    let bit = 1u64 << (i % 64);
    if OWNED[i / 64].fetch_or(bit, SeqCst) & bit != 0 {
        DOUBLE.fetch_add(1, SeqCst);
    }
    let tag = frame_tag(cpu, round, frame);
    // SAFETY: the frame was just allocated to this CPU; it is identity-mapped,
    // aligned and, unless the allocator is broken, referenced nowhere else.
    unsafe {
        write_volatile(frame as *mut u64, tag);
        write_volatile((frame + frames::PAGE - 8) as *mut u64, !tag);
    }
    Some((frame, tag))
}

fn stress_give(frame: u64, tag: u64) {
    // SAFETY: the frame is still allocated to this CPU.
    let (head, tail) = unsafe {
        (read_volatile(frame as *const u64), read_volatile((frame + frames::PAGE - 8) as *const u64))
    };
    if head != tag || tail != !tag {
        TORN.fetch_add(1, SeqCst);
    }
    let i = (frame / frames::PAGE) as usize;
    let bit = 1u64 << (i % 64);
    // Cleared before the frame goes back, so a CPU that gets it next sees it
    // free.
    if OWNED[i / 64].fetch_and(!bit, SeqCst) & bit == 0 {
        UNOWNED.fetch_add(1, SeqCst);
    }
    frames::free(frame);
}

/// H6a: allocate and free frames in a random pattern, concurrently with the
/// other CPUs, checking that no frame is handed out twice.
fn frame_stress(cpu: usize) {
    barrier();
    let mut held = [(0u64, 0u64); STRESS_HELD];
    let mut n = 0;
    let mut ops = 0;
    let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ (cpu as u64 + 1) * 0x1000_0001;
    for round in 0..STRESS_ROUNDS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let want = (x % (STRESS_HELD as u64 + 1)) as usize;
        while n < want {
            let Some(taken) = stress_take(cpu, round) else {
                break;
            };
            held[n] = taken;
            n += 1;
            ops += 1;
        }
        while n > want {
            let k = (x >> 32) as usize % n;
            let (frame, tag) = held[k];
            stress_give(frame, tag);
            n -= 1;
            held[k] = held[n];
            ops += 1;
        }
    }
    for &(frame, tag) in &held[..n] {
        stress_give(frame, tag);
    }
    STRESS_OPS[cpu].store(ops, SeqCst);
}

/// Run the frame stress on every online CPU and check the final accounting.
fn frame_stress_all(cpus: usize) -> bool {
    let before = frames::free_count();
    let contended_before = frames::contended();
    let start = cpu::rdtsc();
    // Up to 20 s for the APs to finish after CPU 0 has: a loaded host can
    // stop a virtual CPU for a while.
    let ran = on_all_patient(frame_stress, 40);
    let cycles = cpu::rdtsc().wrapping_sub(start);
    // Printed as 0 if the TSC rate was never measured.
    let ms = cycles * 10 / smp::tsc_per_10ms().max(1);
    let (count, scanned) = frames::audit();
    let still_owned: u64 = OWNED.iter().map(|w| u64::from(w.load(SeqCst).count_ones())).sum();
    let ops: u64 = STRESS_OPS.iter().take(cpus).map(|c| c.load(SeqCst)).sum();
    let (double, torn, unowned, exhausted) =
        (DOUBLE.load(SeqCst), TORN.load(SeqCst), UNOWNED.load(SeqCst), EXHAUSTED.load(SeqCst));
    let ok = ran
        && double == 0
        && torn == 0
        && unowned == 0
        && exhausted == 0
        && still_owned == 0
        && count == before
        && scanned == before
        && ops > 0;
    kprintln!(
        "[SMP] frame-stress cpus={} rounds={} ops={} cycles={} ms={} contended={} double={} torn={} unowned={} exhausted={} held_after={} free={}/{}/{} {}",
        cpus, STRESS_ROUNDS, ops, cycles, if smp::tsc_per_10ms() == 0 { 0 } else { ms }, frames::contended() - contended_before, double, torn, unowned,
        exhausted, still_owned, before, count, scanned, if ok { "ok" } else { "FAIL" }
    );
    ok
}

static FIRST_RUNNING: AtomicBool = AtomicBool::new(false);
static SECOND_DONE: AtomicBool = AtomicBool::new(false);

/// Keep a job running for a while. Timed by the TSC because a fixed number of
/// iterations takes very different times under emulation and on hardware.
fn busy() {
    let start = cpu::rdtsc();
    while cpu::rdtsc().wrapping_sub(start) < 200_000_000 {
        core::hint::spin_loop();
    }
}

fn first_job(_: usize) {
    FIRST_RUNNING.store(true, SeqCst);
    busy();
}

fn second_job(_: usize) {
    busy();
    SECOND_DONE.store(true, SeqCst);
}

/// A job posted while another still runs has its own ticket: waiting on it
/// must not return when only the earlier job has finished.
fn queued_job_is_awaited(cpu: usize) -> bool {
    FIRST_RUNNING.store(false, SeqCst);
    SECOND_DONE.store(false, SeqCst);
    let Some(first) = smp::post(cpu, first_job) else {
        return false;
    };
    while !FIRST_RUNNING.load(SeqCst) {
        core::hint::spin_loop();
    }
    smp::post(cpu, second_job).is_some_and(|second| {
        second != first && smp::wait(cpu, second) && SECOND_DONE.load(SeqCst)
    })
}

/// `smp_rows::matmul` while AP `cpu` is still busy with an earlier job: the
/// row block posted to it is not started when CPU 0 has finished its own, so
/// CPU 0 takes it back (`POSTED -> EMPTY`) and computes it. The product must
/// equal the one-CPU product. Afterwards the AP has run the stale mailbox
/// entry (which finds its slot empty and returns), so no job is left behind.
fn rows_withdrawn(cpu: usize) -> bool {
    const D: usize = 16;
    FIRST_RUNNING.store(false, SeqCst);
    let (mut a, mut b) = (alloc::vec![0i8; D * D], alloc::vec![0i8; D * D]);
    kcore::job::fill(0x6A4B_1000, &mut a);
    kcore::job::fill(0x6A4B_2000, &mut b);
    let mut want = alloc::vec![0i32; D * D];
    let mut got = alloc::vec![0i32; D * D];
    if !smp_rows::matmul(&a, &b, &mut want, D, D, D, 1) {
        return false;
    }
    let Some(first) = smp::post(cpu, first_job) else {
        return false;
    };
    while !FIRST_RUNNING.load(SeqCst) {
        core::hint::spin_loop();
    }
    let ok = smp_rows::matmul(&a, &b, &mut got, D, D, D, cpu + 1) && got == want;
    // The first job, then the stale `run` queued after it (ticket `first + 1`)
    // if it was delivered, then an empty job: once that one has run, the
    // mailbox holds nothing from this test.
    let first_done = (0..8).any(|_| smp::wait(cpu, first));
    let drained = first_done
        && (0..8).any(|_| match smp::post(cpu, empty_job) {
            Some(t) => smp::wait(cpu, t),
            None => {
                smp::wait(cpu, first + 1);
                false
            }
        });
    kprintln!("[SMP] rows withdrawn from cpu={} equal={} drained={}", cpu, ok, drained);
    ok && drained
}

fn empty_job(_: usize) {}

/// Run `job` on every online CPU at once.
fn on_all(job: fn(usize)) -> bool {
    READY.store(0, SeqCst);
    let mut tickets = [0u64; MAX_CPUS];
    for (cpu, ticket) in tickets.iter_mut().enumerate().take(smp::online()).skip(1) {
        match smp::post(cpu, job) {
            Some(t) => *ticket = t,
            None => return false,
        }
    }
    job(0);
    (1..smp::online()).all(|cpu| smp::wait(cpu, tickets[cpu]))
}

/// `on_all` for longer jobs: waits up to `waits` times 500 ms for each AP.
fn on_all_patient(job: fn(usize), waits: usize) -> bool {
    READY.store(0, SeqCst);
    let mut tickets = [0u64; MAX_CPUS];
    for (cpu, ticket) in tickets.iter_mut().enumerate().take(smp::online()).skip(1) {
        match smp::post(cpu, job) {
            Some(t) => *ticket = t,
            None => return false,
        }
    }
    job(0);
    (1..smp::online()).all(|cpu| (0..waits).any(|_| smp::wait(cpu, tickets[cpu])))
}

extern "C" fn identify_boot_cpu() {
    identify(0);
}

/// Run `identify(0)` on CPU 0's slot of the per-CPU stack area.
fn identify_on_own_stack() {
    // SAFETY: slot 0 of the stack area is mapped by `smp::start`, its top is
    // 16-byte aligned and nothing else uses it. rsp is restored from r15,
    // which the C ABI preserves across the call.
    unsafe {
        asm!(
            "mov r15, rsp",
            "mov rsp, {top}",
            "call {f}",
            "mov rsp, r15",
            top = in(reg) STACKS.hi(0),
            f = sym identify_boot_cpu,
            out("r15") _,
            clobber_abi("C"),
        );
    }
}

fn stacks_ok(cpus: usize) -> bool {
    (0..cpus).all(|cpu| {
        STACKS.contains(cpu, SEEN_RSP[cpu].load(SeqCst))
            // The guard page below each stack is unmapped.
            && idt::probe_read(STACKS.lo(cpu) - 1) == 0x100
            && idt::last_fault_vector() == 14
    })
}

fn console_intact(cpus: usize) -> bool {
    (0..cpus).all(|cpu| {
        (0..LINES).all(|line| {
            let mut want = *b"smp console cpu=0 line=0 abcdefghijklmnopqrstuvwxyz\n";
            want[16] = b'0' + cpu as u8;
            want[23] = b'0' + line as u8;
            core::str::from_utf8(&want).is_ok_and(serial::log_contains)
        })
    })
}

/// The MADT lists one CPU (QEMU `-smp 1`): there is no second CPU to run
/// code on. Check what this machine still exercises: nothing was started, no
/// job can be posted, and CPU 0's slot of the stack area works and is guarded.
/// The boot test checks separately that the online count equals `-smp`.
fn single_cpu(cpus: usize) -> bool {
    identify_on_own_stack();
    let ok = cpus == 1
        && smp::post(1, identify).is_none()
        && smp_job::check(cpus, JOB_ROUNDS)
        && smp_rows::bench(ROWS_SHAPES, 1, "SMP")
        && frame_stress_all(1)
        && SEEN_ID[0].load(SeqCst) == u64::from(smp::current_apic_id())
        && stacks_ok(1);
    kprintln!("[INFO] smp: one CPU in the MADT, no second CPU to test; single-CPU checks ok={}", ok);
    ok
}

pub fn smp_secondary_cpu() -> bool {
    let Ok(info) = acpi::discover() else {
        return false;
    };
    let cpus = smp::start(&info);
    if info.cpu_ids().len() == 1 {
        return single_cpu(cpus);
    }
    if cpus < 2 || cpus != info.cpu_ids().len().min(MAX_CPUS) {
        kprintln!("[INFO] smp: online={} of {}", cpus, info.cpu_ids().len());
        return false;
    }
    identify_on_own_stack();
    for cpu in 1..cpus {
        if !smp::post(cpu, identify).is_some_and(|t| smp::wait(cpu, t)) {
            return false;
        }
    }
    let ids_ok = (0..cpus).all(|cpu| {
        let id = SEEN_ID[cpu].load(SeqCst);
        id == u64::from(smp::apic_id_of(cpu)) && (0..cpu).all(|o| SEEN_ID[o].load(SeqCst) != id)
    });
    let stacks = stacks_ok(cpus);
    let queued = queued_job_is_awaited(1);

    // SAFETY: no job is running, so no one else accesses `SHARED`.
    unsafe { write_volatile(SHARED.as_ptr(), (0, 0, 0)) };
    let counted = on_all(count);
    // SAFETY: every job has finished, so no one else accesses `SHARED`.
    let (value, _, handovers) = unsafe { read_volatile(SHARED.as_ptr()) };
    let expected: u64 = COUNTED.iter().take(cpus).map(|c| c.load(SeqCst)).sum();
    let frames_before = frames::free_count();
    let allocated = on_all(allocate);
    let frames_after = frames::free_count();
    let stressed = frame_stress_all(cpus);
    let printed = on_all(chatter);
    let jobs = smp_job::check(cpus, JOB_ROUNDS)
        && smp_job::bench(JOB_TRIALS, JOB_ROUNDS)
        && smp_rows::bench(ROWS_SHAPES, 1, "SMP")
        && rows_withdrawn(1)
        // Shapes outside 1..=512 are refused.
        && !smp_rows::bench("0", 1, "SMP")
        && !smp_rows::bench("513", 1, "SMP");
    kprintln!("[INFO] smp: cpus={} count={} handovers={}", cpus, value, handovers);

    let ok = ids_ok
        && stacks
        && queued
        && counted
        && value == expected
        && handovers >= HANDOVERS
        && allocated
        && !BAD.load(SeqCst)
        && frames_before == frames_after
        && stressed
        && printed
        && console_intact(cpus)
        && jobs;
    if !ok {
        kprintln!(
            "[INFO] smp failed: ids={} stacks={} queued={} counted={} expected={} allocated={} bad={} frames={}/{} stressed={} printed={} jobs={}",
            ids_ok, stacks, queued, counted, expected, allocated, BAD.load(SeqCst),
            frames_before, frames_after, stressed, printed, jobs
        );
    }
    ok
}
