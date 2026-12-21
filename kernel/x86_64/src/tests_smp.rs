// C47: a second CPU runs Rust code, on its own stack, and the state it shares
// with CPU 0 stays consistent under concurrent use. Each AP also runs a pure
// compute job posted through its slot (`smp_job`, H5b) and returns the same
// result as CPU 0, bit for bit.
use crate::smp::{self, MAX_CPUS, STACKS};
use crate::smp_job;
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
    let printed = on_all(chatter);
    let jobs = smp_job::check(cpus, JOB_ROUNDS) && smp_job::bench(JOB_TRIALS, JOB_ROUNDS);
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
        && printed
        && console_intact(cpus)
        && jobs;
    if !ok {
        kprintln!(
            "[INFO] smp failed: ids={} stacks={} queued={} counted={} expected={} allocated={} bad={} frames={}/{} printed={} jobs={}",
            ids_ok, stacks, queued, counted, expected, allocated, BAD.load(SeqCst),
            frames_before, frames_after, printed, jobs
        );
    }
    ok
}
