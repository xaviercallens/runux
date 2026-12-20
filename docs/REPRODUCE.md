# Reproducing and improving the measurements

## Setup (Ubuntu 24.04 or later, x86_64)

```bash
sudo apt-get install -y gcc qemu-system-x86 grub-pc-bin grub-efi-amd64-bin \
  grub-common xorriso mtools ovmf gdisk dosfstools binutils python3
rustup target add x86_64-unknown-none
rustup component add llvm-tools-preview
git clone https://github.com/xaviercallens/runux.git && cd runux
```

Timings need `/dev/kvm`. Without it, the functional tests still run.

## Run the tests

| What | Command | Expected |
|---|---|---|
| Host unit tests | `cargo test --workspace` | all pass |
| BIOS boot, capabilities and selftests | `SERIAL_OUT=bios.log bash scripts/x86_64_boot_test.sh` | success |
| Capability score | `python3 scripts/bench/score.py --log bios.log` | 50/50 |
| Boot conformance | `python3 scripts/bench/boot_conformance.py bios.log` | 14/14 |
| Line coverage | `scripts/bench/coverage.sh --min 95` | pass |
| Lean specifications | `cd specs/lean4 && lake build --wfail` | success |
| Everything local | `scripts/loop/kernel_loop.sh` | exit 0 |
| Against Linux (KVM) | `scripts/bench/linux_compare.sh --runs 5` | rewrites `LINUX_COMPARISON.md` |

Both kernels at once, in two KVM VMs on two different cores (the host drives
them; there is no network link into either guest):

```bash
scripts/bench/dual_run.sh --runs 5 --cpus 2,3
```

It compares every selftest result and every benchmark row, and writes
`DUAL_RUN.md` in `target/dual/run-*/`.

For lmbench-style row checks, boot with the `lmbench` command line:

```bash
RUNUX_CMDLINE=lmbench QEMU_EXTRA_ARGS="-enable-kvm -cpu host" SERIAL_OUT=lmb.log \
  bash scripts/x86_64_boot_test.sh --timeout 600
python3 scripts/bench/lmbench_check.py lmb.log
```

`linux_compare.sh` downloads a distribution kernel with `apt-get download`; set
`LINUX_PKG` to one your release offers. `kernel_loop.sh --gce` creates billable
Google Cloud resources in your own project; you never need it to contribute.

## Measurement protocol

1. Same host and session for before and after. Close other heavy programs.
2. At least 5 runs per side (`--runs 5`); report median and range.
3. Count a gain only if the before and after ranges do not overlap.
4. Compare with Linux using the `mitigations=off` column: RunuX has none.
5. State your CPU, host kernel and QEMU version.
6. Single-boot Rust-vs-C results vary by several percent. Repeat before
   concluding anything from `perf.py`.

## Improving the tests

- **Selftests** (`bench/user/kselftest_lite.c`): a new `check()` must pass on
  Linux first (compile the file with the flags in `kernel/x86_64/build.rs` and
  run it), then on RunuX. A test that cannot fail is not useful: say how you
  broke the kernel to see it fail.
- **Benchmarks**: add the row to `lmbench_lite.c`, verify its result in the
  program, and list it in `lmbench_check.py`.
- **Conformance**: add a check to `boot_conformance.py` and show a log that fails it.
