// RunuX x86_64 kernel. Multiboot2 entry (BIOS or UEFI via GRUB) clears .bss,
// records the Multiboot2 handoff, builds identity-mapped page tables, enters
// 64-bit long mode and calls `kmain`. `kmain` brings up the subsystems and then
// runs the in-kernel capability tests (see docs/BENCHMARK.md), printing one
// `[CAP] Cxx PASS|FAIL` line per capability and a `[SUMMARY]` line.
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
mod serial;
mod acpi;
mod bench;
mod cpu;
mod deferred;
mod entry;
mod frames;
mod gdt;
mod heap;
mod idt;
mod irq;
mod linux;
mod mb2;
mod netsock;
mod mem;
mod paging;
mod port;
mod process;
mod random;
mod sched;
mod seccomp;
mod smp;
mod smp_job;
mod smp_rows;
mod sync;
mod syscall;
mod testing;
mod tests;
mod tests_acpi;
mod tests_deferred;
mod tests_errors;
mod tests_fork;
mod tests_gpu;
mod tests_klog;
mod tests_linux;
mod tests_seccomp;
mod tests_random;
mod tests_smp;
mod tests_user;
mod tests_v2;
mod tests_virtio;
mod time;
mod uspace;
mod virtio;
mod virtio_gpu;
mod virtio_scsi;

use core::arch::global_asm;
use core::panic::PanicInfo;

#[no_mangle]
pub extern "C" fn rust_eh_personality() {}

global_asm!(
    r#"
.section .multiboot2, "a"
.align 8
mb2_header_start:
    .long 0xE85250D6
    .long 0
    .long mb2_header_end - mb2_header_start
    .long -(0xE85250D6 + 0 + (mb2_header_end - mb2_header_start))
    .align 8
    .word 0
    .word 0
    .long 8
mb2_header_end:

.section .bss
.align 4
.global mb2_magic
mb2_magic:
    .skip 4
.global mb2_info_ptr
mb2_info_ptr:
    .skip 4
.align 4096
pml4_table:
    .skip 4096
pdpt_table:
    .skip 4096
pd_table:
    .skip 4096
.align 16
stack_bottom:
    .skip 16384
stack_top:

.section .rodata
.align 8
gdt64:
    .quad 0
    .quad 0x00AF9A000000FFFF
    .quad 0x00AF92000000FFFF
gdt64_end:
gdt64_ptr:
    .word gdt64_end - gdt64 - 1
    .quad gdt64

.section .text
.code32
.global _start
_start:
    cli
    mov esp, offset stack_top

    # Keep the Multiboot2 handoff registers before .bss is cleared.
    mov edx, eax            # magic (0x36D76289)
    mov esi, ebx            # physical address of the Multiboot2 info block

    # Zero .bss (page tables, stacks, heap, kernel statics).
    mov edi, offset __bss_start
    mov ecx, offset __bss_end
    sub ecx, edi
    xor eax, eax
    rep stosb

    mov dword ptr [mb2_magic], edx
    mov dword ptr [mb2_info_ptr], esi

    # PML4[0] = &pdpt_table | PRESENT|WRITABLE
    mov eax, offset pdpt_table
    or eax, 3
    mov dword ptr [pml4_table], eax
    mov dword ptr [pml4_table+4], 0

    # PDPT[0] = &pd_table | PRESENT|WRITABLE
    mov eax, offset pd_table
    or eax, 3
    mov dword ptr [pdpt_table], eax
    mov dword ptr [pdpt_table+4], 0

    # Fill PD: 512 x 2MiB pages, identity-mapped, present|writable|huge
    mov edi, offset pd_table
    xor ebx, ebx
    mov ecx, 512
fill_pd:
    mov eax, ebx
    or eax, 0x83
    mov dword ptr [edi], eax
    mov dword ptr [edi+4], 0
    add ebx, 0x200000
    add edi, 8
    loop fill_pd

    mov eax, offset pml4_table
    mov cr3, eax

    mov eax, cr4
    or eax, 0x20
    mov cr4, eax

    mov ecx, 0xC0000080
    rdmsr
    or eax, 0x100
    wrmsr

    mov eax, cr0
    or eax, 0x80000000
    mov cr0, eax

    lgdt [gdt64_ptr]

    ljmp 0x08, offset long_mode_entry

.code64
long_mode_entry:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    mov ss, ax

    mov rsp, offset stack_top
    xor rbp, rbp
    and rsp, -16

    call kmain

    cli
2:
    hlt
    jmp 2b
"#
);

