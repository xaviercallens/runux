import KcoreProofs.Common
open Aeneas Aeneas.Std Result ControlFlow kcore.proof

/-!
# N2 proofs for `kcore::linux` (the Linux ABI module)

Theorems about the Aeneas translation (`Kcore.lean`) of the functions of
`crates/kcore/src/linux.rs` listed in `specs/aeneas/README.md`. A statement
`f x ⦃ r => P r ⦄` means: the translated `f x` terminates without panicking
(no overflow, no out-of-bounds index) and its result `r` satisfies `P`.
Where `specs/lean4/RunuxSpec/LinuxAbi.lean` has a model, the statement uses
the same definition (restated here: the two Lake projects do not share code).
-/

namespace kcore.linux.proof

deriving instance Inhabited for kcore.linux.SigAction

/-- `errRet` of `RunuxSpec.LinuxAbi`. -/
def errRet (e : Nat) : Nat := 2 ^ 64 - e

/-- `err_ret e` is `errRet e`, `-e` as a 64-bit word, for every non-zero `e`. -/
theorem err_ret_spec (e : U64) (h0 : 0 < e.val) :
    linux.err_ret e ⦃ r => r.val = errRet e.val ⦄ := by
  unfold linux.err_ret
  rw [WP.spec_ok]
  have := e.hBounds
  simp only [core.num.U64.wrapping_sub_val_eq, errRet, UScalar.size]
  simp at *
  omega

theorem sysret_ok_spec (base top rip rcx rflags r11 : U64) :
    linux.sysret_ok base top rip rcx rflags r11 =
      ok (decide (base.val ≤ rip.val ∧ rip.val < top.val ∧ rcx = rip ∧ r11 = rflags)) := by
  unfold linux.sysret_ok
  by_cases h1 : base.val ≤ rip.val <;> by_cases h2 : rip.val < top.val <;>
    by_cases h3 : rcx = rip <;> simp [h1, h2, h3]

theorem exit_status_spec (code : U64) :
    linux.exit_status code ⦃ r => r.val = (code.val % 256) * 256 ⦄ := by
  unfold linux.exit_status
  step*

theorem signal_status_spec (sig : U64) :
    linux.signal_status sig ⦃ r => r.val = sig.val % 128 ⦄ := by
  unfold linux.signal_status
  step*

