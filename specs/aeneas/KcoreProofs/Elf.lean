import KcoreProofs.Common
open Aeneas Aeneas.Std Result ControlFlow kcore.proof

/-!
# N2 proofs for `kcore::elf`

Theorems about the Aeneas translation (`Kcore.lean`) of
`crates/kcore/src/elf.rs`. `f x ⦃ r => P r ⦄` means: the translated `f x`
does not panic (no overflow, no out-of-bounds index) and its result satisfies
`P`. The predicates restate those of `specs/lean4/RunuxSpec/ElfLoader.lean`
on the values of the translated structures.
-/

namespace kcore.elf.proof

/-- `SegmentOk` of `specs/lean4/RunuxSpec/ElfLoader.lean`, for the layout
`[userBase, userTop)`, on the values of a translated segment. -/
def SegmentOk (fileLen userBase userTop : Nat) (s : elf.Segment) : Prop :=
  0 < s.memsz.val ∧
  s.filesz.val ≤ s.memsz.val ∧
  s.offset.val + s.filesz.val ≤ fileLen ∧
  userBase ≤ s.vaddr.val ∧
  s.vaddr.val + s.memsz.val ≤ userTop ∧
  ¬ (s.writable = true ∧ s.exec = true)

/-- `check_segment` accepts a segment exactly when it satisfies `SegmentOk`. -/
@[step]
theorem check_segment_spec (s : elf.Segment) (fileLen userBase userTop : U64) :
    elf.check_segment s fileLen userBase userTop ⦃ r =>
      r = .Ok () ↔ SegmentOk fileLen.val userBase.val userTop.val s ⦄ := by
  unfold elf.check_segment SegmentOk
  step*

def firstPage (s : elf.Segment) : Nat := s.vaddr.val / 4096
/-- One past the last page (`endPage` of `RunuxSpec.ElfLoader`). -/
def endPage (s : elf.Segment) : Nat := (s.vaddr.val + s.memsz.val - 1) / 4096 + 1

/-- Page ranges are disjoint (`Disjoint` of `RunuxSpec.ElfLoader`). -/
def Disjoint (a b : elf.Segment) : Prop := endPage a ≤ firstPage b ∨ endPage b ≤ firstPage a

/-- A segment whose pages can be computed without overflow. -/
def Fits (s : elf.Segment) : Prop := 0 < s.memsz.val ∧ s.vaddr.val + s.memsz.val < 2 ^ 64

theorem fits_of_ok {fl ub ut : Nat} {s : elf.Segment} (h : SegmentOk fl ub ut s)
    (ht : ut < 2 ^ 64) : Fits s := ⟨h.1, by have := h.2.2.2.2.1; omega⟩

@[step]
theorem first_page_spec (s : elf.Segment) :
    elf.Segment.first_page s ⦃ r => r.val = firstPage s ⦄ := by
  unfold elf.Segment.first_page firstPage
  simp only [elf.PAGE]
  step*

@[step]
theorem end_page_spec (s : elf.Segment) (h : Fits s) :
    elf.Segment.end_page s ⦃ r => r.val = endPage s ⦄ := by
  unfold elf.Segment.end_page endPage
  obtain ⟨h0, h1⟩ := h
  simp only [elf.PAGE]
  step*

@[step]
theorem pages_meet_spec (a b : elf.Segment) (ha : Fits a) (hb : Fits b) :
    elf.pages_meet a b ⦃ r => r = true ↔ ¬ Disjoint a b ⦄ := by
  unfold elf.pages_meet Disjoint
  step*

deriving instance Inhabited for kcore.elf.Segment

