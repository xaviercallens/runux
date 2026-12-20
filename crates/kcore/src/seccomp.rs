// SPDX-License-Identifier: GPL-2.0-only
//! seccomp(2): strict mode and classic-BPF filters, following Linux
//! (kernel/seccomp.c, net/core/filter.c `bpf_check_classic`).
//!
//! Provenance. The idea of verifying a syscall filter before accepting it, and
//! of bounding its length and allowing only forward jumps, comes from
//! xaviercallens/rust-linux-mini-kernel, crates/ebpf_firewall/src/lib.rs
//! (`verify_ebpf_program`, commit 2813b68ac77f6dd72c9be60ac7c505f57c2efd7c,
//! Copyright (c) 2024-2025 Xavier Callens, MIT). No code was copied: that
//! function checks a caller-supplied summary (instruction count, a
//! "has backward jumps" flag) rather than the program, so it was rewritten here
//! to decode and check every instruction, as Linux does. Its heuristic
//! `evaluate_syscall` and the pre-dispatch pipeline of
//! crates/syscall_table/src/lib.rs (same commit) were not imported: they decide
//! from fixed in-memory rules, not from a program the process installs.
//!
//! Everything here is hardware-independent; the kernel keeps one [`Filters`]
//! pool and a [`State`] per process.
use alloc::vec::Vec;

// ---- user ABI ----------------------------------------------------------

pub const SECCOMP_MODE_DISABLED: u8 = 0;
pub const SECCOMP_MODE_STRICT: u8 = 1;
pub const SECCOMP_MODE_FILTER: u8 = 2;

/// seccomp(2) operations.
pub const SECCOMP_SET_MODE_STRICT: u64 = 0;
pub const SECCOMP_SET_MODE_FILTER: u64 = 1;
pub const SECCOMP_GET_ACTION_AVAIL: u64 = 2;

/// prctl(2) options.
pub const PR_GET_SECCOMP: u64 = 21;
pub const PR_SET_SECCOMP: u64 = 22;
pub const PR_SET_NO_NEW_PRIVS: u64 = 38;
pub const PR_GET_NO_NEW_PRIVS: u64 = 39;

pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const SECCOMP_RET_KILL_THREAD: u32 = 0x0000_0000;
pub const SECCOMP_RET_TRAP: u32 = 0x0003_0000;
pub const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
pub const SECCOMP_RET_USER_NOTIF: u32 = 0x7fc0_0000;
pub const SECCOMP_RET_TRACE: u32 = 0x7ff0_0000;
pub const SECCOMP_RET_LOG: u32 = 0x7ffc_0000;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
pub const SECCOMP_RET_ACTION_FULL: u32 = 0xffff_0000;
pub const SECCOMP_RET_DATA: u32 = 0x0000_ffff;

/// `AUDIT_ARCH_X86_64` and `AUDIT_ARCH_I386` (`int 0x80`).
pub const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
pub const AUDIT_ARCH_I386: u32 = 0x4000_0003;

/// SIGSYS, the signal a filter's kill action ends the process with.
pub const SIGSYS: u64 = 31;
/// Largest errno a filter may return (`MAX_ERRNO`).
pub const MAX_ERRNO: u32 = 4095;
/// `BPF_MAXINSNS`: instructions in one filter.
pub const BPF_MAXINSNS: usize = 4096;
/// `MAX_INSNS_PER_PATH`: instructions along a chain, each filter counting 4 extra.
pub const MAX_INSNS_PER_PATH: usize = (1 << 18) / 8;
/// `BPF_MEMWORDS`: scratch memory cells.
const BPF_MEMWORDS: u32 = 16;
/// `sizeof(struct seccomp_data)`.
pub const DATA_LEN: u32 = 64;

/// Strict mode: the only calls allowed (x86_64 numbers; `int 0x80` numbers).
const STRICT_64: [u32; 4] = [0, 1, 60, 15];
const STRICT_32: [u32; 4] = [3, 4, 1, 119];

// ---- classic BPF -------------------------------------------------------

/// `struct sock_filter`, as user space lays it out (8 bytes, little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

impl Insn {
    pub const fn new(code: u16, jt: u8, jf: u8, k: u32) -> Self {
        Self { code, jt, jf, k }
    }

    pub fn from_bytes(b: &[u8; 8]) -> Self {
        Self {
            code: u16::from_le_bytes([b[0], b[1]]),
            jt: b[2],
            jf: b[3],
            k: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        }
    }
}

