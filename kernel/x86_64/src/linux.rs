// Linux x86_64 processes: the system calls, signals and faults of an unmodified
// static executable. Rules mirror specs/lean4/RunuxSpec/LinuxAbi.lean; the
// hardware-independent parts are in `kcore::linux`.
//
// A Linux process is a scheduler task whose kernel side always runs on the
// kernel page tables: `user_trap` loads them on entry and the program's own on
// return. Interrupts stay masked in the kernel, and only CPU 0 runs processes,
// so no closure passed to `proc` or `io` can be re-entered.
use crate::netsock;
use crate::cpu::{self, irq_disable, irq_restore, irq_save};
use crate::idt::TrapFrame;
use crate::process::{self, Fpu, FPU_INIT};
use crate::sync::Global;
use crate::uspace::{self, AddressSpace, LoadError, LINUX_BASE, USER_TOP};
use crate::{entry, frames, gdt, heap, irq, port, random, sched, seccomp, serial, time};
use kcore::seccomp::Action;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use kcore::linux::{self as abi, err_ret, errno, Delivery, Fd, FdTable, Files, Pipe, SigAction, SigState};
use kcore::ramfs::{FsError, RamFs, MAX_FILE};
use kcore::{signal, usermem};

#[path = "linux_fd.rs"]
mod fd;
#[path = "linux_dir.rs"]
mod dir;
pub use dir::fs_nodes;

const MAX_FILES: usize = 32;
const MAX_PIPES: usize = 8;
const CONSOLE: usize = 1024;
const CHUNK: usize = 512;
const PATH_MAX: usize = 128;
/// Total bytes of `execve` argument and environment strings, and their number.
const ARG_BYTES: usize = 1024;
const ARG_COUNT: usize = 16;
/// Files and directories the in-memory filesystem may hold.
const MAX_NODES: usize = 32;
const HEAP_HEADROOM: usize = 256 << 10;
const MMAP_LO: u64 = 0x1000_0000;
/// The heap of `brk`, above any image and below the `mmap` area.
const BRK_BASE: u64 = 0x0800_0000;
const MMAP_HI: u64 = 0x3000_0000;
const MMAP_MAX: u64 = 64 << 20;
const PAGE: u64 = frames::PAGE;

pub mod syslog;
pub mod pagecache;

type Sys = Result<u64, u64>;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Free,
    Running,
    /// Ended, waiting for the parent; holds the `wait4` status.
    Zombie(u32),
}

#[derive(Clone, Copy)]
struct Proc {
    state: State,
    parent: Option<usize>,
    space: Option<AddressSpace>,
    fds: FdTable,
    signals: SigState,
    /// `wait4` status of the last process that left this slot.
    last_status: u32,
    /// Program break; 0 until `brk` first moves it.
    brk: u64,
    /// Working directory and umask.
    fsctx: dir::FsContext,
    /// `RLIMIT_*` as (current, maximum); inherited by fork and kept by execve.
    rlimits: [[u64; 2]; NRLIMIT],
    /// Address of the registered `rseq` area, 0 if none.
    rseq: u64,
    /// The program image of the process, the target of /proc/self/exe; only
    /// for a program given to `spawn` (and kept across re-exec of itself).
    exe: Option<&'static [u8]>,
}

const NRLIMIT: usize = 16;
const RLIM_INFINITY: u64 = u64::MAX;
const RLIMITS: [[u64; 2]; NRLIMIT] = {
    let mut l = [[RLIM_INFINITY; 2]; NRLIMIT];
    l[3] = [8 << 20, RLIM_INFINITY]; // RLIMIT_STACK
    l[4] = [0, RLIM_INFINITY]; // RLIMIT_CORE
    l[6] = [4096, 4096]; // RLIMIT_NPROC: the task table
    l[7] = [abi::MAX_FDS as u64; 2]; // RLIMIT_NOFILE: the descriptor table
    l[8] = [64 << 10, 64 << 10]; // RLIMIT_MEMLOCK
    l
};

const EMPTY: Proc = Proc {
    state: State::Free,
    parent: None,
    space: None,
    fds: FdTable::EMPTY,
    signals: SigState::new(),
    last_status: 0,
    brk: 0,
    fsctx: dir::FsContext::ROOT,
    rlimits: RLIMITS,
    rseq: 0,
    exe: None,
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Console,
    Null,
    Zero,
    /// A `RamFs` handle and the `open` flags.
    File { handle: usize, flags: u64 },
    PipeRead(usize),
    PipeWrite(usize),
    /// The one UDP socket (`netsock`).
    Udp,
    /// `/dev/kmsg`: the next record to read and the `open` flags.
    Kmsg { next: u64, flags: u64 },
    /// /dev/random and /dev/urandom (`random`).
    Random,
}

struct Io {
    files: Files<Kind, MAX_FILES>,
    /// Access mode and status flags (`F_GETFL`) of each open-file description.
    status: [u64; MAX_FILES],
    /// Receive timeout (`SO_RCVTIMEO`) of each UDP open-file description, in
    /// nanoseconds; 0 waits for ever.
    rcvtimeo: [u64; MAX_FILES],
    pipes: [Pipe; MAX_PIPES],
    fs: Option<RamFs>,
    /// File pages that private mappings share (`pagecache`).
    cache: pagecache::Cache,
    console: [u8; CONSOLE],
    console_len: usize,
}

static TABLE: Global<[Proc; sched::MAX_TASKS]> = Global::new([EMPTY; sched::MAX_TASKS]);
/// The registers a new task enters ring 3 with.
static START: Global<[Option<(TrapFrame, Fpu)>; sched::MAX_TASKS]> = Global::new([None; sched::MAX_TASKS]);
static IO: Global<Io> = Global::new(Io {
    files: Files::new(),
    status: [0; MAX_FILES],
    rcvtimeo: [0; MAX_FILES],
    pipes: [const { Pipe::new() }; MAX_PIPES],
    fs: None,
    cache: pagecache::Cache::new(),
    console: [0; CONSOLE],
    console_len: 0,
});
static TSC_PER_SECOND: AtomicU64 = AtomicU64::new(0);
static TSC_BOOT: AtomicU64 = AtomicU64::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// System calls served, by either entry.
pub static SYSCALLS: AtomicU64 = AtomicU64::new(0);
pub static PREEMPTIONS: AtomicU64 = AtomicU64::new(0);

fn proc<R>(pid: usize, f: impl FnOnce(&mut Proc) -> R) -> R {
    let flags = irq_save();
    // SAFETY: interrupts are masked on the only CPU that runs processes; `f`
    // does not yield or call `proc`, so this is the only reference.
    let r = f(unsafe { &mut (*TABLE.as_ptr())[pid] });
    irq_restore(flags);
    r
}

fn io<R>(f: impl FnOnce(&mut Io) -> R) -> R {
    let flags = irq_save();
    // SAFETY: as in `proc`; `f` does not yield or call `io`.
    let r = f(unsafe { &mut *IO.as_ptr() });
    irq_restore(flags);
    r
}

fn set_start(pid: usize, value: Option<(TrapFrame, Fpu)>) {
    // SAFETY: interrupts are masked and only the new task reads its slot.
    unsafe { (*START.as_ptr())[pid] = value };
}

/// FS base each new process starts with.
use crate::sched::MAX_TASKS;

static START_FS: Global<[u64; MAX_TASKS]> = Global::new([0; MAX_TASKS]);

fn set_start_fs(pid: usize, base: u64) {
    // SAFETY: interrupts are masked and only the new task reads its slot.
    unsafe { (*START_FS.as_ptr())[pid] = base };
}

/// Calibrate the clock. Call once before the first process.
pub fn init() {
    // A delay (port exits, a busy host) only lengthens an interval, so the
    // shortest one is closest to 10 ms.
    let mut shortest = u64::MAX;
    for _ in 0..5 {
        let start = cpu::rdtsc();
        time::pit_wait_10ms();
        shortest = shortest.min(cpu::rdtsc() - start);
    }
    TSC_PER_SECOND.store((shortest * 100).max(1), Ordering::Relaxed);
    TSC_BOOT.store(cpu::rdtsc(), Ordering::Relaxed);
    EPOCH.store(time::rtc_unix_seconds(), Ordering::Relaxed);
}

/// (seconds, nanoseconds) since `init`.
fn monotonic() -> (u64, u64) {
    let hz = TSC_PER_SECOND.load(Ordering::Relaxed).max(1);
    let ticks = cpu::rdtsc().wrapping_sub(TSC_BOOT.load(Ordering::Relaxed));
    let nanos = (u128::from(ticks % hz) * 1_000_000_000 / u128::from(hz)) as u64;
    (ticks / hz, nanos)
}

/// Create the in-memory filesystem with `/tmp` and an executable at
/// `/bin/name`. False if it does not fit.
pub fn install(name: &str, program: &[u8]) -> bool {
    io(|io| {
        let fs = io.fs.get_or_insert_with(RamFs::new);
        let _ = (fs.mkdir("/tmp"), fs.mkdir("/bin"));
        let mut path = [0u8; PATH_MAX];
        let full = [b"/bin/".as_slice(), name.as_bytes()];
        let mut len = 0;
        for part in full {
            let Some(slot) = path.get_mut(len..len + part.len()) else {
                return false;
            };
            slot.copy_from_slice(part);
            len += part.len();
        }
        // Both parts are UTF-8.
        let path = core::str::from_utf8(&path[..len]).unwrap_or("");
        let _ = fs.create(path);
        let Ok(h) = fs.open(path) else {
            return false;
        };
        let written = fs.truncate(h).is_ok() && fs.write(h, program) == Ok(program.len());
        pagecache::changed(io, h);
        let fs = io.fs.get_or_insert_with(RamFs::new);
        fs.close(h).is_ok() && written
    })
}

