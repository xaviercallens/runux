/-!
# The frame allocator model, as the bitmap refinement proofs see it

A verbatim copy of the definitions of `specs/lean4/RunuxSpec/Frames.lean` that
`KcoreProofs/Bitmap.lean` needs, in the same namespace and, like the original,
without any import (only Lean's prelude is in scope, so the names resolve the
same way). This project does not import `specs/lean4`: the two use different
Lean toolchains (v4.29.1 there, v4.36.0 here for the Aeneas library), and the
model's own proofs do not compile under v4.36.0.

`scripts/aeneas/check_model_copy.py` (run in CI) fails unless every `def` and
`abbrev` below has the same text as in the model, whitespace and comments
aside, and unless this file holds nothing else. The theorems about the model
(`double_release`, `reserve_release`, ...) are proved in `specs/lean4` on the
original definitions; they apply to this copy through that textual identity,
not through a Lean proof.
-/

namespace RunuxSpec.Frames

abbrev Map := List Bool

def isUsed (m : Map) (i : Nat) : Bool := m.getD i true

/-- `Bitmap::release`: succeeds only on a frame that is in range and in use. -/
def release (m : Map) (i : Nat) : Option Map :=
  if i < m.length ∧ isUsed m i = true then some (m.set i false) else none

/-- `Bitmap::reserve`: succeeds only on a free frame. -/
def reserve (m : Map) (i : Nat) : Option Map :=
  if isUsed m i = false then some (m.set i true) else none

/-- `Bitmap::alloc`: the lowest free frame, marked in use. -/
def lowest (m : Map) : Nat := m.findIdx (fun b => !b)

def alloc (m : Map) : Option (Nat × Map) :=
  if lowest m < m.length then some (lowest m, m.set (lowest m) true) else none

/-- Number of free frames (`Bitmap::scan_free`). -/
def freeCount (m : Map) : Nat := m.count false

/-- `Bitmap::new`: every frame starts in use. -/
def init (n : Nat) : Map := List.replicate n true

end RunuxSpec.Frames
