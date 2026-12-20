#!/usr/bin/env bash
# Step H0 (docs/CHANTIER_RUNUX_HPC.md): build rusty-SUNDIALS' Robertson example
# as a static program, run it unmodified on Linux and on RunuX, and compare.
# Usage: scripts/h0_sundials.sh PATH/TO/rusty-SUNDIALS
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${1:?usage: $0 path/to/rusty-SUNDIALS}"
OUT="${CARGO_TARGET_DIR:-$REPO/target}/h0"
mkdir -p "$OUT"
# Static, not position independent, linked where RunuX loads programs.
(cd "$SRC" && RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C link-arg=-Wl,--image-base=0x400000" \
    CARGO_TARGET_DIR="$OUT/build" cargo build --release --locked --example robertson --target x86_64-unknown-linux-gnu)
BIN="$OUT/build/x86_64-unknown-linux-gnu/release/examples/robertson"
"$BIN" > "$OUT/linux.txt"
RUNUX_CMDLINE=busybox RUNUX_MODULE="$BIN" SERIAL_OUT="$OUT/serial.log" \
    "$REPO/scripts/x86_64_boot_test.sh" > "$OUT/boot.log" 2>&1 || true
# The boot module is run three times; take the first run's output.
sed 's/\r$//' "$OUT/serial.log" | awk '/^Robertson Chemical/{f=1} f&&/\[BUSYBOX\]/{exit} f' > "$OUT/runux.txt"
# Everything but the elapsed time must be identical.
if diff <(grep -v "Wall time" "$OUT/linux.txt" | sed '/^$/d') \
        <(grep -v "Wall time" "$OUT/runux.txt" | sed '/^$/d'); then
    echo "H0 PASS: identical output"
    grep -h "Wall time" "$OUT/linux.txt" "$OUT/runux.txt"
else
    echo "H0 FAIL"; exit 1
fi