// ---- process life cycle ------------------------------------------------

fn initial_frame(entry: u64, sp: u64) -> TrapFrame {
    TrapFrame {
        r15: 0, r14: 0, r13: 0, r12: 0, r11: 0, r10: 0, r9: 0, r8: 0,
        rbp: 0, rdi: 0, rsi: 0, rdx: 0, rcx: 0, rbx: 0, rax: 0,
        vector: 0,
        error: 0,
        rip: entry,
        cs: 0x23,
        rflags: 0x202,
        rsp: sp,
        ss: 0x1B,
    }
}

/// Discard the in-memory filesystem. False while a process holds a file.
pub fn reset_fs() -> bool {
    io(|io| {
        let held = io.files.any(|k| matches!(k, Kind::File { .. }));
        if !held {
            io.fs = None;
        }
        !held
    })
}

/// Start a static Linux executable with `args`; descriptors 0..=2 are the
/// console. Returns Ok(None) when no task slot or file is free.
pub fn spawn(elf: &'static [u8], args: &[&[u8]]) -> Result<Option<usize>, LoadError> {
    let (space, entry, sp) = uspace::load_linux(elf, args, &[])?;
    let flags = irq_save();
    let pid = io(|io| {
        let console = io.files.open(Kind::Console)?;
        io.status[console] = O_RDWR;
        Some(console)
    })
    .and_then(|console| {
        let pid = sched::spawn_in(start, sched::kernel_cr3());
        if pid.is_none() {
            io(|io| io.files.release(console));
        }
        pid.map(|pid| (pid, console))
    });
    match pid {
        Some((pid, console)) => {
            process::forget(pid);
            let mut fds = FdTable::EMPTY;
            for i in 0..3 {
                if i > 0 {
                    io(|io| io.files.retain(console));
                }
                fds.insert(Fd { file: console, cloexec: false });
            }
            set_start(pid, Some((initial_frame(entry, sp), FPU_INIT)));
            proc(pid, |p| *p = Proc { state: State::Running, space: Some(space), fds, exe: Some(elf), ..EMPTY });
        }
        None => space.destroy(),
    }
    irq_restore(flags);
    Ok(pid.map(|p| p.0))
}

/// First code of a process's task: leave for ring 3.
fn start() {
    irq_disable();
    let pid = sched::current_id();
    // SAFETY: interrupts are off and only this task takes its slot.
    let start = unsafe { (*START.as_ptr())[pid].take() };
    let (Some((frame, fpu)), Some(space)) = (start, proc(pid, |p| p.space)) else {
        return;
    };
    // SAFETY: the space maps the kernel image, which holds this code, stack,
    // the GDT and `frame`.
    unsafe { cpu::enter_user_cr3(space.cr3()) };
    // Taken, so that a later program in this slot starts from zero.
    // SAFETY: interrupts are off and only this task takes its slot.
    let fs = unsafe { core::mem::take(&mut (*START_FS.as_ptr())[pid]) };
    gdt::load_user_fs();
    sched::set_fs(fs);
    // SAFETY: interrupts are off, this task's address space and kernel stack are
    // loaded, and `frame` is a ring-3 frame.
    unsafe { gdt::resume_user(&frame, fpu.0.as_ptr()) };
}

pub fn is_current() -> bool {
    proc(sched::current_id(), |p| p.state == State::Running)
}

pub fn is_running(pid: usize) -> bool {
    proc(pid, |p| p.state == State::Running)
}

/// `wait4` status of the last process that ran in slot `pid`.
pub fn last_status(pid: usize) -> u32 {
    proc(pid, |p| p.last_status)
}

/// What processes have written to the console since `clear_console`.
pub fn console(out: &mut [u8]) -> usize {
    io(|io| {
        let n = out.len().min(io.console_len);
        out[..n].copy_from_slice(&io.console[..n]);
        n
    })
}

pub fn clear_console() {
    io(|io| io.console_len = 0);
}

/// Open-file descriptions in use.
pub fn open_files() -> usize {
    io(|io| io.files.count())
}

fn drop_file(file: usize) {
    io(|io| {
        let last = io.files.release(file);
        if last.is_some() {
            io.status[file] = 0;
            io.rcvtimeo[file] = 0;
        }
        if let Some(Kind::File { handle, .. }) = last {
            pagecache::closed(&mut io.cache, handle);
            if let Some(fs) = io.fs.as_mut() {
                let _ = fs.close(handle);
            }
        }
    });
}

/// Close everything, free the address space, orphan the children and either
/// become a zombie for the parent or free the slot. Returns true for a zombie.
fn release(pid: usize, status: u32) -> bool {
    let (fds, space, parent) = proc(pid, |p| {
        p.last_status = status;
        (core::mem::replace(&mut p.fds, FdTable::EMPTY), p.space.take(), p.parent)
    });
    fds.0.iter().flatten().for_each(|fd| drop_file(fd.file));
    seccomp::exit(pid);
    if let Some(space) = space {
        space.destroy();
    }
    for child in 1..sched::MAX_TASKS {
        let dead = proc(child, |c| {
            if c.parent != Some(pid) || c.state == State::Free {
                return false;
            }
            c.parent = None;
            let dead = matches!(c.state, State::Zombie(_));
            if dead {
                c.state = State::Free;
            }
            dead
        });
        if dead {
            sched::reap(child);
        }
    }
    proc(pid, |p| p.state = parent.map_or(State::Free, |_| State::Zombie(status)));
    if let Some(parent) = parent {
        proc(parent, |p| p.signals.send(abi::SIGCHLD));
    }
    parent.is_some()
}

/// End the current process. Never returns; called with IF clear, on the kernel
/// page tables.
fn terminate(status: u32) -> ! {
    if release(sched::current_id(), status) {
        sched::exit_zombie()
    } else {
        sched::exit_current()
    }
}

/// Kill every Linux process (used when a test ends or times out).
pub fn abort_all() {
    let flags = irq_save();
    for pid in 1..sched::MAX_TASKS {
        if is_running(pid) && pid != sched::current_id() {
            proc(pid, |p| p.parent = None);
            sched::cancel(pid, false);
            release(pid, abi::signal_status(abi::SIGKILL));
        }
    }
    irq_restore(flags);
}

// ---- traps -------------------------------------------------------------

/// Every trap from ring 3, with interrupts off, on the task's kernel stack.
/// Returns true if the frame may be resumed with `sysretq`.
pub fn user_trap(f: &mut TrapFrame) -> bool {
    if f.vector == entry::VECTOR {
        if let Some(sysret) = fast_call(f) {
            return sysret;
        }
    }
    // SAFETY: the kernel tables map the kernel image, this code and stack
    // included, at the same addresses as the process's tables.
    unsafe { cpu::leave_user_cr3(sched::kernel_cr3()) };
    let pid = sched::current_id();
    match f.vector {
        entry::VECTOR => system_call(pid, f),
        // `int 0x80` is the 32-bit Linux ABI, which is not provided; seccomp
        // filters still see it, with the i386 arch, as on Linux.
        0x80 => {
            let a = [f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.rbp].map(|r| r & 0xffff_ffff);
            f.rax = match seccomp::enter(pid, f.rax, a, f.rip, kcore::seccomp::AUDIT_ARCH_I386) {
                Action::Allow => err_ret(errno::ENOSYS),
                Action::Return(v) => v,
                Action::Kill(sig) => terminate(abi::signal_status(sig)),
            }
        }
        32 => {
            irq::on_timer();
            irq::eoi(32);
            PREEMPTIONS.fetch_add(1, Ordering::Relaxed);
            sched::on_tick(true);
        }
        33..=47 => irq::eoi(f.vector as u8),
        14 if f.error & 3 == 3 && space(pid).break_cow(cpu::read_cr2()).is_some() => {}
        2 | 8 | 18 => crate::idt::fatal(f),
        0..=31 => {
            // `int3` goes through a kernel-only gate, so from ring 3 it raises
            // a protection fault naming vector 3: still a breakpoint to Linux.
            let sig = match f.vector {
                13 if f.error == (3 << 3 | 2) => abi::SIGTRAP,
                0 | 16 | 19 => abi::SIGFPE,
                1 | 3 => abi::SIGTRAP,
                6 => abi::SIGILL,
                _ => abi::SIGSEGV,
            };
            serial::print_level(
                kcore::klog::WARNING,
                format_args!("[INFO] linux pid {} signal {}: vector={} rip={:#x}\n", pid, sig, f.vector, f.rip),
            );
            terminate(abi::signal_status(sig));
        }
        _ => {
            kprintln!("[PANIC] unexpected vector {} from ring 3", f.vector);
            port::qemu_exit(0x11)
        }
    }
    deliver(pid, f);
    if !usermem::sys_return_ok(LINUX_BASE, USER_TOP, f.rip, f.rsp) {
        kprintln!("[INFO] linux pid {} killed: bad return rip={:#x} rsp={:#x}", pid, f.rip, f.rsp);
        terminate(abi::signal_status(abi::SIGSEGV));
    }
    // SAFETY: as in `start`; `execve` may have replaced the space.
    unsafe { cpu::enter_user_cr3(space(pid).cr3()) };
    abi::sysret_ok(LINUX_BASE, USER_TOP, f.rip, f.rcx, f.rflags, f.r11)
}

