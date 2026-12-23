import Kcore
import RunuxSpec.Frames
import KcoreProofs.Word64
import KcoreProofs.Refinement
open Aeneas Aeneas.Std Result

/-!
# `bitmap.rs` refines the frame model `RunuxSpec.Frames` (level N3)

`R b m` relates the translated Rust state `b : Bitmap W` (the `words` array
and the `free` counter) to the model state `m : Frames.Map` (one `Bool` per
frame, `true` = in use, imported from `specs/lean4/RunuxSpec/Frames.lean`):

- `m` has one flag per bit of `words` (`64 * W` flags);
- flag `i` is bit `i % 64` of word `i / 64`;
- the counter `free` is the number of free frames of the model.

Each `*_refines` theorem is a simulation step, in the weakest-precondition
form of Aeneas: if `R b m` holds before the call, the translated Rust
function returns (no panic: no overflow, no index out of bounds), its result
is the result of the model's step, and `R` holds between the new Rust state
and the new model state. When the model refuses (`none`), the Rust function
returns `false` and leaves its state unchanged. `is_used` and `free_count` do
not change the state, so `R` still holds after them. `new_refines` relates
`Bitmap::new` to the model's initial state `Frames.init (64 * W)`.
`alloc_refines` relates `Bitmap::alloc` to `Frames.alloc`: the Rust function
returns the model's frame (the lowest free one) and the new states are
related; when the model has no free frame, it returns `None` and the same
bitmap.

The hypothesis `W * 64 ≤ Usize.max` says that `Bitmap::<W>::BITS` does not
overflow. Rust evaluates `BITS` at compile time, so it holds for every
instantiation that compiles (the kernel uses `W = 4096`); the translation
computes it at run time, as a `Result`, hence the hypothesis.

How the proofs are built (the template for the next module): the 64-bit word
facts are in `KcoreProofs/Word64.lean`; the shape of a simulation step
(`Transition`, `transition_spec`, `as_transition`) is in
`KcoreProofs/Refinement.lean`; what is specific to the bitmap is here: `R`,
`word_lt` and the free-count bounds, and `R_write`, `R_set_bit` and
`R_clear_bit`, which say what the writes of `reserve` and `release` do to `R`.
`reserve_refines` and `release_refines` are then one case split on the model
(`as_transition`, `transition_spec`), the bounds, `step*`, and one `R_*` lemma.

Not covered: `alloc_from`, `alloc_contiguous`, `scan_free` and the
`Default` impl (not translated); the kernel's lock around the bitmap and any
concurrent access (a lost update breaks the `free` part of `R`); the
compiler.
-/

namespace kcore.bitmap.proof
open RunuxSpec kcore.refinement
open kcore.word64.proof (bitOf bitOf_set_bit bitOf_clear_bit test_bitOf word_at mod64_lt)

/-! ## Word lemmas

The bit-vector lemmas about `u64` words are proved once, in
`KcoreProofs/Word64.lean` (namespace `kcore.word64.proof`). The nine below keep
their names (and so their line in `AXIOMS.txt`); each is the generic lemma. -/

