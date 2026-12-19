// Capability tests C01-C18. Each returns true only when the capability is
// observed working by a direct measurement (not by a fixed return value).
use crate::sync::Global;
use crate::testing::Case;
use crate::{cpu, frames, heap, idt, irq, mb2, paging, sched, serial, syscall};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub static ALL: &[Case] = &[
    Case { id: "C01", name: "multiboot2_handoff", run: Some(c01_multiboot2_handoff) },
    Case { id: "C02", name: "serial_uart_loopback", run: Some(c02_serial_loopback) },
    Case { id: "C03", name: "cpu_identification", run: Some(c03_cpu_identification) },
    Case { id: "C04", name: "memory_map_parsing", run: Some(c04_memory_map) },
    Case { id: "C05", name: "physical_frame_allocator", run: Some(c05_frame_allocator) },
    Case { id: "C06", name: "kernel_heap", run: Some(c06_kernel_heap) },
    Case { id: "C07", name: "paging_map_new_page", run: Some(c07_paging) },
    Case { id: "C08", name: "segment_registers", run: Some(c08_segments) },
    Case { id: "C09", name: "idt_breakpoint_roundtrip", run: Some(c09_breakpoint) },
    Case { id: "C10", name: "page_fault_handler", run: Some(c10_page_fault) },
    Case { id: "C11", name: "pit_timer_interrupt", run: Some(c11_timer) },
    Case { id: "C12", name: "context_switch_state", run: Some(c12_context_switch) },
    Case { id: "C13", name: "round_robin_scheduler", run: Some(c13_round_robin) },
    Case { id: "C14", name: "syscall_int80_dispatch", run: Some(c14_syscall) },
    Case { id: "C15", name: "pci_config_enumeration", run: Some(c15_pci) },
    Case { id: "C16", name: "heap_stress_1000_cycles", run: Some(c16_heap_stress) },
    Case { id: "C17", name: "fpu_sse_enabled", run: Some(c17_sse) },
    Case { id: "C18", name: "bootloader_identity_tag", run: Some(c18_bootloader_tag) },
    Case { id: "C19", name: "preemptive_scheduling", run: Some(crate::tests_v2::preemptive_scheduling) },
    Case { id: "C20", name: "timed_sleep", run: Some(crate::tests_v2::timed_sleep) },
    Case { id: "C21", name: "irq_safe_spinlock", run: Some(crate::tests_v2::irq_safe_spinlock) },
    Case { id: "C22", name: "blocking_mutex", run: Some(crate::tests_v2::blocking_mutex) },
    Case { id: "C23", name: "counting_semaphore", run: Some(crate::tests_v2::counting_semaphore) },
    Case { id: "C24", name: "message_channel_ipc", run: Some(crate::tests_v2::message_channel_ipc) },
    Case { id: "C25", name: "software_timers", run: Some(crate::tests_deferred::software_timers) },
    Case { id: "C26", name: "workqueue_deferred", run: Some(crate::tests_deferred::workqueue_deferred) },
    Case { id: "C27", name: "page_unmap_tlb", run: Some(crate::tests_v2::page_unmap_tlb) },
    Case { id: "C28", name: "write_protect_fault", run: Some(crate::tests_v2::write_protect_fault) },
    Case { id: "C29", name: "no_execute_fault", run: Some(crate::tests_v2::no_execute_fault) },
    Case { id: "C30", name: "heap_coalescing", run: Some(crate::tests_v2::heap_coalescing) },
    Case { id: "C31", name: "contiguous_frames", run: Some(crate::tests_v2::contiguous_frames) },
    Case { id: "C32", name: "divide_error_recovery", run: Some(crate::tests_v2::divide_error_recovery) },
    Case { id: "C33", name: "invalid_opcode_recovery", run: Some(crate::tests_v2::invalid_opcode_recovery) },
    Case { id: "C34", name: "tsc_clock", run: Some(crate::tests_v2::tsc_clock) },
    Case { id: "C35", name: "rtc_wall_clock", run: Some(crate::tests_v2::rtc_wall_clock) },
    Case { id: "C36", name: "kernel_log_ring", run: Some(crate::tests_v2::kernel_log_ring) },
    Case { id: "C37", name: "ramfs_file_io", run: Some(crate::tests_v2::ramfs_file_io) },
    Case { id: "C38", name: "ramfs_directories", run: Some(crate::tests_v2::ramfs_directories) },
    Case { id: "C39", name: "file_descriptor_table", run: Some(crate::tests_v2::file_descriptor_table) },
    Case { id: "C40", name: "user_mode_ring3", run: Some(crate::tests_user::user_mode_ring3) },
    Case { id: "C41", name: "user_syscall_path", run: Some(crate::tests_user::user_syscall_path) },
    Case { id: "C42", name: "user_memory_protection", run: Some(crate::tests_user::user_memory_protection) },
    Case { id: "C43", name: "elf_loader", run: Some(crate::tests_user::elf_loader) },
    Case { id: "C44", name: "user_fault_isolation", run: Some(crate::tests_user::user_fault_isolation) },
    Case { id: "C45", name: "fork_copy_on_write", run: Some(crate::tests_fork::fork_copy_on_write) },
    Case { id: "C46", name: "signals", run: Some(crate::tests_fork::signals) },
    Case { id: "C47", name: "smp_secondary_cpu", run: Some(crate::tests_smp::smp_secondary_cpu) },
    Case { id: "C48", name: "virtio_block_io", run: Some(crate::tests_virtio::virtio_block_io) },
    Case { id: "C49", name: "virtio_net_io", run: Some(crate::tests_virtio::virtio_net_io) },
    Case { id: "C50", name: "acpi_table_parsing", run: Some(crate::tests_acpi::acpi_table_parsing) },
];

