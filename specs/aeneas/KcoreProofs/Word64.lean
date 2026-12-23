import Aeneas
open Aeneas Aeneas.Std Result

/-!
# Lemmas about 64-bit words, for the refinement proofs

What the proofs about `u64` bit operations of the translated Rust code need,
proved once, from the bit-vector library of Lean and the `u64` model of Aeneas
(no SAT-based or compiled decision procedure, no added assumption). Nothing
here depends on a particular module of `kcore`.

- **The three bit operations as the translation computes them.** For Rust
  `x & (1 << (n % 64)) != 0`, `x | (1 << (n % 64))` and `x & !(1 << (n % 64))`,
  `step*` leaves one postcondition per line of the translated code; the lemmas
  `test_bit_spec`, `set_bit_spec` and `clear_bit_spec` take those
  postconditions, in that order, and give the bits of the result (by
  `BitVec.and_twoPow` and `BitVec.getLsbD_twoPow` of Lean's library).
- **A bit of an array of words** (`bitOf ws i` is bit `i % 64` of word
  `i / 64`): `word_at` (the word the translated index reads) and `bitOf_set`
  (writing one word changes only the bits of that word).
- **Lowest bits and `leading_zeros`**: `exists_lowest_clear`,
  `lowest_clear_mask` (`!x & (x + 1)` keeps the lowest clear bit) and
  `leadingZeros_twoPow`; the proof of `Bitmap::alloc` uses them.
- **`trailing_zeros`.** The library of Aeneas models `leading_zeros`
  (`BitVec.leadingZeros`) and not `trailing_zeros`: a translation that calls
  it contains an unproved assumption, which CI refuses, so a Rust function that
  calls it has to be rewritten before it is translated (this file does not
  change that). `trailingZeros` is the meaning of `u64::trailing_zeros` (the
  index of the lowest set bit, 64 for zero), written by hand from the Rust
  documentation; `trailingZeros_eq_ctz` proves that it is `BitVec.ctz` of
  Lean's library, an independent definition. Neither is proved equal to the
  code of Rust's `core`, which is outside the proofs. `trailingZeros_eq_clz`
  and `trailingZeros_not_eq_clz` prove that `63 - (x & -x).leading_zeros()`
  and `63 - (!x & (x + 1)).leading_zeros()` compute it: the second is the
  rewrite of `Bitmap::alloc`, which the host test
  `alloc_matches_trailing_zeros` checks on samples. No refinement theorem
  uses `trailingZeros`, its lemmas, `exists_lowest_set` or `lowest_set_mask`:
  they state, for every word, that the rewrite computes what the old code
  did. `alloc_from` still calls `(!word).trailing_zeros()`; to translate it,
  the Rust code has to be rewritten the same way first.

One tactic, `word_ext j hj` (two words are equal when every bit `j < 64` is),
used by the proofs of this file only so far.
-/

namespace kcore.word64.proof

/-- Two 64-bit words are equal when every bit `j < 64` is: `word_ext j hj`
leaves the goal `x.getLsbD j = y.getLsbD j` with `hj : j < 64`. -/
macro "word_ext " j:ident hj:ident : tactic =>
  `(tactic| (apply BitVec.eq_of_getLsbD_eq; intro $j:ident $hj:ident))

/-- `i % 64` is a bit index. -/
theorem mod64_lt (i : Nat) : i % 64 < 64 := Nat.mod_lt _ (by decide)

/-! ## The bit operations as the translation computes them

For `k = n % 64` and `msk = 1 << k`, `step*` gives `hk : k.val = n % 64` and
`hm : msk.bv = U64.bv 1#u64 <<< k.val`, then one postcondition for the operation. -/

/-- `1 << (n % 64)` is the word whose only set bit is `n % 64`. -/
theorem mask_bv {k : Usize} {msk : U64} {n : Nat} (hk : k.val = n % 64)
    (hm : msk.bv = U64.bv 1#u64 <<< k.val) : msk.bv = BitVec.twoPow 64 (n % 64) := by
  rw [hm, hk, BitVec.twoPow_eq]; rfl

/-- Rust `x & (1 << (n % 64)) != 0` reads bit `n % 64` of `x`. -/
theorem test_bit_spec {k : Usize} {x msk r : U64} {n : Nat} (hk : k.val = n % 64)
    (hm : msk.bv = U64.bv 1#u64 <<< k.val) (hr : r.bv = x.bv &&& msk.bv) :
    (r != 0#u64) = x.bv.getLsbD (n % 64) := by
  rw [mask_bv hk hm, BitVec.and_twoPow] at hr
  cases hb : x.bv.getLsbD (n % 64) <;> simp only [hb, Bool.false_eq_true, ↓reduceIte] at hr
  · simp [UScalar.eq_equiv_bv_eq, hr]
  · have h0 := congrArg BitVec.toNat hr
    rw [BitVec.toNat_twoPow_of_lt (mod64_lt n)] at h0
    have : r ≠ 0#u64 := fun h => by simp [h] at h0
    simpa using this

/-- Rust `x | (1 << (n % 64))`: bit `n % 64` is set, the other bits are those of `x`. -/
theorem set_bit_spec {k : Usize} {x msk r : U64} {n : Nat} (hk : k.val = n % 64)
    (hm : msk.bv = U64.bv 1#u64 <<< k.val) (hr : r.bv = x.bv ||| msk.bv) :
    ∀ j < 64, r.bv.getLsbD j = if j = n % 64 then true else x.bv.getLsbD j := fun j _ => by
  rw [hr, mask_bv hk hm, BitVec.getLsbD_or, BitVec.getLsbD_twoPow]
  by_cases h : j = n % 64 <;> simp [h, mod64_lt, Ne.symm]

/-- Rust `x & !(1 << (n % 64))`: bit `n % 64` is cleared, the other bits are those of `x`. -/
theorem clear_bit_spec {k : Usize} {x msk nm r : U64} {n : Nat} (hk : k.val = n % 64)
    (hm : msk.bv = U64.bv 1#u64 <<< k.val) (hn : nm = ~~~msk) (hr : r.bv = x.bv &&& nm.bv) :
    ∀ j < 64, r.bv.getLsbD j = if j = n % 64 then false else x.bv.getLsbD j := fun j hj => by
  rw [hr, show nm.bv = ~~~msk.bv by rw [hn]; rfl, mask_bv hk hm, BitVec.getLsbD_and,
    BitVec.getLsbD_not, BitVec.getLsbD_twoPow]
  by_cases h : j = n % 64 <;> simp [h, hj, mod64_lt, Ne.symm]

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

/-! ## Lowest bits, `leading_zeros` and `trailing_zeros` -/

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

/-- `trailingZeros` is `BitVec.ctz` of Lean's library (an independent definition, by
`clz` of the reversed word), for every word. -/
theorem trailingZeros_eq_ctz (x : BitVec 64) : trailingZeros x = (BitVec.ctz x).toNat := by
  by_cases hx : x = 0#64
  · subst hx
    have h : BitVec.ctz 0#64 = BitVec.ofNat 64 64 := by
      simpa [BitVec.ctz_eq_reverse_clz] using
        (BitVec.clz_eq_iff_eq_zero (x := (0#64).reverse)).mpr (by simp)
    rw [trailingZeros_zero, h]
    rfl
  · have hlt : (BitVec.ctz x).toNat < 64 := by
      have := (BitVec.ctz_lt_iff_ne_zero (x := x)).mpr hx
      rw [BitVec.lt_def] at this
      simpa using this
    exact trailingZeros_eq x _ hlt (BitVec.getLsbD_true_ctz_of_ne_zero hx)
      (fun j hj => BitVec.getLsbD_false_of_lt_ctz hj)

/-- For a non-zero word, `trailing_zeros` is `63 - (x & -x).leading_zeros()`: the lowest
set bit of `x` is isolated by `x & -x` and `leading_zeros` locates it from the top. -/
theorem trailingZeros_eq_clz (x : BitVec 64) (hx : x ≠ 0#64) :
    trailingZeros x = 63 - Aeneas.Std.BitVec.leadingZeros (x &&& -x) := by
  obtain ⟨r, hr, h0, h1⟩ := exists_lowest_set x hx
  rw [trailingZeros_eq x r hr h0 h1, lowest_set_mask x r hr h0 h1, leadingZeros_twoPow r hr]
  omega

/-- The rewrite of `Bitmap::alloc`: for a word other than `u64::MAX`, the old expression
`(!x).trailing_zeros()` and the new one, `63 - (!x & (x + 1)).leading_zeros()`, are equal
(the host test `alloc_matches_trailing_zeros` compares them on samples). -/
theorem trailingZeros_not_eq_clz (x : BitVec 64) (hx : x ≠ BitVec.allOnes 64) :
    trailingZeros (~~~x) = 63 - Aeneas.Std.BitVec.leadingZeros (~~~x &&& (x + 1#64)) := by
  have hn : ~~~x ≠ 0#64 := by
    intro h
    apply hx
    have := congrArg (fun v => ~~~v) h
    simpa using this
  rw [trailingZeros_eq_clz _ hn, BitVec.neg_eq_not_add, BitVec.not_not]

end kcore.word64.proof
