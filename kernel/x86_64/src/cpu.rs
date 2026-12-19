// CPU identification, control registers, and segment state.
use core::arch::asm;

/// `cpuid` for one leaf. Returns [eax, ebx, ecx, edx].
pub fn cpuid(leaf: u32) -> [u32; 4] {
    let eax: u32;
    let ebx: u32;
    let ecx: u32;
    let edx: u32;
    // SAFETY: `cpuid` has no memory or stack effects. rbx is reserved by LLVM,
    // so it is saved to a temporary and restored around the instruction.
    unsafe {
        asm!(
            "mov {tmp:r}, rbx",
            "cpuid",
            "xchg {tmp:r}, rbx",
            tmp = out(reg) ebx,
            inout("eax") leaf => eax,
            inout("ecx") 0u32 => ecx,
            out("edx") edx,
            options(nostack, preserves_flags),
        );
    }
    [eax, ebx, ecx, edx]
}

pub fn read_cr0() -> u64 {
    let v: u64;
    // SAFETY: reading a control register has no side effects.
    unsafe { asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn read_cr2() -> u64 {
    let v: u64;
    // SAFETY: reading CR2 (last page-fault address) has no side effects.
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn read_cr3() -> u64 {
    let v: u64;
    // SAFETY: reading CR3 has no side effects.
    unsafe { asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn read_cr4() -> u64 {
    let v: u64;
    // SAFETY: reading CR4 has no side effects.
    unsafe { asm!("mov {}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn read_cs() -> u16 {
    let v: u16;
    // SAFETY: reading a segment selector has no side effects.
    unsafe { asm!("mov {0:x}, cs", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn read_ss() -> u16 {
    let v: u16;
    // SAFETY: reading a segment selector has no side effects.
    unsafe { asm!("mov {0:x}, ss", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn load_kernel_ss() {
    // SAFETY: selector 0x10 is the flat ring-0 data segment in every GDT the
    // kernel loads.
    unsafe { asm!("mov ss, {0:x}", in(reg) 0x10u16, options(nostack, preserves_flags)) };
}

/// # Safety
/// `pml4` must be the physical address of page tables that map the running
/// kernel code, stack and data.
pub unsafe fn write_cr3(pml4: u64) {
    asm!("mov cr3, {}", in(reg) pml4, options(nostack, preserves_flags));
}

pub fn invlpg(addr: u64) {
    // SAFETY: invlpg only invalidates a TLB entry; it does not access memory.
    unsafe { asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags)) };
}

/// Enable x87/SSE: clear CR0.EM, set CR0.MP, set CR4.OSFXSR and
/// CR4.OSXMMEXCPT. Required before any SSE instruction (Rust uses SSE2 for
/// f64 arithmetic and for some memory operations).
pub fn enable_sse() {
    let mut cr0 = read_cr0();
    cr0 &= !(1 << 2); // EM = 0
    cr0 |= 1 << 1; // MP = 1
    let mut cr4 = read_cr4();
    cr4 |= 1 << 9; // OSFXSR
    cr4 |= 1 << 10; // OSXMMEXCPT
    // SAFETY: CR0/CR4 writes only toggle FPU/SSE enablement bits that the
    // boot path leaves at their reset values; no paging or mode bits change.
    unsafe {
        asm!("mov cr0, {}", in(reg) cr0, options(nostack, preserves_flags));
        asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
    }
}

const RFLAGS_IF: u64 = 1 << 9;

pub fn irq_enable() {
    // SAFETY: only called after the IDT is installed.
    unsafe { asm!("sti", options(nostack)) };
}

pub fn irq_disable() {
    // SAFETY: masking interrupts has no memory effects.
    unsafe { asm!("cli", options(nostack)) };
}

/// Disable interrupts and return the previous RFLAGS.
pub fn irq_save() -> u64 {
    let flags: u64;
    // SAFETY: pushes and pops one word; then masks interrupts.
    unsafe { asm!("pushfq", "pop {}", "cli", out(reg) flags) };
    flags
}

pub fn irq_restore(flags: u64) {
    if flags & RFLAGS_IF != 0 {
        irq_enable();
    }
}

pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: lfence orders the read; rdtsc only reads the counter.
    unsafe { asm!("lfence", "rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    u64::from(hi) << 32 | u64::from(lo)
}

/// Enforce page protection: EFER.NXE (no-execute) and CR0.WP (read-only pages
/// also apply to the kernel).
pub fn enable_page_protection() {
    // SAFETY: sets only NXE in EFER and WP in CR0; existing mappings are
    // writable and executable, so none of them changes meaning.
    unsafe {
        asm!("rdmsr", "or eax, 0x800", "wrmsr", in("ecx") 0xC000_0080u32, out("eax") _, out("edx") _);
        asm!("mov cr0, {}", in(reg) read_cr0() | (1 << 16), options(nostack));
    }
}

/// # Safety
/// `msr` must exist on this CPU.
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    u64::from(hi) << 32 | u64::from(lo)
}

/// # Safety
/// `msr` must exist on this CPU and `value` must be valid for it; the new value
/// takes effect at once.
pub unsafe fn wrmsr(msr: u32, value: u64) {
    asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags));
}

/// Open a one-instruction interrupt window, then mask again.
pub fn irq_window() {
    // SAFETY: only called after the IDT is installed, with no lock held; `sti`
    // defers interrupts by one instruction, so `nop` is where they arrive.
    unsafe { asm!("sti", "nop", "cli", options(nostack)) };
}