// C01 ------------------------------------------------------------------
fn c01_multiboot2_handoff() -> bool {
    let info = mb2::info_addr();
    mb2::magic() == mb2::BOOTLOADER_MAGIC
        && info != 0
        && info < 0x4000_0000
        && mb2::total_size() >= 16
}

// C02 ------------------------------------------------------------------
fn c02_serial_loopback() -> bool {
    serial::loopback_selftest()
}

// C03 ------------------------------------------------------------------
fn c03_cpu_identification() -> bool {
    let basic = cpu::cpuid(0);
    let ext = cpu::cpuid(0x8000_0001);
    let max_basic_leaf = basic[0];
    let vendor_nonzero = basic[1] != 0 || basic[2] != 0 || basic[3] != 0;
    let long_mode = ext[3] & (1 << 29) != 0;
    max_basic_leaf >= 1 && vendor_nonzero && long_mode
}

// C04 ------------------------------------------------------------------
fn c04_memory_map() -> bool {
    let mut usable: u64 = 0;
    let mut regions = 0u32;
    mb2::for_each_region(|_base, len, kind| {
        if kind == mb2::AVAILABLE {
            usable += len;
            regions += 1;
        }
    });
    regions > 0 && usable >= 64 << 20
}

// C05 ------------------------------------------------------------------
fn c05_frame_allocator() -> bool {
    let mut frames_got = [0u64; 64];
    for slot in frames_got.iter_mut() {
        match frames::alloc() {
            Some(addr) => *slot = addr,
            None => return false,
        }
    }
    for (i, &addr) in frames_got.iter().enumerate() {
        if !frames::is_managed(addr) {
            return false;
        }
        if frames_got[i + 1..].contains(&addr) {
            return false;
        }
    }
    let lowest = frames_got[0];
    for addr in frames_got {
        frames::free(addr);
    }
    // All 64 are free again; the lowest free frame must be the first one we got.
    let again = frames::alloc();
    let reused = again == Some(lowest);
    if let Some(addr) = again {
        frames::free(addr);
    }
    reused
}

// C06 ------------------------------------------------------------------
fn c06_kernel_heap() -> bool {
    let b = core::hint::black_box(Box::new(0xABCD_u64));
    if *b != 0xABCD {
        return false;
    }
    let first = &*b as *const u64 as usize;
    drop(b);
    let b2 = core::hint::black_box(Box::new(0x1234_u64));
    let reused = &*b2 as *const u64 as usize == first;
    drop(b2);

    let mut v: Vec<u32> = Vec::new();
    for i in 0..1000 {
        v.push(i);
    }
    let sum: u64 = v.iter().map(|&x| u64::from(x)).sum();
    reused && sum == 499_500
}

