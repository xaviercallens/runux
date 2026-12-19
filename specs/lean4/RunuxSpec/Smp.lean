/-!
# SMP bring-up, per-CPU stacks and the cross-CPU spinlock

CPU 0 is the bootstrap processor. Application processors (APs) are started one at
a time because they share one trampoline page and its parameter block.
-/
namespace RunuxSpec.Smp

/-! ## AP start-up -/

inductive ApState where
  | offline
  | initSent
  | sipiSent
  | trampoline
  | longMode
  | online
  | failed
deriving Repr, DecidableEq

/-- States in which an AP may still be reading the shared trampoline block. -/
def InFlight : ApState → Prop
  | .initSent | .sipiSent | .trampoline | .longMode => True
  | _ => False

abbrev Cpus := Nat → ApState

def set (s : Cpus) (c : Nat) (v : ApState) : Cpus := fun d => if d = c then v else s d

/-- The transitions the start-up code may perform. -/
inductive Step (s : Cpus) : Cpus → Prop
  | init (c) : s c = .offline → (∀ d, ¬ InFlight (s d)) → Step s (set s c .initSent)
  | sipi (c) : s c = .initSent → Step s (set s c .sipiSent)
  | enter (c) : s c = .sipiSent → Step s (set s c .trampoline)
  | long (c) : s c = .trampoline → Step s (set s c .longMode)
  | ready (c) : s c = .longMode → Step s (set s c .online)
  /-- Time-out. The CPU must be put back in INIT before this is recorded, so it
  no longer executes; it is never restarted. -/
  | timeout (c) : InFlight (s c) → Step s (set s c .failed)

inductive Reachable : Cpus → Prop
  | boot : Reachable (fun c => if c = 0 then .online else .offline)
  | step {s t} : Reachable s → Step s t → Reachable t

/-- At most one AP is between INIT and online: the trampoline block has a
single reader. -/
def OneInFlight (s : Cpus) : Prop := ∀ c d, InFlight (s c) → InFlight (s d) → c = d

theorem advance_preserves (s : Cpus) (c : Nat) (v : ApState) (h : OneInFlight s)
    (hc : InFlight (s c)) : OneInFlight (set s c v) := by
  intro a b ha hb
  have key : ∀ x, InFlight (set s c v x) → x = c := by
    intro x hx
    unfold set at hx
    split at hx
    · assumption
    · exact h x c hx hc
  rw [key a ha, key b hb]

theorem start_preserves (s : Cpus) (c : Nat) (v : ApState) (hnone : ∀ d, ¬ InFlight (s d)) :
    OneInFlight (set s c v) := by
  intro a b ha hb
  have key : ∀ x, InFlight (set s c v x) → x = c := by
    intro x hx
    unfold set at hx
    split at hx
    · assumption
    · exact absurd hx (hnone x)
  rw [key a ha, key b hb]

theorem one_in_flight (s : Cpus) (hr : Reachable s) : OneInFlight s := by
  induction hr with
  | boot =>
    intro c d hc _
    by_cases h : c = 0 <;> simp [h, InFlight] at hc
  | step _ hs ih =>
    cases hs with
    | init c _ hnone => exact start_preserves _ c _ hnone
    | sipi c h => exact advance_preserves _ _ _ ih (by simp [h, InFlight])
    | enter c h => exact advance_preserves _ _ _ ih (by simp [h, InFlight])
    | long c h => exact advance_preserves _ _ _ ih (by simp [h, InFlight])
    | ready c h => exact advance_preserves _ _ _ ih (by simp [h, InFlight])
    | timeout c h => exact advance_preserves _ _ _ ih h

/-- A CPU only becomes online from long mode (never straight from start-up). -/
theorem online_only_from_longMode (s t : Cpus) (c : Nat) (h : Step s t)
    (hbefore : s c ≠ .online) (hafter : t c = .online) : s c = .longMode := by
  cases h <;> rename_i d _ <;> unfold set at hafter <;> split at hafter <;>
    first
      | exact absurd hafter hbefore
      | (subst_vars; assumption)
      | contradiction