// Instruction classes and fields (include/uapi/linux/filter.h, bpf_common.h).
pub const BPF_LD: u16 = 0x00;
pub const BPF_LDX: u16 = 0x01;
pub const BPF_ST: u16 = 0x02;
pub const BPF_STX: u16 = 0x03;
pub const BPF_ALU: u16 = 0x04;
pub const BPF_JMP: u16 = 0x05;
pub const BPF_RET: u16 = 0x06;
pub const BPF_MISC: u16 = 0x07;
pub const BPF_W: u16 = 0x00;
pub const BPF_IMM: u16 = 0x00;
pub const BPF_ABS: u16 = 0x20;
pub const BPF_MEM: u16 = 0x60;
pub const BPF_LEN: u16 = 0x80;
pub const BPF_ADD: u16 = 0x00;
pub const BPF_SUB: u16 = 0x10;
pub const BPF_MUL: u16 = 0x20;
pub const BPF_DIV: u16 = 0x30;
pub const BPF_OR: u16 = 0x40;
pub const BPF_AND: u16 = 0x50;
pub const BPF_LSH: u16 = 0x60;
pub const BPF_RSH: u16 = 0x70;
pub const BPF_NEG: u16 = 0x80;
pub const BPF_MOD: u16 = 0x90;
pub const BPF_XOR: u16 = 0xa0;
pub const BPF_JA: u16 = 0x00;
pub const BPF_JEQ: u16 = 0x10;
pub const BPF_JGT: u16 = 0x20;
pub const BPF_JGE: u16 = 0x30;
pub const BPF_JSET: u16 = 0x40;
pub const BPF_K: u16 = 0x00;
pub const BPF_X: u16 = 0x08;
pub const BPF_A: u16 = 0x10;
pub const BPF_TAX: u16 = 0x00;
pub const BPF_TXA: u16 = 0x80;

/// Why a filter was refused (every case is EINVAL to the caller).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    /// No instructions, or more than [`BPF_MAXINSNS`].
    Length,
    /// An opcode seccomp does not accept (packet loads, `BPF_MOD`, extensions...).
    Opcode(usize),
    /// A load outside `seccomp_data` or not 4-byte aligned.
    Load(usize),
    /// Division by a constant zero, or a constant shift of 32 or more.
    Operand(usize),
    /// A scratch-memory index of 16 or more.
    Memory(usize),
    /// A scratch cell read before every path to it has written it.
    Uninitialised(usize),
    /// A jump past the end of the program.
    Jump(usize),
    /// The last instruction is not a return.
    NoReturn,
}

/// Decode `len` instructions from their user-space bytes.
pub fn decode(bytes: &[u8]) -> Vec<Insn> {
    bytes
        .chunks_exact(8)
        .map(|c| Insn::from_bytes(c.try_into().unwrap_or(&[0; 8])))
        .collect()
}

/// `seccomp_check_filter` + `bpf_check_classic`: is this a program seccomp
/// may run? Jumps only go forward, so an accepted program always ends.
pub fn verify(prog: &[Insn]) -> Result<(), VerifyError> {
    let len = prog.len();
    if len == 0 || len > BPF_MAXINSNS {
        return Err(VerifyError::Length);
    }
    for (pc, i) in prog.iter().enumerate() {
        let code = i.code;
        let k = i.k;
        let ok_opcode = match code {
            // Loads from seccomp_data: a whole, aligned word inside it.
            c if c == BPF_LD | BPF_W | BPF_ABS => {
                if k & 3 != 0 || k >= DATA_LEN {
                    return Err(VerifyError::Load(pc));
                }
                true
            }
            c if c == BPF_LD | BPF_W | BPF_LEN || c == BPF_LDX | BPF_W | BPF_LEN => true,
            c if c == BPF_LD | BPF_IMM || c == BPF_LDX | BPF_IMM => true,
            c if c == BPF_LD | BPF_MEM || c == BPF_LDX | BPF_MEM || c == BPF_ST || c == BPF_STX => {
                if k >= BPF_MEMWORDS {
                    return Err(VerifyError::Memory(pc));
                }
                true
            }
            c if c == BPF_MISC | BPF_TAX || c == BPF_MISC | BPF_TXA => true,
            c if c == BPF_RET | BPF_K || c == BPF_RET | BPF_A => true,
            c if c == BPF_ALU | BPF_NEG => true,
            c if c & 0x07 == BPF_ALU => {
                let op = c & 0xf0;
                let known = c & !0xf8 == BPF_ALU
                    && matches!(
                        op,
                        BPF_ADD | BPF_SUB | BPF_MUL | BPF_DIV | BPF_AND | BPF_OR | BPF_XOR | BPF_LSH | BPF_RSH
                    );
                let by_k = c & BPF_X == 0;
                if known && by_k && ((op == BPF_DIV && k == 0) || (matches!(op, BPF_LSH | BPF_RSH) && k >= 32)) {
                    return Err(VerifyError::Operand(pc));
                }
                known
            }
            c if c == BPF_JMP | BPF_JA => {
                // `k` counts from the next instruction and must stay inside.
                if k as usize >= len - pc - 1 {
                    return Err(VerifyError::Jump(pc));
                }
                true
            }
            c if c & 0x07 == BPF_JMP => {
                let op = c & 0xf0;
                let known = c & !0xf8 == BPF_JMP && matches!(op, BPF_JEQ | BPF_JGT | BPF_JGE | BPF_JSET);
                if known && (pc + i.jt as usize + 1 >= len || pc + i.jf as usize + 1 >= len) {
                    return Err(VerifyError::Jump(pc));
                }
                known
            }
            _ => false,
        };
        if !ok_opcode {
            return Err(VerifyError::Opcode(pc));
        }
    }
    if prog[len - 1].code & 0x07 != BPF_RET {
        return Err(VerifyError::NoReturn);
    }
    check_memory(prog)
}

