// Interior-mutable global for single-core kernel state.
//
// RunuX runs on one CPU and no code path reenters kernel state from an
// interrupt handler that also touches it (the timer handler only bumps an
// atomic counter). Callers of `as_ptr` must keep accesses non-overlapping.
use core::cell::UnsafeCell;

pub struct Global<T>(UnsafeCell<T>);

// SAFETY: RunuX is single-core; see the module comment for the access rule.
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    pub fn as_ptr(&self) -> *mut T {
        self.0.get()
    }
}
