// Capability tests C40-C44: ring 3, system calls, user memory protection, the
// ELF loader and fault isolation. Every test runs the embedded user program.
use crate::process::{self, mode, Record, Status, USER_ELF};
use crate::uspace::{self, LoadError, STACK_BOTTOM, USER_BASE, USER_TOP};
use crate::{cpu, frames, irq, sched, syscall};
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kcore::elf::ElfError;

const CANARY: u64 = 0x5AFE_C0DE_5AFE_C0DE;
static KERNEL_SECRET: AtomicU64 = AtomicU64::new(CANARY);

const PAGE_FAULT: u64 = 14;
const PF_PRESENT: u64 = 1;
const PF_WRITE: u64 = 2;
const PF_USER: u64 = 4;
const PF_FETCH: u64 = 16;

fn secret_addr() -> u64 {
    KERNEL_SECRET.as_ptr() as u64
}

fn start(mode: u64, arg: u64) -> Option<usize> {
    process::spawn(USER_ELF, mode, arg).ok().flatten()
}

/// Yield until every process has ended. Gives up (and kills them) after five
/// seconds of timer ticks, which only advance while user code runs.
fn join(pids: &[usize]) -> bool {
    let deadline = irq::ticks() + 500;
    let running = || pids.iter().any(|&p| process::record(p).status == Status::Running);
    while running() && irq::ticks() < deadline {
        sched::yield_now();
    }
    let finished = !running();
    pids.iter().for_each(|&p| process::abort(p));
    finished
}

fn run(mode: u64, arg: u64) -> Option<Record> {
    let pid = start(mode, arg)?;
    join(&[pid]).then(|| process::record(pid))
}

fn reports(r: &Record) -> &[u64] {
    &r.reports[..r.nreports]
}

fn faulted(mode: u64, arg: u64, vector: u64) -> Option<(u64, u64)> {
    match run(mode, arg)?.status {
        Status::Faulted { vector: v, addr, error } if v == vector => Some((addr, error)),
        _ => None,
    }
}

// C40: the program sees CPL 3 and control returns to the kernel.
pub fn user_mode_ring3() -> bool {
    let free = frames::free_count();
    let Some(r) = run(mode::HELLO, 0) else {
        return false;
    };
    let [cs, ss, ..] = r.reports;
    r.status == Status::Exited(42)
        && cs == 0x23
        && ss == 0x1B
        && cpu::read_cs() == 0x08
        && cpu::read_ss() == 0x10
        && cpu::read_cr3() == sched::kernel_cr3()
        && frames::free_count() == free
}

// C41: system calls from ring 3, with the user stack pointer playing no part in
// entry, and a return that refuses to resume outside user space.
pub fn user_syscall_path() -> bool {
    let before = irq::ticks();
    let Some(pid) = start(mode::SYSCALLS, secret_addr()) else {
        return false;
    };
    if !join(&[pid]) {
        return false;
    }
    let r = process::record(pid);
    let me = pid as u64;
    let results = match *reports(&r) {
        [a, ticks, unknown, b, c, d] => {
            a == me
                && (before..=r.ended).contains(&ticks)
                && unknown == syscall::ENOSYS
                && [b, c, d] == [me; 3]
        }
        _ => false,
    };
    // getpid with rsp above user space is served, but never returned from.
    let Some(bad) = run(mode::BAD_RETURN, 0) else {
        return false;
    };
    results
        && r.status == Status::Exited(0)
        && KERNEL_SECRET.load(SeqCst) == CANARY
        && bad.status == Status::BadReturn
        && bad.syscalls == 1
}

// C42: ring 3 cannot touch kernel memory, directly or through a system call.
pub fn user_memory_protection() -> bool {
    KERNEL_SECRET.store(CANARY, SeqCst);
    let Some(r) = run(mode::POINTERS, secret_addr()) else {
        return false;
    };
    let pointers = r.status == Status::Exited(0)
        && match *reports(&r) {
            [kernel, wrap, huge, hole, info_kernel, info_ro, info_ok, pid, write_ok] => {
                [kernel, wrap, huge, hole, info_kernel, info_ro] == [syscall::EFAULT; 6]
                    && info_ok == 0
                    && pid < sched::MAX_TASKS as u64
                    && write_ok == 8
            }
            _ => false,
        };
    // Present, user-mode access violations at the kernel address.
    let read = faulted(mode::PEEK, secret_addr(), PAGE_FAULT)
        == Some((secret_addr(), PF_PRESENT | PF_USER));
    let write = faulted(mode::POKE, secret_addr(), PAGE_FAULT)
        == Some((secret_addr(), PF_PRESENT | PF_WRITE | PF_USER));
    pointers && read && write && KERNEL_SECRET.load(SeqCst) == CANARY
}

// Program header fields, as offsets from the start of the header.
const P_FLAGS: usize = 4;
const P_OFFSET: usize = 8;
const P_VADDR: usize = 16;
const P_FILESZ: usize = 32;
const P_MEMSZ: usize = 40;

