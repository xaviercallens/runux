// Physical page-frame allocator over the first 1 GiB (identity-mapped).
// The bit bookkeeping lives in `kcore::bitmap`, which is unit-tested on the host.
use crate::mb2;
use crate::sync::{Global, TicketLock};
use kcore::bitmap::Bitmap;
use kcore::cow::Shares;

pub const PAGE: u64 = 4096;
const MAX_FRAMES: u64 = 1 << 18;
const LOW_RESERVED: u64 = 0x10_0000;

static MAP: Global<Bitmap<4096>> = Global::new(Bitmap::new());
/// Extra owners of frames shared copy-on-write.
static SHARES: Global<Shares<{ MAX_FRAMES as usize }>> = Global::new(Shares::new());
/// Guards `MAP` and `SHARES` together, against interrupts and other CPUs.
/// A ticket lock, so that a CPU allocating in a loop cannot starve another.
static LOCK: TicketLock = TicketLock::new();

type State<'a> = (&'a mut Bitmap<4096>, &'a mut Shares<{ MAX_FRAMES as usize }>);

fn with_state<R>(f: impl FnOnce(State) -> R) -> R {
    // SAFETY: `LOCK` is held, and only this function creates references to
    // the two statics, so they are unique for the duration of `f`.
    LOCK.with(|| f(unsafe { (&mut *MAP.as_ptr(), &mut *SHARES.as_ptr()) }))
}

/// Add an owner to an allocated frame; `free` then drops one owner at a time.
pub fn share(addr: u64) -> bool {
    let i = (addr / PAGE) as usize;
    with_state(|(m, s)| m.is_used(i) && s.share(i))
}

/// Number of owners: 0 for a free frame.
pub fn refs(addr: u64) -> usize {
    let i = (addr / PAGE) as usize;
    with_state(|(m, s)| if m.is_used(i) { 1 + s.extra(i) } else { 0 })
}

extern "C" {
    static __kernel_end: u8;
}

fn with_map<R>(f: impl FnOnce(&mut Bitmap<4096>) -> R) -> R {
    with_state(|(m, _)| f(m))
}

fn kernel_end() -> u64 {
    // SAFETY: only the address of the linker symbol is taken.
    unsafe { core::ptr::addr_of!(__kernel_end) as u64 }
}

/// Free every available frame above the kernel image, then re-reserve the
/// Multiboot2 info block so the bootloader's tags are not overwritten.
pub fn init() {
    let reserved_end = (kernel_end() + PAGE - 1).max(LOW_RESERVED) & !(PAGE - 1);
    mb2::for_each_region(|base, len, kind| {
        if kind != mb2::AVAILABLE {
            return;
        }
        let mut addr = (base + PAGE - 1) & !(PAGE - 1);
        let end = base.saturating_add(len) & !(PAGE - 1);
        while addr < end {
            if addr >= reserved_end && addr / PAGE < MAX_FRAMES {
                with_map(|m| m.release((addr / PAGE) as usize));
            }
            addr += PAGE;
        }
    });
    if let Some(module) = mb2::module() {
        let start = module.as_ptr() as u64;
        let mut addr = start & !(PAGE - 1);
        while addr < start + module.len() as u64 && addr / PAGE < MAX_FRAMES {
            with_map(|m| m.reserve((addr / PAGE) as usize));
            addr += PAGE;
        }
    }
    let info = mb2::info_addr();
    let mut addr = info & !(PAGE - 1);
    while addr < info + u64::from(mb2::total_size()) {
        with_map(|m| m.reserve((addr / PAGE) as usize));
        addr += PAGE;
    }
}

pub fn alloc() -> Option<u64> {
    with_map(|m| m.alloc()).map(|i| i as u64 * PAGE)
}

/// The first free frame at or shortly below `addr`, or above it.
pub fn alloc_from(addr: u64) -> Option<u64> {
    with_map(|m| m.alloc_from((addr / PAGE) as usize)).map(|i| i as u64 * PAGE)
}

/// `n` physically contiguous frames; returns the first address.
pub fn alloc_contiguous(n: usize) -> Option<u64> {
    with_map(|m| m.alloc_contiguous(n)).map(|i| i as u64 * PAGE)
}

pub fn free_count() -> usize {
    with_map(|m| m.free_count())
}

/// (free count kept by the allocator, free frames counted in the map). They
/// differ only if the map was changed without the lock.
pub fn audit() -> (usize, usize) {
    with_map(|m| (m.free_count(), m.scan_free()))
}

/// Frame allocations that had to wait for another holder (other CPUs).
pub fn contended() -> u64 {
    LOCK.contended()
}

pub fn free(addr: u64) {
    let i = (addr / PAGE) as usize;
    if addr % PAGE == 0 {
        with_state(|(m, s)| {
            if s.release(i) {
                m.release(i);
            }
        });
    }
}

pub fn is_managed(addr: u64) -> bool {
    addr % PAGE == 0 && addr >= kernel_end() && addr / PAGE < MAX_FRAMES
}
