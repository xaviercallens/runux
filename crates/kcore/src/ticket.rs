// SPDX-License-Identifier: GPL-2.0-only
//! Ticket spinlock: CPUs take a number and are served in that order, so a
//! waiting CPU cannot be overtaken forever (a test-and-set lock gives no such
//! guarantee). The kernel wraps it with interrupt masking (`sync::TicketLock`).
//!
//! The algorithm, one atomic step per line:
//!
//! ```text
//! lock:   t = next.fetch_add(1)          (take a ticket)
//!         while serving.load() != t {}   (wait for it to be called; Acquire)
//! unlock: serving.store(t + 1)           (call the next ticket; Release)
//! ```
//!
//! Only the holder writes `serving`, so `unlock` needs no read-modify-write.
//! Tickets wrap at 2^32; the lock stays correct as long as fewer than 2^32
//! CPUs wait at once. The host tests run it on many threads and check the
//! same three steps exhaustively on a model (every interleaving of up to four
//! threads taking the lock up to three times each).
use core::sync::atomic::{AtomicU32, Ordering};

pub struct TicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

/// Proof of holding the lock: returned by `lock`, consumed by `unlock`.
#[must_use = "the lock stays held until the ticket is given to `unlock`"]
pub struct Ticket {
    number: u32,
    waited: bool,
}

impl Ticket {
    /// True if another holder or waiter was ahead when the ticket was taken.
    #[inline]
    pub fn waited(&self) -> bool {
        self.waited
    }

    #[inline]
    pub fn number(&self) -> u32 {
        self.number
    }
}

impl Default for TicketLock {
    fn default() -> Self {
        Self::new()
    }
}

impl TicketLock {
    pub const fn new() -> Self {
        Self::starting_at(0)
    }

    /// A free lock whose first ticket is `first` (tests use it to cross the
    /// wrap-around).
    pub const fn starting_at(first: u32) -> Self {
        Self { next: AtomicU32::new(first), serving: AtomicU32::new(first) }
    }

    #[inline]
    pub fn lock(&self) -> Ticket {
        self.lock_with(core::hint::spin_loop)
    }

    /// `lock`, calling `pause` between checks. The kernel spins
    /// (`spin_loop`); host tests with more threads than CPUs yield instead,
    /// since a preempted waiter holds up every later ticket.
    #[inline]
    pub fn lock_with(&self, mut pause: impl FnMut()) -> Ticket {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let mut waited = false;
        while self.serving.load(Ordering::Acquire) != number {
            waited = true;
            pause();
        }
        Ticket { number, waited }
    }

    /// Take the lock only if it is free and nobody waits.
    #[inline]
    pub fn try_lock(&self) -> Option<Ticket> {
        let serving = self.serving.load(Ordering::Relaxed);
        self.next
            .compare_exchange(serving, serving.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|number| Ticket { number, waited: false })
    }

    #[inline]
    pub fn unlock(&self, ticket: Ticket) {
        debug_assert_eq!(self.serving.load(Ordering::Relaxed), ticket.number);
        self.serving.store(ticket.number.wrapping_add(1), Ordering::Release);
    }

