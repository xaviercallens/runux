// System-call dispatch. User code (or the kernel, for tests) enters with
// `int 0x80`, rax = syscall number, rdi = first argument. The result is
// returned in rax.
use crate::{irq, sched};

pub const SYS_GETPID: u64 = 1;
pub const SYS_TICKS: u64 = 2;
pub const ENOSYS: u64 = u64::MAX;

pub fn dispatch(nr: u64, _arg0: u64) -> u64 {
    match nr {
        SYS_GETPID => sched::current_id() as u64,
        SYS_TICKS => irq::ticks(),
        _ => ENOSYS,
    }
}
