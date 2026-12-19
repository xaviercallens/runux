//! ACPI table validation and MADT walking. Mirrors
//! `specs/lean4/RunuxSpec/Acpi.lean`. Every length in the input is untrusted:
//! nothing here reads outside the slice it is given.

pub const SDT_HEADER: usize = 36;
pub const MADT_FIRST_ENTRY: usize = 44;
pub const RSDP_V1: usize = 20;
pub const RSDP_V2: usize = 36;

/// `ChecksumOk`: the bytes sum to 0 modulo 256.
pub fn checksum_ok(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

/// `RsdpValid`.
pub fn rsdp_valid(mem: &[u8]) -> bool {
    mem.len() >= RSDP_V1
        && mem.starts_with(b"RSD PTR ")
        && checksum_ok(&mem[..RSDP_V1])
        && (mem[15] < 2 || (mem.len() >= RSDP_V2 && checksum_ok(&mem[..RSDP_V2])))
}

/// `read32`: little-endian, `None` if any byte is outside the buffer.
pub fn read32(mem: &[u8], off: usize) -> Option<u32> {
    let b = mem.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn read64(mem: &[u8], off: usize) -> Option<u64> {
    let low = read32(mem, off)?;
    let high = read32(mem, off.checked_add(4)?)?;
    Some(u64::from(high) << 32 | u64::from(low))
}

/// `checkSdt`: the declared length of an acceptable table.
pub fn check_sdt(mem: &[u8]) -> Option<usize> {
    let len = read32(mem, 4)? as usize;
    (len >= SDT_HEADER && len <= mem.len() && checksum_ok(&mem[..len])).then_some(len)
}

/// Number of pointers in an RSDT (`width` 4) or XSDT (`width` 8).
pub fn entry_count(len: usize, width: usize) -> usize {
    len.saturating_sub(SDT_HEADER).checked_div(width).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry {
    pub off: usize,
    pub kind: u8,
    pub len: usize,
}

/// One step of `walk`: the entry at `pos`, or `None` if it is malformed.
fn entry_at(mem: &[u8], stop: usize, pos: usize) -> Option<Entry> {
    if stop < pos.checked_add(2)? {
        return None;
    }
    let len = usize::from(*mem.get(pos + 1)?);
    if len < 2 || stop < pos.checked_add(len)? {
        return None;
    }
    Some(Entry { off: pos, kind: *mem.get(pos)?, len })
}

/// The entries of an accepted MADT.
#[derive(Clone)]
pub struct Entries<'a> {
    mem: &'a [u8],
    stop: usize,
    pos: usize,
}

impl Iterator for Entries<'_> {
    type Item = Entry;
    fn next(&mut self) -> Option<Entry> {
        if self.stop <= self.pos {
            return None;
        }
        let e = entry_at(self.mem, self.stop, self.pos)?;
        self.pos += e.len;
        Some(e)
    }
}

/// `walk` over `[pos, stop)`: `None` if any entry is malformed.
pub fn walk(mem: &[u8], stop: usize, pos: usize) -> Option<Entries<'_>> {
    let mut p = pos;
    while p < stop {
        p += entry_at(mem, stop, p)?.len;
    }
    Some(Entries { mem, stop, pos })
}

/// `walkMadt`: header and checksum first, then the entries.
pub fn walk_madt(mem: &[u8]) -> Option<Entries<'_>> {
    let len = check_sdt(mem)?;
    if len < MADT_FIRST_ENTRY {
        return None;
    }
    walk(mem, len, MADT_FIRST_ENTRY)
}

/// `lapicId`: APIC id of an enabled Processor Local APIC entry.
pub fn lapic_id(mem: &[u8], e: &Entry) -> Option<u8> {
    if e.kind != 0 || e.len != 8 || mem.get(e.off + 4)? % 2 != 1 {
        return None;
    }
    mem.get(e.off + 3).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(table: &mut [u8], sum_at: usize, len: usize) {
        table[sum_at] = 0;
        let sum = table[..len].iter().fold(0u8, |s, &b| s.wrapping_add(b));
        table[sum_at] = 0u8.wrapping_sub(sum);
    }

    fn rsdp(revision: u8) -> [u8; 36] {
        let mut t = [0u8; 36];
        t[..8].copy_from_slice(b"RSD PTR ");
        t[15] = revision;
        fix(&mut t, 8, 20);
        fix(&mut t, 32, 36);
        t
    }

    #[test]
    fn rsdp_checksums_and_single_byte_corruption() {
        assert!(rsdp_valid(&rsdp(0)[..20]));
        assert!(rsdp_valid(&rsdp(2)));
        assert!(!rsdp_valid(&rsdp(2)[..20]));
        for i in 0..36 {
            let mut bad = rsdp(2);
            bad[i] ^= 1;
            assert!(!rsdp_valid(&bad), "byte {i}");
        }
    }

    fn madt(entries: &[u8]) -> ([u8; 96], usize) {
        let mut t = [0u8; 96];
        let len = 44 + entries.len();
        t[..4].copy_from_slice(b"APIC");
        t[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        t[44..len].copy_from_slice(entries);
        fix(&mut t, 9, len);
        (t, len)
    }

    #[test]
    fn madt_finds_enabled_cpus_only() {
        let (t, _) = madt(&[0, 8, 0, 0, 1, 0, 0, 0, 0, 8, 1, 3, 1, 0, 0, 0, 0, 8, 2, 4, 0, 0, 0, 0]);
        let ids: [Option<u8>; 3] = {
            let mut it = walk_madt(&t).unwrap().map(|e| lapic_id(&t, &e));
            [it.next().unwrap(), it.next().unwrap(), it.next().unwrap()]
        };
        assert_eq!(ids, [Some(0), Some(3), None]);
    }

    #[test]
    fn malformed_entries_fail_the_walk() {
        for bad in [&[0u8, 0][..], &[0, 1], &[0, 9, 0, 0, 1, 0, 0, 0], &[0]] {
            let (t, _) = madt(bad);
            assert!(walk_madt(&t).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn sdt_length_is_bounded() {
        let (t, len) = madt(&[]);
        assert_eq!(check_sdt(&t), Some(len));
        assert_eq!(check_sdt(&t[..len - 1]), None);
        let mut short = t;
        short[4] = 35;
        fix(&mut short, 9, 35);
        assert_eq!(check_sdt(&short), None);
        assert_eq!(entry_count(44, 4), 2);
        assert_eq!(entry_count(44, 8), 1);
        assert_eq!(entry_count(20, 4), 0);
    }
}
