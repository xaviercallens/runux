// SPDX-License-Identifier: GPL-2.0-only
// Run bench/user/seccomp_lite.c: prctl/seccomp(2) strict mode and classic-BPF
// filters, with allowed, refused (errno) and killed (SIGSYS, SIGKILL) cases,
// inheritance across fork and execve, and getpid timings. Its status is zero
// only if every check passed; it prints SCK lines on the serial console. A
// failure fails the boot. Afterwards no filter, frame or file may remain.
use crate::{cpu, frames, irq, linux, sched, seccomp};
use kcore::linux::exit_status;

static SECCOMP_ELF: &[u8] = include_bytes!(env!("RUNUX_SECCOMP_ELF"));
/// Timer ticks (100 Hz) before the program is given up on.
const DEADLINE: u64 = 6_000;

pub fn run() -> bool {
    if !linux::install("sck", SECCOMP_ELF) {
        kprintln!("[SECCOMP] FAIL install");
        return false;
    }
    let (free, files) = (frames::free_count(), linux::open_files());
    let flags = cpu::irq_save();
    let status = linux::spawn(SECCOMP_ELF, &[b"/bin/sck"]).ok().flatten().and_then(|pid| {
        let end = irq::ticks() + DEADLINE;
        while linux::is_running(pid) && irq::ticks() < end {
            sched::sleep(1);
        }
        let ended = !linux::is_running(pid);
        linux::abort_all();
        ended.then(|| linux::last_status(pid))
    });
    cpu::irq_restore(flags);
    let filters = seccomp::filters();
    let clean = filters == 0 && frames::free_count() == free && linux::open_files() == files;
    let ok = status == Some(exit_status(0)) && clean;
    kprintln!(
        "[SECCOMP] {} status {:?}, filters left {}, leak-free {}",
        if ok { "PASS" } else { "FAIL" },
        status,
        filters,
        clean
    );
    ok
}