/// Load the embedded image with `bytes` written at `at`; report the rejection.
fn load_patched(at: usize, bytes: &[u8]) -> Option<LoadError> {
    let mut image = USER_ELF.to_vec();
    image.get_mut(at..at + bytes.len())?.copy_from_slice(bytes);
    match uspace::load(&image) {
        Ok((space, _)) => {
            space.destroy();
            None
        }
        Err(e) => Some(e),
    }
}

fn elf_u64(at: usize) -> u64 {
    let mut b = [0; 8];
    b.copy_from_slice(&USER_ELF[at..at + 8]);
    u64::from_le_bytes(b)
}

fn rejects_bad_images() -> bool {
    let phoff = elf_u64(32) as usize;
    let text = phoff; // the linker script emits text, rodata, data in order
    let rodata = phoff + 56;
    let data = phoff + 2 * 56;
    let len = USER_ELF.len() as u64;
    let memsz = elf_u64(text + P_MEMSZ);
    let cases: [(usize, u64, ElfError); 8] = [
        (text + P_FILESZ, memsz + 1, ElfError::FileLargerThanMemory),
        (text + P_OFFSET, len, ElfError::FileRange),
        (text + P_OFFSET, u64::MAX - 1, ElfError::FileRange),
        (text + P_VADDR, 0x10_0000, ElfError::AddressRange),
        (text + P_VADDR, USER_TOP, ElfError::AddressRange),
        (rodata + P_VADDR, USER_BASE, ElfError::Overlap),
        (24, elf_u64(data + P_VADDR), ElfError::Entry), // e_entry in data
        (0, 0, ElfError::Header),
    ];
    let wx = load_patched(text + P_FLAGS, &7u32.to_le_bytes());
    wx == Some(LoadError::Elf(ElfError::WritableAndExecutable))
        && cases
            .iter()
            .all(|&(at, value, error)| load_patched(at, &value.to_le_bytes()) == Some(LoadError::Elf(error)))
}

// C43: the ELF64 image loads and runs; bad images are rejected with nothing
// mapped; its pages have the permissions the headers ask for.
pub fn elf_loader() -> bool {
    let free = frames::free_count();
    let Some(r) = run(mode::HELLO, 0) else {
        return false;
    };
    let loaded = r.status == Status::Exited(42)
        && match *reports(&r) {
            [_, _, bss, data, written] => bss == 0 && data == 0x1234_ABCD && written == 18,
            _ => false,
        }
        && &r.output[..r.output_len] == b"hello from ring 3\n";
    let text_protected = faulted(mode::WRITE_TEXT, 0, PAGE_FAULT)
        .is_some_and(|(addr, e)| addr >= USER_BASE && e == PF_PRESENT | PF_WRITE | PF_USER);
    let data_not_executable = faulted(mode::EXEC_DATA, 0, PAGE_FAULT)
        .is_some_and(|(addr, e)| addr >= USER_BASE && e == PF_PRESENT | PF_USER | PF_FETCH);
    loaded && text_protected && data_not_executable && rejects_bad_images() && frames::free_count() == free
}

/// Each of these must kill its process with the given exception.
fn every_fault_is_contained() -> bool {
    const GENERAL_PROTECTION: u64 = 13;
    let cases = [
        (mode::NULL_READ, PAGE_FAULT),
        (mode::CLI, GENERAL_PROTECTION),
        (mode::PORT_OUT, GENERAL_PROTECTION),
        (mode::DIVIDE, 0),
        (mode::UNDEFINED, 6),
        (mode::BREAKPOINT, GENERAL_PROTECTION),
        (mode::SOFT_IRQ, GENERAL_PROTECTION),
    ];
    cases.iter().all(|&(m, vector)| faulted(m, 0, vector).is_some())
        // The guard page below the stack.
        && faulted(mode::STACK_OVERFLOW, 0, PAGE_FAULT)
            .is_some_and(|(addr, _)| (STACK_BOTTOM - 4096..STACK_BOTTOM).contains(&addr))
}

// C44: faults kill only the faulting program. Two programs that never yield run
// alongside, preempted from ring 3 and unaffected; the killed one stays dead.
pub fn user_fault_isolation() -> bool {
    KERNEL_SECRET.store(CANARY, SeqCst);
    let free = frames::free_count();
    let (Some(a), Some(b), Some(victim)) =
        (start(mode::SPIN, 0x1000), start(mode::SPIN, 0x2000), start(mode::POKE, secret_addr()))
    else {
        return false;
    };
    if !join(&[a, b, victim]) {
        return false;
    }
    let (a_rec, b_rec, dead) = (process::record(a), process::record(b), process::record(victim));
    let spun = |r: &Record, seed: u64| {
        r.status == Status::Exited(seed)
            && r.preemptions >= 2
            && matches!(*reports(r), [0, rounds] if rounds > 0)
    };
    let overlapped = a_rec.started < b_rec.ended && b_rec.started < a_rec.ended;
    let contained = matches!(dead.status, Status::Faulted { vector: PAGE_FAULT, .. })
        && sched::is_done(victim)
        && dead.syscalls == 0;
    spun(&a_rec, 0x1000)
        && spun(&b_rec, 0x2000)
        && overlapped
        && contained
        && every_fault_is_contained()
        && KERNEL_SECRET.load(SeqCst) == CANARY
        && cpu::read_cr3() == sched::kernel_cr3()
        && frames::free_count() == free
}
