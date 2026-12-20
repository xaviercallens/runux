// SPDX-License-Identifier: GPL-2.0-only
// Kernel randomness, booted: the ChaCha20 block of this kernel build against
// RFC 8439, the hardware probe against CPUID, and user/random.c (which also
// runs on Linux) from ring 3 in the mode the probe found. A failure fails the
// boot.
use crate::{cpu, frames, irq, linux, random, sched};
use kcore::linux::exit_status;

static RANDOM_ELF: &[u8] = include_bytes!(env!("RUNUX_RANDOM_ELF"));
const DEADLINE: u64 = 3_000;

/// RFC 8439 §2.3.2, computed by the kernel's own code.
fn chacha20_vector() -> bool {
    let key: [u8; 32] = core::array::from_fn(|i| i as u8);
    let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
    let out = kcore::random::ietf_block(&key, 1, &nonce);
    out[..8] == [0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15]
        && out[56..] == [0xcb, 0xd0, 0x83, 0xe8, 0xa2, 0x50, 0x3c, 0x4e]
}

/// Seeded exactly when CPUID offered a source that passed its checks, seeded
/// whenever CPUID offers RDRAND or RDSEED, and kernel-internal output then
/// works and does not repeat.
fn probe() -> bool {
    let (rdrand, rdseed) = random::cpuid_sources();
    let (use_rdrand, use_rdseed) = random::sources();
    kprintln!(
        "[RANDOM] CPUID rdrand={} rdseed={}; used rdrand={} rdseed={}; seeded={}",
        rdrand as u8,
        rdseed as u8,
        use_rdrand as u8,
        use_rdseed as u8,
        random::is_seeded() as u8
    );
    let consistent = (!use_rdrand || rdrand) && (!use_rdseed || rdseed);
    let seeded = random::is_seeded();
    if seeded != (use_rdrand || use_rdseed) || !consistent {
        return false;
    }
    // A source CPUID offers must seed the generator: otherwise a working
    // machine would silently boot with getrandom refusing everything.
    if (rdrand || rdseed) && !seeded {
        kprintln!("[RANDOM] CPUID offers a hardware source but the generator is not seeded");
        return false;
    }
    let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
    if !seeded {
        return !random::fill(&mut a) && a == [0; 32];
    }
    random::fill(&mut a) && random::fill(&mut b) && a != b
}

fn user_program() -> bool {
    let mode: &[u8] = if random::is_seeded() { b"seeded" } else { b"unseeded" };
    if !linux::install("rnd", RANDOM_ELF) {
        return false;
    }
    let (free, files) = (frames::free_count(), linux::open_files());
    let flags = cpu::irq_save();
    let status = linux::spawn(RANDOM_ELF, &[b"/bin/rnd", mode]).ok().flatten().and_then(|pid| {
        let end = irq::ticks() + DEADLINE;
        while linux::is_running(pid) && irq::ticks() < end {
            sched::sleep(1);
        }
        let ended = !linux::is_running(pid);
        linux::abort_all();
        ended.then(|| linux::last_status(pid))
    });
    cpu::irq_restore(flags);
    let clean = frames::free_count() == free && linux::open_files() == files;
    if status != Some(exit_status(0)) || !clean {
        kprintln!("[RANDOM] user program status {:?}, leak-free {}", status, clean);
    }
    status == Some(exit_status(0)) && clean
}

pub fn run_all() -> bool {
    let cases: [(&str, fn() -> bool); 3] =
        [("chacha20_rfc8439", chacha20_vector), ("hardware_probe", probe), ("user_getrandom", user_program)];
    let mut passed = 0;
    for (name, case) in cases {
        let ok = case();
        passed += usize::from(ok);
        kprintln!("[RANDOM] {} {}", if ok { "PASS" } else { "FAIL" }, name);
    }
    kprintln!("[RANDOM] passed={} of {} (seeded={})", passed, cases.len(), random::is_seeded() as u8);
    passed == cases.len()
}
