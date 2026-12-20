// SPDX-License-Identifier: GPL-2.0-only
// seccomp(2) and the seccomp/no_new_privs options of prctl(2) for Linux
// processes. The decisions (filter verification, the BPF interpreter, chain
// ordering) are in `kcore::seccomp`; this file holds the per-process state and
// reads the arguments from user memory. Behaviour follows Linux
// kernel/seccomp.c; see kcore::seccomp for what differs and for provenance.
//
// The state is indexed by task id like `linux::TABLE` and, like it, is only
// touched on CPU 0 with interrupts masked.
use crate::cpu::{irq_restore, irq_save};
use crate::sched::MAX_TASKS;
use crate::sync::Global;
use crate::uspace::AddressSpace;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, Ordering};
use kcore::linux::errno;
use kcore::seccomp::{self as sc, Action, Data, Filters, InstallError, State};

/// Not in kcore::linux::errno.
const EOPNOTSUPP: u64 = 95;
/// Filters alive at once, over all processes.
const MAX_FILTERS: usize = 32;

/// Each task's mode, read without a lock on every system call.
static MODE: [AtomicU8; MAX_TASKS] = [const { AtomicU8::new(0) }; MAX_TASKS];
static STATE: Global<[State; MAX_TASKS]> = Global::new([State { mode: 0, no_new_privs: false, filter: None }; MAX_TASKS]);
static POOL: Global<Filters<MAX_FILTERS>> = Global::new(Filters::new());

fn with<R>(f: impl FnOnce(&mut [State; MAX_TASKS], &mut Filters<MAX_FILTERS>) -> R) -> R {
    let flags = irq_save();
    // SAFETY: interrupts are masked on the only CPU that runs processes and `f`
    // neither yields nor calls `with`, so these are the only references.
    let r = unsafe { f(&mut *STATE.as_ptr(), &mut *POOL.as_ptr()) };
    irq_restore(flags);
    r
}

fn publish(pid: usize, s: &State) {
    MODE[pid].store(s.mode, Ordering::Relaxed);
}

/// Whether `pid` has no seccomp mode, so that every call is allowed.
#[inline]
pub fn disabled(pid: usize) -> bool {
    MODE[pid].load(Ordering::Relaxed) == sc::SECCOMP_MODE_DISABLED
}

/// The action for system call `nr` of `pid`. With no mode set this is one
/// load and one comparison.
#[inline]
pub fn enter(pid: usize, nr: u64, args: [u64; 6], ip: u64, arch: u32) -> Action {
    if MODE[pid].load(Ordering::Relaxed) == sc::SECCOMP_MODE_DISABLED {
        return Action::Allow;
    }
    let d = Data { nr: nr as u32 as i32, arch, ip, args };
    with(|states, pool| sc::check(pool, &states[pid], &d))
}

/// `fork`: the child starts with the parent's mode, flag and chain.
pub fn fork(parent: usize, child: usize) {
    with(|states, pool| {
        let s = states[parent];
        pool.retain(&s);
        states[child] = s;
        publish(child, &s);
    });
}

/// The process left: drop its chain and clear the slot.
pub fn exit(pid: usize) {
    with(|states, pool| {
        pool.release(&states[pid]);
        states[pid] = State::default();
        publish(pid, &states[pid]);
    });
}

/// Filters alive (for leak checks).
pub fn filters() -> usize {
    with(|_, pool| pool.count())
}

/// The only user is root, which holds CAP_SYS_ADMIN.
const HAS_CAP_SYS_ADMIN: bool = true;

fn set_strict(pid: usize) -> Result<u64, u64> {
    with(|states, _| {
        let s = &mut states[pid];
        // A filter process may not switch to strict (seccomp_may_assign_mode).
        if s.mode != sc::SECCOMP_MODE_DISABLED && s.mode != sc::SECCOMP_MODE_STRICT {
            return Err(errno::EINVAL);
        }
        s.mode = sc::SECCOMP_MODE_STRICT;
        publish(pid, s);
        Ok(0)
    })
}

