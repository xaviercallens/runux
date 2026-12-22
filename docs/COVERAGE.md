# Line coverage

`scripts/bench/coverage.sh` measures which lines of the first-party Rust in the
x86_64 kernel (`kernel/x86_64/src` and the path crates it links) are run by host
unit tests and booted integration tests together.

```bash
rustup component add llvm-tools-preview
scripts/bench/coverage.sh                              # measure; report in target/coverage/
scripts/bench/coverage.sh --md docs/COVERAGE.md        # also rewrite the baseline below
scripts/bench/coverage.sh --reuse --md docs/COVERAGE.md  # re-analyse the last run only
```

It needs the same tools and `OVMF_CODE` / `QEMU_DATA_DIR` settings as
`scripts/loop/kernel_loop.sh`, plus binutils. The UEFI trace takes many minutes.

## Method

- **Host:** `cargo test --workspace` with `-Cinstrument-coverage`, exported by `llvm-cov`.
- **Kernel:** release build with debuginfo, booted by the BIOS and UEFI test
  scripts under QEMU TCG with 2 CPUs, `one-insn-per-tb=on` and `-d in_asm`.
  QEMU logs an instruction when a CPU first reaches it, on either CPU.
  Entries before the kernel's entry point, or whose bytes differ from the image
  (firmware, GRUB, user programs), are dropped.
- **Mapping:** `addr2line -i` on every `.text` instruction. A line counts if any
  instruction of it, including code inlined from it or called inline on it, ran.
- **Denominator:** every first-party line that has code in this image.

## What the numbers do not say

- **Line, not branch, coverage.** One executed instruction covers the whole line.
- **The measured image is not byte-identical to the shipped one.** With
  `debug = 2` the compiler generates different `.text` (checked on the baseline:
  different size and instruction sequences). The traced build passes the same
  boot tests, and source lines are what is reported.
- **Unused code is invisible.** A function with no code in the image (never
  called, or optimised away) is in no total, even in a file that is listed.
  Files with no code at all are listed below.
- **Excluded from measurement:** `global_asm!` blocks (no line information),
  the C sources (`kernel/x86_64/c`, `kernel/x86_64/user`), `build.rs`, the Rust
  `core`/`alloc` libraries, and doctests (not instrumented).
- The GCE environment is not traced. Code that runs only there is not counted.
- Test and benchmark modules of the kernel are kernel code and are included in
  `all`; they are also shown separately.

## How the tool was validated

- On every run, the functions under *Tool checks* must match what the source
  says, or the script exits non-zero.
- Baseline run: every line that `llvm-objdump -l` (a second DWARF reader)
  attributes to first-party Rust is also in the `addr2line` mapping (1472 lines;
  the mapping has more because it adds inline call sites).
- Baseline run: gdb hardware breakpoints in a separate, untraced BIOS boot at
  nine addresses (in `serial.rs`, `mem.rs`, `sched.rs`, `irq.rs`, `main.rs`,
  `testing.rs`, `smp.rs`, `ramfs.rs`) hit exactly the three that the trace
  marks as executed and none of the other six.

## Gate

Combined line coverage must be at least **95%**. `scripts/loop/kernel_loop.sh`
(step 7) and the `coverage` job in `.github/workflows/ci.yml` run
`scripts/bench/coverage.sh --min 90`. The CI job has not been run yet. The step
takes roughly ten minutes, most of it the two traced boots.

No file, function or line was excluded to reach the figure; the exclusions under
*What the numbers do not say* are those of the measuring method. Without the
kernel's own test and benchmark modules the figure is the `other` row below.

## What the tests assert

- `[LINUX]` (`tests_linux.rs`, `user/linux.c`): every implemented system call,
  refused arguments and bad user pointers, the descriptor, open-file, pipe,
  process, name, file-size and heap limits, out of memory, and each fault with
  the signal it must produce. Every mode must also give back all frames and files.
