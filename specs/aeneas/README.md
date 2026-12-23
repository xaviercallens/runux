# Aeneas translation of `kcore` code (levels N2 and N3)

`Kcore.lean` is generated: Charon and Aeneas translate Rust functions of
`crates/kcore` (the UDP stack `udp.rs`, the ELF loader `elf.rs`, the Linux
ABI helpers `linux.rs` and the frame bitmap `bitmap.rs`) to Lean 4. Nobody
edits it by hand. The files `KcoreProofs.lean` and `KcoreProofs/*.lean` prove
theorems about that generated code. Most are level N2 of
`docs/CHANTIER_XAVUNTU.md`: "this Rust function has property P", proved on its
translation. The `bitmap.rs` theorems are level N3 (`docs/REFINEMENT_PLAN.md`):
they prove that the translated functions refine a Lean model, `RunuxSpec.Frames`.

A statement `f x ⦃ r => P r ⦄` means that the translated `f x` returns a value
(no arithmetic overflow, no out-of-bounds index or slice: Aeneas turns each
into a failure) and that the value satisfies `P`. A statement `f x = ok v`
gives the exact result.

What the proofs rest on:

- **Standard axioms only.** `specs/aeneas/AXIOMS.txt` is the `#print axioms`
  output for every theorem of the proof libraries that `lake build` compiles
  (140: `KcoreProofs` and its submodules, 113, and `KcoreInt8Proofs`, 27), and
  `specs/lean4/AXIOMS.txt` the same for the models (`RunuxSpec`, 141, private
  theorems included). Each one depends on `propext`, `Classical.choice` and
  `Quot.sound` at most. There is no `sorry`, `admit`, `native_decide` or
  `bv_decide`. `scripts/aeneas/check_axioms.sh` checks this on the elaborated
  theorems (it lists them from Lean's environment, not from the text).
- **No axiom in the translation.** `scripts/aeneas/translate_kcore.sh` fails
  if the generated `Kcore.lean` contains an `axiom` (Aeneas emits one for
  every Rust function or library item it cannot model).
- **The model of Rust is Aeneas's.** It is the Aeneas Lean library at the
  commit named in `lakefile.lean`. The theorems say nothing about the
  compiler (`rustc`, LLVM) or about `unsafe` code. None of the functions
  below uses `unsafe`.

## What is proved, function by function

### `udp.rs` (`KcoreProofs.lean`, `KcoreProofs/Udp.lean`)

| Rust function | Theorem | Statement |
|---|---|---|
| `checksum` | `kcore.udp.proof.checksum_spec` | For at most 131072 bytes: no panic, and the result is `0xFFFF - r`. Here `r` is the RFC 1071 one's-complement sum of the big-endian 16-bit words, with `r ≤ 0xFFFF`, `r ≡ wordSum bytes (mod 0xFFFF)`, and `r ≠ 0` when `wordSum bytes ≠ 0`. |
| `parse` | `kcore.udp.proof.parse_spec` | For **every** frame: no panic. If it returns `(peer, payload)`, then: `42 + len payload ≤ len frame`; the EtherType is `0x0800`; version/IHL is `0x45`; the protocol is 17; the destination IP is `ip`; the destination port is `port`; the IPv4 header sum is `0 mod 0xFFFF` (a valid checksum); and `payload` is the frame bytes from offset 42. |
| `arp_reply` | `kcore.udp.proof.arp_reply_spec` | For every frame: no panic. It returns a reply only when the frame has at least 42 bytes, bytes 12..22 are ARP/Ethernet/IPv4/request (`08 06 00 01 08 00 06 04 00 01`), and the target IP (bytes 38..42) is `ip`. |
| `build` | `kcore.udp.proof.build_spec` | For every input: no panic. It returns `None` exactly when the payload is longer than 1472 bytes. Otherwise it returns `Some(42 + len payload)`, with the payload copied at offset 42. |
| `bytes_equal` (helper) | `kcore.udp.proof.bytes_equal_spec` | No panic. True exactly when `want` fits at `at` and equals those bytes. |
| `be16` (helper) | `kcore.udp.proof.be16_spec` | When `at + 1 < len`: no panic, and the value is `bytes[at] * 256 + bytes[at+1]`. |
| `HEADERS` (constant) | `kcore.udp.proof.headers_spec` | It is 42. |

### `elf.rs` (`KcoreProofs/Elf.lean`, namespace `kcore.elf.proof`)

| Rust function | Theorem | Statement |
|---|---|---|
| `parse` | `parse_spec` | For **every** byte slice and user range: no panic. When it returns `Ok(image)`, then: `count ≤ 8`; every segment satisfies `SegmentOk` (non-empty, `filesz ≤ memsz`, file bytes inside the file, `[vaddr, vaddr + memsz)` inside `[user_base, user_top)`, no overflow); the page ranges of any two segments are disjoint; and the entry point lies in an executable segment. |
| `check_segment` | `check_segment_spec` | No panic. `Ok` exactly when `SegmentOk`. |
| `Segment::first_page`, `Segment::end_page` | `first_page_spec`, `end_page_spec` | `vaddr / 4096` and `(vaddr + memsz - 1) / 4096 + 1`. The second holds for a non-empty segment that does not overflow. |
| `pages_meet` | `pages_meet_spec` | True exactly when the page ranges are not disjoint. |
| `overlaps` | `overlaps_spec` | True exactly when the pages of some loaded segment meet those of the new one. |
| `entry_ok` | `entry_ok_spec` | True exactly when some loaded segment is executable and contains the entry point. |
| `add_header`, the loop of `parse` | `add_header_spec`, `parse_loop_spec` | Keep the invariant `ImageOk` and the entry point. |
| `le` (helper) | `le_spec` | For `n ≤ 8`: no panic, and an `Ok` value is `< 2^(8n)`. |
| `Image::segments` | `segments_spec` | The first `count` segments. |

### `linux.rs` (`KcoreProofs/Abi.lean`, namespace `kcore.linux.proof`)

| Rust function | Theorem | Statement |
|---|---|---|
| `err_ret` | `err_ret_spec` | For `e > 0`: the value is `2^64 - e` (the Linux `-errno` return). |
| `sysret_ok` | `sysret_ok_spec` | Exactly `base ≤ rip < top ∧ rcx = rip ∧ r11 = rflags`. |
| `exit_status`, `signal_status` | `exit_status_spec`, `signal_status_spec` | `(code mod 256) * 256` and `sig mod 128`. |
| `mxcsr_ok` | `mxcsr_ok_spec` | Exactly when `value` has no bit outside the CPU mask (`0xFFBF` when the mask is 0). |
| `bit` | `bit_spec` | For `1 ≤ sig ≤ 64`: `2^(sig-1)`. |
| `blockable` | `blockable_spec` | `mask &&& 0xFFFFFFFFFFFBFEFF` (SIGKILL and SIGSTOP cleared). |
| `FdTable::insert` | `fd_insert_spec` | Fills the lowest free slot and changes nothing else. Returns `None` only when all 16 slots are taken, and then the table is unchanged. |
| `FdTable::get`, `FdTable::remove` | `fd_get_spec`, `fd_remove_spec` | Slot `fd` when `fd < 16`, else `None`. `remove` empties exactly that slot. |
| `Pipe::new`, `Pipe::clear` | `pipe_new_spec`, `pipe_clear_spec` | An empty pipe that satisfies the invariant `PipeInv`. |
| `Pipe::len`, `Pipe::is_empty`, `Pipe::space` | `pipe_len_spec`, `pipe_is_empty_spec`, `pipe_space_spec` | The number of queued bytes, whether the pipe is empty, and `4096 - len`. |
| `Pipe::write` | `write_spec` | Writes `n = min(len data, 4096 - len)` bytes. The contents become `old ++ take n data`, and the invariant holds. |
| `Pipe::read` | `read_spec` | Reads `n = min(len out, len)` bytes. The first `n` bytes of `out` are the oldest `n` bytes of the pipe and the rest of `out` is unchanged. The contents become `drop n old`, and the invariant holds. |
| `SigState::valid` | `valid_spec` | Exactly `1 ≤ sig ≤ 64`. |
| `SigState::action` | `action_spec` | For `1 ≤ sig ≤ 64`: slot `sig - 1`. |
| `SigState::set_action` | `set_action_spec` | Succeeds exactly for a valid signal other than SIGKILL (9) and SIGSTOP (19). Only slot `sig - 1` changes, and the pending and blocked masks stay the same. |
| `SigState::send` | `send_spec` | For every `sig`: no panic. The actions and the blocked mask are unchanged. The pending mask is either unchanged or gains exactly bit `sig - 1` (for `1 ≤ sig ≤ 64`). |
| `SigState::kill_pending` | `kill_pending_spec` | Bit 8 (SIGKILL) of the pending mask. |
| `ignored_by_default`, `SigState::ignores` (helpers) | `ignored_by_default_spec`, `ignores_spec` | No panic (for `ignores`, when `1 ≤ sig ≤ 64`). |
| `unix_seconds` | `unix_seconds_spec` | For `1970 ≤ year < 2^32` and a valid month, day, hour, minute and second: no overflow, and the value is `daysFromCivil(year, month, day) * 86400 + h * 3600 + m * 60 + s`. |

### `bitmap.rs` (`KcoreProofs/Bitmap.lean`, namespace `kcore.bitmap.proof`): refinement of `Frames` (N3)

These theorems link the translated Rust code to the model of the frame
allocator in `specs/lean4/RunuxSpec/Frames.lean`, where a map is a
`List Bool` (`true` = in use). The relation `R b m` between a `Bitmap<W>`
`b` and a map `m` has three parts:

- `len`: `m` has `64 * W` flags;
- `bits`: flag `i` of `m` is bit `i % 64` of `b.words[i / 64]`;
- `free`: the counter `b.free` is `Frames.freeCount m`, the number of free flags.

Each `*_refines` theorem is a simulation step. If `R b m` holds before the
call, the Rust function returns (no panic: no overflow or underflow, no
index out of bounds), its result is the model's, and `R` holds between the
new Rust state and the new model state.

| Rust function | Theorem | Statement (given `R b m` and `W * 64 ≤ Usize.max`) |
|---|---|---|
| `Bitmap::new` | `new_refines` | `R (new W) (Frames.init (64 * W))`: every frame is in use and `free = 0`. Needs neither hypothesis. |
| `Bitmap::is_used` | `is_used_refines` | The result is `Frames.isUsed m i` for every `i`, including `i ≥ BITS`, where both say "in use". The state does not change. |
| `Bitmap::reserve` | `reserve_refines` | When `Frames.reserve m i = some m'`: returns `true` with a new bitmap `b'` and `R b' m'` (so `free - 1` cannot underflow). When it is `none`: returns `false` and the same bitmap. |
| `Bitmap::release` | `release_refines` | The same with `Frames.release` (so `free + 1` cannot overflow). |
| `Bitmap::alloc` | `alloc_refines` | When `Frames.alloc m = some (i, m')` (`i` is `Frames.lowest m`, the lowest free frame, and `m'` marks it in use): returns `Some(i)` with a new bitmap `b'` and `R b' m'`. When it is `none` (no free frame): returns `None` and the same bitmap. |
| `Bitmap::free_count` | `free_count_refines` | The result is `Frames.freeCount m`. The state does not change. Needs only `R b m`. |

The proofs are in three files; the first two do not depend on the bitmap:

- `KcoreProofs/Refinement.lean` (namespace `kcore.refinement`): the template.
  A concrete state `C`, a model state `A`, a relation `R : Rel C A`, and per
  operation the translated function `f` and the model's step `g`. Three
  generic statements: `Initial R f a₀` (a constructor returns a state that
  represents `a₀`), `Observes R Q f g` (a `&self` method returns a value
  related by `Q` to the model's value) and `Refines R Q refused f g` (a
  `&mut self` method). `Refines` holds the three obligations: under `R c a`,
  `f c` returns (no overflow, no index out of bounds, no panic); when
  `g a = some (v, a')`, its result `u` satisfies `Q u v` and its new state
  represents `a'`; when `g a = none`, its result satisfies `refused` and the
  state is unchanged. `Sim` is that postcondition; `accepts` turns a model
  step without a value (`Option A`, like `Frames.reserve`) into one that
  returns `()`. Helpers: `sim_accept`, `sim_refuse`, and the tactics `as_sim`
  (from a postcondition written with a `match` on the model's step, as in the
  `*_refines` statements, to `Sim`) and `sim_of_match` (back).
- `KcoreProofs/Word64.lean` (namespace `kcore.word64.proof`): facts about
  `u64` words, from Lean's `BitVec` library, without `bv_decide` or
  `native_decide`. `test_bit_spec`, `set_bit_spec` and `clear_bit_spec` take
  the hypotheses that `step*` leaves for Rust `x & (1 << (n % 64)) != 0`,
  `x | (1 << (n % 64))` and `x & !(1 << (n % 64))` and give the bits of the
  result; `word_at` and `bitOf_set` relate an array of words to its bits;
  `exists_lowest_clear`, `lowest_clear_mask` and `leadingZeros_twoPow` give the
  lowest clear bit as `alloc` computes it. `trailingZeros` is the meaning of
  `u64::trailing_zeros`, written by hand; `trailingZeros_eq_ctz` proves it
  equal to Lean's `BitVec.ctz` (an independent definition), and
  `trailingZeros_not_eq_clz` proves that the rewrite of `alloc`,
  `63 - (!x & (x + 1)).leading_zeros()`, equals `(!x).trailing_zeros()` for
  every word other than `u64::MAX`. No refinement theorem uses the
  `trailingZeros` lemmas, and none is about the code of Rust's `core`. One
  tactic, `word_ext`, used in this file only so far.
- `KcoreProofs/Bitmap.lean`: what is specific to the bitmap: `R`, `word_lt`
  (a frame index gives a word index in range), `free_write` (the counter when
  one frame changes, and its bound) and `R_write_bit` (what writing one bit
  does to `R`, the same lemma for `reserve` and `release`).
  `implements_frames` states the six results in the generic forms: `Initial`
  for `new`; `Observes` for `is_used` and `free_count`; `Refines` for
  `reserve` and `release` (model step without a value) and for `alloc` (the
  model step returns the frame, related to Rust's `Option<usize>` by
  `Some(i)`), the form that `alloc_from` and `alloc_contiguous` would take.

`reserve_refines`, `release_refines` and the loop of `alloc`
(`alloc_loop_spec`) are proved through `Sim` (`as_sim`, `sim_accept`,
`sim_refuse`); `is_used_refines` uses the word lemmas only (it changes no
state). The `*_refines` statements of lot R1 did not change: their fully
elaborated types (`set_option pp.all true`) are identical to those of R1, and
so are those of `R` and `bitOf` (`bitOf` stays a definition of `Bitmap.lean`,
the same as `kcore.word64.proof.bitOf`). The five mask lemmas of R1
(`one_shl_getLsbD`, `and_mask_ne_zero`, `test_bit`, `or_mask_getLsbD`,
`andn_mask_getLsbD`) are kept with their proofs, and three lemmas of `alloc`
(`exists_lowest_clear`, `lowest_clear_mask`, `leadingZeros_twoPow`) under
their names, so that every line of `AXIOMS.txt` of R1 is still there; the
proofs no longer use them.

To prove another `&mut self` function: (1) state `Refines R Q refused f g`, or
the `match` form as `reserve_refines` does and start with
`as_sim (Sim R Q refused c (g a))`; (2) unfold the function and `step` the
calls to functions already refined (`step with is_used_refines … as ⟨u, hu⟩`);
(3) where the model refuses, close with `sim_refuse`; (4) where it accepts,
give `step*` the bounds it needs (an index in range: `word_lt`; the counter: a
lemma like `free_write`), run `step*`, and close with `sim_accept` and the
module's write lemma, passing it the `*_post` hypotheses that `step*` produced
(for the bitmap, `R_write_bit` with `set_bit_spec` or `clear_bit_spec`).

Size, measured by `scripts/aeneas/proof_size.py` (lines of code: blank lines,
comments and docstrings excluded; `--rev 524db6f` measures lot R1 the same
way):

| Function | R1: theorem and the lemmas only it uses | Now, lemmas of `Word64.lean` included | Closure, R1 → now |
|---|---|---|---|
| `is_used` | 44 | 19 | 62 → 41 |
| `reserve` | 54 | 25 | 130 → 133 |
| `release` | 62 | 30 | 138 → 138 |
| `alloc` | 240 | 240 | 376 → 379 |
| `new`, `free_count` | 12, 4 | 12, 4 | 23, 9 (same) |

The closure of a theorem is everything it uses, shared lemmas and the
`*_refines` theorems it calls included, so it does not drop when a lemma is
moved or shared. `reserve` and `release` are shorter because the write and the
counter are now shared lemmas; the closure of each is the same as in R1, but
the three functions together use 163 lines instead of 192 (`--group
is_used,reserve,release`), and the six 425 instead of 454. `alloc` has the
same length: its proof only switched to `Sim`. The three files hold 557 lines
of code against 454 in R1; the other 132 serve no refinement theorem (the R1
lemmas kept for `AXIOMS.txt`, 55; the `trailingZeros` lemmas, 54;
`implements_frames` and the generic statements it uses, 23). Not measured:
whether the template makes the next function cheaper to prove; no new
function has been proved with it yet (`docs/INDUSTRIALISATION_PLAN.md`).

Other helper lemmas of the bitmap: `max_getLsbD` says that every bit of
`u64::MAX` is set; `lowest_clear_index` shows that the index `alloc` computes
is the lowest clear bit `r`; `model_alloc_some` and `model_alloc_none`
characterise `Frames.alloc` through `List.findIdx`; `alloc_loop_spec` is the
loop, with the invariant "every frame of the words already scanned is in
use". The hypothesis `W * 64 ≤ Usize.max` says that `Bitmap::<W>::BITS` does
not overflow. Rust evaluates `BITS` at compile time, so the hypothesis holds
for every instantiation that compiles (the kernel uses `W = 4096`).

**The model is imported, not copied.** `specs/lean4` and this project use the
same Lean toolchain (v4.36.0, the version of the Aeneas library), and
`lakefile.lean` requires `specs/lean4` as a path dependency (`require
RunuxSpec from "../lean4"`). `KcoreProofs/Bitmap.lean` imports
`RunuxSpec.Frames` directly, so the refinement theorems are stated about the
model's own definitions (`Map`, `isUsed`, `release`, `reserve`, `lowest`,
`alloc`, `freeCount`, `init`), and every theorem proved about the model in
`specs/lean4` (`double_release`, `reserve_release`, `out_of_range_refused`,
`init_all_used`, `freeCount_init`, `alloc_returns_free`, `alloc_marks_used`,
`alloc_lowest`, `alloc_none_all_used`) applies to the Rust code through a Lean
proof. There is one model, in one place. The first refinement step added
`init` (with `init_all_used` and `freeCount_init`) to the model; no other model
definition changed.

