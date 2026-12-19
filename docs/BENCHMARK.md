# RunuX capability benchmark

This document defines how RunuX measures "working kernel functionality". The
score is the fraction of 18 capabilities whose in-kernel test passes, measured
on QEMU (BIOS and UEFI) and on a Google Compute Engine VM.

## Reference

There is no single numeric benchmark for "a kernel's functionality." The
reference used here is the set of core subsystems a C kernel in the Linux style
must provide, taken from the Linux source tree layout. Each capability below
names the Linux subsystem it corresponds to. This is a **proxy**: Linux itself
has tens of thousands of tests (kselftest, LTP), and this benchmark covers a
small, bounded part of the kernel. A score here does not mean "X% of Linux."

## Scoring

- Each capability is one test in `kernel/x86_64/src/tests.rs`.
- A test passes only when it measures the behaviour directly (for example, a
  real interrupt, a real context switch, or a value read back from a mapped
  page). Fixed return values do not count.
- The kernel prints `[CAP] Cxx PASS|FAIL name` for every test and a
  `[SUMMARY]` line. A capability missing from the log counts as not passed.
- The score is `passed / 18`. The target is **60%**, which means at least 11
  capabilities pass. `scripts/bench/score.py` computes it from the serial log.
- A run counts only if the kernel reaches `[SUCCESS] ... finished its test run`.

## Capabilities

| ID | Capability | Pass criterion (measured) | Reference subsystem (Linux) |
|---|---|---|---|
| C01 | Multiboot2 handoff | Magic `0x36D76289` saved; info block address and size are sane | `arch/x86/boot` |
| C02 | Serial UART loopback | Byte written to THR is read back from RBR in loopback mode | `drivers/tty/serial/8250` |
| C03 | CPU identification | `cpuid` leaf 0 reports a vendor and leaf `0x80000001` reports long mode | `arch/x86/kernel/cpu` |
| C04 | Firmware memory map | At least one available region, at least 64 MiB usable | `arch/x86/kernel/e820.c` |
| C05 | Physical frame allocator | 64 distinct, 4 KiB-aligned frames inside managed RAM; freed frame is reused | `mm/page_alloc.c` |
| C06 | Kernel heap | `Box` reuses a freed block; a 1000-element `Vec` sums correctly | `mm/slub.c` |
| C07 | Paging: map a new page | Page mapped at 512 GiB reads back the value written through the physical frame | `arch/x86/mm/pgtable.c` |
| C08 | Segment registers | `CS == 0x08` (kernel code) and `SS == 0x10` (kernel data) | `arch/x86/kernel/cpu/common.c` |
| C09 | Trap entry and return | `int3` runs the handler and execution resumes after it | `arch/x86/entry` |
| C10 | Page-fault handler | Read of an unmapped address is caught; CR2 and the error code are correct | `arch/x86/mm/fault.c` |
| C11 | Timer interrupt | PIT IRQ0 delivers at least five ticks (about 50 ms) with interrupts on | `kernel/time`, `arch/x86/kernel/i8259.c` |
| C12 | Context switch | A thread keeps a 100-step accumulator across 100 switches; result matches a non-scheduled run | `arch/x86/entry/entry_64.S` (`switch_to`) |
| C13 | Round-robin scheduler | Three tasks interleave strictly 0,1,2,0,1,2,... for 30 steps | `kernel/sched` |
| C14 | System-call dispatch | `int 0x80` returns the caller's task id, the tick count, and `ENOSYS` for unknown numbers | `arch/x86/entry/syscall_32.c` |
| C15 | PCI enumeration | Configuration space is read; at least one device is found | `drivers/pci/probe.c` |
| C16 | Allocator under churn | 1000 allocate/fill/sum cycles with mixed sizes produce correct data | kselftest `mm` style |
| C17 | FPU/SSE enabled | `CR0.EM=0`, `CR0.MP=1`, `CR4.OSFXSR=1`; an `f64` multiply executes | `arch/x86/kernel/fpu` |
| C18 | Bootloader metadata | The Multiboot2 bootloader-name tag is present and starts with `GRUB` | `boot_params` / Multiboot2 tags |

## What the benchmark does not cover

- User mode (ring 3), process isolation, and `exec`.
- Preemptive scheduling (threads switch only at `yield_now`).
- Virtual memory for user space, copy-on-write, and page reclaim.
- Filesystems, block and network drivers, and SMP.
- Suspend, power management, and ACPI.

Adding a capability means adding a test that measures it, a line in
`tests.rs`, a row in this table, and an entry in `CATALOGUE` in
`scripts/bench/score.py`. Scores are compared only when the catalogue is
the same.
