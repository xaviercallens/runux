import Kcore
open Aeneas Aeneas.Std Result ControlFlow

/-! Small lemmas shared by the proofs about the translated `kcore` code. -/

namespace kcore.proof

theorem cast_usize_small (x : U64) (h : x.val < 2 ^ 32) :
    (UScalar.cast .Usize x).val = x.val := by
  rw [UScalar.cast_val_eq]
  apply Nat.mod_eq_of_lt
  have : 2 ^ 32 ≤ 2 ^ UScalarTy.Usize.numBits := by
    rcases System.Platform.numBits_eq with h | h <;> simp [h]
  omega

theorem getElem!_set {α : Type} [Inhabited α] (l : List α) (i j : Nat) (x : α) (hi : i < l.length) :
    (l.set i x)[j]! = if i = j then x else l[j]! := by
  by_cases h : i = j
  · subst h
    simp [List.getElem!_eq_getElem?_getD, List.getElem?_set_self hi]
  · simp [List.getElem!_eq_getElem?_getD, h]

theorem ite_t {α : Type} {c : Prop} [Decidable c] (h : c) (a b : α) :
    (if c then a else b) = a := by simp [h]

theorem ite_f {α : Type} {c : Prop} [Decidable c] (h : ¬ c) (a b : α) :
    (if c then a else b) = b := by simp [h]

theorem getElem!_of_lt {α : Type} [Inhabited α] (l : List α) (i : Nat) (h : i < l.length) :
    l[i]! = l[i] := by
  simp [List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem h]

end kcore.proof