#[no_mangle]
pub extern "C" fn kmain() -> ! {
    serial::init();
    linux::syslog::start_clock();
    cpu::enable_sse();
    kprintln!("[INFO] RunuX x86_64 kernel: long mode, Multiboot2 handoff");

    cpu::enable_page_protection();
    gdt::install();
    entry::install();
    cpu::enable_pcid();
    heap::init();
    frames::init();
    idt::install();
    irq::init();
    sched::init();
    random::init();
    // Application processors: own stack, GDT/TSS, IDT and timer; no tasks.
    smp::boot();
    // Host-side check of the 2D path (scripts/virtio_gpu_screendump.sh): draw,
    // then halt with the frame on the scanout; nothing else runs.
    if mb2::command_line().is_some_and(|c| c.split_whitespace().any(|w| w == "gpu_hold")) {
        kprintln!("[GPU] FAIL virtio_gpu_2d (hold): {:?}", tests_gpu::virtio_gpu_2d(true));
        port::qemu_exit(0x11);
    }

    let (_passed, _failed) = testing::run_all(tests::ALL);
    // Outside the scored catalogue: needs QEMU's user network (see the test).
    match tests_virtio::net_arp_icmp() {
        Some(true) => kprintln!("[NET] PASS net_arp_icmp"),
        Some(false) => {
            kprintln!("[NET] FAIL net_arp_icmp");
            port::qemu_exit(0x11);
        }
        None => kprintln!("[NET] NOT RUN net_arp_icmp"),
    }
    // Outside the scored catalogue: needs `-device virtio-gpu-pci`.
    match tests_gpu::virtio_gpu_display_info() {
        Some(true) => kprintln!("[GPU] PASS virtio_gpu_display_info"),
        Some(false) => {
            kprintln!("[GPU] FAIL virtio_gpu_display_info");
            port::qemu_exit(0x11);
        }
        None => kprintln!("[GPU] NOT RUN virtio_gpu_display_info"),
    }
    match tests_gpu::virtio_gpu_2d(false) {
        Some(true) => kprintln!("[GPU] PASS virtio_gpu_2d"),
        Some(false) => {
            kprintln!("[GPU] FAIL virtio_gpu_2d");
            port::qemu_exit(0x11);
        }
        None => kprintln!("[GPU] NOT RUN virtio_gpu_2d"),
    }
    bench::run();
    // A failure here fails the whole boot: the success line is never printed.
    if !tests_linux::run_all() {
        port::qemu_exit(0x11);
    }
    if !tests_errors::run_all() {
        port::qemu_exit(0x11);
    }
    if !tests_klog::run_all() {
        port::qemu_exit(0x11);
    }
    if !tests_linux::kselftest() {
        port::qemu_exit(0x11);
    }
    if !tests_seccomp::run() {
        port::qemu_exit(0x11);
    }
    if !tests_random::run_all() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> lmbench`.
    let requested = mb2::command_line().is_some_and(|c| c.split_whitespace().any(|w| w == "lmbench"));
    if requested && !tests_linux::lmbench() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> busybox` with the binary as module.
    if mb2::command_line().is_some_and(|c| c.split_whitespace().any(|w| w == "busybox")) && !tests_linux::busybox() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> netsrv`.
    let serve = mb2::command_line().is_some_and(|c| c.split_whitespace().any(|w| w == "netsrv"));
    if serve && !tests_linux::udp_server() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> worker` with the H3 sweep worker
    // as module (scripts/h3_sweep.sh).
    if mb2::command_line().is_some_and(|c| c.split_whitespace().any(|w| w == "worker")) && !tests_linux::sweep_worker() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> smpjob=ROUNDS` times two compute
    // jobs on CPU 0 alone against CPU 0 and AP 1 (docs/SMP.md).
    let smpjob = mb2::command_line().and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("smpjob=")));
    if let Some(rounds) = smpjob {
        if !smp_job::bench(9, rounds.parse().unwrap_or(0)) {
            port::qemu_exit(0x11);
        }
    }
    // Only on request: `multiboot2 <kernel> g4local=D:D:...` times INT8
    // products on CPU 0 alone against every online CPU (G4b, docs/G4_OFFLOAD.md).
    let g4local = mb2::command_line().and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("g4local=")));
    if let Some(dims) = g4local {
        if !smp_rows::bench(dims, 7, "G4B") {
            port::qemu_exit(0x11);
        }
    }
    if !smp::report_ticks() {
        port::qemu_exit(0x11);
    }
    // Only on request: `multiboot2 <kernel> offload=PORT` with the G4 offload
    // client as module (scripts/g4_offload.sh).
    let offload = mb2::command_line().and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("offload=")));
    if let Some(port) = offload {
        if !tests_linux::offload_client(port) {
            port::qemu_exit(0x11);
        }
    }
    kprintln!("[SUCCESS] RunuX x86_64 kernel finished its test run");
    port::qemu_exit(0x00)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial::print_level(kcore::klog::EMERG, format_args!("\n[PANIC] {}\n", info));
    port::qemu_exit(0x11)
}
