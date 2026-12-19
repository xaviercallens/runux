// Deferred execution: software timers run from the timer interrupt, and a
// worker thread that runs queued work with interrupts enabled. The queueing
// rules live in `kcore::timer` and `kcore::workq`, which are host-tested.
use crate::cpu::{irq_disable, irq_enable, irq_restore, irq_save};
use crate::sync::Global;
use crate::{irq, sched};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use kcore::timer::{Handle, Timers};
use kcore::workq::WorkQueue;

#[derive(Clone, Copy)]
struct Call {
    f: fn(u64),
    arg: u64,
}

impl PartialEq for Call {
    /// Two queued items are the same work if they run the same code on the
    /// same argument.
    fn eq(&self, other: &Self) -> bool {
        self.arg == other.arg && self.f as usize == other.f as usize
    }
}

static TIMERS: Global<Timers<Call, 16>> = Global::new(Timers::new());
static WORK: Global<WorkQueue<Call, 16>> = Global::new(WorkQueue::new());
static WORKER: AtomicUsize = AtomicUsize::new(0); // task id; 0 = not running
static BUSY: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);

fn with_timers<R>(f: impl FnOnce(&mut Timers<Call, 16>) -> R) -> R {
    let flags = irq_save();
    // SAFETY: single core with interrupts masked; `f` never runs a callback,
    // so this is the only reference.
    let r = f(unsafe { &mut *TIMERS.as_ptr() });
    irq_restore(flags);
    r
}

fn with_work<R>(f: impl FnOnce(&mut WorkQueue<Call, 16>) -> R) -> R {
    let flags = irq_save();
    // SAFETY: as for `with_timers`.
    let r = f(unsafe { &mut *WORK.as_ptr() });
    irq_restore(flags);
    r
}

/// Run `f(arg)` from the timer interrupt after `delay` ticks (at least one),
/// then every `period` ticks if that is non-zero. `f` must not block.
pub fn start_timer(delay: u64, period: u64, f: fn(u64), arg: u64) -> Option<Handle> {
    with_timers(|t| t.arm(irq::ticks() + delay.max(1), period, Call { f, arg }))
}

pub fn cancel_timer(handle: Handle) -> bool {
    with_timers(|t| t.cancel(handle))
}

/// Called from the timer interrupt, with IF clear.
pub fn run_timers(now: u64) {
    while let Some(call) = with_timers(|t| t.pop_due(now)) {
        (call.f)(call.arg);
    }
}

/// Queue `f(arg)` for the worker thread; callable from interrupt context.
/// Returns false if it is already pending or the queue is full.
pub fn schedule_work(f: fn(u64), arg: u64) -> bool {
    let flags = irq_save();
    let queued = with_work(|q| q.push(Call { f, arg }));
    let worker = WORKER.load(SeqCst);
    if queued && worker != 0 {
        sched::wake(worker);
    }
    irq_restore(flags);
    queued
}

fn worker() {
    loop {
        irq_disable();
        match with_work(|q| q.pop()) {
            Some(call) => {
                BUSY.store(true, SeqCst);
                irq_enable();
                (call.f)(call.arg);
                irq_disable();
                BUSY.store(false, SeqCst);
            }
            None if STOPPING.load(SeqCst) => return,
            None => sched::block_current(),
        }
    }
}

pub fn start_worker() -> bool {
    STOPPING.store(false, SeqCst);
    let id = sched::spawn(worker);
    WORKER.store(id.unwrap_or(0), SeqCst);
    id.is_some()
}

/// Sleep until the queue is empty and the worker is idle.
pub fn flush_work() {
    while BUSY.load(SeqCst) || !with_work(|q| q.is_empty()) {
        sched::sleep(1);
    }
}

/// Finish the queued work and end the worker thread.
pub fn stop_worker() {
    let id = WORKER.load(SeqCst);
    if id == 0 {
        return;
    }
    flush_work();
    STOPPING.store(true, SeqCst);
    sched::wake(id);
    while !sched::is_done(id) {
        sched::sleep(1);
    }
    WORKER.store(0, SeqCst);
}