    /// Run `f` with the lock held.
    #[inline]
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        let ticket = self.lock();
        let r = f();
        self.unlock(ticket);
        r
    }

    /// Held or waited for. A snapshot: it may be stale when it returns.
    pub fn is_locked(&self) -> bool {
        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::UnsafeCell;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::{Arc, Barrier};

    #[test]
    fn single_thread_lock_unlock() {
        let l = TicketLock::new();
        assert!(!l.is_locked());
        let t = l.lock();
        assert!(!t.waited());
        assert_eq!(t.number(), 0);
        assert!(l.is_locked());
        assert!(l.try_lock().is_none());
        l.unlock(t);
        assert!(!l.is_locked());
        let t = l.try_lock().expect("free lock");
        assert_eq!(t.number(), 1);
        l.unlock(t);
        assert_eq!(l.with(|| 7), 7);
        assert!(!l.is_locked());
    }

    #[test]
    fn wraps_around() {
        let l = TicketLock::starting_at(u32::MAX - 2);
        for want in [u32::MAX - 2, u32::MAX - 1, u32::MAX, 0, 1] {
            let t = l.lock();
            assert_eq!(t.number(), want);
            assert!(!t.waited());
            l.unlock(t);
        }
        assert!(!l.is_locked());
    }

    /// Shared counter updated with a separate load and store: increments are
    /// lost unless the lock excludes the other threads.
    struct Racy(UnsafeCell<u64>);
    // SAFETY: only accessed under the lock in these tests (or deliberately
    // not, in the control, through volatile accesses).
    unsafe impl Sync for Racy {}

    /// `threads` threads take the lock `per_thread` times each; returns the
    /// counter and how many acquisitions had to wait. `spin`: pure spinning
    /// as in the kernel; otherwise waiters yield the host CPU.
    fn hammer(threads: usize, per_thread: u64, first: u32, spin: bool) -> (u64, usize) {
        let lock = Arc::new(TicketLock::starting_at(first));
        let counter = Arc::new(Racy(UnsafeCell::new(0)));
        let inside = Arc::new(AtomicBool::new(false));
        let waited = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(threads));
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let (lock, counter, inside, waited, start) =
                    (lock.clone(), counter.clone(), inside.clone(), waited.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    for _ in 0..per_thread {
                        let t = if spin {
                            lock.lock()
                        } else {
                            lock.lock_with(std::thread::yield_now)
                        };
                        if t.waited() {
                            waited.fetch_add(1, Ordering::Relaxed);
                        }
                        assert!(!inside.swap(true, Ordering::Relaxed), "two holders");
                        // SAFETY: the lock is held.
                        unsafe {
                            let p = counter.0.get();
                            let v = core::ptr::read_volatile(p);
                            core::ptr::write_volatile(p, v + 1);
                        }
                        inside.store(false, Ordering::Relaxed);
                        lock.unlock(t);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(!lock.is_locked());
        // SAFETY: every thread has been joined.
        (unsafe { *counter.0.get() }, waited.load(Ordering::Relaxed))
    }

    #[test]
    fn many_threads_lose_no_increment() {
        let (total, waited) = hammer(16, 5_000, 0, false);
        assert_eq!(total, 16 * 5_000);
        assert!(waited > 0, "16 threads never contended");
    }

    #[test]
    fn spinning_threads_lose_no_increment() {
        let (total, _) = hammer(2, 20_000, 0, true);
        assert_eq!(total, 40_000);
    }

    #[test]
    fn many_threads_across_wrap_around() {
        let (total, _) = hammer(8, 5_000, u32::MAX - 20_000, false);
        assert_eq!(total, 40_000);
    }

    /// Without the lock the same loop loses increments: the stress test can
    /// fail. Retried a few times because a lucky schedule may lose none.
    #[test]
    fn control_without_lock_loses_increments() {
        let threads = 8;
        let per_thread = 200_000u64;
        let lost = (0..20).any(|_| {
            let counter = Arc::new(Racy(UnsafeCell::new(0)));
            let start = Arc::new(Barrier::new(threads));
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    let (counter, start) = (counter.clone(), start.clone());
                    std::thread::spawn(move || {
                        start.wait();
                        for _ in 0..per_thread {
                            // SAFETY: deliberately racy volatile accesses to a
                            // plain integer; no reference is formed.
                            unsafe {
                                let p = counter.0.get();
                                let v = core::ptr::read_volatile(p);
                                core::ptr::write_volatile(p, v + 1);
                            }
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            // SAFETY: every thread has been joined.
            let total = unsafe { *counter.0.get() };
            total != threads as u64 * per_thread
        });
        assert!(lost, "8 unlocked threads never lost an increment in 20 runs");
    }

    /// FIFO: a thread that took its ticket while another held the lock is
    /// served before any later ticket.
    #[test]
    fn served_in_ticket_order() {
        let lock = Arc::new(TicketLock::new());
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = lock.lock();
        let mut handles = Vec::new();
        for i in 0..6u32 {
            let (mine, order) = (lock.clone(), order.clone());
            handles.push(std::thread::spawn(move || {
                let t = mine.lock();
                order.lock().unwrap().push((t.number(), i));
                mine.unlock(t);
            }));
            // Wait until thread i has its ticket before starting the next one.
            while lock.next.load(Ordering::Relaxed) != i + 2 {
                std::thread::yield_now();
            }
        }
        lock.unlock(held);
        for h in handles {
            h.join().unwrap();
        }
        let order = order.lock().unwrap();
        let expect: Vec<(u32, u32)> = (0..6).map(|i| (i + 1, i)).collect();
        assert_eq!(*order, expect);
    }

    // ---- Exhaustive model of the three atomic steps (loom-style) ----
    //
    // Each thread runs `REPS` times: take a ticket, wait, then a critical
    // section that increments a shared counter with a separate load and
    // store, then unlock. Every interleaving of the atomic steps is explored
    // (depth first, with memoised states). Checked: at most one thread in the
    // critical section, no increment lost, tickets served in order, and no
    // reachable state where every unfinished thread waits forever.

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    enum Pc {
        Take,
        /// `Split` variant only: ticket read, increment not yet stored.
        TakeStore(u32),
        Wait(u32),
        Load(u32),
        Store(u32, u64),
        Unlock(u32),
        Done,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Variant {
        /// The algorithm above.
        Ticket,
        /// Broken: the ticket is taken with a load then a store.
        Split,
        /// Broken: no lock at all.
        None,
    }

    #[derive(Clone, PartialEq, Eq, Hash)]
    struct State<const N: usize> {
        next: u32,
        serving: u32,
        counter: u64,
        pc: [Pc; N],
        reps: [u8; N],
        last_served: Option<u32>,
    }

    struct Outcome {
        states: usize,
        violation: Option<&'static str>,
    }

    fn step<const N: usize>(s: &State<N>, i: usize, v: Variant, reps: u8) -> Option<State<N>> {
        let mut n = s.clone();
        match s.pc[i] {
            Pc::Done => return None,
            Pc::Take => match v {
                Variant::Ticket => {
                    n.pc[i] = Pc::Wait(n.next);
                    n.next = n.next.wrapping_add(1);
                }
                Variant::Split => n.pc[i] = Pc::TakeStore(n.next),
                Variant::None => n.pc[i] = Pc::Load(0),
            },
            Pc::TakeStore(t) => {
                n.next = t.wrapping_add(1);
                n.pc[i] = Pc::Wait(t);
            }
            Pc::Wait(t) => {
                if s.serving != t {
                    // A failed check changes nothing: a spinning thread is
                    // only worth scheduling again once `serving` moves.
                    return None;
                }
                n.pc[i] = Pc::Load(t);
            }
            Pc::Load(t) => n.pc[i] = Pc::Store(t, s.counter),
            Pc::Store(t, seen) => {
                n.counter = seen + 1;
                n.pc[i] = Pc::Unlock(t);
            }
            Pc::Unlock(t) => {
                if v != Variant::None {
                    n.serving = t.wrapping_add(1);
                }
                n.reps[i] += 1;
                n.pc[i] = if n.reps[i] == reps { Pc::Done } else { Pc::Take };
            }
        }
        Some(n)
    }

    fn in_section(pc: Pc) -> bool {
        matches!(pc, Pc::Load(_) | Pc::Store(..) | Pc::Unlock(_))
    }

    fn explore<const N: usize>(v: Variant, reps: u8, first: u32) -> Outcome {
        let start = State::<N> {
            next: first,
            serving: first,
            counter: 0,
            pc: [Pc::Take; N],
            reps: [0; N],
            last_served: None,
        };
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![start];
        while let Some(s) = stack.pop() {
            if !seen.insert(s.clone()) {
                continue;
            }
            if s.pc.iter().filter(|&&pc| in_section(pc)).count() > 1 {
                return Outcome { states: seen.len(), violation: Some("two threads in the section") };
            }
            let mut moved = false;
            for i in 0..N {
                if let Some(mut n) = step(&s, i, v, reps) {
                    moved = true;
                    if v == Variant::Ticket {
                        if let (Pc::Wait(t), Pc::Load(_)) = (s.pc[i], n.pc[i]) {
                            if s.last_served.is_some_and(|l| t != l.wrapping_add(1)) {
                                return Outcome { states: seen.len(), violation: Some("served out of order") };
                            }
                            n.last_served = Some(t);
                        }
                    }
                    stack.push(n);
                }
            }
            let finished = s.pc.iter().all(|&pc| pc == Pc::Done);
            if finished && s.counter != N as u64 * u64::from(reps) {
                return Outcome { states: seen.len(), violation: Some("lost increment") };
            }
            if !moved && !finished {
                return Outcome { states: seen.len(), violation: Some("every thread waits forever") };
            }
        }
        Outcome { states: seen.len(), violation: None }
    }

    #[test]
    fn model_ticket_lock_is_safe_in_every_interleaving() {
        for first in [0, u32::MAX - 1] {
            let two = explore::<2>(Variant::Ticket, 3, first);
            assert_eq!(two.violation, None);
            let three = explore::<3>(Variant::Ticket, 3, first);
            assert_eq!(three.violation, None);
            let four = explore::<4>(Variant::Ticket, 1, first);
            assert_eq!(four.violation, None);
            eprintln!("model states: 2x3 {}, 3x3 {}, 4x1 {}", two.states, three.states, four.states);
            assert!(three.states > 1000, "explored only {} states", three.states);
        }
    }

    #[test]
    fn model_finds_the_broken_variants() {
        assert!(explore::<2>(Variant::Split, 1, 0).violation.is_some());
        assert!(explore::<3>(Variant::Split, 2, 0).violation.is_some());
        assert_eq!(explore::<2>(Variant::None, 1, 0).violation, Some("two threads in the section"));
    }
}
