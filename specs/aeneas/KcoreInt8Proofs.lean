import KcoreInt8
open Aeneas Aeneas.Std Result ControlFlow

namespace kcore.int8.proof

/-- The elements of an `i8` slice as integers. -/
abbrev ints (s : Slice I8) : List Int := s.val.map (fun x => x.val)

/-- `∑ p < k, a[a0 + p] * b[b0 + p]` over the integers (no wrap-around);
out-of-range elements read as 0. -/
def dotZ (a b : List Int) (a0 b0 : Nat) : Nat → Int
  | 0 => 0
  | p + 1 => dotZ a b a0 b0 p + a.getD (a0 + p) 0 * b.getD (b0 + p) 0

theorem i8_bounds (x : I8) : -128 ≤ x.val ∧ x.val ≤ 127 := by
  have := x.hBounds; simp at this; omega

theorem ints_getD_bounds (s : Slice I8) (n : Nat) :
    -128 ≤ (ints s).getD n 0 ∧ (ints s).getD n 0 ≤ 127 := by
  by_cases h : n < s.val.length
  · rw [List.getD_eq_getElem _ _ (by simpa using h)]
    simp only [List.getElem_map]
    exact i8_bounds _
  · rw [List.getD_eq_default _ _ (by simp; omega)]; omega

theorem ints_getD_eq (s : Slice I8) (n : Nat) (h : n < s.val.length) :
    (ints s).getD n 0 = (s.val[n]).val := by
  rw [List.getD_eq_getElem _ _ (by simpa using h)]
  simp

theorem mul_bounds (x y : Int) (hx : -128 ≤ x ∧ x ≤ 127) (hy : -128 ≤ y ∧ y ≤ 127) :
    -16384 ≤ x * y ∧ x * y ≤ 16384 := by
  obtain ⟨hx1, hx2⟩ := hx
  obtain ⟨hy1, hy2⟩ := hy
  constructor <;> nlinarith

theorem dotZ_bounds (a b : Slice I8) (a0 b0 : Nat) :
    ∀ p : Nat, -(16384 * (p : Int)) ≤ dotZ (ints a) (ints b) a0 b0 p ∧
      dotZ (ints a) (ints b) a0 b0 p ≤ 16384 * (p : Int)
  | 0 => by simp [dotZ]
  | p + 1 => by
    have ih := dotZ_bounds a b a0 b0 p
    have hm := mul_bounds _ _ (ints_getD_bounds a (a0 + p)) (ints_getD_bounds b (b0 + p))
    simp only [dotZ]; push_cast; omega

