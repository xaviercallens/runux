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

/// `?` for `Result`, spelled out: Aeneas has no model of the `Try` trait.
macro_rules! check {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Err(e),
        }
    };
}

/// The little-endian unsigned integer of the `n` bytes at `at` (`n <= 8`),
/// or `Header` when they are not all inside `data`.
fn le(data: &[u8], at: usize, n: usize) -> Result<u64, ElfError> {
    if at > data.len() || data.len() - at < n {
        return Err(ElfError::Header);
    }
    let mut v = 0u64;
    let mut k = n;
    while k > 0 {
        k -= 1;
        v = v << 8 | data[at + k] as u64;
    }
    Ok(v)
}

/// `SegmentOk` for the layout `[user_base, user_top)`.
fn check_segment(s: &Segment, file_len: u64, user_base: u64, user_top: u64) -> Result<(), ElfError> {
    if s.memsz == 0 {
        return Err(ElfError::EmptySegment);
    }
    if s.filesz > s.memsz {
        return Err(ElfError::FileLargerThanMemory);
    }
    match s.offset.checked_add(s.filesz) {
        Some(end) if end <= file_len => {}
        _ => return Err(ElfError::FileRange),
    }
    if s.vaddr < user_base {
        return Err(ElfError::AddressRange);
    }
    match s.vaddr.checked_add(s.memsz) {
        Some(end) if end <= user_top => {}
        _ => return Err(ElfError::AddressRange),
    }
    if s.writable && s.exec {
        return Err(ElfError::WritableAndExecutable);
    }
    Ok(())
}

/// Do the pages of `a` and `b` meet? Both must be validated segments.
fn pages_meet(a: &Segment, b: &Segment) -> bool {
    a.first_page() < b.end_page() && b.first_page() < a.end_page()
}

/// Do the pages of `s` meet those of a segment already in `image`?
fn overlaps(image: &Image, s: &Segment) -> bool {
    let mut j = 0;
    while j < image.count {
        if pages_meet(s, &image.segments[j]) {
            return true;
        }
        j += 1;
    }
    false
}

/// Is `entry` inside an executable segment of `image`?
fn entry_ok(image: &Image, entry: u64) -> bool {
    let mut j = 0;
    while j < image.count {
        let s = &image.segments[j];
        if s.exec && s.vaddr <= entry && entry - s.vaddr < s.memsz {
            return true;
        }
        j += 1;
    }
    false
}

/// Read program header `i` and, if it is a `PT_LOAD`, check it and add it.
fn add_header(image: &mut Image, data: &[u8], phoff: usize, i: usize, user_base: u64, user_top: u64) -> Result<(), ElfError> {
    let at = match phoff.checked_add(i * PHDR_SIZE) {
        Some(at) => at,
        None => return Err(ElfError::Header),
    };
    if at > data.len() || data.len() - at < PHDR_SIZE {
        return Err(ElfError::Header);
    }
    if check!(le(data, at, 4)) != PT_LOAD as u64 {
        return Ok(());
    }
    let flags = check!(le(data, at + 4, 4));
    let segment = Segment {
        offset: check!(le(data, at + 8, 8)),
        vaddr: check!(le(data, at + 16, 8)),
        filesz: check!(le(data, at + 32, 8)),
        memsz: check!(le(data, at + 40, 8)),
        writable: flags & PF_W as u64 != 0,
        exec: flags & PF_X as u64 != 0,
    };
    check!(check_segment(&segment, data.len() as u64, user_base, user_top));
    // Page ranges, not only byte ranges, must be disjoint.
    if overlaps(image, &segment) {
        return Err(ElfError::Overlap);
    }
    if image.count >= MAX_SEGMENTS {
        return Err(ElfError::TooManySegments);
    }
    image.segments[image.count] = segment;
    image.count += 1;
    Ok(())
}

