import RunuxSpec.Virtio
/-!
# virtio-scsi request handling

One request is a chain: request header (device-readable), optional data out
(readable), response (writable), optional data in (writable). Legacy devices
without `ANY_LAYOUT` require header and response to be descriptors of their own.

The disk may be the boot disk, so writing is part of the model: it is allowed
only on a disk that carries the test magic.
-/
namespace RunuxSpec.VirtioScsi
open RunuxSpec.Virtio

/-- `lun[8] id[8] attr prio crn cdb[32]`. -/
def reqLen : Nat := 8 + 8 + 3 + 32
/-- `sense_len[4] residual[4] qualifier[2] status response sense[96]`. -/
def respLen : Nat := 4 + 4 + 2 + 1 + 1 + 96

inductive Data where
  | none
  | input (n : Nat)
  | output (n : Nat)

def chain : Data → List Buf
  | .none => [⟨reqLen, false⟩, ⟨respLen, true⟩]
  | .input n => [⟨reqLen, false⟩, ⟨respLen, true⟩, ⟨n, true⟩]
  | .output n => [⟨reqLen, false⟩, ⟨n, false⟩, ⟨respLen, true⟩]

theorem chain_ordered (d : Data) : Ordered (chain d) := by
  cases d <;> simp [chain, Ordered]

/-- The device may write the response, plus the data of an input request and
never the data of an output request. -/
theorem chain_writable (n : Nat) :
    writable (chain .none) = respLen ∧ writable (chain (.input n)) = respLen + n ∧
    writable (chain (.output n)) = respLen := by
  simp [chain, writable]

/-! ## Addressing -/

/-- Single-level LUN: 1, target, then the LUN in "flat space" form. -/
def lunBytes (target lun : Nat) : List Nat := [1, target, 0x40 + lun / 256, lun % 256]

def lunDecode : List Nat → Option (Nat × Nat)
  | [1, t, hi, lo] => some (t, (hi - 0x40) * 256 + lo)
  | _ => none

theorem lun_roundtrip (t l : Nat) : lunDecode (lunBytes t l) = some (t, l) := by
  simp only [lunBytes, lunDecode, Option.some.injEq, Prod.mk.injEq, true_and]
  omega

/-- The bytes fit for targets below 256 and LUNs below 16384. -/
theorem lun_bytes_fit (t l : Nat) (ht : t < 256) (hl : l < 16384) :
    ∀ b ∈ lunBytes t l, b < 256 := by
  simp [lunBytes]; omega

/-! ## Commands -/

/-- Big-endian 32 bits, as in CDBs and READ CAPACITY data. -/
def be32 (x : Nat) : List Nat :=
  [x / 16777216 % 256, x / 65536 % 256, x / 256 % 256, x % 256]

def unbe32 : List Nat → Nat
  | [a, b, c, d] => a * 16777216 + b * 65536 + c * 256 + d
  | _ => 0

theorem be32_roundtrip (x : Nat) (h : x < 2 ^ 32) : unbe32 (be32 x) = x := by
  simp only [be32, unbe32]; omega

/-- READ CAPACITY(10) reports the last block and the block size. All ones means
the disk needs the 16-byte command, which the driver refuses, as it does any
block size but 512. -/
def capacity (last blockSize : Nat) : Option Nat :=
  if last < 0xFFFFFFFF ∧ blockSize = 512 then some (last + 1) else none

/-- Every admitted sector number fits the 32-bit LBA of READ(10)/WRITE(10). -/
theorem admitted_lba_fits (last bs cap s k i : Nat) (hc : capacity last bs = some cap)
    (h : blkInRange cap s k = true) (hi : i < k) : s + i < 2 ^ 32 := by
  have := blkInRange_sound cap s k i h hi
  unfold capacity at hc
  split at hc
  · injection hc with hc; omega
  · contradiction

/-! ## Responses -/

/-- `response` is the transport's verdict, `status` the SCSI one; a non-zero
residual means part of the data was not transferred. -/
def accepted (response status residual : Nat) : Bool :=
  decide (response = 0 ∧ status = 0 ∧ residual = 0)

theorem accepted_iff (r s res : Nat) : accepted r s res = true ↔ r = 0 ∧ s = 0 ∧ res = 0 := by
  simp [accepted]

/-! ## Write protection -/

structure Disk where
  /-- Sector 0 was read by this driver and starts with the test magic. -/
  testMagic : Bool
  capacity : Nat

def writeAllowed (d : Disk) (sector count : Nat) : Bool :=
  d.testMagic && blkInRange d.capacity sector count

/-- A disk without the magic, such as a boot disk with its partition tables, is
never written. -/
theorem no_magic_no_write (d : Disk) (h : d.testMagic = false) (s k : Nat) :
    writeAllowed d s k = false := by
  simp [writeAllowed, h]

theorem write_sound (d : Disk) (s k : Nat) (h : writeAllowed d s k = true) :
    d.testMagic = true ∧ 0 < k ∧ s + k ≤ d.capacity := by
  simp only [writeAllowed, Bool.and_eq_true] at h
  exact ⟨h.1, (blkInRange_iff _ _ _).mp h.2⟩

/-
In-kernel tests should check:
* INQUIRY, READ CAPACITY, READ and (test disk only) WRITE on a real device;
  more than 65536 requests (`Virtio.pending_exact`).
* A write to a disk without the magic is refused before any request
  (`no_magic_no_write`).
* Sectors past the capacity are refused (`admitted_lba_fits`).
-/

end RunuxSpec.VirtioScsi
