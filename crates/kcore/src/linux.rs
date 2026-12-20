//! Linux x86_64 ABI state that needs no hardware. Mirrors
//! `specs/lean4/RunuxSpec/LinuxAbi.lean`.

/// Error numbers, as in `asm-generic/errno*.h`.
pub mod errno {
    pub const EPERM: u64 = 1;
    pub const ENOENT: u64 = 2;
    pub const ESRCH: u64 = 3;
    pub const EINTR: u64 = 4;
    pub const E2BIG: u64 = 7;
    pub const ENOEXEC: u64 = 8;
    pub const EBADF: u64 = 9;
    pub const ECHILD: u64 = 10;
    pub const EAGAIN: u64 = 11;
    pub const ENOMEM: u64 = 12;
    pub const EACCES: u64 = 13;
    pub const EFAULT: u64 = 14;
    pub const EEXIST: u64 = 17;
    pub const ENODEV: u64 = 19;
    pub const EBUSY: u64 = 16;
    pub const ENOTDIR: u64 = 20;
    pub const EISDIR: u64 = 21;
    pub const EINVAL: u64 = 22;
    pub const ENFILE: u64 = 23;
    pub const EMFILE: u64 = 24;
    pub const ENOTTY: u64 = 25;
    pub const ENOSPC: u64 = 28;
    pub const ESPIPE: u64 = 29;
    pub const EPIPE: u64 = 32;
    pub const ERANGE: u64 = 34;
    pub const ENAMETOOLONG: u64 = 36;
    pub const ENOSYS: u64 = 38;
    pub const ENOTEMPTY: u64 = 39;
    pub const EOPNOTSUPP: u64 = 95;
}

/// `errRet`: the `rax` value for failure `e`.
///
/// `0 - e` modulo 2^64, written with `wrapping_sub` because Aeneas has no
/// model of `wrapping_neg` (see `specs/aeneas/`).
pub const fn err_ret(e: u64) -> u64 {
    0u64.wrapping_sub(e)
}

/// RFLAGS bits `syscall` clears: TF IF DF IOPL NT AC.
pub const FMASK: u64 = 0x47700;

/// `sysretOk`: may this return use `SYSRET`?
pub fn sysret_ok(base: u64, top: u64, rip: u64, rcx: u64, rflags: u64, r11: u64) -> bool {
    base <= rip && rip < top && rcx == rip && r11 == rflags
}

pub const fn exit_status(code: u64) -> u32 {
    ((code & 0xFF) << 8) as u32
}

pub const fn signal_status(sig: u64) -> u32 {
    (sig & 0x7F) as u32
}

/// `mxcsrOk`: may this MXCSR be loaded? `FXRSTOR` faults on a reserved bit. A
/// zero mask means the CPU predates the field.
pub const fn mxcsr_ok(cpu_mask: u32, value: u32) -> bool {
    value & !(if cpu_mask == 0 { 0xFFBF } else { cpu_mask }) == 0
}

// ---- descriptors -------------------------------------------------------

pub const MAX_FDS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fd {
    pub file: usize,
    pub cloexec: bool,
}

#[derive(Clone, Copy)]
pub struct FdTable(pub [Option<Fd>; MAX_FDS]);

impl FdTable {
    pub const EMPTY: Self = Self([None; MAX_FDS]);

    /// `lowestFree`. Index loops instead of iterator adapters so that
    /// Aeneas translates these methods (see `specs/aeneas/`).
    pub fn insert(&mut self, fd: Fd) -> Option<usize> {
        let mut i = 0;
        while i < MAX_FDS {
            if self.0[i].is_none() {
                self.0[i] = Some(fd);
                return Some(i);
            }
            i += 1;
        }
        None
    }

    pub fn get(&self, fd: u64) -> Option<Fd> {
        if fd < MAX_FDS as u64 {
            self.0[fd as usize]
        } else {
            None
        }
    }

    pub fn remove(&mut self, fd: u64) -> Option<Fd> {
        if fd < MAX_FDS as u64 {
            let old = self.0[fd as usize];
            self.0[fd as usize] = None;
            old
        } else {
            None
        }
    }

    /// `dup2`: put `new` in slot `fd` and return the entry it replaces, which
    /// the caller must drop. Out of range, nothing changes and the result is
    /// `None`, so callers check `fd < MAX_FDS` first (Linux answers EBADF).
    pub fn insert_at(&mut self, fd: u64, new: Fd) -> Option<Fd> {
        if fd < MAX_FDS as u64 {
            let old = self.0[fd as usize];
            self.0[fd as usize] = Some(new);
            old
        } else {
            None
        }
    }