/// `check_load_and_stores`: a cell may only be read on paths that wrote it.
/// Jumps go forward, so one pass in order sees every predecessor first.
fn check_memory(prog: &[Insn]) -> Result<(), VerifyError> {
    let len = prog.len();
    // Cells valid on entry to each instruction; all ones until a path reaches it.
    let mut valid: Vec<u16> = alloc::vec![0xffff; len];
    valid[0] = 0;
    for pc in 0..len {
        let i = prog[pc];
        let mut mem = valid[pc];
        match i.code {
            c if c == BPF_ST || c == BPF_STX => mem |= 1 << i.k,
            c if (c == BPF_LD | BPF_MEM || c == BPF_LDX | BPF_MEM) && mem & (1 << i.k) == 0 => {
                return Err(VerifyError::Uninitialised(pc));
            }
            _ => {}
        }
        let class = i.code & 0x07;
        if class == BPF_RET {
            continue;
        }
        if class == BPF_JMP {
            if i.code == BPF_JMP | BPF_JA {
                let to = pc + 1 + i.k as usize;
                valid[to] &= mem;
            } else {
                valid[pc + 1 + i.jt as usize] &= mem;
                valid[pc + 1 + i.jf as usize] &= mem;
            }
        } else if pc + 1 < len {
            valid[pc + 1] &= mem;
        }
    }
    Ok(())
}

/// `struct seccomp_data`: what a filter sees of a system call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Data {
    pub nr: i32,
    pub arch: u32,
    pub ip: u64,
    pub args: [u64; 6],
}

impl Data {
    /// The 32-bit word at byte `off` of the structure, in native order.
    fn word(&self, off: u32) -> u32 {
        let half = |v: u64| if off & 4 == 0 { v as u32 } else { (v >> 32) as u32 };
        match off {
            0 => self.nr as u32,
            4 => self.arch,
            8 | 12 => half(self.ip),
            16..=63 => half(self.args[(off as usize - 16) / 8]),
            _ => 0,
        }
    }
}

/// Run a verified program. Division by a zero X returns 0 (kill), as in Linux.
pub fn run(prog: &[Insn], d: &Data) -> u32 {
    let (mut a, mut x) = (0u32, 0u32);
    let mut mem = [0u32; BPF_MEMWORDS as usize];
    let mut pc = 0;
    while let Some(&i) = prog.get(pc) {
        pc += 1;
        let k = i.k;
        match i.code & 0x07 {
            BPF_LD => match i.code {
                c if c == BPF_LD | BPF_W | BPF_ABS => a = d.word(k),
                c if c == BPF_LD | BPF_W | BPF_LEN => a = DATA_LEN,
                c if c == BPF_LD | BPF_MEM => a = mem[k as usize],
                _ => a = k,
            },
            BPF_LDX => match i.code {
                c if c == BPF_LDX | BPF_W | BPF_LEN => x = DATA_LEN,
                c if c == BPF_LDX | BPF_MEM => x = mem[k as usize],
                _ => x = k,
            },
            BPF_ST => mem[k as usize] = a,
            BPF_STX => mem[k as usize] = x,
            BPF_ALU => {
                let s = if i.code & BPF_X != 0 { x } else { k };
                a = match i.code & 0xf0 {
                    BPF_ADD => a.wrapping_add(s),
                    BPF_SUB => a.wrapping_sub(s),
                    BPF_MUL => a.wrapping_mul(s),
                    BPF_DIV if s == 0 => return 0,
                    BPF_DIV => a / s,
                    BPF_OR => a | s,
                    BPF_AND => a & s,
                    BPF_XOR => a ^ s,
                    // As the in-kernel interpreter: the shift count is masked.
                    BPF_LSH => a << (s & 31),
                    BPF_RSH => a >> (s & 31),
                    BPF_NEG => a.wrapping_neg(),
                    _ => return 0,
                };
            }
            BPF_JMP => {
                if i.code == BPF_JMP | BPF_JA {
                    pc += k as usize;
                    continue;
                }
                let s = if i.code & BPF_X != 0 { x } else { k };
                let taken = match i.code & 0xf0 {
                    BPF_JEQ => a == s,
                    BPF_JGT => a > s,
                    BPF_JGE => a >= s,
                    BPF_JSET => a & s != 0,
                    _ => return 0,
                };
                pc += if taken { i.jt } else { i.jf } as usize;
            }
            BPF_RET => return if i.code & BPF_A == BPF_A { a } else { k },
            BPF_MISC => {
                if i.code & 0xf8 == BPF_TXA {
                    a = x;
                } else {
                    x = a;
                }
            }
            _ => return 0,
        }
    }
    0
}

