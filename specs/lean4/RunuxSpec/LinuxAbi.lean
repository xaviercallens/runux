import RunuxSpec.UserMode

/-!
# Linux x86_64 system-call ABI subset

The `syscall` instruction path, errno returns, user buffers, descriptor tables,
pipes, anonymous mappings, signals and `wait4` status words, as used by a small
static program. Modelled by `crates/kcore/src/linux.rs` and
`kernel/x86_64/src/linux.rs`; user-pointer checks reuse `RunuxSpec.UserMode`.
-/

namespace RunuxSpec.LinuxAbi

open RunuxSpec.UserMode

/-! ## Registers and the `syscall` instruction -/

/-- The registers that matter to a system call. -/
structure Regs where
  rax : UInt64
  rdi : UInt64
  rsi : UInt64
  rdx : UInt64
  r10 : UInt64
  r8  : UInt64
  r9  : UInt64
  rcx : UInt64
  r11 : UInt64
  rbx : UInt64
  rbp : UInt64
  rsp : UInt64
  rip : UInt64
  rflags : UInt64

/-- Number in `rax`; arguments in `rdi rsi rdx r10 r8 r9` (`r10`, not `rcx`,
which the instruction overwrites). -/
def args (r : Regs) : List UInt64 := [r.rdi, r.rsi, r.rdx, r.r10, r.r8, r.r9]

/-- TF IF DF IOPL NT AC: cleared on entry through `IA32_FMASK`. -/
def fmask : UInt64 := 0x47700

/-- What the CPU does: the return address goes to `rcx`, the flags to `r11`. -/
def syscallInsn (entry : UInt64) (r : Regs) : Regs :=
  { r with rcx := r.rip, r11 := r.rflags, rip := entry, rflags := r.rflags &&& ~~~fmask }

theorem entry_flags_clear (entry : UInt64) (r : Regs) :
    (syscallInsn entry r).rflags &&& fmask = 0 := by
  show (r.rflags &&& ~~~fmask) &&& fmask = 0
  apply UInt64.toBitVec_inj.mp
  ext i hi
  simp

/-- The instruction does not switch stacks: the kernel must. -/
theorem entry_keeps_user_stack (entry : UInt64) (r : Regs) :
    (syscallInsn entry r).rsp = r.rsp := rfl

theorem args_survive_entry (entry : UInt64) (r : Regs) :
    args (syscallInsn entry r) = args r := rfl

/-- `SYSRET` may be used only for a user-space return address that is also what
`rcx` and `r11` hold; anything else returns through `IRETQ`. A non-canonical
`rcx` would fault in ring 0 on the user's stack. -/
def sysretOk (userBase userTop : UInt64) (r : Regs) : Bool :=
  decide (userBase ≤ r.rip) && decide (r.rip < userTop) && r.rcx == r.rip && r.r11 == r.rflags

