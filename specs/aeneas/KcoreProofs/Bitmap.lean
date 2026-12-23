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
facts are in `KcoreProofs/Word64.lean`; the generic statements and the shape
of a simulation step (`Sim`, `Refines`, `Observes`, `Initial`) are in
`KcoreProofs/Refinement.lean`. What is specific to the bitmap is here: `R`,
`word_lt`, `free_write` (the counter after one frame changes) and
`R_write_bit` (what writing one bit does to `R`), each used by at least two
proofs. `implements_frames`, at the end, restates the six statements in the
generic forms.

Not covered: `alloc_from`, `alloc_contiguous`, `scan_free` and the
`Default` impl (not translated); the kernel's lock around the bitmap and any
concurrent access (a lost update breaks the `free` part of `R`); the
compiler.
-/

namespace kcore.bitmap.proof
open RunuxSpec kcore.refinement
open kcore.word64.proof (word_at test_bit_spec set_bit_spec clear_bit_spec)

/-! ## Word lemmas of lot R1

Kept with their statements and proofs (and so their lines in `AXIOMS.txt`). The
proofs below use the lemmas of `KcoreProofs/Word64.lean` instead
(`test_bit_spec`, `set_bit_spec`, `clear_bit_spec`), which are shorter because
they rest on `BitVec.and_twoPow` and `BitVec.getLsbD_twoPow` of Lean's library. -/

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

