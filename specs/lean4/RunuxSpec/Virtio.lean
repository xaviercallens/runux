/-!
# Split virtqueues, block requests and network buffers

Descriptor ownership between driver and device, 16-bit ring index arithmetic,
and the shape of virtio-blk and virtio-net requests. The model is sequentially
consistent; memory barriers are a test/review obligation (end of file).
-/
namespace RunuxSpec.Virtio

/-! ## Ring indices

`avail.idx` and `used.idx` are free-running 16-bit counters.
-/

def wrap (k : Nat) : Nat := k % 65536

/-- When the queue size divides 2^16, the slot computed from the wrapped index
equals the slot of the true count, so wrap-around skips or repeats no slot. -/
theorem slot_wrap (k n : Nat) (hn : n ∣ 65536) : wrap k % n = k % n :=
  Nat.mod_mod_of_dvd k hn

/-- Number of new ring entries, computed as the driver does: `u16` wrapping
subtraction of the wrapped indices. -/
def pending (idx last : Nat) : Nat := (idx + 65536 - last) % 65536

/-- The wrapping subtraction recovers the true distance whenever fewer than
2^16 entries are outstanding. -/
theorem pending_exact (produced consumed : Nat) (h1 : consumed ≤ produced)
    (h2 : produced - consumed < 65536) :
    pending (wrap produced) (wrap consumed) = produced - consumed := by
  unfold pending wrap
  omega

/-! ## Descriptor ownership

A request is a chain: a list of descriptor ids. Every id is in exactly one of
four places. The driver may touch `free` and `used`; the device owns `avail` and
`inflight`.
-/

structure Queue where
  free : List Nat
  avail : List (List Nat)
  inflight : List (List Nat)
  used : List (List Nat)

def Queue.all (q : Queue) : List Nat :=
  q.free ++ (q.avail.flatten ++ (q.inflight.flatten ++ q.used.flatten))

def init (n : Nat) : Queue := ⟨List.range n, [], [], []⟩

inductive Step (q : Queue) : Queue → Prop
  /-- Driver takes free descriptors and publishes the chain. -/
  | submit (chain rest) : q.free = chain ++ rest → chain ≠ [] →
      Step q { q with free := rest, avail := q.avail ++ [chain] }
  /-- Device takes the oldest available chain. -/
  | fetch (c cs) : q.avail = c :: cs →
      Step q { q with avail := cs, inflight := c :: q.inflight }
  /-- Device completes any chain it holds, possibly out of order. -/
  | complete (c) : c ∈ q.inflight →
      Step q { q with inflight := q.inflight.erase c, used := q.used ++ [c] }
  /-- Driver reclaims the oldest used chain. -/
  | reclaim (c cs) : q.used = c :: cs →
      Step q { q with used := cs, free := q.free ++ c }

inductive Reachable (n : Nat) : Queue → Prop
  | init : Reachable n (init n)
  | step {q r} : Reachable n q → Step q r → Reachable n r

theorem step_perm (q r : Queue) (h : Step q r) : r.all.Perm q.all := by
  rw [List.perm_iff_count]
  intro x
  cases h with
  | submit chain rest hf _ =>
    simp only [Queue.all, hf, List.count_append, List.flatten_append, List.flatten_cons,
      List.flatten_nil, List.append_nil]
    omega
  | fetch c cs ha =>
    simp only [Queue.all, ha, List.count_append, List.flatten_cons]
    omega
  | complete c hc =>
    have hp := ((List.perm_cons_erase hc).flatten).count_eq x
    simp only [List.flatten_cons, List.count_append] at hp
    simp only [Queue.all, List.count_append, List.flatten_append, List.flatten_cons,
      List.flatten_nil, List.append_nil]
    omega
  | reclaim c cs hu =>
    simp only [Queue.all, hu, List.count_append, List.flatten_cons]
    omega

/-- No descriptor is ever lost or duplicated. -/
theorem descriptors_conserved (n : Nat) (q : Queue) (h : Reachable n q) :
    q.all.Perm (List.range n) := by
  induction h with
  | init => simp [init, Queue.all]
  | step _ hs ih => exact (step_perm _ _ hs).trans ih

/-- Ownership is exclusive: no id appears twice across the four places. -/
theorem ownership_exclusive (n : Nat) (q : Queue) (h : Reachable n q) : q.all.Nodup :=
  (descriptors_conserved n q h).nodup_iff.mpr List.nodup_range

