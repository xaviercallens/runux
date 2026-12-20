// User processes: a scheduler task with its own address space that runs in
// ring 3. System calls and faults from ring 3 arrive here. A process is named
// by its task id.
use crate::cpu::{self, irq_disable, irq_restore, irq_save};
use crate::idt::TrapFrame;
use crate::sync::Global;
use crate::uspace::{self, AddressSpace, LoadError, USER_BASE, USER_TOP};
use crate::{gdt, irq, linux, port, sched, syscall};
use kcore::signal::{self, Action, Signals, SIGKILL};
use kcore::usermem;

/// The embedded user program, built from user/init.c by build.rs.
pub static USER_ELF: &[u8] = include_bytes!(env!("RUNUX_USER_ELF"));

/// Behaviours of the user program; keep in step with user/init.c.
pub mod mode {
    pub const HELLO: u64 = 0;
    pub const SYSCALLS: u64 = 1;
    pub const BAD_RETURN: u64 = 2;
    pub const POINTERS: u64 = 3;
    pub const PEEK: u64 = 4;
    pub const POKE: u64 = 5;
    pub const NULL_READ: u64 = 6;
    pub const WRITE_TEXT: u64 = 7;
    pub const EXEC_DATA: u64 = 8;
    pub const CLI: u64 = 9;
    pub const PORT_OUT: u64 = 10;
    pub const DIVIDE: u64 = 11;
    pub const UNDEFINED: u64 = 12;
    pub const BREAKPOINT: u64 = 13;
    pub const SOFT_IRQ: u64 = 14;
    pub const STACK_OVERFLOW: u64 = 15;
    pub const SPIN: u64 = 16;
    pub const FORK_COW: u64 = 17;
    pub const FORK_MANY: u64 = 18;
    pub const SIG_SELF: u64 = 19;
    pub const SIG_ASYNC: u64 = 20;
    pub const SIG_KILL: u64 = 21;
    pub const SIG_DEFAULT: u64 = 22;
    pub const SIG_FORGE_RIP: u64 = 23;
    pub const SIG_FORGE_FLAGS: u64 = 24;
    pub const SYSCALL_INSN: u64 = 25;
}

const REPORTS: usize = 12;
const OUTPUT: usize = 64;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Status {
    Unused,
    Running,
    Exited(u64),
    /// Killed by a CPU exception raised in ring 3.
    Faulted { vector: u64, addr: u64, error: u64 },
    /// Killed because a system call would have returned outside user space.
    BadReturn,
    /// Killed by a signal.
    Signaled(u64),
}

impl Status {
    /// The value `wait` returns to the parent.
    pub fn code(self) -> u64 {
        match self {
            Status::Exited(c) => c,
            Status::Faulted { vector, .. } => 0x100 | vector,
            Status::Signaled(sig) => 0x200 | sig,
            _ => 0x300,
        }
    }
}

/// What a process did; kept after it ends, until its task id is reused.
#[derive(Clone, Copy)]
pub struct Record {
    pub status: Status,
    pub reports: [u64; REPORTS],
    pub nreports: usize,
    pub output: [u8; OUTPUT],
    pub output_len: usize,
    pub syscalls: u64,
    /// Timer interrupts taken while this process was in ring 3.
    pub preemptions: u64,
    pub started: u64,
    pub ended: u64,
    /// The process that may `wait` for this one.
    parent: Option<usize>,
    pub cow_copies: u64,
    pub cow_reuses: u64,
    signals: Signals,
    space: Option<AddressSpace>,
    entry: u64,
    args: [u64; 2],
}

const EMPTY: Record = Record {
    status: Status::Unused,
    reports: [0; REPORTS],
    nreports: 0,
    output: [0; OUTPUT],
    output_len: 0,
    syscalls: 0,
    preemptions: 0,
    started: 0,
    ended: 0,
    parent: None,
    cow_copies: 0,
    cow_reuses: 0,
    signals: Signals::new(),
    space: None,
    entry: 0,
    args: [0; 2],
};

static TABLE: Global<[Record; sched::MAX_TASKS]> = Global::new([EMPTY; sched::MAX_TASKS]);

/// An FXSAVE image.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
pub(crate) struct Fpu(pub [u8; 512]);

/// The image of a process that has not used the FPU: all exceptions masked.
pub(crate) const FPU_INIT: Fpu = {
    let mut b = [0u8; 512];
    b[0] = 0x7F; // x87 control word 0x037F
    b[1] = 0x03;
    b[24] = 0x80; // MXCSR 0x1F80
    b[25] = 0x1F;
    Fpu(b)
};

