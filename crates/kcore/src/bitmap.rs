//! One bit per page frame; a set bit means "in use".

pub struct Bitmap<const WORDS: usize> {
    words: [u64; WORDS],
    free: usize,
}

impl<const WORDS: usize> Default for Bitmap<WORDS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const WORDS: usize> Bitmap<WORDS> {
    pub const BITS: usize = WORDS * 64;

    /// Every frame starts in use; `release` makes frames available.
    pub const fn new() -> Self {
        Self { words: [u64::MAX; WORDS], free: 0 }
    }

    pub fn is_used(&self, i: usize) -> bool {
        i >= Self::BITS || self.words[i / 64] & (1 << (i % 64)) != 0
    }

    /// Mark a used frame free. Returns false for double free or out of range.
    pub fn release(&mut self, i: usize) -> bool {
        if i >= Self::BITS || !self.is_used(i) {
            return false;
        }
        self.words[i / 64] &= !(1 << (i % 64));
        self.free += 1;
        true
    }

    /// Mark a free frame used. Returns false if it was not free.
    pub fn reserve(&mut self, i: usize) -> bool {
        if self.is_used(i) {
            return false;
        }
        self.words[i / 64] |= 1 << (i % 64);
        self.free -= 1;
        true
    }

    /// Lowest free frame.
    pub fn alloc(&mut self) -> Option<usize> {
        let mut w = 0;
        while w < WORDS {
            let word = self.words[w];
            if word != u64::MAX {
                let i = w * 64 + (!word).trailing_zeros() as usize;
                self.reserve(i);
                return Some(i);
            }
            w += 1;
        }
        None
    }

    /// As `alloc`, starting at bit `from` rounded down to a word. Draining the
    /// map this way costs one pass instead of one scan per frame.
    pub fn alloc_from(&mut self, from: usize) -> Option<usize> {
        let w = (from / 64..WORDS).find(|&w| self.words[w] != u64::MAX)?;
        let i = w * 64 + (!self.words[w]).trailing_zeros() as usize;
        self.reserve(i);
        Some(i)
    }

    /// Lowest run of `n` consecutive free frames.
    pub fn alloc_contiguous(&mut self, n: usize) -> Option<usize> {
        if n == 0 {
            return None;
        }
        let mut run = 0;
        for i in 0..Self::BITS {
            run = if self.is_used(i) { 0 } else { run + 1 };
            if run == n {
                let start = i + 1 - n;
                for k in start..=i {
                    self.reserve(k);
                }
                return Some(start);
            }
        }
        None
    }

    pub fn free_count(&self) -> usize {
        self.free
    }

    /// Free frames counted bit by bit. Equal to `free_count` unless the map
    /// was changed without mutual exclusion (a lost update).
    pub fn scan_free(&self) -> usize {
        self.words.iter().map(|w| w.count_zeros() as usize).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_free(range: core::ops::Range<usize>) -> Bitmap<4> {
        let mut b = Bitmap::new();
        for i in range {
            assert!(b.release(i));
        }
        b
    }

    #[test]
    fn starts_fully_used() {
        let mut b: Bitmap<4> = Bitmap::new();
        assert_eq!(b.alloc(), None);
        assert_eq!(b.free_count(), 0);
        assert_eq!(b.scan_free(), 0);
    }

    #[test]
    fn scan_matches_count() {
        let mut b = with_free(3..200);
        assert_eq!(b.scan_free(), 197);
        b.alloc();
        assert!(b.alloc_contiguous(5).is_some());
        assert!(b.release(250));
        assert_eq!(b.scan_free(), b.free_count());
        assert_eq!(b.scan_free(), 197 - 6 + 1);
    }

    #[test]
    fn allocates_lowest_first_and_reuses() {
        let mut b = with_free(10..20);
        assert_eq!(b.alloc(), Some(10));
        assert_eq!(b.alloc(), Some(11));
        assert!(b.release(10));
        assert_eq!(b.alloc(), Some(10));
    }

    #[test]
    fn rejects_double_free_and_out_of_range() {
        let mut b = with_free(0..1);
        assert!(!b.release(0));
        assert!(!b.release(Bitmap::<4>::BITS));
        assert!(b.is_used(Bitmap::<4>::BITS));
    }

    #[test]
    fn contiguous_skips_holes_and_crosses_words() {
        let mut b = with_free(60..80);
        assert!(b.reserve(62));
        assert_eq!(b.alloc_contiguous(8), Some(63));
        assert_eq!(b.alloc_contiguous(100), None);
        assert_eq!(b.alloc_contiguous(0), None);
        assert_eq!(b.free_count(), 20 - 1 - 8);
    }

    #[test]
    fn draining_from_a_position_takes_each_free_bit_once() {
        let mut m = Bitmap::<2>::new();
        for i in [3, 70, 71] {
            m.release(i);
        }
        assert_eq!(m.alloc_from(64), Some(70));
        assert_eq!(m.alloc_from(70), Some(71));
        assert_eq!(m.alloc_from(71), None);
        assert_eq!(m.alloc_from(1000), None);
        assert_eq!((m.alloc_from(0), m.free_count()), (Some(3), 0));
    }
}
