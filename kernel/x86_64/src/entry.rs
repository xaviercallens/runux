// The `syscall` instruction: MSR set-up, the entry stub and its return.
//
// `syscall` changes CS, SS, RIP and RFLAGS only, so the stub switches to the
// task's kernel stack itself and builds the same `TrapFrame` and FXSAVE area as
// an interrupt. Interrupts are masked (FMASK) from entry to return. Only CPU 0
// runs user programs, so the two scratch words need no per-CPU storage.
//
// The FPU/SSE registers are not saved on entry: the kernel is built soft-float
// and never touches them, so they still hold the caller's values on return.
// The area is filled on demand instead (`save_fpu`): by any code that reads or
// replaces the trap's FPU image (fork, execve, signals, through
// `process::trap_fpu`) and by the scheduler before it switches away (another
// task's user code would overwrite the live registers). The word below the
// area says whether it was filled; the return reloads the FPU only then.
//
// The return uses `sysretq` only when `linux::sysret_ok` holds; a non-canonical
// RCX would make it fault in ring 0 on the user's stack. Every other frame goes
// back through `iretq`.
use crate::cpu;
use crate::idt::TrapFrame;
use crate::{linux, process};
use core::arch::global_asm;
use core::sync::atomic::{AtomicU64, Ordering};

/// Kernel stack of the running task, kept equal to TSS.rsp0.
pub static SYSCALL_KERNEL_RSP: AtomicU64 = AtomicU64::new(0);
/// The user's RSP, only between entry and the first push.
static SYSCALL_USER_RSP: AtomicU64 = AtomicU64::new(0);
/// The "saved" word of the running system call's FPU area while the area is
/// still empty, else 0. Cleared by the return and by `save_fpu`.
static FPU_PENDING: AtomicU64 = AtomicU64::new(0);

const EFER: u32 = 0xC000_0080;
const STAR: u32 = 0xC000_0081;
const LSTAR: u32 = 0xC000_0082;
const FMASK: u32 = 0xC000_0084;
/// Kernel CS 0x08 and SS 0x10; SYSRET takes SS 0x18|3 and CS 0x20|3 from 0x13.
const SELECTORS: u64 = (0x13 << 48) | (0x08 << 32);
/// `TrapFrame::vector` of a frame made by `syscall`.
pub const VECTOR: u64 = 0x100;

global_asm!(
    r#"
.pushsection .text
.macro POP_GPRS
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16             # vector and error code
.endm

.global syscall_entry
syscall_entry:
    mov [rip + {user_rsp}], rsp
    mov rsp, [rip + {kernel_rsp}]
    push 0x1B               # ss
    push qword ptr [rip + {user_rsp}]
    push r11                # rflags
    push 0x23               # cs
    push rcx                # rip
    push 0                  # error
    push {vector}
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    cld
    mov rbx, rsp
    and rsp, -16
    sub rsp, 528            # "saved" word, padding, then the FXSAVE area
    mov qword ptr [rsp], 0  # the FPU registers are still live
    mov [rip + {pending}], rsp
    mov rdi, rbx
    call syscall_trap       # returns 1 if sysretq may be used
    mov qword ptr [rip + {pending}], 0
    cmp qword ptr [rsp], 0
    je 3f
    fxrstor64 [rsp + 16]    # saved on demand: reload it, it may have changed
3:
    mov rsp, rbx
    test eax, eax
    jz 2f
    POP_GPRS
    pop rcx                 # rip
    add rsp, 8              # cs
    pop r11                 # rflags
    pop rsp
    sysretq
2:
    POP_GPRS
    iretq
.popsection
"#,
    user_rsp = sym SYSCALL_USER_RSP,
    kernel_rsp = sym SYSCALL_KERNEL_RSP,
    pending = sym FPU_PENDING,
    vector = const VECTOR,
);

extern "C" {
    fn syscall_entry();
}

/// Fill the FXSAVE area of a trap from the live registers, unless it is
/// filled already; `saved` is the word 16 bytes below the area. Interrupt
/// traps always save, so this only does work for a system call.
///
/// # Safety
/// `saved` must be the "saved" word of a trap of the current task on this
/// CPU, and nothing since that trap may have changed the FPU registers, which
/// holds while the task is not switched away (see `flush_fpu`).
pub unsafe fn save_fpu(saved: *mut u64) {
    // SAFETY: per the contract, the area is 16-byte aligned, writable and
    // ours, and the registers hold the trapped code's state.
    unsafe {
        if *saved == 0 {
            core::arch::asm!("fxsave64 [{}]", in(reg) saved.add(2), options(nostack, preserves_flags));
            *saved = 1;
        }
    }
    if FPU_PENDING.load(Ordering::Relaxed) == saved as u64 {
        FPU_PENDING.store(0, Ordering::Relaxed);
    }
}

/// Save the running system call's FPU registers into its trap before the
/// scheduler switches to another task. Interrupts must be off.
pub fn flush_fpu() {
    let pending = FPU_PENDING.load(Ordering::Relaxed);
    if pending != 0 {
        // SAFETY: a nonzero value is the "saved" word of the system call the
        // current task is in; the kernel does not use the FPU, so the
        // registers are still that task's.
        unsafe { save_fpu(pending as *mut u64) };
    }
}

/// Enable `syscall`/`sysret` on this CPU. Call once, after `gdt::install`.
pub fn install() {
    // SAFETY: these MSRs exist on every long-mode CPU. LSTAR is the stub above,
    // STAR matches the GDT, and SCE is set last.
    unsafe {
        cpu::wrmsr(STAR, SELECTORS);
        cpu::wrmsr(LSTAR, syscall_entry as *const () as u64);
        cpu::wrmsr(FMASK, kcore::linux::FMASK);
        cpu::wrmsr(EFER, cpu::rdmsr(EFER) | 1);
    }
}

#[no_mangle]
extern "C" fn syscall_trap(frame: *mut TrapFrame) -> u32 {
    // SAFETY: the stub passes a pointer to the frame it just built on this
    // task's kernel stack; it is valid and exclusively ours for this call.
    let f = unsafe { &mut *frame };
    if !linux::is_current() {
        process::illegal_syscall();
    }
    u32::from(linux::user_trap(f))
}