/// Calls that only read the process table, served on the process's own page
/// tables. Everything they touch (the process and scheduler tables, the
/// seccomp modes, this code and the kernel stack) is in the kernel image,
/// which every address space maps below `LINUX_BASE` (linker.ld asserts it),
/// so the two CR3 loads of the full path, most of the cost of such a call,
/// are skipped. None, with nothing changed, when seccomp or a signal has work
/// to do or the return is not plain: the full path then handles the call.
/// Every other call pays only the first comparison.
#[inline(always)]
fn fast_call(f: &mut TrapFrame) -> Option<bool> {
    if !matches!(f.rax, 39 | 110 | 102 | 104 | 107 | 108) {
        return None;
    }
    fast_value(f)
}

#[inline(never)]
fn fast_value(f: &mut TrapFrame) -> Option<bool> {
    let pid = sched::current_id();
    if !seccomp::disabled(pid) {
        return None;
    }
    let (signal, parent) = proc(pid, |p| (p.signals.kill_pending() || p.signals.peek().is_some(), p.parent));
    if signal || !usermem::sys_return_ok(LINUX_BASE, USER_TOP, f.rip, f.rsp) {
        return None;
    }
    // The same values as `system_call`.
    f.rax = match f.rax {
        39 => pid as u64,
        110 => parent.unwrap_or(0) as u64,
        _ => 0, // 102, 104, 107, 108: one user, root
    };
    SYSCALLS.fetch_add(1, Ordering::Relaxed);
    Some(abi::sysret_ok(LINUX_BASE, USER_TOP, f.rip, f.rcx, f.rflags, f.r11))
}

fn space(pid: usize) -> AddressSpace {
    match proc(pid, |p| p.space) {
        Some(space) => space,
        None => terminate(abi::signal_status(abi::SIGKILL)),
    }
}

fn system_call(pid: usize, f: &mut TrapFrame) {
    SYSCALLS.fetch_add(1, Ordering::Relaxed);
    let (nr, a) = (f.rax, [f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9]);
    match seccomp::enter(pid, nr, a, f.rip, kcore::seccomp::AUDIT_ARCH_X86_64) {
        Action::Allow => {}
        Action::Return(v) => {
            f.rax = v;
            return;
        }
        Action::Kill(sig) => terminate(abi::signal_status(sig)),
    }
    let result = match nr {
        0 => read(pid, a[0], a[1], a[2]),
        1 => write(pid, a[0], a[1], a[2]),
        2 => open(pid, a[0], a[1]),
        3 => close(pid, a[0]),
        5 => fstat(pid, a[0], a[1]),
        8 => lseek(pid, a[0], a[1], a[2]),
        9 => mmap(pid, a[1], a[2], a[3], a[4], a[5]),
        11 => munmap(pid, a[0], a[1]),
        40 => sendfile(pid, a[0], a[1]),
        14 => sigprocmask(pid, a[0], a[1], a[2], a[3]),
        201 => time(pid, a[0]),
        267 => dir::readlinkat(pid, a[0], a[1], a[2], a[3]),
        273 => set_robust_list(a[0], a[1]),
        302 => prlimit64(pid, a[0], a[1], a[2], a[3]),
        334 => rseq(pid, a[0], a[1], a[2], a[3]),
        13 => sigaction(pid, a[0], a[1], a[2], a[3]),
        15 => {
            sigreturn(pid, f);
            return;
        }
        22 => pipe(pid, a[0], 0),
        32 => fd::dup(pid, a[0]),
        33 => fd::dup2(pid, a[0], a[1]),
        72 => fd::fcntl(pid, a[0], a[1], a[2]),
        292 => fd::dup3(pid, a[0], a[1], a[2]),
        24 => {
            sched::yield_now();
            cpu::irq_window();
            Ok(0)
        }
        39 => Ok(pid as u64),
        7 => fd::poll(pid, a[0], a[1], a[2]),
        10 => mprotect(pid, a[0], a[1], a[2]),
        12 => Ok(brk(pid, a[0])),
        // No terminals: every descriptor is "not a tty".
        16 => Err(errno::ENOTTY),
        20 => writev(pid, a[0], a[1], a[2]),
        41 => socket(pid, a[0], a[1]),
        44 => sendto(pid, a[0], a[1], a[2], a[4], a[5]),
        54 => setsockopt(pid, a[0], a[1], a[2], a[3], a[4]),
        45 => recvfrom(pid, a[0], a[1], a[2], a[4], a[5]),
        49 => bind(pid, a[0], a[1], a[2]),
        56 => clone(pid, a[0], a[1], a[2], a[3], f),
        57 => fork(pid, f),
        63 => uname(pid, a[0]),
        // One user: root.
        102 | 104 | 107 | 108 => Ok(0),
        103 => syslog::syslog(pid, a[0], a[1], a[2]),
        105 | 106 => {
            if a[0] == 0 {
                Ok(0)
            } else {
                Err(errno::EPERM)
            }
        }
        157 => seccomp::prctl(pid, &space(pid), a),
        158 => arch_prctl(pid, a[0], a[1]),
        317 => seccomp::seccomp(pid, &space(pid), a[0], a[1], a[2]),
        218 => Ok(pid as u64),
        59 => match execve(pid, a[0], a[1], a[2], f) {
            Ok(()) => return,
            Err(e) => Err(e),
        },
        60 | 231 => terminate(abi::exit_status(a[0])),
        61 => wait4(pid, a[0], a[1], a[2], a[3]),
        62 => kill(a[0], a[1]),
        110 => Ok(proc(pid, |p| p.parent).unwrap_or(0) as u64),
        228 => clock_gettime(pid, a[0], a[1]),
        257 => dir::openat(pid, a[0], a[1], a[2]),
        4 | 6 => dir::newfstatat(pid, u64::from(AT_FDCWD), a[0], a[1], 0),
        21 => dir::faccessat(pid, u64::from(AT_FDCWD), a[0], a[1]),
        79 => dir::getcwd(pid, a[0], a[1]),
        80 => dir::chdir(pid, a[0]),
        83 => dir::mkdirat(pid, u64::from(AT_FDCWD), a[0]),
        84 => dir::unlinkat(pid, u64::from(AT_FDCWD), a[0], 0x200),
        87 => dir::unlinkat(pid, u64::from(AT_FDCWD), a[0], 0),
        95 => dir::umask(pid, a[0]),
        217 => dir::getdents64(pid, a[0], a[1], a[2]),
        258 => dir::mkdirat(pid, a[0], a[1]),
        262 => dir::newfstatat(pid, a[0], a[1], a[2], a[3]),
        263 => dir::unlinkat(pid, a[0], a[1], a[2]),
        269 => dir::faccessat(pid, a[0], a[1], a[2]),
        280 => dir::utimensat(pid, a[0], a[1]),
        293 => pipe(pid, a[0], a[1]),
        318 => random::getrandom(space(pid), a[0], a[1], a[2], || interrupted(pid)),
        _ => {
            if TRACE_UNKNOWN.load(Ordering::Relaxed) {
                kprintln!("[INFO] unknown system call {}", nr);
            }
            Err(errno::ENOSYS)
        }
    };
    match result {
        Ok(v) => f.rax = v,
        Err(RESTART) => {
            // Re-execute the two-byte `syscall` (rax still holds the number)
            // after the handler, or report EINTR without SA_RESTART.
            let restart = proc(pid, |p| p.signals.peek().is_some_and(|a| a.flags & abi::SA_RESTART != 0));
            if restart {
                f.rip -= 2;
            } else {
                f.rax = err_ret(errno::EINTR);
            }
        }
        Err(e) => f.rax = err_ret(e),
    }
}

/// Log unimplemented calls while a foreign program is being brought up.
pub static TRACE_UNKNOWN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Internal: a signal interrupted a blocked call. Not a Linux errno.
const RESTART: u64 = 512;

/// Between chunks of a long request: let others run; true if a signal waits.
fn interrupted(pid: usize) -> bool {
    sched::yield_now();
    cpu::irq_window();
    proc(pid, |p| p.signals.peek().is_some())
}

/// Give up the CPU while a call cannot progress.
fn block(pid: usize) -> Result<(), u64> {
    if proc(pid, |p| p.signals.kill_pending()) {
        terminate(abi::signal_status(abi::SIGKILL));
    }
    if proc(pid, |p| p.signals.peek().is_some()) {
        return Err(RESTART);
    }
    sched::yield_now();
    // Lets the timer tick even when every task is blocked in the kernel.
    cpu::irq_window();
    Ok(())
}

// ---- what a C library asks for at start ---------------------------------

