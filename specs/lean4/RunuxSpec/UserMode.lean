/-!
# User mode: ring 3, system-call entry, user memory protection, fault isolation

The model assumes `CR0.WP = 1` (supervisor writes honour read-only pages), which
copy-on-write relies on, and no-execute enabled.
-/

namespace RunuxSpec.UserMode

/-! ## Address layout and page permissions -/

/-- Virtual layout: the kernel lives below `kernelEnd`, user space in
`[userBase, userTop)`, which stays in the lower canonical half. -/
structure Layout where
  kernelEnd : Nat
  userBase  : Nat
  userTop   : Nat
  kernel_below_user : kernelEnd ≤ userBase
  user_canonical    : userTop ≤ 2 ^ 47

inductive Cpl where
  | ring0
  | ring3
  deriving DecidableEq, Repr

inductive Access where
  | read
  | write
  | exec
  deriving DecidableEq, Repr

structure Pte where
  frame      : Nat
  user       : Bool
  writable   : Bool
  executable : Bool

/-- A page table maps a virtual page number to an entry, if present. -/
abbrev PageTable := Nat → Option Pte

/-- The permission check the MMU performs. -/
def permits (c : Cpl) (a : Access) (e : Pte) : Bool :=
  (c == .ring0 || e.user) &&
  (match a with
   | .read => true
   | .write => e.writable
   | .exec => e.executable)

/-- The physical frame reached by an access, or `none` for a page fault. -/
def translate (pt : PageTable) (c : Cpl) (a : Access) (vpn : Nat) : Option Nat :=
  match pt vpn with
  | none => none
  | some e => if permits c a e then some e.frame else none

/-- Isolation invariant: no user-accessible entry reaches a kernel frame. -/
def Isolated (pt : PageTable) (kernelFrame : Nat → Prop) : Prop :=
  ∀ vpn e, pt vpn = some e → e.user = true → ¬ kernelFrame e.frame

theorem user_never_reaches_kernel_frame
    (pt : PageTable) (kf : Nat → Prop) (h : Isolated pt kf)
    (a : Access) (vpn f : Nat) (ht : translate pt .ring3 a vpn = some f) :
    ¬ kf f := by
  unfold translate at ht
  split at ht
  · cases ht
  · rename_i e he
    split at ht
    · rename_i hp
      cases ht
      have hu : e.user = true := by
        simp [permits] at hp
        exact hp.1
      exact h vpn e he hu
    · cases ht

/-- Install a user mapping. -/
def mapUser (pt : PageTable) (vpn frame : Nat) (w x : Bool) : PageTable :=
  fun v => if v = vpn then some ⟨frame, true, w, x⟩ else pt v

/-- Mapping a non-kernel frame keeps the address space isolated. -/
theorem mapUser_preserves_isolated
    (pt : PageTable) (kf : Nat → Prop) (h : Isolated pt kf)
    (vpn frame : Nat) (w x : Bool) (hf : ¬ kf frame) :
    Isolated (mapUser pt vpn frame w x) kf := by
  intro v e he hu
  unfold mapUser at he
  split at he
  · cases he
    exact hf
  · exact h v e he hu

/-! ## Validating user pointers (`copy_from_user` / `copy_to_user`) -/

/-- The overflow-free check the kernel must perform on 64-bit words. -/
def rangeOk (userBase userTop ptr len : UInt64) : Bool :=
  decide (userBase ≤ ptr) && decide (ptr ≤ userTop) && decide (len ≤ userTop - ptr)

