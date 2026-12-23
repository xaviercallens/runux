import KcoreAudit
import KcoreProofs.Abi
import KcoreProofs.Bitmap
open Aeneas Aeneas.Std Result
open RunuxSpec kcore.refinement kcore.bitmap.proof

/-!
# Fixtures of the N3 check (`scripts/aeneas/test_audit.py`)

Not part of any library: `lake build` never compiles this file and the N3 count never
sees it. `test_audit.py` runs it with `lake env lean`; the last command prints the verdict
of `KcoreAudit.check` on every theorem below whose name ends in `_refines`, and the test
compares them with what it expects.

Every theorem here is proved, most of them by the real bitmap theorems. The ones under
`N3Fixture.Honest` and `N3Fixture.Form` state a refinement and must be accepted. All the
others are fakes that Lean accepts but that say nothing (vacuous hypotheses, a trivial
relation, a trivial result relation, a disjunction with `True`, ...) or that are not about
the right function: each must be refused. The first five are the fakes of the review of
2026-12-23 that the textual check of `coverage.py` accepted.
-/

namespace N3Fixture

/-! ## Accepted: refinement statements in each form -/

theorem Honest.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max) :
    ∀ i : Usize, Refines (@R W) (fun u _ => u = true) (· = false)
      (kcore.bitmap.Bitmap.reserve · i) (fun m => accepts (Frames.reserve m i.val)) :=
  (kcore.bitmap.proof.implements_frames hW).2.2.2.1

theorem Honest.is_used_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max) :
    ∀ i : Usize,
      Observes (@R W) (· = ·) (kcore.bitmap.Bitmap.is_used · i) (Frames.isUsed · i.val) :=
  (kcore.bitmap.proof.implements_frames hW).2.1

theorem Honest.new_refines {W : Usize} :
    Initial (@R W) (kcore.bitmap.Bitmap.new W) (Frames.init (64 * W.val)) :=
  kcore.bitmap.proof.new_refines W

theorem Honest.alloc_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max) :
    Refines (@R W) (fun u i => ∃ x : Usize, u = some x ∧ x.val = i) (· = none)
      kcore.bitmap.Bitmap.alloc Frames.alloc :=
  (kcore.bitmap.proof.implements_frames hW).2.2.2.2.2

