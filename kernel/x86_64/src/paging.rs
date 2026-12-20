// 4 KiB page mapping on top of the boot page tables. The boot code maps the
// first 1 GiB identity-mapped with 2 MiB pages; `map_4k` adds mappings
// anywhere else, allocating intermediate tables from the frame allocator.
use crate::{cpu, frames};
use core::ptr::{read_volatile, write_volatile};

const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
pub const NO_EXECUTE: u64 = 1 << 63;
const HUGE: u64 = 1 << 7;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Map virtual page `virt` to physical frame `phys` (both 4 KiB aligned).
/// Returns false if the mapping cannot be made (no frames, or the walk hits
/// a huge page). Fails rather than overwriting an existing mapping.
pub fn map_4k(virt: u64, phys: u64) -> bool {
    map_page(virt, phys, WRITABLE)
}

/// Like `map_4k`, with explicit leaf flags (`WRITABLE`, `NO_EXECUTE`).
#[link_section = ".text.hot.r_paging"]
pub fn map_page(virt: u64, phys: u64, flags: u64) -> bool {
    let idx = [
        ((virt >> 39) & 0x1FF) as usize,
        ((virt >> 30) & 0x1FF) as usize,
        ((virt >> 21) & 0x1FF) as usize,
        ((virt >> 12) & 0x1FF) as usize,
    ];
    let mut table = (cpu::read_cr3() & ADDR_MASK) as *mut u64;
    for &i in &idx[..3] {
        match next_table(table, i) {
            Some(t) => table = t,
            None => return false,
        }
    }
    // SAFETY: `table` is now a level-1 page table in identity-mapped memory.
    unsafe {
        let slot = table.add(idx[3]);
        if read_volatile(slot) & PRESENT != 0 {
            return false;
        }
        write_volatile(slot, (phys & ADDR_MASK) | PRESENT | flags);
    }
    cpu::invlpg(virt);
    true
}

/// Make `[phys, phys + len)` readable at the same virtual address. The boot
/// code already maps the first GiB; pages above it are mapped with `flags`.
/// A page that is already mapped keeps its mapping.
pub fn ensure_identity(phys: u64, len: u64, flags: u64) -> bool {
    let Some(end) = phys.checked_add(len) else {
        return false;
    };
    if end > 1 << 47 {
        return false;
    }
    let mut page = phys.max(1 << 30) & !0xFFF;
    while page < end {
        if !map_page(page, page, flags) && !is_mapped(page) {
            return false;
        }
        page += 4096;
    }
    true
}

fn is_mapped(virt: u64) -> bool {
    let mut table = (cpu::read_cr3() & ADDR_MASK) as *mut u64;
    for shift in [39, 30, 21, 12] {
        // SAFETY: page tables are identity-mapped.
        let e = unsafe { read_volatile(table.add(((virt >> shift) & 0x1FF) as usize)) };
        if e & PRESENT == 0 {
            return false;
        }
        if e & HUGE != 0 {
            return true;
        }
        table = (e & ADDR_MASK) as *mut u64;
    }
    true
}

/// Remove a 4 KiB mapping made by `map_page` and flush its TLB entry.
#[link_section = ".text.hot.r_paging"]
pub fn unmap_4k(virt: u64) -> bool {
    let mut table = (cpu::read_cr3() & ADDR_MASK) as *mut u64;
    for shift in [39, 30, 21] {
        // SAFETY: page tables are identity-mapped.
        let e = unsafe { read_volatile(table.add(((virt >> shift) & 0x1FF) as usize)) };
        if e & PRESENT == 0 || e & HUGE != 0 {
            return false;
        }
        table = (e & ADDR_MASK) as *mut u64;
    }
    // SAFETY: `table` is the level-1 table for `virt`.
    unsafe {
        let slot = table.add(((virt >> 12) & 0x1FF) as usize);
        if read_volatile(slot) & PRESENT == 0 {
            return false;
        }
        write_volatile(slot, 0);
    }
    cpu::invlpg(virt);
    true
}

/// Descend one level. Allocates a new table when the entry is absent.
#[inline]
fn next_table(table: *mut u64, i: usize) -> Option<*mut u64> {
    // SAFETY: `table` points at a page table in identity-mapped memory.
    let entry = unsafe { read_volatile(table.add(i)) };
    if entry & PRESENT != 0 {
        if entry & HUGE != 0 {
            return None;
        }
        return Some((entry & ADDR_MASK) as *mut u64);
    }
    new_table(table, i)
}

/// Allocate and zero a table and link it at `table[i]`. Kept out of line so
/// that the walk of existing tables stays small (docs/PERFORMANCE.md).
#[cold]
#[inline(never)]
fn new_table(table: *mut u64, i: usize) -> Option<*mut u64> {
    let frame = frames::alloc()?;
    // SAFETY: `frame` is a freshly allocated, identity-mapped 4 KiB frame,
    // and `table[i]` is an entry of a page table in identity-mapped memory.
    unsafe {
        for k in 0..512 {
            write_volatile((frame as *mut u64).add(k), 0);
        }
        write_volatile(table.add(i), frame | PRESENT | WRITABLE);
    }
    Some(frame as *mut u64)
}
