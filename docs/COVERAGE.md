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
Measured at commit 2fc294f (plus any uncommitted changes). Lines reached per boot: BIOS 3341, UEFI 3372.

### Totals

| group | lines with code | booted | host tests | combined | combined % |
|---|--:|--:|--:|--:|--:|
| all | 3453 | 3380 | 509 | 3380 | 97.9% |
| other | 2354 | 2306 | 509 | 2306 | 98.0% |
| test and benchmark code | 1099 | 1074 | 0 | 1074 | 97.7% |

### Per file

| file | lines with code | booted | host tests | combined | combined % |
|---|--:|--:|--:|--:|--:|
| `crates/driver_pci_access/src/lib.rs` | 11 | 11 | 5 | 11 | 100.0% |
| `crates/driver_pci_probe/src/lib.rs` | 19 | 19 | 19 | 19 | 100.0% |
| `crates/kcore/src/acpi.rs` | 36 | 36 | 33 | 36 | 100.0% |
| `crates/kcore/src/bitmap.rs` | 24 | 24 | 24 | 24 | 100.0% |
| `crates/kcore/src/cow.rs` | 8 | 8 | 8 | 8 | 100.0% |
| `crates/kcore/src/dhcp.rs` | 32 | 32 | 31 | 32 | 100.0% |
| `crates/kcore/src/elf.rs` | 38 | 38 | 38 | 38 | 100.0% |
| `crates/kcore/src/gpt.rs` | 14 | 14 | 14 | 14 | 100.0% |
| `crates/kcore/src/heap.rs` | 27 | 27 | 26 | 27 | 100.0% |
| `crates/kcore/src/linux.rs` | 93 | 93 | 93 | 93 | 100.0% |
| `crates/kcore/src/logring.rs` | 6 | 6 | 6 | 6 | 100.0% |
| `crates/kcore/src/queue.rs` | 7 | 7 | 7 | 7 | 100.0% |
| `crates/kcore/src/ramfs.rs` | 83 | 82 | 82 | 82 | 98.8% |
| `crates/kcore/src/scsi.rs` | 11 | 11 | 11 | 11 | 100.0% |
| `crates/kcore/src/signal.rs` | 19 | 19 | 19 | 19 | 100.0% |
| `crates/kcore/src/smp.rs` | 8 | 8 | 8 | 8 | 100.0% |
| `crates/kcore/src/timer.rs` | 16 | 16 | 16 | 16 | 100.0% |
| `crates/kcore/src/usermem.rs` | 7 | 7 | 7 | 7 | 100.0% |
| `crates/kcore/src/virtio.rs` | 53 | 53 | 53 | 53 | 100.0% |
| `crates/kcore/src/workq.rs` | 9 | 9 | 9 | 9 | 100.0% |
| `kernel/x86_64/src/acpi.rs` | 39 | 36 | 0 | 36 | 92.3% |
| `kernel/x86_64/src/bench.rs` | 89 | 89 | 0 | 89 | 100.0% |
| `kernel/x86_64/src/cpu.rs` | 30 | 30 | 0 | 30 | 100.0% |
| `kernel/x86_64/src/deferred.rs` | 50 | 50 | 0 | 50 | 100.0% |
| `kernel/x86_64/src/entry.rs` | 9 | 9 | 0 | 9 | 100.0% |
| `kernel/x86_64/src/frames.rs` | 30 | 30 | 0 | 30 | 100.0% |
| `kernel/x86_64/src/gdt.rs` | 12 | 12 | 0 | 12 | 100.0% |
| `kernel/x86_64/src/heap.rs` | 7 | 7 | 0 | 7 | 100.0% |
| `kernel/x86_64/src/idt.rs` | 46 | 43 | 0 | 43 | 93.5% |
| `kernel/x86_64/src/irq.rs` | 27 | 25 | 0 | 25 | 92.6% |
| `kernel/x86_64/src/linux.rs` | 501 | 487 | 0 | 487 | 97.2% |
| `kernel/x86_64/src/main.rs` | 23 | 17 | 0 | 17 | 73.9% |
| `kernel/x86_64/src/mb2.rs` | 44 | 44 | 0 | 44 | 100.0% |
| `kernel/x86_64/src/mem.rs` | 21 | 21 | 0 | 21 | 100.0% |
| `kernel/x86_64/src/paging.rs` | 34 | 34 | 0 | 34 | 100.0% |
| `kernel/x86_64/src/port.rs` | 9 | 9 | 0 | 9 | 100.0% |
| `kernel/x86_64/src/process.rs` | 148 | 140 | 0 | 140 | 94.6% |
| `kernel/x86_64/src/sched.rs` | 93 | 92 | 0 | 92 | 98.9% |
| `kernel/x86_64/src/serial.rs` | 53 | 52 | 0 | 52 | 98.1% |
| `kernel/x86_64/src/smp.rs` | 103 | 99 | 0 | 99 | 96.1% |
| `kernel/x86_64/src/sync.rs` | 40 | 40 | 0 | 40 | 100.0% |
| `kernel/x86_64/src/syscall.rs` | 3 | 3 | 0 | 3 | 100.0% |
| `kernel/x86_64/src/testing.rs` | 11 | 11 | 0 | 11 | 100.0% |
| `kernel/x86_64/src/tests.rs` | 134 | 134 | 0 | 134 | 100.0% |
| `kernel/x86_64/src/tests_acpi.rs` | 26 | 25 | 0 | 25 | 96.2% |
| `kernel/x86_64/src/tests_deferred.rs` | 57 | 57 | 0 | 57 | 100.0% |
| `kernel/x86_64/src/tests_errors.rs` | 97 | 95 | 0 | 95 | 97.9% |
| `kernel/x86_64/src/tests_fork.rs` | 85 | 85 | 0 | 85 | 100.0% |
| `kernel/x86_64/src/tests_linux.rs` | 102 | 88 | 0 | 88 | 86.3% |
| `kernel/x86_64/src/tests_smp.rs` | 97 | 93 | 0 | 93 | 95.9% |
| `kernel/x86_64/src/tests_user.rs` | 94 | 93 | 0 | 93 | 98.9% |
| `kernel/x86_64/src/tests_v2.rs` | 199 | 199 | 0 | 199 | 100.0% |
| `kernel/x86_64/src/tests_virtio.rs` | 108 | 105 | 0 | 105 | 97.2% |
| `kernel/x86_64/src/time.rs` | 25 | 25 | 0 | 25 | 100.0% |
| `kernel/x86_64/src/uspace.rs` | 182 | 182 | 0 | 182 | 100.0% |
| `kernel/x86_64/src/virtio.rs` | 250 | 247 | 0 | 247 | 98.8% |
| `kernel/x86_64/src/virtio_scsi.rs` | 54 | 52 | 0 | 52 | 96.3% |

