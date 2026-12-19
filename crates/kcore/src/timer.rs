//! Software timers over an absolute tick count. Mirrors
//! `specs/lean4/RunuxSpec/Deferred.lean`.

#[derive(Clone, Copy)]
struct Entry<T> {
    deadline: u64,
    period: u64,
    seq: u64,
    data: T,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    slot: usize,
    seq: u64,
}

pub struct Timers<T: Copy, const N: usize> {
    slots: [Option<Entry<T>>; N],
    next_seq: u64,
}

impl<T: Copy, const N: usize> Default for Timers<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> Timers<T, N> {
    pub const fn new() -> Self {
        Self { slots: [None; N], next_seq: 0 }
    }

    /// Arm a timer for tick `deadline`; `period` 0 means one shot.
    pub fn arm(&mut self, deadline: u64, period: u64, data: T) -> Option<Handle> {
        let slot = self.slots.iter().position(Option::is_none)?;
        let seq = self.next_seq;
        self.next_seq += 1;
        self.slots[slot] = Some(Entry { deadline, period, seq, data });
        Some(Handle { slot, seq })
    }

    /// Returns false if the timer had already finished or been cancelled.
    pub fn cancel(&mut self, h: Handle) -> bool {
        match self.slots.get_mut(h.slot) {
            Some(s) if s.as_ref().is_some_and(|e| e.seq == h.seq) => {
                *s = None;
                true
            }
            _ => false,
        }
    }

    /// Take the earliest due timer (ties in arming order), re-arming it if
    /// periodic. Call until it returns None.
    pub fn pop_due(&mut self, now: u64) -> Option<T> {
        let (_, _, slot) = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|e| (e.deadline, e.seq, i)))
            .filter(|&(deadline, _, _)| deadline <= now)
            .min()?;
        let e = self.slots[slot].as_mut()?;
        let data = e.data;
        if e.period == 0 {
            self.slots[slot] = None;
        } else {
            e.deadline = e.deadline.saturating_add(e.period).max(now.saturating_add(1));
        }
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn drain(t: &mut Timers<u32, 4>, now: u64) -> Vec<u32> {
        core::iter::from_fn(|| t.pop_due(now)).collect()
    }

    #[test]
    fn fires_in_deadline_order_never_early() {
        let mut t = Timers::new();
        t.arm(5, 0, 1);
        t.arm(2, 0, 2);
        t.arm(5, 0, 3);
        assert_eq!(drain(&mut t, 1), []);
        assert_eq!(drain(&mut t, 2), [2]);
        assert_eq!(drain(&mut t, 4), []);
        assert_eq!(drain(&mut t, 9), [1, 3]);
    }

    #[test]
    fn cancel_and_stale_handles() {
        let mut t: Timers<u32, 4> = Timers::new();
        let a = t.arm(1, 0, 1).unwrap();
        assert!(t.cancel(a));
        assert!(!t.cancel(a));
        t.arm(1, 0, 2);
        assert!(!t.cancel(a), "a reused slot must not be cancelled");
        assert_eq!(drain(&mut t, 1), [2]);
    }

    #[test]
    fn periodic_fires_once_per_tick_at_most() {
        let mut t = Timers::new();
        let h = t.arm(3, 3, 7).unwrap();
        let fired: Vec<u64> = (0..=10).filter(|&now| !drain(&mut t, now).is_empty()).collect();
        assert_eq!(fired, [3, 6, 9]);
        assert_eq!(drain(&mut t, 100), [7]);
        assert!(t.cancel(h));
    }

    #[test]
    fn capacity_is_bounded() {
        let mut t: Timers<u32, 1> = Timers::new();
        assert!(t.arm(1, 0, 1).is_some());
        assert!(t.arm(1, 0, 2).is_none());
    }
}