// ---- decisions ---------------------------------------------------------

/// What the kernel does with a system call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Allow,
    /// Skip the call and return this value (0 or a negated errno).
    Return(u64),
    /// End the process, killed by this signal.
    Kill(u64),
}

/// Which actions seccomp(SECCOMP_GET_ACTION_AVAIL) reports as available.
pub fn action_available(action: u32) -> bool {
    matches!(
        action,
        SECCOMP_RET_KILL_PROCESS
            | SECCOMP_RET_KILL_THREAD
            | SECCOMP_RET_ERRNO
            | SECCOMP_RET_TRACE
            | SECCOMP_RET_LOG
            | SECCOMP_RET_ALLOW
    )
}

/// `seccomp_run_filters`' choice between two results: the lower action value
/// (compared as signed) wins; on a tie the earlier result is kept.
pub fn stricter(current: u32, new: u32) -> u32 {
    let rank = |r: u32| (r & SECCOMP_RET_ACTION_FULL) as i32;
    if rank(new) < rank(current) {
        new
    } else {
        current
    }
}

/// `__seccomp_filter`'s handling of the chosen result.
///
/// RunuX processes have one thread, cannot be traced and have no notification
/// listener: TRACE returns ENOSYS as Linux does with no tracer. TRAP and
/// USER_NOTIF (reported unavailable) and unknown actions kill with SIGSYS,
/// which is also Linux's outcome for TRAP when SIGSYS has no handler.
pub fn decide(ret: u32) -> Action {
    const ENOSYS: u64 = 38;
    let data = ret & SECCOMP_RET_DATA;
    match ret & SECCOMP_RET_ACTION_FULL {
        SECCOMP_RET_ALLOW | SECCOMP_RET_LOG => Action::Allow,
        SECCOMP_RET_ERRNO => Action::Return(0u64.wrapping_sub(u64::from(data.min(MAX_ERRNO)))),
        SECCOMP_RET_TRACE => Action::Return(0u64.wrapping_sub(ENOSYS)),
        _ => Action::Kill(SIGSYS),
    }
}

/// Strict mode: allowed, or killed by SIGKILL.
pub fn strict(nr: i32, arch: u32) -> Action {
    let list = if arch == AUDIT_ARCH_I386 { &STRICT_32 } else { &STRICT_64 };
    if list.contains(&(nr as u32)) {
        Action::Allow
    } else {
        Action::Kill(9)
    }
}

// ---- per-process state and the shared filter chains --------------------

/// A process's seccomp state. Copied on fork, kept across execve; nothing
/// clears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct State {
    pub mode: u8,
    pub no_new_privs: bool,
    /// The newest filter of the chain, in the [`Filters`] pool.
    pub filter: Option<usize>,
}

/// Errors of an install, as Linux reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// EINVAL: bad program or a different mode is already set.
    Invalid,
    /// EACCES: neither no_new_privs nor CAP_SYS_ADMIN.
    Access,
    /// ENOMEM: the chain would be too long, or no pool slot / memory.
    NoMemory,
}

struct Node {
    prog: Vec<Insn>,
    prev: Option<usize>,
    refs: u32,
}

/// Filters shared between processes: a child holds a reference to the
/// parent's newest filter, and a filter holds one on the one before it.
pub struct Filters<const N: usize> {
    nodes: [Option<Node>; N],
}