/-- A free descriptor is never one the device can still access. -/
theorem free_not_device_owned (n : Nat) (q : Queue) (h : Reachable n q) (d : Nat)
    (hf : d ∈ q.free) : d ∉ q.avail.flatten ∧ d ∉ q.inflight.flatten := by
  have hnd := ownership_exclusive n q h
  unfold Queue.all at hnd
  have hdis := (List.nodup_append.mp hnd).2.2 d hf
  constructor <;> intro hm <;>
    exact hdis d (by simp only [List.mem_append]; simp [hm]) rfl

/-- Every descriptor id in any place indexes inside the table. -/
theorem ids_in_table (n : Nat) (q : Queue) (h : Reachable n q) (d : Nat) (hd : d ∈ q.all) :
    d < n :=
  List.mem_range.mp ((descriptors_conserved n q h).mem_iff.mp hd)

theorem chains_le_flatten (l : List (List Nat)) (h : ∀ c ∈ l, c ≠ []) :
    l.length ≤ l.flatten.length := by
  induction l with
  | nil => simp
  | cons c cs ih =>
    have hc : 0 < c.length := List.length_pos_iff.mpr (h c (by simp))
    have := ih (fun x hx => h x (by simp [hx]))
    simp only [List.length_cons, List.flatten_cons, List.length_append]
    omega

theorem chains_nonempty (n : Nat) (q : Queue) (h : Reachable n q) :
    ∀ c ∈ q.avail ++ q.inflight ++ q.used, c ≠ [] := by
  induction h with
  | init => simp [init]
  | step _ hs ih =>
    intro x hx
    apply Classical.byContradiction
    intro hne
    have hx0 : x = [] := Classical.not_not.mp hne
    cases hs with
    | submit chain rest _ hc =>
      simp only [List.mem_append, List.mem_singleton] at hx ih
      rcases hx with ((h | h) | h) | h
      · exact ih x (.inl (.inl h)) hx0
      · exact hc (h ▸ hx0)
      · exact ih x (.inl (.inr h)) hx0
      · exact ih x (.inr h) hx0
    | fetch c cs ha =>
      simp only [ha, List.mem_append, List.mem_cons] at hx ih
      rcases hx with (h | h | h) | h
      · exact ih x (.inl (.inl (.inr h))) hx0
      · exact ih x (.inl (.inl (.inl h))) hx0
      · exact ih x (.inl (.inr h)) hx0
      · exact ih x (.inr h) hx0
    | complete c hc =>
      simp only [List.mem_append, List.mem_singleton] at hx ih
      rcases hx with (h | h) | (h | h)
      · exact ih x (.inl (.inl h)) hx0
      · exact ih x (.inl (.inr (List.mem_of_mem_erase h))) hx0
      · exact ih x (.inr h) hx0
      · exact ih x (.inl (.inr (h ▸ hc))) hx0
    | reclaim c cs hu =>
      simp only [hu, List.mem_append, List.mem_cons] at hx ih
      rcases hx with (h | h) | h
      · exact ih x (.inl (.inl h)) hx0
      · exact ih x (.inl (.inr h)) hx0
      · exact ih x (.inr (.inr h)) hx0

/-- At most `n` chains are outstanding, so no ring overflows and the 16-bit
distance is unambiguous (with `pending_exact`, for `n < 65536`). -/
theorem outstanding_le_size (n : Nat) (q : Queue) (h : Reachable n q) :
    q.avail.length + q.inflight.length + q.used.length ≤ n := by
  have hne := chains_nonempty n q h
  have hlen := (descriptors_conserved n q h).length_eq
  have h1 := chains_le_flatten q.avail (fun c hc => hne c (by simp [hc]))
  have h2 := chains_le_flatten q.inflight (fun c hc => hne c (by simp [hc]))
  have h3 := chains_le_flatten q.used (fun c hc => hne c (by simp [hc]))
  simp only [Queue.all, List.length_append, List.length_range] at hlen
  omega

/-! ## Buffers and requests -/

structure Buf where
  len : Nat
  deviceWrites : Bool
deriving Repr, DecidableEq

/-- Virtio rule: all device-readable buffers precede all device-writable ones. -/
def Ordered : List Buf → Prop
  | [] => True
  | b :: bs => (b.deviceWrites = true → ∀ x ∈ bs, x.deviceWrites = true) ∧ Ordered bs

inductive BlkOp where
  | read
  | write
deriving Repr, DecidableEq

def sectorSize : Nat := 512

