// The runtime GDT and task-state segment. It replaces the boot GDT, keeping
// kernel code at 0x08 and kernel data at 0x10 and adding ring-3 segments and
// the TSS, whose rsp0 is the stack the CPU loads on a trap from ring 3.
use crate::smp::MAX_CPUS;
use crate::sync::Global;
use core::arch::{asm, global_asm};
use core::ptr::addr_of_mut;

const USER_DATA: u64 = 0x18 | 3;
const USER_CODE: u64 = 0x20 | 3;
const TSS_SELECTOR: u16 = 0x28;
/// Task register of every AP after `load_on_secondary`.
pub const AP_TASK_SELECTOR: u16 = TSS_SELECTOR;

#[repr(C, packed)]
struct Tss {
    reserved0: u32,
    rsp: [u64; 3],
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    /// Equal to the TSS size: there is no I/O bitmap, so ring 3 has no ports.
    iomap_base: u16,
}

const TSS_SIZE: usize = core::mem::size_of::<Tss>();

impl Tss {
    const EMPTY: Tss = Tss {
        reserved0: 0,
        rsp: [0; 3],
        reserved1: 0,
        ist: [0; 7],
        reserved2: 0,
        reserved3: 0,
        iomap_base: TSS_SIZE as u16,
    };
}

static TSS: Global<Tss> = Global::new(Tss::EMPTY);

static GDT: Global<[u64; 7]> = Global::new([
    0,
    0x00AF_9A00_0000_FFFF, // 0x08 kernel code
    0x00AF_9200_0000_FFFF, // 0x10 kernel data
    0x00AF_F200_0000_FFFF, // 0x18 user data
    0x00AF_FA00_0000_FFFF, // 0x20 user code
    0,                     // 0x28 TSS, low half
    0,                     //      TSS, high half
]);

#[repr(C, packed)]
struct Gdtr {
    limit: u16,
    base: u64,
}

/// Load the GDT and the task register. Call once, with interrupts off.
pub fn install() {
    let (low, high) = tss_descriptor(TSS.as_ptr() as u64);
    let gdtr = Gdtr { limit: 7 * 8 - 1, base: GDT.as_ptr() as u64 };
    // SAFETY: single-core boot code is the only user of the GDT; it is a
    // static, so it outlives the load. Selectors 0x08 and 0x10 describe the
    // same segments as in the boot GDT, so the loaded CS and SS stay valid.
    unsafe {
        (*GDT.as_ptr())[5] = low;
        (*GDT.as_ptr())[6] = high;
        asm!("lgdt [{}]", in(reg) &gdtr as *const Gdtr, options(readonly, nostack, preserves_flags));
        asm!("ltr {0:x}", in(reg) TSS_SELECTOR, options(nostack, preserves_flags));
    }
}

/// Per-AP copies of the GDT and TSS; slot 0 is unused (CPU 0 has `GDT`).
/// Each AP writes only its own slot, before loading it.
static AP_TSS: [Global<Tss>; MAX_CPUS] = [const { Global::new(Tss::EMPTY) }; MAX_CPUS];
static AP_GDT: [Global<[u64; 7]>; MAX_CPUS] = [const { Global::new([0; 7]) }; MAX_CPUS];

fn tss_descriptor(base: u64) -> (u64, u64) {
    let limit = TSS_SIZE as u64 - 1;
    // Present, type 9 (available 64-bit TSS).
    let low = limit | (base & 0x00FF_FFFF) << 16 | 0x89 << 40 | ((base >> 24) & 0xFF) << 56;
    (low, base >> 32)
}

