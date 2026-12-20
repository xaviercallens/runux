#!/usr/bin/env bash
# Boot RunuX and run Ubuntu's unmodified busybox-static in it.
# The package is downloaded (apt-get download, no root) and never committed.
# Exit 77: the package cannot be downloaded here, so nothing was tested.
# Usage: scripts/ubuntu_busybox.sh [--timeout SECONDS]
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
DIR="${CACHE:-${CARGO_TARGET_DIR:-$REPO/target}/busybox}"
mkdir -p "$DIR"
if [ ! -x "$DIR/root/usr/bin/busybox" ]; then
    if ! (cd "$DIR" && apt-get download busybox-static); then
        echo "apt-get download busybox-static is unavailable; busybox not tested" >&2
        exit 77
    fi
    (cd "$DIR" && dpkg -x busybox-static_*.deb root)
fi
LOG="$DIR/serial.log"
status=0
RUNUX_CMDLINE=busybox RUNUX_MODULE="$DIR/root/usr/bin/busybox" SERIAL_OUT="$LOG" \
    "$REPO/scripts/x86_64_boot_test.sh" "$@" > "$DIR/boot.log" 2>&1 || status=$?
grep -a -A0 -E "BUSYBOX|unknown system call|hello from|^Linux runux|answer=|redirected|err=|FAULT|PANIC|panic" "$LOG" || true
grep -aq "\[BUSYBOX\] passed=4 of 4" "$LOG" || status=1
# The redirection case: the file written by "echo >" is read back by "read <"
# and printed by a subshell, and "1>&2" still reaches the console.
grep -aqx "redirected" "$LOG" || status=1
grep -aqx "err=stderr" "$LOG" || status=1
exit "$status"
