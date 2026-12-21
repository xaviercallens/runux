// Application-processor bring-up (INIT-SIPI-SIPI), a per-CPU local APIC timer
// tick and a minimal job mailbox. The start-up states and stack layout are
// `kcore::smp` (host-tested).
//
// An AP runs with the kernel page tables, its own GDT and TSS, and the shared
// IDT. It halts until its local APIC timer ticks or CPU 0 posts a job and sends
// it an interrupt. The scheduler, processes and paging stay CPU-0 only: a job
// may use atomics, `SpinLock`, the console, the frame allocator and the heap.
// It must not touch other `Global` state or pages mapped after bring-up,
// because there is no TLB shootdown. The tick handler touches atomics only
// (see docs/SMP.md for the statics an SMP scheduler would have to protect).
use crate::sync::{Global, SpinLock};
use crate::{acpi, cpu, frames, gdt, idt, mb2, paging, time};
use core::arch::{asm, global_asm};
use core::ptr::{addr_of, read_volatile, write_volatile};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use kcore::smp::{ApState, Bringup, StackArea};

pub const MAX_CPUS: usize = 4;
pub const WAKE_VECTOR: u8 = 0xF0;
pub const SPURIOUS_VECTOR: u8 = 0xFF;
/// Local APIC timer of an AP.
pub const TICK_VECTOR: u8 = 0xF1;
/// AP timer rate.
const TICK_HZ: u64 = 100;
pub const STACKS: StackArea = StackArea { base: 0x0000_0100_0000_0000, guard: 4096, size: 16 * 1024 };

const APIC_ID: u64 = 0x20;
const APIC_EOI: u64 = 0xB0;
const APIC_LVT_TIMER: u64 = 0x320;
const APIC_TIMER_INITIAL: u64 = 0x380;
const APIC_TIMER_CURRENT: u64 = 0x390;
const APIC_TIMER_DIVIDE: u64 = 0x3E0;
const LVT_MASKED: u32 = 1 << 16;
const LVT_PERIODIC: u32 = 1 << 17;
const DIVIDE_BY_16: u32 = 0b0011;
const APIC_SVR: u64 = 0xF0;
const APIC_ICR_LOW: u64 = 0x300;
const APIC_ICR_HIGH: u64 = 0x310;
const ICR_PENDING: u32 = 1 << 12;
const ICR_INIT: u32 = 0x4500;
const ICR_STARTUP: u32 = 0x4600;
const ICR_FIXED: u32 = 0x4000;
const CACHE_DISABLE: u64 = 1 << 4 | 1 << 3; // PCD | PWT
const PARAMS: u64 = 0xF00;

static LAPIC: AtomicU64 = AtomicU64::new(0);
/// CPUs online, including CPU 0. APs take indices 1..ONLINE.
static ONLINE: AtomicUsize = AtomicUsize::new(1);
static APIC_IDS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Set by each AP's own Rust code.
static ARRIVED: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(0) }; MAX_CPUS];
static MAILBOX_LOCK: SpinLock = SpinLock::new();
static MAILBOX: Global<[Option<fn(usize)>; MAX_CPUS]> = Global::new([None; MAX_CPUS]);
/// Jobs accepted per CPU, changed under `MAILBOX_LOCK`. A job's ticket is its
/// number in this sequence; jobs finish in the same order.
static POSTED: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static FINISHED: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// TSC cycles in 10 ms, measured by CPU 0 against the PIT before any AP starts.
static TSC_PER_10MS: AtomicU64 = AtomicU64::new(0);
/// Local APIC timer interrupts taken by each AP, counted by the AP itself.
static TICKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Initial count each AP chose for its timer (0: no timer).
static TIMER_COUNT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Task register each AP read back after `ltr`.
static TASK_REGISTER: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

