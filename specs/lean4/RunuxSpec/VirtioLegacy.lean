/-!
# Legacy (virtio 0.9.5) PCI transport

A legacy device is driven through an I/O-port BAR. The driver gives it one
page frame number per queue, and the device computes all three ring addresses
from that number and *its own* queue size `q`. The driver must compute the same
layout, or the device writes outside the memory the driver set aside.
-/
namespace RunuxSpec.VirtioLegacy

def page : Nat := 4096

/-- Round up to the next page boundary. -/
def alignUp (n : Nat) : Nat := (n + 4095) / 4096 * 4096

theorem alignUp_ge (n : Nat) : n ≤ alignUp n := by unfold alignUp; omega
theorem alignUp_lt (n : Nat) : alignUp n < n + 4096 := by unfold alignUp; omega
theorem alignUp_aligned (n : Nat) : alignUp n % 4096 = 0 := by unfold alignUp; omega

/-! ## Ring layout, as byte offsets from the queue base -/

def descBytes (q : Nat) : Nat := 16 * q
/-- flags, idx, `q` ring entries, `used_event`. -/
def availBytes (q : Nat) : Nat := 6 + 2 * q
/-- flags, idx, `q` eight-byte entries, `avail_event`. -/
def usedBytes (q : Nat) : Nat := 6 + 8 * q

def availOff (q : Nat) : Nat := descBytes q
def usedOff (q : Nat) : Nat := alignUp (availOff q + availBytes q)
def queuePages (q : Nat) : Nat := (usedOff q + usedBytes q + 4095) / 4096

/-- Descriptor table, available ring and used ring do not overlap, the used
ring starts on a page, and everything lies inside the allocated pages. -/
theorem layout_sound (q : Nat) :
    descBytes q ≤ availOff q ∧ availOff q + availBytes q ≤ usedOff q ∧
    usedOff q % 4096 = 0 ∧ usedOff q + usedBytes q ≤ queuePages q * 4096 := by
  refine ⟨Nat.le_refl _, alignUp_ge _, alignUp_aligned _, ?_⟩
  unfold queuePages
  omega

/-- The alignment requirements of descriptors (16), available (2) and used (4). -/
theorem layout_aligned (q base : Nat) (h : base % 4096 = 0) :
    base % 16 = 0 ∧ (base + availOff q) % 2 = 0 ∧ (base + usedOff q) % 4 = 0 := by
  have := alignUp_aligned (availOff q + availBytes q)
  unfold usedOff availOff descBytes at *
  omega

/-- The page frame number written to the device denotes exactly the base, for a
page-aligned base below 2^44 (so that it fits the 32-bit register). -/
theorem pfn_exact (base : Nat) (h : base % 4096 = 0) (hb : base < 2 ^ 44) :
    base / 4096 * 4096 = base ∧ base / 4096 < 2 ^ 32 := by omega

/-- Queue sizes the driver accepts: a power of two it can fill, at most 32768.
The size is chosen by the device and cannot be reduced. -/
def sizeOk (mine q : Nat) : Prop := mine ≤ q ∧ q ∣ 32768

/-- A power of two up to 32768 divides 2^16, so slots computed from wrapped
16-bit indices are right (`Virtio.slot_wrap`). -/
theorem sizeOk_wraps (mine q : Nat) (h : sizeOk mine q) : q ∣ 65536 :=
  Nat.dvd_trans h.2 (by decide)

/-! ## Network header

Without `VIRTIO_F_VERSION_1` and `VIRTIO_NET_F_MRG_RXBUF` the header has no
`num_buffers` field. Without `VIRTIO_F_ANY_LAYOUT` it must also be a
descriptor of its own, in both directions. -/

def netHdr (modern : Bool) : Nat := if modern then 12 else 10

def rxPayload (modern : Bool) (bufSize usedLen : Nat) : Option Nat :=
  if netHdr modern ≤ usedLen ∧ usedLen ≤ bufSize then some (usedLen - netHdr modern) else none

theorem rxPayload_in_bounds (m : Bool) (size used len i : Nat)
    (h : rxPayload m size used = some len) (hi : i < len) : netHdr m + i < size := by
  unfold rxPayload at h
  split at h
  · injection h with h; omega
  · contradiction

/-- Legacy receive chain: header alone, then the frame area. It covers the
buffer exactly, so header and frame stay contiguous. -/
def rxSplit (bufSize : Nat) : Nat × Nat := (netHdr false, bufSize - netHdr false)

theorem rxSplit_covers (size : Nat) (h : netHdr false ≤ size) :
    (rxSplit size).1 + (rxSplit size).2 = size := by
  unfold rxSplit; omega

end RunuxSpec.VirtioLegacy