fn mprotect(pid: usize, addr: u64, len: u64, prot: u64) -> Sys {
    if addr % PAGE != 0 || prot > 7 {
        return Err(errno::EINVAL);
    }
    if len == 0 {
        return Ok(0);
    }
    let (write, exec) = (prot & 2 != 0, prot & 4 != 0);
    if write && exec {
        return Err(errno::EACCES);
    }
    if !usermem::range_ok(LINUX_BASE, USER_TOP, addr, len) {
        return Err(errno::ENOMEM);
    }
    if space(pid).restrict(addr, len.div_ceil(PAGE), prot != 0, write, exec) {
        Ok(0)
    } else {
        Err(errno::ENOMEM)
    }
}

/// Returns the break, moved to `to` if that is possible.
fn brk(pid: usize, to: u64) -> u64 {
    let old = match proc(pid, |p| p.brk) {
        0 => BRK_BASE,
        b => b,
    };
    if !(BRK_BASE..=MMAP_LO).contains(&to) {
        return old;
    }
    let (have, want) = (old.next_multiple_of(PAGE), to.next_multiple_of(PAGE));
    let space = space(pid);
    if want > have {
        let pages = (want - have) / PAGE;
        if space.map_region(have, want, pages, true, true, false).is_none() {
            return old;
        }
    } else if have > want {
        space.unmap(want, (have - want) / PAGE);
    }
    proc(pid, |p| p.brk = to);
    to
}

fn uname(pid: usize, out: u64) -> Sys {
    let mut name = [0u8; 6 * 65];
    for (i, field) in ["Linux", "runux", "6.0.0-runux", "RunuX", "x86_64", "(none)"].iter().enumerate() {
        name[i * 65..i * 65 + field.len()].copy_from_slice(field.as_bytes());
    }
    if space(pid).copy_to_user(out, &name) {
        Ok(0)
    } else {
        Err(errno::EFAULT)
    }
}

fn arch_prctl(pid: usize, code: u64, addr: u64) -> Sys {
    const SET_FS: u64 = 0x1002;
    const GET_FS: u64 = 0x1003;
    match code {
        SET_FS if addr < USER_TOP => {
            sched::set_fs(addr);
            Ok(0)
        }
        SET_FS => Err(errno::EPERM),
        GET_FS => {
            if space(pid).copy_to_user(addr, &sched::fs_base().to_le_bytes()) {
                Ok(0)
            } else {
                Err(errno::EFAULT)
            }
        }
        _ => Err(errno::EINVAL),
    }
}

fn writev(pid: usize, fd: u64, iov: u64, count: u64) -> Sys {
    if count > 64 {
        return Err(errno::EINVAL);
    }
    let mut total = 0;
    for i in 0..count {
        let mut entry = [0u8; 16];
        let at = iov.checked_add(i * 16).ok_or(errno::EFAULT)?;
        space(pid).copy_from_user(at, 16, &mut entry).ok_or(errno::EFAULT)?;
        let word = |k: usize| u64::from_le_bytes(core::array::from_fn(|b| entry[k + b]));
        let n = write(pid, fd, word(0), word(8))?;
        total += n;
        if n < word(8) {
            break;
        }
    }
    Ok(total)
}

// ---- UDP sockets -------------------------------------------------------

const AF_INET: u16 = 2;
const SOCK_DGRAM: u64 = 2;
const SOCKADDR: usize = 16;

/// `SOCK_CLOEXEC` has the value of `O_CLOEXEC`; Rust's standard library
/// always sets it. `SOCK_NONBLOCK` is refused: `recvfrom` always waits.
fn socket(pid: usize, family: u64, kind: u64) -> Sys {
    if family != u64::from(AF_INET) || kind & !O_CLOEXEC != SOCK_DGRAM {
        return Err(errno::EINVAL);
    }
    add_fd(pid, Kind::Udp, O_RDWR | (kind & O_CLOEXEC))
}

/// The `sockaddr_in` at `ptr` as (address, port).
fn sockaddr(pid: usize, ptr: u64, len: u64) -> Result<([u8; 4], u16), u64> {
    let mut raw = [0u8; SOCKADDR];
    if len < SOCKADDR as u64 {
        return Err(errno::EINVAL);
    }
    space(pid).copy_from_user(ptr, SOCKADDR as u64, &mut raw).ok_or(errno::EFAULT)?;
    if u16::from_le_bytes([raw[0], raw[1]]) != AF_INET {
        return Err(errno::EINVAL);
    }
    Ok(([raw[4], raw[5], raw[6], raw[7]], u16::from_be_bytes([raw[2], raw[3]])))
}

/// The open-file description behind `fd`, which must be the UDP socket.
fn udp_fd(pid: usize, fd: u64) -> Result<usize, u64> {
    match lookup(pid, fd)? {
        (file, Kind::Udp) => Ok(file),
        _ => Err(errno::EINVAL),
    }
}

const SOL_SOCKET: u64 = 1;
const SO_RCVTIMEO: u64 = 20;
/// Not in `kcore::linux::errno`: only `setsockopt` returns them.
const EDOM: u64 = 33;
const ENOPROTOOPT: u64 = 92;

/// `setsockopt`: only `SOL_SOCKET`/`SO_RCVTIMEO` (a `struct timeval`), which
/// Rust's `UdpSocket::set_read_timeout` sets. A zero time waits for ever, as
/// in Linux; a negative one returns at once. Other options are refused with
/// ENOPROTOOPT.
fn setsockopt(pid: usize, fd: u64, level: u64, name: u64, value: u64, len: u64) -> Sys {
    let file = udp_fd(pid, fd)?;
    if level != SOL_SOCKET || name != SO_RCVTIMEO {
        return Err(ENOPROTOOPT);
    }
    let mut raw = [0u8; 16];
    if len < raw.len() as u64 {
        return Err(errno::EINVAL);
    }
    space(pid).copy_from_user(value, raw.len() as u64, &mut raw).ok_or(errno::EFAULT)?;
    let seconds = i64::from_le_bytes(core::array::from_fn(|i| raw[i]));
    let micros = i64::from_le_bytes(core::array::from_fn(|i| raw[8 + i]));
    if !(0..1_000_000).contains(&micros) {
        return Err(EDOM);
    }
    // A negative time, as in Linux (sock_set_timeout), does not wait at all.
    let nanos = match u64::try_from(seconds) {
        Ok(s) => s.saturating_mul(1_000_000_000).saturating_add(micros as u64 * 1000),
        Err(_) => 1,
    };
    io(|io| io.rcvtimeo[file] = nanos);
    Ok(0)
}

fn bind(pid: usize, fd: u64, addr: u64, len: u64) -> Sys {
    udp_fd(pid, fd)?;
    let (_, port) = sockaddr(pid, addr, len)?;
    if netsock::bind(port) {
        Ok(0)
    } else {
        Err(errno::ENODEV)
    }
}

fn sendto(pid: usize, fd: u64, ptr: u64, len: u64, addr: u64, addr_len: u64) -> Sys {
    udp_fd(pid, fd)?;
    let (ip, port) = sockaddr(pid, addr, addr_len)?;
    let mut data = [0u8; kcore::udp::MAX_PAYLOAD];
    if len > data.len() as u64 {
        return Err(errno::EINVAL);
    }
    let n = space(pid).copy_from_user(ptr, len, &mut data).ok_or(errno::EFAULT)?;
    if netsock::send(ip, port, &data[..n]) {
        Ok(n as u64)
    } else {
        Err(errno::EINVAL)
    }
}

/// `recvfrom`: waits for a datagram, or until the `SO_RCVTIMEO` time has
/// passed (EAGAIN).
fn recvfrom(pid: usize, fd: u64, ptr: u64, len: u64, addr: u64, addr_len: u64) -> Sys {
    let file = udp_fd(pid, fd)?;
    let timeout = io(|io| io.rcvtimeo[file]);
    let nanos = || {
        let (s, ns) = monotonic();
        s.saturating_mul(1_000_000_000).saturating_add(ns)
    };
    let deadline = nanos().saturating_add(timeout);
    let mut data = [0u8; kcore::udp::MAX_PAYLOAD];
    loop {
        if let Some((peer, n)) = netsock::poll(&mut data) {
            let n = n.min(len as usize);
            let space = space(pid);
            if !space.copy_to_user(ptr, &data[..n]) {
                return Err(errno::EFAULT);
            }
            if addr != 0 {
                let mut raw = [0u8; SOCKADDR];
                raw[..2].copy_from_slice(&AF_INET.to_le_bytes());
                raw[2..4].copy_from_slice(&peer.port.to_be_bytes());
                raw[4..8].copy_from_slice(&peer.ip);
                let size = (SOCKADDR as u32).to_le_bytes();
                if !space.copy_to_user(addr, &raw) || !space.copy_to_user(addr_len, &size) {
                    return Err(errno::EFAULT);
                }
            }
            return Ok(n as u64);
        }
        if timeout != 0 && nanos() >= deadline {
            return Err(errno::EAGAIN);
        }
        block(pid)?;
    }
}

// ---- files -------------------------------------------------------------

const O_ACCMODE: u64 = 3;
const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_TRUNC: u64 = 0o1000;
const O_APPEND: u64 = 0o2000;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
/// The `open` flags an open-file description keeps (`F_GETFL`).
const O_STATUS: u64 = O_ACCMODE | O_APPEND | O_NONBLOCK;
const AT_FDCWD: u32 = -100i32 as u32;

