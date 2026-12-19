// Capability tests C45-C46: fork with copy-on-write, and signals.
use crate::process::{self, mode, Record, Status, USER_ELF};
use crate::uspace::{self, AddressSpace, STACK_BOTTOM, USER_BASE};
use crate::{frames, irq, sched, syscall};
use kcore::signal::SIGKILL;

const GENERAL_PROTECTION: u64 = 13;

/// Run one program to completion, giving up after five seconds of ticks.
fn run(mode: u64, arg: u64) -> Option<(usize, Record)> {
    let pid = process::spawn(USER_ELF, mode, arg).ok().flatten()?;
    let deadline = irq::ticks() + 500;
    while process::record(pid).status == Status::Running && irq::ticks() < deadline {
        sched::yield_now();
    }
    let done = process::record(pid).status != Status::Running;
    // Leave no process behind, including children of one that hung.
    (1..sched::MAX_TASKS).for_each(process::abort);
    done.then(|| (pid, process::record(pid)))
}

fn reports(r: &Record) -> &[u64] {
    &r.reports[..r.nreports]
}

/// Drain physical memory, chaining the frames through their first word.
fn drain() -> u64 {
    let mut head = 0;
    while let Some(frame) = frames::alloc() {
        // SAFETY: a fresh, identity-mapped, unshared frame.
        unsafe { (frame as *mut u64).write_volatile(head) };
        head = frame;
    }
    head
}

/// Free up to `n` frames of the chain; returns the rest.
fn refill(mut head: u64, n: usize) -> u64 {
    for _ in 0..n {
        if head == 0 {
            break;
        }
        // SAFETY: `head` is a frame owned by the chain.
        let next = unsafe { (head as *const u64).read_volatile() };
        frames::free(head);
        head = next;
    }
    head
}

fn byte(space: &AddressSpace, addr: u64) -> Option<u8> {
    let mut b = [0];
    space.copy_from_user(addr, 1, &mut b).map(|_| b[0])
}

/// The page tables themselves: sharing, reference counts, copy and reuse, and a
/// failed fork leaving the parent alone.
fn cow_frames() -> bool {
    let free = frames::free_count();
    let Ok((parent, _)) = uspace::load(USER_ELF) else {
        return false;
    };
    let page = STACK_BOTTOM;
    let ok = (|| {
        if !parent.copy_to_user(page, &[11]) {
            return None;
        }
        // Out of memory: every amount too small for a child must fail cleanly.
        let before = parent.frame_of(page)?;
        let mut chain = drain();
        let mut starved = true;
        for spare in 0..5 {
            chain = refill(chain, spare);
            let left = frames::free_count();
            starved &= parent.fork().is_none()
                && frames::free_count() == left
                && parent.frame_of(page)? == before
                && frames::refs(before.0) == 1;
            while let Some(frame) = frames::alloc() {
                // SAFETY: as in `drain`.
                unsafe { (frame as *mut u64).write_volatile(chain) };
                chain = frame;
            }
        }
        refill(chain, usize::MAX);
        let child = parent.fork()?;
        let shared = (|| {
            let (frame, writable) = parent.frame_of(page)?;
            let same = child.frame_of(page)? == (frame, false) && !writable;
            let counted = frames::refs(frame) == 2 && byte(&child, page)? == 11;
            // Text is shared read-only and never becomes copy-on-write.
            let text = parent.frame_of(USER_BASE)?.0;
            let text_ok = frames::refs(text) == 2 && child.break_cow(USER_BASE).is_none();
            // First writer copies; the other keeps the old contents.
            let copied = child.break_cow(page)? && child.copy_to_user(page, &[22]);
            let new = child.frame_of(page)?.0;
            let diverged = new != frame
                && frames::refs(frame) == 1
                && frames::refs(new) == 1
                && byte(&parent, page)? == 11
                && byte(&child, page)? == 22;
            // Last owner reuses its frame without allocating.
            let left = frames::free_count();
            let reused = !parent.break_cow(page)?
                && parent.frame_of(page)? == (frame, true)
                && frames::free_count() == left;
            Some(same && counted && text_ok && copied && diverged && reused)
        })();
        child.destroy();
        Some(starved && shared? && frames::refs(parent.frame_of(USER_BASE)?.0) == 1)
    })();
    parent.destroy();
    ok == Some(true) && frames::free_count() == free
}

// C45: parent and child share frames until one writes, see only their own
// writes, and every frame comes back when they end.
pub fn fork_copy_on_write() -> bool {
    let free = frames::free_count();
    let Some((pid, r)) = run(mode::FORK_COW, 0) else {
        return false;
    };
    // The first child exits with 7 only if it saw the fork-time value, not the
    // parent's later write, and then its own two writes.
    let interleaved = r.status == Status::Exited(0)
        && r.cow_copies + r.cow_reuses > 0
        && match *reports(&r) {
            [child, status, value, again, quiet, info, shared_status] => {
                child != pid as u64
                    && child < sched::MAX_TASKS as u64
                    && status == 7
                    && value == 5
                    && again == syscall::ECHILD
                    && quiet == 5
                    && info == 1
                    && shared_status == 6
            }
            _ => false,
        };
    let Some((_, many)) = run(mode::FORK_MANY, 0) else {
        return false;
    };
    let repeated = many.status == Status::Exited(0)
        && *reports(&many) == [210, 1, syscall::EAGAIN, 1];
    interleaved && repeated && cow_frames() && frames::free_count() == free
}

fn ends(mode: u64, arg: u64, status: Status) -> bool {
    run(mode, arg).is_some_and(|(_, r)| r.status == status)
}

// C46: handlers run in the target and execution resumes intact; SIGKILL cannot
// be caught; a forged signal frame gains no privilege.
pub fn signals() -> bool {
    let free = frames::free_count();
    let Some((_, own)) = run(mode::SIG_SELF, 0) else {
        return false;
    };
    let bad = syscall::EINVAL;
    let handled = own.status == Status::Exited(0)
        && *reports(&own) == [0, 1, 1, 10, 2, 1, bad, bad, bad, 7, 1];
    let asynchronous = run(mode::SIG_ASYNC, 0)
        .is_some_and(|(_, r)| r.status == Status::Exited(0) && *reports(&r) == [0, 10, 0]);
    // The parent kills a spinning child, then itself, despite its handler.
    let killed = run(mode::SIG_KILL, 0).is_some_and(|(_, r)| {
        r.status == Status::Signaled(SIGKILL) && *reports(&r) == [0, 0x200 | SIGKILL]
    });
    let default = ends(mode::SIG_DEFAULT, 0, Status::Signaled(12));
    let kernel_rip = ends(mode::SIG_FORGE_RIP, signals as *const () as u64, Status::BadReturn);
    // IOPL and IF from the frame are ignored, so `cli` still faults.
    let flags = run(mode::SIG_FORGE_FLAGS, 0).is_some_and(|(_, r)| {
        matches!(r.status, Status::Faulted { vector: GENERAL_PROTECTION, .. })
    });
    let noncanonical = ends(mode::SIG_FORGE_RIP, 0x8000_0000_0000, Status::BadReturn);
    handled
        && asynchronous
        && killed
        && default
        && kernel_rip
        && noncanonical
        && flags
        && frames::free_count() == free
}
