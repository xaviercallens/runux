//! First-fit heap over a caller-supplied region, with an address-ordered free
//! list so that freed neighbours merge back into one block.

use core::ptr::null_mut;

pub const ALIGN: usize = 16;
const HEADER: usize = 16;
const MIN_BLOCK: usize = 32;

#[repr(C)]
struct Block {
    size: usize,
    next: *mut Block,
}

pub struct Heap {
    head: *mut Block,
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub const fn new() -> Self {
        Self { head: null_mut() }
    }

    /// # Safety
    /// `start..start + size` must be writable memory that outlives the heap and
    /// is used by nothing else. `start` must be 16-byte aligned.
    pub unsafe fn init(&mut self, start: *mut u8, size: usize) {
        let block = start.cast::<Block>();
        (*block).size = size & !(ALIGN - 1);
        (*block).next = null_mut();
        self.head = block;
    }

    /// Returns 16-byte aligned memory, or null when no block fits.
    pub fn alloc(&mut self, size: usize) -> *mut u8 {
        let Some(need) = size.max(1).checked_add(HEADER + ALIGN - 1) else {
            return null_mut();
        };
        let need = (need & !(ALIGN - 1)).max(MIN_BLOCK);
        let mut link: *mut *mut Block = &mut self.head;
        // SAFETY: every pointer on the list was created inside the region given
        // to `init`, and the list is only changed through `&mut self`.
        unsafe {
            while !(*link).is_null() {
                let block = *link;
                if (*block).size >= need {
                    if (*block).size - need >= MIN_BLOCK {
                        let rest = block.cast::<u8>().add(need).cast::<Block>();
                        (*rest).size = (*block).size - need;
                        (*rest).next = (*block).next;
                        (*block).size = need;
                        *link = rest;
                    } else {
                        *link = (*block).next;
                    }
                    return block.cast::<u8>().add(HEADER);
                }
                link = core::ptr::addr_of_mut!((*block).next);
            }
        }
        null_mut()
    }

    /// # Safety
    /// `ptr` must come from `alloc` on this heap and not have been freed.
    pub unsafe fn free(&mut self, ptr: *mut u8) {
        let block = ptr.sub(HEADER).cast::<Block>();
        let mut prev: *mut Block = null_mut();
        let mut cur = self.head;
        while !cur.is_null() && cur < block {
            prev = cur;
            cur = (*cur).next;
        }
        (*block).next = cur;
        if !cur.is_null() && block.cast::<u8>().add((*block).size) == cur.cast() {
            (*block).size += (*cur).size;
            (*block).next = (*cur).next;
        }
        if prev.is_null() {
            self.head = block;
        } else if prev.cast::<u8>().add((*prev).size) == block.cast() {
            (*prev).size += (*block).size;
            (*prev).next = (*block).next;
        } else {
            (*prev).next = block;
        }
    }

    pub fn free_bytes(&self) -> usize {
        let mut total = 0;
        let mut cur = self.head;
        while !cur.is_null() {
            // SAFETY: list nodes are valid blocks inside the region.
            unsafe {
                total += (*cur).size;
                cur = (*cur).next;
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(16))]
    struct Region([u8; 4096]);

    fn heap(region: &mut Region) -> Heap {
        let mut h = Heap::new();
        // SAFETY: the region is exclusively borrowed for the test's lifetime.
        unsafe { h.init(region.0.as_mut_ptr(), region.0.len()) };
        h
    }

    #[test]
    fn aligned_disjoint_allocations() {
        let mut r = Region([0; 4096]);
        let mut h = heap(&mut r);
        let a = h.alloc(10);
        let b = h.alloc(10);
        assert_eq!(a as usize % ALIGN, 0);
        assert!(b as usize >= a as usize + 10);
    }

    #[test]
    fn frees_merge_in_any_order() {
        let mut r = Region([0; 4096]);
        let mut h = heap(&mut r);
        let p: Vec<*mut u8> = (0..8).map(|_| h.alloc(100)).collect();
        for i in [1, 3, 5, 7, 0, 2, 4, 6] {
            // SAFETY: each pointer is freed once.
            unsafe { h.free(p[i]) };
        }
        assert_eq!(h.free_bytes(), 4096);
        assert!(!h.alloc(4000).is_null());
    }

    #[test]
    fn exhaustion_returns_null() {
        let mut r = Region([0; 4096]);
        let mut h = heap(&mut r);
        assert!(h.alloc(5000).is_null());
        assert!(h.alloc(usize::MAX).is_null());
        assert!(!h.alloc(4000).is_null());
        assert!(h.alloc(200).is_null());
    }

    #[test]
    fn data_survives_neighbour_churn() {
        let mut r = Region([0; 4096]);
        let mut h = heap(&mut r);
        let keep = h.alloc(64);
        // SAFETY: `keep` has 64 writable bytes.
        unsafe { keep.write_bytes(0xAB, 64) };
        for n in 1..200 {
            let p = h.alloc(n % 120);
            // SAFETY: fresh allocation of at least n % 120 bytes, freed once.
            unsafe {
                p.write_bytes(0xCD, n % 120);
                h.free(p);
            }
        }
        // SAFETY: `keep` is still allocated.
        assert!((0..64).all(|i| unsafe { *keep.add(i) } == 0xAB));
    }
}
