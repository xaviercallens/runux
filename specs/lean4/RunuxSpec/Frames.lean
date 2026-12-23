/-!
# Physical frame allocator: a bitmap, one flag per frame

Model of `crates/kcore/src/bitmap.rs`. A flag set to `true` means "in use". An
index past the end counts as in use, as in `Bitmap::is_used`. This is a model of
the Rust code written by hand, not a proof about the Rust code itself.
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

theorem init_all_used (n i : Nat) : isUsed (init n) i = true := by
  by_cases h : i < n
  · simp [isUsed, init, List.getD_eq_getElem?_getD, h]
  · simp [isUsed, init, List.getD_eq_getElem?_getD, h]

theorem freeCount_init (n : Nat) : freeCount (init n) = 0 := by
  simp [freeCount, init, List.count_replicate]

theorem lowest_free (m : Map) (hlt : lowest m < m.length) : isUsed m (lowest m) = false := by
  have h := List.findIdx_getElem (w := hlt) (p := fun b => !b)
  have h2 : m[lowest m] = false := by
    simp at h
    exact h
  simp [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem hlt, h2]

theorem lowest_min (m : Map) (j : Nat) (hj : j < lowest m) : isUsed m j = true := by
  have hjl : j < m.length := Nat.lt_of_lt_of_le hj (List.findIdx_le_length (p := fun b => !b))
  have := List.not_of_lt_findIdx (p := fun b => !b) (by unfold lowest at hj; exact hj)
  simpa [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem hjl] using this

theorem alloc_returns_free (m : Map) (i : Nat) (m' : Map) (h : alloc m = some (i, m')) :
    isUsed m i = false := by
  unfold alloc at h
  split at h
  · rename_i hlt
    simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    exact lowest_free m hlt
  · simp at h

theorem alloc_marks_used (m : Map) (i : Nat) (m' : Map) (h : alloc m = some (i, m')) :
    isUsed m' i = true := by
  unfold alloc at h
  split at h
  · rename_i hlt
    simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    simp [isUsed, List.getD_eq_getElem?_getD, hlt]
  · simp at h

/-- Every frame below the allocated one was in use: the lowest one is returned. -/
theorem alloc_lowest (m : Map) (i : Nat) (m' : Map) (h : alloc m = some (i, m'))
    (j : Nat) (hj : j < i) : isUsed m j = true := by
  unfold alloc at h
  split at h
  · simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    exact lowest_min m j hj
  · simp at h

/-- When allocation fails, every frame is in use. -/
theorem alloc_none_all_used (m : Map) (h : alloc m = none) (j : Nat) : isUsed m j = true := by
  unfold alloc at h
  split at h
  · simp at h
  · rename_i hge
    by_cases hj : j < m.length
    · exact lowest_min m j (by
        have := List.findIdx_le_length (p := fun b => !b) (xs := m)
        unfold lowest at hge ⊢; omega)
    · simp [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.le_of_not_lt hj)]

/-- A frame freed twice is refused the second time. -/
theorem double_release (m : Map) (i : Nat) (m' : Map) (h : release m i = some m') :
    release m' i = none := by
  unfold release at h ⊢
  split at h
  · rename_i hc
    have e : m.set i false = m' := Option.some.inj h
    subst e
    simp [isUsed, List.getD_eq_getElem?_getD, hc.1]
  · simp at h

/-- Reserving a free frame and releasing it again gives back the same map. -/
theorem reserve_release (m : Map) (i : Nat) (m' : Map) (h : reserve m i = some m') :
    release m' i = some m := by
  unfold reserve at h
  split at h
  · rename_i hf
    have e : m.set i true = m' := Option.some.inj h
    subst e
    have hlt : i < m.length := by
      by_cases hl : i < m.length
      · exact hl
      · simp [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.le_of_not_lt hl)] at hf
    unfold release
    have hget : m[i] = false := by
      simpa [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem hlt] using hf
    have hs : m.set i false = m := by
      calc m.set i false = m.set i m[i] := by rw [hget]
        _ = m := List.set_getElem_self hlt
    simp [isUsed, List.getD_eq_getElem?_getD, hlt, hs]
  · simp at h

/-- A frame out of range can never be released or reserved. -/
theorem out_of_range_refused (m : Map) (i : Nat) (h : m.length ≤ i) :
    release m i = none ∧ reserve m i = none := by
  constructor
  · unfold release; simp; omega
  · unfold reserve
    simp [isUsed, List.getD_eq_getElem?_getD, List.getElem?_eq_none h]

end RunuxSpec.Frames
