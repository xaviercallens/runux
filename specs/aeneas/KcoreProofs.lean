import Kcore
open Aeneas Aeneas.Std Result ControlFlow

namespace kcore.udp.proof

/-- Sum of the big-endian 16-bit words of a byte list, an odd last byte padded
with zero (RFC 1071), as a natural number: no wrap-around. -/
def wordSum : List Nat → Nat
  | [] => 0
  | [a] => a * 256
  | a :: b :: t => a * 256 + b + wordSum t

theorem wordSum_le : ∀ l : List Nat, (∀ x ∈ l, x < 256) →
    wordSum l ≤ 65535 * ((l.length + 1) / 2)
  | [], _ => by simp [wordSum]
  | [a], h => by
    have := h a (by simp)
    simp [wordSum]; omega
  | a :: b :: t, h => by
    have ha := h a (by simp)
    have hb := h b (by simp)
    have ih := wordSum_le t (fun x hx => h x (by simp [hx]))
    simp only [wordSum, List.length_cons]
    have : (t.length + 1 + 1 + 1) / 2 = (t.length + 1) / 2 + 1 := by omega
    rw [this]; nlinarith

/-- The bytes of a slice as natural numbers. -/
abbrev nats (s : Slice U8) : List Nat := s.val.map (fun x => x.val)

theorem nats_lt (s : Slice U8) : ∀ x ∈ nats s, x < 256 := by
  intro x hx
  simp only [nats, List.mem_map] at hx
  obtain ⟨y, -, rfl⟩ := hx
  have := y.hBounds
  simpa using this

theorem wordSum_drop_two (l : List Nat) (i : Nat) (h : i + 1 < l.length) :
    wordSum (l.drop i) = l[i] * 256 + l[i + 1] + wordSum (l.drop (i + 2)) := by
  rw [List.drop_eq_getElem_cons (by omega), List.drop_eq_getElem_cons h]
  simp [wordSum]

/-- First loop: adds up the whole 16-bit words. -/
theorem loop0_spec (bytes : Slice U8) (sum : U32) (i : Usize)
    (hlen : bytes.length ≤ 131072) (hi : i.val ≤ bytes.length)
    (hsum : sum.val + wordSum ((nats bytes).drop i.val) = wordSum (nats bytes)) :
    udp.checksum_loop0 bytes sum i ⦃ s j =>
      j.val ≤ bytes.length ∧ bytes.length ≤ j.val + 1 ∧
      s.val + wordSum ((nats bytes).drop j.val) = wordSum (nats bytes) ⦄ := by
  unfold udp.checksum_loop0
  apply loop.spec_decr_nat (fun p => bytes.length - p.2.val)
    (fun p => p.2.val ≤ bytes.length ∧
      p.1.val + wordSum ((nats bytes).drop p.2.val) = wordSum (nats bytes))
  · rintro ⟨s, j⟩ ⟨hj, hs⟩
    have hbound := wordSum_le (nats bytes) (nats_lt bytes)
    simp only [nats, List.length_map] at hbound
    unfold udp.checksum_loop0.body
    step*
    all_goals
      have h3 : i3.val < 256 := by have := i3.hBounds; simpa using this
      have h6 : i6.val < 256 := by have := i6.hBounds; simpa using this
      have hi4 : i4.val = i3.val := by
        rw [i4_post, UScalar.cast_val_eq]; simp; omega
      have hi7 : i7.val = i6.val := by
        rw [i7_post, UScalar.cast_val_eq]; simp; omega
      have hi5 : i5.val = i3.val <<< 8 := by
        rw [i5_post, hi4]; apply Nat.mod_eq_of_lt
        rw [Nat.shiftLeft_eq]; simp [U32.size, U32.numBits]; omega
      have hi8 : i8.val = i3.val * 256 + i6.val := by
        rw [i8_post, UScalar.val_or, hi5, hi7, ← Nat.shiftLeft_add_eq_or_of_lt (by simpa using h6),
          Nat.shiftLeft_eq]
      have hjl : j.val + 1 < bytes.length := by
        have hlt : i1 < bytes.len := ‹_›
        have hlt' : i1.val < (bytes.len).val := hlt
        rw [Slice.len_val] at hlt'; omega
      have hdrop := wordSum_drop_two (nats bytes) j.val (by simpa [nats] using hjl)
      have e3 : (nats bytes)[j.val]'(by simp only [nats, List.length_map]; simp only [Slice.length] at hjl; omega) = i3.val := by
        simp only [nats, List.getElem_map, i3_post]
      have e6 : (nats bytes)[j.val + 1]'(by simp only [nats, List.length_map]; simp only [Slice.length] at hjl; omega) = i6.val := by
        simp only [nats, List.getElem_map, i6_post, i1_post]
      rw [e3, e6] at hdrop
      simp only at hj hs
      have hb2 : ((↑bytes : List U8).length + 1) / 2 ≤ 65536 := by
        simp [Slice.length] at hlen; omega
      have hws : wordSum (nats bytes) ≤ 65535 * 65536 := by
        simp only [nats] at hbound ⊢
        calc _ ≤ _ := hbound
          _ ≤ 65535 * 65536 := Nat.mul_le_mul_left _ hb2
    · rw [U32.max_eq, hi8]; omega
    · rw [sum1_post, hi8, i9_post]
      refine ⟨by omega, by omega, by omega⟩
  · exact ⟨hi, hsum⟩