impl<const N: usize> Filters<N> {
    pub const fn new() -> Self {
        Self { nodes: [const { None }; N] }
    }

    /// Filters alive in the pool.
    pub fn count(&self) -> usize {
        self.nodes.iter().filter(|n| n.is_some()).count()
    }

    fn path_len(&self, mut at: Option<usize>) -> usize {
        let mut total = 0;
        while let Some(i) = at {
            let Some(n) = self.nodes[i].as_ref() else { break };
            total += n.prog.len() + 4;
            at = n.prev;
        }
        total
    }

    /// Verify `prog` and push it on `state`'s chain.
    pub fn attach(&mut self, state: &mut State, prog: Vec<Insn>, has_cap: bool) -> Result<(), InstallError> {
        if state.mode != SECCOMP_MODE_DISABLED && state.mode != SECCOMP_MODE_FILTER {
            return Err(InstallError::Invalid);
        }
        // As seccomp_prepare_filter: the privilege check comes first.
        if !state.no_new_privs && !has_cap {
            return Err(InstallError::Access);
        }
        verify(&prog).map_err(|_| InstallError::Invalid)?;
        if prog.len() + self.path_len(state.filter) > MAX_INSNS_PER_PATH {
            return Err(InstallError::NoMemory);
        }
        let slot = self.nodes.iter().position(|n| n.is_none()).ok_or(InstallError::NoMemory)?;
        // The new node takes over the process's reference to the old top.
        self.nodes[slot] = Some(Node { prog, prev: state.filter, refs: 1 });
        state.filter = Some(slot);
        state.mode = SECCOMP_MODE_FILTER;
        Ok(())
    }

    /// A new holder (a forked child) of `state`'s chain.
    pub fn retain(&mut self, state: &State) {
        if let Some(n) = state.filter.and_then(|i| self.nodes[i].as_mut()) {
            n.refs += 1;
        }
    }

    /// Drop `state`'s reference, freeing filters nothing else holds.
    pub fn release(&mut self, state: &State) {
        let mut at = state.filter;
        while let Some(i) = at {
            let Some(n) = self.nodes[i].as_mut() else { break };
            n.refs -= 1;
            if n.refs > 0 {
                break;
            }
            at = n.prev;
            self.nodes[i] = None;
        }
    }

    /// Run the chain, newest first, and keep the strictest result.
    pub fn evaluate(&self, state: &State, d: &Data) -> u32 {
        let mut ret = SECCOMP_RET_ALLOW;
        let mut at = state.filter;
        while let Some(i) = at {
            let Some(n) = self.nodes[i].as_ref() else { return SECCOMP_RET_KILL_PROCESS };
            ret = stricter(ret, run(&n.prog, d));
            at = n.prev;
        }
        ret
    }
}