theorem sysret_target_is_canonical (base top : UInt64) (r : Regs)
    (ht : top.toNat ≤ 2 ^ 47) (h : sysretOk base top r = true) :
    r.rcx.toNat < 2 ^ 47 := by
  simp only [sysretOk, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at h
  have h1 := h.1.1.2
  rw [h.1.2]
  rw [UInt64.lt_iff_toNat_lt] at h1
  omega

/-! ## Results and errno -/

def MAX_ERRNO : Nat := 4095

/-- The value returned in `rax` for failure `e`: `-e` as a 64-bit word. -/
def errRet (e : Nat) : Nat := 2 ^ 64 - e

def isError (v : Nat) : Bool := decide (2 ^ 64 - MAX_ERRNO ≤ v)

theorem errRet_is_error (e : Nat) (h0 : 0 < e) (h : e ≤ MAX_ERRNO) :
    isError (errRet e) = true ∧ errRet e < 2 ^ 64 := by
  unfold isError errRet MAX_ERRNO at *
  simp only [decide_eq_true_eq]
  omega

/-- No user address, length or pid is mistaken for an error. -/
theorem small_value_is_success (v : Nat) (h : v ≤ 2 ^ 47) : isError v = false := by
  unfold isError MAX_ERRNO
  simp only [decide_eq_false_iff_not]
  omega

/-! ## Descriptor tables -/

/-- `fds[i]` names an open-file description, or nothing. -/
abbrev FdTable := List (Option Nat)

/-- The number of descriptors naming description `f`. -/
def holders (t : FdTable) (f : Nat) : Nat := t.countP (· == some f)

/-- The lowest free descriptor. -/
def lowestFree : FdTable → Option Nat
  | [] => none
  | none :: _ => some 0
  | some _ :: t => (lowestFree t).map (· + 1)

theorem lowestFree_is_free (t : FdTable) (fd : Nat) (h : lowestFree t = some fd) :
    t[fd]? = some none := by
  induction t generalizing fd with
  | nil => simp [lowestFree] at h
  | cons x t ih =>
    cases x with
    | none => simp [lowestFree] at h; subst h; rfl
    | some v =>
      simp [lowestFree, Option.map_eq_some_iff] at h
      obtain ⟨k, hk, rfl⟩ := h
      simpa using ih k hk

theorem lowestFree_is_lowest (t : FdTable) (fd i : Nat) (h : lowestFree t = some fd)
    (hi : i < fd) : ∃ f, t[i]? = some (some f) := by
  induction t generalizing fd i with
  | nil => simp [lowestFree] at h
  | cons x t ih =>
    cases x with
    | none => simp [lowestFree] at h; omega
    | some v =>
      simp [lowestFree, Option.map_eq_some_iff] at h
      obtain ⟨k, hk, rfl⟩ := h
      cases i with
      | zero => exact ⟨v, rfl⟩
      | succ i => simpa using ih k i hk (by omega)

/-- A description's reference count equals the descriptors naming it, summed
over all processes. -/
def Counted (tables : List FdTable) (rc : Nat → Nat) : Prop :=
  ∀ f, rc f = (tables.map (holders · f)).sum

/-- `fork` copies the table, so every count grows by what the parent held. -/
theorem fork_keeps_counted (tables : List FdTable) (rc : Nat → Nat) (t : FdTable)
    (h : Counted tables rc) :
    Counted (t :: tables) (fun f => rc f + holders t f) := by
  intro f
  simp [h f, Nat.add_comm]

/-- A description with count zero is named by no descriptor, so it can be freed. -/
theorem unreferenced_is_unnamed (tables : List FdTable) (rc : Nat → Nat) (f : Nat)
    (h : Counted tables rc) (h0 : rc f = 0) : ∀ t ∈ tables, some f ∉ t := by
  intro t ht hm
  have hpos : 0 < holders t f := List.countP_pos_iff.mpr ⟨some f, hm, by simp⟩
  have : holders t f ≤ (tables.map (holders · f)).sum := by
    clear h h0 hm hpos
    induction tables with
    | nil => cases ht
    | cons x xs ih =>
      simp only [List.map_cons, List.sum_cons]
      rcases List.mem_cons.mp ht with rfl | ht'
      · omega
      · have := ih ht'
        omega
  rw [← h f, h0] at this
  omega

/-! ## Pipes -/

structure Pipe where
  cap : Nat
  buf : List UInt8

/-- Accept as much as fits; returns the count. -/
def Pipe.write (p : Pipe) (d : List UInt8) : Pipe × Nat :=
  let n := min d.length (p.cap - p.buf.length)
  ({ p with buf := p.buf ++ d.take n }, n)

def Pipe.read (p : Pipe) (n : Nat) : Pipe × List UInt8 :=
  ({ p with buf := p.buf.drop n }, p.buf.take n)

theorem write_stays_bounded (p : Pipe) (d : List UInt8) (h : p.buf.length ≤ p.cap) :
    (p.write d).1.buf.length ≤ p.cap := by
  simp [Pipe.write, List.length_take]
  omega

/-- Bytes leave in the order they entered, none lost or invented. -/
theorem read_is_fifo (p : Pipe) (n : Nat) :
    (p.read n).2 ++ (p.read n).1.buf = p.buf := by
  simp [Pipe.read]

/-! ## Anonymous mappings -/

/-- Pages `[start, start + len)`. -/
structure Region where
  start : Nat
  len : Nat

def Region.disjoint (a b : Region) : Prop :=
  a.start + a.len ≤ b.start ∨ b.start + b.len ≤ a.start

/-- A region is chosen only if none of its pages is mapped. -/
def PagesFree (mapped : Nat → Bool) (r : Region) : Prop :=
  ∀ p, r.start ≤ p → p < r.start + r.len → mapped p = false

theorem free_region_is_disjoint (mapped : Nat → Bool) (r old : Region)
    (hr : PagesFree mapped r) (hl : 0 < r.len) (ho : 0 < old.len)
    (hm : ∀ p, old.start ≤ p → p < old.start + old.len → mapped p = true) :
    r.disjoint old := by
  unfold Region.disjoint
  by_cases h1 : r.start + r.len ≤ old.start
  · exact Or.inl h1
  by_cases h2 : old.start + old.len ≤ r.start
  · exact Or.inr h2
  have key : ∀ p, r.start ≤ p → p < r.start + r.len → old.start ≤ p →
      p < old.start + old.len → False := by
    intro p a b c d
    have := hr p a b
    rw [hm p c d] at this
    cases this
  exact (key (max r.start old.start) (by omega) (by omega) (by omega) (by omega)).elim

/-! ## Signals -/

def SIGKILL : Nat := 9
def SIGSTOP : Nat := 19

/-- The blocked set kept by the kernel: `SIGKILL` and `SIGSTOP` are removed from
whatever a program asks for. -/
def block (mask : Nat → Bool) : Nat → Bool :=
  fun s => mask s && decide (s ≠ SIGKILL) && decide (s ≠ SIGSTOP)

theorem kill_never_blocked (mask : Nat → Bool) : block mask SIGKILL = false := by
  simp [block]

/-- `rt_sigreturn` restores the FPU from user memory. A reserved `MXCSR` bit
would make `FXRSTOR` fault in ring 0, so such an image is refused (the program
gets `SIGSEGV`, as on Linux). -/
def mxcsrOk (cpuMask v : UInt32) : Bool := v &&& ~~~cpuMask == 0

theorem accepted_mxcsr_is_loadable (cpuMask v : UInt32) (h : mxcsrOk cpuMask v = true) :
    v &&& ~~~cpuMask = 0 := by
  simpa [mxcsrOk] using h

example : mxcsrOk 0xFFFF 0x1F80 = true ∧ mxcsrOk 0xFFFF 0xFFFFFFFF = false := by decide

/-! ## `wait4` status words -/

def exitStatus (code : Nat) : Nat := (code % 256) * 256
def signalStatus (sig : Nat) : Nat := sig % 128

theorem exit_status_roundtrip (code : Nat) (h : code < 256) :
    exitStatus code % 128 = 0 ∧ exitStatus code / 256 = code := by
  unfold exitStatus; omega

theorem signal_status_roundtrip (sig : Nat) (h0 : 0 < sig) (h : sig < 127) :
    signalStatus sig % 128 = sig ∧ signalStatus sig / 256 = 0 := by
  unfold signalStatus; omega

/-! ## The hypotheses are satisfiable -/

example : sysretOk 0x400000 0x80000000
    ⟨0, 0, 0, 0, 0, 0, 0, 0x401000, 0x202, 0, 0, 0x7ffff000, 0x401000, 0x202⟩ = true := by decide

example : Counted [[some 0, none, some 0]] (fun f => if f = 0 then 2 else 0) := by
  intro f
  cases f with
  | zero => rfl
  | succ n => simp [holders]

end RunuxSpec.LinuxAbi

/-
In-kernel tests (kernel/x86_64/src/tests_linux.rs, user/linux.c):
* registers survive `syscall`; `rsp = 0` and DF set at entry do not matter.
* errors are `-errno`; kernel, wrapping and unmapped buffers give `-EFAULT`.
* descriptors are lowest-free and shared across `fork`; all are freed at exit.
* a forged signal frame (kernel `rip`, all-ones `MXCSR`) kills only the program.
-/
