#!/usr/bin/env bash
# Translate the module kcore::int8 (G2 integer kernels: INT8 matrix product
# and integer attention) to Lean 4 with Charon and Aeneas, into
# specs/aeneas/KcoreInt8.lean.
#
#   AENEAS_DIR=<unpacked aeneas-linux-x86_64.tar.gz> scripts/aeneas/translate_int8.sh [--check]
#
# Same requirements as translate_checksum.sh (Aeneas release
# nightly-2026.12.20-ab0f217 and the Rust nightly it names).
# --check: do not overwrite, fail if the translation differs from the
# committed file.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
: "${AENEAS_DIR:?set AENEAS_DIR to an unpacked Aeneas release}"
out="$root/target/aeneas-int8"
mkdir -p "$out"

(cd "$root/crates/kcore" &&
  CARGO_TARGET_DIR="$out/cargo" "$AENEAS_DIR/charon" cargo --preset=aeneas \
    --start-from 'kcore::int8' --dest-file "$out/kcore.llbc")
"$AENEAS_DIR/aeneas" -backend lean -dest "$out" "$out/kcore.llbc"

if [ "${1:-}" = "--check" ]; then
  diff -u "$root/specs/aeneas/KcoreInt8.lean" "$out/Kcore.lean"
  echo "specs/aeneas/KcoreInt8.lean is up to date"
else
  cp "$out/Kcore.lean" "$root/specs/aeneas/KcoreInt8.lean"
  echo "wrote specs/aeneas/KcoreInt8.lean"
fi
