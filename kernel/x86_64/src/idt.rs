// Interrupt Descriptor Table, trap entry stubs, and the trap dispatcher.
//
// Every vector 0..=47, 0x80 and the SMP vectors 0xF0, 0xF1, 0xFF get an assembly stub that pushes a dummy or
// CPU-supplied error code and the vector number, then jumps to `isr_common`,
// which saves all general-purpose registers into a `TrapFrame` and calls
// `trap_dispatch`. Returning from `trap_dispatch` restores registers and
// executes `iretq`, so the dispatcher may edit the frame (rip, rax) to resume
// at a different place.
use crate::sync::Global;
use crate::{cpu, irq, port, smp, syscall};
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gate {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl Gate {
    const EMPTY: Gate = Gate {
        offset_low: 0,
        selector: 0,
        ist: 0,
        type_attr: 0,
        offset_mid: 0,
        offset_high: 0,
        reserved: 0,
    };
}

#[repr(C, packed)]
struct Idtr {
    limit: u16,
    base: u64,
}

const KERNEL_CODE_SELECTOR: u16 = 0x08;
const GATE_KERNEL_INT: u8 = 0x8E; // present, DPL 0, 64-bit interrupt gate
const GATE_USER_INT: u8 = 0xEE; // present, DPL 3 (callable from user mode)
const VECTORS: usize = 256;
const EXCEPTION_BREAKPOINT: u64 = 3;
const VECTOR_TIMER: u64 = 32;
const VECTOR_SYSCALL: u64 = 0x80;

static IDT: Global<[Gate; VECTORS]> = Global::new([Gate::EMPTY; VECTORS]);

pub static BREAKPOINT_HITS: AtomicU64 = AtomicU64::new(0);
static PROBE_ARMED: AtomicBool = AtomicBool::new(false);
static LAST_FAULT_VECTOR: AtomicU64 = AtomicU64::new(0);
static LAST_FAULT_ADDR: AtomicU64 = AtomicU64::new(0);
static LAST_FAULT_ERROR: AtomicU64 = AtomicU64::new(0);

global_asm!(
    r#"
.pushsection .text
.macro STUB_NOERR num
    .global isr_stub_\num
    .type isr_stub_\num, @function
isr_stub_\num:
    push 0
    push \num
    jmp isr_common
.endm
.macro STUB_ERR num
    .global isr_stub_\num
    .type isr_stub_\num, @function
isr_stub_\num:
    push \num
    jmp isr_common
.endm
.macro TABLE_ENTRY num
    .pushsection .rodata
    .quad isr_stub_\num
    .popsection
.endm
.macro ISR_NOERR num
    STUB_NOERR \num
    TABLE_ENTRY \num
.endm
.macro ISR_ERR num
    STUB_ERR \num
    TABLE_ENTRY \num
.endm

isr_common:
    cld                     # user code may arrive with DF set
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
    mov rbx, rsp            # callee-saved: keeps the frame pointer across the call
    and rsp, -16
    sub rsp, 528            # "saved" word, padding, FXSAVE area (as entry.rs)
    mov qword ptr [rsp], 1
    fxsave64 [rsp + 16]     # preempted code may have live SSE registers
    mov rdi, rbx            # first argument: &mut TrapFrame
    call trap_dispatch
    fxrstor64 [rsp + 16]
    mov rsp, rbx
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
    add rsp, 16             # discard vector and error code
    iretq

.popsection

.pushsection .rodata
.balign 8
.global isr_table
isr_table:
.popsection

ISR_NOERR 0
ISR_NOERR 1
ISR_NOERR 2
ISR_NOERR 3
ISR_NOERR 4
ISR_NOERR 5
ISR_NOERR 6
ISR_NOERR 7
ISR_ERR 8
ISR_NOERR 9
ISR_ERR 10
ISR_ERR 11
ISR_ERR 12
ISR_ERR 13
ISR_ERR 14
ISR_NOERR 15
ISR_NOERR 16
ISR_ERR 17
ISR_NOERR 18
ISR_NOERR 19
ISR_NOERR 20
ISR_NOERR 21
ISR_NOERR 22
ISR_NOERR 23
ISR_NOERR 24
ISR_NOERR 25
ISR_NOERR 26
ISR_NOERR 27
ISR_NOERR 28
ISR_NOERR 29
ISR_ERR 30
ISR_NOERR 31
ISR_NOERR 32
ISR_NOERR 33
ISR_NOERR 34
ISR_NOERR 35
ISR_NOERR 36
ISR_NOERR 37
ISR_NOERR 38
ISR_NOERR 39
ISR_NOERR 40
ISR_NOERR 41
ISR_NOERR 42
ISR_NOERR 43
ISR_NOERR 44
ISR_NOERR 45
ISR_NOERR 46
ISR_NOERR 47
STUB_NOERR 128
STUB_NOERR 240
STUB_NOERR 241
STUB_NOERR 255

.pushsection .text
.global probe_read_u8
probe_read_u8:
    movzx eax, byte ptr [rdi]
    ret
.global probe_write_u8
probe_write_u8:
    mov byte ptr [rdi], 0xC3
    xor eax, eax
    ret
.global probe_exec
probe_exec:
    xor eax, eax
    jmp rdi
.global probe_div
probe_div:
    xor edx, edx
    mov eax, 1
    xor ecx, ecx
    div ecx
    ret
.global probe_ud
probe_ud:
    ud2
    ret
.global probe_landing
probe_landing:
    ret
.popsection
"#
);

extern "C" {
    static isr_table: [u64; 48];
    fn isr_stub_128();
    fn isr_stub_240();
    fn isr_stub_241();
    fn isr_stub_255();
    fn probe_read_u8(addr: u64) -> u64;
    fn probe_landing();
    fn probe_write_u8(addr: u64) -> u64;
    fn probe_exec(addr: u64) -> u64;
    fn probe_div() -> u64;
    fn probe_ud() -> u64;
}

fn set_gate(vector: usize, handler: u64, attr: u8) {
    let gate = Gate {
        offset_low: handler as u16,
        selector: KERNEL_CODE_SELECTOR,
        ist: 0,
        type_attr: attr,
        offset_mid: (handler >> 16) as u16,
        offset_high: (handler >> 32) as u32,
        reserved: 0,
    };
    // SAFETY: single-core; vector < VECTORS by construction.
    unsafe { (*IDT.as_ptr())[vector] = gate };
}

/// Install the IDT: vectors 0..=47 to their stubs, 0x80 (syscalls) to its stub.
pub fn install() {
    for vector in 0..48 {
        // SAFETY: read of the linker-emitted stub address table.
        let handler = unsafe { isr_table[vector] };
        set_gate(vector, handler, GATE_KERNEL_INT);
    }
    set_gate(VECTOR_SYSCALL as usize, isr_stub_128 as usize as u64, GATE_USER_INT);

    set_gate(usize::from(smp::WAKE_VECTOR), isr_stub_240 as *const () as u64, GATE_KERNEL_INT);
    set_gate(usize::from(smp::TICK_VECTOR), isr_stub_241 as *const () as u64, GATE_KERNEL_INT);
    set_gate(usize::from(smp::SPURIOUS_VECTOR), isr_stub_255 as *const () as u64, GATE_KERNEL_INT);
    load();
}

/// Point this CPU at the shared IDT.
pub fn load() {
    let idtr = Idtr {
        limit: (VECTORS * core::mem::size_of::<Gate>() - 1) as u16,
        base: IDT.as_ptr() as u64,
    };
    // SAFETY: `idtr` lives on the stack for the duration of the lidt; the IDT
    // it points at is a static that is never moved.
    unsafe {
        asm!("lidt [{}]", in(reg) &idtr as *const Idtr, options(readonly, nostack, preserves_flags));
    }
}

/// Run a probe routine with fault recovery armed. Returns 0x100 if it
/// faulted; the vector, CR2 and error code are then available.
fn armed(f: impl FnOnce() -> u64) -> u64 {
    PROBE_ARMED.store(true, Ordering::SeqCst);
    let value = f();
    PROBE_ARMED.store(false, Ordering::SeqCst);
    value
}

pub fn probe_read(addr: u64) -> u64 {
    // SAFETY: a fault is recovered at `probe_landing`.
    armed(|| unsafe { probe_read_u8(addr) })
}

/// Writes a `ret` instruction byte to `addr`.
pub fn probe_write(addr: u64) -> u64 {
    // SAFETY: callers pass a scratch page or an address expected to fault.
    armed(|| unsafe { probe_write_u8(addr) })
}

pub fn probe_execute(addr: u64) -> u64 {
    // SAFETY: callers put a `ret` at `addr`, or expect the fetch to fault.
    armed(|| unsafe { probe_exec(addr) })
}

pub fn probe_divide_by_zero() -> u64 {
    // SAFETY: the #DE is recovered at `probe_landing`.
    armed(|| unsafe { probe_div() })
}

pub fn probe_invalid_opcode() -> u64 {
    // SAFETY: the #UD is recovered at `probe_landing`.
    armed(|| unsafe { probe_ud() })
}

pub fn last_fault_vector() -> u64 {
    LAST_FAULT_VECTOR.load(Ordering::SeqCst)
}

pub fn last_fault_addr() -> u64 {
    LAST_FAULT_ADDR.load(Ordering::SeqCst)
}

pub fn last_fault_error() -> u64 {
    LAST_FAULT_ERROR.load(Ordering::SeqCst)
}

#[no_mangle]
pub extern "C" fn trap_dispatch(frame: *mut TrapFrame) {
    // SAFETY: `isr_common` passes a pointer to the frame it just built on
    // the current stack; it is valid and exclusively ours for this call.
    let f = unsafe { &mut *frame };
    if f.cs & 3 == 3 {
        // The CPU loaded a null SS on the way in from ring 3.
        cpu::load_kernel_ss();
        crate::process::user_trap(f);
        return;
    }
    match f.vector {
        EXCEPTION_BREAKPOINT => {
            BREAKPOINT_HITS.fetch_add(1, Ordering::SeqCst);
        }
        0..=31 if PROBE_ARMED.swap(false, Ordering::SeqCst) => {
            LAST_FAULT_VECTOR.store(f.vector, Ordering::SeqCst);
            LAST_FAULT_ADDR.store(cpu::read_cr2(), Ordering::SeqCst);
            LAST_FAULT_ERROR.store(f.error, Ordering::SeqCst);
            f.rip = probe_landing as usize as u64;
            f.rax = 0x100;
        }
        0..=31 => fatal(f),
        VECTOR_TIMER => {
            irq::on_timer();
            irq::eoi(VECTOR_TIMER as u8);
            crate::sched::on_tick(false);
        }
        32..=47 => irq::eoi(f.vector as u8),
        VECTOR_SYSCALL => {
            f.rax = syscall::dispatch(f.rax, f.rdi);
        }
        v if v == u64::from(smp::WAKE_VECTOR) => smp::eoi(),
        v if v == u64::from(smp::TICK_VECTOR) => smp::on_tick(),
        v if v == u64::from(smp::SPURIOUS_VECTOR) => {}
        _ => fatal(f),
    }
}

pub fn fatal(f: &TrapFrame) -> ! {
    kprintln!(
        "[FATAL] exception vector={} error={:#x} rip={:#x} cr2={:#x}",
        f.vector,
        f.error,
        f.rip,
        cpu::read_cr2()
    );
    port::qemu_exit(0x11)
}
