// Cooperative kernel threads with round-robin scheduling.
//
// Task 0 is the boot context (kmain). `spawn` creates a thread with its own
// 16 KiB stack. Threads switch only at `yield_now`, which saves the callee-saved
// registers and the stack pointer, then restores the next task's. A thread that
// returns from its entry function is marked done and is skipped thereafter.
use crate::sync::Global;
use core::arch::global_asm;

const MAX_TASKS: usize = 8;
const STACK_SIZE: usize = 16 * 1024;

#[repr(C, align(16))]
struct Stack([u8; STACK_SIZE]);

#[derive(Clone, Copy)]
struct Task {
    rsp: u64,
    entry: Option<fn()>,
    done: bool,
}

const EMPTY_TASK: Task = Task {
    rsp: 0,
    entry: None,
    done: false,
};

struct Sched {
    tasks: [Task; MAX_TASKS],
    count: usize,
    current: usize,
}

static SCHED: Global<Sched> = Global::new(Sched {
    tasks: [EMPTY_TASK; MAX_TASKS],
    count: 0,
    current: 0,
});

static STACKS: Global<[Stack; MAX_TASKS]> = Global::new([const { Stack([0; STACK_SIZE]) }; MAX_TASKS]);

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
    /// Saves callee-saved state and the current rsp to `*save_rsp`, then
    /// resumes the context whose stack pointer is `new_rsp`.
    fn switch_context(save_rsp: *mut u64, new_rsp: u64);
}

pub fn init() {
    // SAFETY: single-core initialisation before any thread exists.
    unsafe {
        let s = SCHED.as_ptr();
        (*s).count = 1;
        (*s).current = 0;
    }
}

/// Create a thread that runs `entry`. Returns its task id, or None when full.
pub fn spawn(entry: fn()) -> Option<usize> {
    let s = SCHED.as_ptr();
    // SAFETY: single-core; the stack array and task table are not aliased.
    unsafe {
        let idx = (*s).count;
        if idx >= MAX_TASKS {
            return None;
        }
        let top = (STACKS.as_ptr() as usize + (idx + 1) * STACK_SIZE) as *mut u64;
        // Initial frame, matching switch_context's pop order: six zeroed
        // callee-saved slots, then the return address (the trampoline).
        *top.sub(2) = thread_trampoline as usize as u64;
        for k in 3..=8 {
            *top.sub(k) = 0;
        }
        let task = &mut (*s).tasks[idx];
        task.rsp = top as u64 - 64;
        task.entry = Some(entry);
        task.done = false;
        (*s).count = idx + 1;
        Some(idx)
    }
}

/// Id of the running task.
pub fn current_id() -> usize {
    // SAFETY: single-core read.
    unsafe { (*SCHED.as_ptr()).current }
}

/// Whether task `id` has returned from its entry function.
pub fn is_done(id: usize) -> bool {
    // SAFETY: single-core read.
    unsafe { (*SCHED.as_ptr()).tasks[id].done }
}

/// Switch to the next runnable task in round-robin order, if any.
pub fn yield_now() {
    let s = SCHED.as_ptr();
    // SAFETY: single-core; `save` and the task table are distinct memory, and
    // `switch_context` returns only when this task is scheduled again.
    unsafe {
        let n = (*s).count;
        let cur = (*s).current;
        for step in 1..n {
            let next = (cur + step) % n;
            if !(*s).tasks[next].done {
                (*s).current = next;
                let save = core::ptr::addr_of_mut!((*s).tasks[cur].rsp);
                let new_rsp = (*s).tasks[next].rsp;
                switch_context(save, new_rsp);
                return;
            }
        }
    }
}

extern "C" fn thread_trampoline() -> ! {
    let s = SCHED.as_ptr();
    // SAFETY: reads this task's own entry; single-core.
    let entry = unsafe { (*s).tasks[(*s).current].entry };
    if let Some(f) = entry {
        f();
    }
    // SAFETY: marks this task finished; single-core.
    unsafe {
        let cur = (*s).current;
        (*s).tasks[cur].done = true;
    }
    loop {
        yield_now();
    }
}
