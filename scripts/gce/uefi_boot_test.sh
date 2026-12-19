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

set +e
timeout "$TIMEOUT" qemu-system-x86_64 \
    -machine q35 -m 512 \
    -drive if=pflash,format=raw,readonly=on,file="$OVMF_CODE" \
    -drive file="$DISK",format=raw,if=virtio \
    -nographic -vga none -nic none \
    -device isa-debug-exit,iobase=0xf4,iosize=0x04 -no-reboot \
    > "$LOG" 2>&1
EXIT_CODE=$?
set -e

cat "$LOG"

FAIL=0
for needle in \
    "Booting RunuX x86_64 QEMU Harness" \
    "PAE + EFER.LME + CR0.PG enabled" \
    "SafePageFrame::new(valid_ptr) -> Some" \
    "SafePageFrame::new(null) -> None" \
    "RunuX x86_64 booted successfully inside QEMU"
do
    if ! grep -qF "$needle" "$LOG"; then
        echo "MISSING banner line: $needle" >&2
        FAIL=1
    fi
done

if [ "$EXIT_CODE" -ne 1 ]; then
    echo "FAIL: QEMU exited $EXIT_CODE (expected 1 -- the isa-debug-exit success sentinel)" >&2
    FAIL=1
fi

if [ "$FAIL" -ne 0 ]; then
    echo "FAIL: UEFI boot test did not pass" >&2
    exit 1
fi
echo "PASS: RunuX boots from a UEFI GPT disk under QEMU+OVMF (exit 1, full banner sequence)"
