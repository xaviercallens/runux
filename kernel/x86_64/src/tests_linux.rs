// The Linux x86_64 ABI: user/linux.c, an ordinary static executable that also
// runs on Linux, checks each call from ring 3. These tests run it and check
// from outside how it ended and that nothing stayed allocated. They are not
// part of the 50-item capability score; a failure fails the boot.
use crate::mb2;
use crate::process::{self, mode, Status};
use crate::uspace::{self, AddressSpace, LINUX_BASE, USER_TOP};
use crate::{cpu, frames, irq, linux, sched};
use core::sync::atomic::Ordering;
use crate::tests_errors::Hog;
use kcore::linux::{exit_status, signal_status, SIGFPE, SIGILL, SIGSEGV, SIGTRAP};

static LINUX_ELF: &[u8] = include_bytes!(env!("RUNUX_LINUX_ELF"));
static LMBENCH_ELF: &[u8] = include_bytes!(env!("RUNUX_LMBENCH_ELF"));
static UDPSERVER_ELF: &[u8] = include_bytes!(env!("RUNUX_UDPSERVER_ELF"));
static KSELFTEST_ELF: &[u8] = include_bytes!(env!("RUNUX_KSELFTEST_ELF"));
/// Timer ticks (100 Hz) before a program is given up on.
const TIMEOUT: u64 = 3000;

pub mod program {
    /// The embedded test executable.
    pub fn bytes() -> &'static [u8] {
        super::LINUX_ELF
    }
}

/// Run `/bin/lx` with one optional argument; returns its `wait4` status.
fn run(mode: Option<&str>) -> Option<u32> {
    let flags = cpu::irq_save();
    let args: [&[u8]; 2] = [b"/bin/lx", mode.unwrap_or("").as_bytes()];
    let argc = 1 + usize::from(mode.is_some());
    let status = linux::spawn(LINUX_ELF, &args[..argc]).ok().flatten().and_then(|pid| {
        let deadline = irq::ticks() + TIMEOUT;
        while linux::is_running(pid) && irq::ticks() < deadline {
            sched::yield_now();
            cpu::irq_window();
        }
        let ended = !linux::is_running(pid);
        linux::abort_all();
        ended.then(|| linux::last_status(pid))
    });
    cpu::irq_restore(flags);
    status
}

/// Run a mode and require its status, with every frame and file given back.
fn ends(mode: Option<&str>, status: u32) -> bool {
    let (free, files) = (frames::free_count(), linux::open_files());
    let got = run(mode);
    let clean = frames::free_count() == free && linux::open_files() == files;
    if got != Some(status) || !clean {
        kprintln!("[INFO] linux mode {:?}: status {:?}, leak-free {}", mode, got, clean);
    }
    got == Some(status) && clean
}

/// All the program's own checks: register and FPU preservation, errno values,
/// files, pipes, fork, wait4, mmap, signals, execve and the clock.
fn program_checks() -> bool {
    let preemptions = linux::PREEMPTIONS.load(Ordering::Relaxed);
    let calls = linux::SYSCALLS.load(Ordering::Relaxed);
    linux::clear_console();
    let ok = ends(None, exit_status(0));
    let mut out = [0u8; 1024];
    let n = linux::console(&mut out);
    let summary = out[..n].windows(10).any(|w| w == b", failed 0");
    // The pipe and null-call loops alone make more than 10,000 calls.
    ok && summary
        && linux::SYSCALLS.load(Ordering::Relaxed) - calls > 10_000
        && linux::PREEMPTIONS.load(Ordering::Relaxed) > preemptions
}

/// Faults and forged signal frames end the program, never the kernel.
fn hostile_programs() -> bool {
    let segv = signal_status(SIGSEGV);
    [
        "segv",
        "kernel-read",
        "forge-rip",
        "forge-kernel-rip",
        "forge-flags",
        "forge-mxcsr",
        "bad-stack",
    ]
    .iter()
    .all(|mode| ends(Some(mode), segv))
}