// The trampoline is copied to a page below 1 MiB. It starts in real mode with
// CS = page >> 4 and takes everything it needs from the block at offset 0xF00:
//   +00 temporary GDT (0x08 64-bit code, 0x10 data, 0x18 32-bit code)
//   +20 GDTR          +28 far pointer to the 32-bit part
//   +30 far pointer to the 64-bit part
//   +38 CR3  +3C CR4  +40 CR0  +44 stage
//   +48 stack top     +50 entry function   +58 CPU index
global_asm!(
    r#"
.pushsection .rodata.ap_trampoline, "a"
.global ap_trampoline_start
.global ap_trampoline_32
.global ap_trampoline_64
.global ap_trampoline_end
.code16
ap_trampoline_start:
    cli
    cld
    mov ax, cs
    mov ds, ax
    xor ebx, ebx
    mov bx, ax
    shl ebx, 4                          # linear address of this page
    lgdt [0xF20]
    mov eax, cr0
    or al, 1
    mov cr0, eax
    .byte 0x66, 0xFF, 0x2E, 0x28, 0x0F  # jmp far dword ptr [0xF28]
.code32
ap_trampoline_32:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    mov eax, [ebx + 0xF3C]
    mov cr4, eax
    mov eax, [ebx + 0xF38]
    mov cr3, eax
    mov ecx, 0xC0000080
    rdmsr
    or eax, 0x900                       # EFER.LME | EFER.NXE
    wrmsr
    mov dword ptr [ebx + 0xF44], 1
    mov eax, [ebx + 0xF40]
    mov cr0, eax                        # paging on; also clears CD and NW
    .byte 0xFF, 0xAB, 0x30, 0x0F, 0, 0  # jmp far [ebx + 0xF30]
.code64
ap_trampoline_64:
    mov ebx, ebx                        # zero the undefined upper half
    mov dword ptr [rbx + 0xF44], 2
    mov rsp, [rbx + 0xF48]
    mov rdi, [rbx + 0xF58]
    xor ebp, ebp
    call qword ptr [rbx + 0xF50]
    ud2
ap_trampoline_end:
.popsection
"#
);

extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_32: u8;
    static ap_trampoline_64: u8;
    static ap_trampoline_end: u8;
}

fn apic_read(reg: u64) -> u32 {
    // SAFETY: LAPIC holds the mapped, uncached local APIC page and `reg` is an
    // aligned register offset inside it.
    unsafe { read_volatile((LAPIC.load(Ordering::SeqCst) + reg) as *const u32) }
}

fn apic_write(reg: u64, value: u32) {
    // SAFETY: as for `apic_read`.
    unsafe { write_volatile((LAPIC.load(Ordering::SeqCst) + reg) as *mut u32, value) };
}

/// Send an interprocessor interrupt; false if it stays undelivered.
fn send_ipi(apic_id: u8, command: u32) -> bool {
    // The two ICR writes must not be split by another thread's IPI.
    let flags = cpu::irq_save();
    apic_write(APIC_ICR_HIGH, u32::from(apic_id) << 24);
    apic_write(APIC_ICR_LOW, command);
    cpu::irq_restore(flags);
    (0..1_000_000).any(|_| {
        core::hint::spin_loop();
        apic_read(APIC_ICR_LOW) & ICR_PENDING == 0
    })
}

/// End-of-interrupt for the wake-up vector.
pub fn eoi() {
    apic_write(APIC_EOI, 0);
}

/// Index of the AP running this code, from its local APIC id register. Slots
/// are filled in order before each SIPI, so the first match is the AP's own.
fn ap_index() -> Option<usize> {
    let id = u64::from(apic_read(APIC_ID) >> 24);
    (1..MAX_CPUS).find(|&i| APIC_IDS[i].load(Ordering::SeqCst) == id)
}

/// Local APIC timer interrupt of an AP (`TICK_VECTOR`). Touches atomics and the
/// CPU's own local APIC only.
pub fn on_tick() {
    if let Some(index) = ap_index() {
        TICKS[index].fetch_add(1, Ordering::SeqCst);
    }
    eoi();
}

/// Timer interrupts taken so far by CPU `index`: the PIT for CPU 0, the
/// CPU's own local APIC timer for an AP.
pub fn ticks(index: usize) -> u64 {
    if index == 0 {
        crate::irq::ticks()
    } else {
        TICKS[index].load(Ordering::SeqCst)
    }
}

/// Initial count of AP `index`'s timer, and the task register it loaded.
pub fn timer_and_tr(index: usize) -> (u64, u16) {
    (TIMER_COUNT[index].load(Ordering::SeqCst), TASK_REGISTER[index].load(Ordering::SeqCst) as u16)
}

