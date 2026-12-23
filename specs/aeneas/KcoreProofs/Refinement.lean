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
- a **relation** `R : Rel C A`: "this concrete state represents that model state";
- for each operation, a pair: the translated function `f` and the model's step `g`.

A simulation step has three obligations, stated together in the Aeneas form
`f c ⦃ r => … ⦄` under `R c a`:

1. the call **returns** (that is what `⦃ ⦄` says: no overflow, no index out of
   bounds, no panic);
2. its **result** is related to the model's result, by a relation `Q`;
3. its **new state** is related to the model's new state by `R`.

The generic statements, one per kind of operation:

- `Initial R f a₀`: a constructor `f` returns a state that represents `a₀`;
- `Observes R Q f g`: a `&self` method `f` returns a value related by `Q` to the
  model's value `g a`; it returns no state, so `R` still holds;
- `Refines R Q refused f g`: a `&mut self` method. The model's step
  `g a : Option (V × A)` either refuses (`none`; then `f` returns a value that
  satisfies `refused` and the same state) or returns a value `v` and a new state
  `a'` (then `f` returns `u` with `Q u v` and a state that represents `a'`).
  `Sim` is this postcondition. A model step that returns no value
  (`Option A`, like `Frames.reserve`) is `accepts step`, with value `()`.

Proof helpers: `sim_accept` and `sim_refuse` close the two cases; the tactic
`as_sim P` turns a goal whose postcondition is written with a `match` on the
model's step (the form of the `*_refines` statements of `Bitmap.lean`) into the
postcondition `P = Sim …`, and `sim_of_match h` does the converse for a
hypothesis.

What stays specific to a module: the relation `R`, the bounds that make the
arithmetic of the translated code not overflow, and the lemma that says what a
write does to `R` (for the bitmap, `R_write_bit` in `KcoreProofs/Bitmap.lean`).
The 64-bit word facts are in `KcoreProofs/Word64.lean`.

**Certificates of the relation.** The N3 count (`KcoreAudit.lean`, run by
`scripts/aeneas/audit.py`) credits a `*_refines` theorem only if its relation `R`
comes with two theorems: `Functional (R ps)` for all parameters `ps` (a concrete state
represents one model state at most) and `Distinguishes (R ts)` for one instance (two
concrete states represent two different model states). Together they rule out a
relation that holds everywhere, that ignores either side, or that never holds. For the
bitmap: `R_functional` and `R_distinguishes`.
-/

namespace kcore.refinement

/-- A refinement relation: the concrete state `c : C` represents the model state `a : A`. -/
abbrev Rel (C A : Type) := C → A → Prop

section shapes

variable {C A U V : Type}

/-- Obligations 2 and 3 of a step against a model step that may refuse. On `some (v, a')`, the
concrete result is related to `v` by `Q` and the new state represents `a'`; on `none`, the
concrete result satisfies `refused` and the state is `c`, unchanged. -/
def Sim (R : Rel C A) (Q : U → V → Prop) (refused : U → Prop) (c : C)
    (step : Option (V × A)) (r : U × C) : Prop :=
  match step with
  | some (v, a') => Q r.1 v ∧ R r.2 a'
  | none => refused r.1 ∧ r.2 = c

/-- The generic refinement statement for a `&mut self` operation: from any related pair of
states, the concrete operation `f` returns, and its result and new state are those of the model
operation `g` (`Sim`). -/
def Refines (R : Rel C A) (Q : U → V → Prop) (refused : U → Prop)
    (f : C → Result (U × C)) (g : A → Option (V × A)) : Prop :=
  ∀ c a, R c a → f c ⦃ r => Sim R Q refused c (g a) r ⦄

/-- The generic statement for a `&self` operation: `f` returns a value related by `Q` to the
model's value. -/
def Observes (R : Rel C A) (Q : U → V → Prop) (f : C → Result U) (g : A → V) : Prop :=
  ∀ c a, R c a → f c ⦃ u => Q u (g a) ⦄

/-- The generic statement for a constructor: `f` returns a state that represents `a₀`. -/
def Initial (R : Rel C A) (f : Result C) (a₀ : A) : Prop := f ⦃ c => R c a₀ ⦄

/-- A model step that returns no value, as a step that returns `()`. -/
def accepts (step : Option A) : Option (Unit × A) := step.map fun a => ((), a)

/-- `R` is the graph of an abstraction function: a concrete state represents at most one model
state. A relation that ignores the model state, or that holds for every pair (`True`,
`s = s ∧ n = n`), is not functional once the model has two states. -/
def Functional (R : Rel C A) : Prop := ∀ c a a', R c a → R c a' → a = a'

/-- Two concrete states represent two different model states: `R` can hold, and what it says
depends on the concrete state. -/
def Distinguishes (R : Rel C A) : Prop := ∃ c c' a a', R c a ∧ R c' a' ∧ a ≠ a'

/-- The model accepts and returns `v` and `a'`: the call must return `u` with `Q u v` and a
state that represents `a'`. -/
theorem sim_accept {R : Rel C A} {Q : U → V → Prop} {refused : U → Prop} {c c' : C}
    {step : Option (V × A)} {v : V} {a' : A} {u : U}
    (h : step = some (v, a')) (hq : Q u v) (hr : R c' a') : Sim R Q refused c step (u, c') := by
  subst h; exact ⟨hq, hr⟩

/-- The model refuses: the call must return a refusal and the same state. -/
theorem sim_refuse {R : Rel C A} {Q : U → V → Prop} {refused : U → Prop} {c : C}
    {step : Option (V × A)} {u : U} (h : step = none) (hu : refused u) :
    Sim R Q refused c step (u, c) := by
  subst h; exact ⟨hu, rfl⟩

end shapes

/-- `as_sim P` turns the goal `f ⦃ r => match e with | some … => … | none => … ⦄` into
`f ⦃ r => P r ⦄`, where `P` is `Sim R Q refused c e` (or `Sim … (accepts e)`) with the
same branches. -/
macro "as_sim " P:term:max : tactic =>
  `(tactic| refine WP.spec_mono (P₀ := $P) ?_
      (fun r hr => by split <;> rename_i heq <;> (rw [heq] at hr; exact hr)))

/-- `sim_of_match h`: from `h : match e with | some … => … | none => …`, prove the goal
`Sim R Q refused c e r` (or `Sim … (accepts e) r`) with the same branches. -/
macro "sim_of_match " h:ident : tactic =>
  `(tactic| (revert $h:ident; split <;> rename_i heq <;> (beta_reduce; rw [heq]; exact id)))

end kcore.refinement