theorem or_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) :
    (x ||| ((1#64) <<< k)).getLsbD j = if j = k then true else x.getLsbD j := by
  simp only [BitVec.getLsbD_or, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h]

theorem andn_mask_getLsbD (x : BitVec 64) (k j : Nat) (hk : k < 64) (hj : j < 64) :
    (x &&& ~~~((1#64) <<< k)).getLsbD j = if j = k then false else x.getLsbD j := by
  simp only [BitVec.getLsbD_and, BitVec.getLsbD_not, one_shl_getLsbD k j hk]
  by_cases h : j = k <;> simp [h, hj]

/-- Bit `i` of the bitmap: bit `i % 64` of word `i / 64` (the same definition as
`kcore.word64.proof.bitOf`, kept here so that `R` is stated as in lot R1). -/
def bitOf (ws : List U64) (i : Nat) : Bool := (ws[i / 64]!).bv.getLsbD (i % 64)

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

Specific to the bitmap, and shared: each lemma below serves at least two of the
proofs that follow. -/

/-- A frame of the model is a bit of a word of the array. -/
theorem word_lt {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m) {i : Nat}
    (hi : i < m.length) : i / 64 < b.words.val.length := by
  have := hR.len
  simp
  omega

/-- The counter when frame `i` goes from `!v` to `v` (`v = true`: `reserve` takes one free
frame; `v = false`: `release` gives one back). The new count is at most `Usize.max`. -/
theorem free_write {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map}
    (hW : W.val * 64 ≤ Usize.max) (hR : R b m) {i : Nat} (hlt : i < m.length) {v : Bool}
    (hmi : Frames.isUsed m i = !v) :
    Frames.freeCount (m.set i v) + v.toNat = b.free.val + (!v).toNat ∧
      Frames.freeCount (m.set i v) ≤ Usize.max := by
  rw [isUsed_of_lt m i hlt] at hmi
  have hle : Frames.freeCount (m.set i v) ≤ m.length := by
    simpa [Frames.freeCount] using List.count_le_length (a := false) (l := m.set i v)
  refine ⟨?_, by have := hR.len; omega⟩
  simp only [hR.free, Frames.freeCount, List.count_set hlt, hmi]
  cases v
  · simp
  · have := List.count_pos_iff.mpr (by simpa [hmi] using List.getElem_mem hlt)
    simp; omega

/-- `R` after a write of bit `i` to `v` (`reserve`: `v = true`, `release`: `v = false`). The
translated code reads `cur = words[w]` with `w = i / 64`, computes `new`, whose bits are those
of `cur` except bit `i % 64`, which is `v` (`hnew`, from `set_bit_spec` or `clear_bit_spec`),
writes it back, and sets the counter to `f`. -/
theorem R_write_bit {W : Usize} {b : kcore.bitmap.Bitmap W} {m : Frames.Map} (hR : R b m)
    {i : Usize} (hlt : i.val < m.length) {v : Bool} {w : Usize} {cur new : U64}
    {a : Array U64 W} {f : Usize} (hw : w.val = i.val / 64)
    (hcur : cur = b.words.val[w.val]'(by have := word_lt hR hlt; omega))
    (hnew : ∀ j < 64, new.bv.getLsbD j = if j = i.val % 64 then v else cur.bv.getLsbD j)
    (ha : a = b.words.set w new) (hf : f.val = Frames.freeCount (m.set i.val v)) :
    R { words := a, free := f } (m.set i.val v) where
  len := by simp [hR.len]
  bits := fun j hj => by
    have hx := word_at _ _ (word_lt hR hlt) w hw cur hcur
    rw [List.getElem_set, ha, Array.set_val_eq, hw,
      bitOf_set _ new _ (word_lt hR hlt) v (by rw [hx]; exact hnew) j]
    by_cases hji : j = i.val
    · subst hji; simp
    · simp [hji, Ne.symm hji, hR.bits j (by simpa using hj)]
  free := hf

/-- `Bitmap::is_used` is `Frames.isUsed`, for every `i` (also `i ≥ BITS`, where
both say "in use"). The state does not change. -/
theorem is_used_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.is_used b i ⦃ r => r = Frames.isUsed m i.val ⦄ := by
  unfold kcore.bitmap.Bitmap.is_used kcore.bitmap.Bitmap.BITS
  step*
  · rw [isUsed_of_ge m i.val (by have := hR.len; scalar_tac)]
  · have hlt : i.val < m.length := by have := hR.len; scalar_tac
    rw [isUsed_of_lt m i.val hlt, hR.bits i.val hlt, test_bit_spec i4_post i5_post1 i6_post1, bitOf,
      word_at _ _ (word_lt hR hlt) i2 i2_post i3 i3_post]

/-- `Bitmap::reserve` is `Frames.reserve`: `true` and `R` with the new map when
the model reserves the frame; `false` and the same bitmap when it refuses. -/
theorem reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  as_sim (Sim R (fun u _ => u = true) (· = false) b (accepts (Frames.reserve m i.val)))
  unfold kcore.bitmap.Bitmap.reserve
  step with is_used_refines hW b m hR i as ⟨u, hu⟩
  split
  · exact (WP.spec_ok _).mpr (sim_refuse (by simp_all [accepts, Frames.reserve]) rfl)
  · have hfree : Frames.isUsed m i.val = false := by simp_all
    have hlt : i.val < m.length := by
      by_contra h; rw [isUsed_of_ge m _ (by omega)] at hfree; simp at hfree
    have hc := free_write hW hR hlt (v := true) hfree
    have hw := word_lt hR hlt
    simp at hc
    step*
    exact sim_accept (v := ()) (by simp [accepts, Frames.reserve, hfree]) rfl
      (R_write_bit hR hlt i3_post i4_post (set_bit_spec i1_post i2_post1 i5_post1) a_post (by omega))

/-- `Bitmap::release` is `Frames.release`, with the same two outcomes as
`reserve_refines`. -/
theorem release_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.release b i ⦃ r =>
      match Frames.release m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ := by
  as_sim (Sim R (fun u _ => u = true) (· = false) b (accepts (Frames.release m i.val)))
  unfold kcore.bitmap.Bitmap.release kcore.bitmap.Bitmap.BITS
  step as ⟨n, hn⟩
  split
  · have hge : ¬ i.val < m.length := by have := hR.len; scalar_tac
    exact (WP.spec_ok _).mpr (sim_refuse (by simp [accepts, Frames.release, hge]) rfl)
  · have hlt : i.val < m.length := by have := hR.len; scalar_tac
    step with is_used_refines hW b m hR i as ⟨u, hu⟩
    split
    · have hused : Frames.isUsed m i.val = true := by simp_all
      have hc := free_write hW hR hlt (v := false) hused
      have hw := word_lt hR hlt
      simp at hc
      step*
      exact sim_accept (v := ()) (by simp [accepts, Frames.release, hlt, hused]) rfl
        (R_write_bit hR hlt i5_post i6_post (clear_bit_spec i2_post i3_post1 i4_post i7_post1)
          a_post (by omega))
    · exact (WP.spec_ok _).mpr (sim_refuse (by simp_all [accepts, Frames.release]) rfl)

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
the model's `Frames.lowest` (`model_alloc_some`). The three bit-vector lemmas
just below keep their lot R1 names; each is the lemma of `Word64.lean`, which
the proofs use directly. -/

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
    exact kcore.word64.proof.lowest_clear_mask word.bv r hr h0 h1
  rw [hi4]
  simp only [core.num.U64.leading_zeros, e3, kcore.word64.proof.leadingZeros_twoPow r hr]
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
  as_sim (Sim R (fun u i => ∃ x : Usize, u = some x ∧ x.val = i) (· = none) b (Frames.alloc m))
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
        obtain ⟨r, hr, h0, h1⟩ := kcore.word64.proof.exists_lowest_clear word.bv hne'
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
        exact sim_accept (model_alloc_some m i7.val hlt7 hfree hbelow) ⟨i7, rfl, rfl⟩ hpost.2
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
      exact (WP.spec_ok _).mpr (sim_refuse (model_alloc_none m hall) rfl)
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

/-! ## The six statements in the generic forms

The `*_refines` statements above are written out with a `match` (they are those
of lot R1). The theorem below states the same six facts with the generic
statements of `KcoreProofs/Refinement.lean`: `Bitmap<W>`, related by `R`, refines
the interface of `Frames`. -/

/-- With `R`, `Bitmap<W>` refines the interface of `Frames`: `new` (`Initial`), `is_used` and
`free_count` (`Observes`), `reserve` and `release` (`Refines`, the model step returns no value)
and `alloc` (`Refines`, the model step returns the frame, related to the `Option<usize>` of
Rust by `Some(i)`). -/
theorem implements_frames {W : Usize} (hW : W.val * 64 ≤ Usize.max) :
    Initial (@R W) (kcore.bitmap.Bitmap.new W) (Frames.init (64 * W.val)) ∧
    (∀ i : Usize,
      Observes (@R W) (· = ·) (kcore.bitmap.Bitmap.is_used · i) (Frames.isUsed · i.val)) ∧
    Observes (@R W) (fun u n => u.val = n) kcore.bitmap.Bitmap.free_count Frames.freeCount ∧
    (∀ i : Usize, Refines (@R W) (fun u _ => u = true) (· = false)
      (kcore.bitmap.Bitmap.reserve · i) (fun m => accepts (Frames.reserve m i.val))) ∧
    (∀ i : Usize, Refines (@R W) (fun u _ => u = true) (· = false)
      (kcore.bitmap.Bitmap.release · i) (fun m => accepts (Frames.release m i.val))) ∧
    Refines (@R W) (fun u i => ∃ x : Usize, u = some x ∧ x.val = i) (· = none)
      kcore.bitmap.Bitmap.alloc Frames.alloc :=
  ⟨new_refines W, fun i b m hR => is_used_refines hW b m hR i, free_count_refines,
    fun i b m hR => WP.spec_mono (reserve_refines hW b m hR i) (fun _ h => by sim_of_match h),
    fun i b m hR => WP.spec_mono (release_refines hW b m hR i) (fun _ h => by sim_of_match h),
    fun b m hR => WP.spec_mono (alloc_refines hW b m hR) (fun _ h => by sim_of_match h)⟩

/-! ## Certificates of `R` (asked by the N3 count, `KcoreAudit.lean`)

`R` is a relation worth refining against: the map is a function of the bitmap, and two
bitmaps represent two different maps. -/

/-- The map is a function of the bitmap: same length, same flags. -/
theorem R_functional {W : Usize} : Functional (@R W) := by
  intro b m m' h h'
  apply List.ext_getElem (by rw [h.len, h'.len])
  intro i hi hi'
  rw [h.bits i hi, h'.bits i hi']

/-- With one word, `Bitmap::new` (every frame in use) and the word `0` with `free = 64` (every
frame free) represent two different maps. -/
theorem R_distinguishes : Distinguishes (@R 1#usize) := by
  have h := new_refines 1#usize
  unfold kcore.bitmap.Bitmap.new at h
  simp only [WP.spec_ok] at h
  refine ⟨_, ⟨Array.repeat 1#usize 0#u64, 64#usize⟩, _, List.replicate 64 false, h, ?_, ?_⟩
  · refine ⟨by simp, ?_, by simp [Frames.freeCount]⟩
    intro j hj
    have hj' : j < 64 := by simpa using hj
    simp only [List.getElem_replicate, bitOf, Array.repeat_val]
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_replicate]
    have hw : j / 64 < (1#usize).val := by simp; omega
    simp only [hw, ↓reduceIte, Option.getD_some]
    have h0 : (U64.bv 0#u64).getLsbD (j % 64) = (0#u64).val.testBit (j % 64) := rfl
    rw [h0]
    simp
  · simp [Frames.init]

end kcore.bitmap.proof