/-- `rangeOk` means what it should in unbounded arithmetic. -/
theorem rangeOk_iff (base top ptr len : UInt64) :
    rangeOk base top ptr len = true ↔
      base.toNat ≤ ptr.toNat ∧ ptr.toNat + len.toNat ≤ top.toNat := by
  simp only [rangeOk, Bool.and_eq_true, decide_eq_true_eq, UInt64.le_iff_toNat_le]
  constructor
  · intro ⟨⟨h1, h2⟩, h3⟩
    rw [UInt64.toNat_sub_of_le _ _ (UInt64.le_iff_toNat_le.mpr h2)] at h3
    exact ⟨h1, by omega⟩
  · intro ⟨h1, h2⟩
    have h3 : ptr.toNat ≤ top.toNat := by omega
    refine ⟨⟨h1, h3⟩, ?_⟩
    rw [UInt64.toNat_sub_of_le _ _ (UInt64.le_iff_toNat_le.mpr h3)]
    omega

/-- The tempting check `ptr + len ≤ userTop` is unsound: the sum wraps. -/
theorem wrapping_check_is_unsound :
    ∃ top ptr len : UInt64,
      ptr + len ≤ top ∧ ¬ ptr.toNat + len.toNat ≤ top.toNat :=
  ⟨0x1000, 0xFFFFFFFFFFFFFFF0, 0x20, by decide, by decide⟩

def pageSize : Nat := 4096

/-- Every page from the first to the last byte is mapped for user access. -/
def PagesOk (pt : PageTable) (a : Access) (ptr len : Nat) : Prop :=
  0 < len →
    ∀ vpn, ptr / pageSize ≤ vpn → vpn ≤ (ptr + len - 1) / pageSize →
      (translate pt .ring3 a vpn).isSome = true

/-- Checking the covering pages is enough for every byte of the buffer. -/
theorem checked_pages_cover_buffer
    (pt : PageTable) (a : Access) (ptr len i : Nat)
    (h : PagesOk pt a ptr len) (hi : i < len) :
    (translate pt .ring3 a ((ptr + i) / pageSize)).isSome = true :=
  h (by omega) _ (Nat.div_le_div_right (by omega))
    (Nat.div_le_div_right (by omega))

/-- A validated buffer in an isolated address space never touches kernel memory,
even though the kernel performs the copy: every byte has a translation, and that
frame is not a kernel frame. -/
theorem validated_copy_avoids_kernel
    (pt : PageTable) (kf : Nat → Prop) (a : Access) (ptr len i : Nat)
    (hiso : Isolated pt kf) (h : PagesOk pt a ptr len) (hi : i < len) :
    ∃ f, translate pt .ring3 a ((ptr + i) / pageSize) = some f ∧ ¬ kf f := by
  have hs := checked_pages_cover_buffer pt a ptr len i h hi
  cases hf : translate pt .ring3 a ((ptr + i) / pageSize) with
  | none => rw [hf] at hs; cases hs
  | some f => exact ⟨f, rfl, user_never_reaches_kernel_frame pt kf hiso a _ f hf⟩

/-! ## System-call entry and return -/

structure CpuState where
  cpl : Cpl
  rip : Nat
  rsp : Nat

structure EntryConfig where
  /-- The only kernel address user code can enter through a system call. -/
  syscallEntry : Nat
  kernelStackTop : Nat

/-- `syscall` / `int 0x80` from ring 3. The user's stack pointer is discarded. -/
def syscallEnter (cfg : EntryConfig) (_ : CpuState) : CpuState :=
  ⟨.ring0, cfg.syscallEntry, cfg.kernelStackTop⟩

/-- Return to user mode. Refused unless the target lies in user space; a
non-canonical `rip` given to `sysret` would fault while still in ring 0. -/
def sysReturn (l : Layout) (rip rsp : Nat) : Option CpuState :=
  if l.userBase ≤ rip ∧ rip < l.userTop ∧ rsp ≤ l.userTop then
    some ⟨.ring3, rip, rsp⟩
  else
    none

