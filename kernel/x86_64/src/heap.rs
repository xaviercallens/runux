// Kernel heap: `kcore::heap` (first fit with coalescing, host-tested) over a
// 1 MiB static arena, with interrupts masked so preempted threads are safe.
use crate::cpu::{irq_restore, irq_save};
use crate::sync::Global;
use core::alloc::{GlobalAlloc, Layout};
use kcore::heap::Heap;

const HEAP_SIZE: usize = 1 << 20;

#[repr(C, align(16))]
struct Arena([u8; HEAP_SIZE]);

static ARENA: Global<Arena> = Global::new(Arena([0; HEAP_SIZE]));
static HEAP_STATE: Global<Heap> = Global::new(Heap::new());

pub struct KernelHeap;

#[global_allocator]
static HEAP: KernelHeap = KernelHeap;

pub fn init() {
    // SAFETY: called once before the first allocation; ARENA is used only here.
    unsafe { (*HEAP_STATE.as_ptr()).init(ARENA.as_ptr().cast(), HEAP_SIZE) };
}

// SAFETY: every access to the heap state happens with interrupts masked on a
// single core.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > kcore::heap::ALIGN {
            return core::ptr::null_mut();
        }
        let flags = irq_save();
        let p = (*HEAP_STATE.as_ptr()).alloc(layout.size());
        irq_restore(flags);
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        let flags = irq_save();
        (*HEAP_STATE.as_ptr()).free(ptr);
        irq_restore(flags);
    }
}

pub fn free_bytes() -> usize {
    let flags = irq_save();
    // SAFETY: interrupts masked, single core.
    let n = unsafe { (*HEAP_STATE.as_ptr()).free_bytes() };
    irq_restore(flags);
    n
}
