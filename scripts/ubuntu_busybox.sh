#!/usr/bin/env bash
# Boot RunuX and run Ubuntu's unmodified busybox-static in it.
# The package is downloaded (apt-get download, no root) and never committed.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
DIR="${CACHE:-${CARGO_TARGET_DIR:-$REPO/target}/busybox}"
mkdir -p "$DIR"
if [ ! -x "$DIR/root/usr/bin/busybox" ]; then
    (cd "$DIR" && apt-get download busybox-static && dpkg -x busybox-static_*.deb root)
fi
LOG="$DIR/serial.log"
status=0
RUNUX_CMDLINE=busybox RUNUX_MODULE="$DIR/root/usr/bin/busybox" SERIAL_OUT="$LOG" \
    "$REPO/scripts/x86_64_boot_test.sh" "$@" > "$DIR/boot.log" 2>&1 || status=$?
grep -a -A0 -E "BUSYBOX|unknown system call|hello from|^Linux runux|answer=|FAULT|PANIC|panic" "$LOG" || true
grep -aq "\[BUSYBOX\] passed=3 of 3" "$LOG" || status=1
exit "$status"
