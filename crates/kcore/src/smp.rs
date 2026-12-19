//! AP start-up states and the per-CPU stack layout. Mirrors
//! `specs/lean4/RunuxSpec/Smp.lean`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ApState {
    Offline,
    InitSent,
    SipiSent,
    Trampoline,
    LongMode,
    Online,
    Failed,
}

impl ApState {
    /// `InFlight`: the AP may still be reading the trampoline block.
    pub fn in_flight(self) -> bool {
        matches!(self, Self::InitSent | Self::SipiSent | Self::Trampoline | Self::LongMode)
    }
}

/// The CPU states; CPU 0 is the bootstrap processor.
pub struct Bringup<const N: usize>([ApState; N]);

impl<const N: usize> Default for Bringup<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Bringup<N> {
    pub const fn new() -> Self {
        let mut s = [ApState::Offline; N];
        s[0] = ApState::Online;
        Self(s)
    }

    pub fn state(&self, cpu: usize) -> Option<ApState> {
        self.0.get(cpu).copied()
    }

    /// Take the `Step` that moves `cpu` to `to`; false if there is none.
    pub fn advance(&mut self, cpu: usize, to: ApState) -> bool {
        use ApState::*;
        let Some(from) = self.state(cpu) else {
            return false;
        };
        let allowed = match (from, to) {
            (Offline, InitSent) => !self.0.iter().any(|s| s.in_flight()),
            (InitSent, SipiSent)
            | (SipiSent, Trampoline)
            | (Trampoline, LongMode)
            | (LongMode, Online) => true,
            (_, Failed) => from.in_flight(),
            _ => false,
        };
        if allowed {
            self.0[cpu] = to;
        }
        allowed
    }
}

/// From `base`: for each CPU, `guard` unmapped bytes then `size` stack bytes.
#[derive(Clone, Copy)]
pub struct StackArea {
    pub base: u64,
    pub guard: u64,
    pub size: u64,
}

impl StackArea {
    pub const fn lo(&self, cpu: usize) -> u64 {
        self.base + cpu as u64 * (self.guard + self.size) + self.guard
    }

    pub const fn hi(&self, cpu: usize) -> u64 {
        self.lo(cpu) + self.size
    }

    pub fn contains(&self, cpu: usize, addr: u64) -> bool {
        self.lo(cpu) <= addr && addr < self.hi(cpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ApState::*;

    #[test]
    fn one_ap_in_flight_and_no_shortcuts() {
        let mut b = Bringup::<3>::new();
        assert!(b.advance(1, InitSent));
        assert!(!b.advance(2, InitSent));
        assert!(!b.advance(1, Online));
        for to in [SipiSent, Trampoline, LongMode, Online] {
            assert!(b.advance(1, to));
        }
        assert!(b.advance(2, InitSent));
        assert!(!b.advance(3, InitSent));
    }

    #[test]
    fn a_failed_cpu_is_never_restarted() {
        let mut b = Bringup::<2>::new();
        assert!(!b.advance(1, Failed));
        assert!(b.advance(1, InitSent));
        assert!(b.advance(1, Failed));
        for to in [Offline, InitSent, SipiSent, Online] {
            assert!(!b.advance(1, to));
        }
    }

    #[test]
    fn stacks_are_disjoint_with_guards() {
        let a = StackArea { base: 0x10000, guard: 0x1000, size: 0x4000 };
        for c in 0..4 {
            assert!(a.lo(c) >= a.base + a.guard);
            assert!(a.hi(c) + a.guard <= a.lo(c + 1));
            assert!(a.contains(c, a.lo(c)) && a.contains(c, a.hi(c) - 1));
            assert!(!a.contains(c, a.hi(c)) && !a.contains(c, a.lo(c) - 1));
        }
    }
}