/// Start this AP's local APIC timer, periodic at about `TICK_HZ`. The count
/// is calibrated here against the TSC, whose rate CPU 0 measured.
fn start_timer(index: usize) {
    let window = TSC_PER_10MS.load(Ordering::SeqCst);
    apic_write(APIC_TIMER_DIVIDE, DIVIDE_BY_16);
    apic_write(APIC_LVT_TIMER, LVT_MASKED | u32::from(TICK_VECTOR));
    apic_write(APIC_TIMER_INITIAL, u32::MAX);
    let start = cpu::rdtsc();
    while cpu::rdtsc().wrapping_sub(start) < window {
        core::hint::spin_loop();
    }
    let per_10ms = u64::from(u32::MAX - apic_read(APIC_TIMER_CURRENT));
    apic_write(APIC_TIMER_INITIAL, 0);
    // 10 ms worth of counts, for 100 Hz; at least 1000 counts, so that even a
    // zero calibration leaves a bounded interrupt rate.
    let count = (per_10ms * 100 / TICK_HZ).clamp(1000, u64::from(u32::MAX));
    TIMER_COUNT[index].store(count, Ordering::SeqCst);
    apic_write(APIC_LVT_TIMER, LVT_PERIODIC | u32::from(TICK_VECTOR));
    apic_write(APIC_TIMER_INITIAL, count as u32);
}

/// TSC cycles in 10 ms, as CPU 0 measured them before starting the APs (0 if
/// no AP was started).
pub fn tsc_per_10ms() -> u64 {
    TSC_PER_10MS.load(Ordering::SeqCst)
}

pub fn current_apic_id() -> u8 {
    (cpu::cpuid(1)[1] >> 24) as u8
}

pub fn online() -> usize {
    ONLINE.load(Ordering::SeqCst)
}

pub fn apic_id_of(index: usize) -> u8 {
    APIC_IDS[index].load(Ordering::SeqCst) as u8
}

/// A free page below 640 KiB for the trampoline. The frame allocator never
/// hands out memory below 1 MiB.
fn trampoline_page() -> Option<u64> {
    let info = mb2::info_addr();
    let info_end = info + u64::from(mb2::total_size());
    let mut found = None;
    mb2::for_each_region(|base, len, kind| {
        let mut page = (base.max(0x8000) + 0xFFF) & !0xFFF;
        while found.is_none() && kind == mb2::AVAILABLE && page < 0x9_0000 && page + 0x1000 <= base + len {
            if page + 0x1000 <= info || page >= info_end {
                found = Some(page);
            }
            page += 0x1000;
        }
    });
    found
}

fn map_stack(index: usize) -> bool {
    let mut virt = STACKS.lo(index);
    while virt < STACKS.hi(index) {
        let Some(frame) = frames::alloc() else {
            return false;
        };
        if !paging::map_page(virt, frame, paging::WRITABLE | paging::NO_EXECUTE) {
            frames::free(frame);
            return false;
        }
        virt += 4096;
    }
    true
}

fn param32(page: u64, off: u64, value: u32) {
    // SAFETY: `page` is the identity-mapped trampoline page and the aligned
    // offset is inside its parameter block; no AP is in flight while CPU 0
    // writes it (`Bringup` allows one at a time).
    unsafe { write_volatile((page + PARAMS + off) as *mut u32, value) };
}

fn param64(page: u64, off: u64, value: u64) {
    param32(page, off, value as u32);
    param32(page, off + 4, (value >> 32) as u32);
}

fn load_trampoline(page: u64) {
    let start = addr_of!(ap_trampoline_start);
    let offset = |symbol: *const u8| symbol as u64 - start as u64;
    let len = offset(addr_of!(ap_trampoline_end)) as usize;
    assert!(len <= PARAMS as usize);
    // SAFETY: the source is the `len`-byte trampoline image in .rodata; the
    // destination is a whole reserved page that does not overlap it.
    unsafe { core::ptr::copy_nonoverlapping(start, page as *mut u8, len) };
    for (i, descriptor) in [0u64, 0x00AF_9A00_0000_FFFF, 0x00CF_9200_0000_FFFF, 0x00CF_9A00_0000_FFFF]
        .into_iter()
        .enumerate()
    {
        param64(page, i as u64 * 8, descriptor);
    }
    let gdt_base = (page + PARAMS) as u32;
    // GDTR: 16-bit limit, then the base.
    param32(page, 0x20, 31 | gdt_base << 16);
    param32(page, 0x24, gdt_base >> 16);
    param32(page, 0x28, (page + offset(addr_of!(ap_trampoline_32))) as u32);
    param32(page, 0x2C, 0x18);
    param32(page, 0x30, (page + offset(addr_of!(ap_trampoline_64))) as u32);
    param32(page, 0x34, 0x08);
}