## What is not covered

No theorem covers the following, although they are in the four modules:

- `linux.rs`: `build_stack` (the initial process stack: argv, envp, auxv);
  the generic `Files<T, N>` table (`new`, `open`, `get`, `retain`,
  `release`, `any`, `count`); `SigState::new`, `ready`, `peek`, `take`,
  `forked` and `exec`; the `Default` impls. These are not in the
  translation at all (`peek` and `Files::any` use closures, and `Files` is
  generic over a const parameter).
- `udp.rs`: there is no round-trip theorem (`parse(build(...))` returns the
  payload). No theorem says that `build` writes a valid IPv4 checksum or the
  right header fields: `build_spec` covers only the length and the payload
  bytes. `parse_spec` says nothing about the returned `peer`.
- `elf.rs`: `parse_spec` says nothing about the error kind
  (`ElfError::Magic`, `Class`, …). It does not say which header fields
  (magic, class, machine, type) were checked, or that the segment fields are
  the ones read from the file. `le_spec` bounds the value but does not state
  that it is the little-endian reading.
- Weak statements: `ignored_by_default_spec` and `ignores_spec` only prove
  the absence of panics. `send_spec` does not say when the bit is added,
  only that nothing else changes.
- Outside the stated preconditions: `checksum` on more than 131072 bytes,
  `err_ret 0`, `unix_seconds` outside its ranges, and `bit`, `action` and
  `ignores` outside `1..=64` (`action 0` underflows; Aeneas reports it as a
  failure and the theorem excludes it).