/-- The loop of `dot_i8`. -/
theorem dot_i8_loop_spec (a : Slice I8) (a0 : Usize) (b : Slice I8) (b0 : Usize) (k : Usize)
    (acc : I32) (p : Usize)
    (hk : k.val ≤ 65536) (ha : a0.val + k.val ≤ a.length) (hb : b0.val + k.val ≤ b.length)
    (hp : p.val ≤ k.val) (hacc : acc.val = dotZ (ints a) (ints b) a0.val b0.val p.val) :
    int8.dot_i8_loop a a0 b b0 k acc p ⦃ r =>
      r.val = dotZ (ints a) (ints b) a0.val b0.val k.val ⦄ := by
  unfold int8.dot_i8_loop
  apply loop.spec_decr_nat (fun x => k.val - x.2.val)
    (fun x => x.2.val ≤ k.val ∧ x.1.val = dotZ (ints a) (ints b) a0.val b0.val x.2.val)
  · rintro ⟨s, j⟩ ⟨hj, hs⟩
    simp only at hj hs ⊢
    unfold int8.dot_i8_loop.body
    split
    · rename_i hjk
      have hjk' : j.val < k.val := hjk
      have hbd := dotZ_bounds a b a0.val b0.val j.val
      have hx := ints_getD_eq a (a0.val + j.val) (by simp [Slice.length] at ha; omega)
      have hy := ints_getD_eq b (b0.val + j.val) (by simp [Slice.length] at hb; omega)
      have hm := mul_bounds _ _ (ints_getD_bounds a (a0.val + j.val))
        (ints_getD_bounds b (b0.val + j.val))
      rw [hx, hy] at hm
      step*
      have e2 : i2.val = (a.val[a0.val + j.val]'(by simp [Slice.length] at ha; omega)).val := by
        rw [i2_post, i1_post]; simp [i_post]
      have e5 : i5.val = (b.val[b0.val + j.val]'(by simp [Slice.length] at hb; omega)).val := by
        rw [i5_post, i4_post]; simp [i3_post]
      refine ⟨by omega, ?_, by omega⟩
      rw [acc1_post, p1_post, hs, i6_post, e2, e5, dotZ, hx, hy]
    · rename_i hjk
      have hjk' : ¬ j.val < k.val := hjk
      simp only [WP.spec_ok]
      have : j.val = k.val := by omega
      rw [hs, this]
  · exact ⟨hp, hacc⟩

/-- `dot_i8 a a0 b b0 k` succeeds and returns the exact integer dot product. -/
theorem dot_i8_spec (a : Slice I8) (a0 : Usize) (b : Slice I8) (b0 : Usize) (k : Usize)
    (hk : k.val ≤ 65536) (ha : a0.val + k.val ≤ a.length) (hb : b0.val + k.val ≤ b.length) :
    int8.dot_i8 a a0 b b0 k ⦃ r => r.val = dotZ (ints a) (ints b) a0.val b0.val k.val ⦄ :=
  dot_i8_loop_spec a a0 b b0 k 0#i32 0#usize hk ha hb (by simp) (by simp [dotZ])

theorem MAX_K_spec : int8.MAX_K ⦃ x => x.val = 65536 ⦄ := by
  unfold int8.MAX_K
  have hb : 32 ≤ System.Platform.numBits := by
    rcases System.Platform.numBits_eq with h | h <;> omega
  step*
  rw [x_post, Usize.size, Usize.numBits, UScalarTy.Usize_numBits_eq]
  have : (2:Nat) ^ 32 ≤ 2 ^ System.Platform.numBits := Nat.pow_le_pow_right (by omega) hb
  simp only [Nat.one_shiftLeft]; rw [Nat.mod_eq_of_lt (by omega)]

theorem fits_spec (len rows cols : Usize) :
    int8.fits len rows cols ⦃ r => (r = true ↔ rows.val * cols.val ≤ len.val) ⦄ := by
  unfold int8.fits
  split
  · rename_i h
    have : cols.val = 0 := by simp [h]
    simp [this]
  · rename_i h
    have hc : cols.val ≠ 0 := by intro h'; apply h; scalar_tac
    step*
    rw [decide_eq_true_iff, UScalar.le_equiv, i_post, Nat.le_div_iff_mul_le (by omega)]

/-- The elements of an `i32` slice as integers. -/
abbrev vals (s : Slice I32) : List Int := s.val.map (fun x => x.val)

theorem vals_set (c : Slice I32) (idx : Usize) (v : I32) (x : Nat) :
    (vals (c.set idx v)).getD x 0 =
      if x = idx.val ∧ idx.val < c.length then v.val else (vals c).getD x 0 := by
  simp only [vals, Slice.set_val_eq, List.getD_eq_getElem?_getD, List.getElem?_map,
    List.getElem?_set, Slice.length]
  by_cases h1 : idx.val = x
  · subst h1
    by_cases h2 : idx.val < c.val.length <;> simp [h2]
  · have h3 : ¬ (x = idx.val ∧ idx.val < c.val.length) := fun h => h1 h.1.symm
    simp [h1, h3]

/-- The product entry `(i, j)` of `matmul_i8`. -/
abbrev entry (a b : Slice I8) (k i j : Nat) : Int := dotZ (ints a) (ints b) (i * k) (j * k) k

/-- Inner loop of `matmul_i8`: fills row `i` from column `j`. -/
theorem matmul_inner_spec (a b : Slice I8) (c : Slice I32) (m k n i j : Usize)
    (hk : k.val ≤ 65536) (ha : m.val * k.val ≤ a.length) (hb : n.val * k.val ≤ b.length)
    (hc : m.val * n.val ≤ c.length) (hi : i.val < m.val) (hj : j.val ≤ n.val) :
    int8.matmul_i8_loop0_loop0 a b c k n i j ⦃ c' =>
      c'.length = c.length ∧
      (∀ j', j.val ≤ j' → j' < n.val →
        (vals c').getD (i.val * n.val + j') 0 = entry a b k.val i.val j') ∧
      (∀ x, (x < i.val * n.val + j.val ∨ i.val * n.val + n.val ≤ x) →
        (vals c').getD x 0 = (vals c).getD x 0) ⦄ := by
  unfold int8.matmul_i8_loop0_loop0
  apply loop.spec_decr_nat (fun x => n.val - x.2.val)
    (fun x => j.val ≤ x.2.val ∧ x.2.val ≤ n.val ∧ x.1.length = c.length ∧
      (∀ j', j' < x.2.val → j.val ≤ j' →
        (vals x.1).getD (i.val * n.val + j') 0 = entry a b k.val i.val j') ∧
      (∀ x', (x' < i.val * n.val + j.val ∨ i.val * n.val + x.2.val ≤ x') →
        (vals x.1).getD x' 0 = (vals c).getD x' 0))
  · rintro ⟨c1, jj⟩ ⟨hj0, hj1, hl, hdone, hrest⟩
    simp only at hj0 hj1 hl hdone hrest ⊢
    unfold int8.matmul_i8_loop0_loop0.body
    split
    · rename_i hlt
      have hlt' : jj.val < n.val := hlt
      have hik : (i.val + 1) * k.val ≤ m.val * k.val := Nat.mul_le_mul_right _ (by omega)
      have hjk : (jj.val + 1) * k.val ≤ n.val * k.val := Nat.mul_le_mul_right _ (by omega)
      have hin : i.val * n.val + jj.val < m.val * n.val := by
        have : (i.val + 1) * n.val ≤ m.val * n.val := Nat.mul_le_mul_right _ (by omega)
        nlinarith
      have hal : a.length ≤ Usize.max := by scalar_tac
      have hbl : b.length ≤ Usize.max := by scalar_tac
      have hcl : c.length ≤ Usize.max := by scalar_tac
      have e1 : (i.val + 1) * k.val = i.val * k.val + k.val := Nat.succ_mul _ _
      have e2 : (jj.val + 1) * k.val = jj.val * k.val + k.val := Nat.succ_mul _ _
      step*
      step with dot_i8_spec
      step*
      have hlen : s.length = c.length := by rw [s_post]; simp [Slice.length] at hl ⊢; exact hl
      have hset := fun x => vals_set c1 i5 i3 x
      rw [← s_post] at hset
      have hcl1 : c1.length = c.length := hl
      refine ⟨by omega, by omega, hlen, ?_, ?_, by omega⟩
      · intro j' hj' hjj'
        rw [hset]
        split_ifs with hh
        · have : j' = jj.val := by omega
          subst this
          rw [i3_post, i1_post, i2_post]
        · exact hdone j' (by omega) hjj'
      · intro x hx
        rw [hset]
        split_ifs with hh
        · omega
        · exact hrest x (by omega)
    · rename_i hge
      have hge' : ¬ jj.val < n.val := hge
      simp only [WP.spec_ok]
      have hjn : jj.val = n.val := by omega
      refine ⟨hl, fun j' hj' hj'n => hdone j' (by omega) hj', fun x hx => hrest x (by omega)⟩
  · refine ⟨le_refl _, hj, rfl, fun j' h1 h2 => absurd h1 (by simp only; omega), fun x _ => rfl⟩

/-- Outer loop of `matmul_i8`, from row 0. -/
theorem matmul_outer_spec (a b : Slice I8) (c : Slice I32) (m k n : Usize)
    (hk : k.val ≤ 65536) (ha : m.val * k.val ≤ a.length) (hb : n.val * k.val ≤ b.length)
    (hc : m.val * n.val ≤ c.length) :
    int8.matmul_i8_loop0 a b c m k n 0#usize ⦃ c' =>
      c'.length = c.length ∧
      (∀ i j, i < m.val → j < n.val →
        (vals c').getD (i * n.val + j) 0 = entry a b k.val i j) ∧
      (∀ x, m.val * n.val ≤ x → (vals c').getD x 0 = (vals c).getD x 0) ⦄ := by
  unfold int8.matmul_i8_loop0
  apply loop.spec_decr_nat (fun x => m.val - x.2.val)
    (fun x => x.2.val ≤ m.val ∧ x.1.length = c.length ∧
      (∀ i j, i < x.2.val → j < n.val →
        (vals x.1).getD (i * n.val + j) 0 = entry a b k.val i j) ∧
      (∀ y, x.2.val * n.val ≤ y → (vals x.1).getD y 0 = (vals c).getD y 0))
  · rintro ⟨cc, ii⟩ ⟨hi1, hl, hdone, hrest⟩
    simp only at hi1 hl hdone hrest ⊢
    unfold int8.matmul_i8_loop0.body
    split
    · rename_i hlt
      have hlt' : ii.val < m.val := hlt
      have hl' : m.val * n.val ≤ cc.length := by rw [hl]; exact hc
      step with matmul_inner_spec
      step*
      have hl2 := c1_post
      have hrow := c1_post1
      have hkeep := c1_post2
      have hstep : (ii.val + 1) * n.val = ii.val * n.val + n.val := Nat.succ_mul _ _
      refine ⟨by omega, by rw [hl2, hl], ?_, ?_, by omega⟩
      · intro i j hi hj
        by_cases h : i = ii.val
        · subst h; exact hrow j (Nat.zero_le _) hj
        · have hlt2 : i < ii.val := by omega
          have : (i + 1) * n.val ≤ ii.val * n.val := Nat.mul_le_mul_right _ hlt2
          rw [hkeep _ (Or.inl (by rw [Nat.succ_mul] at this; simp; omega))]
          exact hdone i j hlt2 hj
      · intro y hy
        have hy' : ii.val * n.val + n.val ≤ y := by rw [i1_post, hstep] at hy; exact hy
        rw [hkeep _ (Or.inr hy')]
        exact hrest y (by omega)
    · rename_i hge
      have hge' : ¬ ii.val < m.val := hge
      simp only [WP.spec_ok]
      have him : ii.val = m.val := by omega
      rw [him] at hdone hrest
      exact ⟨hl, hdone, hrest⟩
  · refine ⟨by simp, rfl, fun i j h1 _ => absurd h1 (by simp), fun y _ => rfl⟩

/-- `dotZ` is the plain sum `∑ p < k, a[a0 + p] * b[b0 + p]`. -/
theorem dotZ_eq_sum (a b : List Int) (a0 b0 : Nat) :
    ∀ k, dotZ a b a0 b0 k = ∑ p ∈ Finset.range k, a.getD (a0 + p) 0 * b.getD (b0 + p) 0
  | 0 => by simp [dotZ]
  | k + 1 => by rw [dotZ, dotZ_eq_sum a b a0 b0 k, Finset.sum_range_succ]

/-- **Main theorem (G3, matrix product).** For all slices and dimensions, the
Aeneas translation of `kcore::int8::matmul_i8` terminates without panic (no
arithmetic overflow, no out-of-bounds index). It returns `true` exactly when
`k ≤ MAX_K`, `m * k ≤ a.len()`, `n * k ≤ b.len()` and `m * n ≤ c.len()`; then
`c[i * n + j] = ∑ p < k, a[i * k + p] * b[j * k + p]` (exact integer sum) for
`i < m`, `j < n`, and the elements from `m * n` on are unchanged. When it
returns `false`, `c` is unchanged. -/
theorem matmul_i8_spec (a b : Slice I8) (c : Slice I32) (m k n : Usize) :
    int8.matmul_i8 a b c m k n ⦃ r =>
      (r.1 = true ↔ (k.val ≤ 65536 ∧ m.val * k.val ≤ a.length ∧
        n.val * k.val ≤ b.length ∧ m.val * n.val ≤ c.length)) ∧
      (r.1 = false → r.2 = c) ∧
      r.2.length = c.length ∧
      (r.1 = true →
        (∀ i j, i < m.val → j < n.val →
          (vals r.2).getD (i * n.val + j) 0 =
            ∑ p ∈ Finset.range k.val,
              (ints a).getD (i * k.val + p) 0 * (ints b).getD (j * k.val + p) 0) ∧
        (∀ x, m.val * n.val ≤ x → (vals r.2).getD x 0 = (vals c).getD x 0)) ⦄ := by
  unfold int8.matmul_i8
  step with MAX_K_spec
  split
  · rename_i h
    have h' : 65536 < k.val := by have : i < k := h; scalar_tac
    rw [WP.spec_ok]
    refine ⟨by simp; omega, fun _ => rfl, rfl, by simp⟩
  · rename_i h
    have h' : k.val ≤ 65536 := by have : ¬ i < k := h; scalar_tac
    step with fits_spec
    split
    · rename_i hb1
      have ha : m.val * k.val ≤ a.length := by
        have := b1_post.mp hb1; rwa [Slice.len_val] at this
      step with fits_spec
      split
      · rename_i hb2
        have hb : n.val * k.val ≤ b.length := by
          have := b2_post.mp hb2; rwa [Slice.len_val] at this
        step with fits_spec
        split
        · rename_i hb3
          have hc : m.val * n.val ≤ c.length := by
            have := b3_post.mp hb3; rwa [Slice.len_val] at this
          step with matmul_outer_spec
          have hl := c1_post
          have hent := c1_post1
          have hkeep := c1_post2
          refine ⟨iff_of_true (by simp) ⟨h', ha, hb, hc⟩, by simp, hl, fun _ => ⟨?_, hkeep⟩⟩
          intro i j hi hj
          rw [hent i j hi hj, entry, dotZ_eq_sum]
        · rename_i hb3
          rw [WP.spec_ok]
          have : ¬ m.val * n.val ≤ c.length := by
            intro hh; apply hb3; apply b3_post.mpr; rwa [Slice.len_val]
          refine ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _⟩ => absurd ‹_› this⟩, fun _ => rfl, rfl, by simp⟩
      · rename_i hb2
        rw [WP.spec_ok]
        have : ¬ n.val * k.val ≤ b.length := by
          intro hh; apply hb2; apply b2_post.mpr; rwa [Slice.len_val]
        refine ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _⟩ => absurd ‹_› this⟩, fun _ => rfl, rfl, by simp⟩
    · rename_i hb1
      rw [WP.spec_ok]
      have : ¬ m.val * k.val ≤ a.length := by
        intro hh; apply hb1; apply b1_post.mpr; rwa [Slice.len_val]
      refine ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _⟩ => absurd ‹_› this⟩, fun _ => rfl, rfl, by simp⟩

/-! ## Attention: absence of panic -/

theorem MAX_D_spec : int8.MAX_D ⦃ x => x.val = 4096 ⦄ := by
  unfold int8.MAX_D
  have hb : 32 ≤ System.Platform.numBits := by
    rcases System.Platform.numBits_eq with h | h <;> omega
  step*
  rw [x_post, Usize.size, Usize.numBits, UScalarTy.Usize_numBits_eq]
  have : (2:Nat) ^ 32 ≤ 2 ^ System.Platform.numBits := Nat.pow_le_pow_right (by omega) hb
  simp only [Nat.one_shiftLeft]; rw [Nat.mod_eq_of_lt (by omega)]

theorem MAX_T_spec : int8.MAX_T ⦃ x => x.val = 65536 ⦄ := by
  unfold int8.MAX_T
  have hb : 32 ≤ System.Platform.numBits := by
    rcases System.Platform.numBits_eq with h | h <;> omega
  step*
  rw [x_post, Usize.size, Usize.numBits, UScalarTy.Usize_numBits_eq]
  have : (2:Nat) ^ 32 ≤ 2 ^ System.Platform.numBits := Nat.pow_le_pow_right (by omega) hb
  simp only [Nat.one_shiftLeft]; rw [Nat.mod_eq_of_lt (by omega)]

set_option maxRecDepth 8192 in
theorem EXP_Q16_zero : (int8.EXP_Q16.val[0]'(by simp)).val = 65536 := by
  unfold int8.EXP_Q16; rfl

/-- First loop of `attention_i8`: the scores and their maximum. -/
theorem attn_loop0_spec (q keys : Slice I8) (t d : Usize) (sc : Slice I32) (smax : I32)
    (ht : t.val ≤ 65536) (hd : d.val ≤ 4096) (hq : d.val ≤ q.length)
    (hk : t.val * d.val ≤ keys.length) (hs : t.val ≤ sc.length) (ht1 : 1 ≤ t.val)
    (hm : -(2 ^ 26) ≤ smax.val ∧ smax.val ≤ 2 ^ 26)
    (h0 : (vals sc).getD 0 0 = smax.val) :
    int8.attention_i8_loop0 q keys t d sc smax 1#usize ⦃ r =>
      r.1.length = sc.length ∧ -(2 ^ 26) ≤ r.2.val ∧ r.2.val ≤ 2 ^ 26 ∧
      (∀ u, u < t.val → -(2 ^ 26) ≤ (vals r.1).getD u 0 ∧ (vals r.1).getD u 0 ≤ r.2.val) ∧
      (∃ u, u < t.val ∧ (vals r.1).getD u 0 = r.2.val) ⦄ := by
  unfold int8.attention_i8_loop0
  apply loop.spec_decr_nat (fun x => t.val - x.2.2.val)
    (fun x => 1 ≤ x.2.2.val ∧ x.2.2.val ≤ t.val ∧ x.1.length = sc.length ∧
      -(2 ^ 26) ≤ x.2.1.val ∧ x.2.1.val ≤ 2 ^ 26 ∧
      (∀ u, u < x.2.2.val → -(2 ^ 26) ≤ (vals x.1).getD u 0 ∧ (vals x.1).getD u 0 ≤ x.2.1.val) ∧
      (∃ u, u < x.2.2.val ∧ (vals x.1).getD u 0 = x.2.1.val))
  · rintro ⟨sc1, m1, uu⟩ ⟨hu1, hut, hl, hm1, hm2, hall, hex⟩
    simp only at hu1 hut hl hm1 hm2 hall hex ⊢
    unfold int8.attention_i8_loop0.body
    split
    · rename_i hlt
      have hlt' : uu.val < t.val := hlt
      have e1 : (uu.val + 1) * d.val = uu.val * d.val + d.val := Nat.succ_mul _ _
      have hud : (uu.val + 1) * d.val ≤ t.val * d.val := Nat.mul_le_mul_right _ (by omega)
      have hkl : keys.length ≤ Usize.max := by scalar_tac
      step*
      step with dot_i8_spec
      have hbd := dotZ_bounds q keys 0 i.val d.val
      have hdz : (16384 : Int) * (d.val : Int) ≤ 2 ^ 26 := by
        have : (d.val : Int) ≤ 4096 := by exact_mod_cast hd
        omega
      step*
      have hset := fun x => vals_set sc1 uu s x
      rw [← s1_post] at hset
      have hl1 : s1.length = sc.length := by rw [s1_post]; simp [Slice.length] at hl ⊢; exact hl
      have hus : uu.val < sc1.length := by rw [hl]; omega
      have hsv : (vals s1).getD uu.val 0 = s.val := by rw [hset]; simp [hus]
      have hold : ∀ x, x < uu.val → (vals s1).getD x 0 = (vals sc1).getD x 0 := by
        intro x hx; rw [hset]; simp; omega
      split
      · rename_i hgt
        have hgt' : m1.val < s.val := hgt
        step*
        refine ⟨by omega, by omega, hl1, by omega, by omega, ?_, ⟨uu.val, by omega, hsv⟩, by omega⟩
        intro x hx
        by_cases hxu : x = uu.val
        · subst hxu; rw [hsv]; omega
        · rw [hold x (by omega)]; have := hall x (by omega); omega
      · rename_i hgt
        have hgt' : ¬ m1.val < s.val := hgt
        step*
        obtain ⟨w, hw, hwv⟩ := hex
        refine ⟨by omega, by omega, hl1, by omega, by omega, ?_, ⟨w, by omega, by rw [hold w hw]; exact hwv⟩, by omega⟩
        intro x hx
        by_cases hxu : x = uu.val
        · subst hxu; rw [hsv]; omega
        · rw [hold x (by omega)]; exact hall x (by omega)
    · rename_i hge
      have hge' : ¬ uu.val < t.val := hge
      simp only [WP.spec_ok]
      have : uu.val = t.val := by omega
      rw [this] at hall hex
      exact ⟨hl, hm1, hm2, hall, hex⟩
  · refine ⟨by simp, by simp; omega, rfl, hm.1, hm.2, ?_, ⟨0, by simp, h0⟩⟩
    intro u hu
    have : u = 0 := by simp at hu; omega
    subst this; rw [h0]; exact ⟨hm.1, le_refl _⟩

theorem vals_getD_eq (s : Slice I32) (n : Nat) (h : n < s.val.length) :
    (vals s).getD n 0 = (s.val[n]).val := by
  rw [List.getD_eq_getElem _ _ (by simpa using h)]
  simp

theorem u32_hcast_i64 (w : U32) : (UScalar.hcast .I64 w).val = w.val := by
  rw [UScalar.hcast_val_eq]
  have := w.hBounds
  apply Int.bmod_eq_of_le
  · simp
  · simp at *; omega

/-- Second loop of `attention_i8`: the table weights and their sum, at least
the weight 65536 of the maximum. -/
theorem attn_loop1_spec (t : Usize) (shift : U32) (sc : Slice I32) (smax : I32)
    (ht : t.val ≤ 65536) (hs : t.val ≤ sc.length) (hsh : shift.val < 32)
    (hm : -(2 ^ 26) ≤ smax.val ∧ smax.val ≤ 2 ^ 26)
    (hall : ∀ u, u < t.val → -(2 ^ 26) ≤ (vals sc).getD u 0 ∧ (vals sc).getD u 0 ≤ smax.val)
    (hex : ∃ u, u < t.val ∧ (vals sc).getD u 0 = smax.val) :
    int8.attention_i8_loop1 t shift sc smax 0#i64 0#usize ⦃ r =>
      r.1.length = sc.length ∧ 65536 ≤ r.2.val ∧ r.2.val ≤ 2 ^ 48 ⦄ := by
  obtain ⟨us, hus, husv⟩ := hex
  unfold int8.attention_i8_loop1
  apply loop.spec_decr_nat (fun x => t.val - x.2.2.val)
    (fun x => x.2.2.val ≤ t.val ∧ x.1.length = sc.length ∧
      (∀ u, x.2.2.val ≤ u → (vals x.1).getD u 0 = (vals sc).getD u 0) ∧
      0 ≤ x.2.1.val ∧ x.2.1.val ≤ 2 ^ 32 * (x.2.2.val : Int) ∧
      (us < x.2.2.val → 65536 ≤ x.2.1.val))
  · rintro ⟨sc1, tot, uu⟩ ⟨hut, hl, hsame, ht0, ht1, hmax⟩
    simp only at hut hl hsame ht0 ht1 hmax ⊢
    unfold int8.attention_i8_loop1.body
    split
    · rename_i hlt
      have hlt' : uu.val < t.val := hlt
      have hus1 : uu.val < sc1.length := by rw [hl]; omega
      have hcur := hsame uu.val (le_refl _)
      have hb := hall uu.val hlt'
      step
      have hiv : i.val = (vals sc).getD uu.val 0 := by
        rw [← hcur, vals_getD_eq sc1 uu.val hus1, i_post]
      step*
      have hi1 : 0 ≤ i1.val := by omega
      have hi2 : (i2.val : Int) = i1.val := by
        rw [i2_post, IScalar.hcast_val_eq]
        have : i1.val < 2 ^ 32 := by omega
        simp only [UScalarTy.U32_numBits_eq]
        rw [Int.emod_eq_of_lt hi1 (by omega)]; omega
      split
      · rename_i hg
        have hg' : 255 < gap.val := hg
        step*
        have hw4 : i4.val = w.val := by rw [i4_post]; exact u32_hcast_i64 w
        have hwb : (w.val : Int) < 2 ^ 32 := by have := w.hBounds; simp at this; omega
        have hset := fun x => vals_set sc1 uu i3 x
        rw [← s_post] at hset
        have hlen : s.length = sc.length := by
          rw [s_post]; simp [Slice.length] at hl ⊢; exact hl
        have hgap0 : us = uu.val → gap.val = 0 := by
          intro h; subst h
          have : i1.val = 0 := by rw [i1_post, hiv, husv]; simp
          have : i2.val = 0 := by omega
          rw [gap_post, this, Nat.zero_shiftRight]
        refine ⟨by omega, hlen, ?_, by omega, ?_, ?_, by omega⟩
        · intro u hu
          rw [hset]
          split_ifs with hh
          · omega
          · exact hsame u (by omega)
        · rw [total1_post, hw4]; push_cast; rw [u1_post]; push_cast; nlinarith
        · intro hu
          rw [total1_post, hw4]
          by_cases h : us = uu.val
          · have := hgap0 h
            omega
          · have := hmax (by omega); omega
      · rename_i hg
        have hg' : ¬ 255 < gap.val := hg
        step*
        have hw4 : i4.val = w.val := by rw [i4_post]; exact u32_hcast_i64 w
        have hwb : (w.val : Int) < 2 ^ 32 := by have := w.hBounds; simp at this; omega
        have hset := fun x => vals_set sc1 uu i3 x
        rw [← s_post] at hset
        have hlen : s.length = sc.length := by
          rw [s_post]; simp [Slice.length] at hl ⊢; exact hl
        have hgap0 : us = uu.val → gap.val = 0 := by
          intro h; subst h
          have : i1.val = 0 := by rw [i1_post, hiv, husv]; simp
          have : i2.val = 0 := by omega
          rw [gap_post, this, Nat.zero_shiftRight]
        refine ⟨by omega, hlen, ?_, by omega, ?_, ?_, by omega⟩
        · intro u hu
          rw [hset]
          split_ifs with hh
          · omega
          · exact hsame u (by omega)
        · rw [total1_post, hw4]; push_cast; rw [u1_post]; push_cast; nlinarith
        · intro hu
          rw [total1_post, hw4]
          by_cases h : us = uu.val
          · have := hgap0 h
            have hidx : (UScalar.cast UScalarTy.Usize gap).val = 0 := by
              rw [UScalar.cast_val_eq]; simp [this]
            have : w.val = 65536 := by
              rw [w_post]; simp only [hidx]; exact EXP_Q16_zero
            omega
          · have := hmax (by omega); omega
    · rename_i hge
      have hge' : ¬ uu.val < t.val := hge
      simp only [WP.spec_ok]
      have : uu.val = t.val := by omega
      have : (t.val : Int) ≤ 65536 := by exact_mod_cast ht
      exact ⟨hl, hmax (by omega), by omega⟩
  · refine ⟨by simp, rfl, fun u _ => rfl, by simp, by simp, fun h => absurd h (by simp)⟩

/-- Innermost loop of `attention_i8`: one weighted sum, within `2^38 * t`. -/
theorem attn_loop2_inner_spec (values : Slice I8) (t d : Usize) (sc : Slice I32) (j : Usize)
    (ht : t.val ≤ 65536) (hs : t.val ≤ sc.length) (hv : t.val * d.val ≤ values.length)
    (hj : j.val < d.val) :
    int8.attention_i8_loop2_loop0 values t d sc j 0#i64 0#usize ⦃ r =>
      -(2 ^ 54) ≤ r.val ∧ r.val ≤ 2 ^ 54 ⦄ := by
  unfold int8.attention_i8_loop2_loop0
  apply loop.spec_decr_nat (fun x => t.val - x.2.val)
    (fun x => x.2.val ≤ t.val ∧ -(2 ^ 38 * (x.2.val : Int)) ≤ x.1.val ∧
      x.1.val ≤ 2 ^ 38 * (x.2.val : Int))
  · rintro ⟨num, uu⟩ ⟨hut, hn1, hn2⟩
    simp only at hut hn1 hn2 ⊢
    unfold int8.attention_i8_loop2_loop0.body
    split
    · rename_i hlt
      have hlt' : uu.val < t.val := hlt
      have hud : (uu.val + 1) * d.val ≤ t.val * d.val := Nat.mul_le_mul_right _ (by omega)
      have e1 : (uu.val + 1) * d.val = uu.val * d.val + d.val := Nat.succ_mul _ _
      have hvl : values.length ≤ Usize.max := by scalar_tac
      step; step; step; step; step; step
      have hb1 : i1.val = i.val := by rw [i1_post]; simp
      have hb5 : i5.val = i4.val := by rw [i5_post]; simp
      have ha1 := i.hBounds
      have ha5 := i4.hBounds
      simp at ha1 ha5
      have hp1 : i1.val * i5.val ≤ 2 ^ 38 := by rw [hb1, hb5]; nlinarith
      have hp2 : -(2 ^ 38) ≤ i1.val * i5.val := by rw [hb1, hb5]; nlinarith
      have hu : (uu.val : Int) + 1 ≤ 65536 := by omega
      step*
      refine ⟨by omega, ?_, ?_, by omega⟩
      · rw [num1_post, i6_post, u1_post]; push_cast; nlinarith
      · rw [num1_post, i6_post, u1_post]; push_cast; nlinarith
    · rename_i hge
      have hge' : ¬ uu.val < t.val := hge
      simp only [WP.spec_ok]
      have : uu.val = t.val := by omega
      have : (t.val : Int) ≤ 65536 := by exact_mod_cast ht
      rw [‹uu.val = t.val›] at hn1 hn2
      constructor <;> nlinarith
  · refine ⟨by simp, by simp, by simp⟩

/-- Third loop of `attention_i8`: one division per output element. -/
theorem attn_loop2_spec (values : Slice I8) (t d : Usize) (sc out : Slice I32) (total : I64)
    (ht : t.val ≤ 65536) (hs : t.val ≤ sc.length) (hv : t.val * d.val ≤ values.length)
    (ho : d.val ≤ out.length) (htot : 65536 ≤ total.val) :
    int8.attention_i8_loop2 values t d sc out total 0#usize ⦃ r => r.length = out.length ⦄ := by
  unfold int8.attention_i8_loop2
  apply loop.spec_decr_nat (fun x => d.val - x.2.val)
    (fun x => x.2.val ≤ d.val ∧ x.1.length = out.length)
  · rintro ⟨o1, jj⟩ ⟨hjd, hl⟩
    simp only at hjd hl ⊢
    unfold int8.attention_i8_loop2.body
    split
    · rename_i hlt
      have hlt' : jj.val < d.val := hlt
      step with attn_loop2_inner_spec
      have hjo : jj.val < o1.length := by rw [hl]; omega
      step*
    · simp only [WP.spec_ok]
      exact hl
  · exact ⟨by simp, rfl⟩

/-- **Main theorem (G3, attention; absence of panic only).** For all slices
and parameters, the Aeneas translation of `kcore::int8::attention_i8`
terminates without panic: no arithmetic overflow (`i32` scores and their
differences, `i64` sums of weights and of weighted values), no out-of-bounds
index (slices and the 256-entry table) and no division by zero (the sum of the
weights is at least 65536, the weight of the maximum score). It returns `true`
exactly when the shape conditions hold, and leaves `scratch` and `out`
unchanged when it returns `false`. The values written to `out` are not
specified here. -/
theorem attention_i8_spec (q keys values : Slice I8) (t d : Usize) (shift : U32)
    (scratch out : Slice I32) :
    int8.attention_i8 q keys values t d shift scratch out ⦃ r =>
      (r.1 = true ↔ (1 ≤ t.val ∧ t.val ≤ 65536 ∧ d.val ≤ 4096 ∧ shift.val < 32 ∧
        d.val ≤ q.length ∧ t.val * d.val ≤ keys.length ∧ t.val * d.val ≤ values.length ∧
        t.val ≤ scratch.length ∧ d.val ≤ out.length)) ∧
      (r.1 = false → r.2.1 = scratch ∧ r.2.2 = out) ∧
      r.2.1.length = scratch.length ∧ r.2.2.length = out.length ⦄ := by
  unfold int8.attention_i8
  split
  · rename_i h
    have : t.val = 0 := by simp [h]
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨h1, _⟩ => by omega⟩, fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h0
  have ht0 : t.val ≠ 0 := by intro h; apply h0; scalar_tac
  step with MAX_T_spec
  split
  · rename_i h
    have : 65536 < t.val := by have : i < t := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, h2, _⟩ => by omega⟩, fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h1
  have ht : t.val ≤ 65536 := by have : ¬ i < t := h1; scalar_tac
  step with MAX_D_spec
  split
  · rename_i h
    have : 4096 < d.val := by have : i1 < d := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, h3, _⟩ => by omega⟩, fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h2
  have hd : d.val ≤ 4096 := by have : ¬ i1 < d := h2; scalar_tac
  split
  · rename_i h
    have : 32 ≤ shift.val := by have : 32#u32 ≤ shift := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, h4, _⟩ => by omega⟩, fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h3
  have hsh : shift.val < 32 := by have : ¬ 32#u32 ≤ shift := h3; scalar_tac
  split
  · rename_i h
    have : q.length < d.val := by have : Slice.len q < d := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _, h5, _⟩ => by omega⟩, fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h4
  have hq : d.val ≤ q.length := by have : ¬ Slice.len q < d := h4; scalar_tac
  step with fits_spec
  split
  swap
  · rename_i h
    have : ¬ t.val * d.val ≤ keys.length := by
      intro hh; apply h; apply b_post.mpr; rwa [Slice.len_val]
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _, _, h6, _⟩ => absurd h6 this⟩,
      fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h5
  have hk : t.val * d.val ≤ keys.length := by have := b_post.mp h5; rwa [Slice.len_val] at this
  step with fits_spec
  split
  swap
  · rename_i h
    have : ¬ t.val * d.val ≤ values.length := by
      intro hh; apply h; apply b1_post.mpr; rwa [Slice.len_val]
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _, _, _, h7, _⟩ => absurd h7 this⟩,
      fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h6
  have hv : t.val * d.val ≤ values.length := by
    have := b1_post.mp h6; rwa [Slice.len_val] at this
  split
  · rename_i h
    have : scratch.length < t.val := by have : Slice.len scratch < t := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _, _, _, _, h8, _⟩ => by omega⟩,
      fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h7
  have hs : t.val ≤ scratch.length := by have : ¬ Slice.len scratch < t := h7; scalar_tac
  split
  · rename_i h
    have : out.length < d.val := by have : Slice.len out < d := h; scalar_tac
    rw [WP.spec_ok]
    exact ⟨⟨fun h => by simp at h, fun ⟨_, _, _, _, _, _, _, _, h9⟩ => by omega⟩,
      fun _ => ⟨rfl, rfl⟩, rfl, rfl⟩
  rename_i h8
  have ho : d.val ≤ out.length := by have : ¬ Slice.len out < d := h8; scalar_tac
  have ht1 : 1 ≤ t.val := by omega
  have hk0 : 0 + d.val ≤ keys.length := by
    have : 1 * d.val ≤ t.val * d.val := Nat.mul_le_mul_right _ ht1
    omega
  step with dot_i8_spec
  have hbd := dotZ_bounds q keys 0 0 d.val
  have hdz : (16384 : Int) * (d.val : Int) ≤ 2 ^ 26 := by
    have : (d.val : Int) ≤ 4096 := by exact_mod_cast hd
    omega
  have hsc0 : 0 < scratch.length := by omega
  step
  have hs0 : (vals s).getD 0 0 = smax.val := by
    rw [s_post, vals_set]; simp [hsc0]
  have hsl : s.length = scratch.length := by rw [s_post]; simp [Slice.length]
  step with attn_loop0_spec q keys t d s smax ht hd hq hk (by omega) ht1
    ⟨by omega, by omega⟩ hs0
  step with attn_loop1_spec t shift scratch1 smax1 ht (by omega) hsh
    ⟨scratch1_post1, scratch1_post2⟩ scratch1_post3 ⟨u, u_post, scratch1_post4⟩
  step with attn_loop2_spec values t d scratch2 out total ht (by omega) hv ho (by omega)
  exact ⟨iff_of_true (by simp) ⟨ht1, ht, hd, hsh, hq, hk, hv, hs, ho⟩, by simp,
    by omega, by assumption⟩

/-! ## Softmax table -/

/-- The table as natural numbers. -/
def expNats : List Nat := int8.EXP_Q16.val.map (fun x => x.val)

set_option maxRecDepth 8192 in
theorem expNats_eq : expNats = [65536, 61565, 57835, 54331, 51039, 47947, 45042, 42313, 39750, 37341, 35079, 32954, 30957, 29081, 27319, 25664, 24109, 22649, 21276, 19987, 18776, 17639, 16570, 15566, 14623, 13737, 12905, 12123, 11388, 10698, 10050, 9441, 8869, 8332, 7827, 7353, 6907, 6489, 6096, 5726, 5380, 5054, 4747, 4460, 4190, 3936, 3697, 3473, 3263, 3065, 2879, 2705, 2541, 2387, 2243, 2107, 1979, 1859, 1746, 1641, 1541, 1448, 1360, 1278, 1200, 1128, 1059, 995, 935, 878, 825, 775, 728, 684, 642, 604, 567, 533, 500, 470, 442, 415, 390, 366, 344, 323, 303, 285, 268, 252, 236, 222, 209, 196, 184, 173, 162, 153, 143, 135, 127, 119, 112, 105, 99, 93, 87, 82, 77, 72, 68, 64, 60, 56, 53, 50, 47, 44, 41, 39, 36, 34, 32, 30, 28, 27, 25, 23, 22, 21, 19, 18, 17, 16, 15, 14, 13, 13, 12, 11, 10, 10, 9, 9, 8, 8, 7, 7, 6, 6, 6, 5, 5, 5, 4, 4, 4, 4, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] := by
  unfold expNats int8.EXP_Q16
  simp

theorem expNats_chain : expNats.IsChain (· ≥ ·) := by
  rw [expNats_eq]; decide +kernel

/-- The softmax table is non-increasing: a larger gap to the maximum score
never gets a larger weight. -/
theorem expNats_antitone : expNats.Pairwise (· ≥ ·) :=
  List.isChain_iff_pairwise.mp expNats_chain

end kcore.int8.proof

#print axioms kcore.int8.proof.matmul_i8_spec
#print axioms kcore.int8.proof.attention_i8_spec
#print axioms kcore.int8.proof.expNats_antitone