fn stage(page: u64) -> u32 {
    // SAFETY: aligned word inside the trampoline page, written by the AP.
    unsafe { read_volatile((page + PARAMS + 0x44) as *const u32) }
}

/// Wait at most `tens_of_ms * 10` ms for `done`.
fn wait_ms(tens_of_ms: u32, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..tens_of_ms {
        if done() {
            return true;
        }
        time::pit_wait_10ms();
    }
    done()
}

fn start_one(states: &mut Bringup<MAX_CPUS>, page: u64, index: usize, apic_id: u8) -> bool {
    if !map_stack(index) || !states.advance(index, ApState::InitSent) {
        return false;
    }
    // The boot PML4 is in .bss, far below 4 GiB.
    param32(page, 0x38, crate::sched::kernel_cr3() as u32);
    // Without PCIDE (bit 17): it cannot be set before long mode, and this CPU
    // runs no user programs.
    param32(page, 0x3C, cpu::read_cr4() as u32 & !(1 << 17));
    param32(page, 0x40, cpu::read_cr0() as u32);
    param32(page, 0x44, 0);
    param64(page, 0x48, STACKS.hi(index));
    param64(page, 0x50, ap_main as extern "C" fn(usize) -> ! as usize as u64);
    param64(page, 0x58, index as u64);
    APIC_IDS[index].store(u64::from(apic_id), Ordering::SeqCst);

    let arrived = || ARRIVED[index].load(Ordering::SeqCst) != 0;
    let startup = ICR_STARTUP | (page >> 12) as u32;
    let mut sent = send_ipi(apic_id, ICR_INIT);
    time::pit_wait_10ms();
    sent &= send_ipi(apic_id, startup) && states.advance(index, ApState::SipiSent);
    if sent && !wait_ms(1, arrived) {
        sent = send_ipi(apic_id, startup);
    }
    if sent && wait_ms(50, arrived) && stage(page) == 2 {
        return [ApState::Trampoline, ApState::LongMode, ApState::Online]
            .into_iter()
            .all(|to| states.advance(index, to));
    }
    // Back to wait-for-SIPI, so it cannot be executing when the page is reused.
    send_ipi(apic_id, ICR_INIT);
    states.advance(index, ApState::Failed);
    false
}

/// Start every other processor in the MADT (up to `MAX_CPUS`), one at a time.
/// Returns the number of CPUs online. Call from CPU 0; repeat calls do nothing.
pub fn start(info: &acpi::Info) -> usize {
    static STARTED: AtomicUsize = AtomicUsize::new(0);
    if STARTED.swap(1, Ordering::SeqCst) != 0 {
        return online();
    }
    // IA32_APIC_BASE: bit 10 is x2APIC mode, where the MMIO registers are off.
    let apic_msr: u32;
    // SAFETY: reading this architectural MSR has no side effects.
    unsafe {
        asm!("rdmsr", in("ecx") 0x1Bu32, out("eax") apic_msr, out("edx") _, options(nomem, nostack));
    }
    let base = info.lapic_base;
    if apic_msr & (1 << 10) != 0
        || !paging::ensure_identity(base, 4096, paging::WRITABLE | paging::NO_EXECUTE | CACHE_DISABLE)
    {
        return online();
    }
    LAPIC.store(base, Ordering::SeqCst);
    let Some(page) = trampoline_page() else {
        return online();
    };
    let tsc = cpu::rdtsc();
    time::pit_wait_10ms();
    TSC_PER_10MS.store(cpu::rdtsc().wrapping_sub(tsc), Ordering::SeqCst);
    load_trampoline(page);
    let me = current_apic_id();
    APIC_IDS[0].store(u64::from(me), Ordering::SeqCst);
    let mut states = Bringup::<MAX_CPUS>::new();
    let mut index = 1;
    for &id in info.cpu_ids().iter().filter(|&&id| id != me) {
        if index == MAX_CPUS || !start_one(&mut states, page, index, id) {
            break;
        }
        index += 1;
        ONLINE.store(index, Ordering::SeqCst);
    }
    // CPU 0's slot of the stack area, used when it takes part in SMP work.
    if !map_stack(0) {
        kprintln!("[WARN] smp: no stack for CPU 0");
    }
    online()
}