/// The page tables of a Linux process: the kernel image is supervisor-only, its
/// addresses are refused, and unmapping and teardown return every frame.
fn address_space() -> bool {
    let free = frames::free_count();
    let Ok((space, entry, sp)) = uspace::load_linux(LINUX_ELF, &[b"x"], &[]) else {
        return false;
    };
    let inside = |s: &AddressSpace| {
        let kernel = address_space as *const () as u64;
        let mut argc = [0u8; 8];
        let region = s.map_region(0x1000_0000, 0x1000_4000, 4, true, true, false);
        let full = s.map_region(0x1000_0000, 0x1000_4000, 1, true, true, false).is_none();
        s.unmap(0x1000_0000, 4);
        kernel < LINUX_BASE
            && entry >= LINUX_BASE
            && sp % 16 == 0
            && s.copy_from_user(sp, 8, &mut argc) == Some(8)
            && u64::from_le_bytes(argc) == 1
            && !s.check(kernel, 1, false)
            && !s.check(LINUX_BASE - 1, 2, false)
            && !s.check(USER_TOP - 1, 2, false)
            && region == Some(0x1000_0000)
            && full
            && !s.check(0x1000_0000, 1, false)
    };
    let ok = inside(&space);
    space.destroy();
    ok && frames::free_count() == free
}

/// `syscall` is enabled, enters below the Linux program area and masks the
/// flags of the specification.
fn msrs() -> bool {
    // SAFETY: EFER, LSTAR and FMASK exist on every long-mode CPU.
    let (efer, lstar, fmask) = unsafe {
        (cpu::rdmsr(0xC000_0080), cpu::rdmsr(0xC000_0082), cpu::rdmsr(0xC000_0084))
    };
    efer & 1 == 1 && lstar < LINUX_BASE && fmask == kcore::linux::FMASK && legacy_syscall_dies()
}

/// A program of the `int 0x80` interface that executes `syscall` is killed with
/// an invalid-opcode fault, as before the instruction was enabled.
fn legacy_syscall_dies() -> bool {
    let flags = cpu::irq_save();
    let pid = process::spawn(process::USER_ELF, mode::SYSCALL_INSN, 0).ok().flatten();
    let ok = pid.is_some_and(|pid| {
        let deadline = irq::ticks() + TIMEOUT;
        while process::record(pid).status == Status::Running && irq::ticks() < deadline {
            sched::yield_now();
            cpu::irq_window();
        }
        let status = process::record(pid).status;
        process::abort(pid);
        status == Status::Faulted { vector: 6, addr: 0, error: 0 }
    });
    cpu::irq_restore(flags);
    ok
}

/// Each fault ends the program with the signal Linux would send.
fn faults() -> bool {
    let segv = signal_status(SIGSEGV);
    [
        ("exit", exit_status(0)),
        ("div0", signal_status(SIGFPE)),
        ("ud2", signal_status(SIGILL)),
        ("int3", signal_status(SIGTRAP)),
        ("hlt", segv),
        ("int81", segv),
        ("write-code", segv),
        ("bad-handler", segv),
        ("sigreturn-no-stack", segv),
        ("forge-fpstate", segv),
    ]
    .iter()
    .fold(true, |ok, &(mode, status)| ends(Some(mode), status) && ok)
}

/// Every refusal and table limit, checked by the program itself.
fn limits() -> bool {
    ends(Some("limits"), exit_status(0))
}

/// dup, dup2, dup3 and fcntl: shared offsets and flags, a pipe behind fd 1,
/// close-on-exec across execve, and Linux's errno values. Every frame and
/// file comes back (`ends`), and the program's own summary has no failure.
fn duplicates() -> bool {
    linux::clear_console();
    let ok = ends(Some("dup"), exit_status(0));
    let mut out = [0u8; 1024];
    let n = linux::console(&mut out);
    let text = &out[..n];
    let summary = text.windows(11).any(|w| w == b"dup checks ") && text.windows(10).any(|w| w == b", failed 0");
    ok && summary
}

/// Directories and the working directory, checked by the program itself;
/// it removes what it creates.
fn directories() -> bool {
    let nodes = linux::fs_nodes();
    let ok = ends(Some("dirs"), exit_status(0));
    let kept = linux::fs_nodes() == nodes;
    if !kept {
        kprintln!("[INFO] linux mode dirs: {} nodes before, {} after", nodes, linux::fs_nodes());
    }
    ok && kept
}

