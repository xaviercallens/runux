#!/usr/bin/env bash
# Local Rust-vs-C performance gate: boot RunuX under KVM several times with the
# guest pinned to fixed host CPUs, then judge the median per operation
# (scripts/bench/perf.py). See docs/PERFORMANCE.md.
#
# Usage: scripts/bench/perf_gate.sh
# Environment (optional):
#   PERF_BOOTS    number of boots (default 5)
#   PERF_CPUS     host CPU list for taskset (default 2)
#   PERF_MD       where to write the report (default docs/benchmark/perf-kvm.md)
#   MAX_DEG       limit in percent (default 5)
#
# Exit status: 0 pass, 1 an operation is over the limit, 2 nothing was judged.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BOOTS="${PERF_BOOTS:-5}"
CPUS="${PERF_CPUS:-2}"
OUT="${CARGO_TARGET_DIR:-$REPO/target}/bench/perf-boots"

[ -w /dev/kvm ] || { echo "perf gate: /dev/kvm is not usable" >&2; exit 2; }
taskset -c "$CPUS" true || { echo "perf gate: cannot pin to CPUs $CPUS (set PERF_CPUS)" >&2; exit 2; }
mkdir -p "$OUT"

LOGS=()
for i in $(seq "$BOOTS"); do
    log="$OUT/boot-$i.log"
    : > "$log"
    if ! QEMU_PIN="$CPUS" QEMU_EXTRA_ARGS="-enable-kvm -cpu host" SERIAL_OUT="$log" \
        bash "$REPO/scripts/x86_64_boot_test.sh" --timeout 300 > "$OUT/boot-$i.out" 2>&1; then
        echo "perf gate: boot $i failed (see $OUT/boot-$i.out)" >&2
        exit 2
    fi
    LOGS+=("$log")
done

python3 "$REPO/scripts/bench/perf.py" --log "${LOGS[@]}" --env kvm \
    --md "${PERF_MD:-$REPO/docs/benchmark/perf-kvm.md}" --max-degradation "${MAX_DEG:-5}"