/-- Second loop: folds the carries back in (end-around carry). -/
theorem loop1_spec (s : U32) :
    udp.checksum_loop1 s ⦃ r =>
      r.val ≤ 65535 ∧ r.val % 65535 = s.val % 65535 ∧ (0 < s.val → 0 < r.val) ⦄ := by
  unfold udp.checksum_loop1
  apply loop.spec_decr_nat (fun x => x.val)
    (fun x => x.val % 65535 = s.val % 65535 ∧ (0 < s.val → 0 < x.val))
  · intro x ⟨hm, hp⟩
    unfold udp.checksum_loop1.body
    step*
    have hx : 65535 < x.val := by
      have h : x > 65535#u32 := ‹_›
      exact h
    have hi : i.val = x.val % 65536 := by
      rw [i_post, UScalar.val_and]
      have : (65535#u32 : U32).val = 2 ^ 16 - 1 := by rfl
      rw [this, Nat.and_two_pow_sub_one_eq_mod]
    have hi1 : i1.val = x.val / 65536 := by
      rw [i1_post, Nat.shiftRight_eq_div_pow]
    rw [sum1_post, hi, hi1]
    refine ⟨by omega, fun _ => by omega, by omega⟩
  · exact ⟨rfl, id⟩

/-- **Main theorem.** For any slice of at most 128 KiB, the Aeneas translation
of `kcore::udp::checksum` succeeds (no arithmetic overflow, no out-of-bounds
index) and returns `0xFFFF - r`, the one's complement of the RFC 1071 sum `r`
of the big-endian 16-bit words: `r ≤ 0xFFFF`, `r ≡ wordSum bytes (mod 0xFFFF)`,
and `r` is non-zero as soon as the word sum is. -/
theorem checksum_spec (bytes : Slice U8) (hlen : bytes.length ≤ 131072) :
    udp.checksum bytes ⦃ c => ∃ r : Nat, r ≤ 65535 ∧
      r % 65535 = wordSum (nats bytes) % 65535 ∧
      (0 < wordSum (nats bytes) → 0 < r) ∧ c.val = 65535 - r ⦄ := by
  unfold udp.checksum
  apply WP.spec_bind (loop0_spec bytes 0#u32 0#usize hlen (by simp) (by simp))
  rintro ⟨s, j⟩ ⟨hj, hj2, hs⟩
  have hbound := wordSum_le (nats bytes) (nats_lt bytes)
  have hb2 : ((nats bytes).length + 1) / 2 ≤ 65536 := by
    simp only [nats, List.length_map]; simp only [Slice.length] at hlen; omega
  have hws : wordSum (nats bytes) ≤ 65535 * 65536 :=
    le_trans hbound (Nat.mul_le_mul_left _ hb2)
  apply WP.spec_bind (Pₘ := fun t => t.val = wordSum (nats bytes))
  · split
    · rename_i hlt
      have hjl : j.val < bytes.length := by
        have hlt' : j.val < (bytes.len).val := hlt
        rwa [Slice.len_val] at hlt'
      have hjn : j.val < (nats bytes).length := by
        simp only [nats, List.length_map]; simp only [Slice.length] at hjl; exact hjl
      have hdrop : (nats bytes).drop j.val = [(nats bytes)[j.val]] := by
        rw [List.drop_eq_getElem_cons hjn, List.drop_eq_nil_of_le]
        simp only [nats, List.length_map]; simp only [Slice.length] at hj2; omega
      rw [hdrop] at hs
      simp only [wordSum] at hs
      step*
      have h2 : i2.val < 256 := by have := i2.hBounds; simpa using this
      have hi3 : i3.val = i2.val := by
        rw [i3_post, UScalar.cast_val_eq]; simp; omega
      have hsz : i2.val <<< 8 < U32.size := by
        rw [Nat.shiftLeft_eq]; simp [U32.size, U32.numBits]; omega
      have hi4 : i4.val = i2.val * 256 := by
        rw [i4_post, hi3, Nat.mod_eq_of_lt hsz, Nat.shiftLeft_eq]
      have e2 : (nats bytes)[j.val] = i2.val := by
        simp only [nats, List.getElem_map, i2_post]
      rw [e2] at hs
      rw [t_post, hi4]; omega
    · rename_i hge
      have hjl : bytes.length ≤ j.val := by
        have hge' : ¬ j.val < (bytes.len).val := hge
        rw [Slice.len_val] at hge'; omega
      have hdrop : (nats bytes).drop j.val = [] := by
        apply List.drop_eq_nil_of_le
        simp only [nats, List.length_map]; simp only [Slice.length] at hjl; exact hjl
      rw [hdrop] at hs
      simp only [wordSum, Nat.add_zero] at hs
      simpa using hs
  · intro t ht
    apply WP.spec_bind (loop1_spec t)
    rintro r ⟨hr, hrm, hrp⟩
    apply WP.spec_bind (Pₘ := fun y => y = UScalar.cast UScalarTy.U16 r)
      (by rw [show (lift (UScalar.cast UScalarTy.U16 r) : Result U16) = ok _ from rfl, WP.spec_ok])
    intro y hy
    subst hy
    rw [WP.spec_ok]
    refine ⟨r.val, hr, by rw [hrm, ht], by rw [← ht]; exact hrp, ?_⟩
    have hc : (UScalar.cast UScalarTy.U16 r).val = r.val := by
      rw [UScalar.cast_val_eq]; simp; omega
    have hnot : ∀ x : U16, (~~~x).val = 65535 - x.val := by
      intro x
      simp only [UScalar.val, UScalar.bv_not, BitVec.toNat_not]
      simp
    rw [hnot, hc]

end kcore.udp.proof

#print axioms kcore.udp.proof.checksum_spec

