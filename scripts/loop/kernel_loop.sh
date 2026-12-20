#!/usr/bin/env bash
# One iteration of the RunuX improvement loop ("measure" step).
#
#   1. host unit tests           cargo test --workspace
#   2. kernel BIOS boot + tests  QEMU, GRUB Multiboot2          -> target/bench/bios.log
#      plus Ubuntu's unmodified busybox (scripts/ubuntu_busybox.sh)
#   3. kernel UEFI boot + tests  QEMU + OVMF, GPT/ESP disk      -> target/bench/uefi.log
#   4. kernel on GCE (optional)  small VM, serial console       -> target/bench/gce.log
#   5. score every log against the capability benchmark (docs/BENCHMARK.md)
#   6. Rust vs C timing gate on the hardware runs (docs/PERFORMANCE.md);
#      locally the median of PERF_BOOTS pinned boots (scripts/bench/perf_gate.sh)
#   7. line coverage gate, 95%, of host and booted tests (docs/COVERAGE.md);
#      it boots under instruction tracing and takes about ten minutes
#
# The loop passes when the primary environment (GCE if run, else UEFI QEMU)
# scores at or above the target. Improvement happens between iterations: read
# the FAIL rows in docs/benchmark/SCORECARD.md, fix one capability, run again.
#
# Usage:
#   scripts/loop/kernel_loop.sh [--gce] [--target 60]
# Environment (optional):
#   OVMF_CODE       path to OVMF firmware (default /usr/share/OVMF/OVMF_CODE_4M.fd)
#   QEMU_DATA_DIR   directory with SeaBIOS data files, when QEMU is not installed system-wide
#   GCE_ZONE        Compute Engine zone for --gce (default us-central1-a)
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

RUN_GCE=0
TARGET=60
GCE_ZONE="${GCE_ZONE:-us-central1-a}"
while [ $# -gt 0 ]; do
    case "$1" in
        --gce) RUN_GCE=1; shift ;;
        --target) TARGET="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

OVMF_CODE="${OVMF_CODE:-/usr/share/OVMF/OVMF_CODE_4M.fd}"
BENCH_DIR="$REPO_ROOT/target/bench"
SCORE_DIR="$REPO_ROOT/docs/benchmark"
mkdir -p "$BENCH_DIR" "$SCORE_DIR"
STAMP="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
STATUS=0
# Only logs written by this run are scored; older ones are left in place.
RUN_MARK="$BENCH_DIR/run-start"
date > "$RUN_MARK"
fresh() { [ -f "$1" ] && [ "$1" -nt "$RUN_MARK" ]; }

step() { echo; echo "=== $* ==="; }

step "1. host unit tests"
if cargo test --workspace > "$BENCH_DIR/host-tests.log" 2>&1; then
    echo "host tests: PASS ($(grep -c '^test .* ok$' "$BENCH_DIR/host-tests.log") tests)"
else
    echo "host tests: FAIL (see $BENCH_DIR/host-tests.log)"
    STATUS=1
fi

step "2. BIOS boot (QEMU, GRUB Multiboot2)"
SERIAL_OUT="$BENCH_DIR/bios.log" bash scripts/x86_64_boot_test.sh > "$BENCH_DIR/bios-build.log" 2>&1
echo "bios boot script exit: $? (log: $BENCH_DIR/bios.log)"

if [ -w /dev/kvm ]; then
    step "2b. BIOS boot under KVM (hardware virtualisation, for timings)"
    QEMU_EXTRA_ARGS="-enable-kvm -cpu host" SERIAL_OUT="$BENCH_DIR/kvm.log" \
        bash scripts/x86_64_boot_test.sh > "$BENCH_DIR/kvm-build.log" 2>&1
    echo "kvm boot script exit: $? (log: $BENCH_DIR/kvm.log)"
fi

step "2c. Ubuntu busybox-static, unmodified"
bash scripts/ubuntu_busybox.sh --timeout 300 > "$BENCH_DIR/busybox.log" 2>&1
BUSYBOX_STATUS=$?
case "$BUSYBOX_STATUS" in
    0) echo "ubuntu busybox: PASS" ;;
    77) echo "ubuntu busybox: SKIPPED (apt-get download is unavailable, nothing was tested)" ;;
    *)
        echo "ubuntu busybox: FAIL, exit $BUSYBOX_STATUS (see $BENCH_DIR/busybox.log)"
        STATUS=1
        ;;
esac

step "3. UEFI boot (QEMU + OVMF)"
if [ -f "$OVMF_CODE" ]; then
    bash scripts/gce/build_uefi_disk.sh "$BENCH_DIR/uefi-disk" > "$BENCH_DIR/uefi-build.log" 2>&1
    if [ $? -eq 0 ]; then
        SERIAL_OUT="$BENCH_DIR/uefi.log" OVMF_CODE="$OVMF_CODE" \
            bash scripts/gce/uefi_boot_test.sh "$BENCH_DIR/uefi-disk/work/disk.raw" --timeout 90 \
            > "$BENCH_DIR/uefi-test.log" 2>&1
        echo "uefi boot script exit: $? (log: $BENCH_DIR/uefi.log)"
    else
        echo "uefi disk build failed (see $BENCH_DIR/uefi-build.log)"
    fi
else
    echo "skipped: OVMF firmware not found at $OVMF_CODE"
fi