theorem mxcsr_ok_spec (cpu_mask value : U32) :
    linux.mxcsr_ok cpu_mask value =
      ok (decide (value.bv &&& ~~~(if cpu_mask.bv = 0#32 then 0xFFBF#32 else cpu_mask.bv) = 0#32)) := by
  unfold linux.mxcsr_ok
  by_cases h : cpu_mask = 0#u32
  · subst h
    simp [lift, UScalar.eq_equiv_bv_eq]
  · have hb : cpu_mask.bv ≠ 0#32 := by
      intro hb; apply h; rw [UScalar.eq_equiv_bv_eq]; simpa using hb
    simp [h, hb, lift, UScalar.eq_equiv_bv_eq]

@[step]
theorem bit_spec (sig : U64) (h1 : 1 ≤ sig.val) (h2 : sig.val ≤ 64) :
    linux.bit sig ⦃ r => r.val = 2 ^ (sig.val - 1) ⦄ := by
  unfold linux.bit
  step*
  rw [r_post, Nat.shiftLeft_eq, i_post, one_mul]
  apply Nat.mod_eq_of_lt
  have : 2 ^ (sig.val - 1) ≤ 2 ^ 63 := Nat.pow_le_pow_right (by omega) (by omega)
  simp [U64.size, U64.numBits]; omega

theorem blockable_spec (mask : U64) :
    linux.blockable mask ⦃ r => r.val = mask.val &&& 0xFFFFFFFFFFFBFEFF ⦄ := by
  unfold linux.blockable
  step* <;> simp [linux.SIGKILL, linux.SIGSTOP] at *
  have hi : i.bv = 256#64 := by apply BitVec.eq_of_toNat_eq; simp [i_post]
  have hi1 : i1.bv = 262144#64 := by apply BitVec.eq_of_toNat_eq; simp [i1_post]
  subst i3
  congr 1
  rw [← UScalar.bv_toNat, UScalar.bv_not]
  simp only [U64.bv] at *
  simp [i2_post1, hi, hi1]

/-- `insert` puts the descriptor in the lowest free slot (`lowestFree` of
`RunuxSpec.LinuxAbi`) and changes nothing else; it returns `none` only when
every slot is taken. -/
theorem fd_insert_spec (t : linux.FdTable) (fd : linux.Fd) :
    linux.FdTable.insert t fd ⦃ r =>
      (∀ i : Usize, r.1 = some i →
        i.val < 16 ∧ t.val[i.val]! = none ∧ (∀ j < i.val, t.val[j]! ≠ none) ∧
        r.2 = t.set i (some fd)) ∧
      (r.1 = none → (∀ j < 16, t.val[j]! ≠ none) ∧ r.2 = t) ⦄ := by
  unfold linux.FdTable.insert linux.FdTable.insert_loop
  apply loop.spec_decr_nat (fun p => 16 - p.2.val)
    (fun p => p.1 = t ∧ p.2.val ≤ 16 ∧ ∀ j < p.2.val, t.val[j]! ≠ none)
  · rintro ⟨s, i⟩ ⟨rfl, hi, hlt⟩
    unfold linux.FdTable.insert_loop.body
    simp only [linux.MAX_FDS]
    step*
    all_goals simp_all
    all_goals
      have hlen : (↑s : List (Option linux.Fd)).length = 16 := by simp
      have hi16 : i.val < 16 := by scalar_tac
    · refine ⟨hi16, ?_⟩
      rw [List.getElem?_eq_getElem (by omega)]
      exact (by assumption : (↑s : List (Option linux.Fd))[i] = none)
    · refine ⟨hi16, ?_, by omega⟩
      intro j hj
      rcases Nat.lt_or_eq_of_le hj with hj | rfl
      · exact hlt j hj
      · rw [List.getElem?_eq_getElem (by omega)]
        exact (by assumption : ¬(↑s : List (Option linux.Fd))[i] = none)
  · simp

theorem cast_16 : (UScalar.cast .U64 (16#usize)).val = 16 := by
  rw [UScalar.cast_val_eq]; simp

theorem fd_get_spec (t : linux.FdTable) (fd : U64) :
    linux.FdTable.get t fd ⦃ r => r = if fd.val < 16 then t.val[fd.val]! else none ⦄ := by
  unfold linux.FdTable.get
  simp only [linux.MAX_FDS]
  have hl : (↑t : List (Option linux.Fd)).length = 16 := by simp
  step*
  · have : fd.val < 16 := by have := cast_16; scalar_tac
    have hi1 : i1.val = fd.val := by rw [i1_post, cast_usize_small fd (by omega)]
    simp [hi1, this]
  · have : fd.val < 16 := by have := cast_16; scalar_tac
    have hi1 : i1.val = fd.val := by rw [i1_post, cast_usize_small fd (by omega)]
    simp only [this, ite_true, r_post]
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem (by omega)]
    simp [hi1]

theorem fd_remove_spec (t : linux.FdTable) (fd : U64) :
    linux.FdTable.remove t fd ⦃ r =>
      r.1 = (if fd.val < 16 then t.val[fd.val]! else none) ∧
      (∀ j, r.2.val[j]! = if j = fd.val then none else t.val[j]!) ⦄ := by
  unfold linux.FdTable.remove
  simp only [linux.MAX_FDS]
  have hl : (↑t : List (Option linux.Fd)).length = 16 := by simp
  step*
  · have : fd.val < 16 := by have := cast_16; scalar_tac
    have hi1 : i1.val = fd.val := by rw [i1_post, cast_usize_small fd (by omega)]
    simp [hi1, this]
  · have : fd.val < 16 := by have := cast_16; scalar_tac
    have hi2 : i2.val = fd.val := by rw [i2_post, cast_usize_small fd (by omega)]
    simp [hi2, this]
  · have : fd.val < 16 := by have := cast_16; scalar_tac
    have hi1 : i1.val = fd.val := by rw [i1_post, cast_usize_small fd (by omega)]
    have hi2 : i2.val = fd.val := by rw [i2_post, cast_usize_small fd (by omega)]
    refine ⟨?_, ?_⟩
    · simp only [this, ite_true, old_post]
      rw [List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem (by omega)]
      simp [hi1]
    · intro j
      rw [a_post, Array.set_val_eq, hi2]
      by_cases hj : j = fd.val
      · subst hj
        rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_self (by omega)]
        simp
      · rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_ne (Ne.symm hj)]
        simp [hj]
  · have : ¬ fd.val < 16 := by have := cast_16; scalar_tac
    simp only [this, ite_false, true_and]
    intro j
    split
    · rename_i hj
      rw [List.getElem!_eq_getElem?_getD, List.getElem?_eq_none (by omega)]
      rfl
    · rfl


theorem valid_spec (sig : U64) :
    linux.SigState.valid sig = ok (decide (1 ≤ sig.val ∧ sig.val ≤ 64)) := by
  unfold linux.SigState.valid
  simp only [linux.NSIG]
  by_cases h : 1 ≤ sig.val <;> simp [h]

theorem set_action_spec (s : linux.SigState) (sig : U64) (a : linux.SigAction) :
    linux.SigState.set_action s sig a ⦃ r =>
      r.1 = decide (1 ≤ sig.val ∧ sig.val ≤ 64 ∧ sig.val ≠ 9 ∧ sig.val ≠ 19) ∧
      r.2.pending = s.pending ∧ r.2.blocked = s.blocked ∧
      (∀ j, r.2.actions.val[j]! = if r.1 ∧ j = sig.val - 1 then a else s.actions.val[j]!) ⦄ := by
  unfold linux.SigState.set_action
  rw [valid_spec]
  simp only [linux.SIGKILL, linux.SIGSTOP]
  have hl : (↑s.actions : List linux.SigAction).length = 64 := by simp
  have hok : (if decide (1 ≤ sig.val ∧ sig.val ≤ 64) = true then
      (if (sig != 9#u64) = true then ok (sig != 19#u64) else ok false) else ok false) =
      ok (decide (1 ≤ sig.val ∧ sig.val ≤ 64 ∧ sig.val ≠ 9 ∧ sig.val ≠ 19)) := by
    by_cases h1 : 1 ≤ sig.val ∧ sig.val ≤ 64
    · by_cases h9 : sig.val = 9
      · have : sig = 9#u64 := by scalar_tac
        simp [this]
      · have : sig ≠ 9#u64 := by intro h; apply h9; simp [h]
        by_cases h19 : sig.val = 19
        · have : sig = 19#u64 := by scalar_tac
          simp [this]
        · have : sig ≠ 19#u64 := by intro h; apply h19; simp [h]
          simp [*]
    · simp only [h1, decide_false]
      simp only [Bool.false_eq_true, ite_false]
      congr 1
      simp only [false_eq_decide_iff]
      omega
  apply WP.spec_bind (Pₘ := fun b => b = decide (1 ≤ sig.val ∧ sig.val ≤ 64)) (by simp)
  rintro b rfl
  apply WP.spec_bind (Pₘ := fun o => o = decide (1 ≤ sig.val ∧ sig.val ≤ 64 ∧ sig.val ≠ 9 ∧ sig.val ≠ 19))
    (by rw [hok, WP.spec_ok])
  rintro o rfl
  by_cases hv : 1 ≤ sig.val ∧ sig.val ≤ 64 ∧ sig.val ≠ 9 ∧ sig.val ≠ 19
  · simp only [hv]
    step*
    · have : i1.val = sig.val - 1 := by rw [i1_post, cast_usize_small i (by scalar_tac)]; scalar_tac
      scalar_tac
    · have hi1 : i1.val = sig.val - 1 := by rw [i1_post, cast_usize_small i (by scalar_tac)]; scalar_tac
      intro j
      rw [a_post, Array.set_val_eq, hi1]
      by_cases hj : j = sig.val - 1
      · subst hj
        rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_self (by omega)]
        simp
      · rw [List.getElem!_eq_getElem?_getD, List.getElem?_set_ne (Ne.symm hj)]
        simp [hj]
  · simp only [hv, decide_false, Bool.false_eq_true, ite_false]
    simp


@[step]
theorem valid_step (sig : U64) :
    linux.SigState.valid sig ⦃ b => b = decide (1 ≤ sig.val ∧ sig.val ≤ 64) ⦄ := by
  unfold linux.SigState.valid
  simp only [linux.NSIG]
  by_cases h : 1 ≤ sig.val <;> simp [h]

@[step]
theorem action_spec (s : linux.SigState) (sig : U64) (h1 : 1 ≤ sig.val) (h2 : sig.val ≤ 64) :
    linux.SigState.action s sig ⦃ a => a = s.actions.val[sig.val - 1]! ⦄ := by
  unfold linux.SigState.action
  have hl : (↑s.actions : List linux.SigAction).length = 64 := by simp
  step*
  · have : i1.val = sig.val - 1 := by rw [i1_post, cast_usize_small i (by scalar_tac)]; scalar_tac
    scalar_tac
  · have : i1.val = sig.val - 1 := by rw [i1_post, cast_usize_small i (by scalar_tac)]; scalar_tac
    rw [List.getElem!_eq_getElem?_getD, List.getElem?_eq_getElem (by omega), a_post]
    simp only [Option.getD_some]
    congr 1

@[step]
theorem ignored_by_default_spec (sig : U64) :
    linux.ignored_by_default sig ⦃ _ => True ⦄ := by
  unfold linux.ignored_by_default
  split_ifs <;> simp

@[step]
theorem ignores_spec (s : linux.SigState) (sig : U64) (h1 : 1 ≤ sig.val) (h2 : sig.val ≤ 64) :
    linux.SigState.ignores s sig ⦃ _ => True ⦄ := by
  unfold linux.SigState.ignores
  step*

/-- `send` never fails; it changes neither the actions nor the blocked set,
and it can only add the bit of a valid signal to the pending set. -/
theorem send_spec (s : linux.SigState) (sig : U64) :
    linux.SigState.send s sig ⦃ r =>
      r.actions = s.actions ∧ r.blocked = s.blocked ∧
      (r.pending = s.pending ∨
        (1 ≤ sig.val ∧ sig.val ≤ 64 ∧ r.pending.val = s.pending.val ||| 2 ^ (sig.val - 1))) ⦄ := by
  unfold linux.SigState.send
  step*

theorem kill_pending_spec (s : linux.SigState) :
    linux.SigState.kill_pending s ⦃ b => b = s.pending.val.testBit 8 ⦄ := by
  unfold linux.SigState.kill_pending
  simp only [linux.SIGKILL]
  step*
  have hv : i1.val = s.pending.val &&& 2 ^ 8 := by
    have h1 : i1.val = s.pending.val &&& i.val := by
      simp only [UScalar.val] at *
      rw [i1_post1, BitVec.toNat_and]
    rw [h1, i_post]
  have hne : (i1 != 0#u64) = decide (i1.val ≠ 0) := by
    simp only [ne_eq, decide_not]
    by_cases h : i1 = 0#u64
    · simp [h]
    · have : i1.val ≠ 0 := fun h0 => h (UScalar.eq_of_val_eq (by simpa using h0))
      simp [h, this]
  rw [hne, hv, Nat.and_two_pow]
  cases s.pending.val.testBit 8 <;> simp

/-- The invariant every `Pipe` keeps. -/
def PipeInv (p : linux.Pipe) : Prop := p.head.val < 4096 ∧ p.len.val ≤ 4096

/-- The bytes in the pipe, oldest first (`Pipe.buf` of `RunuxSpec.LinuxAbi`). -/
def contents (p : linux.Pipe) : List U8 :=
  (List.range p.len.val).map (fun k => p.buf.val[(p.head.val + k) % 4096]!)

theorem contents_length (p : linux.Pipe) : (contents p).length = p.len.val := by
  simp [contents]

theorem write_loop_spec (p : linux.Pipe) (data : Slice U8) (n : Usize)
    (hinv : PipeInv p) (hn : n.val ≤ data.length) (hfit : p.len.val + n.val ≤ 4096)
    (s : linux.Pipe) (k : Usize) (hk : k.val ≤ n.val)
    (hs : s.head = p.head ∧ s.len = p.len ∧
      (∀ j < p.len.val, s.buf.val[(p.head.val + j) % 4096]! = p.buf.val[(p.head.val + j) % 4096]!) ∧
      (∀ j < k.val, s.buf.val[(p.head.val + p.len.val + j) % 4096]! = data.val[j]!)) :
    linux.Pipe.write_loop s data n k ⦃ r =>
      r.head = p.head ∧ r.len = p.len ∧
      (∀ j < p.len.val, r.buf.val[(p.head.val + j) % 4096]! = p.buf.val[(p.head.val + j) % 4096]!) ∧
      (∀ j < n.val, r.buf.val[(p.head.val + p.len.val + j) % 4096]! = data.val[j]!) ⦄ := by
  unfold linux.Pipe.write_loop
  apply loop.spec_decr_nat (fun q => n.val - q.2.val)
    (fun q => q.2.val ≤ n.val ∧ q.1.head = p.head ∧ q.1.len = p.len ∧
      (∀ j < p.len.val, q.1.buf.val[(p.head.val + j) % 4096]! = p.buf.val[(p.head.val + j) % 4096]!) ∧
      (∀ j < q.2.val, q.1.buf.val[(p.head.val + p.len.val + j) % 4096]! = data.val[j]!))
  · rintro ⟨q, k⟩ ⟨hk, hh, hl, hold, hnew⟩
    unfold linux.Pipe.write_loop.body
    simp only [linux.PIPE_SIZE]
    simp only at hk hh hl hold hnew
    obtain ⟨hhead, hlen⟩ := hinv
    have hbl : (↑q.buf : List U8).length = 4096 := by simp
    step*
    · have hkn : k.val < n.val := by scalar_tac
      have hidx : i3.val = (p.head.val + p.len.val + k.val) % 4096 := by
        rw [i3_post, i2_post, i1_post, hh, hl]
      have hi3 : i3.val < 4096 := by omega
      refine ⟨by omega, hh, hl, ?_, ?_, by omega⟩
      · intro j hj
        rw [a_post, Array.set_val_eq, getElem!_set _ _ _ _ (by omega), ite_f (by omega)]
        exact hold j hj
      · intro j hj
        rw [a_post, Array.set_val_eq, getElem!_set _ _ _ _ (by omega)]
        by_cases hjk : j = k.val
        · subst hjk
          rw [ite_t (by omega), i_post, getElem!_of_lt]
        · rw [ite_f (by omega)]
          exact hnew j (by omega)
    · have hkn : k.val = n.val := by scalar_tac
      exact ⟨hh, hl, hold, fun j hj => hnew j (by omega)⟩
  · exact ⟨hk, hs⟩

theorem pipe_new_spec : linux.Pipe.new ⦃ p => PipeInv p ∧ contents p = [] ⦄ := by
  unfold linux.Pipe.new
  simp [PipeInv, contents]

theorem pipe_clear_spec (p : linux.Pipe) :
    linux.Pipe.clear p ⦃ q => PipeInv q ∧ contents q = [] ⦄ := by
  unfold linux.Pipe.clear
  simp [PipeInv, contents]

theorem pipe_len_spec (p : linux.Pipe) :
    linux.Pipe.impl.len p ⦃ n => n.val = (contents p).length ⦄ := by
  unfold linux.Pipe.impl.len
  simp [contents_length]

theorem pipe_is_empty_spec (p : linux.Pipe) :
    linux.Pipe.is_empty p ⦃ b => b = true ↔ contents p = [] ⦄ := by
  unfold linux.Pipe.is_empty
  simp [contents, UScalar.eq_equiv]

theorem pipe_space_spec (p : linux.Pipe) (hinv : PipeInv p) :
    linux.Pipe.space p ⦃ n => n.val = 4096 - p.len.val ⦄ := by
  unfold linux.Pipe.space
  simp only [linux.PIPE_SIZE]
  obtain ⟨_, hlen⟩ := hinv
  step*

/-- `write` accepts as much as fits (`Pipe.write` of `RunuxSpec.LinuxAbi`):
the count is `min data.len (4096 - len)` and those bytes are appended in
order after the ones already there. -/
theorem write_spec (p : linux.Pipe) (data : Slice U8) (hinv : PipeInv p) :
    linux.Pipe.write p data ⦃ r =>
      r.1.val = min data.length (4096 - p.len.val) ∧ PipeInv r.2 ∧ r.2.head = p.head ∧
      contents r.2 = contents p ++ data.val.take r.1.val ⦄ := by
  unfold linux.Pipe.write linux.Pipe.space
  simp only [linux.PIPE_SIZE]
  have hinv' : PipeInv p := hinv
  obtain ⟨hhead, hlen⟩ := hinv
  step*
  have hn : n.val = min data.length (4096 - p.len.val) := by
    rw [n_post, core.cmp.impls.OrdUsize.min_val, i1_post, Slice.len_val]
  apply WP.spec_bind (write_loop_spec p data n hinv' (by omega) (by omega) p 0#usize (by simp)
    ⟨rfl, rfl, fun _ _ => rfl, fun j hj => by simp at hj⟩)
  rintro q ⟨hh, hl, hold, hnew⟩
  have hl' : q.len.val = p.len.val := by rw [hl]
  have hn' : n.val = min data.val.length (4096 - p.len.val) := hn
  step*
  refine ⟨hn, ⟨by rw [hh]; exact hhead, by simp only; omega⟩, hh, ?_⟩
  apply List.ext_getElem
  · simp only [contents_length, List.length_append, List.length_take]
    omega
  · intro m h1 h2
    simp only [contents, List.getElem_map, List.getElem_range]
    rw [List.getElem_append]
    split
    · rename_i hm
      simp only [List.getElem_map, List.getElem_range, hh]
      simp only [List.length_map, List.length_range] at hm
      exact hold m hm
    · rename_i hm
      simp only [List.length_map, List.length_range] at hm ⊢
      simp only [List.getElem_take]
      rw [contents_length] at h1
      simp only at h1
      have hj := hnew (m - p.len.val) (by omega)
      rw [hh, ← getElem!_of_lt, ← hj]
      congr 2
      omega

theorem read_loop_spec (buf : Array U8 4096#usize) (head n : Usize) (out : Slice U8)
    (hhead : head.val < 4096) (hn4 : n.val ≤ 4096) (hn : n.val ≤ out.length) (o : Slice U8) (k : Usize) (hk : k.val ≤ n.val)
    (hs : o.length = out.length ∧
      (∀ j < k.val, o.val[j]! = buf.val[(head.val + j) % 4096]!) ∧
      (∀ j, k.val ≤ j → o.val[j]! = out.val[j]!)) :
    linux.Pipe.read_loop buf head o n k ⦃ r =>
      r.length = out.length ∧
      (∀ j < n.val, r.val[j]! = buf.val[(head.val + j) % 4096]!) ∧
      (∀ j, n.val ≤ j → r.val[j]! = out.val[j]!) ⦄ := by
  unfold linux.Pipe.read_loop
  apply loop.spec_decr_nat (fun q => n.val - q.2.val)
    (fun q => q.2.val ≤ n.val ∧ q.1.length = out.length ∧
      (∀ j < q.2.val, q.1.val[j]! = buf.val[(head.val + j) % 4096]!) ∧
      (∀ j, q.2.val ≤ j → q.1.val[j]! = out.val[j]!))
  · rintro ⟨q, kk⟩ ⟨hkk, hl, hdone, hrest⟩
    unfold linux.Pipe.read_loop.body
    simp only [linux.PIPE_SIZE]
    simp only at hkk hl hdone hrest
    have hbl : (↑buf : List U8).length = 4096 := by simp
    step*
    · have : k1.val = kk.val + 1 := k1_post
      have hkn : kk.val < n.val := by scalar_tac
      have hql : kk.val < q.val.length := by simp only [Slice.length] at hl hn; omega
      refine ⟨by omega, by rw [s_post, Slice.set_length]; exact hl, ?_, ?_, by omega⟩
      · intro j hj
        rw [s_post, Slice.set_val_eq, getElem!_set _ _ _ _ hql]
        by_cases hjk : j = kk.val
        · subst hjk
          rw [ite_t rfl, i3_post, getElem!_of_lt _ _ (by omega)]
          congr 1
          omega
        · rw [ite_f (by omega)]
          exact hdone j (by omega)
      · intro j hj
        rw [s_post, Slice.set_val_eq, getElem!_set _ _ _ _ hql, ite_f (by omega)]
        exact hrest j (by omega)
    · have hkn : kk.val = n.val := by scalar_tac
      exact ⟨hl, fun j hj => hdone j (by omega), fun j hj => hrest j (by omega)⟩
  · exact ⟨hk, hs⟩

/-- `read` takes the oldest `min out.len len` bytes (`Pipe.read` of
`RunuxSpec.LinuxAbi`): they are written to the front of `out`, the rest of
`out` is untouched, and they leave the pipe. -/
theorem read_spec (p : linux.Pipe) (out : Slice U8) (hinv : PipeInv p) :
    linux.Pipe.read p out ⦃ r =>
      r.1.val = min out.length p.len.val ∧ PipeInv r.2.1 ∧
      contents r.2.1 = (contents p).drop r.1.val ∧
      r.2.2.length = out.length ∧
      r.2.2.val.take r.1.val = (contents p).take r.1.val ∧
      r.2.2.val.drop r.1.val = out.val.drop r.1.val ⦄ := by
  unfold linux.Pipe.read
  simp only [linux.PIPE_SIZE]
  obtain ⟨hhead, hlen⟩ := hinv
  step*
  have hn : n.val = min out.length p.len.val := by
    rw [n_post, core.cmp.impls.OrdUsize.min_val, Slice.len_val]
  have hn' : n.val = min out.val.length p.len.val := hn
  apply WP.spec_bind (read_loop_spec p.buf p.head n out hhead (by omega) (by omega) out 0#usize
    (by simp) ⟨rfl, fun j hj => by simp at hj, fun _ _ => rfl⟩)
  rintro o ⟨hol, hdone, hrest⟩
  have hol' : o.val.length = out.val.length := hol
  step*
  have hi2 : i2.val = (p.head.val + n.val) % 4096 := by rw [i2_post, i1_post]
  have hi3 : i3.val = p.len.val - n.val := by rw [i3_post]
  refine ⟨hn, ⟨by simp only; omega, by simp only; omega⟩, ?_, hol, ?_, ?_⟩
  · apply List.ext_getElem
    · simp only [contents_length, List.length_drop]
      omega
    · intro m h1 h2
      simp only [contents_length] at h1
      simp only [contents, List.getElem_map, List.getElem_range, List.getElem_drop]
      congr 1
      omega
  · apply List.ext_getElem
    · simp only [List.length_take, contents_length]
      omega
    · intro m h1 h2
      simp only [List.getElem_take, contents, List.getElem_map, List.getElem_range]
      simp only [List.length_take] at h1
      rw [← getElem!_of_lt]
      exact hdone m (by omega)
  · apply List.ext_getElem
    · simp only [List.length_drop]
      omega
    · intro m h1 h2
      simp only [List.getElem_drop]
      rw [← getElem!_of_lt, ← getElem!_of_lt]
      exact hrest _ (by omega)

/-- Days from 1970-01-01 to a date of the proleptic Gregorian calendar
(H. Hinnant's `days_from_civil`), on natural numbers. -/
def daysFromCivil (year month day : Nat) : Nat :=
  let y := if month ≤ 2 then year - 1 else year
  let mp := (month + 9) % 12
  let yoe := y % 400
  let doy := (153 * mp + 2) / 5 + day - 1
  y / 400 * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468

/-- For every date from 1970 to the year 2^32 and every time of day,
`unix_seconds` neither overflows nor underflows, and returns
`daysFromCivil * 86400 + h * 3600 + m * 60 + s`. -/
theorem unix_seconds_spec (year month day h m s : U64)
    (hy : 1970 ≤ year.val) (hy' : year.val < 2 ^ 32)
    (hmo : 1 ≤ month.val) (hmo' : month.val ≤ 12) (hd : 1 ≤ day.val) (hd' : day.val ≤ 31)
    (hh : h.val < 24) (hm : m.val < 60) (hs : s.val < 60) :
    linux.unix_seconds year month day h m s ⦃ r =>
      r.val = daysFromCivil year.val month.val day.val * 86400 + h.val * 3600 + m.val * 60 + s.val ⦄ := by
  unfold linux.unix_seconds
  by_cases hc : month.val ≤ 2
  · have hc' : month ≤ 2#u64 := by scalar_tac
    simp only [hc', ite_true]
    step*
    simp only [r_post, i18_post, i16_post, i14_post, i15_post, i17_post, days_post, i13_post, i12_post,
      i10_post, i8_post, i6_post, i7_post, i9_post, i11_post, i5_post, doy_post, i4_post, i3_post,
      i2_post, i1_post, mp_post, i_post, yoe_post, y_post]
    unfold daysFromCivil
    rw [ite_t hc]
  · have hc' : ¬ month ≤ 2#u64 := by scalar_tac
    simp only [hc', ite_false]
    step*
    simp only [r_post, i18_post, i16_post, i14_post, i15_post, i17_post, days_post, i13_post, i12_post,
      i10_post, i8_post, i6_post, i7_post, i9_post, i11_post, i5_post, doy_post, i4_post, i3_post,
      i2_post, i1_post, mp_post, i_post, yoe_post]
    unfold daysFromCivil
    rw [ite_f hc]

end kcore.linux.proof
