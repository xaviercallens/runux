#!/usr/bin/env bash
# Runs the lmbench-style benchmark on Compute Engine, twice over the same bytes:
#   1. on a Debian e2-micro VM (no external IP; the binary arrives in the
#      metadata startup script and prints to the serial console), and
#   2. on RunuX, booted from a custom image with the `lmbench` command line
#      (scripts/gce/gce_boot_test.sh).
# All resources created are deleted on exit. Costs money; not run by any loop.
#
# Usage: scripts/gce/linux_compare_gce.sh [--project P] [--zone Z] [--runs N]
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PROJECT="$(gcloud config get-value project 2>/dev/null)"
ZONE="us-central1-a"
MACHINE="e2-micro"
RUNS=5
while [ $# -gt 0 ]; do
    case "$1" in
        --project) PROJECT="$2"; shift 2 ;;
        --zone) ZONE="$2"; shift 2 ;;
        --runs) RUNS="$2"; shift 2 ;;
        *) echo "unknown arg: $1" >&2; exit 2 ;;
    esac
done
[[ "$RUNS" =~ ^[1-9][0-9]?$ ]] || { echo "--runs must be 1..99" >&2; exit 2; }
SUFFIX="$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')"
VM="runux-linux-bench-${SUFFIX}"
mkdir -p "$REPO/target/linux-compare"
OUT="$(mktemp -d "$REPO/target/linux-compare/gce-XXXXXX")"

# Build the kernel; take the benchmark ELF it embedded.
(cd "$REPO/kernel/x86_64" && CARGO_TARGET_DIR="$REPO/target" \
    cargo build --release --message-format=json > "$OUT/cargo.json") || exit 1
ELF_DIR="$(python3 - "$OUT/cargo.json" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "build-script-executed" and "x86_64_qemu_harness" in m["package_id"]:
        print(m["out_dir"])
PY
)"
cp "$ELF_DIR/lmbench_lite.elf" "$OUT/lmbench_lite.elf" || exit 1
echo "benchmark binary sha256: $(sha256sum "$OUT/lmbench_lite.elf" | cut -d' ' -f1)"

{
    echo '#!/bin/bash'
    echo 'd=$(mktemp -d)'
    echo 'base64 -d > "$d/lmb" <<"B64"'
    base64 "$OUT/lmbench_lite.elf"
    echo 'B64'
    echo 'chmod 755 "$d/lmb"'
    echo "for i in \$(seq 1 $RUNS); do"
    echo '    { echo "LMBRUN $i BEGIN"; taskset -c 0 "$d/lmb"; echo "LMBRUN $i END"; } > /dev/ttyS0 2>&1'
    echo 'done'
    echo 'echo "LMBRUN ALL" > /dev/ttyS0'
} > "$OUT/startup.sh"

cleanup() {
    echo "== cleanup"
    gcloud compute instances delete "$VM" --zone "$ZONE" --project "$PROJECT" --quiet >/dev/null 2>&1 \
        && echo "deleted instance $VM" || echo "instance $VM not present"
}
trap cleanup EXIT

echo "== create Debian VM $VM ($MACHINE, no external IP)"
gcloud compute instances create "$VM" --project "$PROJECT" --zone "$ZONE" \
    --machine-type "$MACHINE" --image-family debian-12 --image-project debian-cloud \
    --no-address --metadata serial-port-enable=TRUE \
    --metadata-from-file startup-script="$OUT/startup.sh" || exit 1

PASS=0
for _ in $(seq 1 60); do
    sleep 10
    gcloud compute instances get-serial-port-output "$VM" --zone "$ZONE" --project "$PROJECT" \
        > "$OUT/debian-serial-raw.log" 2>/dev/null
    if grep -qF "LMBRUN ALL" "$OUT/debian-serial-raw.log"; then
        PASS=1
        break
    fi
done
[ "$PASS" -eq 1 ] || { echo "FAIL: no benchmark completion from the Debian VM" >&2; exit 1; }
# One log per run, as compare.py expects.
python3 - "$OUT" <<'PY'
import re, sys
text = open(f"{sys.argv[1]}/debian-serial-raw.log", errors="replace").read()
for n, body in re.findall(r"LMBRUN (\d+) BEGIN(.*?)LMBRUN \1 END", text, re.S):
    open(f"{sys.argv[1]}/linux-{n}.log", "w").write(body)
PY

echo "== RunuX image with the lmbench command line"
KERNEL_ARGS=lmbench bash "$REPO/scripts/gce/build_uefi_disk.sh" "$OUT/disk" || exit 1
SERIAL_OUT="$OUT/runux-1.log" bash "$REPO/scripts/gce/gce_boot_test.sh" "$OUT/disk/runux-disk.tar.gz" \
    --project "$PROJECT" --zone "$ZONE" || exit 1
grep 'LMB' "$OUT/runux-1.log"

echo "== comparison (logs in $OUT)"
python3 "$REPO/scripts/bench/compare.py" "$OUT" --elf "$OUT/lmbench_lite.elf"