/// Read a `struct sock_fprog` and the program it points at.
fn read_program(space: &AddressSpace, fprog: u64) -> Result<Vec<sc::Insn>, u64> {
    let mut head = [0u8; 16];
    space.copy_from_user(fprog, 16, &mut head).ok_or(errno::EFAULT)?;
    let len = usize::from(u16::from_le_bytes([head[0], head[1]]));
    let ptr = u64::from_le_bytes(head[8..16].try_into().unwrap_or([0; 8]));
    if len == 0 || len > sc::BPF_MAXINSNS {
        return Err(errno::EINVAL);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len * 8).map_err(|_| errno::ENOMEM)?;
    bytes.resize(len * 8, 0);
    space.copy_from_user(ptr, (len * 8) as u64, &mut bytes).ok_or(errno::EFAULT)?;
    let mut prog = Vec::new();
    prog.try_reserve_exact(len).map_err(|_| errno::ENOMEM)?;
    prog.extend(sc::decode(&bytes));
    Ok(prog)
}

fn set_filter(pid: usize, space: &AddressSpace, fprog: u64) -> Result<u64, u64> {
    let prog = read_program(space, fprog)?;
    with(|states, pool| {
        let s = &mut states[pid];
        let r = pool.attach(s, prog, HAS_CAP_SYS_ADMIN);
        publish(pid, s);
        r.map(|()| 0).map_err(|e| match e {
            InstallError::Invalid => errno::EINVAL,
            InstallError::Access => errno::EACCES,
            InstallError::NoMemory => errno::ENOMEM,
        })
    })
}

/// seccomp(2).
pub fn seccomp(pid: usize, space: &AddressSpace, op: u64, flags: u64, uargs: u64) -> Result<u64, u64> {
    match op {
        sc::SECCOMP_SET_MODE_STRICT if flags == 0 && uargs == 0 => set_strict(pid),
        // No flags (TSYNC, LOG, NEW_LISTENER...) are supported.
        sc::SECCOMP_SET_MODE_FILTER if flags == 0 => set_filter(pid, space, uargs),
        sc::SECCOMP_GET_ACTION_AVAIL if flags == 0 => {
            let mut word = [0u8; 4];
            space.copy_from_user(uargs, 4, &mut word).ok_or(errno::EFAULT)?;
            if sc::action_available(u32::from_le_bytes(word)) {
                Ok(0)
            } else {
                Err(EOPNOTSUPP)
            }
        }
        _ => Err(errno::EINVAL),
    }
}

/// prctl(2): the seccomp and no_new_privs options; others are EINVAL.
pub fn prctl(pid: usize, space: &AddressSpace, a: [u64; 6]) -> Result<u64, u64> {
    match a[0] {
        sc::PR_SET_NO_NEW_PRIVS => {
            if a[1] != 1 || a[2] != 0 || a[3] != 0 || a[4] != 0 {
                return Err(errno::EINVAL);
            }
            with(|states, _| states[pid].no_new_privs = true);
            Ok(0)
        }
        sc::PR_GET_NO_NEW_PRIVS => {
            if a[1] != 0 || a[2] != 0 || a[3] != 0 || a[4] != 0 {
                return Err(errno::EINVAL);
            }
            Ok(u64::from(with(|states, _| states[pid].no_new_privs)))
        }
        sc::PR_GET_SECCOMP => Ok(u64::from(with(|states, _| states[pid].mode))),
        sc::PR_SET_SECCOMP => match a[1] {
            1 => seccomp(pid, space, sc::SECCOMP_SET_MODE_STRICT, 0, 0),
            2 => seccomp(pid, space, sc::SECCOMP_SET_MODE_FILTER, 0, a[2]),
            _ => Err(errno::EINVAL),
        },
        _ => Err(errno::EINVAL),
    }
}
