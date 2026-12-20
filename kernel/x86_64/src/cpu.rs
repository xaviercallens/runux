// CPU identification, control registers, and segment state.
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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

// ---- PCID ----------------------------------------------------------------
//
// With PCID the TLB survives the two CR3 loads of each Linux trap. PCID 0 is
// the kernel's; PCID 1 belongs to whichever Linux process returned to ring 3
// last. Only CPU 0 runs user programs, so none of this is per CPU. Every plain
// `write_cr3` still uses PCID 0 and flushes it.

static PCID: AtomicBool = AtomicBool::new(false);
/// Counts changes to user page tables.
static TABLE_CHANGES: AtomicU64 = AtomicU64::new(0);
/// What PCID 1 may hold translations for: this root, as of this change count.
static USER_ROOT: AtomicU64 = AtomicU64::new(0);
static USER_CHANGES: AtomicU64 = AtomicU64::new(0);
const NO_FLUSH: u64 = 1 << 63;

/// Turn PCID on if the CPU has it. CR3 must hold PCID 0.
pub fn enable_pcid() {
    if core::arch::x86_64::__cpuid(1).ecx & (1 << 17) == 0 {
        return;
    }
    // SAFETY: CPUID reports PCID, we are in long mode and CR3[11:0] is zero.
    unsafe { asm!("mov {t}, cr4", "bts {t}, 17", "mov cr4, {t}", t = out(reg) _, options(nostack)) };
    PCID.store(true, Ordering::Relaxed);
}

/// Every write to a user page-table entry must call this.
pub fn user_tables_changed() {
    TABLE_CHANGES.fetch_add(1, Ordering::Release);
}

/// Load a Linux process's tables just before returning to ring 3. PCID 1 is
/// flushed unless it last held this root and no user table has changed since.
///
/// # Safety
/// As `write_cr3`. CPU 0 only, interrupts off.
pub unsafe fn enter_user_cr3(pml4: u64) {
    if !PCID.load(Ordering::Relaxed) {
        return write_cr3(pml4);
    }
    let changes = TABLE_CHANGES.load(Ordering::Acquire);
    let same = USER_ROOT.swap(pml4, Ordering::Relaxed) == pml4
        && USER_CHANGES.swap(changes, Ordering::Relaxed) == changes;
    USER_CHANGES.store(changes, Ordering::Relaxed);
    write_cr3(pml4 | 1 | if same { NO_FLUSH } else { 0 });
}

/// Return to the kernel tables from a trap out of a Linux process, keeping
/// PCID 0's translations.
///
/// # Safety
/// As `write_cr3`. Only after `enter_user_cr3`, so that PCID 0 holds nothing
/// loaded from user tables.
pub unsafe fn leave_user_cr3(kernel: u64) {
    write_cr3(kernel | if PCID.load(Ordering::Relaxed) { NO_FLUSH } else { 0 });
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

pub const MSR_FS_BASE: u32 = 0xC000_0100;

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
