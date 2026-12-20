// Per-process address spaces and the ELF64 loader.
//
// User space is [USER_BASE, USER_TOP), the second GiB, so it is exactly one
// PDPT entry. Each address space has its own PML4 and first PDPT that share the
// kernel's mappings, which have no USER bit and so are unreachable from ring 3.
use crate::{cpu, frames, sched};
use core::ptr::{read_volatile, write_volatile};
use kcore::cow::{self, COW};
use kcore::{elf, usermem};

pub const USER_BASE: u64 = 0x4000_0000;
pub const USER_TOP: u64 = 0x8000_0000;
const STACK_PAGES: u64 = 4;
pub const STACK_BOTTOM: u64 = USER_TOP - STACK_PAGES * PAGE;
/// Images must end below the stack and its unmapped guard page.
const IMAGE_TOP: u64 = STACK_BOTTOM - PAGE;
const PAGE: u64 = frames::PAGE;
const USER_SLOT: usize = 1; // PDPT index of USER_BASE

/// Lowest address of a Linux program: where `ld` puts a static executable. The
/// kernel image lies below it (linker.ld asserts that).
pub const LINUX_BASE: u64 = 0x40_0000;
const LINUX_STACK_PAGES: u64 = 32;
const LINUX_STACK_BOTTOM: u64 = USER_TOP - LINUX_STACK_PAGES * PAGE;
/// Page-directory entries of the first GiB that stay kernel-only.
const KERNEL_PDES: usize = (LINUX_BASE >> 21) as usize;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const NO_EXECUTE: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const TABLE: u64 = PRESENT | WRITABLE | USER;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LoadError {
    Elf(elf::ElfError),
    OutOfMemory,
}

/// Read entry `i` of the page table (or byte frame) at `table`.
fn entry(table: u64, i: usize) -> u64 {
    // SAFETY: callers pass a page-table frame, which is identity-mapped, and
    // i < 512.
    unsafe { read_volatile((table as *const u64).add(i)) }
}

fn set_entry(table: u64, i: usize, value: u64) {
    // SAFETY: as for `entry`; the table belongs to the address space being
    // built or torn down.
    unsafe { write_volatile((table as *mut u64).add(i), value) };
    cpu::user_tables_changed();
}

fn zeroed_frame() -> Option<u64> {
    let frame = frames::alloc()?;
    // SAFETY: a freshly allocated frame is identity-mapped and unshared.
    unsafe { core::ptr::write_bytes(frame as *mut u8, 0, PAGE as usize) };
    Some(frame)
}

/// An owned address space. `destroy` must be called to free it.
#[derive(Clone, Copy)]
pub struct AddressSpace {
    pml4: u64,
    pdpt: u64,
    /// User space is [LINUX_BASE, USER_TOP) instead of [USER_BASE, USER_TOP).
    /// Such a space shadows most of the identity map, so the kernel runs on its
    /// own tables while it serves one.
    linux: bool,
}

impl AddressSpace {
    fn base(&self) -> u64 {
        if self.linux {
            LINUX_BASE
        } else {
            USER_BASE
        }
    }

    /// The PDPT slots user space occupies.
    fn slots(&self) -> core::ops::RangeInclusive<usize> {
        usize::from(!self.linux)..=USER_SLOT
    }

    /// The first user entry of the page directory in `slot`.
    fn first_pde(slot: usize) -> usize {
        if slot == 0 {
            KERNEL_PDES
        } else {
            0
        }
    }

    fn new(linux: bool) -> Option<Self> {
        let pml4 = zeroed_frame()?;
        let Some(pdpt) = zeroed_frame() else {
            frames::free(pml4);
            return None;
        };
        let kernel_pml4 = sched::kernel_cr3() & ADDR_MASK;
        let kernel_pdpt = entry(kernel_pml4, 0) & ADDR_MASK;
        for i in 0..512 {
            set_entry(pml4, i, entry(kernel_pml4, i));
            if i != USER_SLOT {
                set_entry(pdpt, i, entry(kernel_pdpt, i));
            }
        }
        set_entry(pml4, 0, pdpt | TABLE);
        if linux {
            let Some(pd) = zeroed_frame() else {
                frames::free(pdpt);
                frames::free(pml4);
                return None;
            };
            // The kernel image stays mapped, supervisor-only, for trap entry.
            let kernel_pd = entry(kernel_pdpt, 0) & ADDR_MASK;
            for i in 0..KERNEL_PDES {
                set_entry(pd, i, entry(kernel_pd, i));
            }
            set_entry(pdpt, 0, pd | TABLE);
        }
        Some(Self { pml4, pdpt, linux })
    }