/// First Rust code of an AP, on its own stack with interrupts off.
extern "C" fn ap_main(index: usize) -> ! {
    let tr = gdt::load_on_secondary(index, STACKS.hi(index));
    TASK_REGISTER[index].store(u64::from(tr), Ordering::SeqCst);
    idt::load();
    // Software-enable this CPU's local APIC so it accepts the wake-up IPI.
    apic_write(APIC_SVR, 0x100 | u32::from(SPURIOUS_VECTOR));
    start_timer(index);
    ARRIVED[index].store(1, Ordering::SeqCst);
    loop {
        // SAFETY: the mailbox is only accessed under its lock.
        let job = MAILBOX_LOCK.with(|| unsafe { (*MAILBOX.as_ptr())[index].take() });
        if let Some(job) = job {
            job(index);
            FINISHED[index].fetch_add(1, Ordering::SeqCst);
            continue;
        }
        // SAFETY: IF is clear here, so an IPI sent after the mailbox check
        // stays pending until `sti`, whose shadow covers `hlt`: no lost wakeup.
        unsafe { asm!("sti", "hlt", "cli") };
    }
}

/// Ask the online AP `index` to run `job(index)`. Returns the completion count
/// to pass to `wait`.
pub fn post(index: usize, job: fn(usize)) -> Option<u64> {
    if index == 0 || index >= online() {
        return None;
    }
    // SAFETY: the mailbox is only accessed under its lock.
    let ticket = MAILBOX_LOCK.with(|| unsafe {
        let slot = &mut (*MAILBOX.as_ptr())[index];
        if slot.is_some() {
            return None;
        }
        *slot = Some(job);
        Some(POSTED[index].fetch_add(1, Ordering::SeqCst) + 1)
    })?;
    send_ipi(apic_id_of(index), ICR_FIXED | u32::from(WAKE_VECTOR)).then_some(ticket)
}

/// Wait (bounded) for the job with this ticket to finish.
pub fn wait(index: usize, ticket: u64) -> bool {
    wait_ms(500, || FINISHED[index].load(Ordering::SeqCst) >= ticket)
}

/// Boot-time bring-up: read the CPU list from the ACPI MADT (Multiboot2 gives
/// only the RSDP, no CPU list) and start the APs. The scheduler stays on CPU 0.
pub fn boot() -> usize {
    match acpi::discover() {
        Ok(info) => {
            let cpus = start(&info);
            kprintln!("[SMP] madt cpus={} apic_ids={:?}", info.cpu_ids().len(), info.cpu_ids());
            kprintln!("[SMP] cpus online={}", cpus);
            cpus
        }
        Err(e) => {
            kprintln!("[SMP] no MADT ({:?}); cpus online=1", e);
            1
        }
    }
}

/// Print each CPU's tick counter and check that every AP's own timer is still
/// running: its count must grow by 2 within 2 s. CPU 0 only.
pub fn report_ticks() -> bool {
    kprintln!("[SMP] cpu=0 apic={} timer=pit ticks={}", apic_id_of(0), ticks(0));
    (1..online()).fold(true, |ok, index| {
        let before = ticks(index);
        let advancing = wait_ms(200, || ticks(index) >= before + 2);
        let (count, tr) = timer_and_tr(index);
        let after = ticks(index);
        let good = advancing && tr == gdt::AP_TASK_SELECTOR;
        kprintln!(
            "[SMP] cpu={} apic={} timer=lapic count={} tr={:#x} ticks={} advancing={} {}",
            index,
            apic_id_of(index),
            count,
            tr,
            after,
            advancing,
            if good { "ok" } else { "FAIL" }
        );
        ok && good
    })
}
