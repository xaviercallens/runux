# RunuX capability benchmark

This document defines how RunuX measures "working kernel functionality". The
score is the fraction of 50 capabilities whose in-kernel test passes, measured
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
- The score is `passed / 50`. The target is **60%**, which means at least 30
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
| C19 | preemptive_scheduling | Two threads that never yield both make progress | Timer preemption (Linux: kernel/sched/core.c) |
| C20 | timed_sleep | sleep(n) returns after at least n ticks while another thread runs | Timed blocking (Linux: kernel/time/sleeptimeout) |
| C21 | irq_safe_spinlock | Preempted threads increment under the lock without lost updates | Spinlocks (Linux: kernel/locking) |
| C22 | blocking_mutex | Contending thread blocks, is woken, and totals are exact | Mutex (Linux: kernel/locking/mutex.c) |
| C23 | counting_semaphore | At most N holders at once | Semaphore (Linux: kernel/locking/semaphore.c) |
| C24 | message_channel_ipc | Bounded channel delivers 100 messages in order with blocking | IPC queue (Linux: ipc/, fs/pipe.c) |
| C25 | software_timers | Callbacks fire in deadline order | Timer callbacks (Linux: kernel/time/timer.c) |
| C26 | workqueue_deferred | Queued work runs on a worker thread | Deferred work (Linux: kernel/workqueue.c) |
| C27 | page_unmap_tlb | Access after unmap faults | Unmap and TLB flush (Linux: mm/memory.c) |
| C28 | write_protect_fault | Write to a read-only page faults with P and W set | Read-only pages (Linux: arch/x86/mm/fault.c) |
| C29 | no_execute_fault | Instruction fetch from an NX page faults | NX / W^X (Linux: arch/x86/mm/setup_nx.c) |
| C30 | heap_coalescing | A large block fits in space freed by small neighbours | Free-block merging (Linux: mm/slub.c) |
| C31 | contiguous_frames | 16 physically contiguous frames | Multi-page allocation (Linux: mm/page_alloc.c) |
| C32 | divide_error_recovery | Divide by zero is caught and execution continues | #DE handling (Linux: arch/x86/kernel/traps.c) |
| C33 | invalid_opcode_recovery | ud2 is caught and execution continues | #UD handling (Linux: arch/x86/kernel/traps.c) |
| C34 | tsc_clock | TSC is monotonic and calibrates against the PIT | High-resolution clock (Linux: arch/x86/kernel/tsc.c) |
| C35 | rtc_wall_clock | CMOS date is valid | Wall-clock time (Linux: drivers/rtc) |
| C36 | kernel_log_ring | Printed text can be read back from memory | Kernel log buffer (Linux: kernel/printk) |
| C37 | ramfs_file_io | Create, write, read, unlink | In-memory filesystem (Linux: fs/ramfs) |
| C38 | ramfs_directories | Nested directories, readdir, non-empty rmdir refused | Path lookup (Linux: fs/namei.c) |
| C39 | file_descriptor_table | open/read/write/close with offsets and EBADF | File descriptors (Linux: fs/file.c) |
| C40 | user_mode_ring3 | Code runs at CPL 3 and returns | User mode (Linux: arch/x86/entry) |
| C41 | user_syscall_path | User program calls into the kernel and gets results | Syscalls from user space |
| C42 | user_memory_protection | User access to kernel memory faults | User/kernel isolation |
| C43 | elf_loader | An ELF64 image is loaded and run | Program loading (Linux: fs/binfmt_elf.c) |
| C44 | user_fault_isolation | A faulting user program is killed, kernel continues | Process fault containment |
| C45 | fork_copy_on_write | Child and parent diverge after write | fork (Linux: kernel/fork.c) |
| C46 | signals | Handler runs in the target | Signals (Linux: kernel/signal.c) |
| C47 | smp_secondary_cpu | A second CPU executes kernel code | SMP bring-up (Linux: arch/x86/kernel/smpboot.c) |
| C48 | virtio_block_io | Every virtio disk checked passes, and there is at least one. A test disk (virtio-blk or virtio-scsi, marked in sector 0): the known pattern is read, a sector written and read back, over 2^16 requests complete. Any other virtio-scsi disk, such as the GCE boot disk, is only read: GPT header and entry CRC32s match, over 2^16 INQUIRY requests return the same data, a write is refused | Block I/O (Linux: drivers/block/virtio_blk.c) |
| C49 | virtio_net_io | On every virtio card (modern or legacy): a DHCP offer arrives, then 12 ARP requests to the offered router get replies | Networking (Linux: drivers/net/virtio_net.c) |
| C50 | acpi_table_parsing | RSDP and MADT checksums verify | ACPI (Linux: drivers/acpi) |

## Catalogue versions

- **v1** (C01-C18) covered only what the first kernel already did, so it scored
  100% and said little. Its scores are not comparable with v2.
- **v2** (C01-C50) was fixed before the new capabilities were written. A
  capability without an implementation prints `TODO` and counts as failed.

Still outside the catalogue: page reclaim, permissions and credentials, USB,
power management, and most of what makes Linux large.

## Changes to C48 and C49

Compute Engine `e2` VMs have a virtio-scsi boot disk and a virtio-net card that
offer only the legacy interface (revision 0, I/O BAR0, no virtio vendor
capability; the `[PCI]` lines at boot show this).

- C48 was: a virtio-blk test disk. It now also covers virtio-scsi. The GCE boot
  disk is the only disk there, so nothing is written to it: the driver refuses
  writes unless it has read the test magic in sector 0. The read-only case
  therefore proves device-to-memory transfers, not writes.
- C49 was: ARP to the fixed addresses of QEMU user networking. The address and
  router now come from a DHCP offer, so the same test works on both networks.
  No lease is requested.