/// Written with index loops and explicit early returns, without iterator
/// adapters, closures, `?` or `try_from`, so that Charon and Aeneas translate
/// it (see `specs/aeneas/`). The test `parse_matches_the_iterator_version`
/// compares it with the previous version.
pub fn parse(data: &[u8], user_base: u64, user_top: u64) -> Result<Image, ElfError> {
    if data.len() < EHDR_SIZE {
        return Err(ElfError::Header);
    }
    // Magic, ELFCLASS64, little endian, version 1.
    if data[0] != 0x7F
        || data[1] != b'E'
        || data[2] != b'L'
        || data[3] != b'F'
        || data[4] != 2
        || data[5] != 1
        || data[6] != 1
        || check!(le(data, 16, 2)) != 2 // ET_EXEC
        || check!(le(data, 18, 2)) != 62 // EM_X86_64
        || check!(le(data, 54, 2)) != PHDR_SIZE as u64
    {
        return Err(ElfError::Header);
    }
    let entry = check!(le(data, 24, 8));
    let phoff64 = check!(le(data, 32, 8));
    if phoff64 > usize::MAX as u64 {
        return Err(ElfError::Header);
    }
    let phoff = phoff64 as usize;
    let phnum = check!(le(data, 56, 2)) as usize;
    let mut image = Image { entry, segments: [Segment::default(); MAX_SEGMENTS], count: 0 };
    let mut i = 0;
    // Aeneas does not translate a `return` inside a loop here: the loop
    // stops at the first error and the error is returned after it.
    let mut result = Ok(());
    while i < phnum {
        result = add_header(&mut image, data, phoff, i, user_base, user_top);
        // Not `result.is_err()`: Aeneas has no model of `Result::is_err`.
        #[allow(clippy::redundant_pattern_matching)]
        if let Err(_) = result {
            break;
        }
        i += 1;
    }
    check!(result);
    if !entry_ok(&image, entry) {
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

    // ---- the version rewritten for Aeneas, kept as the reference --------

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

    fn check_segment_ref(s: &Segment, file_len: u64, user_base: u64, user_top: u64) -> Result<(), ElfError> {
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

    fn parse_ref(data: &[u8], user_base: u64, user_top: u64) -> Result<Image, ElfError> {
        let ident: [u8; 7] = bytes(data, 0)?;
        if ident != [0x7F, b'E', b'L', b'F', 2, 1, 1]
            || data.len() < EHDR_SIZE
            || u16_at(data, 16)? != 2
            || u16_at(data, 18)? != 62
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
            check_segment_ref(&segment, data.len() as u64, user_base, user_top)?;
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

    fn outcome(r: Result<Image, ElfError>) -> Result<(u64, Vec<Segment>), ElfError> {
        r.map(|i| (i.entry, i.segments().to_vec()))
    }

    #[test]
    fn parse_matches_the_iterator_version() {
        let mut x = 0x2545_F491u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        // Values near every boundary the checks look at.
        let pick = |r: u64| -> u64 {
            let v = [0, 1, 0x7FF, 0x800, 0xFFF, 0x1000, 0x1001, 0x2000, BASE - 1, BASE, BASE + 0x800,
                BASE + 0x1000, BASE + 0x2000, TOP - 0x1000, TOP - 1, TOP, TOP + 1, u64::MAX - 7, u64::MAX];
            v[(r % v.len() as u64) as usize]
        };
        let mut agree = [0usize; 2];
        for round in 0..200_000 {
            let count = (next() % 11) as usize;
            let mut headers = Vec::new();
            let good = next() % 2 == 0;
            for k in 0..count as u64 {
                headers.push(if good {
                    // Adjacent pages, the first executable: valid unless mutated.
                    let flags = if k == 0 { PF_X } else { [0, PF_W, PF_X][(next() % 3) as usize] };
                    (BASE + k * 0x1000, 0x1000, 0, next() % 0x1001, 4 | flags)
                } else {
                    (pick(next()), pick(next()), pick(next()) % 0x3000, pick(next()), (next() % 8) as u32)
                });
            }
            let len = [0x2000usize, 0x800, 64 + 56 * count, 64 + 56 * count + 1, 0x3000][(next() % 5) as usize];
            let len = len.max(64 + 56 * count);
            let entry = match next() % 3 {
                0 => BASE,
                1 => pick(next()),
                _ => headers.first().map_or(BASE, |h| h.0.wrapping_add(1)),
            };
            let mut d = image(len, entry, &headers);
            // Some non-load headers, odd program header offsets and
            // corrupted bytes.
            if count > 0 && next() % 4 == 0 {
                let k = (next() % count as u64) as usize;
                d[64 + 56 * k] = 6;
            }
            if next() % 8 == 0 {
                let off = [0u64, 1, 64, 0x1000, u64::MAX, usize::MAX as u64 - 10][(next() % 6) as usize];
                d[32..40].copy_from_slice(&off.to_le_bytes());
            }
            if next() % 8 == 0 {
                let at = (next() % d.len() as u64) as usize;
                d[at] ^= 1 << (next() % 8);
            }
            let cut = if round % 16 == 0 { (next() % (d.len() as u64 + 1)) as usize } else { d.len() };
            let (a, b) = (parse(&d[..cut], BASE, TOP), parse_ref(&d[..cut], BASE, TOP));
            agree[usize::from(b.is_ok())] += 1;
            assert_eq!(outcome(a), outcome(b), "round {round}");
        }
        // Both outcomes must be exercised in quantity.
        assert!(agree[0] > 10_000 && agree[1] > 1_000, "{agree:?}");
    }

    #[test]
    fn check_segment_matches_the_closure_version() {
        let v = [0u64, 1, 0xFFF, 0x1000, BASE - 1, BASE, TOP - 1, TOP, TOP + 1, u64::MAX - 1, u64::MAX];
        for &vaddr in &v {
            for &memsz in &v {
                for &offset in &v {
                    for &filesz in &v {
                        for flags in 0..4 {
                            let s = Segment { vaddr, memsz, offset, filesz, writable: flags & 1 != 0, exec: flags & 2 != 0 };
                            assert_eq!(check_segment(&s, 0x2000, BASE, TOP), check_segment_ref(&s, 0x2000, BASE, TOP));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn le_reads_little_endian_and_refuses_out_of_range() {
        let d: Vec<u8> = (1..=20).collect();
        for at in 0..=20 {
            assert_eq!(le(&d, at, 2).ok().map(|v| v as u16), u16_at(&d, at).ok());
            assert_eq!(le(&d, at, 4).ok().map(|v| v as u32), u32_at(&d, at).ok());
            assert_eq!(le(&d, at, 8).ok(), u64_at(&d, at).ok());
        }
        assert_eq!(le(&d, usize::MAX, 2), Err(ElfError::Header));
        assert_eq!(le(&d, 21, 0), Err(ElfError::Header));
    }
}
