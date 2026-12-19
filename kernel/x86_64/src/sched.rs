// Kernel threads with round-robin scheduling: cooperative (`yield_now`),
// timer-preemptive (`set_preempt`), sleeping and blocking.
// Task 0 is the boot context. All scheduler state is changed with IF clear.
use crate::cpu::{irq_disable, irq_enable, irq_restore, irq_save};
use crate::sync::Global;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, Ordering};

pub const MAX_TASKS: usize = 8;
const STACK_SIZE: usize = 16 * 1024;

#[repr(C, align(16))]
struct Stack([u8; STACK_SIZE]);

#[derive(Clone, Copy, PartialEq)]
enum State {
    Ready,
    Blocked,
    Sleeping(u64),
    Done,
}

#[derive(Clone, Copy)]
struct Task {
    rsp: u64,
    entry: Option<fn()>,
    state: State,
}

struct Sched {
    tasks: [Task; MAX_TASKS],
    count: usize,
    current: usize,
}

static SCHED: Global<Sched> = Global::new(Sched {
    tasks: [Task { rsp: 0, entry: None, state: State::Done }; MAX_TASKS],
    count: 0,
    current: 0,
});
static STACKS: Global<[Stack; MAX_TASKS]> = Global::new([const { Stack([0; STACK_SIZE]) }; MAX_TASKS]);
static PREEMPT: AtomicBool = AtomicBool::new(false);
static IDLE: AtomicBool = AtomicBool::new(false);

global_asm!(
    r#"
.pushsection .text
.global switch_context
switch_context:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
.popsection
"#
);

extern "C" {
    pub fn switch_context(save_rsp: *mut u64, new_rsp: u64);
}

pub fn init() {
    // SAFETY: single-core initialisation before any thread exists.
    unsafe {
        let s = SCHED.as_ptr();
        (*s).count = 1;
        (*s).current = 0;
        (*s).tasks[0].state = State::Ready;
    }
}

/// Create a thread; reuses the slot and stack of a finished one.
pub fn spawn(entry: fn()) -> Option<usize> {
    let flags = irq_save();
    let s = SCHED.as_ptr();
    // SAFETY: interrupts masked; a Done task other than the current one never
    // runs again, so its stack can be rewritten.
    let id = unsafe {
        let count = (*s).count;
        let idx = (1..count)
            .find(|&i| i != (*s).current && (*s).tasks[i].state == State::Done)
            .or((count < MAX_TASKS).then_some(count));
        if let Some(idx) = idx {
            let top = (STACKS.as_ptr() as usize + (idx + 1) * STACK_SIZE) as *mut u64;
            *top.sub(2) = thread_trampoline as *const () as u64;
            for k in 3..=8 {
                *top.sub(k) = 0;
            }
            (*s).tasks[idx] = Task { rsp: top as u64 - 64, entry: Some(entry), state: State::Ready };
            (*s).count = count.max(idx + 1);
        }
        idx
    };
    irq_restore(flags);
    id
}

pub fn current_id() -> usize {
    // SAFETY: single-core read.
    unsafe { (*SCHED.as_ptr()).current }
}

/// Pick the next ready task after the current one and switch to it. Must be
/// called with IF clear. Halts until a sleeper wakes if nothing is ready.
fn schedule() {
    let s = SCHED.as_ptr();
    loop {
        // SAFETY: interrupts are masked, so the table is not changed under us,
        // and `switch_context` returns only when this task is resumed.
        unsafe {
            let now = crate::irq::ticks();
            let count = (*s).count;
            let cur = (*s).current;
            let tasks = &mut *core::ptr::addr_of_mut!((*s).tasks);
            for t in tasks[..count].iter_mut() {
                if matches!(t.state, State::Sleeping(w) if now >= w) {
                    t.state = State::Ready;
                }
            }
            if let Some(next) =
                (1..=count).map(|k| (cur + k) % count).find(|&i| (*s).tasks[i].state == State::Ready)
            {
                if next != cur {
                    (*s).current = next;
                    let save = core::ptr::addr_of_mut!((*s).tasks[cur].rsp);
                    switch_context(save, (*s).tasks[next].rsp);
                }
                return;
            }
        }
        IDLE.store(true, Ordering::SeqCst);
        // SAFETY: sti takes effect after hlt starts, so no wakeup is lost.
        unsafe { asm!("sti", "hlt", "cli") };
        IDLE.store(false, Ordering::SeqCst);
    }
}

pub fn yield_now() {
    let flags = irq_save();
    schedule();
    irq_restore(flags);
}

/// Block the calling thread for at least `n` timer ticks.
pub fn sleep(n: u64) {
    let flags = irq_save();
    set_state(current_id(), State::Sleeping(crate::irq::ticks() + n));
    schedule();
    irq_restore(flags);
}

/// Block until another thread calls `wake`. Caller must hold IF clear.
pub fn block_current() {
    set_state(current_id(), State::Blocked);
    schedule();
}

pub fn wake(id: usize) {
    let flags = irq_save();
    // SAFETY: interrupts masked.
    unsafe {
        let t = &mut (*SCHED.as_ptr()).tasks[id];
        if t.state == State::Blocked {
            t.state = State::Ready;
        }
    }
    irq_restore(flags);
}

fn set_state(id: usize, state: State) {
    // SAFETY: caller holds interrupts masked.
    unsafe { (*SCHED.as_ptr()).tasks[id].state = state };
}

/// Turn timer preemption on (enables interrupts) or off (disables them).
pub fn set_preempt(on: bool) {
    PREEMPT.store(on, Ordering::SeqCst);
    if on {
        irq_enable();
    } else {
        irq_disable();
    }
}

/// Called by the timer interrupt, after end-of-interrupt, with IF clear.
pub fn on_tick() {
    if PREEMPT.load(Ordering::SeqCst) && !IDLE.load(Ordering::SeqCst) {
        schedule();
    }
}

extern "C" fn thread_trampoline() -> ! {
    // SAFETY: reads this task's own entry.
    let entry = unsafe { (*SCHED.as_ptr()).tasks[current_id()].entry };
    if PREEMPT.load(Ordering::SeqCst) {
        irq_enable();
    }
    if let Some(f) = entry {
        f();
    }
    irq_disable();
    set_state(current_id(), State::Done);
    loop {
        schedule();
    }
}