impl<const N: usize> Default for Filters<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The action for a call under `state`.
pub fn check<const N: usize>(filters: &Filters<N>, state: &State, d: &Data) -> Action {
    match state.mode {
        SECCOMP_MODE_STRICT => strict(d.nr, d.arch),
        SECCOMP_MODE_FILTER => decide(filters.evaluate(state, d)),
        _ => Action::Allow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn stmt(code: u16, k: u32) -> Insn {
        Insn::new(code, 0, 0, k)
    }
    const fn jump(code: u16, k: u32, jt: u8, jf: u8) -> Insn {
        Insn::new(code, jt, jf, k)
    }
    const LD_NR: Insn = stmt(BPF_LD | BPF_W | BPF_ABS, 0);
    const LD_ARCH: Insn = stmt(BPF_LD | BPF_W | BPF_ABS, 4);

    fn data(nr: i32) -> Data {
        Data { nr, arch: AUDIT_ARCH_X86_64, ip: 0x40_1000, args: [0; 6] }
    }

    /// The usual filter: kill other ABIs, refuse getppid with EPERM, kill
    /// on kill(2), allow the rest.
    fn sample() -> Vec<Insn> {
        alloc::vec![
            LD_ARCH,
            jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH_X86_64, 1, 0),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
            LD_NR,
            jump(BPF_JMP | BPF_JEQ | BPF_K, 110, 0, 1),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | 1),
            jump(BPF_JMP | BPF_JEQ | BPF_K, 62, 0, 1),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_THREAD),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        ]
    }

    #[test]
    fn sample_filter_decisions() {
        let p = sample();
        assert_eq!(verify(&p), Ok(()));
        assert_eq!(decide(run(&p, &data(39))), Action::Allow);
        assert_eq!(decide(run(&p, &data(110))), Action::Return(err(1)));
        assert_eq!(decide(run(&p, &data(62))), Action::Kill(SIGSYS));
        let i386 = Data { arch: AUDIT_ARCH_I386, ..data(39) };
        assert_eq!(decide(run(&p, &i386)), Action::Kill(SIGSYS));
    }

    fn err(e: u64) -> u64 {
        0u64.wrapping_sub(e)
    }

    #[test]
    fn refuses_bad_programs() {
        let ret = stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);
        assert_eq!(verify(&[]), Err(VerifyError::Length));
        assert_eq!(verify(&alloc::vec![ret; BPF_MAXINSNS + 1]), Err(VerifyError::Length));
        assert_eq!(verify(&alloc::vec![ret; BPF_MAXINSNS]), Ok(()));
        // Loads outside, unaligned, or of packet bytes.
        assert_eq!(verify(&[stmt(BPF_LD | BPF_W | BPF_ABS, 64), ret]), Err(VerifyError::Load(0)));
        assert_eq!(verify(&[stmt(BPF_LD | BPF_W | BPF_ABS, 2), ret]), Err(VerifyError::Load(0)));
        assert_eq!(verify(&[stmt(BPF_LD | 0x10 | BPF_ABS, 0), ret]), Err(VerifyError::Opcode(0)));
        assert_eq!(verify(&[stmt(BPF_LD | BPF_W | 0x40, 0), ret]), Err(VerifyError::Opcode(0)));
        // BPF_MOD is not in seccomp's list.
        assert_eq!(verify(&[stmt(BPF_ALU | BPF_MOD | BPF_K, 3), ret]), Err(VerifyError::Opcode(0)));
        assert_eq!(verify(&[stmt(BPF_ALU | BPF_DIV | BPF_K, 0), ret]), Err(VerifyError::Operand(0)));
        assert_eq!(verify(&[stmt(BPF_ALU | BPF_LSH | BPF_K, 32), ret]), Err(VerifyError::Operand(0)));
        assert_eq!(verify(&[stmt(BPF_ST, 16), ret]), Err(VerifyError::Memory(0)));
        // By register the operand is checked at run time; NEG has no X form.
        assert_eq!(verify(&[stmt(BPF_ALU | BPF_DIV | BPF_X, 0), ret]), Ok(()));
        assert_eq!(verify(&[stmt(BPF_ALU | BPF_NEG | BPF_X, 0), ret]), Err(VerifyError::Opcode(0)));
        assert_eq!(verify(&[jump(BPF_JMP | BPF_JA | BPF_X, 0, 0, 0), ret]), Err(VerifyError::Opcode(0)));
        // Jumps past the end (JA at the last-but-one may only jump 0).
        assert_eq!(verify(&[stmt(BPF_JMP | BPF_JA, 1), ret]), Err(VerifyError::Jump(0)));
        assert_eq!(verify(&[stmt(BPF_JMP | BPF_JA, 0), ret]), Ok(()));
        assert_eq!(verify(&[jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 1, 0), ret]), Err(VerifyError::Jump(0)));
        assert_eq!(verify(&[jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 0, 1), ret]), Err(VerifyError::Jump(0)));
        // A huge JA cannot wrap into a backward jump.
        assert_eq!(verify(&[stmt(BPF_JMP | BPF_JA, u32::MAX), ret]), Err(VerifyError::Jump(0)));
        // Must end with a return.
        assert_eq!(verify(&[ret, LD_NR]), Err(VerifyError::NoReturn));
        // Unknown classes of opcodes.
        assert_eq!(verify(&[stmt(0xffff, 0), ret]), Err(VerifyError::Opcode(0)));
        assert_eq!(verify(&[stmt(BPF_RET | 0x18, 0)]), Err(VerifyError::Opcode(0)));
    }

    #[test]
    fn interpreter_arithmetic_store_and_jumps() {
        let k = |op: u16, v: u32| stmt(BPF_ALU | op | BPF_K, v);
        let p = [
            stmt(BPF_LD | BPF_IMM, 100),
            k(BPF_SUB, 30),   // 70
            k(BPF_MUL, 3),    // 210 = 0xd2
            k(BPF_DIV, 7),    // 30 = 0x1e
            k(BPF_OR, 0x100), // 0x11e
            k(BPF_AND, 0xf0f), // 0x10e
            k(BPF_XOR, 0xff), // 0x1f1
            k(BPF_RSH, 4),    // 0x1f = 31
            stmt(BPF_MISC | BPF_TAX, 0),
            stmt(BPF_STX, 2),
            stmt(BPF_LD | BPF_IMM, 0),
            stmt(BPF_LD | BPF_MEM, 2), // 31 again, from X through memory
            jump(BPF_JMP | BPF_JGT | BPF_K, 30, 1, 0),
            stmt(BPF_RET | BPF_K, 1),
            jump(BPF_JMP | BPF_JGE | BPF_K, 31, 1, 0),
            stmt(BPF_RET | BPF_K, 2),
            jump(BPF_JMP | BPF_JGT | BPF_K, 31, 0, 1),
            stmt(BPF_RET | BPF_K, 3),
            jump(BPF_JMP | BPF_JGE | BPF_K, 32, 0, 1),
            stmt(BPF_RET | BPF_K, 4),
            stmt(BPF_JMP | BPF_JA, 1),
            stmt(BPF_RET | BPF_K, 5),
            stmt(BPF_RET | BPF_A, 0),
        ];
        assert_eq!(verify(&p), Ok(()));
        assert_eq!(run(&p, &data(0)), 31);
    }

    #[test]
    fn scratch_memory_must_be_written_first() {
        let ret_a = stmt(BPF_RET | BPF_A, 0);
        assert_eq!(verify(&[stmt(BPF_LD | BPF_MEM, 3), ret_a]), Err(VerifyError::Uninitialised(0)));
        let ok = [stmt(BPF_LD | BPF_IMM, 7), stmt(BPF_ST, 3), stmt(BPF_LDX | BPF_MEM, 3), stmt(BPF_MISC | BPF_TXA, 0), ret_a];
        assert_eq!(verify(&ok), Ok(()));
        assert_eq!(run(&ok, &data(0)), 7);
        // Written on one branch only: refused at the join.
        let one_path = [
            LD_NR,
            jump(BPF_JMP | BPF_JEQ | BPF_K, 1, 0, 1),
            stmt(BPF_ST, 0),
            stmt(BPF_LD | BPF_MEM, 0),
            ret_a,
        ];
        assert_eq!(verify(&one_path), Err(VerifyError::Uninitialised(3)));
    }

    #[test]
    fn interpreter_arithmetic_and_args() {
        let mut d = data(1);
        d.args[1] = 0x1234_5678_9abc_def0;
        d.ip = 0xdead_beef_0000_0001;
        let load = |off| [stmt(BPF_LD | BPF_W | BPF_ABS, off), stmt(BPF_RET | BPF_A, 0)];
        assert_eq!(run(&load(24), &d), 0x9abc_def0);
        assert_eq!(run(&load(28), &d), 0x1234_5678);
        assert_eq!(run(&load(8), &d), 1);
        assert_eq!(run(&load(12), &d), 0xdead_beef);
        assert_eq!(run(&load(4), &d), AUDIT_ARCH_X86_64);
        let p = [
            stmt(BPF_LD | BPF_IMM, 100),
            stmt(BPF_LDX | BPF_IMM, 0),
            stmt(BPF_ALU | BPF_DIV | BPF_X, 0),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        ];
        assert_eq!(verify(&p), Ok(()));
        // Division by a zero register ends the program with 0: kill.
        assert_eq!(decide(run(&p, &d)), Action::Kill(SIGSYS));
        let p = [
            stmt(BPF_LD | BPF_IMM, 5),
            stmt(BPF_ALU | BPF_NEG, 0),
            stmt(BPF_ALU | BPF_ADD | BPF_K, 6),
            stmt(BPF_ALU | BPF_LSH | BPF_K, 4),
            stmt(BPF_LD | BPF_W | BPF_LEN, 0),
            stmt(BPF_RET | BPF_A, 0),
        ];
        assert_eq!(run(&p, &d), 64);
        let p = [
            stmt(BPF_LD | BPF_IMM, 5),
            stmt(BPF_ALU | BPF_NEG, 0),
            stmt(BPF_ALU | BPF_ADD | BPF_K, 6),
            stmt(BPF_ALU | BPF_LSH | BPF_K, 4),
            jump(BPF_JMP | BPF_JSET | BPF_K, 0x10, 0, 1),
            stmt(BPF_RET | BPF_A, 0),
            stmt(BPF_RET | BPF_K, 0),
        ];
        assert_eq!(run(&p, &d), 16);
    }

    #[test]
    fn errno_and_unsupported_actions() {
        assert_eq!(decide(SECCOMP_RET_ERRNO | 0xffff), Action::Return(err(4095)));
        assert_eq!(decide(SECCOMP_RET_ERRNO), Action::Return(0));
        assert_eq!(decide(SECCOMP_RET_TRACE | 5), Action::Return(err(38)));
        assert_eq!(decide(SECCOMP_RET_LOG), Action::Allow);
        assert_eq!(decide(SECCOMP_RET_TRAP), Action::Kill(SIGSYS));
        assert_eq!(decide(0x1234_0000), Action::Kill(SIGSYS));
        assert!(!action_available(SECCOMP_RET_TRAP) && action_available(SECCOMP_RET_ERRNO));
        assert_eq!(strict(60, AUDIT_ARCH_X86_64), Action::Allow);
        assert_eq!(strict(231, AUDIT_ARCH_X86_64), Action::Kill(9));
        assert_eq!(strict(1, AUDIT_ARCH_I386), Action::Allow);
    }

    #[test]
    fn strictest_result_wins() {
        assert_eq!(stricter(SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO | 1), SECCOMP_RET_ERRNO | 1);
        assert_eq!(stricter(SECCOMP_RET_ERRNO | 1, SECCOMP_RET_ERRNO | 2), SECCOMP_RET_ERRNO | 1);
        assert_eq!(stricter(SECCOMP_RET_KILL_THREAD, SECCOMP_RET_KILL_PROCESS), SECCOMP_RET_KILL_PROCESS);
        assert_eq!(stricter(SECCOMP_RET_KILL_PROCESS, SECCOMP_RET_ALLOW), SECCOMP_RET_KILL_PROCESS);
    }

    #[test]
    fn chains_are_shared_and_freed() {
        let mut pool: Filters<4> = Filters::new();
        let mut parent = State::default();
        let allow = alloc::vec![stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW)];
        // Root (CAP_SYS_ADMIN) may install without no_new_privs; others may not.
        assert_eq!(pool.attach(&mut State::default(), allow.clone(), false), Err(InstallError::Access));
        assert_eq!(pool.attach(&mut parent, Vec::new(), true), Err(InstallError::Invalid));
        parent.no_new_privs = true;
        pool.attach(&mut parent, sample(), false).unwrap();
        assert_eq!(parent.mode, SECCOMP_MODE_FILTER);
        // fork: the child shares the chain, then adds its own filter.
        let mut child = parent;
        pool.retain(&child);
        let deny_getpid = alloc::vec![
            LD_NR,
            jump(BPF_JMP | BPF_JEQ | BPF_K, 39, 0, 1),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | 13),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
        ];
        pool.attach(&mut child, deny_getpid, false).unwrap();
        assert_eq!(pool.count(), 2);
        assert_eq!(check(&pool, &child, &data(39)), Action::Return(err(13)));
        assert_eq!(check(&pool, &child, &data(110)), Action::Return(err(1)));
        assert_eq!(check(&pool, &parent, &data(39)), Action::Allow);
        // The parent leaves first: the child keeps both filters.
        pool.release(&parent);
        assert_eq!(pool.count(), 2);
        assert_eq!(check(&pool, &child, &data(62)), Action::Kill(SIGSYS));
        pool.release(&child);
        assert_eq!(pool.count(), 0);
        // A strict process cannot add filters.
        let mut s = State { mode: SECCOMP_MODE_STRICT, ..State::default() };
        assert_eq!(pool.attach(&mut s, allow, true), Err(InstallError::Invalid));
    }

    #[test]
    fn pool_and_path_limits() {
        let mut pool: Filters<2> = Filters::new();
        let mut s = State { no_new_privs: true, ..State::default() };
        let allow = alloc::vec![stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW)];
        pool.attach(&mut s, allow.clone(), false).unwrap();
        pool.attach(&mut s, allow.clone(), false).unwrap();
        assert_eq!(pool.attach(&mut s, allow, false), Err(InstallError::NoMemory));
        pool.release(&s);
        assert_eq!(pool.count(), 0);
        let mut big: Filters<16> = Filters::new();
        let mut s = State { no_new_privs: true, ..State::default() };
        let full = alloc::vec![stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW); BPF_MAXINSNS];
        for _ in 0..7 {
            big.attach(&mut s, full.clone(), false).unwrap();
        }
        // 7 * (4096 + 4) + 4096 > 32768.
        assert_eq!(big.attach(&mut s, full, false), Err(InstallError::NoMemory));
        big.release(&s);
        assert_eq!(big.count(), 0);
    }

    #[test]
    fn decode_little_endian() {
        let b = [0x15, 0x00, 0x01, 0x02, 0x3e, 0x00, 0x00, 0xc0];
        assert_eq!(decode(&b), alloc::vec![Insn::new(0x15, 1, 2, AUDIT_ARCH_X86_64)]);
    }
}
