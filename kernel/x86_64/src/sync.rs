// Kernel synchronisation primitives, plus an interior-mutable global.
//
// `SpinLock` and `TicketLock` are correct across CPUs. The other state here
// is not: threads, `Semaphore`, `Mutex` and `Channel` belong to CPU 0, where
// the timer can preempt a thread, so they mask interrupts (`cpu::irq_save`).
// State that an application processor may reach (console, frame allocator,
// heap, the job mailbox) is behind one of the two spinlocks; see `smp.rs`.
// Callers of `as_ptr` must keep accesses non-overlapping.
use core::cell::UnsafeCell;

pub struct Global<T>(UnsafeCell<T>);

// SAFETY: every user serialises access itself, by a `SpinLock` or by staying
// on CPU 0 with interrupts masked; see the module comment.
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    pub fn as_ptr(&self) -> *mut T {
        self.0.get()
    }
}

use crate::cpu::{irq_restore, irq_save};
use crate::sched;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use kcore::queue::Queue;

/// Busy-wait lock that masks interrupts while held.
pub struct SpinLock(AtomicBool);

impl SpinLock {
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        let flags = irq_save();
        while self.0.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let r = f();
        self.0.store(false, Ordering::Release);
        irq_restore(flags);
        r
    }
}

/// Fair busy-wait lock (`kcore::ticket`): CPUs are served in arrival order.
/// Masks interrupts while held, like `SpinLock`.
pub struct TicketLock {
    lock: kcore::ticket::TicketLock,
    /// Acquisitions that found the lock held or waited for.
    contended: AtomicU64,
}

impl TicketLock {
    pub const fn new() -> Self {
        Self { lock: kcore::ticket::TicketLock::new(), contended: AtomicU64::new(0) }
    }

    #[inline]
    pub fn with<R>(&self, f: impl FnOnce() -> R) -> R {
        let flags = irq_save();
        let ticket = self.lock.lock();
        if ticket.waited() {
            self.contended.fetch_add(1, Ordering::Relaxed);
        }
        let r = f();
        self.lock.unlock(ticket);
        irq_restore(flags);
        r
    }

    pub fn contended(&self) -> u64 {
        self.contended.load(Ordering::Relaxed)
    }
}

/// Counting semaphore; `down` blocks the thread while the count is zero.
pub struct Semaphore {
    state: Global<(u32, u32)>, // (count, waiter bitmask)
}

impl Semaphore {
    pub const fn new(count: u32) -> Self {
        Self { state: Global::new((count, 0)) }
    }

    /// Returns true if the caller had to block.
    pub fn down(&self) -> bool {
        let flags = irq_save();
        let mut blocked = false;
        // SAFETY: interrupts are masked, and no reference is held across
        // `block_current`.
        unsafe {
            while (*self.state.as_ptr()).0 == 0 {
                (*self.state.as_ptr()).1 |= 1 << sched::current_id();
                blocked = true;
                sched::block_current();
            }
            (*self.state.as_ptr()).0 -= 1;
        }
        irq_restore(flags);
        blocked
    }

    pub fn up(&self) {
        let flags = irq_save();
        // SAFETY: interrupts masked.
        let waiters = unsafe {
            (*self.state.as_ptr()).0 += 1;
            core::mem::take(&mut (*self.state.as_ptr()).1)
        };
        for id in 0..sched::MAX_TASKS {
            if waiters & (1 << id) != 0 {
                sched::wake(id);
            }
        }
        irq_restore(flags);
    }
}

/// Sleeping lock: a binary semaphore.
pub struct Mutex(Semaphore);

impl Mutex {
    pub const fn new() -> Self {
        Self(Semaphore::new(1))
    }

    /// Returns true if the lock was contended.
    pub fn lock(&self) -> bool {
        self.0.down()
    }

    pub fn unlock(&self) {
        self.0.up();
    }
}

/// Bounded message channel; send blocks when full, recv when empty.
pub struct Channel {
    items: Semaphore,
    space: Semaphore,
    queue: Global<Queue<4>>,
}

impl Channel {
    pub const fn new() -> Self {
        Self { items: Semaphore::new(0), space: Semaphore::new(4), queue: Global::new(Queue::new()) }
    }

    pub fn send(&self, v: u64) -> bool {
        let blocked = self.space.down();
        let flags = irq_save();
        // SAFETY: interrupts masked; `space` guarantees room.
        unsafe { (*self.queue.as_ptr()).push(v) };
        irq_restore(flags);
        self.items.up();
        blocked
    }

    pub fn recv(&self) -> Option<u64> {
        self.items.down();
        let flags = irq_save();
        // SAFETY: interrupts masked.
        let v = unsafe { (*self.queue.as_ptr()).pop() };
        irq_restore(flags);
        self.space.up();
        v
    }
}
