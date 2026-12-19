//! Copy-on-write page-table entry rules and frame share counts. Mirrors
//! `specs/lean4/RunuxSpec/Process.lean`.

pub const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
/// Software bit (ignored by the MMU): logically writable, but shared.
pub const COW: u64 = 1 << 9;

/// `share`: the entry both processes hold after `fork`.
pub fn share(pte: u64) -> u64 {
    if pte & (WRITABLE | COW) != 0 {
        (pte & !WRITABLE) | COW
    } else {
        pte
    }
}

/// `cowReuse` / `cowCopy`: the entry after a write fault, pointing at `frame`.
pub fn resolved(pte: u64, addr_mask: u64, frame: u64) -> u64 {
    (pte & !(addr_mask | COW)) | frame | WRITABLE
}

/// Owners of each frame beyond the first, so `rc = 1 + extra` while a frame is
/// allocated.
pub struct Shares<const N: usize> {
    extra: [u8; N],
}

impl<const N: usize> Default for Shares<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Shares<N> {
    pub const fn new() -> Self {
        Self { extra: [0; N] }
    }

    pub fn extra(&self, i: usize) -> usize {
        self.extra.get(i).map_or(0, |&e| usize::from(e))
    }

    /// Add an owner. Fails out of range or when the count would overflow.
    pub fn share(&mut self, i: usize) -> bool {
        match self.extra.get_mut(i).and_then(|e| e.checked_add(1).map(|n| (e, n))) {
            Some((e, n)) => {
                *e = n;
                true
            }
            None => false,
        }
    }

    /// Drop an owner. Returns true when it was the last one and the frame must
    /// now be freed.
    pub fn release(&mut self, i: usize) -> bool {
        match self.extra.get_mut(i) {
            Some(e) if *e > 0 => {
                *e -= 1;
                false
            }
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_removes_write_and_remembers_it() {
        let rw = PRESENT | WRITABLE | 0x5000;
        assert_eq!(share(rw), PRESENT | COW | 0x5000);
        assert_eq!(share(share(rw)), share(rw));
        assert_eq!(share(PRESENT), PRESENT);
        assert_eq!(resolved(share(rw), 0xF_F000, 0x9000), PRESENT | WRITABLE | 0x9000);
    }

    #[test]
    fn last_owner_frees() {
        let mut s: Shares<4> = Shares::new();
        assert!(s.share(1) && s.share(1));
        assert_eq!(s.extra(1), 2);
        assert!(!s.release(1));
        assert!(!s.release(1));
        assert!(s.release(1));
        assert!(!s.share(4));
    }

    #[test]
    fn share_count_does_not_wrap() {
        let mut s: Shares<1> = Shares::new();
        for _ in 0..255 {
            assert!(s.share(0));
        }
        assert!(!s.share(0));
        assert_eq!(s.extra(0), 255);
    }
}