- The constants (except `HEADERS`) and the `Debug`/`Clone`/`PartialEq` impls.
- `bitmap.rs`: `alloc_from`, `alloc_contiguous`, `scan_free` and the
  `Default` impl are not translated. `alloc_from` calls
  `u64::trailing_zeros`, which the Aeneas library does not model (its
  translation would contain an `axiom`), and uses a closure and `find`: it
  has to be rewritten in Rust (as `alloc` was), with a host test that
  compares and the performance gate, before it can be translated; the lemmas
  of `Word64.lean` do not change that. `alloc_contiguous` uses `Range`
  iterators; `scan_free` uses an iterator and `u64::count_zeros`, which the
  Aeneas library does not model either and about which `Word64.lean` has no
  lemma. The refinement is sequential. It assumes that nothing else
  changes the bitmap during a call: an unlocked concurrent access (a lost
  update) breaks the `free` part of `R`. The kernel's wrapper in
  `kernel/x86_64/src/frames.rs` (the ticket lock, `with_state`, the
  copy-on-write `Shares`) and its callers are outside the proofs.

## Rust changes this needed, and the tests that pin them

Aeneas cannot model iterator adapters, closures, `?`, `try_from`,
`wrapping_neg`, `RangeInclusive::contains`, `matches!`, `Option::then`,
`Result::is_err`, or an early `return` inside a nested loop. It turns them
into opaque `axiom`s, or refuses the function. The functions above were
rewritten with plain loops, comparisons and explicit `match`es. Each rewrite
has a host test that compares it with the old version:

