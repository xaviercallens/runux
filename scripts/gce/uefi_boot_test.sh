#!/usr/bin/env bash
# Boots a RunuX UEFI disk image (from build_uefi_disk.sh) under QEMU with OVMF
# and checks the serial output for the expected banner sequence. This is the
# local equivalent of the GCE boot test (same disk, same UEFI path).
#
# Requires: qemu-system-x86_64 and OVMF firmware. Point OVMF_CODE at the
# firmware file (e.g. /usr/share/OVMF/OVMF_CODE_4M.fd).
#
# Usage: OVMF_CODE=/path/OVMF_CODE.fd scripts/gce/uefi_boot_test.sh <disk.raw> [--timeout S]
set -euo pipefail

DISK="${1:?usage: uefi_boot_test.sh <disk.raw> [--timeout S]}"
TIMEOUT=60
if [ "${2:-}" = "--timeout" ]; then TIMEOUT="$3"; fi
: "${OVMF_CODE:?set OVMF_CODE to the OVMF firmware file}"

LOG="$(mktemp)"
trap 'rm -f "$LOG"' EXIT

# The boot disk must come out as it went in. Without a variable store OVMF saves
# its variables as a file on the ESP, so it gets a scratch copy of one.
VARS_TEMPLATE="${OVMF_CODE/CODE/VARS}"
[ -f "$VARS_TEMPLATE" ] || { echo "ERROR: OVMF variable store not found: $VARS_TEMPLATE" >&2; exit 1; }
VARS="$(dirname "$DISK")/ovmf-vars.fd"
cp "$VARS_TEMPLATE" "$VARS"
BOOT_SHA="$(sha256sum "$DISK" | cut -d' ' -f1)"
# Test disk for C48, next to the boot disk and rewritten on every run.
DATA_DISK="$(dirname "$DISK")/virtio-test-uefi.img"
python3 - "$DATA_DISK" <<'PY'
import sys
disk = bytearray(2048 * 512)
disk[:8] = b"RUNUXDSK"
disk[7 * 512:8 * 512] = bytes((7 * i + 13) % 256 for i in range(512))
open(sys.argv[1], "wb").write(disk)
PY
set +e
# Extra QEMU options (used by scripts/bench/coverage.py to trace execution).
read -r -a QEMU_EXTRA <<< "${QEMU_EXTRA_ARGS:-}"
timeout "$TIMEOUT" qemu-system-x86_64 "${QEMU_EXTRA[@]}" \
    -machine q35 -m 512 -smp 2 \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive if=pflash,format=raw,file="$VARS" \
    -device virtio-scsi-pci,id=scsi0,disable-modern=on \
    -drive file="$DISK",format=raw,if=none,id=boot -device scsi-hd,bus=scsi0.0,scsi-id=1,drive=boot,bootindex=0 \
    -nographic -vga none -nic none \
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0,romfile= \
    -netdev user,id=net1 -device virtio-net-pci,netdev=net1,romfile=,disable-modern=on \
    -drive file="$DATA_DISK",format=raw,if=none,id=data -device virtio-blk-pci,drive=data \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 -no-reboot \
    > "$LOG" 2>&1
EXIT_CODE=$?
set -e

cat "$LOG"

FAIL=0
for needle in \
    "RunuX x86_64 kernel: long mode" \
    "[SUMMARY] total=" \
    "[NET] PASS net_arp_icmp" \
    "[SUCCESS] RunuX x86_64 kernel finished its test run"
do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done

# As on Compute Engine, the boot disk is legacy virtio-scsi and only read.
for needle in "virtio-scsi: read-only" "virtio-blk: capacity=2048" "virtio-net: modern" "virtio-net: legacy"; do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING output line: $needle" >&2
        FAIL=1
    fi
done

if [ -n "${SERIAL_OUT:-}" ]; then cp "$LOG" "$SERIAL_OUT"; fi

if [ "$EXIT_CODE" -ne 1 ]; then
    echo "FAIL: QEMU exited $EXIT_CODE (expected 1 -- the isa-debug-exit success sentinel)" >&2
    FAIL=1
fi

if [ "$(sha256sum "$DISK" | cut -d' ' -f1)" != "$BOOT_SHA" ]; then
    echo "FAIL: the boot disk was modified" >&2
    FAIL=1
fi

# A failed capability does not stop the kernel, so look for it here.
if grep -E "\[CAP\] C[0-9]+ (FAIL|TODO)" "$LOG" >&2; then
    echo "FAIL: a kernel capability did not pass" >&2
    FAIL=1
fi

if [ "$FAIL" -ne 0 ]; then
    echo "FAIL: UEFI boot test did not pass" >&2
    exit 1
fi
echo "PASS: RunuX boots from a UEFI GPT disk under QEMU+OVMF (exit 1, full banner sequence)"
