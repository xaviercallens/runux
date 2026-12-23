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

The hypothesis `W * 64 ≤ Usize.max` says that `Bitmap::<W>::BITS` does not
overflow. Rust evaluates `BITS` at compile time, so it holds for every
instantiation that compiles (the kernel uses `W = 4096`); the translation
computes it at run time, as a `Result`, hence the hypothesis.

Not covered: `alloc`, `alloc_from`, `alloc_contiguous`, `scan_free` and the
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

end kcore.bitmap.proof