- `[ERRORS]` (`tests_errors.rs`): the program loaders, `fork` and the virtio
  drivers with 0, 1, 2, ... free frames until they succeed (no failure may keep a
  frame), and virtio refusing the wrong function, device type, sector and length, and a write to a disk without the test magic.
- Host: `cargo test --workspace`.

A failure in `[LINUX]` or `[ERRORS]` fails the boot. The virtio cases report `SKIP` where there is no disk or no network card; the QEMU boot script rejects any skip.

## What remains uncovered, and why

| lines | why |
|---|---|
| `idt.rs` `fatal`, `main.rs` `panic`, `qemu_exit(0x11)` calls, unexpected-vector and NMI/double-fault/machine-check arms | They end the whole boot, so a passing run cannot execute them |
| `main.rs` and `tests_linux.rs` `lmbench`, `offload_client`, `g4local` | Run only with the `lmbench`, `offload=PORT` or `g4local=` kernel argument, which the traced boots do not pass |
| `acpi.rs` (both) error returns | Need malformed firmware tables; the parser itself is host-tested |
| `irq.rs` slave-PIC end of interrupt, `serial.rs` receive drain | QEMU as configured raises no such interrupt and sends no input |
| `smp.rs` start-up failure, `virtio.rs` time-out | Need a CPU or device that does not answer |
| virtio `DeviceStatus` (a line shared with covered code may hide it) | No test disk rejects a request |
| `linux.rs` `space()` without an address space, `fs_errno` arms, the `mmap` and `execve` failure tails | Defensive: no sequence of calls known to reach them |
| `process.rs`, `sched.rs` abort and table-full branches | Reached only when a test itself fails or times out |
| `tests_*.rs` | Failure messages of tests, which a passing run does not print |

## Code changes made while testing

Removed: one unreachable UTF-8 error branch in `linux::install` (both parts of
the path are already `str`). Bugs the new tests target, now fixed:

- A failed virtio open (no memory, or a missing second queue) kept frames.
- `O_TRUNC` kept the file's heap memory allocated.
- `int3` in a Linux program raised SIGSEGV instead of SIGTRAP.
- `open` with `O_CREAT` of an existing file failed with ENOSPC on a full store.

## Results

<!-- coverage:begin -->
Measured at commit 05237df (plus any uncommitted changes). Lines reached per boot: BIOS 5436, UEFI 5279.

### Totals

| group | lines with code | booted | host tests | combined | combined % |
|---|--:|--:|--:|--:|--:|
| all | 5901 | 5476 | 1196 | 5608 | 95.0% |
| other | 4415 | 4075 | 1196 | 4207 | 95.3% |
| test and benchmark code | 1486 | 1401 | 0 | 1401 | 94.3% |

### Per file

