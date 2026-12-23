/-!
# Processes: `fork` with copy-on-write, frame reference counts, signals

Memory is modelled as a list of page mappings, a reference count per frame and
the contents of each frame. The invariant `Inv` is preserved by every operation.
-/

namespace RunuxSpec.Process

/-! ## Mappings and reference counts -/

structure Mapping where
  pid      : Nat
  vpn      : Nat
  frame    : Nat
  writable : Bool
  /-- Logically writable, but shared: a write fault must copy. -/
  cow      : Bool

structure Mem where
  maps : List Mapping
  rc   : Nat → Nat
  data : Nat → Nat

def key (m : Mapping) : Nat × Nat := (m.pid, m.vpn)

def refs (ms : List Mapping) (f : Nat) : Nat := ms.countP (fun m => m.frame == f)

structure Inv (s : Mem) : Prop where
  /-- One mapping per (process, page). -/
  unique    : (s.maps.map key).Nodup
  /-- The stored count equals the number of mappings; `rc = 0` means free. -/
  counted   : ∀ f, s.rc f = refs s.maps f
  /-- A hardware-writable frame is mapped exactly once. -/
  exclusive : ∀ m ∈ s.maps, m.writable = true → refs s.maps m.frame = 1

theorem free_frame_is_unmapped {s : Mem} (h : Inv s) {f : Nat} (hf : s.rc f = 0) :
    ∀ m ∈ s.maps, m.frame ≠ f := by
  intro m hm heq
  rw [h.counted] at hf
  unfold refs at hf
  rw [List.countP_eq_zero] at hf
  exact hf m hm (by simp [heq])

private theorem two_le_countP {α} (p : α → Bool) (xs : List α) (a b : α)
    (ha : a ∈ xs) (hb : b ∈ xs) (hne : a ≠ b) (pa : p a = true) (pb : p b = true) :
    2 ≤ xs.countP p := by
  induction xs with
  | nil => cases ha
  | cons x xs ih =>
    rw [List.countP_cons]
    rcases List.mem_cons.mp ha with rfl | ha'
    · rcases List.mem_cons.mp hb with rfl | hb'
      · exact absurd rfl hne
      · have : 0 < xs.countP p := List.countP_pos_iff.mpr ⟨b, hb', pb⟩
        rw [ite_eq_left pa]; omega
    · rcases List.mem_cons.mp hb with rfl | hb'
      · have : 0 < xs.countP p := List.countP_pos_iff.mpr ⟨a, ha', pa⟩
        rw [ite_eq_left pb]; omega
      · have := ih ha' hb'
        omega

/-! ## `fork` -/

/-- Make a mapping read-only, remembering that it may be copied on write. -/
def share (m : Mapping) : Mapping :=
  { m with writable := false, cow := m.writable || m.cow }

def childOf (child : Nat) (m : Mapping) : Mapping := { share m with pid := child }

def ofPid (ms : List Mapping) (p : Nat) : List Mapping := ms.filter (fun m => m.pid == p)

def shareIf (p : Nat) (m : Mapping) : Mapping := if m.pid = p then share m else m

def fork (s : Mem) (parent child : Nat) : Mem :=
  { maps := s.maps.map (shareIf parent) ++ (ofPid s.maps parent).map (childOf child)
    rc := fun f => s.rc f + refs (ofPid s.maps parent) f
    data := s.data }

private theorem refs_shareIf (ms : List Mapping) (p f : Nat) :
    refs (ms.map (shareIf p)) f = refs ms f := by
  unfold refs
  rw [List.countP_map]
  apply List.countP_congr
  intro m _
  by_cases hm : m.pid = p <;> simp [shareIf, share, hm]

private theorem refs_childOf (ms : List Mapping) (c f : Nat) :
    refs (ms.map (childOf c)) f = refs ms f := by
  unfold refs
  rw [List.countP_map]
  rfl

