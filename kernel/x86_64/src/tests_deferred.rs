// Capability tests C25-C26: software timers and the work queue.
use crate::cpu::{irq_restore, irq_save};
use crate::{deferred, irq, sched};
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

const LOG: usize = 16;

/// An append-only event log that interrupt handlers can write.
struct Log {
    len: AtomicU64,
    what: [AtomicU64; LOG],
    when: [AtomicU64; LOG],
    enabled: [AtomicU64; LOG],
}

impl Log {
    const fn new() -> Self {
        Self {
            len: AtomicU64::new(0),
            what: [const { AtomicU64::new(0) }; LOG],
            when: [const { AtomicU64::new(0) }; LOG],
            enabled: [const { AtomicU64::new(0) }; LOG],
        }
    }

    fn add(&self, what: u64) {
        let i = self.len.fetch_add(1, SeqCst) as usize;
        if i < LOG {
            self.what[i].store(what, SeqCst);
            self.when[i].store(irq::ticks(), SeqCst);
            self.enabled[i].store(u64::from(interrupts_enabled()), SeqCst);
        }
    }

    fn get(&self, i: usize) -> (u64, u64, u64) {
        (self.what[i].load(SeqCst), self.when[i].load(SeqCst), self.enabled[i].load(SeqCst))
    }
}

fn interrupts_enabled() -> bool {
    let flags: u64;
    // SAFETY: reads RFLAGS through the stack.
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags & 0x200 != 0
}

static FIRED: Log = Log::new();

fn fired(tag: u64) {
    FIRED.add(tag);
}

// C25: one-shot timers fire on exactly their tick, in deadline order and from
// interrupt context; a periodic timer repeats until cancelled; a cancelled one
// never fires.
pub fn software_timers() -> bool {
    FIRED.len.store(0, SeqCst);
    let flags = irq_save(); // no tick between reading the clock and arming
    let start = irq::ticks();
    let a = deferred::start_timer(5, 0, fired, 1);
    let b = deferred::start_timer(2, 0, fired, 2);
    let c = deferred::start_timer(8, 0, fired, 3);
    let gone = deferred::start_timer(3, 0, fired, 4);
    let periodic = deferred::start_timer(3, 3, fired, 5);
    let cancelled = gone.is_some_and(deferred::cancel_timer);
    irq_restore(flags);
    let (Some(a), Some(b), Some(c), Some(periodic)) = (a, b, c, periodic) else {
        return false;
    };
    sched::sleep(10);
    let stopped = deferred::cancel_timer(periodic);
    let seen = FIRED.len.load(SeqCst);
    sched::sleep(5);
    // (tag, ticks after start)
    let expected = [(2, 2), (5, 3), (1, 5), (5, 6), (3, 8), (5, 9)];
    cancelled
        && stopped
        && seen == expected.len() as u64
        && FIRED.len.load(SeqCst) == seen
        && expected.iter().enumerate().all(|(i, &(tag, after))| FIRED.get(i) == (tag, start + after, 0))
        && ![a, b, c].into_iter().any(deferred::cancel_timer)
}

static RAN: Log = Log::new();
static QUEUED: AtomicU64 = AtomicU64::new(0);

fn work(tag: u64) {
    RAN.add(tag << 8 | sched::current_id() as u64);
    if tag == 1 {
        sched::sleep(2); // only a thread can do this
    }
}

/// Interrupt context: queue three items, one of them twice.
fn queue_from_irq(_: u64) {
    let mut accepted = 0;
    for tag in [1, 2, 3, 2] {
        accepted = accepted << 1 | u64::from(deferred::schedule_work(work, tag));
    }
    QUEUED.store(accepted, SeqCst);
}

// C26: work queued by an interrupt runs later in a worker thread, with
// interrupts on, once each and in queueing order.
pub fn workqueue_deferred() -> bool {
    RAN.len.store(0, SeqCst);
    QUEUED.store(0, SeqCst);
    if !deferred::start_worker() {
        return false;
    }
    let armed = deferred::start_timer(2, 0, queue_from_irq, 0).is_some();
    sched::sleep(3);
    deferred::flush_work();
    let first = RAN.len.load(SeqCst);
    // An item that has run may be queued again.
    let again = deferred::schedule_work(work, 2);
    deferred::stop_worker();
    let in_worker = |i: usize, tag: u64| {
        let (what, _, enabled) = RAN.get(i);
        what >> 8 == tag && what & 0xFF != 0 && enabled == 1
    };
    armed
        && again
        && first == 3
        && QUEUED.load(SeqCst) == 0b1110
        && RAN.len.load(SeqCst) == 4
        && [1, 2, 3, 2].iter().enumerate().all(|(i, &tag)| in_worker(i, tag))
        // Item 1 slept, so item 2 started at least two ticks after it.
        && RAN.get(1).1 >= RAN.get(0).1 + 2
}