fn fs_errno(e: FsError) -> u64 {
    match e {
        FsError::NotFound => errno::ENOENT,
        FsError::Exists => errno::EEXIST,
        FsError::NotDir => errno::ENOTDIR,
        FsError::IsDir => errno::EISDIR,
        FsError::BadFd => errno::EBADF,
        FsError::NoSpace => errno::ENOSPC,
        FsError::NotEmpty => errno::ENOTEMPTY,
        FsError::Busy => errno::EBUSY,
        FsError::TooLong => errno::ENAMETOOLONG,
        FsError::Invalid => errno::EINVAL,
    }
}

/// The description behind `fd`.
fn lookup(pid: usize, fd: u64) -> Result<(usize, Kind), u64> {
    let file = proc(pid, |p| p.fds.get(fd)).ok_or(errno::EBADF)?.file;
    let kind = io(|io| io.files.get(file)).ok_or(errno::EBADF)?;
    Ok((file, kind))
}

/// Copy the NUL-terminated string at `ptr` into `out`; returns its length.
fn user_string(space: &AddressSpace, ptr: u64, out: &mut [u8]) -> Result<usize, u64> {
    for (i, slot) in out.iter_mut().enumerate() {
        let at = ptr.checked_add(i as u64).ok_or(errno::EFAULT)?;
        let mut b = [0];
        space.copy_from_user(at, 1, &mut b).ok_or(errno::EFAULT)?;
        if b[0] == 0 {
            return Ok(i);
        }
        *slot = b[0];
    }
    Err(errno::ENAMETOOLONG)
}

/// The absolute form of the path at `ptr`, relative to the working directory.
fn user_path(pid: usize, ptr: u64, out: &mut [u8; PATH_MAX]) -> Result<&str, u64> {
    let mut raw = [0u8; PATH_MAX];
    let n = user_string(&space(pid), ptr, &mut raw)?;
    dir::resolve(pid, &raw[..n], out)
}

/// A new description of `kind` with the `open` flags `flags`, at the lowest
/// free descriptor.
fn add_fd(pid: usize, kind: Kind, flags: u64) -> Result<u64, u64> {
    let cloexec = flags & O_CLOEXEC != 0;
    let file = io(|io| {
        let file = io.files.open(kind);
        match (file, kind, io.fs.as_mut()) {
            (None, Kind::File { handle, .. }, Some(fs)) => {
                let _ = fs.close(handle);
            }
            (Some(file), _, _) => io.status[file] = flags & O_STATUS,
            _ => {}
        }
        file
    })
    .ok_or(errno::ENFILE)?;
    match proc(pid, |p| p.fds.insert(Fd { file, cloexec })) {
        Some(fd) => Ok(fd as u64),
        None => {
            drop_file(file);
            Err(errno::EMFILE)
        }
    }
}

fn open(pid: usize, path: u64, flags: u64) -> Sys {
    let mut buf = [0u8; PATH_MAX];
    open_path(pid, user_path(pid, path, &mut buf)?, flags)
}

fn open_path(pid: usize, path: &str, flags: u64) -> Sys {
    dir::check_open_flags(flags)?;
    if flags & O_ACCMODE == O_ACCMODE {
        return Err(errno::EINVAL);
    }
    let kind = match path {
        "/dev/kmsg" => syslog::open_kmsg(flags),
        "/dev/null" => Kind::Null,
        "/dev/zero" => Kind::Zero,
        "/dev/random" | "/dev/urandom" => Kind::Random,
        _ => io(|io| {
            let fs = io.fs.get_or_insert_with(RamFs::new);
            if flags & O_CREAT != 0 {
                // A full store still opens the files it already has.
                let full = fs.node_count() >= MAX_NODES || !heap_has(0);
                let created = if full {
                    match fs.open(path) {
                        Ok(h) => fs.close(h).and(Err(FsError::Exists)),
                        Err(FsError::NotFound) => Err(FsError::NoSpace),
                        Err(e) => Err(e),
                    }
                } else {
                    fs.create(path)
                };
                match created {
                    Ok(()) => {}
                    Err(FsError::Exists) if flags & O_EXCL == 0 => {}
                    Err(e) => return Err(fs_errno(e)),
                }
            }
            let handle = dir::open_node(fs, path, flags)?;
            if flags & O_TRUNC != 0 && flags & O_ACCMODE != 0 {
                fs.truncate(handle).map_err(fs_errno)?;
                pagecache::changed(io, handle);
            }
            Ok(Kind::File { handle, flags })
        })?,
    };
    add_fd(pid, kind, flags)
}

/// Whether calls on `file` return EAGAIN instead of waiting.
fn nonblocking(file: usize) -> bool {
    io(|io| io.status[file] & O_NONBLOCK != 0)
}

/// Whether `extra` bytes of file data fit while leaving the rest of the kernel
/// its share of the heap, which panics when exhausted.
fn heap_has(extra: usize) -> bool {
    heap::free_bytes() >= HEAP_HEADROOM + extra
}

fn close(pid: usize, fd: u64) -> Sys {
    let fd = proc(pid, |p| p.fds.remove(fd)).ok_or(errno::EBADF)?;
    drop_file(fd.file);
    Ok(0)
}

fn read(pid: usize, fd: u64, ptr: u64, len: u64) -> Sys {
    let (file, kind) = lookup(pid, fd)?;
    let space = space(pid);
    let mut buf = [0u8; CHUNK];
    let readable = match kind {
        Kind::File { flags, .. } | Kind::Kmsg { flags, .. } => flags & O_ACCMODE != O_WRONLY,
        Kind::PipeWrite(_) => false,
        _ => true,
    };
    if !readable {
        return Err(errno::EBADF);
    }
    if !space.check(ptr, len, true) {
        return Err(errno::EFAULT);
    }
    let mut done = 0;
    match kind {
        Kind::Console | Kind::Null => {}
        Kind::Udp => return Err(errno::EINVAL),
        Kind::Kmsg { .. } => return syslog::read_kmsg(pid, file, ptr, len),
        Kind::Random => done = random::to_user(space, ptr, len, || interrupted(pid))?,
        Kind::Zero => {
            while done < len {
                let n = (len - done).min(CHUNK as u64);
                if !space.copy_to_user(ptr + done, &buf[..n as usize]) {
                    return Err(errno::EFAULT);
                }
                done += n;
            }
        }
        Kind::File { handle, .. } => {
            while done < len {
                let want = (len - done).min(CHUNK as u64) as usize;
                let n = io(|io| io.fs.as_mut().map_or(Err(FsError::BadFd), |fs| fs.read(handle, &mut buf[..want])))
                    .map_err(fs_errno)?;
                if n == 0 {
                    break;
                }
                if !space.copy_to_user(ptr + done, &buf[..n]) {
                    return Err(errno::EFAULT);
                }
                done += n as u64;
            }
        }
        Kind::PipeRead(pipe) if len > 0 => loop {
            while done < len {
                let want = (len - done).min(CHUNK as u64) as usize;
                let n = io(|io| io.pipes[pipe].read(&mut buf[..want]));
                if n == 0 {
                    break;
                }
                if !space.copy_to_user(ptr + done, &buf[..n]) {
                    return Err(errno::EFAULT);
                }
                done += n as u64;
            }
            if done > 0 || !io(|io| io.files.any(|k| k == Kind::PipeWrite(pipe))) {
                break;
            }
            if nonblocking(file) {
                return Err(errno::EAGAIN);
            }
            block(pid)?;
        },
        Kind::PipeRead(_) | Kind::PipeWrite(_) => {}
    }
    Ok(done)
}

