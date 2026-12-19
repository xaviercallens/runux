//! Signal state of one process. Mirrors the signal section of
//! `specs/lean4/RunuxSpec/Process.lean`; pending signals are a set, so repeats
//! of a pending signal coalesce.

pub const NSIG: u64 = 32;
pub const SIGKILL: u64 = 9;

/// CF PF AF ZF SF DF OF: the flags a signal frame may restore.
const USER_FLAGS: u64 = 0xCD5;

/// RFLAGS for resuming user code from a frame in user memory: interrupts on,
/// IOPL 0, no trap flag.
pub fn sanitize_rflags(flags: u64) -> u64 {
    (flags & USER_FLAGS) | 0x202
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    None,
    Kill(u64),
    Run { sig: u64, handler: u64, restorer: u64 },
}

#[derive(Clone, Copy)]
pub struct Signals {
    /// (handler, restorer); a zero handler means the default action.
    handlers: [(u64, u64); NSIG as usize],
    pending: u32,
    in_handler: bool,
}

impl Signals {
    pub const fn new() -> Self {
        Self { handlers: [(0, 0); NSIG as usize], pending: 0, in_handler: false }
    }

    fn valid(sig: u64) -> bool {
        (1..NSIG).contains(&sig)
    }

    pub fn register(&mut self, sig: u64, handler: u64, restorer: u64) -> bool {
        if Self::valid(sig) {
            self.handlers[sig as usize] = (handler, restorer);
        }
        Self::valid(sig)
    }

    pub fn send(&mut self, sig: u64) -> bool {
        if Self::valid(sig) {
            self.pending |= 1 << sig;
        }
        Self::valid(sig)
    }

    pub fn kill_pending(&self) -> bool {
        self.pending & (1 << SIGKILL) != 0
    }

    /// `deliver`, applied on return to user mode. `SIGKILL` wins and ignores any
    /// handler; while a handler runs everything else stays pending.
    pub fn next(&mut self) -> Action {
        if self.kill_pending() {
            return Action::Kill(SIGKILL);
        }
        if self.in_handler || self.pending == 0 {
            return Action::None;
        }
        let sig = u64::from(self.pending.trailing_zeros());
        self.pending &= !(1 << sig);
        match self.handlers[sig as usize] {
            (0, _) => Action::Kill(sig),
            (handler, restorer) => {
                self.in_handler = true;
                Action::Run { sig, handler, restorer }
            }
        }
    }

    pub fn returned(&mut self) {
        self.in_handler = false;
    }

    /// A forked child keeps the handlers but starts with nothing pending.
    pub fn forked(&self) -> Self {
        Self { pending: 0, ..*self }
    }
}

impl Default for Signals {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigkill_cannot_be_caught_or_deferred() {
        let mut s = Signals::new();
        s.register(SIGKILL, 0x1000, 0x2000);
        s.register(10, 0x1000, 0x2000);
        s.send(10);
        assert!(matches!(s.next(), Action::Run { sig: 10, .. }));
        s.send(SIGKILL);
        assert_eq!(s.next(), Action::Kill(SIGKILL));
    }

    #[test]
    fn no_nesting_and_default_kills() {
        let mut s = Signals::new();
        s.register(10, 0x1000, 0x2000);
        s.send(10);
        assert!(matches!(s.next(), Action::Run { .. }));
        s.send(10);
        s.send(12);
        assert_eq!(s.next(), Action::None);
        s.returned();
        assert!(matches!(s.next(), Action::Run { sig: 10, .. }));
        s.returned();
        assert_eq!(s.next(), Action::Kill(12));
        assert!(!s.send(0) && !s.send(NSIG));
    }

    #[test]
    fn flags_cannot_raise_privilege() {
        assert_eq!(sanitize_rflags(u64::MAX), USER_FLAGS | 0x202);
        assert_eq!(sanitize_rflags(0x3000 | 0x100), 0x202);
    }

    #[test]
    fn fork_keeps_handlers_only() {
        let mut s = Signals::new();
        s.register(10, 1, 2);
        s.send(12);
        let mut c = s.forked();
        assert_eq!(c.next(), Action::None);
        c.send(10);
        assert!(matches!(c.next(), Action::Run { handler: 1, .. }));
    }
}
