// System-call dispatch. User code (or the kernel, for tests) enters with
// `int 0x80`, rax = syscall number, rdi = first argument. The result is
// returned in rax. Calls from ring 3 are handled by `process::syscall`, which
// adds the process-only numbers below.
use crate::{irq, sched};

pub const SYS_GETPID: u64 = 1;
pub const SYS_TICKS: u64 = 2;
pub const SYS_EXIT: u64 = 3;
pub const SYS_WRITE: u64 = 4;
pub const SYS_YIELD: u64 = 5;
pub const SYS_REPORT: u64 = 6;
pub const SYS_INFO: u64 = 7;
pub const SYS_FORK: u64 = 8;
pub const SYS_WAIT: u64 = 9;
pub const SYS_SIGACTION: u64 = 10;
pub const SYS_KILL: u64 = 11;
pub const SYS_SIGRETURN: u64 = 12;
pub const ENOSYS: u64 = u64::MAX;
pub const EFAULT: u64 = u64::MAX - 1;
pub const EINVAL: u64 = u64::MAX - 2;
pub const EAGAIN: u64 = u64::MAX - 3;
pub const ECHILD: u64 = u64::MAX - 4;

pub fn dispatch(nr: u64, _arg0: u64) -> u64 {
    match nr {
        SYS_GETPID => sched::current_id() as u64,
        SYS_TICKS => irq::ticks(),
        _ => ENOSYS,
    }
}