fn write(pid: usize, fd: u64, ptr: u64, len: u64) -> Sys {
    let (file, kind) = lookup(pid, fd)?;
    let space = space(pid);
    let writable = match kind {
        Kind::File { flags, .. } | Kind::Kmsg { flags, .. } => matches!(flags & O_ACCMODE, O_WRONLY | O_RDWR),
        Kind::PipeRead(_) => false,
        _ => true,
    };
    if !writable {
        return Err(errno::EBADF);
    }
    if !space.check(ptr, len, false) {
        return Err(errno::EFAULT);
    }
    let mut buf = [0u8; CHUNK];
    let mut done = 0;
    if matches!(kind, Kind::Null | Kind::Zero) {
        return Ok(len);
    }
    if matches!(kind, Kind::Kmsg { .. }) {
        return syslog::write_kmsg(&space, ptr, len);
    }
    if kind == Kind::Random {
        return random::mix_user(space, ptr, len);
    }
    if let Kind::File { handle, .. } = kind {
        if io(|io| io.status[file] & O_APPEND != 0) {
            io(|io| {
                let fs = io.fs.as_mut().ok_or(FsError::BadFd)?;
                let size = fs.stat(handle)?.1;
                fs.seek(handle, size)
            })
            .map_err(fs_errno)?;
        }
    }
    while done < len {
        let want = (len - done).min(CHUNK as u64) as usize;
        space.copy_from_user(ptr + done, want as u64, &mut buf).ok_or(errno::EFAULT)?;
        let chunk = &buf[..want];
        let n = match kind {
            Kind::Udp => return Err(errno::EINVAL),
            Kind::Console => {
                serial::write_bytes(chunk);
                io(|io| {
                    let n = chunk.len().min(CONSOLE - io.console_len);
                    io.console[io.console_len..io.console_len + n].copy_from_slice(&chunk[..n]);
                    io.console_len += n;
                });
                want
            }
            Kind::File { handle, .. } => {
                // A growing `Vec` may briefly need both its old and new blocks.
                if !heap_has(2 * MAX_FILE) {
                    if done > 0 {
                        break;
                    }
                    return Err(errno::ENOSPC);
                }
                let written = io(|io| {
                    let n = io.fs.as_mut().map_or(Err(FsError::BadFd), |fs| fs.write(handle, chunk));
                    pagecache::changed(io, handle);
                    n
                });
                match written {
                    Ok(n) => n,
                    Err(e) if done == 0 => return Err(fs_errno(e)),
                    Err(_) => break,
                }
            }
            Kind::PipeWrite(pipe) => {
                if !io(|io| io.files.any(|k| k == Kind::PipeRead(pipe))) {
                    proc(pid, |p| p.signals.send(abi::SIGPIPE));
                    return if done > 0 { Ok(done) } else { Err(errno::EPIPE) };
                }
                // Up to PIPE_BUF bytes go in as one piece.
                let whole = len <= abi::PIPE_SIZE as u64;
                let n = io(|io| {
                    let p = &mut io.pipes[pipe];
                    if whole && done == 0 && (p.space() as u64) < len {
                        0
                    } else {
                        p.write(chunk)
                    }
                });
                if n == 0 && nonblocking(file) {
                    return if done > 0 { Ok(done) } else { Err(errno::EAGAIN) };
                }
                if n == 0 {
                    match block(pid) {
                        Ok(()) => continue,
                        Err(e) if done == 0 => return Err(e),
                        Err(_) => break,
                    }
                }
                n
            }
            Kind::Null | Kind::Zero | Kind::Random | Kind::PipeRead(_) | Kind::Kmsg { .. } => want,
        };
        done += n as u64;
    }
    Ok(done)
}

fn fstat(pid: usize, fd: u64, out: u64) -> Sys {
    const FIFO: u32 = 0o010_000;
    const CHARACTER: u32 = 0o020_000;
    let (file, kind) = lookup(pid, fd)?;
    let stat = match kind {
        Kind::File { handle, .. } => dir::meta_stat(
            io(|io| io.fs.as_ref().map_or(Err(FsError::BadFd), |fs| fs.handle_meta(handle))).map_err(fs_errno)?,
        ),
        Kind::PipeRead(p) | Kind::PipeWrite(p) => (p as u64 + 1, 0, FIFO | 0o600),
        Kind::Console | Kind::Null | Kind::Zero | Kind::Random => (file as u64 + 1, 0, CHARACTER | 0o666),
        Kind::Kmsg { .. } => (file as u64 + 1, 0, CHARACTER | 0o644),
        Kind::Udp => (file as u64 + 1, 0, 0o140_000 | 0o666),
    };
    dir::write_stat(&space(pid), out, stat)
}

fn lseek(pid: usize, fd: u64, offset: u64, whence: u64) -> Sys {
    let (file, kind) = lookup(pid, fd)?;
    let handle = match kind {
        Kind::Kmsg { flags, .. } => return syslog::seek_kmsg(file, flags, offset, whence),
        Kind::File { handle, .. } => handle,
        Kind::Null | Kind::Zero | Kind::Random => return Ok(0),
        _ => return Err(errno::ESPIPE),
    };
    io(|io| {
        let fs = io.fs.as_mut().ok_or(errno::EBADF)?;
        let (_, size, at) = fs.stat(handle).map_err(fs_errno)?;
        let from = match whence {
            0 => 0,
            1 => at,
            2 => size,
            _ => return Err(errno::EINVAL),
        };
        let to = (from as i64).checked_add(offset as i64).and_then(|v| usize::try_from(v).ok());
        let to = to.filter(|&v| v <= MAX_FILE).ok_or(errno::EINVAL)?;
        fs.seek(handle, to).map_err(fs_errno)?;
        Ok(to as u64)
    })
}

fn pipe(pid: usize, out: u64, flags: u64) -> Sys {
    let space = space(pid);
    if flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
        return Err(errno::EINVAL);
    }
    if !space.check(out, 8, true) {
        return Err(errno::EFAULT);
    }
    let pipe = io(|io| {
        let free = (0..MAX_PIPES).find(|&i| !io.files.any(|k| k == Kind::PipeRead(i) || k == Kind::PipeWrite(i)));
        if let Some(i) = free {
            io.pipes[i].clear();
        }
        free
    })
    .ok_or(errno::ENFILE)?;
    let r = add_fd(pid, Kind::PipeRead(pipe), flags)?;
    let w = match add_fd(pid, Kind::PipeWrite(pipe), flags | O_WRONLY) {
        Ok(w) => w,
        Err(e) => {
            close(pid, r)?;
            return Err(e);
        }
    };
    let mut fds = [0u8; 8];
    fds[..4].copy_from_slice(&(r as u32).to_le_bytes());
    fds[4..].copy_from_slice(&(w as u32).to_le_bytes());
    if space.copy_to_user(out, &fds) {
        Ok(0)
    } else {
        Err(errno::EFAULT)
    }
}

// ---- memory ------------------------------------------------------------

