// Kernel threads with round-robin scheduling: cooperative (`yield_now`),
// timer-preemptive (`set_preempt`), sleeping and blocking.
// Task 0 is the boot context. All scheduler state is changed with IF clear.
// Every task has its own kernel stack and page-table root; a switch loads both
// CR3 and TSS.rsp0, so a trap from ring 3 lands on the stack of the task that
// was running and can be switched away from like any other kernel context.
use crate::cpu::{self, irq_disable, irq_enable, irq_restore, irq_save};
use crate::gdt;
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
    /// Finished, but its slot is held until `reap`.
    Zombie,
    Done,
}

#[derive(Clone, Copy)]
struct Task {
    rsp: u64,
    entry: Option<fn()>,
    state: State,
    cr3: u64,
    /// FS base: thread-local storage of a user program.
    fs: u64,
}

struct Sched {
    tasks: [Task; MAX_TASKS],
    count: usize,
    current: usize,
}

static SCHED: Global<Sched> = Global::new(Sched {
    tasks: [Task { rsp: 0, entry: None, state: State::Done, cr3: 0, fs: 0 }; MAX_TASKS],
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
        (*s).tasks[0].cr3 = cpu::read_cr3();
    }
}

/// The page tables of the boot context, used by every kernel thread.
pub fn kernel_cr3() -> u64 {
    // SAFETY: written once by `init`.
    unsafe { (*SCHED.as_ptr()).tasks[0].cr3 }
}

/// Create a thread; reuses the slot and stack of a finished one.
pub fn spawn(entry: fn()) -> Option<usize> {
    spawn_in(entry, kernel_cr3())
}

/// Create a thread that runs with the page tables at `cr3`.
pub fn spawn_in(entry: fn(), cr3: u64) -> Option<usize> {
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
            (*s).tasks[idx] = Task { rsp: top as u64 - 64, entry: Some(entry), state: State::Ready, cr3, fs: 0 };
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

fn stack_top(id: usize) -> u64 {
    STACKS.as_ptr() as u64 + ((id + 1) * STACK_SIZE) as u64
}

/// Whether the task has finished (and so will never be resumed).
pub fn is_done(id: usize) -> bool {
    let flags = irq_save();
    // SAFETY: interrupts masked.
    let done = unsafe { matches!((*SCHED.as_ptr()).tasks[id].state, State::Done | State::Zombie) };
    irq_restore(flags);
    done
}

/// Move the current task back to the kernel page tables, so that its own can
/// be freed.
pub fn leave_address_space() {
    let kernel = kernel_cr3();
    // SAFETY: the caller runs with IF clear on a kernel stack, which the
    // kernel tables map at the same address as every address space does.
    unsafe {
        (*SCHED.as_ptr()).tasks[current_id()].cr3 = kernel;
        cpu::write_cr3(kernel);
    }
}

/// Finish the current task. Must be called with IF clear.
pub fn exit_current() -> ! {
    set_state(current_id(), State::Done);
    loop {
        schedule();
    }
}

/// As `exit_current`, but keep the slot until `reap`.
pub fn exit_zombie() -> ! {
    set_state(current_id(), State::Zombie);
    loop {
        schedule();
    }
}

/// Stop another task for good; it must not be the current one. With `zombie`
/// its slot is held until `reap`.
pub fn cancel(id: usize, zombie: bool) {
    let flags = irq_save();
    if id != current_id() {
        set_state(id, if zombie { State::Zombie } else { State::Done });
    }
    irq_restore(flags);
}

/// Release a zombie's slot.
pub fn reap(id: usize) {
    let flags = irq_save();
    // SAFETY: interrupts masked.
    if unsafe { (*SCHED.as_ptr()).tasks[id].state == State::Zombie } {
        set_state(id, State::Done);
    }
    irq_restore(flags);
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
                    // The next task's user code would overwrite FPU registers
                    // that a system call of this one has not saved yet.
                    crate::entry::flush_fpu();
                    (*s).current = next;
                    let save = core::ptr::addr_of_mut!((*s).tasks[cur].rsp);
                    gdt::set_kernel_stack(stack_top(next));
                    if (*s).tasks[next].cr3 != cpu::read_cr3() {
                        cpu::write_cr3((*s).tasks[next].cr3);
                    }
                    if (*s).tasks[next].fs != (*s).tasks[cur].fs {
                        cpu::wrmsr(cpu::MSR_FS_BASE, (*s).tasks[next].fs);
                    }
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

/// Set the current task's FS base. `base` must be a canonical address.
pub fn set_fs(base: u64) {
    let flags = irq_save();
    // SAFETY: interrupts are masked; the MSR exists in long mode and the
    // caller checked the address.
    unsafe {
        let s = SCHED.as_ptr();
        (*s).tasks[(*s).current].fs = base;
        cpu::wrmsr(cpu::MSR_FS_BASE, base);
    }
    irq_restore(flags);
}

pub fn fs_base() -> u64 {
    // SAFETY: single-core read.
    unsafe { (*SCHED.as_ptr()).tasks[current_id()].fs }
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

/// Called by the timer interrupt, after end-of-interrupt, with IF clear. A task
/// interrupted in ring 3 is always preemptible, so it cannot keep the CPU.
pub fn on_tick(from_user: bool) {
    if from_user || (PREEMPT.load(Ordering::SeqCst) && !IDLE.load(Ordering::SeqCst)) {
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
    exit_current()
}
