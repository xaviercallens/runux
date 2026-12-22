// Like-for-like timing of Rust hot paths against their C twins (c/twins.c),
// in the same boot, on the same CPU, with interrupts off. See
// docs/PERFORMANCE.md. Output, one line per operation (milli-cycles per op):
//   [BENCH] name c=MED c_lo=.. c_hi=.. rust=MED rust_lo=.. rust_hi=..
// plus one line that prices the kernel heap's lock (H6b), the same operations
// on an unlocked `kcore::heap::Heap` and through the global allocator:
//   [LOCKCOST] name raw=MED raw_lo=.. raw_hi=.. global=MED global_lo=.. global_hi=..
use crate::sync::{Global, SpinLock};
use crate::{cpu, frames, paging};
use alloc::alloc::{alloc, dealloc};
use core::alloc::Layout;
use core::hint::black_box;
use kcore::{bitmap::Bitmap, heap::Heap, queue::Queue};

/// Many short samples: each times a few thousand cycles of work. A hypervisor
/// or host interruption then spoils only the samples it lands in, which the
/// median ignores, instead of adding to every sample (docs/PERFORMANCE.md).
const SAMPLES: usize = 201;
const ARENA: usize = 64 * 1024;

extern "C" {
    fn c_bitmap_init(first_free: usize);
    fn c_bitmap_round(n: u64) -> u64;
    fn c_heap_init(start: *mut u8, size: usize);
    fn c_heap_round(n: u64) -> u64;
    fn c_queue_round(n: u64) -> u64;
    fn c_paging_round(n: u64, virt: u64, phys: u64) -> u64;
    fn c_sum(buf: *const u64, words: usize) -> u64;
    fn c_spinlock_round(n: u64, counter: *mut u64) -> u64;
}

#[repr(C, align(16))]
struct Buf([u64; ARENA / 8]);

static C_ARENA: Global<Buf> = Global::new(Buf([0; ARENA / 8]));
static R_ARENA: Global<Buf> = Global::new(Buf([0; ARENA / 8]));
static DATA: Global<Buf> = Global::new(Buf([1; ARENA / 8]));
static MAP: Global<Bitmap<4096>> = Global::new(Bitmap::new());
static HEAP: Global<Heap> = Global::new(Heap::new());
static QUEUE: Global<Queue<4>> = Global::new(Queue::new());
static LOCK: SpinLock = SpinLock::new();
static COUNTER: Global<u64> = Global::new(0);

// The benchmarks run one at a time with interrupts off, so each `&mut` made
// from a `Global` below is the only live reference to it.

#[inline(never)]
fn r_bitmap(n: u64) -> u64 {
    // SAFETY: see the note above.
    let map = unsafe { &mut *MAP.as_ptr() };
    let mut acc = 0;
    for _ in 0..n {
        let i = map.alloc().unwrap_or(usize::MAX);
        acc += i as u64;
        map.release(i);
        black_box(&mut *map);
    }
    acc
}

#[inline(never)]
fn r_alloc(h: &mut Heap, size: usize) -> *mut u8 {
    h.alloc(size)
}

#[inline(never)]
fn r_free(h: &mut Heap, p: *mut u8) {
    // SAFETY: `p` came from `r_alloc` on this heap and is freed once.
    unsafe { h.free(p) }
}

#[inline(never)]
fn r_heap(n: u64) -> u64 {
    // SAFETY: see the note above.
    let h = unsafe { &mut *HEAP.as_ptr() };
    let mut p = [core::ptr::null_mut(); 8];
    let mut acc = 0;
    for _ in 0..n {
        for (i, slot) in p.iter_mut().enumerate() {
            *slot = r_alloc(h, 32 + 48 * i);
        }
        // Two plain index loops, as in the C twin.
        let mut i = 1;
        while i < 8 {
            r_free(h, p[i]);
            i += 2;
        }
        let mut i = 0;
        while i < 8 {
            r_free(h, p[i]);
            i += 2;
        }
        acc += p[7] as u64;
    }
    acc
}