    pub fn cr3(&self) -> u64 {
        self.pml4
    }

    /// Call `f` for every present user page as (vaddr, table, index); stops
    /// and returns false as soon as `f` does.
    fn for_each_page(&self, mut f: impl FnMut(u64, u64, usize) -> bool) -> bool {
        for slot in self.slots() {
            let pd_entry = entry(self.pdpt, slot);
            if pd_entry & PRESENT == 0 {
                continue;
            }
            let pd = pd_entry & ADDR_MASK;
            for i in Self::first_pde(slot)..512 {
                if entry(pd, i) & PRESENT == 0 {
                    continue;
                }
                let pt = entry(pd, i) & ADDR_MASK;
                for k in 0..512 {
                    let vaddr = ((slot as u64) << 30) + ((i as u64) << 21) + ((k as u64) << 12);
                    if entry(pt, k) & PRESENT != 0 && !f(vaddr, pt, k) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// A copy-on-write duplicate. On failure nothing stays allocated and this
    /// space is unchanged.
    pub fn fork(&self) -> Option<AddressSpace> {
        let child = AddressSpace::new(self.linux)?;
        let built = self.for_each_page(|vaddr, table, i| {
            let e = entry(table, i);
            let Some((child_table, k)) = child.leaf(vaddr, true) else {
                return false;
            };
            if !frames::share(e & ADDR_MASK) {
                return false;
            }
            set_entry(child_table, k, cow::share(e));
            true
        });
        if !built {
            child.destroy();
            return None;
        }
        // Only now that the child is complete, take write access away here too.
        self.for_each_page(|_, table, i| {
            set_entry(table, i, cow::share(entry(table, i)));
            true
        });
        if cpu::read_cr3() == self.pml4 {
            // SAFETY: reloading the current root only flushes the TLB.
            unsafe { cpu::write_cr3(self.pml4) };
        }
        Some(child)
    }

    /// The entry mapping `vaddr`, as (table, index, entry), if present.
    fn lookup(&self, vaddr: u64) -> Option<(u64, usize, u64)> {
        let (table, i) = self.leaf(vaddr, false)?;
        let e = entry(table, i);
        (e & PRESENT != 0).then_some((table, i, e))
    }

    /// Resolve a write to a copy-on-write page: the last owner gets write access
    /// back, any other gets a private copy. Returns Some(true) if a copy was
    /// made, None if the page is not copy-on-write or memory ran out.
    pub fn break_cow(&self, vaddr: u64) -> Option<bool> {
        let (table, i, e) = self.lookup(vaddr)?;
        if e & (USER | COW) != USER | COW {
            return None;
        }
        let old = e & ADDR_MASK;
        let copied = frames::refs(old) > 1;
        let frame = if copied {
            let new = frames::alloc()?;
            // SAFETY: both are whole, distinct, identity-mapped frames; `new`
            // is unshared and `old` is not writable by anyone while shared.
            unsafe { core::ptr::copy_nonoverlapping(old as *const u8, new as *mut u8, PAGE as usize) };
            frames::free(old); // drops this space's reference only
            new
        } else {
            old
        };
        set_entry(table, i, cow::resolved(e, ADDR_MASK, frame));
        if cpu::read_cr3() == self.pml4 {
            cpu::invlpg(vaddr);
        }
        Some(copied)
    }

    /// The frame behind `vaddr` and whether ring 3 may write it now.
    pub fn frame_of(&self, vaddr: u64) -> Option<(u64, bool)> {
        self.lookup(vaddr).map(|(_, _, e)| (e & ADDR_MASK, e & WRITABLE != 0))
    }

    fn is_cow(&self, page: u64) -> bool {
        self.lookup(page).is_some_and(|(_, _, e)| e & (USER | COW) == USER | COW)
    }

    /// The level-1 table and index for `vaddr`, allocating tables if asked.
    fn leaf(&self, vaddr: u64, create: bool) -> Option<(u64, usize)> {
        if !(self.base()..USER_TOP).contains(&vaddr) {
            return None;
        }
        let mut table = self.pdpt;
        for shift in [30, 21] {
            let i = ((vaddr >> shift) & 0x1FF) as usize;
            let mut e = entry(table, i);
            if e & PRESENT == 0 {
                if !create {
                    return None;
                }
                e = zeroed_frame()? | TABLE;
                set_entry(table, i, e);
            }
            table = e & ADDR_MASK;
        }
        Some((table, ((vaddr >> 12) & 0x1FF) as usize))
    }

    /// Map a new zeroed user page at `vaddr` and return its frame.
    fn map_new(&self, vaddr: u64, writable: bool, exec: bool) -> Option<u64> {
        self.map_page(vaddr, USER, writable, exec)
    }

    /// As `map_new`; with `user` zero the page is reserved but inaccessible.
    fn map_page(&self, vaddr: u64, user: u64, writable: bool, exec: bool) -> Option<u64> {
        let (table, i) = self.leaf(vaddr, true)?;
        if entry(table, i) & PRESENT != 0 {
            return None;
        }
        let frame = zeroed_frame()?;
        let mut flags = PRESENT | user;
        if writable {
            flags |= WRITABLE;
        }
        if !exec {
            flags |= NO_EXECUTE;
        }
        set_entry(table, i, frame | flags);
        Some(frame)
    }

    /// Map `pages` zeroed pages at the lowest unmapped run in `[lo, hi)`. An
    /// inaccessible mapping has neither flag set and `access` false. Returns
    /// None, with nothing mapped, when space or memory runs out.
    pub fn map_region(&self, lo: u64, hi: u64, pages: u64, access: bool, writable: bool, exec: bool) -> Option<u64> {
        let mut start = lo;
        let mut at = lo;
        while at < start + pages * PAGE {
            if start + pages * PAGE > hi {
                return None;
            }
            if self.lookup(at).is_some() {
                start = at + PAGE;
            }
            at += PAGE;
        }
        for k in 0..pages {
            let user = if access { USER } else { 0 };
            if self.map_page(start + k * PAGE, user, writable, exec).is_none() {
                self.unmap(start, k);
                return None;
            }
        }
        Some(start)
    }

    /// Unmap whatever is mapped in `pages` pages from `start`. Page tables are
    /// kept until `destroy`. The space must not be loaded in CR3, or the caller
    /// must reload it.
    pub fn unmap(&self, start: u64, pages: u64) {
        for k in 0..pages {
            if let Some((table, i, e)) = self.lookup(start + k * PAGE) {
                set_entry(table, i, 0);
                frames::free(e & ADDR_MASK);
            }
        }
    }

    /// Fill `len` bytes of freshly mapped, writable, unshared user pages from
    /// the page-aligned `start`, one frame at a time, without a kernel buffer.
    /// Stops and returns false if a page is inaccessible or `fill` fails.
    pub fn fill_pages(&self, start: u64, len: u64, mut fill: impl FnMut(&mut [u8]) -> bool) -> bool {
        if start % PAGE != 0 || !self.accessible(start, len, true) {
            return false;
        }
        let mut done = 0;
        while done < len {
            let Some(phys) = self.translate(start + done, true) else {
                return false;
            };
            let chunk = (len - done).min(PAGE);
            // SAFETY: the frame is identity-mapped, owned by this space and not
            // shared (fresh mapping), and `chunk` does not exceed one frame. No
            // other reference to it exists while `fill` runs.
            if !fill(unsafe { core::slice::from_raw_parts_mut(phys as *mut u8, chunk as usize) }) {
                return false;
            }
            done += chunk;
        }
        true
    }

    /// `mprotect`: take permissions away, or restate them. Write access is never
    /// added to a page that lacks it (it may be shared); false for that and for
    /// an unmapped page, with nothing changed.
    pub fn restrict(&self, start: u64, pages: u64, access: bool, writable: bool, exec: bool) -> bool {
        let allowed = (0..pages).all(|k| {
            self.lookup(start + k * PAGE)
                .is_some_and(|(_, _, e)| !writable || e & (WRITABLE | COW) != 0)
        });
        if !allowed {
            return false;
        }
        for k in 0..pages {
            if let Some((table, i, e)) = self.lookup(start + k * PAGE) {
                let mut new = e & (ADDR_MASK | PRESENT);
                if access {
                    new |= USER;
                }
                // A copy-on-write page stays read-only until its fault.
                if writable {
                    new |= e & (WRITABLE | COW);
                }
                if !exec {
                    new |= NO_EXECUTE;
                }
                set_entry(table, i, new);
            }
        }
        true
    }

    /// Change the permissions of a mapped, unshared page.
    pub fn protect(&self, vaddr: u64, access: bool, writable: bool, exec: bool) {
        if let Some((table, i, e)) = self.lookup(vaddr) {
            let mut new = e & ADDR_MASK | PRESENT;
            if access {
                new |= USER;
            }
            if writable {
                new |= WRITABLE;
            }
            if !exec {
                new |= NO_EXECUTE;
            }
            set_entry(table, i, new);
        }
    }

    /// Whether `[ptr, ptr + len)` lies in this space and may be accessed.
    pub fn check(&self, ptr: u64, len: u64, write: bool) -> bool {
        self.accessible(ptr, len, write)
    }

    /// The physical address a ring-3 access to `vaddr` would reach.
    fn translate(&self, vaddr: u64, write: bool) -> Option<u64> {
        let (table, i) = self.leaf(vaddr, false)?;
        let e = entry(table, i);
        let need = PRESENT | USER | if write { WRITABLE } else { 0 };
        (e & need == need).then_some((e & ADDR_MASK) + vaddr % PAGE)
    }

    /// Whether the whole of `[ptr, ptr + len)` may be accessed from ring 3.
    fn accessible(&self, ptr: u64, len: u64, write: bool) -> bool {
        usermem::range_ok(self.base(), USER_TOP, ptr, len)
            && usermem::pages_ok(ptr, len, |page| {
                self.translate(page, write).is_some() || (write && self.is_cow(page))
            })
    }

    /// Check all of a user buffer, then copy its first `out.len()` bytes (or
    /// fewer). Returns the number copied, or None if any page is inaccessible.
    pub fn copy_from_user(&self, ptr: u64, len: u64, out: &mut [u8]) -> Option<usize> {
        if !self.accessible(ptr, len, false) {
            return None;
        }
        let n = out.len().min(len as usize);
        let mut done = 0;
        while done < n {
            let at = ptr + done as u64;
            let phys = self.translate(at, false)?;
            let chunk = (n - done).min((PAGE - at % PAGE) as usize);
            // SAFETY: `chunk` bytes from `phys` stay inside one frame owned by
            // this address space, which is identity-mapped; `out` is a kernel
            // buffer and cannot overlap it.
            unsafe { core::ptr::copy_nonoverlapping(phys as *const u8, out[done..].as_mut_ptr(), chunk) };
            done += chunk;
        }
        Some(n)
    }

    /// Copy `data` to user memory, only if every page of it is writable.
    pub fn copy_to_user(&self, ptr: u64, data: &[u8]) -> bool {
        if !self.accessible(ptr, data.len() as u64, true) {
            return false;
        }
        // The kernel writes through the identity map, so copy-on-write has to be
        // resolved here rather than by a fault.
        if !usermem::pages_ok(ptr, data.len() as u64, |page| {
            !self.is_cow(page) || self.break_cow(page).is_some()
        }) {
            return false;
        }
        let mut done = 0;
        while done < data.len() {
            let at = ptr + done as u64;
            let Some(phys) = self.translate(at, true) else {
                return false;
            };
            let chunk = (data.len() - done).min((PAGE - at % PAGE) as usize);
            // SAFETY: `chunk` bytes stay inside one writable user page of this
            // address space, reached through the identity map; `data` is a
            // kernel buffer and cannot overlap it.
            unsafe { core::ptr::copy_nonoverlapping(data[done..].as_ptr(), phys as *mut u8, chunk) };
            done += chunk;
        }
        true
    }

    /// Free every user page, the user page tables and the roots. The space must
    /// not be loaded in CR3.
    pub fn destroy(self) {
        debug_assert!(cpu::read_cr3() != self.pml4);
        for slot in self.slots() {
            let pd_entry = entry(self.pdpt, slot);
            if pd_entry & PRESENT == 0 {
                continue;
            }
            let pd = pd_entry & ADDR_MASK;
            for i in Self::first_pde(slot)..512 {
                if entry(pd, i) & PRESENT == 0 {
                    continue;
                }
                let pt = entry(pd, i) & ADDR_MASK;
                for k in 0..512 {
                    if entry(pt, k) & PRESENT != 0 {
                        frames::free(entry(pt, k) & ADDR_MASK);
                    }
                }
                frames::free(pt);
            }
            frames::free(pd);
        }
        frames::free(self.pdpt);
        frames::free(self.pml4);
    }

    fn populate(&self, data: &[u8], image: &elf::Image, stack_bottom: u64) -> Option<()> {
        for s in image.segments() {
            for page in s.first_page()..s.end_page() {
                let start = page * PAGE;
                let frame = self.map_new(start, s.writable, s.exec)?;
                // The part of this page backed by the file; the rest stays zero.
                let from = start.max(s.vaddr);
                let to = (start + PAGE).min(s.vaddr + s.filesz);
                if from < to {
                    let src = &data[(s.offset + (from - s.vaddr)) as usize..][..(to - from) as usize];
                    // SAFETY: the destination lies inside the new frame
                    // (from >= start and to <= start + PAGE).
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            src.as_ptr(),
                            (frame + (from - start)) as *mut u8,
                            src.len(),
                        );
                    }
                }
            }
        }
        for page in (stack_bottom..USER_TOP).step_by(PAGE as usize) {
            self.map_new(page, true, false)?;
        }
        Some(())
    }
}

/// Validate an ELF64 image and map it into a new address space. Returns the
/// space and the entry point. Nothing stays allocated on failure.
pub fn load(data: &[u8]) -> Result<(AddressSpace, u64), LoadError> {
    let image = elf::parse(data, USER_BASE, IMAGE_TOP).map_err(LoadError::Elf)?;
    let space = AddressSpace::new(false).ok_or(LoadError::OutOfMemory)?;
    if space.populate(data, &image, STACK_BOTTOM).is_none() {
        space.destroy();
        return Err(LoadError::OutOfMemory);
    }
    Ok((space, image.entry))
}

/// Load a static Linux x86_64 executable with its initial stack. Returns the
/// space, the entry point and the stack pointer.
/// The auxiliary-vector facts about an image `elf::parse` has accepted. The
/// program headers are found through the loadable segment that holds them.
fn aux_info(data: &[u8]) -> kcore::linux::AuxInfo {
    let word = |at: usize| {
        data.get(at..at + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes)
    };
    let half = |at: usize| {
        data.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, u16::from_le_bytes)
    };
    let (phoff, phnum) = (word(32), u64::from(half(56)));
    let mut phdr = 0;
    for i in 0..phnum {
        let at = phoff.saturating_add(i * 56) as usize;
        let (kind, offset, vaddr, size) = (half(at), word(at + 8), word(at + 16), word(at + 32));
        if kind == 1 && offset <= phoff && phoff - offset < size {
            phdr = vaddr + (phoff - offset);
        }
    }
    // Not cryptographic: there is no entropy source yet.
    let mut random = [0; 16];
    random[..8].copy_from_slice(&cpu::rdtsc().wrapping_mul(0x9E37_79B9_7F4A_7C15).to_le_bytes());
    random[8..].copy_from_slice(&cpu::rdtsc().wrapping_mul(0xBF58_476D_1CE4_E5B9).to_le_bytes());
    kcore::linux::AuxInfo { phdr, phnum, random }
}

pub fn load_linux(data: &[u8], args: &[&[u8]], envs: &[&[u8]]) -> Result<(AddressSpace, u64, u64), LoadError> {
    let image = elf::parse(data, LINUX_BASE, LINUX_STACK_BOTTOM - PAGE).map_err(LoadError::Elf)?;
    let space = AddressSpace::new(true).ok_or(LoadError::OutOfMemory)?;
    let mut top = [0u8; 2048];
    let aux = aux_info(data);
    let stack = space
        .populate(data, &image, LINUX_STACK_BOTTOM)
        .and_then(|()| kcore::linux::build_stack(args, envs, aux, USER_TOP, &mut top))
        .filter(|&(sp, used)| space.copy_to_user(sp, &top[top.len() - used..]));
    match stack {
        Some((sp, _)) => Ok((space, image.entry, sp)),
        None => {
            space.destroy();
            Err(LoadError::OutOfMemory)
        }
    }
}
