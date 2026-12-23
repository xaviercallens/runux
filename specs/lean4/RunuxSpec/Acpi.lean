/-!
# ACPI table validation and MADT walking

The kernel reads tables supplied by firmware. Every length in them is untrusted,
so the walk must terminate and must never read outside the table, whatever the
bytes are. Memory is modelled as a list of bytes (values taken mod 256).
-/
namespace RunuxSpec.Acpi

/-! ## Checksums -/

/-- Sum of all bytes, as naturals. -/
def byteSum : List Nat → Nat
  | [] => 0
  | b :: bs => b + byteSum bs

/-- ACPI rule: a structure is valid when its bytes sum to 0 modulo 256. -/
def ChecksumOk (bs : List Nat) : Prop := byteSum bs % 256 = 0

instance (bs : List Nat) : Decidable (ChecksumOk bs) :=
  inferInstanceAs (Decidable (_ = 0))

theorem byteSum_append (a b : List Nat) : byteSum (a ++ b) = byteSum a + byteSum b := by
  induction a with
  | nil => simp [byteSum]
  | cons x xs ih => simp [byteSum, ih]; omega

/-- Changing any single byte of a valid structure (to a value that differs
modulo 256) is always detected. -/
theorem single_byte_corruption_detected (pre post : List Nat) (x y : Nat)
    (hok : ChecksumOk (pre ++ x :: post)) (hne : x % 256 ≠ y % 256) :
    ¬ ChecksumOk (pre ++ y :: post) := by
  unfold ChecksumOk at *
  rw [byteSum_append] at *
  simp only [byteSum] at *
  omega

/-! ## RSDP and SDT headers -/

/-- The bytes of `"RSD PTR "`. -/
def rsdpSignature : List Nat := [82, 83, 68, 32, 80, 84, 82, 32]

/-- ACPI 1.0 RSDP: signature and a checksum over the first 20 bytes. For
revision 2 and later the extended checksum over 36 bytes must also hold. -/
def RsdpValid (mem : List Nat) : Prop :=
  20 ≤ mem.length ∧ mem.take 8 = rsdpSignature ∧ ChecksumOk (mem.take 20) ∧
    (2 ≤ mem.getD 15 0 → 36 ≤ mem.length ∧ ChecksumOk (mem.take 36))

/-- Little-endian 32-bit read; `none` if any byte is outside the buffer. -/
def read32 (mem : List Nat) (off : Nat) : Option Nat :=
  if off + 4 ≤ mem.length then
    some (mem.getD off 0 % 256 + 256 * (mem.getD (off + 1) 0 % 256)
      + 65536 * (mem.getD (off + 2) 0 % 256) + 16777216 * (mem.getD (off + 3) 0 % 256))
  else none

/-- Accept a system description table: the declared length (offset 4) covers the
36-byte header, fits in the mapped bytes, and the checksum over it holds.
Returns the declared length. -/
def checkSdt (mem : List Nat) : Option Nat :=
  match read32 mem 4 with
  | none => none
  | some len =>
    if 36 ≤ len ∧ len ≤ mem.length ∧ ChecksumOk (mem.take len) then some len else none

theorem checkSdt_sound (mem : List Nat) (len : Nat) (h : checkSdt mem = some len) :
    36 ≤ len ∧ len ≤ mem.length ∧ ChecksumOk (mem.take len) := by
  unfold checkSdt at h
  split at h
  · contradiction
  · split at h
    · rename_i hc; injection h with h; subst h; exact hc
    · contradiction

/-- Number of pointers in an RSDT (`width = 4`) or XSDT (`width = 8`). -/
def entryCount (len width : Nat) : Nat := (len - 36) / width

/-- Every pointer slot counted by `entryCount` lies inside the table. -/
theorem root_entry_in_bounds (len width i : Nat) (hlen : 36 ≤ len)
    (hi : i < entryCount len width) : 36 + i * width + width ≤ len := by
  unfold entryCount at hi
  have h1 : (i + 1) * width ≤ (len - 36) / width * width := Nat.mul_le_mul_right _ hi
  have h2 := Nat.div_mul_le_self (len - 36) width
  rw [Nat.add_mul, Nat.one_mul] at h1
  omega

/-! ## MADT entry walking -/

/-- Offset of the first interrupt-controller entry in a MADT. -/
def madtFirstEntry : Nat := 44

structure Entry where
  off : Nat
  kind : Nat
  len : Nat
deriving Repr, DecidableEq

/-- Walk the entries in `[pos, stop)`. `none` means the table is malformed: a
truncated header, a length below 2, or an entry running past `stop`. The
function is total: Lean accepts it only because `stop - pos` decreases. -/
def walk (mem : List Nat) (stop pos : Nat) : Option (List Entry) :=
  if _hdone : stop ≤ pos then some []
  else if _hhdr : stop < pos + 2 then none
  else
    let len := mem.getD (pos + 1) 0 % 256
    if _hbad : len < 2 ∨ stop < pos + len then none
    else (walk mem stop (pos + len)).map (⟨pos, mem.getD pos 0 % 256, len⟩ :: ·)
  termination_by stop - pos
  decreasing_by omega

/-- `es` tiles `[pos, stop)` exactly: contiguous, no gap, no overlap. -/
inductive Tiles (stop : Nat) : Nat → List Entry → Prop
  | nil {pos} : stop ≤ pos → Tiles stop pos []
  | cons {e es} : 2 ≤ e.len → e.off + e.len ≤ stop → Tiles stop (e.off + e.len) es →
      Tiles stop e.off (e :: es)