/// The bounds of the in-memory filesystem. Its names are never removed, so it
/// is discarded afterwards.
fn filesystem_full() -> bool {
    let heap = ends(Some("heap"), exit_status(0));
    let names = ends(Some("names"), exit_status(0));
    heap && names && linux::reset_fs() && linux::install("lx", LINUX_ELF)
}

/// Programs that run out of memory get an error, or SIGSEGV where no error can
/// be returned, and everything is given back.
fn out_of_memory() -> bool {
    [
        ("no-memory", exit_status(0)),
        ("cow-kernel", exit_status(0)),
        ("cow-fault", signal_status(SIGSEGV)),
    ]
    .iter()
    .fold(true, |ok, &(mode, status)| {
        let hog = Hog::leaving(200);
        let got = ends(Some(mode), status);
        hog.release();
        got && ok
    })
}

/// Refused installs and spawns change nothing.
fn refusals() -> bool {
    static LARGE: [u8; 65 * 1024] = [0; 65 * 1024];
    let (free, files) = (frames::free_count(), linux::open_files());
    let long = [b'n'; 130];
    let installs = !linux::install(core::str::from_utf8(&long).unwrap_or(""), b"x")
        && !linux::install("no/such/dir", b"x")
        && !linux::install("large", &LARGE);
    let not_elf = linux::spawn(b"not an executable", &[b"x"]).is_err();
    // Fill the task table; the next spawn is refused and leaks nothing.
    let flags = cpu::irq_save();
    let mut started = 0;
    while let Ok(Some(_)) = linux::spawn(LINUX_ELF, &[b"/bin/lx", b"exit"]) {
        started += 1;
    }
    linux::abort_all();
    cpu::irq_restore(flags);
    installs && not_elf && started > 0 && frames::free_count() == free && linux::open_files() == files
}

/// Private file mappings share cached pages until written (`linux::pagecache`).
fn page_cache() -> bool {
    linux::pagecache::selftest(LINUX_ELF)
}

pub fn run_all() -> bool {
    linux::init();
    if !linux::install("lx", LINUX_ELF) {
        kprintln!("[LINUX] FAIL install");
        return false;
    }
    let cases: [(&str, fn() -> bool); 13] = [
        ("msrs", msrs),
        ("address_space", address_space),
        ("program_checks", program_checks),
        ("hostile_programs", hostile_programs),
        ("faults", faults),
        ("refusals", refusals),
        ("limits", limits),
        ("duplicates", duplicates),
        ("out_of_memory", out_of_memory),
        ("directories", directories),
        ("filesystem_full", filesystem_full),
        ("page_cache", page_cache),
        ("offload_arguments", offload_arguments),
    ];
    let mut passed = 0;
    for (name, case) in cases {
        let ok = case();
        passed += usize::from(ok);
        kprintln!("[LINUX] {} {}", if ok { "PASS" } else { "FAIL" }, name);
    }
    kprintln!("[LINUX] passed={} of {}", passed, cases.len());
    passed == cases.len()
}

/// Run bench/user/kselftest_lite.c, which prints TAP results. Its status is
/// zero only if every check passed.
pub fn kselftest() -> bool {
    const DEADLINE: u64 = 3_000;
    let status = run_program("kst", KSELFTEST_ELF, b"/bin/kst", DEADLINE);
    let ok = status == Some(exit_status(0));
    kprintln!("[KSELFTEST] {} status {:?}", if ok { "PASS" } else { "FAIL" }, status);
    ok
}

/// Install `elf` as `name`, run it, and return its wait status if it ended in
/// time. Remaining processes are killed.
pub fn run_program(name: &str, elf: &'static [u8], path: &[u8], deadline: u64) -> Option<u32> {
    if !linux::install(name, elf) {
        kprintln!("[{}] install failed", name);
        return None;
    }
    run_module(elf, &[path], deadline)
}

