/-!
# Deferred execution: software timers and a work queue

Timers are armed for an absolute tick and run from the timer interrupt. Work
items are queued (possibly from interrupt context) and run later by a worker
thread, in FIFO order; an item already pending is not queued twice.
-/

namespace RunuxSpec.Deferred

/-! ## Timers -/

structure Timer where
  id       : Nat
  deadline : Nat
  /-- 0 for a one-shot timer. -/
  period   : Nat

def due (now : Nat) (t : Timer) : Bool := decide (t.deadline ≤ now)

/-- The next deadline of a periodic timer that fired at `now`: one period after
the previous deadline, but never in the past. -/
def rearm (now : Nat) (t : Timer) : Timer :=
  { t with deadline := max (t.deadline + t.period) (now + 1) }

def cancel (ts : List Timer) (id : Nat) : List Timer := ts.filter (fun t => t.id != id)

def fired (now : Nat) (ts : List Timer) : List Timer := ts.filter (due now)

/-- The timers still armed after the tick `now`. -/
def remaining (now : Nat) (ts : List Timer) : List Timer :=
  ts.filter (fun t => !due now t) ++
    ((fired now ts).filter (fun t => t.period != 0)).map (rearm now)

theorem never_fires_early (now : Nat) (ts : List Timer) :
    ∀ t ∈ fired now ts, t.deadline ≤ now := by
  intro t ht
  simpa [fired, due] using (List.mem_filter.mp ht).2

theorem due_timer_fires (now : Nat) (ts : List Timer) (t : Timer)
    (h : t ∈ ts) (hd : t.deadline ≤ now) : t ∈ fired now ts :=
  List.mem_filter.mpr ⟨h, by simpa [due] using hd⟩

theorem cancelled_never_fires (now id : Nat) (ts : List Timer) :
    ∀ t ∈ fired now (cancel ts id), t.id ≠ id := by
  intro t ht
  have h := (List.mem_filter.mp (List.mem_filter.mp ht).1).2
  simpa using h

/-- Nothing left armed is due: a timer fires at most once per tick. -/
theorem nothing_due_remains (now : Nat) (ts : List Timer) :
    ∀ t ∈ remaining now ts, now < t.deadline := by
  intro t ht
  rcases List.mem_append.mp ht with h | h
  · have := (List.mem_filter.mp h).2
    simp [due] at this
    exact this
  · obtain ⟨o, _, rfl⟩ := List.mem_map.mp h
    show now < max (o.deadline + o.period) (now + 1)
    omega

/-! ## Work queue -/

def enqueue (q : List Nat) (w : Nat) : List Nat := if w ∈ q then q else q ++ [w]

theorem enqueue_nodup {q : List Nat} (h : q.Nodup) (w : Nat) : (enqueue q w).Nodup := by
  unfold enqueue
  split
  · exact h
  · rename_i hw
    rw [List.nodup_append]
    refine ⟨h, by simp, ?_⟩
    intro a ha b hb hab
    simp at hb
    subst hab hb
    exact hw ha

theorem enqueue_pends (q : List Nat) (w : Nat) : w ∈ enqueue q w := by
  unfold enqueue
  split
  · assumption
  · simp

/-- Earlier items keep their positions: execution order is queueing order. -/
theorem enqueue_keeps_order (q : List Nat) (w : Nat) : q <+: enqueue q w := by
  unfold enqueue
  split
  · exact List.prefix_refl q
  · exact List.prefix_append q [w]

end RunuxSpec.Deferred

/-
In-kernel tests to write:
* C25: timers fire from the timer interrupt, never before their deadline
  (`never_fires_early`), in deadline order; a cancelled timer never fires
  (`cancelled_never_fires`); a periodic timer fires once per period.
* C26: work queued from a timer callback runs in a worker thread with
  interrupts enabled, in queueing order (`enqueue_keeps_order`); a pending item
  is not queued twice (`enqueue_nodup`); the worker may sleep.
-/
