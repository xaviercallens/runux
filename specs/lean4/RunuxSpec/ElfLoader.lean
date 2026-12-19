import RunuxSpec.UserMode

/-!
# ELF64 loader: segment bounds, W^X, no kernel overlap

The loader must accept an image only if `validate` returns `true`, and must map
exactly the pages described here.
-/

namespace RunuxSpec.ElfLoader

open RunuxSpec.UserMode (Layout pageSize)

/-- A `PT_LOAD` program header. -/
structure Segment where
  vaddr    : Nat
  memsz    : Nat
  offset   : Nat
  filesz   : Nat
  writable : Bool
  exec     : Bool

structure Image where
  fileLen  : Nat
  entry    : Nat
  segments : List Segment

def firstPage (s : Segment) : Nat := s.vaddr / pageSize
/-- One past the last page (segments are required to be non-empty). -/
def endPage (s : Segment) : Nat := (s.vaddr + s.memsz - 1) / pageSize + 1

def InPages (s : Segment) (vpn : Nat) : Prop := firstPage s ≤ vpn ∧ vpn < endPage s

instance (s : Segment) (vpn : Nat) : Decidable (InPages s vpn) :=
  inferInstanceAs (Decidable (_ ∧ _))

/-- Per-segment checks. -/
def SegmentOk (l : Layout) (fileLen : Nat) (s : Segment) : Prop :=
  0 < s.memsz ∧
  s.filesz ≤ s.memsz ∧
  s.offset + s.filesz ≤ fileLen ∧
  l.userBase ≤ s.vaddr ∧
  s.vaddr + s.memsz ≤ l.userTop ∧
  ¬ (s.writable = true ∧ s.exec = true)

instance (l : Layout) (n : Nat) (s : Segment) : Decidable (SegmentOk l n s) :=
  inferInstanceAs (Decidable (_ ∧ _))

/-- Page ranges, not only byte ranges, must be disjoint: permissions are per page. -/
def Disjoint (a b : Segment) : Prop := endPage a ≤ firstPage b ∨ endPage b ≤ firstPage a

instance (a b : Segment) : Decidable (Disjoint a b) :=
  inferInstanceAs (Decidable (_ ∨ _))

def EntryOk (img : Image) : Prop :=
  ∃ s ∈ img.segments, s.exec = true ∧ s.vaddr ≤ img.entry ∧ img.entry < s.vaddr + s.memsz

instance (img : Image) : Decidable (EntryOk img) :=
  inferInstanceAs (Decidable (∃ s ∈ img.segments, _))

def Valid (l : Layout) (img : Image) : Prop :=
  (∀ s ∈ img.segments, SegmentOk l img.fileLen s) ∧
  img.segments.Pairwise Disjoint ∧
  EntryOk img

instance (l : Layout) (img : Image) : Decidable (Valid l img) :=
  inferInstanceAs (Decidable (_ ∧ _))

def validate (l : Layout) (img : Image) : Bool := decide (Valid l img)

theorem validate_sound {l : Layout} {img : Image} (h : validate l img = true) :
    Valid l img := of_decide_eq_true h

/-- The segment that provides a page's mapping, if any. -/
def lookup (img : Image) (vpn : Nat) : Option Segment :=
  img.segments.find? (fun s => decide (InPages s vpn))

theorem lookup_mem {img : Image} {vpn : Nat} {s : Segment}
    (h : lookup img vpn = some s) : s ∈ img.segments ∧ InPages s vpn := by
  refine ⟨List.mem_of_find?_eq_some h, ?_⟩
  have := List.find?_some h
  simpa using this

