// Physical page-frame allocator: one bit per 4 KiB frame, built from the
// Multiboot2 memory map. Covers the first 1 GiB, which the boot code
// identity-maps. Frames below the kernel image (and below 1 MiB) stay reserved.
use crate::mb2;
use crate::sync::Global;

pub const PAGE: u64 = 4096;
const MAX_FRAMES: usize = 1 << 18; // 1 GiB of 4 KiB frames
const WORDS: usize = MAX_FRAMES / 64;
const LOW_RESERVED: u64 = 0x10_0000;

/// Bit set = frame in use. Starts fully used; `init` clears available frames.
static BITMAP: Global<[u64; WORDS]> = Global::new([u64::MAX; WORDS]);
static FREE_COUNT: Global<u64> = Global::new(0);

extern "C" {
    static __kernel_end: u8;
}

const fn align_up(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}

const fn align_down(v: u64, a: u64) -> u64 {
    v & !(a - 1)
}

fn kernel_end() -> u64 {
    // SAFETY: only the address of the linker-defined symbol is taken.
    unsafe { core::ptr::addr_of!(__kernel_end) as u64 }
}

/// Build the free map from the Multiboot2 memory map.
///
/// Reserved: everything below the kernel image and the Multiboot2 info block.
/// The info block is ordinary RAM as far as the memory map is concerned, so
/// without this reservation the allocator would hand its frames out and
/// overwrite the bootloader's tags (found by capability C18).
pub fn init() {
    let reserved_end = align_up(kernel_end(), PAGE).max(LOW_RESERVED);
    mb2::for_each_region(|base, len, kind| {
        if kind != mb2::AVAILABLE {
            return;
        }
        let start = align_up(base, PAGE);
        let end = align_down(base.saturating_add(len), PAGE);
        let mut addr = start;
        while addr < end {
            let idx = (addr / PAGE) as usize;
            if addr >= reserved_end && idx < MAX_FRAMES {
                clear_bit(idx);
                // SAFETY: single-core; no other reference to FREE_COUNT is live.
                unsafe { *FREE_COUNT.as_ptr() += 1 };
            }
            addr += PAGE;
        }
    });

    // Re-reserve the Multiboot2 info block (frames it touches stay in use).
    let info = mb2::info_addr();
    let info_end = info + u64::from(mb2::total_size());
    let mut addr = align_down(info, PAGE);
    while addr < info_end {
        let idx = (addr / PAGE) as usize;
        if idx < MAX_FRAMES && !bit_is_set(idx) {
            set_bit(idx);
            // SAFETY: single-core counter update.
            unsafe { *FREE_COUNT.as_ptr() -= 1 };
        }
        addr += PAGE;
    }
}

fn clear_bit(idx: usize) {
    // SAFETY: single-core; no other reference into BITMAP is live here.
    unsafe { (*BITMAP.as_ptr())[idx / 64] &= !(1u64 << (idx % 64)) };
}

fn set_bit(idx: usize) {
    // SAFETY: single-core; no other reference into BITMAP is live here.
    unsafe { (*BITMAP.as_ptr())[idx / 64] |= 1u64 << (idx % 64) };
}

fn bit_is_set(idx: usize) -> bool {
    // SAFETY: single-core read of a bitmap word.
    unsafe { (*BITMAP.as_ptr())[idx / 64] & (1u64 << (idx % 64)) != 0 }
}

/// Allocate the lowest free frame; returns its physical address.
pub fn alloc() -> Option<u64> {
    // SAFETY: single-core read of the bitmap.
    let words = unsafe { &*BITMAP.as_ptr() };
    for (wi, &word) in words.iter().enumerate() {
        if word != u64::MAX {
            let bit = (!word).trailing_zeros() as usize;
            let idx = wi * 64 + bit;
            set_bit(idx);
            // SAFETY: single-core counter update.
            unsafe { *FREE_COUNT.as_ptr() -= 1 };
            return Some(idx as u64 * PAGE);
        }
    }
    None
}

/// Return a frame to the free pool. Ignores addresses that are not in use.
pub fn free(addr: u64) {
    let idx = (addr / PAGE) as usize;
    if addr % PAGE != 0 || idx >= MAX_FRAMES || !bit_is_set(idx) {
        return;
    }
    clear_bit(idx);
    // SAFETY: single-core counter update.
    unsafe { *FREE_COUNT.as_ptr() += 1 };
}

pub fn free_count() -> u64 {
    // SAFETY: single-core read of a counter.
    unsafe { *FREE_COUNT.as_ptr() }
}

/// True if `addr` lies in a frame the allocator is allowed to hand out.
pub fn is_managed(addr: u64) -> bool {
    addr % PAGE == 0 && addr >= kernel_end() && (addr / PAGE) < MAX_FRAMES as u64
}
