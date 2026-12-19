# RunuX capability scorecard: 74.0% (37/50)

- Environment: `uefi`
- Generated: 2026-12-19T14:49:21+00:00
- Test run completed: yes
- Target: 60% -> **MEETS** target

| ID | Capability | Status | Reference subsystem |
|---|---|---|---|
| C01 | multiboot2_handoff | PASS | Boot handoff (Linux: arch/x86/boot, Multiboot2 info) |
| C02 | serial_uart_loopback | PASS | Early console (Linux: drivers/tty/serial/8250) |
| C03 | cpu_identification | PASS | CPU feature detection (Linux: arch/x86/kernel/cpu) |
| C04 | memory_map_parsing | PASS | Firmware memory map (Linux: arch/x86/kernel/e820.c) |
| C05 | physical_frame_allocator | PASS | Page allocator (Linux: mm/page_alloc.c) |
| C06 | kernel_heap | PASS | Kernel object allocator (Linux: mm/slub.c) |
| C07 | paging_map_new_page | PASS | Page-table management (Linux: arch/x86/mm/pgtable.c) |
| C08 | segment_registers | PASS | Segmentation / GDT state (Linux: arch/x86/kernel/cpu/common.c) |
| C09 | idt_breakpoint_roundtrip | PASS | Trap entry and return (Linux: arch/x86/entry) |
| C10 | page_fault_handler | PASS | Page-fault exception path (Linux: arch/x86/mm/fault.c) |
| C11 | pit_timer_interrupt | PASS | Timer interrupt (Linux: kernel/time, arch/x86/kernel/i8259.c) |
| C12 | context_switch_state | PASS | Context switch (Linux: arch/x86/entry/entry_64.S switch_to) |
| C13 | round_robin_scheduler | PASS | Scheduler fairness (Linux: kernel/sched) |
| C14 | syscall_int80_dispatch | PASS | System-call dispatch (Linux: arch/x86/entry/syscall_32.c) |
| C15 | pci_config_enumeration | PASS | PCI bus enumeration (Linux: drivers/pci/probe.c) |
| C16 | heap_stress_1000_cycles | PASS | Allocator under churn (Linux: kselftest/mm style) |
| C17 | fpu_sse_enabled | PASS | FPU/SSE state (Linux: arch/x86/kernel/fpu) |
| C18 | bootloader_identity_tag | PASS | Bootloader handoff metadata (Linux: boot_params / Multiboot2 tags) |
| C19 | preemptive_scheduling | PASS | Timer preemption (Linux: kernel/sched/core.c) |
| C20 | timed_sleep | PASS | Timed blocking (Linux: kernel/time/sleeptimeout) |
| C21 | irq_safe_spinlock | PASS | Spinlocks (Linux: kernel/locking) |
| C22 | blocking_mutex | PASS | Mutex (Linux: kernel/locking/mutex.c) |
| C23 | counting_semaphore | PASS | Semaphore (Linux: kernel/locking/semaphore.c) |
| C24 | message_channel_ipc | PASS | IPC queue (Linux: ipc/, fs/pipe.c) |
| C25 | software_timers | NOT IMPLEMENTED | Timer callbacks (Linux: kernel/time/timer.c) |
| C26 | workqueue_deferred | NOT IMPLEMENTED | Deferred work (Linux: kernel/workqueue.c) |
| C27 | page_unmap_tlb | PASS | Unmap and TLB flush (Linux: mm/memory.c) |
| C28 | write_protect_fault | PASS | Read-only pages (Linux: arch/x86/mm/fault.c) |
| C29 | no_execute_fault | PASS | NX / W^X (Linux: arch/x86/mm/setup_nx.c) |
| C30 | heap_coalescing | PASS | Free-block merging (Linux: mm/slub.c) |
| C31 | contiguous_frames | PASS | Multi-page allocation (Linux: mm/page_alloc.c) |
| C32 | divide_error_recovery | PASS | #DE handling (Linux: arch/x86/kernel/traps.c) |
| C33 | invalid_opcode_recovery | PASS | #UD handling (Linux: arch/x86/kernel/traps.c) |
| C34 | tsc_clock | PASS | High-resolution clock (Linux: arch/x86/kernel/tsc.c) |
| C35 | rtc_wall_clock | PASS | Wall-clock time (Linux: drivers/rtc) |
| C36 | kernel_log_ring | PASS | Kernel log buffer (Linux: kernel/printk) |
| C37 | ramfs_file_io | PASS | In-memory filesystem (Linux: fs/ramfs) |
| C38 | ramfs_directories | PASS | Path lookup (Linux: fs/namei.c) |
| C39 | file_descriptor_table | PASS | File descriptors (Linux: fs/file.c) |
| C40 | user_mode_ring3 | NOT IMPLEMENTED | User mode (Linux: arch/x86/entry) |
| C41 | user_syscall_path | NOT IMPLEMENTED | Syscalls from user space |
| C42 | user_memory_protection | NOT IMPLEMENTED | User/kernel isolation |
| C43 | elf_loader | NOT IMPLEMENTED | Program loading (Linux: fs/binfmt_elf.c) |
| C44 | user_fault_isolation | NOT IMPLEMENTED | Process fault containment |
| C45 | fork_copy_on_write | NOT IMPLEMENTED | fork (Linux: kernel/fork.c) |
| C46 | signals | NOT IMPLEMENTED | Signals (Linux: kernel/signal.c) |
| C47 | smp_secondary_cpu | NOT IMPLEMENTED | SMP bring-up (Linux: arch/x86/kernel/smpboot.c) |
| C48 | virtio_block_io | NOT IMPLEMENTED | Block I/O (Linux: drivers/block/virtio_blk.c) |
| C49 | virtio_net_io | NOT IMPLEMENTED | Networking (Linux: drivers/net/virtio_net.c) |
| C50 | acpi_table_parsing | NOT IMPLEMENTED | ACPI (Linux: drivers/acpi) |
