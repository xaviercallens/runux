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
grep -aq "\[BUSYBOX\] passed=6 of 6" "$LOG" || status=1
# The redirection case: the file written by "echo >" is read back by "read <"
# and printed by a subshell, and "1>&2" still reaches the console.
grep -aqx "redirected" "$LOG" || status=1
grep -aqx "err=stderr" "$LOG" || status=1

# The directory applets: the same line on Linux, with an empty directory
# standing for /tmp, must print what RunuX printed.
BB="$DIR/root/usr/bin/busybox"
LINE="$(sed -n 's/^const DIRS_SCRIPT: &\[u8\] = b"\(.*\)";$/\1/p' "$REPO/kernel/x86_64/src/tests_linux.rs")"
HOST="$(mktemp -d "$DIR/host.XXXXXX")"
mkdir "$HOST/tmp"
want="$("$BB" sh -c "${LINE//\/tmp/$HOST/tmp}" 2>&1)" || true
rm -r "$HOST"
got="$(grep -a '^\[BUSYBOX-DIRS\] ' "$LOG" | sed 's/^\[BUSYBOX-DIRS\] //' | tr -d '\r')"
if [ -n "$LINE" ] && [ "$got" = "$want" ]; then
    echo "directory applets: same output as Linux"
else
    printf 'directory applets differ from Linux\n--- Linux\n%s\n--- RunuX\n%s\n' "$want" "$got"
    status=1
fi
# Pipelines: the same line on Linux must print what RunuX printed.
LINE="$(sed -n 's/^const PIPES_SCRIPT: &\[u8\] = b"\(.*\)";$/\1/p' "$REPO/kernel/x86_64/src/tests_linux.rs")"
want="$("$BB" sh -c "$LINE" 2>&1)" || true
got="$(grep -a '^\[BUSYBOX-PIPES\] ' "$LOG" | sed 's/^\[BUSYBOX-PIPES\] //' | tr -d '\r')"
if [ -n "$LINE" ] && [ "$got" = "$want" ]; then
    echo "pipelines: same output as Linux"
else
    printf 'pipelines differ from Linux\n--- Linux\n%s\n--- RunuX\n%s\n' "$want" "$got"
    status=1
fi
# No system call at all may be unknown.
if grep -a "unknown system call" "$LOG"; then
    status=1
fi
# None of the directory calls may be missing.
if grep -aE "unknown system call (79|80|83|84|87|217|258|263)([^0-9]|$)" "$LOG"; then
    status=1
fi
exit "$status"
