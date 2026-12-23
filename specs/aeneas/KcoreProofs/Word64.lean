import Aeneas
open Aeneas Aeneas.Std Result

/-!
# Lemmas about 64-bit words, for the refinement proofs

What the proofs about `u64` bit operations of the translated Rust code need,
proved once, from the bit-vector library of Lean and the `u64` model of Aeneas
(no SAT-based or compiled decision procedure, no added assumption):

- **test, set and clear a bit** (`x & (1 << k) != 0`, `x | (1 << k)`,
  `x & !(1 << k)`): `test_bit`, `set_bit_getLsbD`, `clear_bit_getLsbD`;
- **a bit of an array of words** (`bitOf ws i` is bit `i % 64` of word
  `i / 64`) and what writing one word does to it: `bitOf_set_bit`,
  `bitOf_clear_bit`;
- **`leading_zeros` and `trailing_zeros`**: the library of Aeneas models
  `leading_zeros` (`BitVec.leadingZeros`) and does not model `trailing_zeros`;
  a translation that calls it contains an unproved assumption, which CI
  refuses. `trailingZeros` below is the meaning of `u64::trailing_zeros` (the
  index of the lowest set bit, 64 for zero), written down by hand: it is a
  specification, not a proof about the standard library. `trailingZeros_eq_clz`
  and `trailingZeros_not_eq_clz` prove that `63 - (x & -x).leading_zeros()` and
  `63 - (!x & (x + 1)).leading_zeros()` compute it, and
  `alloc_index_eq_trailing_zeros` applies the second to the values the
  translation of `Bitmap::alloc` computes. A function that needs
  `trailing_zeros` can thus be written with `leading_zeros`, as `alloc` is,
  and keep a proof that the two agree (before, only a host test compared them).

Two tactics shorten the proofs: `word_ext j hj` (two words are equal when
every bit `j < 64` is) and `bit_cases j k` (split on `j = k`, close by `simp_all`).
-/

namespace kcore.word64.proof

/-- Two 64-bit words are equal when every bit `j < 64` is: `word_ext j hj`
leaves the goal `x.getLsbD j = y.getLsbD j` with `hj : j < 64`. -/
macro "word_ext " j:ident hj:ident : tactic =>
  `(tactic| (apply BitVec.eq_of_getLsbD_eq; intro $j:ident $hj:ident))

/-- Split on `j = k` (`bit_cases j k`), then close both branches with `simp_all`. -/
macro "bit_cases " j:term:max k:term:max : tactic =>
  `(tactic| (by_cases h : $j = $k <;> simp_all))

/-- `i % 64` is a bit index. -/
theorem mod64_lt (i : Nat) : i % 64 < 64 := Nat.mod_lt _ (by decide)

/-! ## Masks: test, set and clear a bit -/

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
    word_ext j hj
    simp only [BitVec.getLsbD_and, one_shl_getLsbD k j hk, BitVec.getLsbD_zero]
    bit_cases j k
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

