// Kernel heap: `kcore::heap` (first fit with coalescing, host-tested) over a
// 1 MiB static arena, under a ticket lock that also masks interrupts, so
// preempted threads and other CPUs are safe, and CPUs that allocate in a loop
// are served in arrival order (H6b).
use crate::sync::{Global, TicketLock};
use core::alloc::{GlobalAlloc, Layout};
use kcore::heap::Heap;

pub const HEAP_SIZE: usize = 1 << 20;

#[repr(C, align(16))]
struct Arena([u8; HEAP_SIZE]);

static ARENA: Global<Arena> = Global::new(Arena([0; HEAP_SIZE]));
static HEAP_STATE: Global<Heap> = Global::new(Heap::new());

/// Guards `HEAP_STATE` against interrupts and other CPUs.
static LOCK: TicketLock = TicketLock::new();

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

/// Start address of the arena; every block the heap hands out lies in
/// `arena_start()..arena_start() + HEAP_SIZE`.
pub fn arena_start() -> usize {
    ARENA.as_ptr() as usize
}

/// Heap operations that had to wait for another holder (other CPUs).
pub fn contended() -> u64 {
    LOCK.contended()
}