/// Run an unmodified Ubuntu `busybox-static`, given to the bootloader as a
/// module. It is loaded from there: it is larger than a ramfs file.
pub fn busybox() -> bool {
    let Some(elf) = mb2::module() else {
        kprintln!("[BUSYBOX] no boot module");
        return false;
    };
    let cases: [&[&[u8]]; 4] = [
        &[b"busybox", b"echo", b"hello from Ubuntu busybox"],
        &[b"busybox", b"uname", b"-a"],
        &[b"busybox", b"sh", b"-c", b"x=$((6*7)); echo answer=$x"],
        // Redirections: the shell saves and restores fds with fcntl and dup2.
        // Only the busybox binary exists, so `read` (a builtin) reads the file
        // back, and a subshell (clone) prints it.
        &[b"busybox", b"sh", b"-c", b"set -e; echo redirected > /tmp/a; read x < /tmp/a; (echo \"$x\"); echo err=stderr 1>&2"],
    ];
    linux::TRACE_UNKNOWN.store(true, core::sync::atomic::Ordering::Relaxed);
    let mut passed = 0;
    for args in cases {
        let status = run_module(elf, args, 3_000);
        passed += usize::from(status == Some(exit_status(0)));
        kprintln!("[BUSYBOX] status {:?}", status);
    }
    passed += usize::from(busybox_dirs(elf));
    passed += usize::from(busybox_pipes(elf));
    linux::TRACE_UNKNOWN.store(false, core::sync::atomic::Ordering::Relaxed);
    kprintln!("[BUSYBOX] passed={} of {}", passed, cases.len() + 2);
    passed == cases.len() + 2
}

/// Run `elf` with `args` and return its wait status if it ended within
/// `deadline` ticks. Remaining processes are killed.
fn run_module(elf: &'static [u8], args: &[&[u8]], deadline: u64) -> Option<u32> {
    let flags = cpu::irq_save();
    let status = linux::spawn(elf, args).ok().flatten().and_then(|pid| {
        let end = irq::ticks() + deadline;
        while linux::is_running(pid) && irq::ticks() < end {
            sched::sleep(1);
        }
        let ended = !linux::is_running(pid);
        linux::abort_all();
        ended.then(|| linux::last_status(pid))
    });
    cpu::irq_restore(flags);
    status
}

/// Directory applets. scripts/ubuntu_busybox.sh runs the same line with
/// `busybox sh -c` on Linux and compares the output; here it runs the same
/// way, the shell forking (`clone`) for the applets that need a process.
const DIRS_SCRIPT: &[u8] = b"mkdir -p /tmp/a/b && touch /tmp/a/f && ls /tmp/a && rm -r /tmp/a && ls /tmp";

fn busybox_dirs(elf: &'static [u8]) -> bool {
    busybox_script(elf, DIRS_SCRIPT, "BUSYBOX-DIRS")
}

/// Pipelines: the shell makes a pipe, forks, redirects with dup2 and runs the
/// applets of each side. Compared with Linux by scripts/ubuntu_busybox.sh.
const PIPES_SCRIPT: &[u8] = b"echo a b c | wc -w; echo hello | tr a-z A-Z; echo one two three four | wc -w | cat";

fn busybox_pipes(elf: &'static [u8]) -> bool {
    busybox_script(elf, PIPES_SCRIPT, "BUSYBOX-PIPES")
}

fn busybox_script(elf: &'static [u8], script: &[u8], tag: &str) -> bool {
    // A fresh filesystem, as Linux's side starts from an empty directory:
    // earlier programs (kselftest_lite) leave files in /tmp.
    if !(linux::reset_fs() && linux::install("lx", LINUX_ELF)) {
        return false;
    }
    linux::clear_console();
    let status = run_module(elf, &[b"busybox", b"sh", b"-c", script], 3_000);
    kprintln!("[BUSYBOX] status {:?}", status);
    let ok = status == Some(exit_status(0));
    let mut out = [0u8; 1024];
    let n = linux::console(&mut out);
    for line in out[..n].split(|&b| b == b'\n') {
        kprintln!("[{}] {}", tag, core::str::from_utf8(line).unwrap_or("(not UTF-8)"));
    }
    ok
}

/// Run bench/user/udp_server.c until a client tells it to quit.
pub fn udp_server() -> bool {
    const DEADLINE: u64 = 30_000;
    let status = run_program("srv", UDPSERVER_ELF, b"/bin/srv", DEADLINE);
    status == Some(exit_status(0))
}