/-- A CPU that timed out stays failed: it is never started again. -/
theorem failed_is_permanent (s t : Cpus) (c : Nat) (h : Step s t) (hf : s c = .failed) :
    t c = .failed := by
  cases h <;> rename_i d g <;> unfold set <;> split <;>
    first
      | exact hf
      | (subst_vars; simp [hf, InFlight] at *)

/-! ## Per-CPU stacks

Layout from `base`: for each CPU, `guard` unmapped bytes then `size` stack bytes.
-/

structure StackArea where
  base : Nat
  guard : Nat
  size : Nat

def stackLo (a : StackArea) (c : Nat) : Nat := a.base + c * (a.guard + a.size) + a.guard
def stackHi (a : StackArea) (c : Nat) : Nat := stackLo a c + a.size

def InStack (a : StackArea) (c addr : Nat) : Prop := stackLo a c ≤ addr ∧ addr < stackHi a c

theorem stack_below_next (a : StackArea) (c d : Nat) (h : c < d) :
    stackHi a c + a.guard ≤ stackLo a d := by
  have h1 : (c + 1) * (a.guard + a.size) ≤ d * (a.guard + a.size) := Nat.mul_le_mul_right _ h
  rw [Nat.add_mul, Nat.one_mul] at h1
  unfold stackHi stackLo
  omega

/-- No address belongs to the stacks of two different CPUs. -/
theorem stacks_disjoint (a : StackArea) (c d addr : Nat) (hc : InStack a c addr)
    (hd : InStack a d addr) : c = d := by
  unfold InStack at hc hd
  rcases Nat.lt_trichotomy c d with h | h | h
  · have := stack_below_next a c d h; omega
  · exact h
  · have := stack_below_next a d c h; omega

/-- All stacks of `n` CPUs stay inside the reserved area. -/
theorem stack_in_area (a : StackArea) (n c addr : Nat) (hc : c < n) (h : InStack a c addr) :
    a.base ≤ addr ∧ addr < a.base + n * (a.guard + a.size) := by
  have h1 : (c + 1) * (a.guard + a.size) ≤ n * (a.guard + a.size) := Nat.mul_le_mul_right _ hc
  rw [Nat.add_mul, Nat.one_mul] at h1
  unfold InStack stackHi stackLo at h
  omega

/-! ## Spinlock

Each CPU does: atomic swap to acquire; load the shared counter; store the value
plus one; release. Steps of different CPUs interleave arbitrarily.
`completed` is a ghost count of finished increments.
-/

inductive Pc where
  | idle
  | held
  | loaded (v : Nat)
  | stored
deriving Repr, DecidableEq

structure Lock where
  locked : Bool
  pc : Nat → Pc
  counter : Nat
  completed : Nat

def setPc (s : Lock) (c : Nat) (p : Pc) : Nat → Pc := fun d => if d = c then p else s.pc d

inductive LStep (s : Lock) : Lock → Prop
  /-- Successful swap: the old value was `false`. A failed swap changes nothing. -/
  | acquire (c) : s.pc c = .idle → s.locked = false →
      LStep s { s with locked := true, pc := setPc s c .held }
  | load (c) : s.pc c = .held → LStep s { s with pc := setPc s c (.loaded s.counter) }
  | store (c v) : s.pc c = .loaded v →
      LStep s { s with pc := setPc s c .stored, counter := v + 1,
                       completed := s.completed + 1 }
  | release (c) : s.pc c = .stored → LStep s { s with locked := false, pc := setPc s c .idle }

inductive LReach : Lock → Prop
  | init : LReach ⟨false, fun _ => .idle, 0, 0⟩
  | step {s t} : LReach s → LStep s t → LReach t

structure Inv (s : Lock) : Prop where
  held_locked : ∀ c, s.pc c ≠ .idle → s.locked = true
  exclusive : ∀ c d, s.pc c ≠ .idle → s.pc d ≠ .idle → c = d
  fresh : ∀ c v, s.pc c = .loaded v → v = s.counter
  exact_count : s.counter = s.completed

/-- A step by the unique holder leaves every other CPU idle. -/
theorem others_idle {s : Lock} (h : Inv s) {c d : Nat} {p : Pc} (hc : s.pc c = p)
    (hp : p ≠ .idle) (hd : d ≠ c) : s.pc d = .idle :=
  Classical.byContradiction fun hn => hd (h.exclusive d c hn (hc ▸ hp))

