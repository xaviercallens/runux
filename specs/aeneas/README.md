# Aeneas translation of `kcore` code

Two independent translations live here: `kcore::udp::checksum` (X2 spike,
`Kcore.lean` and `KcoreProofs.lean`) and the integer kernels of
`kcore::int8` (G2/G3, `KcoreInt8.lean` and `KcoreInt8Proofs.lean`, section
at the end).

## `udp::checksum` (X2)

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

## `int8`: INT8 matrix product and integer attention (G2, G3)

`KcoreInt8.lean` is generated from the whole module `kcore::int8`
(`crates/kcore/src/int8.rs`) by `scripts/aeneas/translate_int8.sh`; nobody
edits it by hand. Charon and Aeneas translate every function without an
opaque `axiom`. `KcoreInt8Proofs.lean` proves, without `sorry` or `admit`,
with only `propext`, `Classical.choice` and `Quot.sound` (`#print axioms` at
the end of the file):

- `matmul_i8_spec`, **absence of panic and functional correctness** of
  `matmul_i8`, for every input: no arithmetic overflow, no out-of-bounds index;
  it returns `true` exactly when `k <= MAX_K = 65536`, `m*k <= a.len()`,
  `n*k <= b.len()`, `m*n <= c.len()`; then
  `c[i*n + j] = sum_{p<k} a[i*k + p] * b[j*k + p]` as an exact integer for all
  `i < m`, `j < n`, and `c[x]` is unchanged for `x >= m*n`. On `false`, `c` is
  unchanged.
- `attention_i8_spec`, **absence of panic only** for `attention_i8`, for every
  input: no overflow in the `i32` scores and their differences or in the `i64`
  sums, no out-of-bounds index (slices and the 256-entry table), no division
  by zero (the sum of the weights is at least 65536, the weight of the largest
  score), and the result is `true` exactly when the documented shape
  conditions hold; on `false`, `scratch` and `out` are unchanged.
- `expNats_antitone`, the exponential table `EXP_Q16` is non-increasing: a
  score further from the maximum never gets a larger weight.

Not proved (checked only by the host tests of `int8.rs`, bit-exact against an
independently written reference on 3000 random shapes per kernel plus the
extreme values): the values `attention_i8` writes into `out` and `scratch`
(what the softmax computes), and that `EXP_Q16[i]` is `round(65536 *
exp(-i/16))` (test `exp_table_matches_f64`). Also outside the proofs: SIMD
versions (there are none yet; the code is scalar) and the `dot_i8` call with
arguments other than those `matmul_i8` and `attention_i8` pass (its own
lemma `dot_i8_spec` covers in-bounds calls with `k <= 65536`).

Reproduce: `AENEAS_DIR=... scripts/aeneas/translate_int8.sh --check`, then
`lake build --wfail` here, as for the checksum.