@[step]
theorem overlaps_spec (img : elf.Image) (s : elf.Segment) (hc : img.count.val ≤ 8)
    (hfit : ∀ j < img.count.val, Fits img.segments.val[j]!) (hs : Fits s) :
    elf.overlaps img s ⦃ r => r = true ↔ ∃ j < img.count.val, ¬ Disjoint s img.segments.val[j]! ⦄ := by
  unfold elf.overlaps elf.overlaps_loop
  apply loop.spec_decr_nat (fun j => img.count.val - j.val)
    (fun j => j.val ≤ img.count.val ∧ ∀ k < j.val, Disjoint s img.segments.val[k]!)
  · rintro j ⟨hj, hd⟩
    unfold elf.overlaps_loop.body
    have hl : (↑img.segments : List elf.Segment).length = 8 := by simp
    have hjc : j < img.count → j.val < img.count.val := fun h => h
    step*
    · rw [s1_post, ← getElem!_of_lt]
      exact hfit _ (hjc ‹_›)
    · have hs1 : s1 = img.segments.val[j.val]! := by rw [s1_post, getElem!_of_lt]
      simp only [true_iff]
      exact ⟨j.val, hjc ‹_›, hs1 ▸ b_post.mp ‹_›⟩
    · have hs1 : s1 = img.segments.val[j.val]! := by rw [s1_post, getElem!_of_lt]
      have hjj : j1.val = j.val + 1 := j1_post
      refine ⟨by have := hjc ‹_›; omega, ?_, by have := hjc ‹_›; omega⟩
      intro k hk
      rcases Nat.lt_or_eq_of_le (Nat.le_of_lt_succ (hjj ▸ hk)) with hk | rfl
      · exact hd k hk
      · rw [← hs1]
        by_contra hcon
        exact absurd (b_post.mpr hcon) ‹_›
  · exact ⟨by simp, fun k hk => by simp at hk⟩

/-- The entry point lies in segment `s`, which is executable (`EntryOk` of
`RunuxSpec.ElfLoader`, for one segment). -/
def EntryIn (entry : Nat) (s : elf.Segment) : Prop :=
  s.exec = true ∧ s.vaddr.val ≤ entry ∧ entry < s.vaddr.val + s.memsz.val

@[step]
theorem entry_ok_spec (img : elf.Image) (entry : U64) (hc : img.count.val ≤ 8) :
    elf.entry_ok img entry ⦃ r =>
      r = true ↔ ∃ j < img.count.val, EntryIn entry.val img.segments.val[j]! ⦄ := by
  unfold elf.entry_ok elf.entry_ok_loop
  apply loop.spec_decr_nat (fun j => img.count.val - j.val)
    (fun j => j.val ≤ img.count.val ∧ ∀ k < j.val, ¬ EntryIn entry.val img.segments.val[k]!)
  · rintro j ⟨hj, hd⟩
    unfold elf.entry_ok_loop.body
    have hl : (↑img.segments : List elf.Segment).length = 8 := by simp
    have hjc : j < img.count → j.val < img.count.val := fun h => h
    step*
    all_goals
      have hjv := hjc ‹_›
      have hs : s = img.segments.val[j.val]! := by rw [s_post, getElem!_of_lt]
    · simp only [true_iff]
      refine ⟨j.val, hjv, ?_⟩
      rw [← hs]
      refine ⟨‹_›, by scalar_tac, by scalar_tac⟩
    all_goals
      refine ⟨by omega, ?_, by omega⟩
      intro k hk
      rcases Nat.lt_or_eq_of_le (Nat.le_of_lt_succ (j1_post ▸ hk)) with hk | rfl
      · exact hd k hk
      · rw [← hs]
        rintro ⟨he, hv, hlt⟩
        scalar_tac
  · exact ⟨by simp, fun k hk => by simp at hk⟩

theorem shift_or_lt (v b m : Nat) (hv : v < 2 ^ (8 * m)) (hb : b < 256) :
    v <<< 8 ||| b < 2 ^ (8 * (m + 1)) := by
  rw [← Nat.shiftLeft_add_eq_or_of_lt (by simpa using hb), Nat.shiftLeft_eq]
  have : 2 ^ (8 * (m + 1)) = 2 ^ (8 * m) * 256 := by rw [Nat.mul_succ, Nat.pow_add]
  omega