theorem fork_preserves_inv {s : Mem} (h : Inv s) (parent child : Nat)
    (fresh : ∀ m ∈ s.maps, m.pid ≠ child) : Inv (fork s parent child) := by
  refine ⟨?_, ?_, ?_⟩
  · have e1 : (s.maps.map (shareIf parent)).map key = s.maps.map key := by
      rw [List.map_map]
      apply List.map_congr_left
      intro m _
      unfold Function.comp shareIf share key
      split <;> rfl
    have e2 : ((ofPid s.maps parent).map (childOf child)).map key
        = ((ofPid s.maps parent).map key).map (fun k => (child, k.2)) := by
      rw [List.map_map, List.map_map]
      rfl
    show ((s.maps.map (shareIf parent)
      ++ (ofPid s.maps parent).map (childOf child)).map key).Nodup
    rw [List.map_append, e1, e2, List.nodup_append]
    refine ⟨h.unique, ?_, ?_⟩
    · have sub : ((ofPid s.maps parent).map key).Nodup :=
        List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) h.unique
      have hpid : ∀ k ∈ (ofPid s.maps parent).map key, k.1 = parent := by
        intro k hk
        obtain ⟨m, hm, rfl⟩ := List.mem_map.mp hk
        unfold ofPid at hm
        simpa [key] using (List.mem_filter.mp hm).2
      unfold List.Nodup at sub ⊢
      rw [List.pairwise_map]
      refine List.Pairwise.imp_of_mem ?_ sub
      intro a b ha hb hab heq
      apply hab
      have h2 : a.2 = b.2 := (Prod.mk.inj heq).2
      exact Prod.ext ((hpid a ha).trans (hpid b hb).symm) h2
    · intro a ha b hb heq
      obtain ⟨m, hm, rfl⟩ := List.mem_map.mp ha
      obtain ⟨k, _, rfl⟩ := List.mem_map.mp hb
      exact fresh m hm (Prod.mk.inj heq).1
  · intro f
    show s.rc f + refs (ofPid s.maps parent) f = refs (s.maps.map (shareIf parent)
      ++ (ofPid s.maps parent).map (childOf child)) f
    unfold refs
    rw [List.countP_append]
    have a := refs_shareIf s.maps parent f
    have b := refs_childOf (ofPid s.maps parent) child f
    unfold refs at a b
    rw [a, b, h.counted]
    rfl
  · intro m hm hw
    change m ∈ s.maps.map (shareIf parent)
      ++ (ofPid s.maps parent).map (childOf child) at hm
    rcases List.mem_append.mp hm with hm | hm
    · obtain ⟨o, ho, rfl⟩ := List.mem_map.mp hm
      unfold shareIf at hw ⊢
      split at hw
      · cases hw
      · rename_i hp
        rw [ite_eq_right hp]
        have one := h.exclusive o ho hw
        have none : refs (ofPid s.maps parent) o.frame = 0 := by
          unfold refs
          rw [List.countP_eq_zero]
          intro x hx hf
          unfold ofPid at hx
          have ⟨hx, hxp⟩ := List.mem_filter.mp hx
          have hne : o ≠ x := by
            intro e; subst e; exact hp (by simpa using hxp)
          have := two_le_countP (fun m => m.frame == o.frame) s.maps o x ho hx hne
            (by simp) hf
          unfold refs at one
          omega
        show refs (s.maps.map (shareIf parent)
          ++ (ofPid s.maps parent).map (childOf child)) o.frame = 1
        unfold refs
        rw [List.countP_append]
        have a := refs_shareIf s.maps parent o.frame
        have b := refs_childOf (ofPid s.maps parent) child o.frame
        unfold refs at a b one none
        rw [a, b]
        omega
    · obtain ⟨o, _, rfl⟩ := List.mem_map.mp hm
      cases hw

/-- After `fork` neither parent nor child can write any of the parent's pages
without faulting first. -/
theorem fork_leaves_no_writable_page (s : Mem) (parent child : Nat)
    (fresh : ∀ m ∈ s.maps, m.pid ≠ child) :
    ∀ m ∈ (fork s parent child).maps, m.pid = parent ∨ m.pid = child →
      m.writable = false := by
  intro m hm hp
  change m ∈ s.maps.map (shareIf parent)
      ++ (ofPid s.maps parent).map (childOf child) at hm
  rcases List.mem_append.mp hm with hm | hm
  · obtain ⟨o, ho, rfl⟩ := List.mem_map.mp hm
    unfold shareIf at hp ⊢
    split
    · rfl
    · rename_i hne
      rw [ite_eq_right hne] at hp
      rcases hp with hp | hp
      · exact absurd hp hne
      · exact absurd hp (fresh o ho)
  · obtain ⟨o, _, rfl⟩ := List.mem_map.mp hm
    rfl

/-! ## Copy-on-write fault

The faulting mapping `m` sits at some position `pre ++ m :: post`. -/

/-- Sole owner: just restore write permission. -/
def cowReuse (s : Mem) (pre post : List Mapping) (m : Mapping) : Mem :=
  { s with maps := pre ++ { m with writable := true, cow := false } :: post }