fn heap_layout(i: usize) -> Layout {
    // SAFETY: the size is non-zero and 16 is a power of two.
    unsafe { Layout::from_size_align_unchecked(32 + 48 * i, 16) }
}

/// `r_heap` through the global allocator (`heap.rs`): the same sizes and
/// order, plus the lock and the `GlobalAlloc` call.
#[inline(never)]
fn g_heap(n: u64) -> u64 {
    let mut p = [core::ptr::null_mut(); 8];
    let mut acc = 0;
    for _ in 0..n {
        for (i, slot) in p.iter_mut().enumerate() {
            // SAFETY: the layout has a non-zero size.
            *slot = unsafe { alloc(heap_layout(i)) };
        }
        for i in (1..8).step_by(2).chain((0..8).step_by(2)) {
            if !p[i].is_null() {
                // SAFETY: allocated above with this layout, freed once.
                unsafe { dealloc(p[i], heap_layout(i)) };
            }
        }
        acc += p[7] as u64;
    }
    acc
}

#[inline(never)]
fn r_push(q: &mut Queue<4>, v: u64) -> bool {
    q.push(v)
}

// Same shape as the C twin's `queue_pop(&v)`: the value goes through a pointer.
#[inline(never)]
fn r_pop(q: &mut Queue<4>, v: &mut u64) -> bool {
    match q.pop() {
        Some(x) => {
            *v = x;
            true
        }
        None => false,
    }
}

#[inline(never)]
fn r_queue(n: u64) -> u64 {
    // SAFETY: see the note above.
    let q = unsafe { &mut *QUEUE.as_ptr() };
    let (mut acc, mut v) = (0, 0);
    for k in 0..n {
        r_push(q, k);
        r_push(q, k + 1);
        r_pop(q, &mut v);
        acc += v;
        r_pop(q, &mut v);
        acc += v;
        black_box(&mut *q);
    }
    acc
}

#[inline(never)]
#[link_section = ".text.hot.r_paging"]
fn r_paging(n: u64, virt: u64, phys: u64) -> u64 {
    let mut ok = 0;
    for _ in 0..n {
        ok += u64::from(paging::map_4k(virt, phys));
        ok += u64::from(paging::unmap_4k(virt));
    }
    ok
}

#[inline(never)]
fn r_sum(buf: &[u64]) -> u64 {
    buf.iter().fold(0u64, |a, &x| a.wrapping_add(x))
}

#[inline(never)]
fn r_spinlock(n: u64) -> u64 {
    let counter = COUNTER.as_ptr();
    for _ in 0..n {
        // SAFETY: only touched under LOCK.
        LOCK.with(|| unsafe { *counter += 1 });
    }
    // SAFETY: interrupts are off; no writer is active.
    unsafe { *counter }
}

/// Median and an approximately 95% confidence interval of the median
/// (order statistics 87 and 115 of 201).
fn summary(s: &mut [u64; SAMPLES]) -> (u64, u64, u64) {
    s.sort_unstable();
    (s[SAMPLES / 2], s[86], s[114])
}

fn time(iters: u64, f: &mut dyn FnMut() -> u64) -> u64 {
    let start = cpu::rdtsc();
    black_box(f());
    (cpu::rdtsc() - start) * 1000 / iters
}

type Summary = (u64, u64, u64);

/// `iters` is the number of operations one call of `c` or `r` performs.
fn sample_pair(iters: u64, c: &mut dyn FnMut() -> u64, r: &mut dyn FnMut() -> u64) -> (Summary, Summary) {
    let (mut cs, mut rs) = ([0; SAMPLES], [0; SAMPLES]);
    for _ in 0..20 {
        black_box(c());
        black_box(r());
    }
    for i in 0..SAMPLES {
        // Alternate the order so neither side always runs on a warmer cache.
        if i % 2 == 0 {
            cs[i] = time(iters, c);
            rs[i] = time(iters, r);
        } else {
            rs[i] = time(iters, r);
            cs[i] = time(iters, c);
        }
    }
    (summary(&mut cs), summary(&mut rs))
}