/// State too large to live in `Record`: the registers a forked child starts
/// from, and the FPU state a signal handler interrupted.
struct Saved {
    child: Option<(TrapFrame, Fpu)>,
    signal_fpu: Fpu,
}

static SAVED: Global<[Saved; sched::MAX_TASKS]> =
    Global::new([const { Saved { child: None, signal_fpu: FPU_INIT } }; sched::MAX_TASKS]);

/// The FXSAVE area `isr_common` or the system call entry made for the trap
/// whose frame is `f`, filled from the live registers first if it is still
/// empty; the CPU's FPU is reloaded from it when the trap returns. `f` must be
/// a trap of the current task.
pub(crate) fn trap_fpu(f: &mut TrapFrame) -> *mut Fpu {
    let area = ((f as *mut TrapFrame as usize) & !15) - 512;
    // SAFETY: both entry stubs put the "saved" word 16 bytes below the area,
    // and `f` is a trap of the running task, whose FPU registers have not
    // been touched since (the kernel does not use them, and a switch away
    // saves them first).
    unsafe { crate::entry::save_fpu((area - 16) as *mut u64) };
    area as *mut Fpu
}

fn with<R>(pid: usize, f: impl FnOnce(&mut Record) -> R) -> R {
    let flags = irq_save();
    // SAFETY: single core with interrupts masked; `f` does not switch tasks or
    // call back into this function, so this is the only reference.
    let r = f(unsafe { &mut (*TABLE.as_ptr())[pid] });
    irq_restore(flags);
    r
}

pub fn record(pid: usize) -> Record {
    with(pid, |p| *p)
}

/// Load `elf` into a new process that will start with rdi = `arg0`,
/// rsi = `arg1`. Returns None inside Ok when there is no free task slot.
pub fn spawn(elf: &[u8], arg0: u64, arg1: u64) -> Result<Option<usize>, LoadError> {
    let (space, entry) = uspace::load(elf)?;
    let flags = irq_save();
    let pid = sched::spawn_in(start, space.cr3());
    match pid {
        // SAFETY: interrupts are masked and the new task has not run yet.
        Some(pid) => with(pid, |p| {
            // The slot's previous owner must not leak into this process.
            unsafe {
                (*SAVED.as_ptr())[pid].child = None;
                (*SAVED.as_ptr())[pid].signal_fpu = FPU_INIT;
            }
            *p = Record {
                status: Status::Running,
                space: Some(space),
                entry,
                args: [arg0, arg1],
                started: irq::ticks(),
                ..EMPTY
            }
        }),
        None => space.destroy(),
    }
    irq_restore(flags);
    Ok(pid)
}

/// First code of a process's task: leave for ring 3.
fn start() {
    irq_disable();
    let pid = sched::current_id();
    let p = record(pid);
    // SAFETY: interrupts are off and only this task uses its slot.
    if let Some((frame, fpu)) = unsafe { (*SAVED.as_ptr())[pid].child.take() } {
        // SAFETY: interrupts are off, this task's address space and kernel stack
        // are loaded, and `frame` was taken from the parent's ring-3 trap.
        unsafe { gdt::resume_user(&frame, fpu.0.as_ptr()) };
    }
    // SAFETY: interrupts are off, and the switch to this task loaded its
    // address space and kernel stack. Nothing on this stack is used again.
    unsafe { gdt::enter_user(p.entry, USER_TOP - 8, p.args[0], p.args[1]) };
}

/// Record the outcome, free the address space and orphan any children. The
/// caller ends the task. Returns whether a parent may still wait for it.
fn release(pid: usize, status: Status) -> bool {
    let (space, waited) = with(pid, |p| {
        p.status = status;
        p.ended = irq::ticks();
        (p.space.take(), p.parent.is_some())
    });
    if let Some(space) = space {
        space.destroy();
    }
    for child in 1..sched::MAX_TASKS {
        if with(child, |c| c.parent == Some(pid) && c.parent.take().is_some()) {
            sched::reap(child);
        }
    }
    waited
}

/// End the current process. Never returns; called with IF clear.
fn terminate(status: Status) -> ! {
    let pid = sched::current_id();
    sched::leave_address_space();
    if release(pid, status) {
        sched::exit_zombie()
    } else {
        sched::exit_current()
    }
}

/// `syscall` from a process that uses `int 0x80`: the same invalid-opcode
/// death as before the instruction was enabled.
pub fn illegal_syscall() -> ! {
    terminate(Status::Faulted { vector: 6, addr: 0, error: 0 })
}

/// Drop what is left of an ended process whose task slot is being reused.
pub fn forget(pid: usize) {
    with(pid, |p| *p = EMPTY);
}