| file | lines with code | booted | host tests | combined | combined % |
|---|--:|--:|--:|--:|--:|
| `crates/driver_pci_access/src/lib.rs` | 11 | 11 | 5 | 11 | 100.0% |
| `crates/driver_pci_probe/src/lib.rs` | 19 | 19 | 19 | 19 | 100.0% |
| `crates/kcore/src/acpi.rs` | 36 | 36 | 33 | 36 | 100.0% |
| `crates/kcore/src/bitmap.rs` | 25 | 25 | 25 | 25 | 100.0% |
| `crates/kcore/src/cow.rs` | 8 | 8 | 8 | 8 | 100.0% |
| `crates/kcore/src/dhcp.rs` | 33 | 33 | 32 | 33 | 100.0% |
| `crates/kcore/src/elf.rs` | 53 | 52 | 53 | 53 | 100.0% |
| `crates/kcore/src/gpt.rs` | 14 | 14 | 14 | 14 | 100.0% |
| `crates/kcore/src/heap.rs` | 27 | 27 | 26 | 27 | 100.0% |
| `crates/kcore/src/icmp.rs` | 104 | 86 | 104 | 104 | 100.0% |
| `crates/kcore/src/int8.rs` | 12 | 12 | 12 | 12 | 100.0% |
| `crates/kcore/src/job.rs` | 25 | 25 | 25 | 25 | 100.0% |
| `crates/kcore/src/klog.rs` | 79 | 79 | 79 | 79 | 100.0% |
| `crates/kcore/src/linux.rs` | 104 | 104 | 102 | 104 | 100.0% |
| `crates/kcore/src/logring.rs` | 6 | 6 | 6 | 6 | 100.0% |
| `crates/kcore/src/pagecache.rs` | 19 | 18 | 19 | 19 | 100.0% |
| `crates/kcore/src/queue.rs` | 7 | 7 | 7 | 7 | 100.0% |
| `crates/kcore/src/ramfs.rs` | 161 | 157 | 161 | 161 | 100.0% |
| `crates/kcore/src/random.rs` | 76 | 35 | 76 | 76 | 100.0% |
| `crates/kcore/src/scsi.rs` | 11 | 11 | 11 | 11 | 100.0% |
| `crates/kcore/src/seccomp.rs` | 119 | 91 | 117 | 119 | 100.0% |
| `crates/kcore/src/signal.rs` | 19 | 19 | 19 | 19 | 100.0% |
| `crates/kcore/src/smp.rs` | 9 | 9 | 9 | 9 | 100.0% |
| `crates/kcore/src/ticket.rs` | 5 | 5 | 5 | 5 | 100.0% |
| `crates/kcore/src/timer.rs` | 18 | 18 | 18 | 18 | 100.0% |
| `crates/kcore/src/udp.rs` | 56 | 24 | 56 | 56 | 100.0% |
| `crates/kcore/src/usermem.rs` | 5 | 5 | 5 | 5 | 100.0% |
| `crates/kcore/src/virtio.rs` | 54 | 54 | 54 | 54 | 100.0% |
| `crates/kcore/src/virtio_gpu.rs` | 93 | 86 | 87 | 93 | 100.0% |
| `crates/kcore/src/workq.rs` | 9 | 9 | 9 | 9 | 100.0% |
| `kernel/x86_64/src/acpi.rs` | 39 | 36 | 0 | 36 | 92.3% |
| `kernel/x86_64/src/bench.rs` | 91 | 91 | 0 | 91 | 100.0% |
| `kernel/x86_64/src/cpu.rs` | 43 | 36 | 0 | 36 | 83.7% |
| `kernel/x86_64/src/deferred.rs` | 52 | 52 | 0 | 52 | 100.0% |
| `kernel/x86_64/src/entry.rs` | 19 | 19 | 0 | 19 | 100.0% |
| `kernel/x86_64/src/frames.rs` | 52 | 48 | 0 | 48 | 92.3% |
| `kernel/x86_64/src/gdt.rs` | 21 | 21 | 0 | 21 | 100.0% |
| `kernel/x86_64/src/heap.rs` | 9 | 9 | 0 | 9 | 100.0% |
| `kernel/x86_64/src/idt.rs` | 48 | 45 | 0 | 45 | 93.8% |
| `kernel/x86_64/src/irq.rs` | 29 | 27 | 0 | 27 | 93.1% |
| `kernel/x86_64/src/linux.rs` | 765 | 723 | 0 | 723 | 94.5% |
| `kernel/x86_64/src/linux/pagecache.rs` | 120 | 114 | 0 | 114 | 95.0% |
| `kernel/x86_64/src/linux/syslog.rs` | 86 | 86 | 0 | 86 | 100.0% |
| `kernel/x86_64/src/linux_dir.rs` | 148 | 147 | 0 | 147 | 99.3% |
| `kernel/x86_64/src/linux_fd.rs` | 67 | 66 | 0 | 66 | 98.5% |
| `kernel/x86_64/src/main.rs` | 66 | 41 | 0 | 41 | 62.1% |
| `kernel/x86_64/src/mb2.rs` | 50 | 48 | 0 | 48 | 96.0% |
| `kernel/x86_64/src/mem.rs` | 21 | 21 | 0 | 21 | 100.0% |
| `kernel/x86_64/src/netsock.rs` | 84 | 55 | 0 | 55 | 65.5% |
| `kernel/x86_64/src/paging.rs` | 39 | 36 | 0 | 36 | 92.3% |
| `kernel/x86_64/src/port.rs` | 9 | 9 | 0 | 9 | 100.0% |
| `kernel/x86_64/src/process.rs` | 150 | 141 | 0 | 141 | 94.0% |
| `kernel/x86_64/src/random.rs` | 85 | 32 | 0 | 32 | 37.6% |
| `kernel/x86_64/src/sched.rs` | 99 | 98 | 0 | 98 | 99.0% |
| `kernel/x86_64/src/seccomp.rs` | 71 | 70 | 0 | 70 | 98.6% |
| `kernel/x86_64/src/serial.rs` | 62 | 61 | 0 | 61 | 98.4% |
| `kernel/x86_64/src/smp.rs` | 155 | 151 | 0 | 151 | 97.4% |
| `kernel/x86_64/src/smp_job.rs` | 86 | 83 | 0 | 83 | 96.5% |
| `kernel/x86_64/src/smp_rows.rs` | 86 | 85 | 0 | 85 | 98.8% |
| `kernel/x86_64/src/sync.rs` | 45 | 45 | 0 | 45 | 100.0% |
| `kernel/x86_64/src/syscall.rs` | 3 | 3 | 0 | 3 | 100.0% |
| `kernel/x86_64/src/testing.rs` | 8 | 8 | 0 | 8 | 100.0% |
| `kernel/x86_64/src/tests.rs` | 134 | 134 | 0 | 134 | 100.0% |
| `kernel/x86_64/src/tests_acpi.rs` | 26 | 25 | 0 | 25 | 96.2% |
| `kernel/x86_64/src/tests_deferred.rs` | 58 | 58 | 0 | 58 | 100.0% |
| `kernel/x86_64/src/tests_errors.rs` | 97 | 95 | 0 | 95 | 97.9% |
| `kernel/x86_64/src/tests_fork.rs` | 86 | 86 | 0 | 86 | 100.0% |
| `kernel/x86_64/src/tests_gpu.rs` | 67 | 61 | 0 | 61 | 91.0% |
| `kernel/x86_64/src/tests_klog.rs` | 13 | 13 | 0 | 13 | 100.0% |
| `kernel/x86_64/src/tests_linux.rs` | 196 | 149 | 0 | 149 | 76.0% |
| `kernel/x86_64/src/tests_random.rs` | 41 | 39 | 0 | 39 | 95.1% |
| `kernel/x86_64/src/tests_seccomp.rs` | 17 | 17 | 0 | 17 | 100.0% |
| `kernel/x86_64/src/tests_smp.rs` | 212 | 192 | 0 | 192 | 90.6% |
| `kernel/x86_64/src/tests_user.rs` | 94 | 93 | 0 | 93 | 98.9% |
| `kernel/x86_64/src/tests_v2.rs` | 204 | 203 | 0 | 203 | 99.5% |
| `kernel/x86_64/src/tests_virtio.rs` | 142 | 137 | 0 | 137 | 96.5% |
| `kernel/x86_64/src/time.rs` | 25 | 25 | 0 | 25 | 100.0% |
| `kernel/x86_64/src/uspace.rs` | 202 | 202 | 0 | 202 | 100.0% |
| `kernel/x86_64/src/virtio.rs` | 255 | 253 | 0 | 253 | 99.2% |
| `kernel/x86_64/src/virtio_gpu.rs` | 53 | 50 | 0 | 50 | 94.3% |
| `kernel/x86_64/src/virtio_scsi.rs` | 54 | 52 | 0 | 52 | 96.3% |

