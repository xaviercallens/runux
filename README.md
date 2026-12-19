# RunuX

RunuX is an early-stage, open-source kernel written in Rust, with the goal of
being a memory-safe, readable alternative to kernels that are written in C. It
is **not production-grade**, and it does not yet do the things an operating
system needs (scheduling, virtual memory management, syscalls, filesystems).

What exists today is a small, bootable x86_64 kernel that:

- boots through **GRUB** on BIOS (Multiboot2) or **UEFI** (GRUB EFI) disks,
- switches the CPU from 32-bit protected mode into **64-bit long mode** with
  identity-mapped page tables,
- writes diagnostics to the **COM1 serial port**, programmed as a 16550 UART,
- exercises a `no_std` Rust type (`kernel_types::SafePageFrame`) that rejects
  null pointers,
- enumerates the **PCI bus** through configuration mechanism #1 (ports
  `0xCF8`/`0xCFC`) and prints the devices it finds.

It runs under QEMU and on Google Compute Engine (UEFI VMs).

## Status

| Area | Status | How it is checked |
|---|---|---|
| Long-mode boot via GRUB Multiboot2 (BIOS) | Works | `scripts/x86_64_boot_test.sh` (QEMU) |
| Boot from a UEFI GPT disk | Works | `scripts/gce/build_uefi_disk.sh` + `scripts/gce/uefi_boot_test.sh` (QEMU + OVMF) |
| Boot on Compute Engine (UEFI, `e2-micro`) | See [Measured results](#measured-results) | `scripts/gce/gce_boot_test.sh` |
| Serial console (16550 UART) | Works | Banner lines in the boot tests |
| PCI config-space enumeration | Works on QEMU and GCE | Banner lines; `driver_pci_*` unit tests |
| Scheduler, virtual memory, syscalls, filesystems | **Not implemented** | — |

## Repository layout

```
Cargo.toml                 workspace for the library crates
crates/
  kernel_types/            FFI-friendly kernel types and checked wrappers
  driver_pci_core/         PCI address and device types
  driver_pci_access/       configuration-space access (ports 0xCF8/0xCFC)
  driver_pci_probe/        bus enumeration logic and replay tests
kernel/x86_64/             the bootable kernel (standalone crate, own linker script)
scripts/
  x86_64_boot_test.sh      build ISO, boot under QEMU (BIOS/Multiboot2)
  gce/build_uefi_disk.sh   build a UEFI GPT disk image (for QEMU and GCE)
  gce/uefi_boot_test.sh    boot that disk under QEMU + OVMF
  gce/gce_boot_test.sh     import the disk to GCE, boot a VM, read serial, clean up
```

## Building and testing

Requirements (Debian/Ubuntu): a Rust toolchain, `qemu-system-x86`,
`grub-pc-bin`, `grub-efi-amd64-bin`, `grub-common`, `xorriso`, `mtools`,
`gdisk`, `dosfstools`, and `ovmf` for the UEFI test.

```bash
# Library tests
cargo test --workspace

# Kernel + BIOS boot test under QEMU
bash scripts/x86_64_boot_test.sh

# UEFI disk image and boot test under QEMU + OVMF
(cd kernel/x86_64 && CARGO_TARGET_DIR=$PWD/../../target cargo build --release)
bash scripts/gce/build_uefi_disk.sh out
OVMF_CODE=/usr/share/OVMF/OVMF_CODE_4M.fd \
  bash scripts/gce/uefi_boot_test.sh out/work/disk.raw --timeout 90
```

To run on Google Cloud, you need a project with billing enabled and `gcloud`
authenticated. The script creates a bucket, a custom image, and a VM, reads the
serial log, and deletes all three on exit:

```bash
bash scripts/gce/gce_boot_test.sh out/runux-disk.tar.gz --zone us-central1-a
```

## Measured results

Measured on 2026-12-19 on the commit that introduced this repository.

- `cargo test --workspace`: 21 tests pass (`kernel_types` 5 unit + 7
  integration; `driver_pci_core` 5; `driver_pci_access` 2; `driver_pci_probe`
  replay 2).
- BIOS boot under QEMU 10.2.1 + SeaBIOS: **pass** (exit code 1, all banner
  lines present).
- UEFI boot under QEMU 10.2.1 + OVMF: **pass** (exit code 1, all banner lines
  present).
- Google Compute Engine (`e2-micro`, `us-central1-a`, UEFI image imported
  from `runux-disk.tar.gz`, 2.6 MB): **pass**. The serial console shows the
  GRUB/firmware lines, then the RunuX banner, the two `SafePageFrame` checks,
  the PCI enumeration (7 devices on the Google VM), and the success line. The
  script deleted the instance, image, and bucket afterwards.

An earlier GCE run produced garbled serial output, because the kernel wrote to
the UART without configuring it. The current harness programs the UART first
and waits for the transmit register before each byte; the same disk booted
cleanly on the second run.

## Known limitations

- The identity map covers the first 1 GiB only.
- On real hardware the kernel stops with `hlt` after printing its banner; the
  success exit code is only meaningful under QEMU's `isa-debug-exit` device.
- `kernel_types` contains `#![allow(clippy::all, clippy::pedantic)]`, and the
  workspace suppresses rustc warnings in `.cargo/config.toml`. Both should be
  removed and the warnings fixed.
- Only the PCI code path is exercised by the kernel; `kernel_types` contains
  checked wrappers that are tested in isolation, not in a running kernel.

## Contributing

Contributions are welcome. Please keep claims tied to commands you have run:
include the command and its output when you report that something works. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT License with Citation Requirement. See [LICENSE](LICENSE).