/-- virtio-blk chain: 16-byte header, data, 1 status byte. -/
def blkChain (op : BlkOp) (sectors : Nat) : List Buf :=
  [⟨16, false⟩, ⟨sectors * sectorSize, decide (op = .read)⟩, ⟨1, true⟩]

theorem blkChain_ordered (op : BlkOp) (k : Nat) : Ordered (blkChain op k) := by
  cases op <;> simp [blkChain, Ordered]

/-- Total bytes the device may write for a chain: the bound on `used.len`. -/
def writable : List Buf → Nat
  | [] => 0
  | b :: bs => (if b.deviceWrites then b.len else 0) + writable bs

/-- On a disk write the device may write only the status byte, never the data;
on a read it may write exactly the data and the status. -/
theorem blk_writable (k : Nat) :
    writable (blkChain .write k) = 1 ∧ writable (blkChain .read k) = k * 512 + 1 := by
  simp [blkChain, writable, sectorSize]

/-- Request admission check, written so that no addition can overflow `u64`. -/
def blkInRange (capacity sector count : Nat) : Bool :=
  decide (0 < count ∧ sector ≤ capacity ∧ count ≤ capacity - sector)

theorem blkInRange_sound (cap s k i : Nat) (h : blkInRange cap s k = true) (hi : i < k) :
    s + i < cap := by
  simp [blkInRange] at h
  omega

/-- The admission check is exact: it accepts precisely the non-empty requests
that end inside the disk. -/
theorem blkInRange_iff (cap s k : Nat) :
    blkInRange cap s k = true ↔ 0 < k ∧ s + k ≤ cap := by
  simp [blkInRange]
  omega

/-- virtio-net header length once `VIRTIO_F_VERSION_1` is negotiated. -/
def netHdr : Nat := 12

/-- Transmit chain: header then frame, both device-readable. -/
def txChain (frame : Nat) : List Buf := [⟨netHdr, false⟩, ⟨frame, false⟩]

/-- Receive buffer: one device-writable area for header and frame. -/
def rxChain (size : Nat) : List Buf := [⟨size, true⟩]

theorem net_chains (f s : Nat) :
    Ordered (txChain f) ∧ writable (txChain f) = 0 ∧
    Ordered (rxChain s) ∧ writable (rxChain s) = s := by
  simp [txChain, rxChain, Ordered, writable]

/-- Frame length of a received buffer. The device-reported `usedLen` is
untrusted and rejected if it is shorter than the header or longer than the
buffer. -/
def rxPayload (bufSize usedLen : Nat) : Option Nat :=
  if netHdr ≤ usedLen ∧ usedLen ≤ bufSize then some (usedLen - netHdr) else none

/-- Copying the accepted payload, which starts after the header, stays inside
the receive buffer. -/
theorem rxPayload_in_bounds (size used len i : Nat) (h : rxPayload size used = some len)
    (hi : i < len) : netHdr + i < size := by
  unfold rxPayload at h
  split at h
  · injection h with h; omega
  · contradiction

/-- A chain can go all the way to the used ring. -/
example : Reachable 4 ⟨[2, 3], [], [], [[0, 1]]⟩ := by
  have h1 : Reachable 4 ⟨[2, 3], [[0, 1]], [], []⟩ :=
    .step .init (.submit [0, 1] [2, 3] (by decide) (by decide))
  have h2 : Reachable 4 ⟨[2, 3], [], [[0, 1]], []⟩ := .step h1 (.fetch [0, 1] [] rfl)
  exact .step h2 (.complete [0, 1] (by simp))

/-
In-kernel tests should check:
* Queue size is a power of two no larger than the device maximum (`slot_wrap`);
  run more than 65536 requests, or start the indices near 65535, and check every
  completion (`pending_exact`).
* After any number of requests the free count returns to the queue size, and no
  id is handed out twice (`descriptors_conserved`, `ownership_exclusive`,
  `free_not_device_owned`); a used id that is out of range or not in flight is
  rejected (`ids_in_table`, the premise of `Step.complete`).
* Submission fails cleanly when the queue is full (`outstanding_le_size`).
* Block: write a pattern, read it back into a different buffer, status byte is 0,
  an out-of-range sector is refused (`blk_writable`, `blkInRange_sound`).
* Net: send a frame and receive a real reply; short or oversized `used.len` is
  refused (`rxPayload_in_bounds`).
* Not modelled: the driver needs a fence before publishing `avail.idx` and after
  reading `used.idx`.
-/

end RunuxSpec.Virtio