theorem inv_reachable (s : Lock) (hr : LReach s) : Inv s := by
  induction hr with
  | init => exact ⟨by simp, by simp, by simp, rfl⟩
  | @step s t _ hs ih =>
    have only : ∀ (c : Nat) (p : Pc), (∀ d, d ≠ c → s.pc d = .idle) →
        ∀ a, setPc s c p a ≠ .idle → a = c := by
      intro c p ho a ha
      unfold setPc at ha
      split at ha
      · assumption
      · rename_i hne; exact absurd (ho a hne) ha
    cases hs with
    | acquire c _ hl =>
      have ho : ∀ d, d ≠ c → s.pc d = .idle := fun d _ =>
        Classical.byContradiction fun hn => by
          have := ih.held_locked d hn; simp [hl] at this
      refine ⟨fun _ _ => rfl, fun a b ha hb => ?_, fun a v ha => ?_, ih.exact_count⟩
      · rw [only c _ ho a ha, only c _ ho b hb]
      · have := only c .held ho a (by simp only at ha; rw [ha]; simp)
        subst this; simp [setPc] at ha
    | load c h =>
      have ho : ∀ d, d ≠ c → s.pc d = .idle := fun d hd => others_idle ih h (by simp) hd
      refine ⟨fun _ _ => ih.held_locked c (by simp [h]), fun a b ha hb => ?_,
        fun a v ha => ?_, ih.exact_count⟩
      · rw [only c _ ho a ha, only c _ ho b hb]
      · have := only c (.loaded s.counter) ho a (by simp only at ha; rw [ha]; simp)
        subst this
        simp [setPc] at ha
        exact ha.symm
    | store c v h =>
      have ho : ∀ d, d ≠ c → s.pc d = .idle := fun d hd => others_idle ih h (by simp) hd
      refine ⟨fun _ _ => ih.held_locked c (by simp [h]), fun a b ha hb => ?_,
        fun a w ha => ?_, ?_⟩
      · rw [only c _ ho a ha, only c _ ho b hb]
      · have := only c .stored ho a (by simp only at ha; rw [ha]; simp)
        subst this; simp [setPc] at ha
      · have h1 := ih.fresh c v h
        have h2 := ih.exact_count
        simp only; omega
    | release c h =>
      have ho : ∀ d, d ≠ c → s.pc d = .idle := fun d hd => others_idle ih h (by simp) hd
      have allIdle : ∀ a, setPc s c .idle a = .idle := by
        intro a
        unfold setPc
        split
        · rfl
        · rename_i hne; exact ho a hne
      exact ⟨fun a ha => absurd (allIdle a) ha, fun a _ ha _ => absurd (allIdle a) ha,
        fun a v ha => by simp [allIdle a] at ha, ih.exact_count⟩

/-- Two CPUs are never both inside the critical section. -/
theorem mutual_exclusion (s : Lock) (h : LReach s) (c d : Nat)
    (hc : s.pc c ≠ .idle) (hd : s.pc d ≠ .idle) : c = d :=
  (inv_reachable s h).exclusive c d hc hd

/-- Under the lock, the non-atomic load/store pair never loses an increment. -/
theorem no_lost_updates (s : Lock) (h : LReach s) : s.counter = s.completed :=
  (inv_reachable s h).exact_count

/-- The lock model can make progress: CPU 1 enters the critical section. -/
example : ∃ s, LReach s ∧ s.pc 1 = .held :=
  ⟨_, .step .init (.acquire 1 rfl rfl), by simp [setPc]⟩

/-
In-kernel tests should check:
* Each AP reports online by its own code, started one at a time with a bounded
  wait; a CPU that times out is reset and left parked (`one_in_flight`,
  `online_only_from_longMode`).
* Each CPU reads its own stack pointer; it lies in that CPU's range, ranges do
  not overlap, and lie inside the reserved area (`stacks_disjoint`,
  `stack_in_area`). Guard pages are unmapped (`stack_below_next`).
* All CPUs increment one plain (non-atomic load/store) counter under the
  spinlock at the same time; the total is exactly the number of increments
  (`no_lost_updates`, `mutual_exclusion`). The lock needs Acquire on the swap and
  Release on the unlock: this model assumes sequential consistency.
-/

end RunuxSpec.Smp