/// Kill a process that is not running now (used when a test times out).
pub fn abort(pid: usize) {
    let flags = irq_save();
    if record(pid).status == Status::Running && pid != sched::current_id() {
        let waited = record(pid).parent.is_some();
        sched::cancel(pid, waited);
        release(pid, Status::Unused);
    }
    irq_restore(flags);
}

/// Duplicate the current process. The child resumes from the same trap with
/// rax = 0; the parent gets its pid.
fn fork(pid: usize, f: &mut TrapFrame) -> u64 {
    let parent = record(pid);
    let Some(space) = parent.space.and_then(|s| s.fork()) else {
        return syscall::EAGAIN;
    };
    let Some(child) = sched::spawn_in(start, space.cr3()) else {
        space.destroy();
        return syscall::EAGAIN;
    };
    let mut frame = *f;
    frame.rax = 0;
    // SAFETY: `trap_fpu` is the live FXSAVE area of this trap; interrupts are
    // off and the child has not run yet, so its slot is ours to write.
    unsafe {
        (*SAVED.as_ptr())[child].child = Some((frame, *trap_fpu(f)));
        // A fork inside a signal handler: the child returns from it too.
        (*SAVED.as_ptr())[child].signal_fpu = (*SAVED.as_ptr())[pid].signal_fpu;
    }
    with(child, |c| {
        *c = Record {
            status: Status::Running,
            space: Some(space),
            parent: Some(pid),
            signals: parent.signals.forked(),
            started: irq::ticks(),
            ..EMPTY
        }
    });
    child as u64
}

/// Block until the child `child` ends, then free its slot and return its code.
fn wait(pid: usize, child: u64) -> u64 {
    let child = child as usize;
    if child >= sched::MAX_TASKS || record(child).parent != Some(pid) {
        return syscall::ECHILD;
    }
    while record(child).status == Status::Running {
        if record(pid).signals.kill_pending() {
            terminate(Status::Signaled(SIGKILL));
        }
        sched::yield_now();
    }
    let code = record(child).status.code();
    with(child, |c| c.parent = None);
    sched::reap(child);
    code
}

fn kill(target: u64, sig: u64) -> u64 {
    let target = target as usize;
    if target < sched::MAX_TASKS
        && with(target, |p| p.status == Status::Running && p.signals.send(sig))
    {
        0
    } else {
        syscall::EINVAL
    }
}

/// Words of a signal frame: 15 registers, rip, rflags and rsp.
const FRAME_WORDS: usize = 18;

fn frame_registers(f: &mut TrapFrame) -> [&mut u64; FRAME_WORDS] {
    [
        &mut f.r15, &mut f.r14, &mut f.r13, &mut f.r12, &mut f.r11, &mut f.r10, &mut f.r9,
        &mut f.r8, &mut f.rbp, &mut f.rdi, &mut f.rsi, &mut f.rdx, &mut f.rcx, &mut f.rbx,
        &mut f.rax, &mut f.rip, &mut f.rflags, &mut f.rsp,
    ]
}

/// Redirect the return to user mode into the handler for a pending signal. The
/// interrupted registers go on the user stack under the restorer's address.
fn deliver(pid: usize, f: &mut TrapFrame) {
    let (sig, handler, restorer) = match with(pid, |p| p.signals.next()) {
        Action::None => return,
        Action::Kill(sig) => terminate(Status::Signaled(sig)),
        Action::Run { sig, handler, restorer } => (sig, handler, restorer),
    };
    let mut bytes = [0u8; 8 * (FRAME_WORDS + 1)];
    let mut saved = *f;
    let words = core::iter::once(restorer).chain(frame_registers(&mut saved).map(|r| *r));
    for (chunk, word) in bytes.chunks_exact_mut(8).zip(words) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    // Below the red zone, aligned as after a `call`.
    let sp = (f.rsp.saturating_sub(128 + bytes.len() as u64) & !15).saturating_sub(8);
    let written = record(pid).space.is_some_and(|s| s.copy_to_user(sp, &bytes));
    if !written || !usermem::sys_return_ok(USER_BASE, USER_TOP, handler, sp) {
        terminate(Status::BadReturn);
    }
    // SAFETY: interrupts are off; the slot belongs to this task and `trap_fpu`
    // is this trap's live FXSAVE area.
    unsafe { (*SAVED.as_ptr())[pid].signal_fpu = *trap_fpu(f) };
    f.rip = handler;
    f.rsp = sp;
    f.rdi = sig;
    f.rflags = signal::sanitize_rflags(0);
}

