//! Read-only check of a GUID partition table: its CRC32s tell whether sectors
//! arrived intact, without writing anything to the disk.

/// CRC-32 (IEEE), continued from `crc`; start with 0.
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// First sector of the partition entries.
    pub entries_lba: u64,
    /// Size of the entry array.
    pub entries_bytes: usize,
    pub entries_crc: u32,
}

fn le32(s: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([s[at], s[at + 1], s[at + 2], s[at + 3]])
}

fn le64(s: &[u8], at: usize) -> u64 {
    u64::from(le32(s, at + 4)) << 32 | u64::from(le32(s, at))
}

/// The primary header in sector 1, if its signature, place and CRC are right
/// and the entry array is of a plausible size.
pub fn header(sector: &[u8; 512]) -> Option<Header> {
    let size = le32(sector, 12) as usize;
    if sector[..8] != *b"EFI PART" || !(92..=512).contains(&size) || le64(sector, 24) != 1 {
        return None;
    }
    let crc = crc32(crc32(crc32(0, &sector[..16]), &[0; 4]), &sector[20..size]);
    let (count, each) = (le32(sector, 80) as usize, le32(sector, 84) as usize);
    let entries_bytes = count.checked_mul(each)?;
    (crc == le32(sector, 16) && each >= 128 && (1..=32 * 1024).contains(&entries_bytes)).then(|| Header {
        entries_lba: le64(sector, 72),
        entries_bytes,
        entries_crc: le32(sector, 88),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> [u8; 512] {
        let mut s = [0u8; 512];
        s[..8].copy_from_slice(b"EFI PART");
        s[12] = 92;
        s[24] = 1;
        s[72] = 2;
        s[80] = 128;
        s[84] = 128;
        s[88..92].copy_from_slice(&7u32.to_le_bytes());
        let crc = crc32(0, &s[..92]);
        s[16..20].copy_from_slice(&crc.to_le_bytes());
        s
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);
    }

    #[test]
    fn only_an_intact_header_is_accepted() {
        let good = Header { entries_lba: 2, entries_bytes: 16384, entries_crc: 7 };
        assert_eq!(header(&sample()), Some(good));
        for at in [0, 12, 16, 24, 72, 80, 91] {
            let mut bad = sample();
            bad[at] ^= 1;
            assert_eq!(header(&bad), None, "byte {at}");
        }
        assert_eq!(header(&[0; 512]), None);
    }
}