/-- Shared: copy into the free frame `g` and drop one reference to the old one. -/
def cowCopy (s : Mem) (pre post : List Mapping) (m : Mapping) (g : Nat) : Mem :=
  { maps := pre ++ { m with frame := g, writable := true, cow := false } :: post
    rc := fun f => if f = g then 1 else if f = m.frame then s.rc f - 1 else s.rc f
    data := fun f => if f = g then s.data m.frame else s.data f }

theorem cowReuse_preserves_inv {s : Mem} (h : Inv s) (pre post : List Mapping) (m : Mapping)
    (hs : s.maps = pre ++ m :: post) (sole : s.rc m.frame = 1) :
    Inv (cowReuse s pre post m) := by
  have same : ∀ f, refs (pre ++ { m with writable := true, cow := false } :: post) f
      = refs s.maps f := by
    intro f
    rw [hs]
    simp [refs, List.countP_append, List.countP_cons]
  refine ⟨?_, ?_, ?_⟩
  · have u := h.unique
    rw [hs] at u
    simpa [cowReuse, key] using u
  · intro f
    exact (h.counted f).trans (same f).symm
  · intro x hx hw
    refine (same x.frame).trans ?_
    change x ∈ pre ++ { m with writable := true, cow := false } :: post at hx
    rcases List.mem_append.mp hx with hx | hx
    · exact h.exclusive x (by rw [hs]; exact List.mem_append_left _ hx) hw
    · rcases List.mem_cons.mp hx with rfl | hx
      · show refs s.maps m.frame = 1
        rw [← h.counted]; exact sole
      · exact h.exclusive x
          (by rw [hs]; exact List.mem_append_right _ (List.mem_cons_of_mem _ hx)) hw

