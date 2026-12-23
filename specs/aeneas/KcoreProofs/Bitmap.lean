import Kcore
import KcoreProofs.FramesModel
open Aeneas Aeneas.Std Result

/-!
# `bitmap.rs` refines the frame model `RunuxSpec.Frames` (level N3)

`R b m` relates the translated Rust state `b : Bitmap W` (the `words` array
and the `free` counter) to the model state `m : Frames.Map` (one `Bool` per
frame, `true` = in use, from `FramesModel.lean`, a checked copy of
`specs/lean4/RunuxSpec/Frames.lean`):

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

Not covered: `alloc_from`, `alloc_contiguous`, `scan_free` and the
`Default` impl (not translated); the kernel's lock around the bitmap and any
concurrent access (a lost update breaks the `free` part of `R`); the
compiler.
-/

namespace kcore.bitmap.proof
open RunuxSpec

theorem one_shl_getLsbD (k j : Nat) (hk : k < 64) :
    ((1#64) <<< k).getLsbD j = decide (j = k) := by
  simp only [BitVec.getLsbD_shiftLeft, BitVec.getLsbD_one]
  by_cases h : j = k
  · subst h; simp [hk]
  · by_cases h2 : j < k
    · simp [h, h2]
    · have : j - k ≠ 0 := by omega
      simp [h, h2, this]

theorem and_mask_ne_zero (x : BitVec 64) (k : Nat) (hk : k < 64) :
    (x &&& ((1#64) <<< k) ≠ 0#64) ↔ x.getLsbD k = true := by
  constructor
  · intro h
    by_contra hb
    apply h
    apply BitVec.eq_of_getLsbD_eq
    intro j hj
    simp only [BitVec.getLsbD_and, one_shl_getLsbD k j hk, BitVec.getLsbD_zero]
    by_cases hjk : j = k
    · subst hjk; simp_all
    · simp [hjk]
  · intro hb h
    have := congrArg (fun v => v.getLsbD k) h
    simp only [BitVec.getLsbD_and, one_shl_getLsbD k k hk, BitVec.getLsbD_zero] at this
    simp_all

/-- The Rust test `x & y != 0` with `y = 1 << k` reads bit `k` of `x`. -/
theorem test_bit (x y : U64) (k : Nat) (hk : k < 64) (hy : UScalar.bv y = 1#64 <<< k) :
    ((x &&& y) != 0#u64) = x.bv.getLsbD k := by
  by_cases h : (x &&& y) = 0#u64
  · have hb : (x &&& y).bv = 0#64 := by rw [h]; simp
    simp only [UScalar.bv_and, hy] at hb
    have := (and_mask_ne_zero x.bv k hk).not.mp (by simpa using hb)
    simp [h, this]
  · have hb : (x &&& y).bv ≠ 0#64 := by
      intro hb; apply h; rw [UScalar.eq_equiv_bv_eq]; simpa using hb
    simp only [UScalar.bv_and, hy] at hb
    have := (and_mask_ne_zero x.bv k hk).mp hb
    simp [h, this]

/-- Bit `i` of the bitmap: bit `i % 64` of word `i / 64`. -/
def bitOf (ws : List U64) (i : Nat) : Bool := (ws[i / 64]!).bv.getLsbD (i % 64)

theorem or_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) :
    (x ||| ((1#64) <<< k)).getLsbD j = if j = k then true else x.getLsbD j := by
  simp only [BitVec.getLsbD_or, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h]

theorem andn_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) (hj : j < 64) :
    (x &&& ~~~((1#64) <<< k)).getLsbD j = if j = k then false else x.getLsbD j := by
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_not, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h, hj]

/-- Writing word `i / 64` changes only the bits of that word. -/
theorem bitOf_set (ws : List U64) (x : U64) (i : Nat) (hw : i / 64 < ws.length) (v : Bool)
    (hx : ∀ j < 64, x.bv.getLsbD j = if j = i % 64 then v else (ws[i / 64]!).bv.getLsbD j)
    (j : Nat) : bitOf (ws.set (i / 64) x) j = if j = i then v else bitOf ws j := by
  unfold bitOf
  by_cases hj : j / 64 = i / 64
  · have hk : j % 64 < 64 := Nat.mod_lt _ (by decide)
    rw [hj, List.getElem!_eq_getElem?_getD, List.getElem?_set_self hw, Option.getD_some, hx _ hk]
    by_cases hji : j = i
    · subst hji; simp
    · have : j % 64 ≠ i % 64 := by omega
      simp [hji, this]
  · have hji : j ≠ i := by intro h; apply hj; rw [h]
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_ne (Ne.symm hj), ← List.getElem!_eq_getElem?_getD]
    simp [hji]

/-- The refinement relation between the Rust bitmap and the model map. -/
structure R {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop where
  len : m.length = 64 * W.val
  bits : ∀ i (h : i < m.length), m[i] = bitOf b.words.val i
  free : b.free.val = Frames.freeCount m

theorem isUsed_of_ge (m : Frames.Map) (i : Nat) (h : m.length ≤ i) : Frames.isUsed m i = true := by
  simp [Frames.isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_none h]

theorem isUsed_of_lt (m : Frames.Map) (i : Nat) (h : i < m.length) : Frames.isUsed m i = m[i] := by
  simp [Frames.isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem h]

/-- `Bitmap::is_used` is `Frames.isUsed`, for every `i` (also `i ≥ BITS`, where
both say "in use"). The state does not change. -/
theorem is_used_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.is_used b i ⦃ r => r = Frames.isUsed m i.val ⦄ := by
  unfold kcore.bitmap.Bitmap.is_used kcore.bitmap.Bitmap.BITS
  step*
  · rw [isUsed_of_ge m i.val (by have := hR.len; scalar_tac)]
  · have hlt : i.val < m.length := by have := hR.len; scalar_tac
    rw [isUsed_of_lt m i.val hlt, hR.bits i.val hlt]
    have hw : i.val / 64 < (b.words.val).length := by simp; scalar_tac
    have hk : i.val % 64 < 64 := Nat.mod_lt _ (by decide)
    have hb := test_bit i3 i5 (i.val % 64) hk (by simpa [i4_post] using i5_post1)
    have hi6 : i6 = i3 &&& i5 := by rw [UScalar.eq_equiv_bv_eq]; simpa using i6_post1
    rw [hi6, hb, i3_post]
    simp only [bitOf, i2_post]
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem hw]
    rfl

/-- `Bitmap::reserve` is `Frames.reserve`: `true` and `R` with the new map when
the model reserves the frame; `false` and the same bitmap when it refuses. -/
theorem reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  unfold kcore.bitmap.Bitmap.reserve
  step with is_used_refines hW b m hR i as ⟨u, hu⟩
  by_cases hU : u = true
  · have hres : Frames.reserve m i.val = none := by
      simp [Frames.reserve, ← hu, hU]
    simp [hU, hres]
  · have hfree : Frames.isUsed m i.val = false := by simp_all
    have hlt : i.val < m.length := by
      by_contra h
      rw [isUsed_of_ge m i.val (by omega)] at hfree
      simp at hfree
    have hmi : m[i.val] = false := by rw [← isUsed_of_lt m i.val hlt]; exact hfree
    have hres : Frames.reserve m i.val = some (m.set i.val true) := by
      simp [Frames.reserve, hfree]
    have hw : i.val / 64 < b.words.val.length := by have := hR.len; simp; scalar_tac
    have hpos : 1 ≤ b.free.val := by
      rw [hR.free, Frames.freeCount]
      apply List.count_pos_iff.mpr
      rw [← hmi]; exact List.getElem_mem hlt
    simp only [hU, hres, Bool.false_eq_true, ↓reduceIte]
    step*
    have hk : i.val % 64 < 64 := Nat.mod_lt _ (by decide)
    have hmask : UScalar.bv i2 = 1#64 <<< (i.val % 64) := by simpa [i1_post] using i2_post1
    have hx : ∀ j < 64, i5.bv.getLsbD j =
        if j = i.val % 64 then true else ((b.words.val)[i.val / 64]!).bv.getLsbD j := by
      intro j _
      have e5 : UScalar.bv i5 = UScalar.bv i4 ||| UScalar.bv i2 := i5_post1
      have e4 : (b.words.val)[i.val / 64]! = i4 := by
        rw [i4_post, List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem hw]
        simp [i3_post]
      show (UScalar.bv i5).getLsbD j = _
      rw [e5, hmask, or_mask_getLsbD _ _ _ hk, e4]
    have ha : a.val = (b.words.val).set (i.val / 64) i5 := by
      rw [a_post, Array.set_val_eq, i3_post]
    refine ⟨?_, ?_, ?_⟩
    · simp [hR.len]
    · intro j hj
      rw [ha, bitOf_set _ i5 i.val hw true hx j, List.getElem_set]
      by_cases hji : j = i.val
      · subst hji; simp
      · have hj' : j < m.length := by simpa using hj
        simp [hji, Ne.symm hji, hR.bits j hj']
    · rw [i6_post, hR.free, Frames.freeCount, Frames.freeCount, List.count_set hlt, hmi]
      simp

/-- `Bitmap::release` is `Frames.release`, with the same two outcomes as
`reserve_refines`. -/
theorem release_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.release b i ⦃ r =>
      match Frames.release m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  unfold kcore.bitmap.Bitmap.release kcore.bitmap.Bitmap.BITS
  step as ⟨n, hn⟩
  by_cases hge : i ≥ n
  · have hres : Frames.release m i.val = none := by
      have : ¬ i.val < m.length := by have := hR.len; scalar_tac
      simp [Frames.release, this]
    simp [hge, hres]
  · simp only [hge, ↓reduceIte]
    have hlt : i.val < m.length := by have := hR.len; scalar_tac
    step with is_used_refines hW b m hR i as ⟨u, hu⟩
    by_cases hU : u = true
    · have hused : m[i.val] = true := by rw [← isUsed_of_lt m i.val hlt, ← hu, hU]
      have hres : Frames.release m i.val = some (m.set i.val false) := by
        simp [Frames.release, hlt, ← hu, hU]
      have hw : i.val / 64 < b.words.val.length := by have := hR.len; simp; scalar_tac
      have hcount : Frames.freeCount (m.set i.val false) = Frames.freeCount m + 1 := by
        simp [Frames.freeCount, List.count_set hlt, hused]
      have hbound : b.free.val + 1 ≤ Usize.max := by
        have h1 : Frames.freeCount (m.set i.val false) ≤ m.length := by
          have := List.count_le_length (a := false) (l := m.set i.val false)
          simpa [Frames.freeCount] using this
        have := hR.len
        rw [hR.free]; omega
      simp only [hU, hres, ↓reduceIte]
      step*
      have hk : i.val % 64 < 64 := Nat.mod_lt _ (by decide)
      have hmask : UScalar.bv i3 = 1#64 <<< (i.val % 64) := by simpa [i2_post] using i3_post1
      have hx : ∀ j < 64, i7.bv.getLsbD j =
          if j = i.val % 64 then false else ((b.words.val)[i.val / 64]!).bv.getLsbD j := by
        intro j hj
        have e7 : UScalar.bv i7 = UScalar.bv i6 &&& ~~~(UScalar.bv i3) := by
          have e4 : UScalar.bv i4 = ~~~(UScalar.bv i3) := by rw [i4_post]; rfl
          rw [← e4]; exact i7_post1
        have e6 : (b.words.val)[i.val / 64]! = i6 := by
          rw [i6_post, List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem hw]
          simp [i5_post]
        show (UScalar.bv i7).getLsbD j = _
        rw [e7, hmask, andn_mask_getLsbD _ _ _ hk hj, e6]
      have ha : a.val = (b.words.val).set (i.val / 64) i7 := by
        rw [a_post, Array.set_val_eq, i5_post]
      refine ⟨?_, ?_, ?_⟩
      · simp [hR.len]
      · intro j hj
        rw [ha, bitOf_set _ i7 i.val hw false hx j, List.getElem_set]
        by_cases hji : j = i.val
        · subst hji; simp
        · have hj' : j < m.length := by simpa using hj
          simp [hji, Ne.symm hji, hR.bits j hj']
      · rw [i8_post, hcount, hR.free]
    · have hres : Frames.release m i.val = none := by
        simp [Frames.release, ← hu, hU]
      simp [hU, hres]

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
    ∃ r < 64, x.getLsbD r = false ∧ ∀ j < r, x.getLsbD j = true := by
  have h : ∃ j, x.getLsbD j = false := ⟨64, by simp⟩
  refine ⟨Nat.find h, ?_, Nat.find_spec h, fun j hj => ?_⟩
  · by_contra hc
    apply hx
    apply BitVec.eq_of_getLsbD_eq
    intro i hi
    rw [BitVec.getLsbD_allOnes]
    have := Nat.find_min h (show i < Nat.find h by omega)
    simp [hi] at this ⊢
    exact this
  · have := Nat.find_min h hj
    simpa using this

/-- `!x & (x + 1)` keeps only the lowest clear bit `r` of `x`: the bits below
`r` are set, so adding one clears them and sets bit `r`, leaving the bits
above `r` as they were. -/
theorem lowest_clear_mask (x : BitVec 64) (r : Nat) (hr : r < 64)
    (h0 : x.getLsbD r = false) (h1 : ∀ j < r, x.getLsbD j = true) :
    ~~~x &&& (x + 1#64) = BitVec.twoPow 64 r := by
  -- `x = 2^(r+1) * q + (2^r - 1)`, so `x + 1 = 2^(r+1) * q + 2^r`.
  have hmod : x.toNat % 2 ^ (r + 1) = 2 ^ r - 1 := by
    apply Nat.eq_of_testBit_eq
    intro j
    rw [Nat.testBit_mod_two_pow, Nat.testBit_two_pow_sub_one]
    by_cases hj : j < r
    · have := h1 j hj
      simp only [BitVec.getLsbD] at this
      simp [hj, Nat.lt_succ_of_lt hj, this]
    · by_cases hjr : j = r
      · subst hjr
        simp only [BitVec.getLsbD] at h0
        simp [h0]
      · have : ¬ j < r + 1 := by omega
        simp [this, hj]
  have hpos : 1 ≤ 2 ^ r := Nat.one_le_two_pow
  have hq := Nat.div_add_mod x.toNat (2 ^ (r + 1))
  rw [hmod] at hq
  have hlt : x.toNat + 1 < 2 ^ 64 := by
    have hx := x.isLt
    by_contra hc
    have he : x.toNat = 2 ^ 64 - 1 := by omega
    have : x.getLsbD r = true := by
      simp only [BitVec.getLsbD, he, Nat.testBit_two_pow_sub_one]
      simp [hr]
    rw [h0] at this
    exact Bool.false_ne_true this
  have hsum : (x + 1#64).toNat = x.toNat + 1 := by
    rw [BitVec.toNat_add]
    simp only [BitVec.toNat_ofNat]
    rw [Nat.mod_eq_of_lt (by decide : 1 < 2 ^ 64)]
    exact Nat.mod_eq_of_lt hlt
  have hr1 : 2 ^ r - 1 < 2 ^ (r + 1) := by
    have : 2 ^ (r + 1) = 2 * 2 ^ r := by rw [Nat.pow_succ]; ring
    omega
  have hr2 : 2 ^ r < 2 ^ (r + 1) := Nat.pow_lt_pow_right (by decide) (by omega)
  apply BitVec.eq_of_getLsbD_eq
  intro j hj
  rw [BitVec.getLsbD_and, BitVec.getLsbD_not, BitVec.getLsbD_twoPow]
  simp only [BitVec.getLsbD, hsum]
  have ex : x.toNat = 2 ^ (r + 1) * (x.toNat / 2 ^ (r + 1)) + (2 ^ r - 1) := hq.symm
  have ex1 : x.toNat + 1 = 2 ^ (r + 1) * (x.toNat / 2 ^ (r + 1)) + 2 ^ r := by omega
  rw [ex1, Nat.testBit_two_pow_mul_add _ hr2]
  conv => lhs; arg 1; arg 2; rw [ex, Nat.testBit_two_pow_mul_add _ hr1]
  rw [Nat.testBit_two_pow_sub_one, Nat.testBit_two_pow]
  by_cases hjr : j < r + 1
  · simp only [hjr, ↓reduceIte, hj, decide_true, Bool.true_and, hr]
    by_cases hje : j = r
    · subst hje; simp
    · have : ¬ r = j := fun h => hje h.symm
      simp [this]
  · simp only [hjr, ↓reduceIte, hj, decide_true, Bool.true_and, hr]
    have : ¬ r = j := by omega
    simp [this]

/-- `leading_zeros` (Aeneas's model, `BitVec.leadingZeros`) of the word whose
only set bit is `r` is `63 - r`. -/
theorem leadingZeros_twoPow (r : Nat) (hr : r < 64) :
    Aeneas.Std.BitVec.leadingZeros (BitVec.twoPow 64 r) = 63 - r := by
  unfold Aeneas.Std.BitVec.leadingZeros
  have hval : (BitVec.twoPow 64 r).toNat = 2 ^ r := by
    rw [BitVec.toNat_twoPow]
    exact Nat.mod_eq_of_lt (Nat.pow_lt_pow_right (by decide) hr)
  have hne : BitVec.twoPow 64 r ≠ 0 := by
    intro h
    have := congrArg BitVec.toNat h
    rw [hval] at this
    simp at this
  simp only [hne, ↓reduceIte, hval, Nat.log_pow (by decide : 1 < 2)]
  omega

/-- The values `alloc` computes from a word whose lowest clear bit is `r`
(`i1 = !word`, `i2 = word + 1`, `i3 = i1 & i2`, `i4 = i3.leading_zeros()`):
`i4 = 63 - r`, so `63 - i4 = r`. -/
theorem lowest_clear_index (word i1 i2 i3 : U64) (i4 : U32) (r : Nat) (hr : r < 64)
    (h0 : word.bv.getLsbD r = false) (h1 : ∀ j < r, word.bv.getLsbD j = true)
    (hi1 : i1 = ~~~word) (hi2 : i2.val = word.val + 1) (hi3 : i3.bv = i1.bv &&& i2.bv)
    (hi4 : i4 = core.num.U64.leading_zeros i3) : i4.val = 63 - r := by
  have e1 : i1.bv = ~~~word.bv := by rw [hi1]; rfl
  have e2 : i2.bv = word.bv + 1#64 := by
    apply BitVec.eq_of_toNat_eq
    rw [BitVec.toNat_add, UScalar.bv_toNat, UScalar.bv_toNat, hi2]
    have := i2.hBounds
    have hb : word.val + 1 < 2 ^ 64 := by rw [← hi2]; simpa [UScalarTy.numBits] using this
    simp only [BitVec.toNat_ofNat]
    rw [(by decide : (1 : Nat) % 2 ^ 64 = 1), Nat.mod_eq_of_lt hb]
  have e3 : i3.bv = BitVec.twoPow 64 r := by
    rw [hi3, e1, e2]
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