theorem sysReturn_safe (l : Layout) (rip rsp : Nat) (s : CpuState)
    (h : sysReturn l rip rsp = some s) :
    s.cpl = .ring3 ∧ l.kernelEnd ≤ s.rip ∧ s.rip < 2 ^ 47 := by
  unfold sysReturn at h
  split at h
  · rename_i hc
    cases h
    have h1 := l.kernel_below_user
    have h2 := l.user_canonical
    exact ⟨rfl, show l.kernelEnd ≤ rip by omega, show rip < 2 ^ 47 by omega⟩
  · cases h

/-! ## Fault isolation -/

inductive Status where
  | ready
  | running
  | killed
  deriving DecidableEq, Repr

structure Kernel where
  status   : Nat → Status
  current  : Nat
  panicked : Bool
  kmem     : Nat → Nat

/-- An exception: from ring 3 it kills only the current process; from ring 0
(with no recovery point) it is a kernel panic. -/
def onFault (k : Kernel) : Cpl → Kernel
  | .ring3 => { k with status := fun p => if p = k.current then .killed else k.status p }
  | .ring0 => { k with panicked := true }

theorem user_fault_is_contained (k : Kernel) :
    (onFault k .ring3).status k.current = .killed ∧
    (onFault k .ring3).panicked = k.panicked ∧
    (onFault k .ring3).kmem = k.kmem ∧
    ∀ p, p ≠ k.current → (onFault k .ring3).status p = k.status p := by
  refine ⟨by simp [onFault], rfl, rfl, ?_⟩
  intro p hp
  simp [onFault, hp]

/-- Scheduling may only select a ready process. -/
def schedule (k : Kernel) (next : Nat) : Option Kernel :=
  if k.status next = .ready then
    some { k with current := next,
                  status := fun p => if p = next then .running else k.status p }
  else
    none

/-- A killed process is never resumed. -/
theorem killed_never_scheduled (k : Kernel) (p : Nat) (h : k.status p = .killed) :
    schedule k p = none := by
  simp [schedule, h]

theorem killed_stays_killed (k k' : Kernel) (p n : Nat)
    (h : k.status p = .killed) (hs : schedule k n = some k') :
    k'.status p = .killed := by
  unfold schedule at hs
  split at hs
  · rename_i hn
    cases hs
    by_cases hp : p = n
    · subst hp
      rw [h] at hn
      cases hn
    · simp [hp, h]
  · cases hs

/-- The process that faulted cannot be picked again. -/
theorem faulted_process_not_rescheduled (k : Kernel) :
    schedule (onFault k .ring3) k.current = none :=
  killed_never_scheduled _ _ (user_fault_is_contained k).1

/-! ## The hypotheses are satisfiable -/

/-- Frames below 256 are the kernel's; one user page maps frame 300. -/
example :
    let pt := mapUser (fun _ => none) 0x40000 300 true false
    Isolated pt (fun f => f < 256) ∧ PagesOk pt .write 0x40000000 4096 ∧
      translate pt .ring3 .write 0x40000 = some 300 := by
  refine ⟨mapUser_preserves_isolated _ _ (fun _ _ h => by cases h) _ _ _ _ (by decide), ?_, rfl⟩
  intro _ vpn h1 h2
  have : vpn = 0x40000 := by unfold pageSize at h1 h2; omega
  subst this
  rfl

end RunuxSpec.UserMode

/-
In-kernel tests to write:
* C40: code observes CPL 3 (`CS & 3 = 3`) and control returns to the kernel.
* C41: a ring-3 system call enters at the registered entry on the kernel stack
  (`syscallEnter`: a garbage user `rsp` must not matter);
  return refuses a kernel or non-canonical `rip` (`sysReturn_safe`).
* C42: ring-3 read and write of a kernel page fault (`user_never_reaches_kernel_frame`);
  syscalls reject kernel pointers, `ptr+len` wrap-around (`rangeOk_iff`) and
  buffers whose second page is unmapped (`checked_pages_cover_buffer`).
* C44: a faulting user program is killed and not rescheduled, the kernel and other
  processes continue (`user_fault_is_contained`, `killed_never_scheduled`).
-/