- `udp`: `checksum_matches_the_chunks_version`,
  `parse_matches_the_slice_version` (100 000 random or mutated frames),
  `arp_reply_matches_the_slice_version`, `be16_matches_from_be_bytes`.
- `elf`: `parse_matches_the_iterator_version` (200 000 random or mutated
  images; it checks that more than 10 000 are errors and more than 1 000 are
  `Ok`), `check_segment_matches_the_closure_version`,
  `le_reads_little_endian_and_refuses_out_of_range`.
- `linux`: `rewritten_abi_helpers_match_the_iterator_versions` (`err_ret`,
  `valid`, `ignored_by_default`, `ignores`, and `FdTable`
  insert/get/remove over all 65 536 occupancy patterns), and
  `rewritten_pipe_matches_the_enumerate_version` (2 000 random operations).
- `bitmap`: `Bitmap::alloc` computed the lowest clear bit of a word with
  `(!word).trailing_zeros()`, which the Aeneas library does not model; it now
  computes `63 - (!word & (word + 1)).leading_zeros()` (`leading_zeros` is
  modelled). `alloc_matches_trailing_zeros` compares the two on the 64 words
  with one clear bit, the 64 words `2^k - 1` and 10 000 pseudo-random words,
  as the first and as the second word of a map. `alloc_refines` proves that
  the new expression gives the lowest free frame, and
  `trailingZeros_not_eq_clz` that it equals the old one for every word, with
  `trailing_zeros` given its documented meaning (Lean's `BitVec.ctz`). The
  performance gate `frame_alloc_free` (`scripts/bench/perf_gate.sh`, KVM) has
  not been run on this change yet.

## Reproduce

1. Unpack `aeneas-linux-x86_64.tar.gz` from the Aeneas release
   `nightly-2026.12.20-ab0f217` into a directory `$AENEAS_DIR`. Install the
   Rust nightly named in `$AENEAS_DIR/rust-toolchain` with the `rustc-dev`,
   `llvm-tools` and `rust-src` components.
2. Run `AENEAS_DIR=... scripts/aeneas/translate_kcore.sh --check` to re-run
   the translation. It fails if the result differs from the committed
   `Kcore.lean` or contains an `axiom`. (`translate_checksum.sh` is the
   former name and runs the same script.)
3. In `specs/aeneas/`, run `lake exe cache get` to fetch Mathlib.
   Optionally, unpack the release's
   `lean-build-aeneas-x86_64-unknown-linux-gnu.tar.gz` into
   `.lake/packages/aeneas/backends/lean/.lake/build` to skip building the
   Aeneas library. Then run `lake build --wfail`; it also builds the model
   package `specs/lean4` (a path dependency, same toolchain).
4. Run `scripts/aeneas/check_axioms.sh --check`. It lists every theorem of
   the proof libraries and of the models from Lean's environment
   (`scripts/aeneas/audit.py`, which runs `KcoreAudit.lean`), with its axioms
   in the words of `#print axioms`, and fails if a theorem uses an axiom
   outside the standard three or if one of the two `AXIOMS.txt` is out of
   date.

### One command: `make verify`

`AENEAS_DIR=... make verify` (`scripts/verify.sh`) runs, cheapest first, and
stops at the first failure: the unit tests of the checking tools (no Lean);
the proof debt gate (`scripts/proof_debt.py`: no more `sorry`, `admit` or
`axiom` than the baseline); `lake build --wfail` in `specs/lean4`; step 2
above for `Kcore.lean` and `KcoreInt8.lean`; `lake build --wfail` here (the
proofs and the checker `KcoreAudit.lean`); the checker's verdicts on the
fixtures `tests/N3Fixtures.lean`; the audit (`scripts/aeneas/audit.py`); step
4; the N3 count (`coverage.py --strict --check`). The output of each step is in
`target/verify/<step>.log` and is printed when the step fails; the summary
lists the time of each step. `--keep-going` runs the remaining steps after a
failure; `--with-mutation` adds the mutation test; `--skip-translate` skips
step 2 when no Aeneas is installed and ends with exit status 3 (partial, not a
verification). The CI job `aeneas` runs `make verify`, with the Lean packages
and the build cached.

### What counts as N3

The verdict comes from Lean, not from the text of the files.
`scripts/aeneas/audit.py` reads the `lean_lib`s of `lakefile.lean` (Lake's
glob rules), imports every module they build, and runs `KcoreAudit.lean` on
the elaborated declarations. A file outside the libraries (a draft under
`Notes/`, the fixtures under `tests/`) is never built, so it never counts. For
each theorem named `<fn>_refines` the checker requires:

- its proof uses only `propext`, `Classical.choice`, `Quot.sound`;
- the whole statement, after its `∀` binders, is `f args ⦃ r => post ⦄` or an
  `Initial`, `Observes` or `Refines` statement of
  `KcoreProofs/Refinement.lean`; `f` is a definition of the translation whose
  last name component is `<fn>` (any number of components before it:
  `kcore.linux.Pipe.impl.len`, `kcore.elf.Segment.Insts.CoreDefaultDefault.default`),
  not a loop that Aeneas generated (`_loop`, `.body`), and with a state (a
  `self`, or it builds a translated type);
- the relation `R` has two certificates in the proof modules:
  `Functional (R ps)` for all its parameters (a concrete state stands for at
  most one model state) and `Distinguishes (R ts)` for one instance (two
  states stand for two different model states). A relation that holds
  everywhere (`True`, `s = s ∧ n = n`) or ignores the model state fails one of
  them. For `bitmap.rs`: `R_functional`, `R_distinguishes`;
- a method has a hypothesis `R ps self a` (`a` a bound variable); the
  postcondition mentions `a`, constrains the returned value, and relates the
  new state by the same `R`; a constructor relates its result by `R`;
- the model step uses a definition of `RunuxSpec` (not only its types);
- nothing is trivial: `simp` and `tauto` do not prove the postcondition, the
  result relation or the refusal predicate without hypotheses, and
  `contradiction`, `simp_all`, `omega`, `decide` do not prove `False` from the
  hypotheses (this catches `(h : False)`, also when it comes from
  `variable … include`).

`python3 scripts/aeneas/coverage.py` prints the share of functions at each
level (N2, N3) and the list of N3 functions (`--explain`: the verdict on each
`*_refines` theorem). A credited theorem counts for one Rust function: the
`fn <fn>` of `<module>.rs` inside `impl … <Type>` for a Lean name
`kcore.<module>.<Type>.….<fn>`, the free function for `kcore.<module>.<fn>`.
`--strict` makes a refused `*_refines` theorem an error.
`scripts/aeneas/n3_baseline.json` lists the N3 functions (`bitmap::Bitmap::reserve`):
`make verify` fails if a function leaves or enters the list without the file
being updated (`coverage.py --write-baseline scripts/aeneas/n3_baseline.json`).
`tests/N3Fixtures.lean` holds six honest statements (credited) and nineteen
fakes, among them the five of the review of 2026-12-23 (`(h : False)`,
`variable (hbad : False)` with `include`, `Observes … ∨ True`, a relation
`s = s ∧ n = n`, a result relation `0 = 0`), each refused with the expected
reason (`scripts/aeneas/test_audit.py`). These rules are **necessary, not
sufficient**: they cannot tell that the model says the right thing, or that a
hypothesis no tactic of the list refutes is satisfiable. The mutation test is
the semantic check.

### Mutation test

`AENEAS_DIR=... make mutation` (`scripts/aeneas/mutation_test.py`, about ten
minutes; `make mutation-quick`, one mutant per N3 function, about six). In a
scratch copy of the tree (`target/mutation`, the real source is never written
and its hash is checked), it first builds everything and runs the audit (the
control), then applies one small change to `bitmap.rs` (for example
`self.free -= 1` becomes `self.free -= 0` in `reserve`, or the scan of `alloc`
skips every other word), translates it again, and builds the modules that hold
the refinement theorems of the mutated function. The mutant is killed only
when an error lies in a declaration that such a theorem uses (its closure in
the proof modules, from the audit): Lean keeps going after an error, so a
broken lemma shows its error at the lemma, and an error in a lemma that no
refinement theorem uses does not count. A build that passes, or that only
breaks other declarations, is a survivor (or an equivalent mutant, which the
host tests of `bitmap.rs` tell). A mutant that does not translate, breaks
outside the proof modules, or targets a function with no accepted refinement
theorem is invalid; both fail the run. `--list` shows the 12 mutants,
`--functions reserve,alloc` selects some. Every N3 function needs a quick
mutant: a unit test checks it against `n3_baseline.json`, and a run fails
otherwise, so a change that raises N3 also adds the mutants that test it. CI
runs the whole test on pushes to `main` and by hand, and the quick run on a
pull request that touches the baseline, a file holding a `*_refines` theorem
or a line naming one, the Rust module of an N3 function, or the checking
tools (`--relevant-change`).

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
