// Multiboot2 information block: handoff values and tag parsing.
use core::ptr::{addr_of, read_volatile};

pub const BOOTLOADER_MAGIC: u32 = 0x36D7_6289;
const TAG_END: u32 = 0;
const TAG_CMDLINE: u32 = 1;
const TAG_BOOTLOADER_NAME: u32 = 2;
const TAG_MODULE: u32 = 3;
const TAG_MEMORY_MAP: u32 = 6;
const TAG_ACPI_OLD: u32 = 14;
const TAG_ACPI_NEW: u32 = 15;
const MEMORY_AVAILABLE: u32 = 1;

extern "C" {
    static mb2_magic: u32;
    static mb2_info_ptr: u32;
}

/// Magic value the bootloader left in EAX (saved by the boot code).
pub fn magic() -> u32 {
    // SAFETY: written once by the boot code before any Rust runs.
    unsafe { read_volatile(addr_of!(mb2_magic)) }
}

/// Physical address of the Multiboot2 information block.
pub fn info_addr() -> u64 {
    // SAFETY: written once by the boot code before any Rust runs.
    u64::from(unsafe { read_volatile(addr_of!(mb2_info_ptr)) })
}

fn read_u32(addr: usize) -> u32 {
    // SAFETY: callers only pass addresses inside the Multiboot2 info block,
    // which the bootloader placed in identity-mapped low memory.
    unsafe { read_volatile(addr as *const u32) }
}

fn read_u64(addr: usize) -> u64 {
    // SAFETY: as for read_u32.
    unsafe { read_volatile(addr as *const u64) }
}

pub fn total_size() -> u32 {
    read_u32(info_addr() as usize)
}

const fn align8(v: usize) -> usize {
    (v + 7) & !7
}

/// Walk all tags, calling `f(tag_type, tag_address)`.
fn for_each_tag(mut f: impl FnMut(u32, usize)) {
    let info = info_addr() as usize;
    let end = info + total_size() as usize;
    let mut p = info + 8;
    while p + 8 <= end {
        let ty = read_u32(p);
        let size = read_u32(p + 4) as usize;
        if ty == TAG_END || size < 8 {
            break;
        }
        f(ty, p);
        p = align8(p + size);
    }
}

/// Call `f(base, length, kind)` for every memory-map entry.
/// `kind` 1 means available RAM.
pub fn for_each_region(mut f: impl FnMut(u64, u64, u32)) {
    for_each_tag(|ty, p| {
        if ty != TAG_MEMORY_MAP {
            return;
        }
        let size = read_u32(p + 4) as usize;
        let entry_size = read_u32(p + 8) as usize;
        if entry_size < 24 {
            return;
        }
        let mut e = p + 16;
        while e + entry_size <= p + size {
            let base = read_u64(e);
            let len = read_u64(e + 8);
            let kind = read_u32(e + 16);
            f(base, len, kind);
            e += entry_size;
        }
    });
}

/// Name of the bootloader (Multiboot2 tag 2), if present.
pub fn bootloader_name() -> Option<&'static str> {
    tag_string(TAG_BOOTLOADER_NAME)
}

/// The kernel command line (Multiboot2 tag 1), if present.
pub fn command_line() -> Option<&'static str> {
    tag_string(TAG_CMDLINE)
}

/// The first boot module (Multiboot2 tag 3): a file the bootloader put in
/// memory for us. `frames::init` keeps its frames.
pub fn module() -> Option<&'static [u8]> {
    let mut found = None;
    for_each_tag(|ty, p| {
        if ty != TAG_MODULE || found.is_some() || read_u32(p + 4) < 16 {
            return;
        }
        let (start, end) = (read_u32(p + 8) as usize, read_u32(p + 12) as usize);
        if let Some(len) = end.checked_sub(start).filter(|_| start != 0) {
            // SAFETY: the bootloader loaded the module into low memory, which
            // is identity-mapped, and the frame allocator never hands it out.
            found = Some(unsafe { core::slice::from_raw_parts(start as *const u8, len) });
        }
    });
    found
}

/// The string payload of the first tag of type `wanted`.
fn tag_string(wanted: u32) -> Option<&'static str> {
    let mut name = None;
    for_each_tag(|ty, p| {
        if ty != wanted || name.is_some() {
            return;
        }
        let size = read_u32(p + 4) as usize;
        let start = p + 8;
        let max = size.saturating_sub(8);
        let mut len = 0;
        // SAFETY: the tag contains a NUL-terminated string of `max` bytes
        // inside the info block, which stays mapped for the kernel's lifetime.
        unsafe {
            while len < max && read_volatile((start + len) as *const u8) != 0 {
                len += 1;
            }
            name = core::str::from_utf8(core::slice::from_raw_parts(start as *const u8, len)).ok();
        }
    });
    name
}

/// The bootloader's copy of the ACPI RSDP: the ACPI 2.0 tag if present,
/// otherwise the 1.0 one.
pub fn rsdp() -> Option<&'static [u8]> {
    let (mut old, mut new) = (None, None);
    let end = info_addr() as usize + total_size() as usize;
    for_each_tag(|ty, p| {
        if ty != TAG_ACPI_OLD && ty != TAG_ACPI_NEW {
            return;
        }
        let size = read_u32(p + 4) as usize;
        if p + size > end {
            return;
        }
        // SAFETY: the `size - 8` payload bytes (`size >= 8` is checked by the
        // tag walk) lie inside the info block, which stays mapped and which
        // the frame allocator reserves.
        let bytes = unsafe { core::slice::from_raw_parts((p + 8) as *const u8, size - 8) };
        if ty == TAG_ACPI_NEW {
            new = Some(bytes);
        } else {
            old = Some(bytes);
        }
    });
    new.or(old)
}

pub const AVAILABLE: u32 = MEMORY_AVAILABLE;