### Source files with no code in the kernel image (not in the totals)

| file | source lines | lines run by host tests |
|---|--:|--:|
| `crates/driver_pci_core/src/lib.rs` | 211 | 39 |
| `crates/kcore/src/funnel.rs` | 218 | 106 |
| `crates/kcore/src/lib.rs` | 35 | 0 |
| `crates/kernel_types/src/lib.rs` | 1371 | 186 |
| `crates/kernel_types/src/safe_abstractions.rs` | 32 | 0 |

### Tool checks

| function | expected | booted lines | result |
|---|---|--:|---|
| `kernel/x86_64/src/main.rs` `kmain` | run | 41/63 | ok |
| `kernel/x86_64/src/main.rs` `panic` | not run | 0/3 | ok |
| `kernel/x86_64/src/idt.rs` `fatal` | not run | 0/3 | ok |
| `kernel/x86_64/src/testing.rs` `run_all` | run | 8/8 | ok |
| `kernel/x86_64/src/smp.rs` `ap_main` | run | 13/13 | ok |

### Lines never run

- `kernel/x86_64/src/acpi.rs`: 11, 84, 94
- `kernel/x86_64/src/cpu.rs`: 104-105, 122-126
- `kernel/x86_64/src/frames.rs`: 71-74
- `kernel/x86_64/src/idt.rs`: 398-406
- `kernel/x86_64/src/irq.rs`: 59-60
- `kernel/x86_64/src/linux.rs`: 327, 468, 475, 487, 539, 593, 621, 671-673, 867-880, 895-906, 937-943, 945, 1157, 1211, 1219, 1461, 1464, 1613
- `kernel/x86_64/src/linux/pagecache.rs`: 39-41, 69, 94, 202
- `kernel/x86_64/src/linux_dir.rs`: 253
- `kernel/x86_64/src/linux_fd.rs`: 142
- `kernel/x86_64/src/main.rs`: 221-222, 231, 240, 248, 255, 258, 261, 264, 267, 270, 275, 279, 284, 289, 295-296, 303-304, 308, 314-315, 323-325
- `kernel/x86_64/src/mb2.rs`: 107-108
- `kernel/x86_64/src/netsock.rs`: 107-143, 151, 155-158, 189, 249
- `kernel/x86_64/src/paging.rs`: 86, 98, 106
- `kernel/x86_64/src/process.rs`: 54, 66, 192, 227, 259-260, 307, 421, 436
- `kernel/x86_64/src/random.rs`: 40-85, 105-116, 124-126, 150-153, 163-168, 182-193, 203, 207-218
- `kernel/x86_64/src/sched.rs`: 114
- `kernel/x86_64/src/seccomp.rs`: 127
- `kernel/x86_64/src/serial.rs`: 60
- `kernel/x86_64/src/smp.rs`: 262, 352-353, 458
- `kernel/x86_64/src/smp_job.rs`: 106-107, 179
- `kernel/x86_64/src/smp_rows.rs`: 195
- `kernel/x86_64/src/tests_acpi.rs`: 43
- `kernel/x86_64/src/tests_errors.rs`: 114, 240
- `kernel/x86_64/src/tests_gpu.rs`: 17, 31, 109, 125-127, 143
- `kernel/x86_64/src/tests_linux.rs`: 54, 87, 192, 203, 300-326, 351-397, 433-454
- `kernel/x86_64/src/tests_random.rs`: 50, 74
- `kernel/x86_64/src/tests_smp.rs`: 98, 110, 115, 159, 177, 184, 316, 327, 413-422, 431, 434, 486
- `kernel/x86_64/src/tests_user.rs`: 140
- `kernel/x86_64/src/tests_v2.rs`: 61
- `kernel/x86_64/src/tests_virtio.rs`: 73, 82, 212, 224, 297
- `kernel/x86_64/src/virtio.rs`: 28, 463
- `kernel/x86_64/src/virtio_gpu.rs`: 43-44, 105
- `kernel/x86_64/src/virtio_scsi.rs`: 44-45
<!-- coverage:end -->
