// Physical page-frame allocator over the first 1 GiB (identity-mapped).
// The bit bookkeeping lives in `kcore::bitmap`, which is unit-tested on the host.
use crate::mb2;
use crate::sync::Global;
use kcore::bitmap::Bitmap;

pub const PAGE: u64 = 4096;
const MAX_FRAMES: u64 = 1 << 18;
const LOW_RESERVED: u64 = 0x10_0000;

static MAP: Global<Bitmap<4096>> = Global::new(Bitmap::new());

extern "C" {
    static __kernel_end: u8;
}

fn with_map<R>(f: impl FnOnce(&mut Bitmap<4096>) -> R) -> R {
    let flags = crate::cpu::irq_save();
    // SAFETY: single-core with interrupts off, so this is the only reference.
    let r = f(unsafe { &mut *MAP.as_ptr() });
    crate::cpu::irq_restore(flags);
    r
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

/// `n` physically contiguous frames; returns the first address.
pub fn alloc_contiguous(n: usize) -> Option<u64> {
    with_map(|m| m.alloc_contiguous(n)).map(|i| i as u64 * PAGE)
}

pub fn free(addr: u64) {
    if addr % PAGE == 0 {
        with_map(|m| m.release((addr / PAGE) as usize));
    }
}

pub fn is_managed(addr: u64) -> bool {
    addr % PAGE == 0 && addr >= kernel_end() && addr / PAGE < MAX_FRAMES
}
