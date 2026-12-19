// Kernel heap: `kcore::heap` (first fit with coalescing, host-tested) over a
// 1 MiB static arena, under a spinlock that also masks interrupts, so preempted
// threads and other CPUs are safe.
use crate::sync::{Global, SpinLock};
use core::alloc::{GlobalAlloc, Layout};
use kcore::heap::Heap;

const HEAP_SIZE: usize = 1 << 20;

#[repr(C, align(16))]
struct Arena([u8; HEAP_SIZE]);

static ARENA: Global<Arena> = Global::new(Arena([0; HEAP_SIZE]));
static HEAP_STATE: Global<Heap> = Global::new(Heap::new());

static LOCK: SpinLock = SpinLock::new();

fn with_heap<R>(f: impl FnOnce(&mut Heap) -> R) -> R {
    // SAFETY: `LOCK` is held, and after `init` only this function creates a
    // reference to the heap state, so it is unique for the duration of `f`.
    LOCK.with(|| f(unsafe { &mut *HEAP_STATE.as_ptr() }))
}

pub struct KernelHeap;

#[global_allocator]
static HEAP: KernelHeap = KernelHeap;

pub fn init() {
    // SAFETY: called once before the first allocation; ARENA is used only here.
    unsafe { (*HEAP_STATE.as_ptr()).init(ARENA.as_ptr().cast(), HEAP_SIZE) };
}

// SAFETY: every access to the heap state happens under `LOCK`.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > kcore::heap::ALIGN {
            return core::ptr::null_mut();
        }
        with_heap(|h| h.alloc(layout.size()))
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `GlobalAlloc` callers pass a pointer this heap returned and
        // that has not been freed since.
        with_heap(|h| unsafe { h.free(ptr) });
    }
}

pub fn free_bytes() -> usize {
    with_heap(|h| h.free_bytes())
}