fn mmap(pid: usize, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> Sys {
    const PROT_WRITE: u64 = 2;
    const PROT_EXEC: u64 = 4;
    const MAP_PRIVATE: u64 = 2;
    const MAP_TYPE: u64 = 3;
    const MAP_FIXED: u64 = 0x10;
    const MAP_ANONYMOUS: u64 = 0x20;
    // Private mappings only; the address hint is ignored.
    if len == 0 || offset % PAGE != 0 || flags & MAP_TYPE != MAP_PRIVATE || flags & MAP_FIXED != 0 || prot > 7 {
        return Err(errno::EINVAL);
    }
    let (write, exec) = (prot & PROT_WRITE != 0, prot & PROT_EXEC != 0);
    if write && exec {
        return Err(errno::EACCES);
    }
    let handle = if flags & MAP_ANONYMOUS != 0 {
        None
    } else {
        match lookup(pid, fd)?.1 {
            Kind::File { handle, .. } if dir::is_dir_handle(handle) => return Err(errno::ENODEV),
            Kind::File { handle, flags } if flags & O_ACCMODE != O_WRONLY => Some(handle),
            Kind::File { .. } => return Err(errno::EACCES),
            _ => return Err(errno::ENODEV),
        }
    };
    if len > MMAP_MAX {
        return Err(errno::ENOMEM);
    }
    let pages = len.div_ceil(PAGE);
    let space = space(pid);
    let Some(handle) = handle else {
        return space.map_region(MMAP_LO, MMAP_HI, pages, prot != 0, write, exec).ok_or(errno::ENOMEM);
    };
    // File pages come from the page cache, shared until written.
    let start = space.find_free(MMAP_LO, MMAP_HI, pages).ok_or(errno::ENOMEM)?;
    pagecache::map(&space, handle, start, pages, offset, (prot != 0, write, exec))?;
    Ok(start)
}

fn munmap(pid: usize, addr: u64, len: u64) -> Sys {
    if addr % PAGE != 0 || len == 0 || !usermem::range_ok(LINUX_BASE, USER_TOP, addr, len) {
        return Err(errno::EINVAL);
    }
    space(pid).unmap(addr, len.div_ceil(PAGE));
    Ok(0)
}

// ---- processes ---------------------------------------------------------

fn fork(pid: usize, f: &mut TrapFrame) -> Sys {
    let parent = proc(pid, |p| *p);
    let space = space(pid).fork().ok_or(errno::ENOMEM)?;
    let Some(child) = sched::spawn_in(start, sched::kernel_cr3()) else {
        space.destroy();
        return Err(errno::EAGAIN);
    };
    process::forget(child);
    let mut frame = *f;
    frame.rax = 0;
    // SAFETY: `trap_fpu` is the live FXSAVE area of this trap.
    set_start(child, Some((frame, unsafe { *process::trap_fpu(f) })));
    set_start_fs(child, sched::fs_base());
    io(|io| parent.fds.0.iter().flatten().for_each(|fd| io.files.retain(fd.file)));
    seccomp::fork(pid, child);
    proc(child, |c| {
        *c = Proc {
            state: State::Running,
            parent: Some(pid),
            space: Some(space),
            signals: parent.signals.forked(),
            ..parent
        }
    });
    Ok(child as u64)
}

/// `clone` with the flags a C library's `fork()` passes: a new process, never
/// a thread. The thread id is the process id. CLONE_CHILD_CLEARTID would clear
/// a word in the child's memory as it exits; no other process can see that
/// memory (it is never shared), so the request is accepted and has no effect.
fn clone(pid: usize, flags: u64, stack: u64, parent_tid: u64, child_tid: u64, f: &mut TrapFrame) -> Sys {
    const CSIGNAL: u64 = 0xFF;
    const PARENT_SETTID: u64 = 0x0010_0000;
    const CHILD_CLEARTID: u64 = 0x0020_0000;
    const CHILD_SETTID: u64 = 0x0100_0000;
    if flags & !(CSIGNAL | PARENT_SETTID | CHILD_CLEARTID | CHILD_SETTID) != 0
        || flags & CSIGNAL != abi::SIGCHLD
        || stack != 0
    {
        return Err(errno::EINVAL);
    }
    let child = fork(pid, f)?;
    let tid = (child as u32).to_le_bytes();
    // As in Linux, a bad address here is not an error of the call.
    if flags & PARENT_SETTID != 0 {
        space(pid).copy_to_user(parent_tid, &tid);
    }
    if flags & CHILD_SETTID != 0 {
        if let Some(space) = proc(child as usize, |c| c.space) {
            space.copy_to_user(child_tid, &tid);
        }
    }
    Ok(child)
}

/// The strings of a NULL-terminated pointer array, packed into `bytes`.
fn user_strings(
    space: &AddressSpace,
    array: u64,
    bytes: &mut [u8; ARG_BYTES],
    used: &mut usize,
    spans: &mut [(usize, usize); ARG_COUNT],
) -> Result<usize, u64> {
    let mut count = 0;
    while array != 0 {
        let at = array.checked_add(8 * count as u64).ok_or(errno::EFAULT)?;
        let mut word = [0; 8];
        space.copy_from_user(at, 8, &mut word).ok_or(errno::EFAULT)?;
        let ptr = u64::from_le_bytes(word);
        if ptr == 0 {
            break;
        }
        let span = spans.get_mut(count).ok_or(errno::E2BIG)?;
        let n = user_string(space, ptr, &mut bytes[*used..]).map_err(|e| {
            if e == errno::ENAMETOOLONG {
                errno::E2BIG
            } else {
                e
            }
        })?;
        *span = (*used, n);
        *used += n;
        count += 1;
    }
    Ok(count)
}

fn read_program(path: &str) -> Result<Vec<u8>, u64> {
    io(|io| {
        let fs = io.fs.as_mut().ok_or(errno::ENOENT)?;
        let handle = fs.open(path).map_err(fs_errno)?;
        let data = (|| {
            let size = fs.stat(handle)?.1;
            let mut data = Vec::new();
            data.try_reserve_exact(size).map_err(|_| FsError::NoSpace)?;
            data.resize(size, 0);
            fs.read(handle, &mut data)?;
            Ok(data)
        })();
        fs.close(handle).map_err(fs_errno)?;
        data.map_err(|e| if e == FsError::NoSpace { errno::ENOMEM } else { fs_errno(e) })
    })
}

fn execve(pid: usize, path: u64, argv: u64, envp: u64, f: &mut TrapFrame) -> Result<(), u64> {
    let old = space(pid);
    let mut buf = [0u8; PATH_MAX];
    let path = user_path(pid, path, &mut buf)?;
    let mut bytes = [0u8; ARG_BYTES];
    let mut used = 0;
    let mut spans = [[(0, 0); ARG_COUNT]; 2];
    let argc = user_strings(&old, argv, &mut bytes, &mut used, &mut spans[0])?;
    let envc = user_strings(&old, envp, &mut bytes, &mut used, &mut spans[1])?;
    let mut strings: [[&[u8]; ARG_COUNT]; 2] = [[&[]; ARG_COUNT]; 2];
    for (list, spans) in strings.iter_mut().zip(&spans) {
        for (s, &(at, n)) in list.iter_mut().zip(spans) {
            *s = &bytes[at..at + n];
        }
    }
    // /proc does not exist, but busybox re-executes itself through this path.
    let own = if path == "/proc/self/exe" { Some(proc(pid, |p| p.exe).ok_or(errno::ENOENT)?) } else { None };
    let owned;
    let program: &[u8] = match own {
        Some(image) => image,
        None => {
            owned = read_program(path)?;
            &owned
        }
    };
    let (space, entry, sp) = uspace::load_linux(program, &strings[0][..argc], &strings[1][..envc]).map_err(|e| {
        match e {
            LoadError::Elf(_) => errno::ENOEXEC,
            LoadError::OutOfMemory => errno::ENOMEM,
        }
    })?;
    // Past the point of no return.
    old.destroy();
    sched::set_fs(0);
    let closed = proc(pid, |p| {
        p.space = Some(space);
        p.brk = 0;
        p.rseq = 0;
        p.exe = own;
        p.signals.exec();
        let mut closed = FdTable::EMPTY;
        for (from, to) in p.fds.0.iter_mut().zip(closed.0.iter_mut()) {
            if from.is_some_and(|fd| fd.cloexec) {
                *to = from.take();
            }
        }
        closed
    });
    closed.0.iter().flatten().for_each(|fd| drop_file(fd.file));
    *f = TrapFrame { vector: f.vector, ..initial_frame(entry, sp) };
    // SAFETY: the live FXSAVE area of this trap.
    unsafe { *process::trap_fpu(f) = FPU_INIT };
    Ok(())
}

fn wait4(pid: usize, target: u64, status_out: u64, options: u64, rusage: u64) -> Sys {
    const WNOHANG: u64 = 1;
    const WUNTRACED: u64 = 2;
    let target = i64::from(target as i32);
    // Resource usage is not accounted, so asking for it is refused.
    if options & !(WNOHANG | WUNTRACED) != 0 || rusage != 0 {
        return Err(errno::EINVAL);
    }
    let space = space(pid);
    if status_out != 0 && !space.check(status_out, 4, true) {
        return Err(errno::EFAULT);
    }
    loop {
        let mut any = false;
        let mut dead = None;
        for child in 1..sched::MAX_TASKS {
            // There are no process groups: 0 means any child.
            if target != -1 && target != 0 && target != child as i64 {
                continue;
            }
            let (parent, state) = proc(child, |c| (c.parent, c.state));
            if parent == Some(pid) && state != State::Free {
                any = true;
                if let State::Zombie(status) = state {
                    dead = Some((child, status));
                    break;
                }
            }
        }
        if let Some((child, status)) = dead {
            if status_out != 0 && !space.copy_to_user(status_out, &status.to_le_bytes()) {
                return Err(errno::EFAULT);
            }
            proc(child, |c| {
                c.state = State::Free;
                c.parent = None;
            });
            sched::reap(child);
            return Ok(child as u64);
        }
        if !any {
            return Err(errno::ECHILD);
        }
        if options & WNOHANG != 0 {
            return Ok(0);
        }
        block(pid)?;
    }
}

fn kill(target: u64, sig: u64) -> Sys {
    let target = i64::from(target as i32);
    // No process groups.
    if sig > abi::NSIG || target <= 0 {
        return Err(errno::EINVAL);
    }
    if target >= sched::MAX_TASKS as i64 {
        return Err(errno::ESRCH);
    }
    proc(target as usize, |p| match p.state {
        State::Free => Err(errno::ESRCH),
        State::Zombie(_) => Ok(0),
        State::Running => {
            p.signals.send(sig);
            Ok(0)
        }
    })
}

fn clock_gettime(pid: usize, clock: u64, out: u64) -> Sys {
    let (mut seconds, nanos) = monotonic();
    match clock {
        0 => seconds += EPOCH.load(Ordering::Relaxed),
        1 | 4 | 7 => {}
        _ => return Err(errno::EINVAL),
    }
    let mut ts = [0u8; 16];
    ts[..8].copy_from_slice(&seconds.to_le_bytes());
    ts[8..].copy_from_slice(&nanos.to_le_bytes());
    if space(pid).copy_to_user(out, &ts) {
        Ok(0)
    } else {
        Err(errno::EFAULT)
    }
}

/// sendfile(2): the answer of a file that cannot be spliced, EINVAL, after the
/// descriptors are checked; callers (cat, cp) then use read and write, as they
/// do on Linux for pipes and for filesystems without splice support.
fn sendfile(pid: usize, out_fd: u64, in_fd: u64) -> Sys {
    let (_, out_kind) = lookup(pid, out_fd)?;
    let (_, in_kind) = lookup(pid, in_fd)?;
    let _ = (out_kind, in_kind);
    Err(errno::EINVAL)
}

/// time(2): seconds since the epoch.
fn time(pid: usize, out: u64) -> Sys {
    let seconds = monotonic().0 + EPOCH.load(Ordering::Relaxed);
    if out != 0 && !space(pid).copy_to_user(out, &seconds.to_le_bytes()) {
        return Err(errno::EFAULT);
    }
    Ok(seconds)
}

/// set_robust_list(2): the list is walked when a thread exits holding a
/// futex; there are no futexes and no threads, so only the arguments are
/// checked (the size of `struct robust_list_head` is 24).
fn set_robust_list(_head: u64, len: u64) -> Sys {
    if len != 24 {
        return Err(errno::EINVAL);
    }
    Ok(0)
}

/// prlimit(2) on the calling process (pid 0 or its own).
fn prlimit64(pid: usize, target: u64, resource: u64, new: u64, old: u64) -> Sys {
    if target != 0 && target != pid as u64 {
        return Err(errno::ESRCH);
    }
    let r = usize::try_from(resource).ok().filter(|&r| r < NRLIMIT).ok_or(errno::EINVAL)?;
    let space = space(pid);
    let mut wanted = None;
    if new != 0 {
        let mut b = [0u8; 16];
        space.copy_from_user(new, 16, &mut b).ok_or(errno::EFAULT)?;
        let [cur, max] = words(&b);
        if cur > max {
            return Err(errno::EINVAL);
        }
        wanted = Some([cur, max]);
    }
    let was = proc(pid, |p| p.rlimits[r]);
    if old != 0 {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&was[0].to_le_bytes());
        b[8..].copy_from_slice(&was[1].to_le_bytes());
        if !space.copy_to_user(old, &b) {
            return Err(errno::EFAULT);
        }
    }
    // The only user is root: the maximum may be raised, but not past what the
    // kernel has room for.
    if let Some(w) = wanted {
        if r == 7 && w[0] > abi::MAX_FDS as u64 {
            return Err(errno::EPERM);
        }
        proc(pid, |p| p.rlimits[r] = w);
    }
    Ok(0)
}

