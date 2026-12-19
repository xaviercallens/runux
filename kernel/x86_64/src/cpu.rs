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
