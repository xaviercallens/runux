# The RunuX improvement loop

The loop has three parts. Each part can run on its own.

1. **Measure** (`scripts/loop/kernel_loop.sh`). Builds the kernel, runs host
   unit tests, boots the kernel under QEMU (BIOS and UEFI) and optionally on a
   Google Compute Engine VM, and scores each serial log against
   [`BENCHMARK.md`](BENCHMARK.md). Writes `docs/benchmark/SCORECARD.md`. Exits 0
   only when the primary environment meets the target (60% by default).
2. **Improve** (one capability per iteration). Read the `FAIL` and `NOT RUN`
   rows in the scorecard, pick the one with the smallest change, implement it
   in `kernel/x86_64/src`, and add or correct its test in `tests.rs`. A test
   must measure the behaviour; it must not return a constant.
3. **Repeat** until the target is met, or until no failing capability can be
   fixed without a change outside the kernel.

## Running the measure step

```bash
# QEMU only (BIOS + UEFI). Needs qemu-system-x86, grub, xorriso, mtools,
# gdisk, dosfstools, and OVMF for the UEFI run.
scripts/loop/kernel_loop.sh

# Also on a small GCE VM (uses gcloud; creates and deletes its own resources).
scripts/loop/kernel_loop.sh --gce --target 60
```

Exit code 0 means the primary environment meets the target. Each run appends
one line per environment to `target/bench/history.txt`, so progress across
iterations can be tracked.

## Running it as a recurring loop

Dynamic loop (the agent chooses the pace and stops when the target is met):

```
/loop Run scripts/loop/kernel_loop.sh. If the score is below 60%, read
docs/benchmark/SCORECARD.md, fix the first FAIL capability with a real
measured test, and run the loop again. Stop when the score is at least 60% on
QEMU, then run it once with --gce and report the result.
```

Each iteration should stay within one capability. Changes that alter the
catalogue or the pass criteria need a note in `BENCHMARK.md` and a matching
update to `CATALOGUE` in `scripts/bench/score.py`, so scores stay comparable.

On hardware runs (local KVM and GCE) the loop also runs
`scripts/bench/perf.py` and fails if any operation is more than 5% slower in
Rust than in its C twin. See [`PERFORMANCE.md`](PERFORMANCE.md).

## Rules for each iteration

- Report only numbers from the scorer. Do not claim a capability works unless
  its `[CAP]` line says PASS in a log from this iteration.
- If a fix is not verified on QEMU, do not run it on GCE, and do not count it.
- If GCE disagrees with QEMU, treat GCE as the truth and fix the difference
  before adding anything new.
- Keep the scorecard, `BENCHMARK.md`, and the test list in sync.

## Five suites and their goals

The suites are RunuX's own. None is an industry-standard benchmark: the
lmbench-style program is not lmbench, and the selftests are not upstream
kselftests.

| Suite | Checked by | Gate |
|---|---|---|
| Capabilities | `scripts/bench/score.py` | 50 of 50 is the current level |
| Selftests (kselftest style) | `bench/user/kselftest_lite.c`, run on every boot | every check; it also passes on Linux |
| lmbench-style rows | `scripts/bench/lmbench_check.py` (KVM) | every row verifies its result |
| Boot conformance | `scripts/bench/boot_conformance.py` | every check on every boot |
| Rust vs C performance | `scripts/bench/perf.py` (KVM, GCE) | at most 5% slower per operation |

Line coverage is a further gate (95%). Goals for it: 95%, then 99%.
A change is kept only if the first four suites stay complete.
