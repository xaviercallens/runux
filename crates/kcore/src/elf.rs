//! ELF64 parsing and validation. Mirrors `specs/lean4/RunuxSpec/ElfLoader.lean`:
//! an image is returned only if it satisfies `Valid`. It additionally limits
//! the number of `PT_LOAD` segments and requires a static x86-64 executable.

pub const MAX_SEGMENTS: usize = 8;
const PAGE: u64 = 4096;
const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;
const PF_W: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Segment {
    pub vaddr: u64,
    pub memsz: u64,
    pub offset: u64,
    pub filesz: u64,
    pub writable: bool,
    pub exec: bool,
}

impl Segment {
    pub fn first_page(&self) -> u64 {
        self.vaddr / PAGE
    }
    /// One past the last page. Only meaningful for a validated segment.
    pub fn end_page(&self) -> u64 {
        (self.vaddr + self.memsz - 1) / PAGE + 1
    }
}

#[derive(Debug)]
pub struct Image {
    pub entry: u64,
    segments: [Segment; MAX_SEGMENTS],
    count: usize,
}

impl Image {
    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.count]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ElfError {
    Header,
    TooManySegments,
    EmptySegment,
    FileLargerThanMemory,
    FileRange,
    AddressRange,
    WritableAndExecutable,
    Overlap,
    Entry,
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N], ElfError> {
    let end = at.checked_add(N).ok_or(ElfError::Header)?;
    data.get(at..end).and_then(|s| s.try_into().ok()).ok_or(ElfError::Header)
}
fn u16_at(data: &[u8], at: usize) -> Result<u16, ElfError> {
    bytes(data, at).map(u16::from_le_bytes)
}
fn u32_at(data: &[u8], at: usize) -> Result<u32, ElfError> {
    bytes(data, at).map(u32::from_le_bytes)
}
fn u64_at(data: &[u8], at: usize) -> Result<u64, ElfError> {
    bytes(data, at).map(u64::from_le_bytes)
}

/// `SegmentOk` for the layout `[user_base, user_top)`.
fn check_segment(s: &Segment, file_len: u64, user_base: u64, user_top: u64) -> Result<(), ElfError> {
    if s.memsz == 0 {
        return Err(ElfError::EmptySegment);
    }
    if s.filesz > s.memsz {
        return Err(ElfError::FileLargerThanMemory);
    }
    if s.offset.checked_add(s.filesz).is_none_or(|end| end > file_len) {
        return Err(ElfError::FileRange);
    }
    if s.vaddr < user_base || s.vaddr.checked_add(s.memsz).is_none_or(|end| end > user_top) {
        return Err(ElfError::AddressRange);
    }
    if s.writable && s.exec {
        return Err(ElfError::WritableAndExecutable);
    }
    Ok(())
}