theorem one_shl_getLsbD (k j : Nat) (hk : k < 64) :
    ((1#64) <<< k).getLsbD j = decide (j = k) :=
  kcore.word64.proof.one_shl_getLsbD k j hk

theorem and_mask_ne_zero (x : BitVec 64) (k : Nat) (hk : k < 64) :
    (x &&& ((1#64) <<< k) ≠ 0#64) ↔ x.getLsbD k = true :=
  kcore.word64.proof.and_mask_ne_zero x k hk

/-- The Rust test `x & y != 0` with `y = 1 << k` reads bit `k` of `x`. -/
theorem test_bit (x y : U64) (k : Nat) (hk : k < 64) (hy : UScalar.bv y = 1#64 <<< k) :
    ((x &&& y) != 0#u64) = x.bv.getLsbD k :=
  kcore.word64.proof.test_bit x y k hk hy

theorem or_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) :
    (x ||| ((1#64) <<< k)).getLsbD j = if j = k then true else x.getLsbD j :=
  kcore.word64.proof.or_mask_getLsbD x k j hk

theorem andn_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) (hj : j < 64) :
    (x &&& ~~~((1#64) <<< k)).getLsbD j = if j = k then false else x.getLsbD j :=
  kcore.word64.proof.andn_mask_getLsbD x k j hk hj

/-- Writing word `i / 64` changes only the bits of that word. -/
theorem bitOf_set (ws : List U64) (x : U64) (i : Nat) (hw : i / 64 < ws.length) (v : Bool)
    (hx : ∀ j < 64, x.bv.getLsbD j = if j = i % 64 then v else (ws[i / 64]!).bv.getLsbD j)
    (j : Nat) : bitOf (ws.set (i / 64) x) j = if j = i then v else bitOf ws j :=
  kcore.word64.proof.bitOf_set ws x i hw v hx j

/-- The refinement relation between the Rust bitmap and the model map. -/
structure R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop where
  len : m.length = 64 * W.val
  bits : ∀ i (h : i < m.length), m[i] = bitOf b.words.val i
  free : b.free.val = Frames.freeCount m

theorem isUsed_of_ge (m : Frames.Map) (i : Nat) (h : m.length ≤ i) : Frames.isUsed m i = true := by
  simp [Frames.isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_none h]

theorem isUsed_of_lt (m : Frames.Map) (i : Nat) (h : i < m.length) : Frames.isUsed m i = m[i] := by
  simp [Frames.isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem h]

/-! ## What `R` gives, and what a write does to it

Specific to the bitmap; the same four facts are needed by every function that
reads or writes one frame. -/

/-- A frame of the model is a bit of a word of the array. -/
theorem word_lt {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m) {i : Nat}
    (hi : i < m.length) : i / 64 < b.words.val.length := by
  have := hR.len
  simp
  omega

/-- A free frame of the model is in range. -/
theorem lt_of_free {m : Frames.Map} {i : Nat} (h : Frames.isUsed m i = false) : i < m.length := by
  by_contra hc
  rw [isUsed_of_ge m i (by omega)] at h
  simp at h

/-- The model's `isUsed` is the bit of the word, inside the map. -/
theorem isUsed_eq_bitOf {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m)
    {i : Nat} (hi : i < m.length) : Frames.isUsed m i = bitOf b.words.val i := by
  rw [isUsed_of_lt m i hi, hR.bits i hi]

/-- Writing bit `i` of the words (`a`) and the counter (`f`) keeps `R`, when the bits and the
counter are those of the model's `m.set i v`. -/
theorem R_write {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m) {i : Nat}
    (hi : i < m.length) (v : Bool) (a : Array U64 W) (f : Usize)
    (ha : ∀ j, bitOf a.val j = if j = i then v else bitOf b.words.val j)
    (hf : f.val = Frames.freeCount (m.set i v)) : R { words := a, free := f } (m.set i v) where
  len := by simp [hR.len]
  bits := fun j hj => by
    have hj' : j < m.length := by simpa using hj
    rw [List.getElem_set, ha j]
    by_cases hji : j = i
    · subst hji; simp
    · simp [hji, Ne.symm hji, hR.bits j hj']
  free := hf

/-- Reserving a free frame takes one from the free count. -/
theorem freeCount_set_true {m : Frames.Map} {i : Nat} (hi : i < m.length) (h : m[i] = false) :
    Frames.freeCount (m.set i true) + 1 = Frames.freeCount m := by
  simp only [Frames.freeCount, List.count_set hi, h]
  have : 0 < List.count false m := List.count_pos_iff.mpr (h ▸ List.getElem_mem hi)
  simp
  omega

/-- Releasing a used frame adds one to the free count. -/
theorem freeCount_set_false {m : Frames.Map} {i : Nat} (hi : i < m.length) (h : m[i] = true) :
    Frames.freeCount (m.set i false) = Frames.freeCount m + 1 := by
  simp [Frames.freeCount, List.count_set hi, h]

/-- There are no more free frames than frames. -/
theorem freeCount_le (m : Frames.Map) : Frames.freeCount m ≤ m.length := by
  simpa [Frames.freeCount] using List.count_le_length (a := false) (l := m)

/-- `Bitmap::is_used` is `Frames.isUsed`, for every `i` (also `i ≥ BITS`, where
both say "in use"). The state does not change. -/
theorem is_used_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.is_used b i ⦃ r => r = Frames.isUsed m i.val ⦄ := by
  unfold kcore.bitmap.Bitmap.is_used kcore.bitmap.Bitmap.BITS
  step*
  · rw [isUsed_of_ge m i.val (by have := hR.len; scalar_tac)]
  · have hlt : i.val < m.length := by have := hR.len; scalar_tac
    rw [isUsed_eq_bitOf hR hlt]
    have hi6 : i6 = i3 &&& i5 := by rw [UScalar.eq_equiv_bv_eq]; simpa using i6_post1
    exact test_bitOf _ i.val i3 i5 i6 (word_at _ i.val (word_lt hR hlt) i2 i2_post i3 i3_post)
      (by simpa [i4_post] using i5_post1) hi6

/-- `R` after the write that `reserve` performs: `words[i / 64] |= 1 << (i % 64)` and
`free -= 1`. The hypotheses are the postconditions that `step` gives for each line of the
translated function (`i1 = i % 64`, `i2 = 1 << i1`, `i3 = i / 64`, `i4 = words[i3]`,
`i5 = i4 | i2`, `a = words.set i3 i5`, `f = free - 1`). -/
theorem R_set_bit {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m)
    {i : Usize} (hlt : i.val < m.length) (hmi : m[i.val] = false) {i1 i3 : Usize}
    {i2 i4 i5 : U64} {a : Array U64 W} {f : Usize}
    (hi1 : i1.val = i.val % 64) (hi2 : i2.bv = U64.bv 1#u64 <<< i1.val)
    (hi3 : i3.val = i.val / 64) (hi4 : i4 = b.words.val[i3.val]'(by have := word_lt hR hlt; omega))
    (hi5 : i5.bv = i4.bv ||| i2.bv) (ha : a = b.words.set i3 i5) (hf : f.val = b.free.val - 1) :
    R { words := a, free := f } (m.set i.val true) := by
  have hw := word_lt hR hlt
  have hmask : i2.bv = 1#64 <<< (i.val % 64) := by simpa [hi1] using hi2
  have hcount := freeCount_set_true hlt hmi
  refine R_write hR hlt true a f (fun j => ?_) (by rw [hf, hR.free]; omega)
  rw [show a.val = b.words.val.set (i.val / 64) i5 by rw [ha, Array.set_val_eq, hi3]]
  exact bitOf_set_bit _ i.val hw i4 i2 i5 (word_at _ i.val hw i3 hi3 i4 hi4) hmask hi5 j

/-- `R` after the write that `release` performs: `words[i / 64] &= !(1 << (i % 64))` and
`free += 1` (`i2 = i % 64`, `i3 = 1 << i2`, `i4 = !i3`, `i5 = i / 64`, `i6 = words[i5]`,
`i7 = i6 & i4`, `a = words.set i5 i7`, `f = free + 1`). -/
theorem R_clear_bit {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m)
    {i : Usize} (hlt : i.val < m.length) (hmi : m[i.val] = true) {i2 i5 : Usize}
    {i3 i4 i6 i7 : U64} {a : Array U64 W} {f : Usize}
    (hi2 : i2.val = i.val % 64) (hi3 : i3.bv = U64.bv 1#u64 <<< i2.val) (hi4 : i4 = ~~~i3)
    (hi5 : i5.val = i.val / 64) (hi6 : i6 = b.words.val[i5.val]'(by have := word_lt hR hlt; omega))
    (hi7 : i7.bv = i6.bv &&& i4.bv) (ha : a = b.words.set i5 i7) (hf : f.val = b.free.val + 1) :
    R { words := a, free := f } (m.set i.val false) := by
  have hw := word_lt hR hlt
  have hmask : i3.bv = 1#64 <<< (i.val % 64) := by simpa [hi2] using hi3
  have hn : i4.bv = ~~~i3.bv := by rw [hi4]; rfl
  have hcount := freeCount_set_false hlt hmi
  refine R_write hR hlt false a f (fun j => ?_) (by rw [hf, hR.free]; omega)
  rw [show a.val = b.words.val.set (i.val / 64) i7 by rw [ha, Array.set_val_eq, hi5]]
  exact bitOf_clear_bit _ i.val hw i6 i3 i4 i7 (word_at _ i.val hw i5 hi5 i6 hi6) hmask hn hi7 j

/-- Reserving a free frame cannot take the free count below zero. -/
theorem free_pos {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m) {i : Nat}
    (hlt : i < m.length) (hmi : m[i] = false) : 1 ≤ b.free.val := by
  have := freeCount_set_true hlt hmi
  rw [hR.free]
  omega

/-- Releasing a used frame cannot overflow the free count. -/
theorem free_succ_le {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hW : W.val * 64 ≤ Usize.max)
    (hR : R b m) {i : Nat} (hlt : i < m.length) (hmi : m[i] = true) : b.free.val + 1 ≤ Usize.max := by
  have h1 := freeCount_le (m.set i false)
  have := freeCount_set_false hlt hmi
  have := hR.len
  rw [hR.free]
  simp at h1
  omega

/-- `Bitmap::reserve` is `Frames.reserve`: `true` and `R` with the new map when
the model reserves the frame; `false` and the same bitmap when it refuses. -/
theorem reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  as_transition R true false b (Frames.reserve m i.val)
  unfold kcore.bitmap.Bitmap.reserve
  step with is_used_refines hW b m hR i as ⟨u, hu⟩
  apply transition_spec
  · intro hres  -- the model refuses: the frame is in use
    have hU : u = true := by simp_all [Frames.reserve]
    simp [hU]
  · intro m' hres  -- the model reserves the frame
    have hfree : Frames.isUsed m i.val = false := by by_contra h; simp_all [Frames.reserve]
    have hlt := lt_of_free hfree
    have hmi : m[i.val] = false := by rw [← isUsed_of_lt m i.val hlt]; exact hfree
    have hU : ¬ u = true := by simp_all
    simp only [hU]
    have hw := word_lt hR hlt
    have hpos := free_pos hR hlt hmi
    step*
    have : m' = m.set i.val true := by simp_all [Frames.reserve]
    subst this
    exact R_set_bit hR hlt hmi i1_post i2_post1 i3_post i4_post i5_post1 a_post i6_post

/-- `Bitmap::release` is `Frames.release`, with the same two outcomes as
`reserve_refines`. -/
theorem release_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.release b i ⦃ r =>
      match Frames.release m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  as_transition R true false b (Frames.release m i.val)
  unfold kcore.bitmap.Bitmap.release kcore.bitmap.Bitmap.BITS
  step as ⟨n, hn⟩
  apply transition_spec
  · intro hres  -- the model refuses: out of range, or the frame is free
    by_cases hge : i ≥ n
    · simp [hge]
    · simp only [hge, ↓reduceIte]
      step with is_used_refines hW b m hR i as ⟨u, hu⟩
      have hU : u = false := by
        have hlt : i.val < m.length := by have := hR.len; scalar_tac
        simp_all [Frames.release]
      simp [hU]
  · intro m' hres  -- the model releases the frame
    have hlt : i.val < m.length ∧ Frames.isUsed m i.val = true := by
      by_contra h; simp_all [Frames.release]
    have hge : ¬ i ≥ n := by have := hR.len; scalar_tac
    have hmi : m[i.val] = true := by rw [← isUsed_of_lt m i.val hlt.1]; exact hlt.2
    simp only [hge, ↓reduceIte]
    step with is_used_refines hW b m hR i as ⟨u, hu⟩
    have hU : u = true := by simp_all
    have hbound := free_succ_le hW hR hlt.1 hmi
    have hw := word_lt hR hlt.1
    simp only [hU, ↓reduceIte]
    step*
    have : m' = m.set i.val false := by simp_all [Frames.release]
    subst this
    exact R_clear_bit hR hlt.1 hmi i2_post i3_post1 i4_post i5_post i6_post i7_post1 a_post i8_post

/-- `Bitmap::free_count` is `Frames.freeCount`. The state does not change. -/
theorem free_count_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r.val = Frames.freeCount m ⦄ := by
  unfold kcore.bitmap.Bitmap.free_count
  simp [hR.free]

theorem max_val : (core.num.U64.MAX).val = 2 ^ 64 - 1 := by
  simp [core.num.U64.MAX, U64.rMax, UScalar.ofNat, UScalar.ofNatCore_val_eq]

theorem max_getLsbD (j : Nat) (hj : j < 64) : (core.num.U64.MAX).bv.getLsbD j = true := by
  have h : (core.num.U64.MAX).bv.getLsbD j = (core.num.U64.MAX).val.testBit j := rfl
  rw [h, max_val, Nat.testBit_two_pow_sub_one]
  simp [hj]

/-- `Bitmap::new` is related to the model's initial state: `64 * W` frames, all
in use, none free. -/
theorem new_refines (W : Usize) :
    kcore.bitmap.Bitmap.new W ⦃ b => R b (Frames.init (64 * W.val)) ⦄ := by
  unfold kcore.bitmap.Bitmap.new
  simp only [WP.spec_ok]
  refine ⟨by simp [Frames.init], ?_, by simp [Frames.init, Frames.freeCount, List.count_replicate]⟩
  intro j hj
  have hj' : j < 64 * W.val := by simpa [Frames.init] using hj
  have hw : j / 64 < W.val := by omega
  simp only [Frames.init, List.getElem_replicate, bitOf, Array.repeat_val]
  rw [List.getElem!_eq_getElem?_getD, List.getElem?_replicate]
  simp only [hw, ↓reduceIte, Option.getD_some]
  exact (max_getLsbD (j % 64) (Nat.mod_lt _ (by decide))).symm

/-! ## `alloc`

`Bitmap::alloc` scans the words in order and, in the first word `word` that is
not `u64::MAX`, takes the lowest clear bit `r`, computed as
`63 - (!word & (word + 1)).leading_zeros()`. The lemmas below show that this
expression is `r` (`lowest_clear_index`), then that the frame `64 * w + r` is
the model's `Frames.lowest` (`model_alloc_some`). -/

/-- A word other than `u64::MAX` has a lowest clear bit `r`. -/
theorem exists_lowest_clear (x : BitVec 64) (hx : x ≠ BitVec.allOnes 64) :
    ∃ r < 64, x.getLsbD r = false ∧ ∀ j < r, x.getLsbD j = true :=
  kcore.word64.proof.exists_lowest_clear x hx

/-- `!x & (x + 1)` keeps only the lowest clear bit `r` of `x`. -/
theorem lowest_clear_mask (x : BitVec 64) (r : Nat) (hr : r < 64)
    (h0 : x.getLsbD r = false) (h1 : ∀ j < r, x.getLsbD j = true) :
    ~~~x &&& (x + 1#64) = BitVec.twoPow 64 r :=
  kcore.word64.proof.lowest_clear_mask x r hr h0 h1

/-- `leading_zeros` (Aeneas's model, `BitVec.leadingZeros`) of the word whose
only set bit is `r` is `63 - r`. -/
theorem leadingZeros_twoPow (r : Nat) (hr : r < 64) :
    Aeneas.Std.BitVec.leadingZeros (BitVec.twoPow 64 r) = 63 - r :=
  kcore.word64.proof.leadingZeros_twoPow r hr

/-- The values `alloc` computes from a word whose lowest clear bit is `r`
(`i1 = !word`, `i2 = word + 1`, `i3 = i1 & i2`, `i4 = i3.leading_zeros()`):
`i4 = 63 - r`, so `63 - i4 = r`. -/
theorem lowest_clear_index (word i1 i2 i3 : U64) (i4 : U32) (r : Nat) (hr : r < 64)
    (h0 : word.bv.getLsbD r = false) (h1 : ∀ j < r, word.bv.getLsbD j = true)
    (hi1 : i1 = ~~~word) (hi2 : i2.val = word.val + 1) (hi3 : i3.bv = i1.bv &&& i2.bv)
    (hi4 : i4 = core.num.U64.leading_zeros i3) : i4.val = 63 - r := by
  have e3 : i3.bv = BitVec.twoPow 64 r := by
    rw [kcore.word64.proof.clear_mask_bv word i1 i2 i3 hi1 hi2 hi3]
    exact lowest_clear_mask word.bv r hr h0 h1
  rw [hi4]
  simp only [core.num.U64.leading_zeros, e3, leadingZeros_twoPow r hr]
  show (BitVec.ofNat 32 (63 - r)).toNat = 63 - r
  rw [BitVec.toNat_ofNat]
  omega

/-- The Rust test `word != u64::MAX`: some bit of `word` is clear, and
`word + 1` does not overflow. -/
theorem word_ne_max (word : U64) (h : (word != core.num.U64.MAX) = true) :
    word.bv ≠ BitVec.allOnes 64 ∧ word.val + 1 ≤ U64.max := by
  have hv : word.val ≠ 2 ^ 64 - 1 := by
    intro hv
    have : word = core.num.U64.MAX := by
      apply UScalar.eq_of_val_eq
      rw [hv, max_val]
    simp [this] at h
  refine ⟨fun hb => hv ?_, ?_⟩
  · have := congrArg BitVec.toNat hb
    simpa using this
  · have := word.hBounds
    simp [UScalarTy.numBits] at this
    simp [U64.max, U64.numBits]
    omega

/-- Under `R`, flag `64 * w + k` of the model is bit `k` of word `w`. -/
theorem flag_of_word {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m)
    (w k : Nat) (hk : k < 64) (h : 64 * w + k < m.length) :
    m[64 * w + k] = (b.words.val[w]!).bv.getLsbD k := by
  rw [hR.bits _ h, bitOf]
  have e1 : (64 * w + k) / 64 = w := by omega
  have e2 : (64 * w + k) % 64 = k := by omega
  rw [e1, e2]

/-- The model allocates frame `i` when it is free and every frame below it is
in use. -/
theorem model_alloc_some (m : Frames.Map) (i : Nat) (hi : i < m.length) (hfree : m[i] = false)
    (hbelow : ∀ j (h : j < m.length), j < i → m[j] = true) :
    Frames.alloc m = some (i, m.set i true) := by
  have hlow : Frames.lowest m = i := by
    unfold Frames.lowest
    rw [List.findIdx_eq hi]
    exact ⟨by simp [hfree], fun j hj => by simp [hbelow j (by omega) hj]⟩
  simp [Frames.alloc, hlow, hi]

/-- The model allocates nothing when every frame is in use. -/
theorem model_alloc_none (m : Frames.Map) (hall : ∀ j (h : j < m.length), m[j] = true) :
    Frames.alloc m = none := by
  have hlow : Frames.lowest m = m.length := by
    unfold Frames.lowest
    rw [List.findIdx_eq_length]
    intro x hx
    obtain ⟨j, hj, rfl⟩ := List.getElem_of_mem hx
    simp [hall j hj]
  simp [Frames.alloc, hlow]

/-- The loop of `Bitmap::alloc`, started at word `w` when every frame of the
words before `w` is in use: it gives the result `alloc_refines` states. -/
theorem alloc_loop_spec {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (w : Usize)
    (hw : w.val ≤ W.val) (hused : ∀ j (h : j < m.length), j < 64 * w.val → m[j] = true) :
    kcore.bitmap.Bitmap.alloc_loop b w ⦃ r =>
      match Frames.alloc m with
      | some (i, m') => (∃ u : Usize, r.1 = some u ∧ u.val = i) ∧ R r.2 m'
      | none => r.1 = none ∧ r.2 = b ⦄ := by
  unfold kcore.bitmap.Bitmap.alloc_loop
  apply loop.spec_decr_nat (fun w => W.val - w.val)
    (fun w => w.val ≤ W.val ∧ ∀ j (h : j < m.length), j < 64 * w.val → m[j] = true)
  · rintro w ⟨-, hused⟩
    have hlen := hR.len
    unfold kcore.bitmap.Bitmap.alloc_loop.body
    split
    · rename_i hlt
      have hwl : w.val < W.val := by scalar_tac
      have hwlen : w.val < b.words.val.length := by simp; omega
      step as ⟨word, hword⟩
      have hwb : b.words.val[w.val]! = word := by
        rw [hword, List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem hwlen]
        rfl
      split
      · -- `word != u64::MAX`: frame `64 * w + r` is the lowest free one.
        rename_i hne
        obtain ⟨hne', hwv⟩ := word_ne_max word hne
        obtain ⟨r, hr, h0, h1⟩ := exists_lowest_clear word.bv hne'
        step as ⟨i, hi⟩
        step as ⟨i1, hi1⟩
        step as ⟨i2, hi2⟩
        step as ⟨i3, hi3, hi3'⟩
        step as ⟨i4, hi4⟩
        have hv4 : i4.val = 63 - r :=
          lowest_clear_index word i1 i2 i3 i4 r hr h0 h1 hi1 hi2 hi3' hi4
        step as ⟨i5, hi5, _⟩
        step as ⟨i6, hi6⟩
        have hv6 : i6.val = r := by
          rw [hi6, UScalar.cast_val_eq, hi5, hv4]
          have : 63 - (63 - r) = r := by omega
          rw [this]
          apply Nat.mod_eq_of_lt
          have : 2 ^ 32 ≤ 2 ^ UScalarTy.Usize.numBits := by
            rcases System.Platform.numBits_eq with h | h <;> simp [h]
          omega
        have hmax7 : i.val + i6.val ≤ Usize.max := by rw [hi, hv6]; omega
        step as ⟨i7, hi7⟩
        have hv7 : i7.val = 64 * w.val + r := by rw [hi7, hi, hv6]; ring
        have hlt7 : i7.val < m.length := by rw [hv7, hlen]; omega
        have hfree : m[i7.val] = false := by
          have := flag_of_word b m hR w.val r hr (by rw [← hv7]; exact hlt7)
          simp only [← hv7, hwb] at this
          rw [this, h0]
        have hbelow : ∀ j (h : j < m.length), j < i7.val → m[j] = true := by
          intro j h hj
          by_cases hjw : j < 64 * w.val
          · exact hused j h hjw
          · have hk : j - 64 * w.val < r := by omega
            have := flag_of_word b m hR w.val (j - 64 * w.val) (by omega)
              (by rw [show 64 * w.val + (j - 64 * w.val) = j by omega]; exact h)
            simp only [show 64 * w.val + (j - 64 * w.val) = j by omega, hwb] at this
            rw [this, h1 _ hk]
        have hres : Frames.reserve m i7.val = some (m.set i7.val true) := by
          have : Frames.isUsed m i7.val = false := by
            rw [isUsed_of_lt m i7.val hlt7, hfree]
          simp [Frames.reserve, this]
        step with reserve_refines hW b m hR i7 as ⟨ok', b', hpost⟩
        rw [hres] at hpost
        rw [model_alloc_some m i7.val hlt7 hfree hbelow]
        exact ⟨⟨i7, rfl, rfl⟩, hpost.2⟩
      · -- `word == u64::MAX`: the 64 frames of word `w` are in use.
        rename_i heq
        have hmax : word = core.num.U64.MAX := by
          by_contra hc
          exact heq (bne_iff_ne.mpr hc)
        step as ⟨w1, hw1⟩
        refine ⟨by omega, ?_, by omega⟩
        intro j h hj
        by_cases hjw : j < 64 * w.val
        · exact hused j h hjw
        · have hk : j - 64 * w.val < 64 := by omega
          have := flag_of_word b m hR w.val (j - 64 * w.val) hk
            (by rw [show 64 * w.val + (j - 64 * w.val) = j by omega]; exact h)
          simp only [show 64 * w.val + (j - 64 * w.val) = j by omega, hwb, hmax] at this
          rw [this, max_getLsbD _ hk]
    · -- `w == W`: every frame is in use.
      have hall : ∀ j (h : j < m.length), m[j] = true := by
        intro j h
        exact hused j h (by have : W.val ≤ w.val := by scalar_tac
                            omega)
      simp [WP.spec_ok, model_alloc_none m hall]
  · exact ⟨hw, hused⟩

/-- `Bitmap::alloc` is `Frames.alloc`. When the model allocates frame `i` (the
lowest free frame) with new map `m'`, the Rust function returns `Some(i)` and a
bitmap `b'` with `R b' m'` (so no overflow, no index out of bounds, and the
`free - 1` of `reserve` cannot underflow). When the model finds no free frame,
it returns `None` and the same bitmap. -/
theorem alloc_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) :
    kcore.bitmap.Bitmap.alloc b ⦃ r =>
      match Frames.alloc m with
      | some (i, m') => (∃ u : Usize, r.1 = some u ∧ u.val = i) ∧ R r.2 m'
      | none => r.1 = none ∧ r.2 = b ⦄ := by
  unfold kcore.bitmap.Bitmap.alloc
  exact alloc_loop_spec hW b m hR 0#usize (by simp) (fun j _ hj => by simp at hj)

end kcore.bitmap.proof