if [ "$RUN_GCE" -eq 1 ]; then
    step "4. Google Compute Engine"
    bash scripts/gce/build_uefi_disk.sh "$BENCH_DIR/uefi-disk" > "$BENCH_DIR/uefi-build.log" 2>&1
    SERIAL_OUT="$BENCH_DIR/gce.log" bash scripts/gce/gce_boot_test.sh \
        "$BENCH_DIR/uefi-disk/runux-disk.tar.gz" --zone "$GCE_ZONE" > "$BENCH_DIR/gce-test.log" 2>&1
    echo "gce boot script exit: $? (log: $BENCH_DIR/gce.log)"
fi

step "5. score"
PRIMARY=""
for env in bios kvm uefi gce; do
    log="$BENCH_DIR/$env.log"
    fresh "$log" || continue
    python3 scripts/bench/score.py --log "$log" --env "$env" --target "$TARGET" \
        --md "$SCORE_DIR/scorecard-$env.md" --json "$BENCH_DIR/$env.json" > /dev/null || true
    python3 -c "import json,sys; r=json.load(open('$BENCH_DIR/$env.json')); print(f\"{'$env':5s} {r['passed']}/{r['total']} = {r['percent']}%  completed={r['completed_run']}\")"
    PRIMARY="$env"
    # The score has a target below 100%; a failed capability fails the loop anyway.
    if grep -E "\[CAP\] C[0-9]+ FAIL" "$log"; then
        echo "LOOP: a capability failed on $env"
        STATUS=1
    fi
    echo "$STAMP $env $(python3 -c "import json; print(json.load(open('$BENCH_DIR/$env.json'))['percent'])")" >> "$BENCH_DIR/history.txt"
done

if [ -z "$PRIMARY" ]; then
    echo "no kernel logs produced; nothing to score" >&2
    exit 1
fi

# The primary environment is the most realistic one that ran: GCE over UEFI QEMU over BIOS.
for env in gce uefi bios; do
    if fresh "$BENCH_DIR/$env.log"; then PRIMARY="$env"; break; fi
done
cp "$SCORE_DIR/scorecard-$PRIMARY.md" "$SCORE_DIR/SCORECARD.md"
echo
echo "primary environment: $PRIMARY (scorecard: docs/benchmark/SCORECARD.md)"

python3 scripts/bench/score.py --log "$BENCH_DIR/$PRIMARY.log" --env "$PRIMARY" --target "$TARGET" > /dev/null
PRIMARY_STATUS=$?
if [ "$PRIMARY_STATUS" -ne 0 ]; then
    echo "LOOP: BELOW TARGET ($TARGET%) on $PRIMARY"
    STATUS=1
else
    echo "LOOP: MEETS TARGET ($TARGET%) on $PRIMARY"
fi
if [ "$RUN_GCE" -eq 1 ] && ! fresh "$BENCH_DIR/gce.log"; then
    echo "LOOP: GCE run requested but produced no log"
    STATUS=1
fi

step "6. Rust vs C performance (hardware runs only; emulated timings are meaningless)"
# Local KVM: several pinned boots, median per operation. GCE: the one boot's log.
if fresh "$BENCH_DIR/kvm.log"; then
    if scripts/bench/perf_gate.sh > "$BENCH_DIR/perf-gate.log" 2>&1; then
        echo "kvm: PASS (every operation within ${MAX_DEG:-5}% of C)"
    else
        echo "kvm: FAIL (see $BENCH_DIR/perf-gate.log and docs/benchmark/perf-kvm.md)"
        STATUS=1
    fi
fi
if fresh "$BENCH_DIR/gce.log"; then
    if python3 scripts/bench/perf.py --log "$BENCH_DIR/gce.log" --env gce \
        --md "$SCORE_DIR/perf-gce.md" --max-degradation "${MAX_DEG:-5}" > /dev/null; then
        echo "gce: PASS (every operation within ${MAX_DEG:-5}% of C)"
    else
        echo "gce: FAIL (see docs/benchmark/perf-gce.md)"
        STATUS=1
    fi
fi

if [ -w /dev/kvm ]; then
    step "6a. lmbench-style rows under KVM (correctness of each operation)"
    if RUNUX_CMDLINE=lmbench QEMU_EXTRA_ARGS="-enable-kvm -cpu host" SERIAL_OUT="$BENCH_DIR/lmbench.log" \
        bash scripts/x86_64_boot_test.sh --timeout 600 > "$BENCH_DIR/lmbench-build.log" 2>&1 &&
        python3 scripts/bench/lmbench_check.py "$BENCH_DIR/lmbench.log"; then
        echo "lmbench-style rows: PASS"
    else
        echo "lmbench-style rows: FAIL (see $BENCH_DIR/lmbench.log)"
        STATUS=1
    fi
fi

step "6b. boot conformance (docs/LOOP.md)"
CONF_LOGS=()
for env in bios kvm uefi gce; do
    fresh "$BENCH_DIR/$env.log" && CONF_LOGS+=("$BENCH_DIR/$env.log")
done
if [ "${#CONF_LOGS[@]}" -gt 0 ] && python3 scripts/bench/boot_conformance.py "${CONF_LOGS[@]}"; then
    echo "boot conformance: PASS"
else
    echo "boot conformance: FAIL"
    STATUS=1
fi

step "7. line coverage gate (95%)"
if OVMF_CODE="$OVMF_CODE" scripts/bench/coverage.sh --min 95 > "$BENCH_DIR/coverage.log" 2>&1; then
    echo "coverage: PASS ($(grep '^line coverage:' "$BENCH_DIR/coverage.log"))"
else
    echo "coverage: FAIL (see $BENCH_DIR/coverage.log)"
    STATUS=1
fi
exit "$STATUS"