pub fn parse(data: &[u8], user_base: u64, user_top: u64) -> Result<Image, ElfError> {
    let ident: [u8; 7] = bytes(data, 0)?;
    // Magic, ELFCLASS64, little endian, version 1.
    if ident != [0x7F, b'E', b'L', b'F', 2, 1, 1]
        || data.len() < EHDR_SIZE
        || u16_at(data, 16)? != 2 // ET_EXEC
        || u16_at(data, 18)? != 62 // EM_X86_64
        || usize::from(u16_at(data, 54)?) != PHDR_SIZE
    {
        return Err(ElfError::Header);
    }
    let entry = u64_at(data, 24)?;
    let phoff = usize::try_from(u64_at(data, 32)?).map_err(|_| ElfError::Header)?;
    let mut image = Image { entry, segments: [Segment::default(); MAX_SEGMENTS], count: 0 };
    for i in 0..usize::from(u16_at(data, 56)?) {
        let at = phoff.checked_add(i * PHDR_SIZE).ok_or(ElfError::Header)?;
        let header: [u8; PHDR_SIZE] = bytes(data, at)?;
        if u32_at(&header, 0)? != PT_LOAD {
            continue;
        }
        let flags = u32_at(&header, 4)?;
        let segment = Segment {
            offset: u64_at(&header, 8)?,
            vaddr: u64_at(&header, 16)?,
            filesz: u64_at(&header, 32)?,
            memsz: u64_at(&header, 40)?,
            writable: flags & PF_W != 0,
            exec: flags & PF_X != 0,
        };
        check_segment(&segment, data.len() as u64, user_base, user_top)?;
        // Page ranges, not only byte ranges, must be disjoint.
        if image
            .segments()
            .iter()
            .any(|o| segment.first_page() < o.end_page() && o.first_page() < segment.end_page())
        {
            return Err(ElfError::Overlap);
        }
        *image.segments.get_mut(image.count).ok_or(ElfError::TooManySegments)? = segment;
        image.count += 1;
    }
    let entry_ok = image
        .segments()
        .iter()
        .any(|s| s.exec && s.vaddr <= entry && entry - s.vaddr < s.memsz);
    if !entry_ok {
        return Err(ElfError::Entry);
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x4000_0000;
    const TOP: u64 = 0x8000_0000;

    // (vaddr, memsz, offset, filesz, flags), as in the Lean examples.
    type Ph = (u64, u64, u64, u64, u32);
    const TEXT: Ph = (BASE, 0x1000, 0, 0x1000, 4 | PF_X);
    const BSS: Ph = (BASE + 0x1000, 0x2000, 0x1000, 0x10, 4 | PF_W);

    fn image(file_len: usize, entry: u64, headers: &[Ph]) -> Vec<u8> {
        let mut d = vec![0u8; file_len];
        d[..7].copy_from_slice(&[0x7F, b'E', b'L', b'F', 2, 1, 1]);
        d[16..18].copy_from_slice(&2u16.to_le_bytes());
        d[18..20].copy_from_slice(&62u16.to_le_bytes());
        d[24..32].copy_from_slice(&entry.to_le_bytes());
        d[32..40].copy_from_slice(&64u64.to_le_bytes());
        d[54..56].copy_from_slice(&56u16.to_le_bytes());
        d[56..58].copy_from_slice(&(headers.len() as u16).to_le_bytes());
        for (i, &(vaddr, memsz, offset, filesz, flags)) in headers.iter().enumerate() {
            let p = &mut d[64 + i * 56..64 + (i + 1) * 56];
            p[0..4].copy_from_slice(&PT_LOAD.to_le_bytes());
            p[4..8].copy_from_slice(&flags.to_le_bytes());
            p[8..16].copy_from_slice(&offset.to_le_bytes());
            p[16..24].copy_from_slice(&vaddr.to_le_bytes());
            p[32..40].copy_from_slice(&filesz.to_le_bytes());
            p[40..48].copy_from_slice(&memsz.to_le_bytes());
        }
        d
    }

    fn check(file_len: usize, entry: u64, headers: &[Ph]) -> Result<usize, ElfError> {
        parse(&image(file_len, entry, headers), BASE, TOP).map(|i| i.segments().len())
    }

    #[test]
    fn accepts_a_good_image() {
        assert_eq!(check(0x2000, BASE, &[TEXT, BSS]), Ok(2));
    }

    #[test]
    fn rejects_each_violation_of_the_spec() {
        use ElfError::*;
        let text = |v, m, o, f, fl| check(0x2000, BASE, &[(v, m, o, f, fl)]);
        assert_eq!(text(BASE, 0x1000, 0, 0x1000, PF_W | PF_X), Err(WritableAndExecutable));
        assert_eq!(check(0x800, BASE, &[TEXT]), Err(FileRange));
        assert_eq!(text(BASE, 0x1000, u64::MAX - 7, 0x10, PF_X), Err(FileRange));
        assert_eq!(text(BASE, 0x800, 0, 0x1000, PF_X), Err(FileLargerThanMemory));
        assert_eq!(text(BASE, 0, 0, 0, PF_X), Err(EmptySegment));
        assert_eq!(text(0x1000, 0x1000, 0, 0x1000, PF_X), Err(AddressRange));
        assert_eq!(text(TOP - 0x800, 0x1000, 0, 0, PF_X), Err(AddressRange));
        assert_eq!(text(u64::MAX - 0x800, 0x1000, 0, 0, PF_X), Err(AddressRange));
        let shared_page = (BASE + 0x800, 0x2000, 0x1000, 0x10, PF_W);
        assert_eq!(check(0x2000, BASE, &[TEXT, shared_page]), Err(Overlap));
        assert_eq!(check(0x2000, BASE + 0x1000, &[TEXT, BSS]), Err(Entry));
        assert_eq!(check(0x2000, BASE, &[]), Err(Entry));
    }

    #[test]
    fn rejects_bad_headers_and_truncation() {
        let good = image(0x2000, BASE, &[TEXT]);
        for len in [0, 6, 63, 100] {
            assert_eq!(parse(&good[..len], BASE, TOP).unwrap_err(), ElfError::Header);
        }
        for at in [0, 4, 16, 18, 54] {
            let mut bad = good.clone();
            bad[at] ^= 0xFF;
            assert_eq!(parse(&bad, BASE, TOP).unwrap_err(), ElfError::Header);
        }
        let mut far = good.clone();
        far[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(parse(&far, BASE, TOP).unwrap_err(), ElfError::Header);
    }
}