theorem or_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) :
    (x ||| ((1#64) <<< k)).getLsbD j = if j = k then true else x.getLsbD j := by
  simp only [BitVec.getLsbD_or, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h]

theorem andn_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) (hj : j < 64) :
    (x &&& ~~~((1#64) <<< k)).getLsbD j = if j = k then false else x.getLsbD j := by
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_not, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h, hj]

/-- Rust `x | m` with `m = 1 << k`, as the translation computes it (`r.bv = x.bv ||| m.bv`):
bit `k` is set, the other bits are those of `x`. -/
theorem set_bit_getLsbD (x m r : U64) (k : Nat) (hk : k < 64) (hm : m.bv = 1#64 <<< k)
    (hr : r.bv = x.bv ||| m.bv) (j : Nat) :
    r.bv.getLsbD j = if j = k then true else x.bv.getLsbD j := by
  rw [hr, hm, or_mask_getLsbD _ _ _ hk]

/-- Rust `x & n` with `n = !m` and `m = 1 << k`: bit `k` is cleared, the other bits are
those of `x`. -/
theorem clear_bit_getLsbD (x m n r : U64) (k : Nat) (hk : k < 64) (hm : m.bv = 1#64 <<< k)
    (hn : n.bv = ~~~m.bv) (hr : r.bv = x.bv &&& n.bv) (j : Nat) (hj : j < 64) :
    r.bv.getLsbD j = if j = k then false else x.bv.getLsbD j := by
  rw [hr, hn, hm, andn_mask_getLsbD _ _ _ hk hj]

/-! ## The bits of an array of words -/

/-- Bit `i` of an array of words: bit `i % 64` of word `i / 64`. -/
def bitOf (ws : List U64) (i : Nat) : Bool := (ws[i / 64]!).bv.getLsbD (i % 64)

/-- The word that the translated `Array.index_usize` reads at index `j = i / 64` is `ws[i / 64]!`. -/
theorem word_at (ws : List U64) (i : Nat) (hw : i / 64 < ws.length) (j : Usize) (hj : j.val = i / 64)
    (cur : U64) (hcur : cur = ws[j.val]'(by omega)) : ws[i / 64]! = cur := by
  rw [hcur, List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem hw]
  simp [hj]

/-- Writing word `i / 64` changes only the bits of that word. -/
theorem bitOf_set (ws : List U64) (x : U64) (i : Nat) (hw : i / 64 < ws.length) (v : Bool)
    (hx : ∀ j < 64, x.bv.getLsbD j = if j = i % 64 then v else (ws[i / 64]!).bv.getLsbD j)
    (j : Nat) : bitOf (ws.set (i / 64) x) j = if j = i then v else bitOf ws j := by
  unfold bitOf
  by_cases hj : j / 64 = i / 64
  · have hk : j % 64 < 64 := mod64_lt j
    rw [hj, List.getElem!_eq_getElem?_getD, List.getElem?_set_self hw, Option.getD_some, hx _ hk]
    by_cases hji : j = i
    · subst hji; simp
    · have : j % 64 ≠ i % 64 := by omega
      simp [hji, this]
  · have hji : j ≠ i := by intro h; apply hj; rw [h]
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_ne (Ne.symm hj), ← List.getElem!_eq_getElem?_getD]
    simp [hji]

/-- Bit `i` set: write `cur | (1 << (i % 64))` in word `i / 64`, where `cur` is that word. -/
theorem bitOf_set_bit (ws : List U64) (i : Nat) (hw : i / 64 < ws.length) (cur m new : U64)
    (hcur : ws[i / 64]! = cur) (hm : m.bv = 1#64 <<< (i % 64)) (hnew : new.bv = cur.bv ||| m.bv)
    (j : Nat) : bitOf (ws.set (i / 64) new) j = if j = i then true else bitOf ws j :=
  bitOf_set ws new i hw true (fun _ _ => by
    rw [set_bit_getLsbD cur m new _ (mod64_lt i) hm hnew, hcur]) j

/-- Bit `i` cleared: write `cur & !(1 << (i % 64))` in word `i / 64`, where `cur` is that word. -/
theorem bitOf_clear_bit (ws : List U64) (i : Nat) (hw : i / 64 < ws.length) (cur m n new : U64)
    (hcur : ws[i / 64]! = cur) (hm : m.bv = 1#64 <<< (i % 64)) (hn : n.bv = ~~~m.bv)
    (hnew : new.bv = cur.bv &&& n.bv) (j : Nat) :
    bitOf (ws.set (i / 64) new) j = if j = i then false else bitOf ws j :=
  bitOf_set ws new i hw false (fun _ hj => by
    rw [clear_bit_getLsbD cur m n new _ (mod64_lt i) hm hn hnew _ hj, hcur]) j

/-- Rust `words[i / 64] & (1 << (i % 64)) != 0`, with `cur = words[i / 64]` and `m = 1 << (i % 64)`,
reads bit `i` of the array. -/
theorem test_bitOf (ws : List U64) (i : Nat) (cur m r : U64) (hcur : ws[i / 64]! = cur)
    (hm : m.bv = 1#64 <<< (i % 64)) (hr : r = cur &&& m) : (r != 0#u64) = bitOf ws i := by
  rw [hr, test_bit cur m _ (mod64_lt i) hm, bitOf, hcur]

/-! ## `leading_zeros` and `trailing_zeros` -/

/-- A word other than `u64::MAX` has a lowest clear bit `r`. -/
theorem exists_lowest_clear (x : BitVec 64) (hx : x ≠ BitVec.allOnes 64) :
    ∃ r < 64, x.getLsbD r = false ∧ ∀ j < r, x.getLsbD j = true := by
  have h : ∃ j, x.getLsbD j = false := ⟨64, by simp⟩
  refine ⟨Nat.find h, ?_, Nat.find_spec h, fun j hj => ?_⟩
  · by_contra hc
    apply hx
    word_ext i hi
    rw [BitVec.getLsbD_allOnes]
    have := Nat.find_min h (show i < Nat.find h by omega)
    simp [hi] at this ⊢
    exact this
  · have := Nat.find_min h hj
    simpa using this

/-- A non-zero word has a lowest set bit `r`. -/
theorem exists_lowest_set (x : BitVec 64) (hx : x ≠ 0#64) :
    ∃ r < 64, x.getLsbD r = true ∧ ∀ j < r, x.getLsbD j = false := by
  have hn : ~~~x ≠ BitVec.allOnes 64 := by
    intro h
    apply hx
    have := congrArg (fun v => ~~~v) h
    simpa using this
  obtain ⟨r, hr, h0, h1⟩ := exists_lowest_clear (~~~x) hn
  refine ⟨r, hr, ?_, fun j hj => ?_⟩
  · simpa [hr] using h0
  · simpa [show j < 64 by omega] using h1 j hj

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
  word_ext j hj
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

/-- `y & -y` keeps only the lowest set bit `r` of `y` (the same statement as
`lowest_clear_mask`, for `y = !x`). -/
theorem lowest_set_mask (y : BitVec 64) (r : Nat) (hr : r < 64)
    (h0 : y.getLsbD r = true) (h1 : ∀ j < r, y.getLsbD j = false) :
    y &&& -y = BitVec.twoPow 64 r := by
  have := lowest_clear_mask (~~~y) r hr (by simp only [BitVec.getLsbD_not, hr, h0]; rfl)
    (fun j hj => by simp only [BitVec.getLsbD_not, show j < 64 by omega, h1 j hj]; rfl)
  rwa [BitVec.not_not, ← BitVec.neg_eq_not_add] at this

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

/-- `u64::trailing_zeros` as a function of the bits: the index of the lowest set bit,
64 for the zero word. -/
def trailingZeros (x : BitVec 64) : Nat := (List.range 64).findIdx (fun j => x.getLsbD j)

/-- The index of the lowest set bit is `trailingZeros`. -/
theorem trailingZeros_eq (x : BitVec 64) (r : Nat) (hr : r < 64) (h0 : x.getLsbD r = true)
    (h1 : ∀ j < r, x.getLsbD j = false) : trailingZeros x = r := by
  unfold trailingZeros
  rw [List.findIdx_eq (by simpa using hr)]
  exact ⟨by simpa using h0, fun j hj => by simpa using h1 j hj⟩

/-- `trailing_zeros` of zero is 64. -/
theorem trailingZeros_zero : trailingZeros 0#64 = 64 := by
  unfold trailingZeros
  rw [List.findIdx_eq_length.mpr (by simp)]
  simp

/-- For a non-zero word, `trailing_zeros` is `63 - (x & -x).leading_zeros()`: the lowest
set bit of `x` is isolated by `x & -x` and `leading_zeros` locates it from the top. -/
theorem trailingZeros_eq_clz (x : BitVec 64) (hx : x ≠ 0#64) :
    trailingZeros x = 63 - Aeneas.Std.BitVec.leadingZeros (x &&& -x) := by
  obtain ⟨r, hr, h0, h1⟩ := exists_lowest_set x hx
  rw [trailingZeros_eq x r hr h0 h1, lowest_set_mask x r hr h0 h1, leadingZeros_twoPow r hr]
  omega

/-- The form used by `Bitmap::alloc`: for a word other than `u64::MAX`, the lowest clear bit,
`(!x).trailing_zeros()`, is `63 - (!x & (x + 1)).leading_zeros()`. -/
theorem trailingZeros_not_eq_clz (x : BitVec 64) (hx : x ≠ BitVec.allOnes 64) :
    trailingZeros (~~~x) = 63 - Aeneas.Std.BitVec.leadingZeros (~~~x &&& (x + 1#64)) := by
  have hn : ~~~x ≠ 0#64 := by
    intro h
    apply hx
    have := congrArg (fun v => ~~~v) h
    simpa using this
  rw [trailingZeros_eq_clz _ hn, BitVec.neg_eq_not_add, BitVec.not_not]

/-- `core.num.U64.leading_zeros` (a `u32`) has the value of `BitVec.leadingZeros`. -/
theorem leading_zeros_val (x : U64) :
    (core.num.U64.leading_zeros x).val = Aeneas.Std.BitVec.leadingZeros x.bv := by
  have h : Aeneas.Std.BitVec.leadingZeros x.bv ≤ 64 := by
    unfold Aeneas.Std.BitVec.leadingZeros
    split <;> omega
  show (BitVec.ofNat 32 _).toNat = _
  rw [BitVec.toNat_ofNat]
  exact Nat.mod_eq_of_lt (by omega)

/-- The mask `alloc` computes from a word (`i1 = !word`, `i2 = word + 1`, `i3 = i1 & i2`), as
bit-vectors. `word + 1` is not wrapped: the translation checks that it does not overflow. -/
theorem clear_mask_bv (word i1 i2 i3 : U64) (hi1 : i1 = ~~~word) (hi2 : i2.val = word.val + 1)
    (hi3 : i3.bv = i1.bv &&& i2.bv) : i3.bv = ~~~word.bv &&& (word.bv + 1#64) := by
  have e1 : i1.bv = ~~~word.bv := by rw [hi1]; rfl
  have e2 : i2.bv = word.bv + 1#64 := by
    apply BitVec.eq_of_toNat_eq
    rw [BitVec.toNat_add, UScalar.bv_toNat, UScalar.bv_toNat, hi2]
    have := i2.hBounds
    have hb : word.val + 1 < 2 ^ 64 := by rw [← hi2]; simpa [UScalarTy.numBits] using this
    simp only [BitVec.toNat_ofNat]
    rw [(by decide : (1 : Nat) % 2 ^ 64 = 1), Nat.mod_eq_of_lt hb]
  rw [hi3, e1, e2]

/-- `alloc` computes `63 - (!word & (word + 1)).leading_zeros()` where the code used to have
`(!word).trailing_zeros()`: for a word other than `u64::MAX`, they are equal. (`i4` is the
value of the `leading_zeros` call on the translated mask `i3`.) -/
theorem alloc_index_eq_trailing_zeros (word i1 i2 i3 : U64) (i4 : U32)
    (hne : word.bv ≠ BitVec.allOnes 64) (hi1 : i1 = ~~~word) (hi2 : i2.val = word.val + 1)
    (hi3 : i3.bv = i1.bv &&& i2.bv) (hi4 : i4 = core.num.U64.leading_zeros i3) :
    63 - i4.val = trailingZeros (~~~word.bv) := by
  rw [trailingZeros_not_eq_clz _ hne, hi4, leading_zeros_val, clear_mask_bv word i1 i2 i3 hi1 hi2 hi3]

end kcore.word64.proof
