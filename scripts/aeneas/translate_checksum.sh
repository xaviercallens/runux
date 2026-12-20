#!/usr/bin/env bash
# Translate kcore::udp::checksum to Lean 4 with Charon and Aeneas, into
# specs/aeneas/Kcore.lean.
#
#   AENEAS_DIR=<unpacked aeneas-linux-x86_64.tar.gz> scripts/aeneas/translate_checksum.sh [--check]
#
# AENEAS_DIR holds the `aeneas`, `charon` and `charon-driver` binaries of an
# official Aeneas release (tested with nightly-2026.12.20-ab0f217). Charon
# needs the Rust nightly named in "$AENEAS_DIR/rust-toolchain", with the
# rustc-dev, llvm-tools and rust-src components.
# --check: do not overwrite, fail if the translation differs from the
# committed file.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
: "${AENEAS_DIR:?set AENEAS_DIR to an unpacked Aeneas release}"
out="$root/target/aeneas"
mkdir -p "$out"

(cd "$root/crates/kcore" &&
  CARGO_TARGET_DIR="$out/cargo" "$AENEAS_DIR/charon" cargo --preset=aeneas \
    --start-from 'kcore::udp::checksum' --dest-file "$out/kcore.llbc")
"$AENEAS_DIR/aeneas" -backend lean -dest "$out" "$out/kcore.llbc"

if [ "${1:-}" = "--check" ]; then
  diff -u "$root/specs/aeneas/Kcore.lean" "$out/Kcore.lean"
  echo "specs/aeneas/Kcore.lean is up to date"
else
  cp "$out/Kcore.lean" "$root/specs/aeneas/Kcore.lean"
  echo "wrote specs/aeneas/Kcore.lean"
fi