theorem cowCopy_preserves_inv {s : Mem} (h : Inv s) (pre post : List Mapping) (m : Mapping)
    (g : Nat) (hs : s.maps = pre ++ m :: post) (free : s.rc g = 0) :
    Inv (cowCopy s pre post m g) := by
  have hmem : m ∈ s.maps := by rw [hs]; simp
  have hne : m.frame ≠ g := free_frame_is_unmapped h free m hmem
  have gfree : refs s.maps g = 0 := by rw [← h.counted]; exact free
  rw [hs] at gfree
  simp [refs, List.countP_append, hne] at gfree
  have counted : ∀ f, (cowCopy s pre post m g).rc f
      = refs (cowCopy s pre post m g).maps f := by
    intro f
    show (if f = g then 1 else if f = m.frame then s.rc f - 1 else s.rc f) = refs (pre ++ { m with frame := g, writable := true, cow := false } :: post) f
    have old := h.counted f
    rw [hs] at old
    simp only [refs, List.countP_append, List.countP_cons] at old ⊢
    by_cases hg : f = g
    · subst hg
      have a : pre.countP (fun x => x.frame == f) = 0 := by
        rw [List.countP_eq_zero]; intro x hx; simpa using gfree.1 x hx
      have b : post.countP (fun x => x.frame == f) = 0 := by
        rw [List.countP_eq_zero]; intro x hx; simpa using gfree.2 x hx
      simp [a, b]
    · have hg' : ¬ g = f := fun e => hg e.symm
      by_cases hm : f = m.frame
      · subst hm
        rw [ite_eq_right hg, ite_eq_left rfl, old]
        simp [hg']
      · have hm' : ¬ m.frame = f := fun e => hm e.symm
        rw [ite_eq_right hg, ite_eq_right hm, old]
        simp [hg', hm']
  refine ⟨?_, counted, ?_⟩
  · have u := h.unique
    rw [hs] at u
    simpa [cowCopy, key] using u
  · intro x hx hw
    rw [← counted]
    show (if x.frame = g then 1 else if x.frame = m.frame then s.rc x.frame - 1
      else s.rc x.frame) = 1
    by_cases hg : x.frame = g
    · simp [hg]
    · rw [ite_eq_right hg]
      have old : x ∈ pre ∨ x ∈ post := by
        change x ∈ pre ++ { m with frame := g, writable := true, cow := false } :: post at hx
        rcases List.mem_append.mp hx with hx | hx
        · exact Or.inl hx
        · rcases List.mem_cons.mp hx with rfl | hx
          · exact absurd rfl hg
          · exact Or.inr hx
      have hxm : x ∈ s.maps := by
        rw [hs]
        rcases old with o | o
        · exact List.mem_append_left _ o
        · exact List.mem_append_right _ (List.mem_cons_of_mem _ o)
      have one := h.exclusive x hxm hw
      have diff : x.frame ≠ m.frame := by
        intro e
        rw [hs] at one
        have : 0 < (pre ++ post).countP (fun y => y.frame == x.frame) :=
          List.countP_pos_iff.mpr ⟨x, List.mem_append.mpr old, by simp⟩
        simp only [refs, List.countP_append, List.countP_cons] at one this
        simp [e] at one this
        omega
      rw [ite_eq_right diff, h.counted]
      exact one

/-- The private copy starts with the shared page's contents, and the shared
frame is left unchanged for the other owners. -/
theorem cowCopy_contents (s : Mem) (pre post : List Mapping) (m : Mapping) (g : Nat)
    (hne : m.frame ≠ g) :
    (cowCopy s pre post m g).data g = s.data m.frame ∧
    (cowCopy s pre post m g).data m.frame = s.data m.frame := by
  simp [cowCopy, hne]

/-! ## Writes are private -/

/-- A hardware write through mapping `m`. -/
def store (s : Mem) (m : Mapping) (v : Nat) : Mem :=
  { s with data := fun f => if f = m.frame then v else s.data f }

/-- Writing through a writable mapping is invisible through every other mapping.
With `fork_preserves_inv` this is parent/child divergence. -/
theorem store_is_private {s : Mem} (h : Inv s) {m n : Mapping} (v : Nat)
    (hm : m ∈ s.maps) (hw : m.writable = true) (hn : n ∈ s.maps) (hne : m ≠ n) :
    (store s m v).data n.frame = s.data n.frame := by
  have diff : n.frame ≠ m.frame := by
    intro e
    have one := h.exclusive m hm hw
    have := two_le_countP (fun x => x.frame == m.frame) s.maps m n hm hn hne
      (by simp) (by simp [e])
    unfold refs at one
    omega
  simp [store, diff]

/-! ## Process exit -/

def exit (s : Mem) (p : Nat) : Mem :=
  { maps := s.maps.filter (fun m => !(m.pid == p))
    rc := fun f => s.rc f - refs (ofPid s.maps p) f
    data := s.data }

private theorem refs_split (ms : List Mapping) (p f : Nat) :
    refs ms f = refs (ofPid ms p) f + refs (ms.filter (fun m => !(m.pid == p))) f := by
  unfold refs ofPid
  induction ms with
  | nil => rfl
  | cons x xs ih =>
    by_cases hp : x.pid = p <;>
      simp [hp, List.countP_cons] at ih ⊢ <;> omega

theorem exit_preserves_inv {s : Mem} (h : Inv s) (p : Nat) : Inv (exit s p) := by
  refine ⟨?_, ?_, ?_⟩
  · exact List.Nodup.sublist (List.Sublist.map _ List.filter_sublist) h.unique
  · intro f
    show s.rc f - refs (ofPid s.maps p) f = refs (s.maps.filter _) f
    have := refs_split s.maps p f
    rw [h.counted]
    omega
  · intro m hm hw
    change m ∈ s.maps.filter _ at hm
    have hm' := (List.mem_filter.mp hm).1
    have one := h.exclusive m hm' hw
    have le : refs (s.maps.filter (fun m => !(m.pid == p))) m.frame ≤ refs s.maps m.frame :=
      List.Sublist.countP_le List.filter_sublist
    have pos : 0 < refs (s.maps.filter (fun m => !(m.pid == p))) m.frame :=
      List.countP_pos_iff.mpr ⟨m, hm, by simp⟩
    show refs (s.maps.filter _) m.frame = 1
    omega

/-! ## Signals -/

def SIGKILL : Nat := 9

structure Context where
  rip : Nat
  rsp : Nat
  cpl : Nat

structure Proc where
  alive   : Bool
  ctx     : Context
  handler : Nat → Option Nat
  pending : List Nat
  /-- Context saved while a handler runs. -/
  saved   : Option Context

/-- Deliver one signal on return to user mode. No nesting: while a handler runs,
catchable signals stay pending. -/
def deliver (p : Proc) (sig : Nat) : Proc :=
  if sig = SIGKILL then { p with alive := false }
  else match p.saved with
    | some _ => { p with pending := sig :: p.pending }
    | none =>
      match p.handler sig with
      | some h => { p with ctx := { p.ctx with rip := h }, saved := some p.ctx }
      | none => { p with alive := false }

/-- Restore the saved context. The frame lives in user memory and may be forged,
so the privilege level is forced to 3 and a non-user `rip` kills the process. -/
def sigreturn (userBase userTop : Nat) (p : Proc) (frame : Context) : Proc :=
  if userBase ≤ frame.rip ∧ frame.rip < userTop then
    { p with ctx := { frame with cpl := 3 }, saved := none }
  else
    { p with alive := false }

/-- `SIGKILL` cannot be caught or deferred. -/
theorem sigkill_always_kills (p : Proc) : (deliver p SIGKILL).alive = false := by
  simp [deliver]

theorem handler_runs_in_target (p : Proc) (sig h : Nat) (nk : sig ≠ SIGKILL)
    (idle : p.saved = none) (reg : p.handler sig = some h) :
    (deliver p sig).ctx.rip = h ∧ (deliver p sig).saved = some p.ctx ∧
    (deliver p sig).alive = p.alive := by
  simp [deliver, nk, idle, reg]

/-- A handler that returns normally resumes the interrupted code. -/
theorem sigreturn_restores (lo hi : Nat) (p : Proc) (sig h : Nat) (nk : sig ≠ SIGKILL)
    (idle : p.saved = none) (reg : p.handler sig = some h)
    (user : p.ctx.cpl = 3) (range : lo ≤ p.ctx.rip ∧ p.ctx.rip < hi) :
    ∃ frame, (deliver p sig).saved = some frame ∧
      (sigreturn lo hi (deliver p sig) frame).ctx = p.ctx ∧
      (sigreturn lo hi (deliver p sig) frame).saved = none := by
  refine ⟨p.ctx, (handler_runs_in_target p sig h nk idle reg).2.1, ?_⟩
  simp only [sigreturn, ite_eq_left range]
  refine ⟨?_, trivial⟩
  cases hc : p.ctx
  rw [hc] at user
  simp at user
  simp [user]

theorem sigreturn_cannot_escalate (lo hi : Nat) (p : Proc) (frame : Context)
    (user : p.ctx.cpl = 3) : (sigreturn lo hi p frame).ctx.cpl = 3 := by
  unfold sigreturn
  split
  · rfl
  · exact user

/-- Whatever frame user memory supplies, a process that survives `sigreturn`
resumes in ring 3 at a user address. No assumption on the previous state. -/
theorem sigreturn_survivor_is_user (lo hi : Nat) (p : Proc) (frame : Context)
    (h : (sigreturn lo hi p frame).alive = true) :
    (sigreturn lo hi p frame).ctx.cpl = 3 ∧
    lo ≤ (sigreturn lo hi p frame).ctx.rip ∧ (sigreturn lo hi p frame).ctx.rip < hi := by
  unfold sigreturn at h ⊢
  split
  · rename_i hc; exact ⟨rfl, hc⟩
  · rename_i hc; rw [ite_eq_right hc] at h; cases h

/-- Delivery never changes the privilege level, whatever handler was registered. -/
theorem deliver_keeps_cpl (p : Proc) (sig : Nat) : (deliver p sig).ctx.cpl = p.ctx.cpl := by
  unfold deliver
  split
  · rfl
  · split
    · rfl
    · split <;> rfl

/-- A copy-on-write copy changes no frame other than the fresh one. -/
theorem cowCopy_changes_only_new_frame (s : Mem) (pre post : List Mapping) (m : Mapping)
    (g f : Nat) (h : f ≠ g) : (cowCopy s pre post m g).data f = s.data f := by
  simp [cowCopy, h]

/-! ## The invariant is satisfiable, with a shared frame -/

private def one : Mem :=
  ⟨[⟨1, 0, 7, true, false⟩], fun f => if f = 7 then 1 else 0, fun _ => 0⟩

private theorem one_inv : Inv one := by
  refine ⟨by simp [one, key], fun f => ?_, fun m hm _ => ?_⟩
  · by_cases h : f = 7
    · subst h; rfl
    · have h' : ¬ 7 = f := fun e => h e.symm
      simp [one, refs, h, h']
  · simp [one] at hm
    subst hm
    rfl

example : Inv (fork one 1 2) ∧ (fork one 1 2).rc 7 = 2 :=
  ⟨fork_preserves_inv one_inv 1 2 (by simp [one]), rfl⟩

end RunuxSpec.Process

/-
In-kernel tests to write:
* C45: after `fork`, parent and child read the same value from the same frame with
  reference count 2; a write by each is invisible to the other (`store_is_private`);
  the first writer gets a new frame (`cowCopy`), the last owner reuses it
  (`cowReuse`, no allocation); a kernel `copy_to_user` into a shared page also
  copies (CR0.WP). After both exit, the free-frame count returns to its initial
  value (`exit_preserves_inv`, `free_frame_is_unmapped`); repeat to detect leaks.
  On out-of-memory `fork` fails and leaves the parent intact.
* C46: the handler runs in the target and execution resumes afterwards
  (`sigreturn_restores`); `SIGKILL` with a registered handler still kills; a forged
  return frame naming ring 0 or a kernel `rip` gains nothing
  (`sigreturn_cannot_escalate`).
-/
