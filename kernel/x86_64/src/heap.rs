// Kernel heap: a first-fit free list over a 1 MiB static arena, served
// through the `alloc` crate's global allocator.
//
// Block layout: a 16-byte header whose first word is the block size. A free
// block reuses its header as a node (size, next pointer). Allocation takes the
// first free block that fits (splitting it when the remainder is usable);
// with no fit, memory comes from the bump pointer. Freed blocks are not
// coalesced. Alignment is 16 bytes; larger alignments return null.
//
// Not interrupt-safe: the heap is only used from the kernel's main thread.
use crate::sync::Global;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

const HEAP_SIZE: usize = 1 << 20;
const HEADER: usize = 16;
const ALIGN: usize = 16;
const MIN_BLOCK: usize = 32;

#[repr(C, align(16))]
struct Arena([u8; HEAP_SIZE]);

#[repr(C)]
struct FreeNode {
    size: usize,
    next: *mut FreeNode,
}

struct State {
    bump: usize,
    free: *mut FreeNode,
}

static ARENA: Global<Arena> = Global::new(Arena([0; HEAP_SIZE]));
static STATE: Global<State> = Global::new(State {
    bump: 0,
    free: null_mut(),
});

const fn round_up(v: usize, a: usize) -> usize {
    (v + a - 1) & !(a - 1)
}

pub struct KernelHeap;

#[global_allocator]
pub static HEAP: KernelHeap = KernelHeap;

// SAFETY: blocks are carved from ARENA without overlap; headers and free nodes
// live inside the block they describe; the single-core, non-reentrant contract
// in sync.rs applies to STATE.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > ALIGN {
            return null_mut();
        }
        let need = round_up(HEADER + layout.size().max(1), ALIGN).max(MIN_BLOCK);
        let st = STATE.as_ptr();

        // First fit over the free list.
        let mut prev: *mut FreeNode = null_mut();
        let mut cur = (*st).free;
        while !cur.is_null() {
            let block_size = (*cur).size;
            if block_size >= need {
                let block = cur as usize;
                let next = (*cur).next;
                let remain = block_size - need;
                let (used, replacement) = if remain >= MIN_BLOCK {
                    let rest = (block + need) as *mut FreeNode;
                    (*rest).size = remain;
                    (*rest).next = next;
                    (need, rest)
                } else {
                    (block_size, next)
                };
                if prev.is_null() {
                    (*st).free = replacement;
                } else {
                    (*prev).next = replacement;
                }
                *(block as *mut usize) = used;
                return (block + HEADER) as *mut u8;
            }
            prev = cur;
            cur = (*cur).next;
        }

        // No free block fits: take fresh space from the arena.
        if (*st).bump + need > HEAP_SIZE {
            return null_mut();
        }
        let block = (ARENA.as_ptr() as usize) + (*st).bump;
        (*st).bump += need;
        *(block as *mut usize) = need;
        (block + HEADER) as *mut u8
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        let block = ptr as usize - HEADER;
        let size = *(block as *const usize);
        let node = block as *mut FreeNode;
        let st = STATE.as_ptr();
        (*node).size = size;
        (*node).next = (*st).free;
        (*st).free = node;
    }
}

/// Bytes still available from the bump pointer (excludes free-list blocks).
pub fn bump_remaining() -> usize {
    // SAFETY: single-core read of allocator state.
    HEAP_SIZE - unsafe { (*STATE.as_ptr()).bump }
}