/// rseq(2): there is one CPU and no migration, so the area only needs the
/// CPU number once at registration.
fn rseq(pid: usize, area: u64, len: u64, flags: u64, _sig: u64) -> Sys {
    const UNREGISTER: u64 = 1;
    const MIN_LEN: u64 = 32;
    if flags & !UNREGISTER != 0 {
        return Err(errno::EINVAL);
    }
    let current = proc(pid, |p| p.rseq);
    if flags & UNREGISTER != 0 {
        if current != area || len < MIN_LEN {
            return Err(errno::EINVAL);
        }
        proc(pid, |p| p.rseq = 0);
        return Ok(0);
    }
    if current != 0 {
        return Err(if current == area { errno::EBUSY } else { errno::EINVAL });
    }
    if area % 32 != 0 || len < MIN_LEN {
        return Err(errno::EINVAL);
    }
    // cpu_id_start = cpu_id = 0, rseq_cs = 0 (the first 24 bytes).
    if !space(pid).copy_to_user(area, &[0u8; 24]) {
        return Err(errno::EFAULT);
    }
    proc(pid, |p| p.rseq = area);
    Ok(0)
}

/// rt_sigprocmask(2).
fn sigprocmask(pid: usize, how: u64, set: u64, old: u64, size: u64) -> Sys {
    if size != 8 {
        return Err(errno::EINVAL);
    }
    let space = space(pid);
    let mut new = [0u8; 8];
    if set != 0 {
        space.copy_from_user(set, 8, &mut new).ok_or(errno::EFAULT)?;
    }
    let new = u64::from_le_bytes(new);
    let was = proc(pid, |p| p.signals.blocked);
    if set != 0 {
        let blocked = match how {
            0 => was | new,
            1 => was & !new,
            2 => new,
            _ => return Err(errno::EINVAL),
        };
        proc(pid, |p| p.signals.blocked = abi::blockable(blocked));
    }
    if old != 0 && !space.copy_to_user(old, &was.to_le_bytes()) {
        return Err(errno::EFAULT);
    }
    Ok(0)
}

// ---- signals -----------------------------------------------------------

fn words<const N: usize>(bytes: &[u8]) -> [u64; N] {
    let mut out = [0; N];
    for (chunk, word) in bytes.chunks_exact(8).zip(out.iter_mut()) {
        let mut b = [0; 8];
        b.copy_from_slice(chunk);
        *word = u64::from_le_bytes(b);
    }
    out
}

fn sigaction(pid: usize, sig: u64, act: u64, old: u64, size: u64) -> Sys {
    if size != 8 || !SigState::valid(sig) {
        return Err(errno::EINVAL);
    }
    let space = space(pid);
    let new = if act == 0 {
        None
    } else {
        let mut b = [0; 32];
        space.copy_from_user(act, 32, &mut b).ok_or(errno::EFAULT)?;
        let [handler, flags, restorer, mask] = words(&b);
        // x86_64 has no kernel trampoline: a handler needs SA_RESTORER.
        if handler > abi::SIG_IGN && flags & abi::SA_RESTORER == 0 {
            return Err(errno::EINVAL);
        }
        Some(SigAction { handler, flags, restorer, mask })
    };
    let was = proc(pid, |p| p.signals.action(sig));
    if let Some(new) = new {
        if !proc(pid, |p| p.signals.set_action(sig, new)) {
            return Err(errno::EINVAL);
        }
    }
    if old != 0 {
        let mut b = [0u8; 32];
        for (chunk, word) in b.chunks_exact_mut(8).zip([was.handler, was.flags, was.restorer, was.mask]) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        if !space.copy_to_user(old, &b) {
            return Err(errno::EFAULT);
        }
    }
    Ok(0)
}

// A signal frame on the user stack: restorer, ucontext, siginfo, then (64-byte
// aligned) the FXSAVE image. Offsets in words of the x86_64 `ucontext`:
// flags, link, stack (3), 16 general registers from word 5, rip, eflags,
// segments, err, trapno, oldmask, cr2, fpstate, reserved (8), sigmask.
const UC_WORDS: usize = 38;
const UC_REGS: usize = 5;
const UC_FPSTATE: usize = 28;
const UC_SIGMASK: usize = 37;
const SIGINFO: usize = 128;
const SIGFRAME: usize = 8 + UC_WORDS * 8 + SIGINFO;

/// r8..r15, rdi, rsi, rbp, rbx, rdx, rax, rcx, rsp, rip, eflags.
fn context_registers(f: &mut TrapFrame) -> [&mut u64; 18] {
    [
        &mut f.r8, &mut f.r9, &mut f.r10, &mut f.r11, &mut f.r12, &mut f.r13, &mut f.r14,
        &mut f.r15, &mut f.rdi, &mut f.rsi, &mut f.rbp, &mut f.rbx, &mut f.rdx, &mut f.rax,
        &mut f.rcx, &mut f.rsp, &mut f.rip, &mut f.rflags,
    ]
}

/// Act on pending signals before returning to the program.
fn deliver(pid: usize, f: &mut TrapFrame) {
    loop {
        let old_mask = proc(pid, |p| p.signals.blocked);
        let (sig, action) = match proc(pid, |p| p.signals.take()) {
            None => return,
            Some(Delivery::Terminate(sig)) => terminate(abi::signal_status(sig)),
            Some(Delivery::Handle(sig, action)) => (sig, action),
        };
        // Below the red zone.
        let fpu_at = f.rsp.saturating_sub(128 + 512) & !63;
        let sp = (fpu_at.saturating_sub(SIGFRAME as u64) & !15).saturating_sub(8);
        let mut frame = [0u8; SIGFRAME];
        let mut saved = *f;
        let mut uc = [0u64; UC_WORDS];
        for (slot, reg) in uc[UC_REGS..].iter_mut().zip(context_registers(&mut saved)) {
            *slot = *reg;
        }
        uc[UC_FPSTATE] = fpu_at;
        uc[UC_SIGMASK] = old_mask;
        frame[..8].copy_from_slice(&action.restorer.to_le_bytes());
        for (chunk, word) in frame[8..].chunks_exact_mut(8).zip(uc) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        let info = 8 + UC_WORDS * 8;
        frame[info..info + 4].copy_from_slice(&(sig as u32).to_le_bytes());
        let space = space(pid);
        // SAFETY: the live FXSAVE area of this trap.
        let fpu = unsafe { *process::trap_fpu(f) };
        let written = space.copy_to_user(fpu_at, &fpu.0) && space.copy_to_user(sp, &frame);
        if !written || !usermem::sys_return_ok(LINUX_BASE, USER_TOP, action.handler, sp) {
            terminate(abi::signal_status(abi::SIGSEGV));
        }
        f.rip = action.handler;
        f.rsp = sp;
        f.rdi = sig;
        f.rsi = sp + info as u64;
        f.rdx = sp + 8;
        f.rax = 0;
        f.rflags = signal::sanitize_rflags(0);
        // SAFETY: as above.
        unsafe { *process::trap_fpu(f) = FPU_INIT };
    }
}

/// Restore the context saved by `deliver`. It is in user memory and may be
/// forged: only general registers, flags, rip, rsp, the mask and a loadable FPU
/// image are taken from it.
fn sigreturn(pid: usize, f: &mut TrapFrame) {
    let space = space(pid);
    let mut bytes = [0u8; UC_WORDS * 8];
    if space.copy_from_user(f.rsp, bytes.len() as u64, &mut bytes).is_none() {
        terminate(abi::signal_status(abi::SIGSEGV));
    }
    let uc: [u64; UC_WORDS] = words(&bytes);
    let mut fpu = FPU_INIT;
    if uc[UC_FPSTATE] != 0 && space.copy_from_user(uc[UC_FPSTATE], 512, &mut fpu.0).is_none() {
        terminate(abi::signal_status(abi::SIGSEGV));
    }
    // SAFETY: the live FXSAVE area of this trap, written by the CPU on entry.
    let current = unsafe { *process::trap_fpu(f) };
    let mxcsr = |image: &Fpu, at: usize| {
        u32::from_le_bytes([image.0[at], image.0[at + 1], image.0[at + 2], image.0[at + 3]])
    };
    if !abi::mxcsr_ok(mxcsr(&current, 28), mxcsr(&fpu, 24)) {
        terminate(abi::signal_status(abi::SIGSEGV));
    }
    for (reg, &value) in context_registers(f).into_iter().zip(&uc[UC_REGS..]) {
        *reg = value;
    }
    f.rflags = signal::sanitize_rflags(f.rflags);
    // SAFETY: as above; MXCSR has no reserved bit set, so FXRSTOR cannot fault.
    unsafe { *process::trap_fpu(f) = fpu };
    proc(pid, |p| p.signals.blocked = abi::blockable(uc[UC_SIGMASK]));
}