fn compare(name: &str, iters: u64, c: &mut dyn FnMut() -> u64, r: &mut dyn FnMut() -> u64) {
    let ((cm, cl, ch), (rm, rl, rh)) = sample_pair(iters, c, r);
    kprintln!(
        "[BENCH] {} c={} c_lo={} c_hi={} rust={} rust_lo={} rust_hi={}",
        name, cm, cl, ch, rm, rl, rh
    );
}

pub fn run() {
    // Operations per sample, chosen so that a sample is a few thousand cycles
    // (mem_read_64k, one pass over the buffer, is the exception at ~10k).
    const BITMAP_N: u64 = 4;
    const HEAP_N: u64 = 25;
    const QUEUE_N: u64 = 250;
    const PAGE_N: u64 = 4;
    const LOCK_N: u64 = 64;
    const FIRST_FREE: usize = 64 * 1024; // the allocator scans 1024 full words

    // CPU brand string, so every result is tied to the hardware it ran on.
    let mut brand = [0u8; 48];
    for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
        let r = cpu::cpuid(leaf);
        for (j, reg) in r.iter().enumerate() {
            brand[i * 16 + j * 4..][..4].copy_from_slice(&reg.to_le_bytes());
        }
    }
    let brand = core::str::from_utf8(&brand).unwrap_or("unknown");
    kprintln!("[INFO] bench cpu: {}", brand.trim_matches(|c: char| c == '\0' || c == ' '));

    // SAFETY: see the note above; the arenas are used only by their own heap.
    unsafe {
        let map = &mut *MAP.as_ptr();
        for i in FIRST_FREE..Bitmap::<4096>::BITS {
            map.release(i);
        }
        c_bitmap_init(FIRST_FREE);
        c_heap_init(C_ARENA.as_ptr().cast(), ARENA);
        (*HEAP.as_ptr()).init(R_ARENA.as_ptr().cast(), ARENA);
    }

    // SAFETY (all C calls below): the functions were initialised above and
    // only touch their own static state or the pointers passed in.
    compare("frame_alloc_free", BITMAP_N, &mut || unsafe { c_bitmap_round(black_box(BITMAP_N)) }, &mut || {
        r_bitmap(black_box(BITMAP_N))
    });
    compare("heap_8alloc_8free", HEAP_N, &mut || unsafe { c_heap_round(black_box(HEAP_N)) }, &mut || {
        r_heap(black_box(HEAP_N))
    });
    let ((am, al, ah), (gm, gl, gh)) =
        sample_pair(HEAP_N, &mut || r_heap(black_box(HEAP_N)), &mut || g_heap(black_box(HEAP_N)));
    kprintln!(
        "[LOCKCOST] heap_8alloc_8free raw={} raw_lo={} raw_hi={} global={} global_lo={} global_hi={}",
        am, al, ah, gm, gl, gh
    );
    compare("queue_2push_2pop", QUEUE_N, &mut || unsafe { c_queue_round(black_box(QUEUE_N)) }, &mut || {
        r_queue(black_box(QUEUE_N))
    });

    let virt = 0x0000_0080_0020_0000u64;
    if let Some(frame) = frames::alloc() {
        // Build the intermediate page tables once, before timing.
        if paging::map_4k(virt, frame) && paging::unmap_4k(virt) {
            compare(
                "page_map_unmap",
                PAGE_N,
                &mut || unsafe { c_paging_round(black_box(PAGE_N), virt, frame) },
                &mut || r_paging(black_box(PAGE_N), virt, frame),
            );
        }
        frames::free(frame);
    }

    // SAFETY: DATA is never written.
    let data: &[u64] = unsafe { &(*DATA.as_ptr()).0 };
    compare(
        "mem_read_64k",
        1,
        &mut || unsafe { c_sum(black_box(data.as_ptr()), data.len()) },
        &mut || r_sum(black_box(data)),
    );

    let mut c_counter = 0u64;
    compare(
        "spinlock_lock_unlock",
        LOCK_N,
        &mut || unsafe { c_spinlock_round(black_box(LOCK_N), &mut c_counter) },
        &mut || r_spinlock(black_box(LOCK_N)),
    );
}