    /// `F_DUPFD`: the lowest free slot that is at least `min`.
    pub fn insert_from(&mut self, min: u64, fd: Fd) -> Option<usize> {
        let mut i = if min < MAX_FDS as u64 { min as usize } else { MAX_FDS };
        while i < MAX_FDS {
            if self.0[i].is_none() {
                self.0[i] = Some(fd);
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// `F_SETFD`: set the close-on-exec flag of an open slot.
    pub fn set_cloexec(&mut self, fd: u64, cloexec: bool) -> bool {
        if fd < MAX_FDS as u64 {
            if let Some(entry) = self.0[fd as usize].as_mut() {
                entry.cloexec = cloexec;
                return true;
            }
        }
        false
    }
}

/// Reference-counted open-file descriptions.
pub struct Files<T: Copy, const N: usize> {
    slots: [Option<(T, u32)>; N],
}

impl<T: Copy, const N: usize> Files<T, N> {
    pub const fn new() -> Self {
        Self { slots: [None; N] }
    }

    pub fn open(&mut self, kind: T) -> Option<usize> {
        let i = self.slots.iter().position(Option::is_none)?;
        self.slots[i] = Some((kind, 1));
        Some(i)
    }

    pub fn get(&self, i: usize) -> Option<T> {
        self.slots.get(i)?.map(|s| s.0)
    }

    /// Replace the description in slot `i`, such as a moved read position.
    pub fn set(&mut self, i: usize, kind: T) {
        if let Some(Some((old, _))) = self.slots.get_mut(i) {
            *old = kind;
        }
    }

    pub fn retain(&mut self, i: usize) {
        if let Some(Some((_, rc))) = self.slots.get_mut(i) {
            *rc += 1;
        }
    }

    /// Drop one reference; returns the description when it was the last.
    pub fn release(&mut self, i: usize) -> Option<T> {
        let slot = self.slots.get_mut(i)?;
        let (kind, rc) = slot.as_mut()?;
        *rc -= 1;
        let last = (*rc == 0).then_some(*kind);
        if last.is_some() {
            *slot = None;
        }
        last
    }

    pub fn any(&self, mut f: impl FnMut(T) -> bool) -> bool {
        self.slots.iter().flatten().any(|s| f(s.0))
    }

    pub fn count(&self) -> usize {
        self.slots.iter().flatten().count()
    }
}

impl<T: Copy, const N: usize> Default for Files<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

// ---- pipes -------------------------------------------------------------

pub const PIPE_SIZE: usize = 4096;

/// A bounded FIFO of bytes.
pub struct Pipe {
    buf: [u8; PIPE_SIZE],
    head: usize,
    len: usize,
}

impl Pipe {
    pub const fn new() -> Self {
        Self { buf: [0; PIPE_SIZE], head: 0, len: 0 }
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn space(&self) -> usize {
        PIPE_SIZE - self.len
    }

    pub fn write(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(self.space());
        let mut k = 0;
        while k < n {
            self.buf[(self.head + self.len + k) % PIPE_SIZE] = data[k];
            k += 1;
        }
        self.len += n;
        n
    }

    pub fn read(&mut self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.len);
        let mut k = 0;
        while k < n {
            out[k] = self.buf[(self.head + k) % PIPE_SIZE];
            k += 1;
        }
        self.head = (self.head + n) % PIPE_SIZE;
        self.len -= n;
        n
    }
}

impl Default for Pipe {
    fn default() -> Self {
        Self::new()
    }
}

// ---- signals -----------------------------------------------------------

pub const NSIG: u64 = 64;
pub const SIGILL: u64 = 4;
pub const SIGTRAP: u64 = 5;
pub const SIGFPE: u64 = 8;
pub const SIGKILL: u64 = 9;
pub const SIGSEGV: u64 = 11;
pub const SIGPIPE: u64 = 13;
pub const SIGCHLD: u64 = 17;
pub const SIGSTOP: u64 = 19;

pub const SIG_DFL: u64 = 0;
pub const SIG_IGN: u64 = 1;
pub const SA_RESTORER: u64 = 0x0400_0000;
pub const SA_RESTART: u64 = 0x1000_0000;
pub const SA_NODEFER: u64 = 0x4000_0000;

/// `struct kernel_sigaction` for x86_64.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct SigAction {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
}

const DFL: SigAction = SigAction { handler: SIG_DFL, flags: 0, restorer: 0, mask: 0 };

pub const fn bit(sig: u64) -> u64 {
    1 << (sig - 1)
}

/// `block`: SIGKILL and SIGSTOP are never blocked.
pub const fn blockable(mask: u64) -> u64 {
    mask & !(bit(SIGKILL) | bit(SIGSTOP))
}

/// CHLD, CONT, URG, WINCH are ignored by default. There is no job control, so
/// the stop signals are ignored too.
#[allow(clippy::manual_range_contains)]
fn ignored_by_default(sig: u64) -> bool {
    // Comparisons rather than a `matches!` on ranges or `contains`: Aeneas
    // has no model of `RangeInclusive::contains`, and the Lean translation of
    // a match on integer literals is slow to reason about.
    (17 <= sig && sig <= 23) || sig == 28
}

#[derive(Debug, PartialEq)]
pub enum Delivery {
    Terminate(u64),
    Handle(u64, SigAction),
}

#[derive(Clone, Copy)]
pub struct SigState {
    actions: [SigAction; NSIG as usize],
    pending: u64,
    pub blocked: u64,
}

impl SigState {
    pub const fn new() -> Self {
        Self { actions: [DFL; NSIG as usize], pending: 0, blocked: 0 }
    }

    // Not `(1..=NSIG).contains(&sig)`: Aeneas has no model of
    // `RangeInclusive::contains`.
    #[allow(clippy::manual_range_contains)]
    pub fn valid(sig: u64) -> bool {
        1 <= sig && sig <= NSIG
    }

    pub fn action(&self, sig: u64) -> SigAction {
        self.actions[(sig - 1) as usize]
    }

    /// False for an invalid number, or SIGKILL and SIGSTOP.
    pub fn set_action(&mut self, sig: u64, action: SigAction) -> bool {
        let ok = Self::valid(sig) && sig != SIGKILL && sig != SIGSTOP;
        if ok {
            self.actions[(sig - 1) as usize] = action;
        }
        ok
    }

    fn ignores(&self, sig: u64) -> bool {
        let handler = self.action(sig).handler;
        if handler == SIG_IGN {
            true
        } else if handler == SIG_DFL {
            ignored_by_default(sig)
        } else {
            false
        }
    }

    pub fn send(&mut self, sig: u64) {
        if Self::valid(sig) && !self.ignores(sig) {
            self.pending |= bit(sig);
        }
    }

    fn ready(&self) -> u64 {
        self.pending & !self.blocked
    }

    pub fn kill_pending(&self) -> bool {
        self.pending & bit(SIGKILL) != 0
    }

    /// The action of the signal that would be delivered now.
    pub fn peek(&self) -> Option<SigAction> {
        let r = self.ready();
        (r != 0).then(|| self.action(u64::from(r.trailing_zeros()) + 1))
    }

    /// Take the next deliverable signal. A handler runs with its mask blocked.
    pub fn take(&mut self) -> Option<Delivery> {
        loop {
            let sig = if self.kill_pending() {
                SIGKILL
            } else if self.ready() != 0 {
                u64::from(self.ready().trailing_zeros()) + 1
            } else {
                return None;
            };
            self.pending &= !bit(sig);
            if self.ignores(sig) {
                continue;
            }
            let a = self.action(sig);
            if a.handler == SIG_DFL {
                return Some(Delivery::Terminate(sig));
            }
            let own = if a.flags & SA_NODEFER != 0 { 0 } else { bit(sig) };
            self.blocked = blockable(self.blocked | a.mask | own);
            return Some(Delivery::Handle(sig, a));
        }
    }

    pub fn forked(&self) -> Self {
        Self { pending: 0, ..*self }
    }

    /// `execve`: caught signals revert to the default; ignored ones stay.
    pub fn exec(&mut self) {
        for a in &mut self.actions {
            if a.handler != SIG_IGN {
                *a = DFL;
            }
        }
    }
}

impl Default for SigState {
    fn default() -> Self {
        Self::new()
    }
}

// ---- program start and time --------------------------------------------

const AT_PAGESZ: u64 = 6;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_RANDOM: u64 = 25;

/// What the program loader knows about the image, for the auxiliary vector.
#[derive(Clone, Copy)]
pub struct AuxInfo {
    /// Where the program headers are mapped, and how many there are.
    pub phdr: u64,
    pub phnum: u64,
    /// Sixteen bytes for the C library's stack and pointer guards.
    pub random: [u8; 16],
}

/// Build the initial stack of a program in `out`, which will be copied to end
/// at `top` (16-byte aligned): argc, argv, envp, auxv, the random bytes, then
/// the strings.
/// Returns the stack pointer and the number of bytes used at the end of `out`.
pub fn build_stack(
    args: &[&[u8]],
    envs: &[&[u8]],
    aux: AuxInfo,
    top: u64,
    out: &mut [u8],
) -> Option<(u64, usize)> {
    let strings: usize = args.iter().chain(envs).map(|s| s.len() + 1).sum();
    // Five auxiliary entries and the terminator.
    let words = 1 + args.len() + 1 + envs.len() + 1 + 12;
    let used = (strings + 16 + words * 8).checked_next_multiple_of(16)?;
    let start = out.len().checked_sub(used)?;
    let sp = top.checked_sub(used as u64)?;
    let image = &mut out[start..];
    image.fill(0);
    let mut at = used - strings;
    let mut word = 0;
    let mut push = |image: &mut [u8], v: u64| {
        image[word..word + 8].copy_from_slice(&v.to_le_bytes());
        word += 8;
    };
    push(image, args.len() as u64);
    for list in [args, envs] {
        for s in list {
            push(image, sp + at as u64);
            image[at..at + s.len()].copy_from_slice(s);
            at += s.len() + 1;
        }
        push(image, 0);
    }
    let random = used - strings - 16;
    let entries = [
        (AT_PAGESZ, 4096),
        (AT_PHDR, aux.phdr),
        (AT_PHENT, 56),
        (AT_PHNUM, aux.phnum),
        (AT_RANDOM, sp + random as u64),
    ];
    for (key, value) in entries {
        push(image, key);
        push(image, value);
    }
    image[random..random + 16].copy_from_slice(&aux.random);
    Some((sp, used))
}

/// Seconds since 1970-01-01 of a UTC calendar time (year >= 1970).
pub fn unix_seconds(year: u64, month: u64, day: u64, h: u64, m: u64, s: u64) -> u64 {
    let y = if month <= 2 { year - 1 } else { year };
    let mp = (month + 9) % 12;
    let yoe = y % 400;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let days = y / 400 * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    days * 86_400 + h * 3600 + m * 60 + s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errno_and_status_words() {
        assert_eq!(err_ret(errno::EFAULT), 0xFFFF_FFFF_FFFF_FFF2);
        assert_eq!(exit_status(0x12A), 0x2A00);
        assert_eq!(signal_status(SIGSEGV), 11);
    }

    #[test]
    fn sysret_only_for_untouched_user_returns() {
        let (b, t) = (0x40_0000, 0x8000_0000);
        assert!(sysret_ok(b, t, b, b, 0x202, 0x202));
        assert!(!sysret_ok(b, t, b, b + 1, 0x202, 0x202));
        assert!(!sysret_ok(b, t, b, b, 0x202, 0x302));
        let bad = 0x8000_0000_0000;
        assert!(!sysret_ok(b, t, bad, bad, 0x202, 0x202));
        assert!(!sysret_ok(b, t, t, t, 0x202, 0x202));
    }

    #[test]
    fn mxcsr_reserved_bits_are_refused() {
        assert!(mxcsr_ok(0xFFFF, 0xFFFF) && mxcsr_ok(0, 0x1F80));
        assert!(!mxcsr_ok(0xFFFF, 0x1_0000) && !mxcsr_ok(0, 0x40));
    }

    #[test]
    fn descriptors_are_lowest_free_and_counted() {
        let mut files: Files<u8, 2> = Files::new();
        let a = files.open(7).unwrap();
        let mut t = FdTable::EMPTY;
        let fd = Fd { file: a, cloexec: false };
        assert_eq!((t.insert(fd), t.insert(fd), t.insert(fd)), (Some(0), Some(1), Some(2)));
        assert_eq!(t.remove(1), Some(fd));
        assert_eq!(t.remove(1), None);
        assert_eq!(t.insert(fd), Some(1));
        assert!(t.get(u64::MAX).is_none() && t.get(MAX_FDS as u64).is_none());
        files.retain(a);
        assert_eq!(files.release(a), None);
        assert_eq!(files.release(a), Some(7));
        assert_eq!(files.release(a), None);
        assert!(files.open(1).is_some() && files.open(2).is_some() && files.open(3).is_none());
    }

    #[test]
    fn duplicates_replace_or_take_the_lowest_slot_from_min() {
        let fd = |file| Fd { file, cloexec: false };
        let mut t = FdTable::EMPTY;
        // Same fd: the old entry comes back for the caller to drop.
        assert_eq!(t.insert_at(3, fd(1)), None);
        assert_eq!(t.insert_at(3, fd(2)), Some(fd(1)));
        assert_eq!(t.insert_at(3, fd(2)), Some(fd(2)));
        assert_eq!(t.get(3), Some(fd(2)));
        // Out of range: nothing changes.
        let before = t.0;
        assert_eq!(t.insert_at(MAX_FDS as u64, fd(9)), None);
        assert_eq!(t.insert_at(u64::MAX, fd(9)), None);
        assert_eq!(t.insert_from(MAX_FDS as u64, fd(9)), None);
        assert_eq!(t.insert_from(u64::MAX, fd(9)), None);
        assert!(!t.set_cloexec(MAX_FDS as u64, true) && !t.set_cloexec(4, true));
        assert_eq!(t.0, before);
        // Lowest free at or above min, skipping the taken slot 3.
        assert_eq!(t.insert_from(3, fd(4)), Some(4));
        assert_eq!(t.insert_from(0, fd(5)), Some(0));
        assert_eq!(t.insert_from(2, fd(6)), Some(2));
        assert!(t.set_cloexec(2, true) && t.get(2) == Some(Fd { file: 6, cloexec: true }));
        assert!(t.set_cloexec(2, false) && t.get(2) == Some(fd(6)));
        // A full table: insert_from fails and changes nothing; insert_at still
        // replaces.
        while t.insert(fd(7)).is_some() {}
        let full = t.0;
        assert_eq!(t.insert_from(0, fd(8)), None);
        assert_eq!(t.insert_from(MAX_FDS as u64 - 1, fd(8)), None);
        assert_eq!(t.0, full);
        assert_eq!(t.insert_at(MAX_FDS as u64 - 1, fd(8)), Some(fd(7)));
        assert_eq!(t.get(MAX_FDS as u64 - 1), Some(fd(8)));
        // insert_from(0) is insert, over every occupancy pattern.
        for mask in 0u32..(1 << MAX_FDS) {
            let mut table = FdTable::EMPTY;
            for i in 0..MAX_FDS {
                if mask & (1 << i) != 0 {
                    table.0[i] = Some(fd(i));
                }
            }
            let (mut a, mut b) = (table, table);
            assert_eq!(a.insert_from(0, fd(99)), b.insert(fd(99)));
            assert_eq!(a.0, b.0);
            if mask % 101 == 0 {
                for min in 0..=MAX_FDS as u64 {
                    let mut a = table;
                    let want = (min as usize..MAX_FDS).find(|&i| table.0[i].is_none());
                    assert_eq!(a.insert_from(min, fd(99)), want);
                }
            }
        }
    }

    #[test]
    fn pipe_is_a_bounded_fifo() {
        let mut p = Pipe::new();
        let mut out = [0u8; PIPE_SIZE];
        for round in 0..5u8 {
            assert_eq!(p.write(&[round; 3000]), 3000);
            assert_eq!(p.write(&[round + 100; 3000]), PIPE_SIZE - 3000);
            assert_eq!(p.read(&mut out), PIPE_SIZE);
            assert!(out[..3000].iter().all(|&b| b == round));
            assert!(out[3000..].iter().all(|&b| b == round + 100));
            assert!(p.is_empty());
        }
    }

    #[test]
    fn signals_mask_deliver_and_reset() {
        let mut s = SigState::new();
        let a = SigAction { handler: 0x1000, flags: SA_RESTORER, restorer: 0x2000, mask: u64::MAX };
        assert!(!s.set_action(SIGKILL, a) && !s.set_action(0, a) && !s.set_action(65, a));
        assert!(s.set_action(10, a));
        s.send(SIGCHLD);
        assert_eq!(s.take(), None);
        s.send(10);
        assert_eq!(s.take(), Some(Delivery::Handle(10, a)));
        assert_eq!(s.blocked, blockable(u64::MAX));
        s.send(12);
        assert_eq!(s.take(), None);
        s.send(SIGKILL);
        assert_eq!(s.take(), Some(Delivery::Terminate(SIGKILL)));
        s.blocked = 0;
        assert_eq!(s.take(), Some(Delivery::Terminate(12)));
        assert_eq!(s.forked().action(10), a);
        s.exec();
        assert_eq!(s.action(10), DFL);
    }

    #[test]
    fn ignored_and_nodefer_signals() {
        let mut s = SigState::default();
        let ign = SigAction { handler: SIG_IGN, ..SigAction::default() };
        let again = SigAction { handler: 0x1000, flags: SA_NODEFER, restorer: 0, mask: 0 };
        s.send(12);
        assert_eq!(s.peek(), Some(SigAction::default()));
        // Ignoring a signal that is already pending discards it at delivery.
        assert!(s.set_action(12, ign));
        assert_eq!(s.take(), None);
        assert_eq!(s.peek(), None);
        assert!(s.set_action(10, again));
        s.send(10);
        s.send(0);
        s.send(65);
        assert_eq!(s.take(), Some(Delivery::Handle(10, again)));
        assert_eq!(s.blocked, 0);
        s.exec();
        assert_eq!((s.action(10), s.action(12)), (SigAction::default(), ign));
    }

    #[test]
    fn a_handler_blocks_its_own_signal() {
        let mut s = SigState::new();
        let a = SigAction { handler: 0x1000, flags: SA_RESTORER, restorer: 0x2000, mask: 0 };
        assert!(s.set_action(10, a));
        s.send(10);
        assert_eq!(s.take(), Some(Delivery::Handle(10, a)));
        assert_eq!(s.blocked, bit(10));
        s.send(10);
        assert_eq!(s.take(), None);
    }

    #[test]
    fn open_files_and_pipes_can_be_inspected_and_cleared() {
        let mut files: Files<u8, 4> = Files::default();
        let a = files.open(1).unwrap();
        files.open(2).unwrap();
        files.retain(99);
        assert_eq!((files.get(a), files.get(3), files.get(99), files.count()), (Some(1), None, None, 2));
        assert!(files.any(|k| k == 2) && !files.any(|k| k == 3));
        assert_eq!((files.release(99), files.release(3)), (None, None));
        let mut p = Pipe::default();
        assert_eq!((p.write(b"abc"), p.len(), p.space()), (3, 3, PIPE_SIZE - 3));
        p.clear();
        assert!(p.is_empty() && p.read(&mut [0; 4]) == 0);
    }

    #[test]
    fn initial_stack_layout() {
        let mut out = [0xAAu8; 256];
        let top = 0x8000_0000;
        let aux = AuxInfo { phdr: 0x40_0040, phnum: 7, random: [0x5A; 16] };
        let (sp, used) = build_stack(&[b"ab", b"c"], &[b"X=1"], aux, top, &mut out).unwrap();
        assert_eq!((sp % 16, top - sp), (0, used as u64));
        let image = &out[256 - used..];
        let word = |i: usize| u64::from_le_bytes(image[i * 8..i * 8 + 8].try_into().unwrap());
        let text = |p: u64, n: usize| &image[(p - sp) as usize..][..n];
        assert_eq!(word(0), 2);
        assert_eq!(text(word(1), 3), b"ab\0");
        assert_eq!(text(word(2), 2), b"c\0");
        assert_eq!(word(3), 0);
        assert_eq!(text(word(4), 4), b"X=1\0");
        assert_eq!([word(5), word(6), word(7)], [0, 6, 4096]);
        assert_eq!([word(8), word(9), word(10), word(11)], [3, 0x40_0040, 4, 56]);
        assert_eq!([word(12), word(13), word(14)], [5, 7, 25]);
        assert_eq!(text(word(15), 16), &[0x5A; 16]);
        assert_eq!([word(16), word(17)], [0, 0]);
        assert!(build_stack(&[&[0; 300]], &[], aux, top, &mut out).is_none());
    }

    // ---- the versions rewritten for Aeneas, kept as references ----------

    fn insert_by_position(t: &mut FdTable, fd: Fd) -> Option<usize> {
        let i = t.0.iter().position(Option::is_none)?;
        t.0[i] = Some(fd);
        Some(i)
    }

    fn get_by_try_from(t: &FdTable, fd: u64) -> Option<Fd> {
        *t.0.get(usize::try_from(fd).ok()?)?
    }

    fn remove_by_try_from(t: &mut FdTable, fd: u64) -> Option<Fd> {
        t.0.get_mut(usize::try_from(fd).ok()?)?.take()
    }

    #[test]
    fn rewritten_abi_helpers_match_the_iterator_versions() {
        for e in [0, 1, 2, errno::EFAULT, 4095, 4096, u64::MAX / 2, u64::MAX - 1, u64::MAX] {
            assert_eq!(err_ret(e), e.wrapping_neg(), "err_ret {e}");
        }
        for sig in [0, 1, 2, 63, 64, 65, 1000, u64::MAX] {
            assert_eq!(SigState::valid(sig), (1..=NSIG).contains(&sig), "valid {sig}");
        }
        for sig in 0..=NSIG + 1 {
            assert_eq!(ignored_by_default(sig), matches!(sig, 17..=23 | 28), "default {sig}");
        }
        let mut s = SigState::new();
        for (sig, handler) in [(10, SIG_IGN), (11, 0x1000), (17, 0x1000), (18, SIG_IGN)] {
            assert!(s.set_action(sig, SigAction { handler, ..SigAction::default() }));
        }
        for sig in 1..=NSIG {
            let by_match = match s.action(sig).handler {
                SIG_IGN => true,
                SIG_DFL => matches!(sig, 17..=23 | 28),
                _ => false,
            };
            assert_eq!(s.ignores(sig), by_match, "ignores {sig}");
        }
        // Every set of occupied slots; a sample of them for get and remove.
        let fd = |file| Fd { file, cloexec: file % 2 == 0 };
        for mask in 0u32..(1 << MAX_FDS) {
            let mut table = FdTable::EMPTY;
            for i in 0..MAX_FDS {
                if mask & (1 << i) != 0 {
                    table.0[i] = Some(fd(i));
                }
            }
            let (mut a, mut b) = (table, table);
            assert_eq!(a.insert(fd(99)), insert_by_position(&mut b, fd(99)));
            assert_eq!(a.0, b.0);
            if mask % 97 == 0 {
                for probe in [0, 1, 7, 15, 16, 17, u64::MAX] {
                    assert_eq!(table.get(probe), get_by_try_from(&table, probe));
                    let (mut a, mut b) = (table, table);
                    assert_eq!(a.remove(probe), remove_by_try_from(&mut b, probe));
                    assert_eq!(a.0, b.0);
                }
            }
        }
    }

    /// The enumerate-based pipe that the index loops replaced.
    struct RefPipe(Pipe);

    impl RefPipe {
        fn write(&mut self, data: &[u8]) -> usize {
            let p = &mut self.0;
            let n = data.len().min(p.space());
            for (k, &b) in data[..n].iter().enumerate() {
                p.buf[(p.head + p.len + k) % PIPE_SIZE] = b;
            }
            p.len += n;
            n
        }

        fn read(&mut self, out: &mut [u8]) -> usize {
            let p = &mut self.0;
            let n = out.len().min(p.len);
            for (k, b) in out[..n].iter_mut().enumerate() {
                *b = p.buf[(p.head + k) % PIPE_SIZE];
            }
            p.head = (p.head + n) % PIPE_SIZE;
            p.len -= n;
            n
        }
    }

    #[test]
    fn rewritten_pipe_matches_the_enumerate_version() {
        let mut p = Pipe::new();
        let mut r = RefPipe(Pipe::new());
        let mut x = 0x2545_F491u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        let mut data = [0u8; 5000];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i * 7 + 3) as u8;
        }
        for _ in 0..2000 {
            let n = next() as usize % 5000;
            let start = next() as usize % (5000 - n + 1);
            if next() % 2 == 0 {
                assert_eq!(p.write(&data[start..start + n]), r.write(&data[start..start + n]));
            } else {
                let (mut a, mut b) = ([0u8; 5000], [0u8; 5000]);
                assert_eq!(p.read(&mut a[..n]), r.read(&mut b[..n]));
                assert_eq!(a, b);
            }
            assert_eq!((p.head, p.len), (r.0.head, r.0.len));
            assert_eq!(p.buf, r.0.buf);
        }
    }

    #[test]
    fn calendar_to_unix_time() {
        assert_eq!(unix_seconds(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(unix_seconds(2000, 3, 1, 0, 0, 0), 951_868_800);
        assert_eq!(unix_seconds(2026, 12, 19, 12, 34, 56), 1_797_683_696);
    }
}
