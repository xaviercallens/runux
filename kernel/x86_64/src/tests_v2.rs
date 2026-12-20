// Capability tests C19-C39. Each measures the behaviour directly.
use crate::sync::{Channel, Mutex, Semaphore, SpinLock};
use crate::{cpu, frames, heap, idt, irq, paging, sched, serial, time};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use kcore::ramfs::{FsError, RamFs};

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU64 = AtomicU64::new(0);
static A: AtomicU64 = AtomicU64::new(0);
static B: AtomicU64 = AtomicU64::new(0);

fn reset() {
    STOP.store(false, SeqCst);
    for c in [&DONE, &A, &B] {
        c.store(0, SeqCst);
    }
}

fn join(n: u64) {
    while DONE.load(SeqCst) < n {
        sched::yield_now();
    }
}

fn spin_ticks(n: u64) {
    let end = irq::ticks() + n;
    while irq::ticks() < end {
        core::hint::spin_loop();
    }
}

fn busy(counter: &AtomicU64) {
    while !STOP.load(SeqCst) {
        counter.fetch_add(1, SeqCst);
    }
    DONE.fetch_add(1, SeqCst);
}
fn busy_a() {
    busy(&A);
}
fn busy_b() {
    busy(&B);
}

/// Timer ticks (5 s) within which each thread must have run.
const PREEMPT_LIMIT: u64 = 500;

// C19: neither thread yields; only the timer can switch between them.
// On a loaded host a whole time slice can pass while the virtual CPU is not
// running, so a fixed number of ticks does not guarantee that a thread ran.
pub fn preemptive_scheduling() -> bool {
    reset();
    if sched::spawn(busy_a).is_none() || sched::spawn(busy_b).is_none() {
        return false;
    }
    sched::set_preempt(true);
    spin_ticks(10);
    let end = irq::ticks() + PREEMPT_LIMIT;
    while (A.load(SeqCst) == 0 || B.load(SeqCst) == 0) && irq::ticks() < end {
        core::hint::spin_loop();
    }
    STOP.store(true, SeqCst);
    join(2);
    sched::set_preempt(false);
    let (a, b) = (A.load(SeqCst), B.load(SeqCst));
    if a == 0 || b == 0 {
        kprintln!("[INFO] preemption failed: a={} b={}", a, b);
    }
    a > 0 && b > 0
}

// C20
pub fn timed_sleep() -> bool {
    reset();
    if sched::spawn(busy_a).is_none() {
        return false;
    }
    sched::set_preempt(true);
    let start = irq::ticks();
    sched::sleep(5);
    let elapsed = irq::ticks() - start;
    STOP.store(true, SeqCst);
    join(1);
    sched::set_preempt(false);
    elapsed >= 5 && A.load(SeqCst) > 0
}

// C21: a deliberately non-atomic read-modify-write, safe only under the lock.
static SPIN: SpinLock = SpinLock::new();
static SHARED: AtomicU64 = AtomicU64::new(0);

fn locked_adder(mine: &AtomicU64) {
    let end = irq::ticks() + 8;
    while irq::ticks() < end {
        SPIN.with(|| {
            let v = SHARED.load(SeqCst);
            for _ in 0..50 {
                core::hint::spin_loop();
            }
            SHARED.store(v + 1, SeqCst);
        });
        mine.fetch_add(1, SeqCst);
    }
    DONE.fetch_add(1, SeqCst);
}
fn adder_a() {
    locked_adder(&A);
}
fn adder_b() {
    locked_adder(&B);
}

pub fn irq_safe_spinlock() -> bool {
    reset();
    SHARED.store(0, SeqCst);
    sched::set_preempt(true);
    let spawned = sched::spawn(adder_a).is_some() && sched::spawn(adder_b).is_some();
    if spawned {
        join(2);
    }
    sched::set_preempt(false);
    let (a, b) = (A.load(SeqCst), B.load(SeqCst));
    spawned && a > 0 && b > 0 && SHARED.load(SeqCst) == a + b
}

// C22: yield inside the critical section to force contention.
static MUTEX: Mutex = Mutex::new();

fn mutex_worker() {
    for _ in 0..50 {
        if MUTEX.lock() {
            A.fetch_add(1, SeqCst); // times we had to block
        }
        let v = SHARED.load(SeqCst);
        sched::yield_now();
        SHARED.store(v + 1, SeqCst);
        MUTEX.unlock();
        sched::yield_now();
    }
    DONE.fetch_add(1, SeqCst);
}

pub fn blocking_mutex() -> bool {
    reset();
    SHARED.store(0, SeqCst);
    if sched::spawn(mutex_worker).is_none() || sched::spawn(mutex_worker).is_none() {
        return false;
    }
    join(2);
    SHARED.load(SeqCst) == 100 && A.load(SeqCst) > 0
}

// C23
static SEM: Semaphore = Semaphore::new(2);

fn sem_worker() {
    for _ in 0..5 {
        SEM.down();
        let inside = A.fetch_add(1, SeqCst) + 1;
        B.fetch_max(inside, SeqCst);
        sched::yield_now();
        A.fetch_sub(1, SeqCst);
        SEM.up();
    }
    DONE.fetch_add(1, SeqCst);
}

pub fn counting_semaphore() -> bool {
    reset();
    for _ in 0..4 {
        if sched::spawn(sem_worker).is_none() {
            return false;
        }
    }
    join(4);
    B.load(SeqCst) == 2
}

// C24
static CHANNEL: Channel = Channel::new();

