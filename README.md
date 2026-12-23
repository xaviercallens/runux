# RunuX

RunuX is an early-stage, open-source kernel written in Rust, with the goal of
being a memory-safe, readable alternative to kernels that are written in C. It
is **not production-grade**. It runs a small embedded ELF64 test program in ring
3, with `fork` (copy-on-write) and signals, and starts secondary CPUs, but has no
disk filesystem, full network protocol stack (only ARP, ICMP echo and UDP), or SMP scheduling.

The kernel is measured against a capability benchmark (see
[docs/BENCHMARK.md](docs/BENCHMARK.md)). The current scorecard is in
[docs/benchmark/SCORECARD.md](docs/benchmark/SCORECARD.md).

A paper-style write-up of the work to date (LaTeX source and PDF, for Zenodo) is
in [`paper/`](paper/).

## What the kernel does today

Boots through **GRUB** on BIOS (Multiboot2) or on **UEFI** (GRUB EFI disks), then
runs a 50-item capability benchmark:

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
- A subset of the Linux x86_64 system-call ABI through `syscall`, enough for a
  static, freestanding Linux executable linked at the usual address
  (`src/linux.rs`, `src/entry.rs`, `user/linux.c`; see below)
- PCI configuration-space enumeration
- Virtio block, SCSI and network devices over split virtqueues, modern and
  legacy transports (`src/virtio.rs`, `src/virtio_scsi.rs`)
- Ring 3: per-process address spaces, a TSS kernel stack per task, an ELF64
  loader with W^X, checked user pointers, and faults that kill only the
  faulting program (`src/uspace.rs`, `src/process.rs`, `user/init.c`)
- `fork` with copy-on-write, `wait`, and signals with handlers and `sigreturn`
- Software timers and a work queue with a worker thread (`src/deferred.rs`)
- ACPI table discovery (RSDP, RSDT/XSDT, MADT) (`src/acpi.rs`)
- Secondary CPU start-up (INIT-SIPI-SIPI); each runs Rust jobs on its own
  guarded stack (`src/smp.rs`). Threads and processes stay on CPU 0

It runs under QEMU and on Google Compute Engine (UEFI VMs).

## Status

| Area | Status | Checked by |
|---|---|---|
| Capability benchmark | 50/50 in QEMU (BIOS, KVM, UEFI); [scorecard](docs/benchmark/SCORECARD.md) | `scripts/bench/score.py` |
| Rust vs C timing, six hot paths | within +10% per operation; [method and results](docs/PERFORMANCE.md) | `scripts/bench/perf.py` |
| User mode, system calls, ELF loading, user fault isolation | Implemented for up to 7 concurrent programs | C40–C44 |
| `fork` with copy-on-write, signals | Implemented, on CPU 0 | C45–C46 |
| Linux x86_64 ABI subset | `user/linux.c` passes its 83 checks on Linux and on RunuX under QEMU; limits below | `[LINUX]` lines at boot (not part of the score) |
| Software timers, work queue | Implemented | C25–C26 |
| ACPI table parsing | RSDP, RSDT/XSDT, MADT only (no AML) | C50 |
| Secondary CPUs | Up to 3 started and run posted jobs; no SMP scheduling, no TLB shootdown | C47 |
| Virtio block and network | Polled drivers over modern and legacy virtio PCI: virtio-blk and virtio-scsi sectors, DHCP offer and ARP on virtio-net; no interrupts, no IP stack. The GCE boot disk is only read | C48–C49 |
| ARP and ICMP echo | Neighbour cache filled by ARP replies and received IPv4; echo requests answered; `ping` to QEMU's user-network gateway; UDP `send` resolves an unknown address by ARP. No routing, no fragments, no IP options | `[NET] PASS net_arp_icmp` at boot (not part of the score) |
| TPU offload (INT8 matrix products and resident model chains) | A RunuX guest sends INT8 products, or a chain of layers kept resident on the server, over UDP to a host server. On one spot Cloud TPU v6e-1 VM (5 paid sessions, 2026-12-22 to 12-23): results bit-exact against an independent host reference; a resident chain of 8 layers (K=4096) takes 38.2 ms from the guest vs 204.5 ms with our plain Rust CPU server (x5.4), 16 layers (K=8192) 143.8 ms vs 2883 ms (x20). The CPU baseline is not tuned, the model is synthetic, the guest runs under TCG on that VM; [method, caveats and costs](docs/TPU_SESSION.md) | `scripts/tpu/`, `tools/tpu_offload/`; a JAX CPU simulator reproduces the protocol without a TPU (CI job `resident-jax-cpu`) |

## Linux programs