### Source files with no code in the kernel image (not in the totals)

| file | source lines | lines run by host tests |
|---|--:|--:|
| `crates/driver_pci_core/src/lib.rs` | 211 | 39 |
| `crates/kcore/src/lib.rs` | 24 | 0 |
| `crates/kernel_types/src/lib.rs` | 1371 | 186 |
| `crates/kernel_types/src/safe_abstractions.rs` | 32 | 0 |
| `crates/kernel_types/src/verus_proofs.rs` | 27 | 0 |

### Tool checks

| function | expected | booted lines | result |
|---|---|--:|---|
| `kernel/x86_64/src/main.rs` `kmain` | run | 17/21 | ok |
| `kernel/x86_64/src/main.rs` `panic` | not run | 0/2 | ok |
| `kernel/x86_64/src/idt.rs` `fatal` | not run | 0/3 | ok |
| `kernel/x86_64/src/testing.rs` `run_all` | run | 11/11 | ok |
| `kernel/x86_64/src/smp.rs` `ap_main` | run | 11/11 | ok |

### Lines never run

- `crates/kcore/src/ramfs.rs`: 122
- `kernel/x86_64/src/acpi.rs`: 11, 84, 94
- `kernel/x86_64/src/idt.rs`: 393-401
- `kernel/x86_64/src/irq.rs`: 59-60
- `kernel/x86_64/src/linux.rs`: 248, 369, 376, 385, 401, 492-496, 739, 888, 999, 1002
- `kernel/x86_64/src/main.rs`: 208, 211, 215-216, 223-225
- `kernel/x86_64/src/process.rs`: 66, 184, 219, 251-252, 299, 413, 428
- `kernel/x86_64/src/sched.rs`: 112
- `kernel/x86_64/src/serial.rs`: 60
- `kernel/x86_64/src/smp.rs`: 181, 261, 269-270
- `kernel/x86_64/src/tests_acpi.rs`: 43
- `kernel/x86_64/src/tests_errors.rs`: 114, 240
- `kernel/x86_64/src/tests_linux.rs`: 51, 244-265
- `kernel/x86_64/src/tests_smp.rs`: 67, 79, 84, 197
- `kernel/x86_64/src/tests_user.rs`: 140
- `kernel/x86_64/src/tests_virtio.rs`: 73, 82, 212
- `kernel/x86_64/src/virtio.rs`: 28, 302, 458
- `kernel/x86_64/src/virtio_scsi.rs`: 44-45
<!-- coverage:end -->