private theorem pairwise_unique {xs : List Segment} (hp : xs.Pairwise Disjoint)
    {a b : Segment} {vpn : Nat} (ha : a ∈ xs) (hb : b ∈ xs)
    (pa : InPages a vpn) (pb : InPages b vpn) : a = b := by
  induction xs with
  | nil => cases ha
  | cons x xs ih =>
    rw [List.pairwise_cons] at hp
    have clash : ∀ c d : Segment, Disjoint c d → InPages c vpn → InPages d vpn → False := by
      intro c d hd hc hd'
      unfold Disjoint at hd
      unfold InPages at hc hd'
      omega
    rcases List.mem_cons.mp ha with rfl | ha'
    · rcases List.mem_cons.mp hb with rfl | hb'
      · rfl
      · exact (clash _ _ (hp.1 b hb') pa pb).elim
    · rcases List.mem_cons.mp hb with rfl | hb'
      · exact (clash _ _ (hp.1 a ha') pb pa).elim
      · exact ih hp.2 ha' hb'

/-- In a valid image each page belongs to one segment, so load order cannot
change its permissions. -/
theorem page_has_unique_segment {l : Layout} {img : Image} (h : Valid l img)
    {s : Segment} {vpn : Nat} (hs : s ∈ img.segments) (hp : InPages s vpn) :
    lookup img vpn = some s := by
  cases hl : lookup img vpn with
  | none =>
    unfold lookup at hl
    rw [List.find?_eq_none] at hl
    exact absurd (decide_eq_true hp) (hl s hs)
  | some t =>
    have ⟨ht, hpt⟩ := lookup_mem hl
    rw [pairwise_unique h.2.1 ht hs hpt hp]

/-- W^X holds for every mapped page. -/
theorem no_page_writable_and_executable {l : Layout} {img : Image} (h : Valid l img)
    {vpn : Nat} {s : Segment} (hl : lookup img vpn = some s) :
    ¬ (s.writable = true ∧ s.exec = true) :=
  (h.1 s (lookup_mem hl).1).2.2.2.2.2

/-- Every mapped page is entirely above the kernel and starts below `userTop`,
provided the kernel boundary and user base are page aligned. -/
theorem mapped_pages_avoid_kernel {l : Layout} {img : Image} (h : Valid l img)
    (halign : l.userBase % pageSize = 0)
    {vpn : Nat} {s : Segment} (hl : lookup img vpn = some s) :
    l.kernelEnd ≤ vpn * pageSize ∧ vpn * pageSize < l.userTop := by
  have ⟨hs, hp⟩ := lookup_mem hl
  have ⟨hm, _, _, hlo, hhi, _⟩ := h.1 s hs
  have hk := l.kernel_below_user
  unfold InPages firstPage endPage pageSize at hp
  unfold pageSize at halign ⊢
  omega

/-- File bytes copied into the image are read inside the file and written inside
the segment's own user memory. -/
theorem copy_in_bounds {l : Layout} {img : Image} (h : Valid l img)
    {s : Segment} (hs : s ∈ img.segments) {i : Nat} (hi : i < s.filesz) :
    s.offset + i < img.fileLen ∧
    l.userBase ≤ s.vaddr + i ∧ s.vaddr + i < l.userTop ∧
    InPages s ((s.vaddr + i) / pageSize) := by
  have ⟨hm, hfm, hf, hlo, hhi, _⟩ := h.1 s hs
  unfold InPages firstPage endPage pageSize
  omega

/-- The entry point is on a mapped, executable, non-writable page. -/
theorem entry_is_executable {l : Layout} {img : Image} (h : Valid l img) :
    ∃ s, lookup img (img.entry / pageSize) = some s ∧ s.exec = true ∧ s.writable = false := by
  have ⟨s, hs, hx, hlo, hhi⟩ := h.2.2
  have hp : InPages s (img.entry / pageSize) := by
    unfold InPages firstPage endPage pageSize
    omega
  refine ⟨s, page_has_unique_segment h hs hp, hx, ?_⟩
  have hwx := (h.1 s hs).2.2.2.2.2
  cases hw : s.writable
  · rfl
  · exact absurd ⟨hw, hx⟩ hwx

/-- The validator accepts exactly the valid images. -/
theorem validate_iff (l : Layout) (img : Image) : validate l img = true ↔ Valid l img :=
  decide_eq_true_iff

/-- With a page-aligned `userTop`, every mapped page also ends inside user space. -/
theorem mapped_pages_end_below_top {l : Layout} {img : Image} (h : Valid l img)
    (halign : l.userTop % pageSize = 0)
    {vpn : Nat} {s : Segment} (hl : lookup img vpn = some s) :
    (vpn + 1) * pageSize ≤ l.userTop := by
  have ⟨hs, hp⟩ := lookup_mem hl
  have ⟨hm, _, _, _, hhi, _⟩ := h.1 s hs
  unfold InPages firstPage endPage pageSize at hp
  unfold pageSize at halign ⊢
  omega

/-! ## The validator accepts a good image and rejects bad ones -/

private def exLayout : Layout :=
  ⟨0x40000000, 0x40000000, 0x800000000000, by decide, by decide⟩
private def text : Segment := ⟨0x40000000, 0x1000, 0, 0x1000, false, true⟩
private def bss : Segment := ⟨0x40001000, 0x2000, 0x1000, 0x10, true, false⟩

example : validate exLayout ⟨0x2000, 0x40000000, [text, bss]⟩ = true := by decide
/-- Writable and executable. -/
example : validate exLayout ⟨0x2000, 0x40000000, [{ text with writable := true }]⟩ = false := by
  decide
/-- File range past the end of the image. -/
example : validate exLayout ⟨0x800, 0x40000000, [text]⟩ = false := by decide
/-- Two segments on one page. -/
example : validate exLayout ⟨0x2000, 0x40000000, [text, { bss with vaddr := 0x40000800 }]⟩
    = false := by decide
/-- Kernel address. -/
example : validate exLayout ⟨0x2000, 0x1000, [{ text with vaddr := 0x1000 }]⟩ = false := by
  decide
/-- Entry outside executable text. -/
example : validate exLayout ⟨0x2000, 0x40001000, [text, bss]⟩ = false := by decide

end RunuxSpec.ElfLoader

/-
In-kernel tests to write (C43):
* A well-formed image loads and runs from its entry; `.bss` (memsz > filesz) reads zero.
* Rejected, with nothing mapped: `filesz > memsz`; file range past the end of the
  image, including `offset + filesz` overflow (`copy_in_bounds`); vaddr in kernel
  space or above user top (`mapped_pages_avoid_kernel`); a W+X segment; two
  segments sharing a page (`page_has_unique_segment`); entry outside an
  executable segment (`entry_is_executable`).
* After loading, a write to text and a jump into data both fault
  (`no_page_writable_and_executable`).
-/