/-- Whatever the bytes are, a successful walk tiles the region. -/
theorem walk_tiles (mem : List Nat) (stop pos : Nat) (es : List Entry)
    (h : walk mem stop pos = some es) : Tiles stop pos es := by
  induction pos using walk.induct (mem := mem) (stop := stop) generalizing es with
  | case1 pos hd =>
    rw [walk, dite_eq_left hd] at h; injection h with h; subst h; exact .nil hd
  | case2 pos hd hh => rw [walk, dite_eq_right hd, dite_eq_left hh] at h; contradiction
  | case3 pos hd hh len hb =>
    rw [walk, dite_eq_right hd, dite_eq_right hh, dite_eq_left hb] at h; contradiction
  | case4 pos hd hh len hb ih =>
    rw [walk, dite_eq_right hd, dite_eq_right hh, dite_eq_right hb, Option.map_eq_some_iff] at h
    obtain ⟨rest, hr, rfl⟩ := h
    have hlen : ¬ (len < 2 ∨ stop < pos + len) := hb
    exact .cons (e := ⟨pos, _, len⟩) (by simp only; omega) (by simp only; omega) (ih rest hr)

/-- Every entry of a tiling lies in `[pos, stop)` and has a header. -/
theorem tiles_in_bounds {stop pos : Nat} {es : List Entry} (h : Tiles stop pos es) :
    ∀ e ∈ es, pos ≤ e.off ∧ 2 ≤ e.len ∧ e.off + e.len ≤ stop := by
  induction h with
  | nil _ => simp
  | cons hl hs _ ih =>
    intro x hx
    rcases List.mem_cons.mp hx with rfl | hx
    · exact ⟨Nat.le_refl _, hl, hs⟩
    · have := ih x hx
      exact ⟨by omega, this.2⟩

/-- The number of entries is bounded by the region size, so a fixed-size buffer
of `(stop - pos) / 2` slots can never overflow. -/
theorem tiles_count {stop pos : Nat} {es : List Entry} (h : Tiles stop pos es) :
    2 * es.length ≤ stop - pos := by
  induction h with
  | nil _ => simp
  | cons hl hs _ ih => simp only [List.length_cons]; omega

/-- Walk a whole MADT, only after its header and checksum have been accepted. -/
def walkMadt (mem : List Nat) : Option (List Entry) :=
  match checkSdt mem with
  | none => none
  | some len => if madtFirstEntry ≤ len then walk mem len madtFirstEntry else none

/-- All reads implied by an accepted MADT stay inside the mapped buffer. -/
theorem madt_entries_in_buffer (mem : List Nat) (es : List Entry)
    (h : walkMadt mem = some es) :
    ∀ e ∈ es, ∀ i, i < e.len → madtFirstEntry ≤ e.off + i ∧ e.off + i < mem.length := by
  unfold walkMadt at h
  split at h
  · contradiction
  · rename_i len hsdt
    split at h
    · intro e he i hi
      have hb := tiles_in_bounds (walk_tiles _ _ _ _ h) e he
      have := (checkSdt_sound _ _ hsdt).2.1
      omega
    · contradiction

/-! ## CPU discovery -/

/-- APIC id of an enabled Processor Local APIC entry (type 0, length 8). Short
or disabled entries yield nothing. -/
def lapicId (mem : List Nat) (e : Entry) : Option Nat :=
  if e.kind = 0 ∧ e.len = 8 ∧ mem.getD (e.off + 4) 0 % 2 = 1 then
    some (mem.getD (e.off + 3) 0 % 256)
  else none

/-- An id is only produced from an entry long enough to hold the id (offset 3)
and the flags (offsets 4..7), and it fits in the 8-bit APIC id space. -/
theorem lapicId_safe (mem : List Nat) (e : Entry) (id : Nat) (h : lapicId mem e = some id) :
    3 < e.len ∧ 7 < e.len ∧ id < 256 := by
  unfold lapicId at h
  split at h
  · rename_i hc; injection h with h; omega
  · contradiction

/-- The flags byte and the id of a CPU entry from an accepted MADT are read from
inside the mapped buffer. -/
theorem madt_lapic_reads_in_buffer (mem : List Nat) (es : List Entry)
    (h : walkMadt mem = some es) (e : Entry) (he : e ∈ es) (id : Nat)
    (hid : lapicId mem e = some id) : e.off + 7 < mem.length :=
  (madt_entries_in_buffer mem es h e he 7 (lapicId_safe mem e id hid).2.1).2

/-! ## Accepting inputs exist -/

/-- A revision-0 RSDP with a correct checksum. -/
example : RsdpValid (rsdpSignature ++ [225, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]) := by
  unfold RsdpValid; decide

/-- A region holding one enabled Local APIC entry with id 3 walks successfully,
and a zero entry length is refused. -/
example : walk [0, 8, 0, 3, 1, 0, 0, 0] 8 0 = some [⟨0, 0, 8⟩] ∧
    lapicId [0, 8, 0, 3, 1, 0, 0, 0] ⟨0, 0, 8⟩ = some 3 ∧ walk [0, 0] 2 0 = none := by
  refine ⟨by simp [walk], by decide, by simp [walk]⟩

/-
In-kernel tests should check:
* RSDP: signature, 20-byte checksum, and the 36-byte checksum when revision >= 2;
  a copy with one byte flipped is rejected (`single_byte_corruption_detected`).
* SDT: lengths below 36 or beyond the mapping are rejected (`checkSdt_sound`).
* RSDT/XSDT: only `(len - 36) / width` pointers are read (`root_entry_in_bounds`).
* MADT: a zero or one byte entry length, or an entry past the end, makes the walk
  fail instead of looping (`walk`, `walk_tiles`); at least one enabled CPU id is
  found, and the count matches the QEMU `-smp` value (`madt_entries_in_buffer`,
  `lapicId_safe`).
-/

end RunuxSpec.Acpi