/// Restore the registers saved by `deliver`. The frame is in user memory and may
/// be forged: only general registers, flags, rip and rsp are taken from it.
fn sigreturn(pid: usize, f: &mut TrapFrame) {
    let mut bytes = [0u8; 8 * FRAME_WORDS];
    let space = record(pid).space;
    if space.and_then(|s| s.copy_from_user(f.rsp, bytes.len() as u64, &mut bytes)).is_none() {
        terminate(Status::BadReturn);
    }
    for (chunk, reg) in bytes.chunks_exact(8).zip(frame_registers(f)) {
        let mut word = [0; 8];
        word.copy_from_slice(chunk);
        *reg = u64::from_le_bytes(word);
    }
    f.rflags = signal::sanitize_rflags(f.rflags);
    // SAFETY: as in `deliver`.
    unsafe { *trap_fpu(f) = (*SAVED.as_ptr())[pid].signal_fpu };
    with(pid, |p| p.signals.returned());
}

/// Every trap taken in ring 3, with interrupts off, on the task's kernel stack.
pub fn user_trap(f: &mut TrapFrame) {
    if linux::is_current() {
        linux::user_trap(f);
        return;
    }
    let pid = sched::current_id();
    match f.vector {
        32 => {
            irq::on_timer();
            irq::eoi(32);
            with(pid, |p| p.preemptions += 1);
            sched::on_tick(true);
        }
        33..=47 => irq::eoi(f.vector as u8),
        0x80 => {
            with(pid, |p| p.syscalls += 1);
            match f.rax {
                syscall::SYS_FORK => f.rax = fork(pid, f),
                syscall::SYS_SIGRETURN => sigreturn(pid, f),
                syscall::SYS_SIGACTION => {
                    let ok = with(pid, |p| p.signals.register(f.rdi, f.rsi, f.rdx));
                    f.rax = if ok { 0 } else { syscall::EINVAL };
                }
                nr => f.rax = syscall(pid, nr, f.rdi, f.rsi),
            }
            if !usermem::sys_return_ok(USER_BASE, USER_TOP, f.rip, f.rsp) {
                kprintln!("[INFO] pid {} killed: bad return rip={:#x} rsp={:#x}", pid, f.rip, f.rsp);
                terminate(Status::BadReturn);
            }
        }
        // A write to a present page: copy-on-write.
        14 if f.error & 3 == 3 && resolve_write(pid, cpu::read_cr2()) => {}
        // NMI, double fault and machine check are not the program's doing.
        2 | 8 | 18 => crate::idt::fatal(f),
        0..=31 => {
            let addr = if f.vector == 14 { cpu::read_cr2() } else { 0 };
            kprintln!(
                "[INFO] pid {} killed: vector={} error={:#x} rip={:#x} addr={:#x}",
                pid,
                f.vector,
                f.error,
                f.rip,
                addr
            );
            terminate(Status::Faulted { vector: f.vector, addr, error: f.error });
        }
        _ => {
            kprintln!("[PANIC] unexpected vector {} from ring 3", f.vector);
            port::qemu_exit(0x11)
        }
    }
    deliver(pid, f);
}

fn resolve_write(pid: usize, addr: u64) -> bool {
    let Some(copied) = record(pid).space.and_then(|s| s.break_cow(addr)) else {
        return false;
    };
    with(pid, |p| {
        if copied {
            p.cow_copies += 1;
        } else {
            p.cow_reuses += 1;
        }
    });
    true
}

fn syscall(pid: usize, nr: u64, a0: u64, a1: u64) -> u64 {
    let Some(space) = record(pid).space else {
        return syscall::ENOSYS;
    };
    match nr {
        syscall::SYS_EXIT => terminate(Status::Exited(a0)),
        syscall::SYS_YIELD => {
            sched::yield_now();
            0
        }
        syscall::SYS_REPORT => with(pid, |p| {
            if let Some(slot) = p.reports.get_mut(p.nreports) {
                *slot = a0;
                p.nreports += 1;
            }
            0
        }),
        // write(ptr, len): a short write when the output buffer fills.
        syscall::SYS_WRITE => {
            let mut buf = [0u8; OUTPUT];
            match space.copy_from_user(a0, a1, &mut buf) {
                Some(n) => with(pid, |p| {
                    let n = n.min(OUTPUT - p.output_len);
                    p.output[p.output_len..p.output_len + n].copy_from_slice(&buf[..n]);
                    p.output_len += n;
                    n as u64
                }),
                None => syscall::EFAULT,
            }
        }
        syscall::SYS_WAIT => wait(pid, a0),
        syscall::SYS_KILL => kill(a0, a1),
        // info(ptr): store the caller's pid in user memory.
        syscall::SYS_INFO => {
            if space.copy_to_user(a0, &(pid as u64).to_le_bytes()) {
                0
            } else {
                syscall::EFAULT
            }
        }
        _ => syscall::dispatch(nr, a0),
    }
}
