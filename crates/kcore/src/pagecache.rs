// SPDX-License-Identifier: GPL-2.0-only
//! A small page cache: which frame holds page `index` of an open file, so that
//! every private mapping of that page shares one frame copy-on-write instead
//! of copying the file. The cache owns one reference to each frame it holds;
//! the caller passes a `release` function that drops it.
//!
//! Entries are keyed by open-file handle, so closing the handle empties them.
//! The inode is kept as well, so that a write through any handle can drop the
//! pages of that file.

/// Ways per set: a page is looked up in one set of this many slots.
pub const WAYS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    handle: usize,
    inode: usize,
    index: u64,
    frame: u64,
}

/// `N` slots, `N / WAYS` sets. `N` must be a nonzero multiple of `WAYS`.
pub struct PageCache<const N: usize> {
    slots: [Option<Entry>; N],
    used: usize,
}

impl<const N: usize> Default for PageCache<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> PageCache<N> {
    const SETS: usize = {
        assert!(N > 0 && N % WAYS == 0);
        N / WAYS
    };

    pub const fn new() -> Self {
        Self { slots: [None; N], used: 0 }
    }

    /// Frames held.
    pub fn len(&self) -> usize {
        self.used
    }

    pub fn is_empty(&self) -> bool {
        self.used == 0
    }

    fn set(handle: usize, index: u64) -> core::ops::Range<usize> {
        // Consecutive pages of one file fall in consecutive sets.
        let h = (index as usize).wrapping_add(handle.wrapping_mul(0x9E37_79B1));
        let first = (h % Self::SETS) * WAYS;
        first..first + WAYS
    }

    /// The frame holding page `index` of `handle`, if cached.
    pub fn get(&self, handle: usize, index: u64) -> Option<u64> {
        self.slots[Self::set(handle, index)]
            .iter()
            .flatten()
            .find(|e| e.handle == handle && e.index == index)
            .map(|e| e.frame)
    }

    /// Record `frame`, to which the caller has given the cache a reference.
    /// False, with nothing recorded, if the page is already cached or its set
    /// is full: the caller then keeps that reference.
    pub fn insert(&mut self, handle: usize, inode: usize, index: u64, frame: u64) -> bool {
        if self.get(handle, index).is_some() {
            return false;
        }
        let Some(slot) = self.slots[Self::set(handle, index)].iter_mut().find(|s| s.is_none()) else {
            return false;
        };
        *slot = Some(Entry { handle, inode, index, frame });
        self.used += 1;
        true
    }

    /// Drop every entry `drop` selects, calling `release` on its frame.
    /// Returns how many were dropped.
    fn remove(&mut self, drop: impl Fn(&Entry) -> bool, mut release: impl FnMut(u64)) -> usize {
        if self.used == 0 {
            return 0;
        }
        let mut n = 0;
        for slot in &mut self.slots {
            if let Some(e) = slot.filter(|e| drop(e)) {
                *slot = None;
                release(e.frame);
                n += 1;
            }
        }
        self.used -= n;
        n
    }

    /// The handle is being closed: release its pages.
    pub fn remove_handle(&mut self, handle: usize, release: impl FnMut(u64)) -> usize {
        self.remove(|e| e.handle == handle, release)
    }

    /// The file's contents changed: release its pages, whatever the handle.
    pub fn remove_inode(&mut self, inode: usize, release: impl FnMut(u64)) -> usize {
        self.remove(|e| e.inode == inode, release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn get_insert_and_share_by_handle() {
        let mut c: PageCache<16> = PageCache::default();
        assert!(c.is_empty() && c.get(1, 0).is_none());
        assert!(c.insert(1, 7, 0, 0x1000));
        assert!(c.insert(1, 7, 1, 0x2000));
        assert!(!c.insert(1, 7, 1, 0x3000), "a page is cached once");
        assert_eq!((c.get(1, 0), c.get(1, 1), c.get(2, 0)), (Some(0x1000), Some(0x2000), None));
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn full_set_refuses() {
        let mut c: PageCache<4> = PageCache::new();
        for i in 0..4 {
            assert!(c.insert(3, 1, i, 0x1000 * (i + 1)));
        }
        assert!(!c.insert(3, 1, 4, 0x9000));
        assert_eq!(c.len(), 4);
        assert_eq!(c.get(3, 4), None);
    }

    #[test]
    fn removal_releases_exactly_the_selected_frames() {
        let mut c: PageCache<32> = PageCache::new();
        assert_eq!(c.remove_handle(1, |_| panic!("empty")), 0);
        c.insert(1, 5, 0, 0x1000);
        c.insert(1, 5, 1, 0x2000);
        c.insert(2, 5, 0, 0x3000); // same file, other handle
        c.insert(3, 6, 0, 0x4000); // other file
        let mut freed = Vec::new();
        assert_eq!(c.remove_handle(1, |f| freed.push(f)), 2);
        freed.sort();
        assert_eq!(freed, [0x1000, 0x2000]);
        assert_eq!((c.len(), c.get(1, 0), c.get(2, 0)), (2, None, Some(0x3000)));
        freed.clear();
        assert_eq!(c.remove_inode(5, |f| freed.push(f)), 1);
        assert_eq!(freed, [0x3000]);
        assert_eq!((c.len(), c.get(3, 0)), (1, Some(0x4000)));
        assert_eq!(c.remove_inode(5, |_| panic!("gone")), 0);
        // The slot is reusable.
        assert!(c.insert(1, 5, 0, 0x5000));
        assert_eq!(c.get(1, 0), Some(0x5000));
    }

    #[test]
    fn consecutive_pages_spread_over_sets() {
        let mut c: PageCache<64> = PageCache::new();
        // 16 sets of 4: 64 consecutive pages of one handle all fit.
        assert!((0..64).all(|i| c.insert(9, 1, i, 0x1000 * (i + 1))));
        assert!((0..64).all(|i| c.get(9, i) == Some(0x1000 * (i + 1))));
    }
}