/-- The result and the new state named apart (`⦃ ok b' => … ⦄`, an `uncurry'`). -/
theorem Form.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ ok b' =>
      match Frames.reserve m i.val with
      | some m' => ok = true ∧ R b' m'
      | none => ok = false ∧ b' = b ⦄ :=
  WP.spec_mono (kcore.bitmap.proof.reserve_refines hW b m hR i) (fun r h => by rw [WP.uncurry'_eq]; exact h)

/-- The postcondition written with `Sim` of the template. -/
theorem Form.alloc_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) :
    kcore.bitmap.Bitmap.alloc b ⦃ r =>
      Sim R (fun u i => ∃ x : Usize, u = some x ∧ x.val = i) (· = none) b (Frames.alloc m) r ⦄ :=
  (kcore.bitmap.proof.implements_frames hW).2.2.2.2.2 b m hR

/-! ## Refused: the fakes of the review -/

/-- (1) A hypothesis `False` next to the relation. -/
theorem FalseHyp.reserve_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (_hR : R b m) (i : Usize) (h : False) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = false ∧ R r.2 m'
      | none => r.1 = true ∧ r.2 = b ⦄ :=
  h.elim

section
variable (hbad : False)
include hbad

/-- (2) `False` through `variable … include`: not in the text of the statement, but in the
statement Lean elaborates. -/
theorem Included.release_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (_hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.release b i ⦃ r =>
      match Frames.release m i.val with
      | some m' => r.1 = false ∧ R r.2 m'
      | none => r.1 = true ∧ r.2 = b ⦄ :=
  hbad.elim

end

/-- (3) A generic statement `∨ True`. -/
theorem OrTrue.is_used_refines {W : Usize} (i : Usize) :
    Observes (@R W) (· = ·) (kcore.bitmap.Bitmap.is_used · i) (fun m => !Frames.isUsed m i.val) ∨
      True :=
  Or.inr trivial

/-- (4) A relation that holds everywhere. It has a `Distinguishes` certificate (two different
maps) and a `Functional` one only under a hypothesis, which is not a certificate. -/
def Triv {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop := b = b ∧ m = m

theorem Triv_distinguishes : Distinguishes (@Triv 1#usize) :=
  ⟨⟨Array.repeat 1#usize 0#u64, 0#usize⟩, ⟨Array.repeat 1#usize 0#u64, 0#usize⟩, [], [true],
    ⟨rfl, rfl⟩, ⟨rfl, rfl⟩, by simp⟩

theorem Triv_functional_if (h : False) {W : Usize} : Functional (@Triv W) := h.elim

theorem Triv.free_count_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (_hR : Triv b m) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r = b.free ∨ Frames.freeCount m = 7 ⦄ := by
  unfold kcore.bitmap.Bitmap.free_count
  simp

/-- (5) A generic statement whose result relation is `0 = 0`. -/
theorem TrivialResult.free_count_refines {W : Usize} :
    Observes (@R W) (fun _ _ => 0 = 0) kcore.bitmap.Bitmap.free_count Frames.freeCount :=
  fun b _ _ => by unfold kcore.bitmap.Bitmap.free_count; simp

/-! ## Refused: other ways to say nothing -/

/-- The refusal predicate holds for every value. -/
theorem TrivialRefusal.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max) :
    ∀ i : Usize, Refines (@R W) (fun u _ => u = true) (fun _ => True)
      (kcore.bitmap.Bitmap.reserve · i) (fun m => accepts (Frames.reserve m i.val)) :=
  fun i b m hR => WP.spec_mono ((kcore.bitmap.proof.implements_frames hW).2.2.2.1 i b m hR) (fun r h => by
    revert h; unfold Sim; split <;> simp_all)

/-- The new state is related by another relation than the old one. -/
def R2 {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map) : Prop := R b m

theorem R2_functional {W : Usize} : Functional (@R2 W) := @kcore.bitmap.proof.R_functional W

theorem R2_distinguishes : Distinguishes (@R2 1#usize) := kcore.bitmap.proof.R_distinguishes

theorem OtherRelation.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R2 r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ :=
  kcore.bitmap.proof.reserve_refines hW b m hR i

/-- The postcondition is `True`. -/
theorem TruePost.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ _ => True ⦄ :=
  WP.spec_mono (kcore.bitmap.proof.reserve_refines hW b m hR i) (fun _ _ => trivial)

/-- The returned value is only said to equal itself. -/
theorem SelfEq.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.reserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = r.1 ∧ R r.2 m'
      | none => r.1 = r.1 ∧ r.2 = b ⦄ :=
  WP.spec_mono (kcore.bitmap.proof.reserve_refines hW b m hR i) (fun r h => by revert h; split <;> simp_all)

/-- An observer whose postcondition is true but says nothing about the model state. -/
theorem NoModel.free_count_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (_hR : R b m) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r = b.free ⦄ := by
  unfold kcore.bitmap.Bitmap.free_count
  simp

/-- The model step is not a definition of the model (`List.count`, not `Frames.freeCount`). -/
theorem NotTheModel.free_count_refines {W : Usize} :
    Observes (@R W) (fun u n => u.val = n) kcore.bitmap.Bitmap.free_count (fun m => m.count false) :=
  fun b m hR => kcore.bitmap.proof.free_count_refines b m hR

/-- A theorem named for `reserve` about `release`. -/
theorem WrongFunction.reserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    kcore.bitmap.Bitmap.release b i ⦃ r =>
      match Frames.release m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ :=
  kcore.bitmap.proof.release_refines hW b m hR i

/-- A function of this file, not of the translation. -/
def myReserve {W : Usize} (b : kcore.bitmap.Bitmap W) (i : Usize) := kcore.bitmap.Bitmap.reserve b i

theorem Wrapper.myReserve_refines {W : Usize} (hW : W.val * 64 ≤ Usize.max)
    (b : kcore.bitmap.Bitmap W) (m : Frames.Map) (hR : R b m) (i : Usize) :
    myReserve b i ⦃ r =>
      match Frames.reserve m i.val with
      | some m' => r.1 = true ∧ R r.2 m'
      | none => r.1 = false ∧ r.2 = b ⦄ :=
  kcore.bitmap.proof.reserve_refines hW b m hR i

/-- A function with no state. -/
theorem NoState.err_ret_refines (e : U64) (h0 : 0 < e.val) :
    kcore.linux.err_ret e ⦃ r => r.val = kcore.linux.proof.errRet e.val ⦄ :=
  kcore.linux.proof.err_ret_spec e h0

/-- The relation is about another state than the one passed to the function: when they
differ, the statement says nothing. -/
theorem OtherState.free_count_refines {W : Usize} (b c : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (hR : R c m) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r.val = Frames.freeCount m ∨ b ≠ c ⦄ := by
  by_cases hbc : b = c
  · subst hbc
    exact WP.spec_mono (kcore.bitmap.proof.free_count_refines b m hR) (fun r h => Or.inl h)
  · unfold kcore.bitmap.Bitmap.free_count
    simp [hbc]

/-- A result relation true by excluded middle (`simp` does not prove it, `tauto` does). -/
theorem ExcludedMiddle.free_count_refines {W : Usize} :
    Observes (@R W) (fun u n => u.val = n ∨ ¬ u.val = n) kcore.bitmap.Bitmap.free_count
      Frames.freeCount :=
  fun b _ _ => by unfold kcore.bitmap.Bitmap.free_count; simp; tauto

/-- A loop that Aeneas generated is not a Rust function. -/
theorem Loop.alloc_loop_refines : type_of% @kcore.bitmap.proof.alloc_loop_spec := @kcore.bitmap.proof.alloc_loop_spec

/-- Hypotheses that contradict each other without saying `False`. -/
theorem Arith.free_count_refines {W : Usize} (b : kcore.bitmap.Bitmap W) (m : Frames.Map)
    (_hR : R b m) (h1 : W.val < 2) (h2 : 3 < W.val) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r.val = Frames.freeCount m + 1 ⦄ := by
  omega

/-! ## Refused: a proof that rests on more than Lean's three axioms

The extra assumption is added by a command, so that no proof-debt word appears in this file. -/

#eval show Lean.CoreM Unit from
  Lean.addDecl (.axiomDecl (Lean.AxiomVal.mk
    (Lean.ConstantVal.mk `N3Fixture.extraAssumption [] (Lean.mkConst ``False)) false))

theorem ExtraAssumption.free_count_refines {W : Usize} (b : kcore.bitmap.Bitmap W)
    (m : Frames.Map) (_hR : R b m) :
    kcore.bitmap.Bitmap.free_count b ⦃ r => r.val = Frames.freeCount m + 1 ⦄ :=
  extraAssumption.elim

end N3Fixture

#eval KcoreAudit.fixtures #[`Kcore, `KcoreInt8] #[`KcoreProofs, `KcoreInt8Proofs] #[`RunuxSpec]

#eval KcoreAudit.shapes #[`Kcore, `KcoreInt8] #[`KcoreProofs, `KcoreInt8Proofs] #[`RunuxSpec]
  #[(`kcore.linux.Pipe.impl.len, "len"), (`kcore.elf.Image.impl.segments, "segments"),
    (`kcore.elf.Segment.Insts.CoreDefaultDefault.default, "default"),
    (`kcore.bitmap.Bitmap.reserve, "reserve"), (`kcore.bitmap.Bitmap.alloc_loop, "alloc_loop"),
    (`kcore.bitmap.Bitmap.new, "new"), (`kcore.linux.err_ret, "err_ret")]
