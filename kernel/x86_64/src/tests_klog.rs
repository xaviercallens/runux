// SPDX-License-Identifier: GPL-2.0-only
// The kernel log: bench/user/klog_test.c checks syslog(2) and /dev/kmsg from
// ring 3; the kernel side checks what entered the ring and that nothing stayed
// allocated. Not part of the capability score; a failure fails the boot.
use crate::tests_linux::run_program;
use crate::{frames, linux, serial};
use kcore::linux::exit_status;

static KLOG_ELF: &[u8] = include_bytes!(env!("RUNUX_KLOG_ELF"));

/// Whether a kept record with this level and facility has `text`.
fn logged(prio: u32, text: &[u8]) -> bool {
    serial::with_klog(|log| {
        (log.first_seq()..log.next_seq())
            .filter_map(|seq| log.get(seq))
            .any(|r| r.prio == prio && r.text() == text)
    }) == Some(true)
}

pub fn run_all() -> bool {
    // One message printed in two pieces must become one record.
    kprint!("[KLOG] kernel ");
    kprintln!("marker");
    let kernel = logged(kcore::klog::INFO, b"[KLOG] kernel marker");
    let (free, files) = (frames::free_count(), linux::open_files());
    let status = run_program("klog", KLOG_ELF, b"/bin/klog", 3_000);
    // The program's last record, as facility user and level debug.
    let user = logged(15, b"klogtest last");
    let clean = frames::free_count() == free && linux::open_files() == files;
    let ok = kernel && user && clean && status == Some(exit_status(0));
    kprintln!(
        "[KLOG] {} status {:?}, kernel record {}, user record {}, leak-free {}",
        if ok { "PASS" } else { "FAIL" },
        status,
        kernel,
        user,
        clean
    );
    ok
}