// C07 ------------------------------------------------------------------
fn c07_paging() -> bool {
    const VIRT: u64 = 0x0000_0080_0000_0000; // 512 GiB: needs a new PML4 entry
    const MARK: u64 = 0xC0FF_EE00_1234_5678;
    let Some(frame) = frames::alloc() else {
        return false;
    };
    if !paging::map_4k(VIRT, frame) {
        return false;
    }
    // SAFETY: VIRT is mapped to `frame` (a managed, identity-mapped frame) by
    // the call above; both pointers refer to the same 8 bytes.
    unsafe {
        core::ptr::write_volatile(VIRT as *mut u64, MARK);
        core::ptr::read_volatile(frame as *const u64) == MARK
    }
}

// C08 ------------------------------------------------------------------
fn c08_segments() -> bool {
    cpu::read_cs() == 0x08 && cpu::read_ss() == 0x10
}

// C09 ------------------------------------------------------------------
fn c09_breakpoint() -> bool {
    let before = idt::BREAKPOINT_HITS.load(Ordering::SeqCst);
    // SAFETY: int3 raises #BP; the handler returns and execution resumes here.
    unsafe { asm!("int3") };
    idt::BREAKPOINT_HITS.load(Ordering::SeqCst) == before + 1
}

// C10 ------------------------------------------------------------------
const UNMAPPED: u64 = 0x4000_0000; // just past the 1 GiB identity map
fn c10_page_fault() -> bool {
    let value = idt::probe_read(UNMAPPED);
    // Error code bit 0 (P) is clear for a not-present page.
    value == 0x100 && idt::last_fault_addr() == UNMAPPED && idt::last_fault_error() & 1 == 0
}

// C11 ------------------------------------------------------------------
fn c11_timer() -> bool {
    const WANT: u64 = 5; // five ticks at 100 Hz = 50 ms
    let start = irq::ticks();
    // SAFETY: enables maskable interrupts; the timer handler is installed.
    unsafe { asm!("sti") };
    let mut spins: u64 = 0;
    while irq::ticks() < start + WANT && spins < 1_000_000_000 {
        core::hint::spin_loop();
        spins += 1;
    }
    // SAFETY: restores the interrupt-disabled state used by the rest of the run.
    unsafe { asm!("cli") };
    irq::ticks() >= start + WANT
}

// C12 ------------------------------------------------------------------
static C12_RESULT: AtomicU64 = AtomicU64::new(0);
static C12_DONE: AtomicBool = AtomicBool::new(false);

fn c12_worker() {
    // The accumulator lives in a register across 100 context switches.
    let mut acc: u64 = 0x1234;
    for i in 0..100u64 {
        acc = acc.wrapping_mul(3).wrapping_add(i);
        sched::yield_now();
    }
    C12_RESULT.store(acc, Ordering::SeqCst);
    C12_DONE.store(true, Ordering::SeqCst);
}

fn c12_context_switch() -> bool {
    let mut expected: u64 = 0x1234;
    for i in 0..100u64 {
        expected = expected.wrapping_mul(3).wrapping_add(i);
    }
    C12_DONE.store(false, Ordering::SeqCst);
    if sched::spawn(c12_worker).is_none() {
        return false;
    }
    for _ in 0..100 {
        sched::yield_now();
    }
    while !C12_DONE.load(Ordering::SeqCst) {
        sched::yield_now();
    }
    C12_RESULT.load(Ordering::SeqCst) == expected
}

// C13 ------------------------------------------------------------------
static LOG: Global<[u8; 64]> = Global::new([0; 64]);
static LOG_LEN: AtomicU64 = AtomicU64::new(0);
static C13_DONE_A: AtomicBool = AtomicBool::new(false);
static C13_DONE_B: AtomicBool = AtomicBool::new(false);

fn log_id(id: u8) {
    let n = LOG_LEN.load(Ordering::SeqCst) as usize;
    if n < 64 {
        // SAFETY: single-core; index bounded above.
        unsafe { (*LOG.as_ptr())[n] = id };
        LOG_LEN.store(n as u64 + 1, Ordering::SeqCst);
    }
}

