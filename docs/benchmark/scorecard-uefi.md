# RunuX capability scorecard: 100.0% (18/18)

- Environment: `uefi`
- Generated: 2026-12-19T14:03:19+00:00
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
