# Aeneas translation of `kcore` code (X2 spike)

`Kcore.lean` is generated: Charon and Aeneas translate the Rust function
`kcore::udp::checksum` (`crates/kcore/src/udp.rs`) to Lean 4. Nobody edits it
by hand. `KcoreProofs.lean` proves a theorem about that generated code.

## What is proved

`kcore.udp.proof.checksum_spec`: for every byte slice of at most 131072 bytes,
the translated `udp.checksum` returns a value (no arithmetic overflow, no
out-of-bounds index: Aeneas turns both into failures) and that value is
`0xFFFF - r`, where `r` is the RFC 1071 one's-complement sum of the big-endian
16-bit words (odd last byte padded with zero):

- `r ≤ 0xFFFF`,
- `r ≡ wordSum bytes (mod 0xFFFF)`, `wordSum` being the plain sum of the words,
- `r ≠ 0` whenever `wordSum bytes ≠ 0`.

The proof has no `sorry` or `admit`; `#print axioms` at the end of
`KcoreProofs.lean` prints `[propext, Classical.choice, Quot.sound]`.

Not covered: slices longer than 131072 bytes (the Rust `u32` sum could
overflow there; frames are at most 1514 bytes), and the callers `parse` and
`build`.

## The Rust change it needed

`checksum` used `bytes.chunks(2)`. Aeneas translates the `Chunks` iterator as
an opaque `axiom`, so nothing can be proved about it with standard axioms
only. The function now uses an index loop; the host test
`checksum_matches_the_chunks_version` compares it with the old `chunks(2)`
version on every length from 0 to 2000 bytes of pseudo-random data and on
long runs of `0xFF`.

## Reproduce

1. Unpack `aeneas-linux-x86_64.tar.gz` from the Aeneas release
   `nightly-2026.12.20-ab0f217` into a directory `$AENEAS_DIR`, and install the
   Rust nightly named in `$AENEAS_DIR/rust-toolchain` with the `rustc-dev`,
   `llvm-tools` and `rust-src` components.
2. `AENEAS_DIR=... scripts/aeneas/translate_checksum.sh --check` re-runs the
   translation and fails if it differs from the committed `Kcore.lean`.
3. In `specs/aeneas/`: `lake exe cache get` (Mathlib), optionally unpack the
   release's `lean-build-aeneas-x86_64-unknown-linux-gnu.tar.gz` into
   `.lake/packages/aeneas/backends/lean/.lake/build` to skip building the
   Aeneas library, then `lake build --wfail`.
