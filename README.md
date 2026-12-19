# RunuX

RunuX is an early-stage, open-source kernel written in Rust, with the goal of
being a memory-safe, readable alternative to kernels that are written in C. It
is **not production-grade**. It does not yet run user programs, and it has no
filesystems, network stack, or SMP.

The kernel is measured against a capability benchmark (see
[docs/BENCHMARK.md](docs/BENCHMARK.md)). The current scorecard is in
[docs/benchmark/SCORECARD.md](docs/benchmark/SCORECARD.md).

## What the kernel does today

Boots through **GRUB** on BIOS (Multiboot2) or on **UEFI** (GRUB EFI disks), then
runs 18 in-kernel capability tests on real hardware state:

- Multiboot2 handoff, bootloader metadata, and memory-map parsing
- COM1 serial console with a UART loopback self-test
- CPU identification (`cpuid`), long mode, segment registers, FPU/SSE enablement
- Physical frame allocator and a 1 MiB kernel heap (`alloc` crate)
- Paging: a new 4 KiB mapping created outside the identity map
- IDT and trap dispatch: breakpoint round-trip and page-fault recovery (CR2)
- PIC remap and PIT timer at 100 Hz, with end-of-interrupt handling
- Cooperative kernel threads with a real context switch and round-robin scheduling
- System calls through `int 0x80`
- PCI configuration-space enumeration

It runs under QEMU and on Google Compute Engine (UEFI VMs).

## Status

| Area | Status | Checked by |
|---|---|---|
| Capability benchmark | **18/18** on QEMU BIOS, QEMU UEFI, and GCE | `scripts/loop/kernel_loop.sh`, `scripts/bench/score.py` |
| Host unit tests | 21 pass | `cargo test --workspace` |
| User mode (ring 3), processes, `exec` | Not implemented | — |
| Preemptive scheduling | Not implemented (threads yield) | — |
| Filesystems, block and network drivers, SMP | Not implemented | — |

## Repository layout

```
Cargo.toml                 workspace for the library crates
crates/
  kernel_types/            FFI-friendly kernel types and checked wrappers
  driver_pci_core/         PCI address and device types
  driver_pci_access/       configuration-space access (ports 0xCF8/0xCFC)
  driver_pci_probe/        bus enumeration logic and replay tests
kernel/x86_64/             the kernel (standalone crate, own linker script)
  src/main.rs              Multiboot2 entry, boot page tables, kmain
  src/tests.rs             the 18 capability tests
  src/idt.rs, irq.rs       traps, PIC/PIT timer
  src/frames.rs, heap.rs   physical frames, kernel heap
  src/paging.rs            page mapping
  src/sched.rs, syscall.rs threads and system calls
docs/
  BENCHMARK.md             what each capability means and how it is scored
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

Requirements (Debian/Ubuntu): a Rust toolchain, `qemu-system-x86`,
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

All runs use the same kernel commit. Logs are in
[docs/benchmark/logs](docs/benchmark/logs).

| Environment | Result | Log |
|---|---|---|
| QEMU 10.2.1 + SeaBIOS (GRUB Multiboot2) | 18/18 (100%) | `docs/benchmark/logs/bios.log` |
| QEMU 10.2.1 + OVMF (GRUB EFI, GPT disk) | 18/18 (100%) | `docs/benchmark/logs/uefi.log` |
| Google Compute Engine `e2-micro`, `us-central1-a`, UEFI | 18/18 (100%) | `docs/benchmark/logs/gce.log` |

The GCE run imported the disk as a custom image, booted it, read the serial
console, and deleted the instance, image, and bucket afterwards.

The 100% result measures the 18-capability proxy in
[docs/BENCHMARK.md](docs/BENCHMARK.md). It is not 100% of Linux, and it is not a
measure of production readiness. The benchmark is small on purpose, and it is
meant to grow.

## Known limitations

- Threads switch only when they call `yield_now`. There is no timer preemption.
- The identity map covers the first 1 GiB. The frame allocator manages only that range.
- The heap does not coalesce freed blocks, and it is not interrupt-safe.
- Exceptions other than breakpoint and page fault stop the kernel with a `FATAL` line.
- `kernel_types` and `driver_pci_core` contain `#![allow(clippy::all, ...)]`,
  and `.cargo/config.toml` suppresses rustc warnings. Both should be removed
  and the warnings fixed.
- `kernel_types/src/verus_proofs.rs` is an orphaned leftover that is not
  compiled and is not in the repository.

## Contributing

Contributions are welcome. Please keep claims tied to commands you have run:
include the command and its output when you report that something works. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT License with Citation Requirement. See [LICENSE](LICENSE).