fn c13_worker_a() {
    for _ in 0..10 {
        log_id(1);
        sched::yield_now();
    }
    C13_DONE_A.store(true, Ordering::SeqCst);
}

fn c13_worker_b() {
    for _ in 0..10 {
        log_id(2);
        sched::yield_now();
    }
    C13_DONE_B.store(true, Ordering::SeqCst);
}

fn c13_round_robin() -> bool {
    LOG_LEN.store(0, Ordering::SeqCst);
    C13_DONE_A.store(false, Ordering::SeqCst);
    C13_DONE_B.store(false, Ordering::SeqCst);
    if sched::spawn(c13_worker_a).is_none() || sched::spawn(c13_worker_b).is_none() {
        return false;
    }
    for _ in 0..10 {
        log_id(0);
        sched::yield_now();
    }
    while !(C13_DONE_A.load(Ordering::SeqCst) && C13_DONE_B.load(Ordering::SeqCst)) {
        sched::yield_now();
    }
    if LOG_LEN.load(Ordering::SeqCst) != 30 {
        return false;
    }
    // SAFETY: single-core read of the log written above.
    let log = unsafe { &*LOG.as_ptr() };
    (0..30).all(|i| log[i] == [0u8, 1, 2][i % 3])
}

// C14 ------------------------------------------------------------------
fn syscall_raw(nr: u64, arg0: u64) -> u64 {
    let ret: u64;
    // SAFETY: `int 0x80` enters the syscall gate; the handler preserves all
    // registers except rax, which carries the result.
    unsafe {
        asm!("int 0x80", inout("rax") nr => ret, in("rdi") arg0, options(nostack));
    }
    ret
}

fn c14_syscall() -> bool {
    let pid = syscall_raw(syscall::SYS_GETPID, 0);
    let ticks = syscall_raw(syscall::SYS_TICKS, 0);
    let unknown = syscall_raw(99, 0);
    pid == sched::current_id() as u64 && ticks == irq::ticks() && unknown == syscall::ENOSYS
}

// C15 ------------------------------------------------------------------
fn c15_pci() -> bool {
    use driver_pci_core::{PciAddress, PciDeviceInfo};
    let blank = PciDeviceInfo {
        address: PciAddress { bus: 0, device: 0, function: 0 },
        vendor_id: 0,
        device_id: 0,
        class: 0,
        subclass: 0,
        header_type: 0,
        multi_function: false,
    };
    let mut devices = [blank; driver_pci_probe::MAX_ENUMERATED_DEVICES];
    // SAFETY: CPL0 with full port access; called once with a valid buffer.
    let count = unsafe { driver_pci_probe::pci_enumerate(&driver_pci_access::HardwareIo, &mut devices) };
    count >= 1 && devices[0].vendor_id != 0xFFFF
}

// C16 ------------------------------------------------------------------
fn c16_heap_stress() -> bool {
    for round in 0..1000u32 {
        let len = (round % 64) as usize;
        let mut v: Vec<u32> = Vec::with_capacity(16 + len);
        for i in 0..len as u32 {
            v.push(i ^ round);
        }
        let got: u32 = v.iter().fold(0u32, |acc, &x| acc.wrapping_add(x));
        let want: u32 = (0..len as u32).fold(0u32, |acc, i| acc.wrapping_add(i ^ round));
        if got != want {
            return false;
        }
    }
    heap::free_bytes() > 0
}

// C17 ------------------------------------------------------------------
fn c17_sse() -> bool {
    let cr0 = cpu::read_cr0();
    let cr4 = cpu::read_cr4();
    let flags_ok = cr0 & (1 << 2) == 0 && cr0 & (1 << 1) != 0 && cr4 & (1 << 9) != 0;
    // A real floating-point operation: faults (#UD) if SSE is not enabled.
    let x = core::hint::black_box(1.5f64) * 2.0;
    flags_ok && x == 3.0
}

// C18 ------------------------------------------------------------------
fn c18_bootloader_tag() -> bool {
    mb2::bootloader_name().is_some_and(|name| name.starts_with("GRUB"))
}