Supported calls: `read`, `write`, `open`, `openat`, `close`, `fstat`, `lseek`,
`mmap`, `munmap`, `pipe`, `pipe2`, `dup`, `dup2`, `dup3`, `fcntl`
(descriptor and status flags), `fork`, `clone` (as `fork` only), `execve`,
`wait4`, `exit`,
`exit_group`, `getpid`, `getppid`, `kill`, `rt_sigaction`, `rt_sigreturn`,
`clock_gettime`, `sched_yield`, and for directories `mkdir`, `mkdirat`,
`rmdir`, `unlink`, `unlinkat`, `getdents64`, `getcwd`, `chdir`, `stat`,
`lstat`, `newfstatat`, `access`, `faccessat`, `umask`
([`linux_dir.rs`](kernel/x86_64/src/linux_dir.rs)). Anything else returns `ENOSYS`.
[`LinuxAbi.lean`](specs/lean4/RunuxSpec/LinuxAbi.lean) specifies the rules; it
is a model, not a proof about the Rust code.

This runs small static programs, not Linux distributions. Known differences:

- No dynamic linking, libc support (`arch_prctl`, `brk`, TLS), threads, vDSO,
  sockets or process groups. No symbolic links, owners, permissions or
  timestamps (`utimensat` on an existing file gives `EPERM`); a directory
  descriptor as `dirfd` gives `EOPNOTSUPP`; open files and directories cannot
  be removed (`EBUSY`). The executable is
  embedded in the kernel and installed in the in-memory filesystem.
- At most 7 processes, 16 descriptors each, 32 open files, 8 pipes of 4 KiB,
  files of 64 KiB, a 128 KiB stack that does not grow, 128-byte paths.
- `mmap` is private only (files are copied), without `MAP_FIXED` or
  writable-and-executable pages. `wait4` refuses `rusage`.
- Faults kill the process even if it has a handler for the signal; stop signals
  are ignored.
- Only the first GiB from 4 MiB and the second GiB are user space, and programs
  run on CPU 0. NMIs have no separate stack, including between the last
  instructions before `sysretq`.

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
scored from in [docs/benchmark/logs](docs/benchmark/logs). On the GCE `e2-micro` VM the
score is 50/50; there C48 only reads the disk (see
[docs/BENCHMARK.md](docs/BENCHMARK.md)). The score is against
RunuX's own capability list. It is not a percentage of Linux.

The timing gate depends on the host: on a busy local machine the hypervisor
interrupts the guest every ~20 microseconds, which inflates both sides and can
move the median of an operation by several percent
([docs/PERFORMANCE.md](docs/PERFORMANCE.md)).

Line coverage of the kernel by host and boot tests is 97.9% (3117/3185 lines);
what that does and does not include is in [docs/COVERAGE.md](docs/COVERAGE.md).

## Known limitations

- The scheduler, processes and paging run on CPU 0 only. Secondary CPUs only
  run posted jobs, and there is no TLB shootdown.
- Any process may signal any other: there are no users or permissions.
- Preemption is off by default; tests that need it turn it on.
- At most 8 tasks (kernel threads and processes). The frame allocator manages only the first 1 GiB.
- The heap is a 1 MiB first-fit list, so allocation time grows with fragmentation.
- The filesystem lives in memory only, with no directories.
- `kernel_types` and `driver_pci_core` contain `#![allow(clippy::all, ...)]`.
  It should be removed and the warnings fixed.

## Contributing

Contributions are welcome. Please keep claims tied to commands you have run:
include the command and its output when you report that something works. See
[CONTRIBUTING.md](CONTRIBUTING.md).

## Community challenge and leaderboard

Help make RunuX faster and better tested. It is a free challenge: no money, only
credit. [How to reproduce the measurements](docs/REPRODUCE.md), [guide for AI agents](AGENTS.md),
[open targets and rules](docs/BOUNTY.md), [leaderboard](LEADERBOARD.md).

## License

RunuX is licensed under the GNU General Public License, version 2 only
(`GPL-2.0-only`), like the Linux kernel. See [LICENSE](LICENSE). Versions up to
and including v0.3.0 were published under the MIT License with Citation
Requirement; those copies keep that licence.

Citing RunuX in research is appreciated but is not a condition of the licence:
Xavier Callens, *RunuX*, https://github.com/xaviercallens/runux.

## Comparison with Linux

`scripts/bench/linux_compare.sh` runs one lmbench-style binary
(`bench/user/lmbench_lite.c`; it is not lmbench) on RunuX and on a distribution
Linux kernel under the same QEMU/KVM settings. Results, and what Linux does in
each operation that RunuX does not, are in
[docs/LINUX_COMPARISON.md](docs/LINUX_COMPARISON.md), with a single Compute Engine
run in [docs/LINUX_COMPARISON_GCE.md](docs/LINUX_COMPARISON_GCE.md). RunuX runs the benchmark
when its command line contains `lmbench`.
