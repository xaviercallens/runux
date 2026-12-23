import Aeneas
open Aeneas Aeneas.Std Result

/-!
# Template for refinement proofs (level N3)

A refinement theorem links a translated Rust function to a Lean model
(`specs/lean4`). The ingredients are always the same, so they are named here
once:

- a **concrete state** `C` (the translated Rust struct, for example
  `kcore.bitmap.Bitmap W`) and a **model state** `A` (for example
  `RunuxSpec.Frames.Map`);
- a **relation** `R : C → A → Prop` (`Rel C A`) that says "this concrete state
  represents that model state";
- for each function, a **simulation step**: if `R c a` holds before the call,
  then the call `f c`
  1. **returns** (the Aeneas form `f c ⦃ r => … ⦄` already says that: no
     overflow, no index out of bounds, no panic),
  2. gives **the same result** as the model's step,
  3. leaves a state `c'` with `R c' a'` for the model's new state `a'`.

When the model refuses (`none`), the concrete function must say so (obligation
2) and leave its state unchanged (obligation 3). `Transition` is the
postcondition of obligations 2 and 3 for a model step that may be refused;
`transition_spec` splits a simulation proof into one goal per case of the
model. The statements of the `*_refines` theorems spell the postcondition out
with a `match`, and `as_transition` turns such a statement into `Transition`.
Observers (`&self` methods such as `is_used`) need no shape: the call returns
the model's value and the state is the same, so `R` still holds.

What stays specific to a module: the relation `R`, the bounds that make the
arithmetic of the translated code not overflow, and the lemma that says what a
write does to `R` (for the bitmap, `R_write` in `KcoreProofs/Bitmap.lean`). The
64-bit word facts are in `KcoreProofs/Word64.lean`.
-/

namespace kcore.refinement

/-- A refinement relation: the concrete state `c : C` represents the model state `a : A`. -/
abbrev Rel (C A : Type) := C → A → Prop

section shapes

variable {C A V : Type}

/-- Obligations 2 and 3 for a call that returns a value and the new state, against a model
step that may be refused (`none`). `ok` and `refused` are the values returned when the
model accepts and when it refuses. On acceptance, the new state represents the model's new
state; on refusal, the state is unchanged. -/
def Transition (R : Rel C A) (ok refused : V) (c : C) (step : Option A) (r : V × C) : Prop :=
  match step with
  | some a' => r.1 = ok ∧ R r.2 a'
  | none => r.1 = refused ∧ r.2 = c

@[simp]
theorem Transition_some (R : Rel C A) (ok refused : V) (c : C) (a' : A) (r : V × C) :
    Transition R ok refused c (some a') r ↔ r.1 = ok ∧ R r.2 a' := Iff.rfl

@[simp]
theorem Transition_none (R : Rel C A) (ok refused : V) (c : C) (r : V × C) :
    Transition R ok refused c none r ↔ r.1 = refused ∧ r.2 = c := Iff.rfl

/-- A simulation step for `Transition`, one goal per case of the model: when the model
refuses, the call returns `refused` and the same state; when it accepts and moves to `a'`,
the call returns `ok` and a state that represents `a'`. -/
theorem transition_spec {R : Rel C A} {ok refused : V} {c : C} {step : Option A}
    {f : Result (V × C)}
    (hno : step = none → f ⦃ r => r.1 = refused ∧ r.2 = c ⦄)
    (hyes : ∀ a', step = some a' → f ⦃ r => r.1 = ok ∧ R r.2 a' ⦄) :
    f ⦃ r => Transition R ok refused c step r ⦄ := by
  cases step with
  | none => exact hno rfl
  | some a' => exact hyes a' rfl

end shapes

/-- The statements of the `*_refines` theorems spell `Transition` out with a `match` on the
model step. `as_transition R ok refused c e` rewrites a goal
`f ⦃ r => match e with | some a' => r.1 = ok ∧ R r.2 a' | none => r.1 = refused ∧ r.2 = c ⦄`
as `f ⦃ r => Transition R ok refused c e r ⦄`; `apply transition_spec` then leaves one goal
per case of the model. -/
macro "as_transition " R:term:max ok:term:max refused:term:max c:term:max e:term:max : tactic =>
  `(tactic| refine WP.spec_mono (P₀ := fun r => Transition $R $ok $refused $c $e r) ?_
      (fun r hr => by revert hr; cases $e:term <;> exact id))

end kcore.refinement
