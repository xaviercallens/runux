#!/usr/bin/env bash
# Translate the kcore functions listed below (ABI, ELF, UDP and frame bitmap
# modules) to Lean 4 with Charon and Aeneas, into specs/aeneas/Kcore.lean.
#
#   AENEAS_DIR=<unpacked aeneas-linux-x86_64.tar.gz> scripts/aeneas/translate_kcore.sh [--check]
#
# AENEAS_DIR holds the `aeneas`, `charon` and `charon-driver` binaries of an
# official Aeneas release (tested with nightly-2026.12.20-ab0f217). Charon
# needs the Rust nightly named in "$AENEAS_DIR/rust-toolchain", with the
# rustc-dev, llvm-tools and rust-src components.
# --check: do not overwrite, fail if the translation differs from the
# committed file, or if it contains an `axiom` (an untranslated function).
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
: "${AENEAS_DIR:?set AENEAS_DIR to an unpacked Aeneas release}"
out="$root/target/aeneas"
mkdir -p "$out"

# Starting points; Charon also translates everything they call. The list in
# specs/aeneas/README.md says which of them carry a theorem.
items=(
  kcore::udp::checksum
  kcore::udp::arp_reply
  kcore::udp::parse
  kcore::udp::build
  kcore::elf::Segment::first_page
  kcore::elf::Segment::end_page
  kcore::elf::Image::segments
  kcore::elf::check_segment
  kcore::elf::parse
  kcore::linux::err_ret
  kcore::linux::sysret_ok
  kcore::linux::exit_status
  kcore::linux::signal_status
  kcore::linux::mxcsr_ok
  kcore::linux::bit
  kcore::linux::blockable
  kcore::linux::FdTable::insert
  kcore::linux::FdTable::get
  kcore::linux::FdTable::remove
  kcore::linux::Pipe::new
  kcore::linux::Pipe::clear
  kcore::linux::Pipe::len
  kcore::linux::Pipe::is_empty
  kcore::linux::Pipe::space
  kcore::linux::Pipe::write
  kcore::linux::Pipe::read
  kcore::linux::SigState::valid
  kcore::linux::SigState::action
  kcore::linux::SigState::set_action
  kcore::linux::SigState::send
  kcore::linux::SigState::kill_pending
  kcore::linux::unix_seconds
  kcore::bitmap::Bitmap::new
  kcore::bitmap::Bitmap::is_used
  kcore::bitmap::Bitmap::release
  kcore::bitmap::Bitmap::reserve
  kcore::bitmap::Bitmap::alloc
  kcore::bitmap::Bitmap::free_count
)
args=()
for item in "${items[@]}"; do
  args+=(--start-from "$item")
done

(cd "$root/crates/kcore" &&
  CARGO_TARGET_DIR="$out/cargo" "$AENEAS_DIR/charon" cargo --preset=aeneas \
    "${args[@]}" --dest-file "$out/kcore.llbc")
"$AENEAS_DIR/aeneas" -backend lean -dest "$out" "$out/kcore.llbc"

if grep -nw axiom "$out/Kcore.lean"; then
  echo "the translation declares axioms: some function was not translated" >&2
  exit 1
fi
if [ "${1:-}" = "--check" ]; then
  diff -u "$root/specs/aeneas/Kcore.lean" "$out/Kcore.lean"
  echo "specs/aeneas/Kcore.lean is up to date"
else
  cp "$out/Kcore.lean" "$root/specs/aeneas/Kcore.lean"
  echo "wrote specs/aeneas/Kcore.lean"
fi