fn producer() {
    for i in 1..=100 {
        if CHANNEL.send(i) {
            A.fetch_add(1, SeqCst); // send blocked on a full channel
        }
    }
    DONE.fetch_add(1, SeqCst);
}

pub fn message_channel_ipc() -> bool {
    reset();
    if sched::spawn(producer).is_none() {
        return false;
    }
    let in_order = (1..=100).all(|i| CHANNEL.recv() == Some(i));
    join(1);
    in_order && A.load(SeqCst) > 0
}

// C27-C29 ---------------------------------------------------------------
const SCRATCH: u64 = 0x0000_0080_0010_0000;

pub fn page_unmap_tlb() -> bool {
    let Some(frame) = frames::alloc() else { return false };
    let va = SCRATCH;
    let ok = paging::map_4k(va, frame)
        && idt::probe_read(va) != 0x100
        && paging::unmap_4k(va)
        && idt::probe_read(va) == 0x100
        && idt::last_fault_addr() == va
        && idt::last_fault_error() & 1 == 0;
    frames::free(frame);
    ok
}

pub fn write_protect_fault() -> bool {
    let Some(frame) = frames::alloc() else { return false };
    let va = SCRATCH + 0x1000;
    paging::map_page(va, frame, 0)
        && idt::probe_read(va) != 0x100
        && idt::probe_write(va) == 0x100
        && idt::last_fault_error() & 0b11 == 0b11
}

pub fn no_execute_fault() -> bool {
    let Some(frame) = frames::alloc() else { return false };
    let (exec, noexec) = (SCRATCH + 0x2000, SCRATCH + 0x3000);
    paging::map_page(exec, frame, paging::WRITABLE)
        && paging::map_page(noexec, frame, paging::WRITABLE | paging::NO_EXECUTE)
        && idt::probe_write(noexec) == 0 // puts a `ret` in the frame
        && idt::probe_execute(exec) == 0
        && idt::probe_execute(noexec) == 0x100
        && idt::last_fault_error() & 0x10 != 0
}

// C30-C33 ---------------------------------------------------------------
pub fn heap_coalescing() -> bool {
    let before = heap::free_bytes();
    let small: Vec<Vec<u8>> = (0..8).map(|_| Vec::with_capacity(1000)).collect();
    let first = small[0].as_ptr();
    drop(small);
    let big: Vec<u8> = Vec::with_capacity(8000);
    let merged = big.as_ptr() <= first;
    drop(big);
    merged && heap::free_bytes() == before
}

pub fn contiguous_frames() -> bool {
    let Some(base) = frames::alloc_contiguous(16) else { return false };
    let mut ok = frames::is_managed(base);
    for i in 0..16 {
        let p = (base + i * frames::PAGE) as *mut u64;
        // SAFETY: an allocated, identity-mapped frame.
        unsafe {
            p.write_volatile(i);
            ok &= p.read_volatile() == i;
        }
    }
    for i in 0..16 {
        frames::free(base + i * frames::PAGE);
    }
    ok
}

pub fn divide_error_recovery() -> bool {
    idt::probe_divide_by_zero() == 0x100 && idt::last_fault_vector() == 0
}

pub fn invalid_opcode_recovery() -> bool {
    idt::probe_invalid_opcode() == 0x100 && idt::last_fault_vector() == 6
}

// C34-C36 ---------------------------------------------------------------
pub fn tsc_clock() -> bool {
    let a = cpu::rdtsc();
    time::pit_wait_10ms();
    let b = cpu::rdtsc();
    // 10 ms on any CPU of this century is well over a million cycles.
    b > a && b - a > 1_000_000
}

pub fn rtc_wall_clock() -> bool {
    let (year, month, day) = time::rtc_date();
    (2024..2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

pub fn kernel_log_ring() -> bool {
    kprintln!("[INFO] log-ring marker {}", 0x5EEDu32);
    serial::log_contains("log-ring marker 24301") && !serial::log_contains("never printed")
}

// C37-C39: the same code `cargo test -p kcore` runs, on the kernel heap.
pub fn ramfs_file_io() -> bool {
    let mut fs = RamFs::new();
    let mut run = || -> Result<bool, FsError> {
        fs.create("/f")?;
        let w = fs.open("/f")?;
        fs.write(w, b"runux")?;
        fs.close(w)?;
        let r = fs.open("/f")?;
        let mut buf = [0u8; 8];
        let n = fs.read(r, &mut buf)?;
        fs.close(r)?;
        fs.remove("/f")?;
        Ok(&buf[..n] == b"runux" && fs.open("/f") == Err(FsError::NotFound))
    };
    run() == Ok(true)
}

pub fn ramfs_directories() -> bool {
    let mut fs = RamFs::new();
    fs.mkdir("/a").is_ok()
        && fs.mkdir("/a/b").is_ok()
        && fs.create("/a/b/c").is_ok()
        && fs.readdir("/a/b").is_ok_and(|d| d.len() == 1 && d[0] == "c")
        && fs.remove("/a/b") == Err(FsError::NotEmpty)
}

pub fn file_descriptor_table() -> bool {
    let mut fs = RamFs::new();
    if fs.create("/x").is_err() {
        return false;
    }
    let (Ok(a), Ok(b)) = (fs.open("/x"), fs.open("/x")) else { return false };
    let mut buf = [0u8; 4];
    let offsets = fs.write(a, b"abcd") == Ok(4) && fs.read(b, &mut buf) == Ok(4) && &buf == b"abcd";
    a != b && offsets && fs.close(a).is_ok() && fs.read(a, &mut buf) == Err(FsError::BadFd)
}