/// Step H3 (docs/CHANTIER_RUNUX_HPC.md): run the boot module as
/// `worker serve 7777` (scripts/h3/sweep_worker.rs) until a coordinator tells
/// it to quit, or ten minutes have passed. The status is `None` without a
/// module or past the deadline. Unknown system calls are logged; nothing runs
/// after it.
pub fn sweep_worker() -> bool {
    linux::TRACE_UNKNOWN.store(true, core::sync::atomic::Ordering::Relaxed);
    let status = mb2::module().and_then(|elf| run_module(elf, &[b"worker", b"serve", b"7777"], 60_000));
    kprintln!("[H3] worker status {:?}", status);
    status == Some(exit_status(0))
}

/// Most words that `offload=PORT,...` passes after the port (G4b).
const MAX_OFFLOAD_ARGS: usize = 13;
const OFFLOAD_ARGV: usize = 3 + MAX_OFFLOAD_ARGS;

/// The argument vector of the offload client and its length: the program's
/// name, the host's address in QEMU's user network, then the comma-separated
/// words of `spec`, the port first. `None` past `MAX_OFFLOAD_ARGS` words after
/// the port.
fn offload_args(spec: &str) -> Option<([&[u8]; OFFLOAD_ARGV], usize)> {
    let mut args: [&[u8]; OFFLOAD_ARGV] = [b""; OFFLOAD_ARGV];
    let fixed: [&[u8]; 2] = [b"offload-guest", b"10.0.2.2"];
    let mut len = 0;
    for word in fixed.into_iter().chain(spec.split(',').map(str::as_bytes)) {
        *args.get_mut(len)? = word;
        len += 1;
    }
    Some((args, len))
}

/// `offload_args`: the port alone, further words, the most words, one too many.
fn offload_arguments() -> bool {
    let words = |spec: &str, want: &[&[u8]]| matches!(offload_args(spec), Some((a, n)) if a[..n] == *want);
    words("17940", &[b"offload-guest", b"10.0.2.2", b"17940"])
        && words("1,--seed,5", &[b"offload-guest", b"10.0.2.2", b"1", b"--seed", b"5"])
        && offload_args("1,a,b,c,d,e,f,g,h,i,j,k,l,m").is_some_and(|(a, n)| n == OFFLOAD_ARGV && a[n - 1] == b"m")
        && offload_args("1,a,b,c,d,e,f,g,h,i,j,k,l,m,n").is_none()
}

/// Step G4 (docs/CHANTIER_GPU_TPU.md): run the boot module as
/// `offload-guest 10.0.2.2 PORT` (tools/offload), which sends INT8 matrix
/// products to a server on the host through QEMU's user network and checks
/// each result against `kcore::int8`. The status is `None` without a module
/// or past the ten-minute deadline. `spec` is `PORT` or `PORT,ARG,ARG,...`
/// (G4b, scripts/g4b_crossover.sh): see `offload_args`.
pub fn offload_client(spec: &str) -> bool {
    linux::TRACE_UNKNOWN.store(true, core::sync::atomic::Ordering::Relaxed);
    let Some((args, len)) = offload_args(spec) else {
        kprintln!("[G4] offload: more than {} arguments", MAX_OFFLOAD_ARGS);
        return false;
    };
    let status = mb2::module().and_then(|elf| run_module(elf, &args[..len], 60_000));
    kprintln!("[G4] offload client status {:?}", status);
    status == Some(exit_status(0))
}

/// Run bench/user/lmbench_lite.c, which prints its own results. Its status is
/// zero only if every operation's result check passed. The waiting thread
/// sleeps, so it is not in the run queue while the processes are being timed.
pub fn lmbench() -> bool {
    // Ten minutes: it is slow without hardware virtualisation.
    const DEADLINE: u64 = 60_000;
    let status = run_program("lmb", LMBENCH_ELF, b"/bin/lmb", DEADLINE);
    let ok = status == Some(exit_status(0));
    kprintln!("[LMBENCH] {} status {:?}", if ok { "PASS" } else { "FAIL" }, status);
    ok
}