@[step]
theorem le_loop_spec (data : Slice U8) (at' : Usize) (v : U64) (k : Usize) (N : Nat)
    (h : at'.val + k.val ≤ data.length) (hk : k.val ≤ N) (hN : N ≤ 8)
    (hv : v.val < 2 ^ (8 * (N - k.val))) :
    elf.le_loop data at' v k ⦃ r => r.val < 2 ^ (8 * N) ⦄ := by
  unfold elf.le_loop
  apply loop.spec_decr_nat (fun q => q.2.val)
    (fun q => at'.val + q.2.val ≤ data.length ∧ q.2.val ≤ N ∧ q.1.val < 2 ^ (8 * (N - q.2.val)))
  · rintro ⟨v, k⟩ ⟨hk1, hk2, hv⟩
    unfold elf.le_loop.body
    simp only at hk1 hk2 hv
    step*
    · have hm : N - k.val + 1 = N - k1.val := by omega
      have hb : i3.val < 256 := by
        rw [i3_post, UScalar.cast_val_eq]
        have := i2.hBounds
        simp at this ⊢
        omega
      have hlt : v.val * 256 < 2 ^ 64 := by
        have : 2 ^ (8 * (N - k.val)) * 256 ≤ 2 ^ 64 := by
          have : 2 ^ (8 * (N - k.val)) * 256 = 2 ^ (8 * (N - k.val + 1)) := by
            rw [show 8 * (N - k.val + 1) = 8 * (N - k.val) + 8 by omega, Nat.pow_add]
          rw [this]
          exact Nat.pow_le_pow_right (by omega) (by omega)
        nlinarith
      have hi : i.val = v.val <<< 8 := by
        rw [i_post, Nat.shiftLeft_eq]
        apply Nat.mod_eq_of_lt
        simpa [U64.size, U64.numBits] using hlt
      refine ⟨by omega, by omega, ?_, by omega⟩
      rw [v1_post, UScalar.val_or, hi, ← hm]
      exact shift_or_lt _ _ _ hv hb
  · exact ⟨h, hk, hv⟩

/-- `le` never panics: it checks the range before reading; a value it
returns has at most `n` bytes. -/
@[step]
theorem le_spec (data : Slice U8) (at' n : Usize) (hn : n.val ≤ 8) :
    elf.le data at' n ⦃ r => ∀ v, r = .Ok v → v.val < 2 ^ (8 * n.val) ⦄ := by
  unfold elf.le
  dsimp only
  split
  · simp
  · step
    split
    · simp
    · apply WP.spec_bind (le_loop_spec data at' 0#u64 n n.val (by scalar_tac) le_rfl hn (by simp))
      intro v hv
      simpa using hv

/-- What `parse` keeps true of the image it builds: at most 8 segments, each
`SegmentOk`, pairwise disjoint pages (`Valid` of `RunuxSpec.ElfLoader`
without the entry condition). -/
def ImageOk (fileLen userBase userTop : Nat) (img : elf.Image) : Prop :=
  img.count.val ≤ 8 ∧
  (∀ j < img.count.val, SegmentOk fileLen userBase userTop img.segments.val[j]!) ∧
  (∀ j k, j < k → k < img.count.val → Disjoint img.segments.val[j]! img.segments.val[k]!)

theorem cast_u64_of_usize (x : Usize) : (UScalar.cast .U64 x).val = x.val := by
  rw [UScalar.cast_val_eq]
  apply Nat.mod_eq_of_lt
  have := x.hBounds
  have : 2 ^ UScalarTy.Usize.numBits ≤ 2 ^ 64 := by
    rcases System.Platform.numBits_eq with h | h <;> simp [h]
  simp at *
  omega

@[step]
theorem add_header_spec (img : elf.Image) (data : Slice U8) (phoff i : Usize) (ub ut : U64)
    (hinv : ImageOk data.length ub.val ut.val img) (hi : i.val < 65536) :
    elf.add_header img data phoff i ub ut ⦃ r =>
      r.2.entry = img.entry ∧ (r.1 = .Ok () → ImageOk data.length ub.val ut.val r.2) ⦄ := by
  unfold elf.add_header
  obtain ⟨hc, hok, hdis⟩ := hinv
  simp only [elf.PHDR_SIZE, elf.PT_LOAD, elf.PF_W, elf.PF_X, elf.MAX_SEGMENTS]
  have hut : ut.val < 2 ^ 64 := by scalar_tac
  have hlen : (UScalar.cast UScalarTy.U64 data.len).val = data.length := by
    rw [cast_u64_of_usize, Slice.len_val]
  step*
  · exact fun _ => ⟨hc, hok, hdis⟩
  · intro j hj
    exact fits_of_ok (hok j hj) hut
  · have hseg := r6_post.mp (by assumption)
    rw [i16_post, hlen] at hseg
    exact fits_of_ok hseg hut
  · intro _
    have hb : ¬ b = true := by assumption
    have hseg := r6_post.mp (by assumption)
    rw [i16_post, hlen] at hseg
    have hcv : img.count.val < 8 := by scalar_tac
    have hcl : img.count.val < (↑img.segments : List elf.Segment).length := by simp; omega
    have hnew : ∀ j < img.count.val,
        Disjoint ⟨v3, v5, v2, v4, i12 != 0#u64, i14 != 0#u64⟩ img.segments.val[j]! := by
      intro j hj
      by_contra hcon
      exact hb (b_post.mpr ⟨j, hj, hcon⟩)
    have hget : ∀ j, a.val[j]! = if img.count.val = j then
        (⟨v3, v5, v2, v4, i12 != 0#u64, i14 != 0#u64⟩ : elf.Segment) else img.segments.val[j]! := by
      intro j
      rw [a_post, Array.set_val_eq, getElem!_set _ _ _ _ hcl]
    refine ⟨by simp only; omega, ?_, ?_⟩
    · intro j hj
      simp only at hj ⊢
      rw [hget]
      by_cases hjc : img.count.val = j
      · rw [ite_t hjc]; exact hseg
      · rw [ite_f hjc]; exact hok j (by omega)
    · intro j k hjk hk
      simp only at hk ⊢
      rw [hget, hget, ite_f (by omega)]
      by_cases hkc : img.count.val = k
      · rw [ite_t hkc]
        exact Or.symm (hnew j (by omega))
      · rw [ite_f hkc]
        exact hdis j k hjk (by omega)

@[step]
theorem parse_loop_spec (data : Slice U8) (ub ut : U64) (phoff phnum : Usize) (img : elf.Image)
    (i : Usize) (hn : phnum.val < 65536) (hinv : ImageOk data.length ub.val ut.val img) :
    elf.parse_loop data ub ut phoff phnum img i ⦃ r =>
      r.1.entry = img.entry ∧ (r.2 = .Ok () → ImageOk data.length ub.val ut.val r.1) ⦄ := by
  unfold elf.parse_loop
  apply loop.spec_decr_nat (fun q => phnum.val - q.2.val)
    (fun q => q.1.entry = img.entry ∧ ImageOk data.length ub.val ut.val q.1)
  · rintro ⟨im, j⟩ hj
    unfold elf.parse_loop.body
    step*
  · exact ⟨rfl, hinv⟩

@[step]
theorem segment_default_spec : elf.Segment.Insts.CoreDefaultDefault.default ⦃ _ => True ⦄ := by
  unfold elf.Segment.Insts.CoreDefaultDefault.default
  simp [core.default.DefaultBool.default]

/-- `Image::segments` returns the first `count` segments. -/
theorem segments_spec (img : elf.Image) (hc : img.count.val ≤ 8) :
    elf.Image.impl.segments img ⦃ s => s.val = img.segments.val.take img.count.val ⦄ := by
  unfold elf.Image.impl.segments
  step*
  rw [s_post]
  simp

/-- **Main theorem.** For every byte slice and every layout, the translated
`kcore::elf::parse` does not panic, and an image it returns satisfies
`Valid` of `RunuxSpec.ElfLoader`: at most 8 segments, each `SegmentOk` for
the file length and the layout, pairwise disjoint pages, and the entry point
inside an executable segment. -/
theorem parse_spec (data : Slice U8) (ub ut : U64) :
    elf.parse data ub ut ⦃ r => ∀ img, r = .Ok img →
      ImageOk data.length ub.val ut.val img ∧
      ∃ j < img.count.val, EntryIn img.entry.val img.segments.val[j]! ⦄ := by
  unfold elf.parse
  simp only [elf.EHDR_SIZE, elf.PHDR_SIZE]
  step*
  · have hv5 := r5_post v5 (by assumption)
    rw [phnum_post, cast_usize_small v5 (by omega)]
    omega
  · exact ⟨by simp, fun j hj => by simp at hj, fun j k _ hk => by simp at hk⟩
  · exact (image_post (by assumption)).1
  · intro img himg
    simp only [core.result.Result.Ok.injEq] at himg
    subst himg
    refine ⟨image_post (by assumption), ?_⟩
    rw [v3_post]
    exact b_post.mp (by assumption)

end kcore.elf.proof
