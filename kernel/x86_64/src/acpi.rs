// ACPI discovery: RSDP from the Multiboot2 tag, then RSDT/XSDT and the MADT.
// Validation and walking live in `kcore::acpi` (host-tested); this file only
// makes firmware memory readable and follows the pointers.
use crate::{mb2, paging};
use kcore::acpi;

pub const MAX_CPU_IDS: usize = 64;
/// Upper bound on a table the kernel agrees to map.
const TABLE_LIMIT: usize = 1 << 20;

#[derive(Clone, Copy, Debug)]
pub enum Error {
    NoRsdp,
    BadRsdp,
    BadRoot,
    Unmappable,
    NoMadt,
    BadMadt,
}

pub struct Info {
    pub lapic_base: u64,
    ids: [u8; MAX_CPU_IDS],
    count: usize,
}

impl Info {
    /// APIC ids of the enabled processors, in MADT order.
    pub fn cpu_ids(&self) -> &[u8] {
        &self.ids[..self.count]
    }
}

/// Firmware memory at physical `addr`, identity-mapped on demand.
fn phys(addr: u64, len: usize) -> Result<&'static [u8], Error> {
    if addr == 0 || !paging::ensure_identity(addr, len as u64, paging::NO_EXECUTE) {
        return Err(Error::Unmappable);
    }
    // SAFETY: the range is non-null and now identity-mapped; firmware tables
    // lie outside available RAM (or in ACPI-reclaim memory, which the frame
    // allocator never receives), so nothing writes them while they are read.
    Ok(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
}

/// A whole system description table whose length and checksum are good.
fn table(addr: u64) -> Result<&'static [u8], Error> {
    let header = phys(addr, acpi::SDT_HEADER)?;
    let len = acpi::read32(header, 4).ok_or(Error::BadRoot)? as usize;
    if !(acpi::SDT_HEADER..=TABLE_LIMIT).contains(&len) {
        return Err(Error::BadRoot);
    }
    let whole = phys(addr, len)?;
    acpi::check_sdt(whole).ok_or(Error::BadRoot)?;
    Ok(whole)
}

pub fn discover() -> Result<Info, Error> {
    let rsdp = mb2::rsdp().ok_or(Error::NoRsdp)?;
    if !acpi::rsdp_valid(rsdp) {
        return Err(Error::BadRsdp);
    }
    let xsdt = if rsdp[15] >= 2 { acpi::read64(rsdp, 24).unwrap_or(0) } else { 0 };
    let (root_addr, width, signature): (u64, usize, &[u8]) = if xsdt != 0 {
        (xsdt, 8, b"XSDT")
    } else {
        (u64::from(acpi::read32(rsdp, 16).ok_or(Error::BadRsdp)?), 4, b"RSDT")
    };
    let root = table(root_addr)?;
    if !root.starts_with(signature) {
        return Err(Error::BadRoot);
    }
    for i in 0..acpi::entry_count(root.len(), width) {
        let off = acpi::SDT_HEADER + i * width;
        let addr = if width == 8 {
            acpi::read64(root, off)
        } else {
            acpi::read32(root, off).map(u64::from)
        }
        .ok_or(Error::BadRoot)?;
        if phys(addr, 4)? == b"APIC" {
            return madt(table(addr).map_err(|_| Error::BadMadt)?);
        }
    }
    Err(Error::NoMadt)
}

fn madt(mem: &[u8]) -> Result<Info, Error> {
    let entries = acpi::walk_madt(mem).ok_or(Error::BadMadt)?;
    let base = acpi::read32(mem, 36).ok_or(Error::BadMadt)?;
    let mut info = Info { lapic_base: u64::from(base), ids: [0; MAX_CPU_IDS], count: 0 };
    for e in entries {
        // Type 5 overrides the 32-bit local APIC address.
        if e.kind == 5 && e.len >= 12 {
            info.lapic_base = acpi::read64(mem, e.off + 4).ok_or(Error::BadMadt)?;
        }
        if let Some(id) = acpi::lapic_id(mem, &e) {
            if info.count < MAX_CPU_IDS {
                info.ids[info.count] = id;
                info.count += 1;
            }
        }
    }
    Ok(info)
}
