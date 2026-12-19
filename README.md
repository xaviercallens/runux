# RunuX

RunuX is an early-stage, open-source kernel written in Rust, with the goal of
being a memory-safe, readable alternative to kernels that are written in C. It
is **not production-grade**. It does not yet run user programs, and it has no
disk filesystem, device drivers for storage or network, or SMP.

The kernel is measured against a capability benchmark (see
[docs/BENCHMARK.md](docs/BENCHMARK.md)). The current scorecard is in
[docs/benchmark/SCORECARD.md](docs/benchmark/SCORECARD.md).

## What the kernel does today

Boots through **GRUB** on BIOS (Multiboot2) or on **UEFI** (GRUB EFI disks), then
runs a 50-item capability benchmark, of which 37 are implemented and tested:

- Multiboot2 handoff, bootloader metadata, and memory-map parsing
- COM1 serial console with a UART loopback self-test
- CPU identification (`cpuid`), long mode, segment registers, FPU/SSE enablement
- Physical frame allocator and a 1 MiB kernel heap (`alloc` crate)
- Paging: a new 4 KiB mapping created outside the identity map
- IDT and trap dispatch: breakpoint round-trip and page-fault recovery (CR2)
- PIC remap and PIT timer at 100 Hz, with end-of-interrupt handling
- Kernel threads: cooperative and timer-preemptive round-robin, sleep
- Spinlock, mutex, semaphore, bounded message channel
- Page unmap, read-only and no-execute protection; `#DE`, `#UD`, `#PF` recovery
- TSC, CMOS clock, kernel log ring
- In-memory filesystem with directories and file descriptors
- System calls through `int 0x80`
- PCI configuration-space enumeration

It runs under QEMU and on Google Compute Engine (UEFI VMs).

## Status

| Area | Status | Checked by |
|---|---|---|
| Capability benchmark | 37/50 (74%); [scorecard](docs/benchmark/SCORECARD.md) | `scripts/bench/score.py` |
| Rust vs C timing, six hot paths | within +20% per operation; [method and results](docs/PERFORMANCE.md) | `scripts/bench/perf.py` |
| User mode, processes, ELF loading, signals, `fork` | Not implemented | — |
| SMP, virtio block and network, ACPI | Not implemented | — |

## Repository layout

```
Cargo.toml                 workspace for the library crates
crates/
  kcore/                   bitmap, heap, queue, log ring, ramfs (host unit-tested)
  kernel_types/            FFI-friendly kernel types and checked wrappers
  driver_pci_core/         PCI address and device types
  driver_pci_access/       configuration-space access (ports 0xCF8/0xCFC)
  driver_pci_probe/        bus enumeration logic and replay tests
kernel/x86_64/             the kernel (standalone crate, own linker script)
  src/main.rs              Multiboot2 entry, boot page tables, kmain
  src/tests.rs, tests_v2.rs  capability tests
  src/bench.rs, c/twins.c  Rust vs C timing
  src/idt.rs, irq.rs       traps, PIC/PIT timer
  src/frames.rs, heap.rs   physical frames, kernel heap
  src/paging.rs            page mapping
  src/sched.rs, syscall.rs threads and system calls
docs/
  BENCHMARK.md             what each capability means and how it is scored
  PERFORMANCE.md           Rust vs C method and results
  LOOP.md                  the measure / improve loop
  benchmark/               scorecards and the serial logs they were scored from
scripts/
  x86_64_boot_test.sh      build ISO, boot under QEMU (BIOS/Multiboot2)
  gce/build_uefi_disk.sh   build a UEFI GPT disk image (for QEMU and GCE)
  gce/uefi_boot_test.sh    boot that disk under QEMU + OVMF
  gce/gce_boot_test.sh     import the disk to GCE, boot a VM, save serial, clean up
  bench/score.py           score a serial log against the benchmark
  loop/kernel_loop.sh      one full measure iteration (host, BIOS, UEFI, optional GCE)
.github/workflows/ci.yml   host tests, QEMU boots, and the 60% benchmark gate
```

## Building and testing

Requirements (Debian/Ubuntu): a Rust toolchain with the
`x86_64-unknown-none` target, `gcc`, `qemu-system-x86`,
`grub-pc-bin`, `grub-efi-amd64-bin`, `grub-common`, `xorriso`, `mtools`,
`gdisk`, `dosfstools`, `python3`, and `ovmf` for the UEFI run.

```bash
# Measure everything the loop measures (QEMU only)
scripts/loop/kernel_loop.sh

# Same, and also boot on a small Compute Engine VM (creates and deletes its own resources)
scripts/loop/kernel_loop.sh --gce --target 60
```

Single steps:

```bash
cargo test --workspace                       # host unit tests
bash scripts/x86_64_boot_test.sh            # BIOS boot + capability tests (QEMU)
bash scripts/gce/build_uefi_disk.sh out     # UEFI disk image
OVMF_CODE=/usr/share/OVMF/OVMF_CODE_4M.fd \
  bash scripts/gce/uefi_boot_test.sh out/work/disk.raw --timeout 90
bash scripts/gce/gce_boot_test.sh out/runux-disk.tar.gz --zone us-central1-a
python3 scripts/bench/score.py --log serial.log --env my-run --target 60
```

## Measured results

See [docs/benchmark/SCORECARD.md](docs/benchmark/SCORECARD.md),
[docs/PERFORMANCE.md](docs/PERFORMANCE.md), and the serial logs they were
scored from in [docs/benchmark/logs](docs/benchmark/logs). The score is against
RunuX's own capability list. It is not a percentage of Linux.

## Known limitations

- Single CPU. Everything runs in kernel mode.
- Preemption is off by default; tests that need it turn it on.
- At most 8 kernel threads. The frame allocator manages only the first 1 GiB.
- The heap is a 1 MiB first-fit list, so allocation time grows with fragmentation.
- The filesystem lives in memory and is not wired to system calls.
- `kernel_types` and `driver_pci_core` contain `#![allow(clippy::all, ...)]`.
  It should be removed and the warnings fixed.

## Contributing

Contributions are welcome. Please keep claims tied to commands you have run:
include the command and its output when you report that something works. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT License with Citation Requirement. See [LICENSE](LICENSE).