/// Load a GDT and a TSS of its own on application processor `index`, with
/// `stack_top` as rsp0. It runs ring-0 code only, so rsp0 is never used yet;
/// CS (0x08) and SS (0x10) describe the same segments as in its start-up GDT.
/// Returns the task register read back.
pub fn load_on_secondary(index: usize, stack_top: u64) -> u16 {
    assert!(index != 0 && index < MAX_CPUS);
    let tss = AP_TSS[index].as_ptr();
    let gdt = AP_GDT[index].as_ptr();
    let tr: u16;
    // SAFETY: slot `index` belongs to this AP alone (CPU 0 gives each index to
    // one AP), and nothing reads it before the loads below. `GDT` rows 0..5
    // were finished by CPU 0 in `install` before any AP started. The tables
    // are statics, so they outlive the loads.
    unsafe {
        addr_of_mut!((*tss).rsp).cast::<u64>().write_unaligned(stack_top);
        let (low, high) = tss_descriptor(tss as u64);
        let mut table = GDT.as_ptr().read();
        table[5] = low;
        table[6] = high;
        gdt.write(table);
        let gdtr = Gdtr { limit: 7 * 8 - 1, base: gdt as u64 };
        asm!("lgdt [{}]", in(reg) &gdtr as *const Gdtr, options(readonly, nostack, preserves_flags));
        asm!("ltr {0:x}", in(reg) TSS_SELECTOR, options(nostack, preserves_flags));
        asm!("str {0:x}", out(reg) tr, options(nomem, nostack, preserves_flags));
    }
    tr
}

/// Set the stack used by the next trap from ring 3.
pub fn set_kernel_stack(top: u64) {
    // SAFETY: interrupts are off on a single core; `rsp` is inside the static
    // TSS but unaligned, hence the unaligned write through a raw pointer.
    unsafe { addr_of_mut!((*TSS.as_ptr()).rsp).cast::<u64>().write_unaligned(top) };
    // `syscall` does not read the TSS; its entry stub loads this instead.
    crate::entry::SYSCALL_KERNEL_RSP.store(top, core::sync::atomic::Ordering::Relaxed);
}

// enter_user(rip, rsp, arg0, arg1): drop to ring 3 with a clean register file.
global_asm!(
    r#"
.pushsection .data
.balign 16
user_fpu_init:
    .word 0x037F            # x87 control word: all exceptions masked
    .zero 22
    .long 0x1F80            # MXCSR: all exceptions masked
    .zero 484
.popsection
.pushsection .text
.global enter_user
enter_user:
    fxrstor64 [rip + user_fpu_init]
    mov ax, {data}
    mov ds, ax
    mov es, ax
    mov fs, ax
    mov gs, ax
    push {data}             # ss
    push rsi                # rsp
    push 0x202              # rflags: IF
    push {code}             # cs
    push rdi                # rip
    mov rdi, rdx
    mov rsi, rcx
    xor eax, eax
    xor ebx, ebx
    xor ecx, ecx
    xor edx, edx
    xor ebp, ebp
    xor r8d, r8d
    xor r9d, r9d
    xor r10d, r10d
    xor r11d, r11d
    xor r12d, r12d
    xor r13d, r13d
    xor r14d, r14d
    xor r15d, r15d
    iretq

# resume_user(frame, fpu): return to ring 3 with a full saved register file.
.global resume_user
resume_user:
    fxrstor64 [rsi]
    mov ax, {data}
    mov ds, ax
    mov es, ax
    mov gs, ax
    mov rsp, rdi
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
"#,
    data = const USER_DATA,
    code = const USER_CODE,
);

/// Give FS the user data selector. This zeroes its base, so set the base after.
pub fn load_user_fs() {
    // SAFETY: a ring-3 data selector may be loaded in ring 0, and the kernel
    // does not use FS.
    unsafe { core::arch::asm!("mov fs, {0:x}", in(reg) USER_DATA, options(nostack, preserves_flags)) };
}

extern "C" {
    /// # Safety
    /// Interrupts must be off, CR3 must hold the user address space and
    /// TSS.rsp0 the current task's kernel stack. The current stack is
    /// abandoned.
    pub fn enter_user(rip: u64, rsp: u64, arg0: u64, arg1: u64) -> !;
    /// # Safety
    /// As for `enter_user`; `frame` must hold a ring-3 frame (user CS and SS)
    /// and `fpu` a 16-byte aligned FXSAVE image.
    pub fn resume_user(frame: *const crate::idt::TrapFrame, fpu: *const u8) -> !;
}
