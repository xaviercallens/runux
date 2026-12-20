# talc against the kcore heap (2026-12-20)

**Verdict: talc is not adopted.** RunuX keeps `kcore::heap`. On
`heap_8alloc_8free`, talc 5.2.0 measures +273.0% against the C twin, far over
the +5% limit; the current heap measures +6.0%, also over it. The gate stays red
and its limit is unchanged.

## What was run

- Base: branch `wave/l0` (commit a872af3).
- Candidate: [talc](https://github.com/SFBdragon/talc) 5.2.0 (MIT), pinned,
  `default-features = false`, `DefaultBinning`, used for both the benchmark heap
  and the kernel's global allocator (diff at the end of this page).
- `scripts/bench/perf_gate.sh`: 5 boots per run under KVM, guest pinned to host
  CPU 2, limit 5%. Two runs per allocator, alternated (10 boots each). Three runs
  each were planned; the third was dropped because a run took 7 to 24 minutes,
  waiting included, on the shared host.
- Host: Intel Core i7-4930MX, Linux 7.0.0-44, gcc 15.2.0, rustc 1.97.1. The
  host was shared with other jobs (1-minute load average 4 to 16); QEMU runs
  were serialised with a lock, other work was not.

## heap_8alloc_8free, run by run

Cycles per operation as `perf.py` reports them (median over the 5 boots).

| Allocator | Run | C twin (first fit) | Rust | Difference | Range over boots |
|---|---|---|---|---|---|
| kcore::heap | 1 | 243.2 | 255.5 | +6.3% | +5.1% to +6.7% |
| kcore::heap | 2 | 243.5 | 256.3 | +5.7% | +4.7% to +6.5% |
| talc 5.2.0 | 1 | 150.6 | 561.1 | +272.7% | +271.3% to +274.4% |
| talc 5.2.0 | 2 | 150.2 | 560.8 | +274.0% | +269.9% to +306.8% |

## kcore::heap (current): all 10 boots

10 boots. Per boot: median cycles per operation over 201 short samples.
Columns give the median over boots; the difference is the median of the
per-boot differences (positive means Rust is slower), with its range.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Range over boots | Within limit |
|---|---|---|---|---|---|
| frame_alloc_free | 1825.5 | 1302.0 | -26.9% | -29.2% to -23.6% | yes |
| heap_8alloc_8free | 243.4 | 255.9 | +6.0% | +4.7% to +6.7% | **NO** |
| queue_2push_2pop | 33.3 | 35.8 | +6.6% | -2.0% to +8.0% | **NO** |
| page_map_unmap | 987.0 | 1007.0 | +2.0% | -3.1% to +4.1% | yes |
| mem_read_64k | 13336.0 | 9594.0 | -27.1% | -30.0% to -21.0% | yes |
| spinlock_lock_unlock | 44.9 | 43.4 | -2.6% | -4.3% to -0.4% | yes |

Geometric mean: -8.2%. Worst: +6.6%. Limit: +5% per operation. **FAIL**


## talc 5.2.0: all 10 boots

10 boots. Per boot: median cycles per operation over 201 short samples.
Columns give the median over boots; the difference is the median of the
per-boot differences (positive means Rust is slower), with its range.

| Operation | C (gcc -O2) | RunuX Rust | Difference | Range over boots | Within limit |
|---|---|---|---|---|---|
| frame_alloc_free | 1083.0 | 826.0 | -23.7% | -29.7% to -23.6% | yes |
| heap_8alloc_8free | 150.6 | 561.0 | +273.0% | +269.9% to +306.8% | **NO** |
| queue_2push_2pop | 27.5 | 27.0 | -1.8% | -2.1% to +6.4% | yes |
| page_map_unmap | 895.0 | 916.0 | +2.3% | +1.8% to +7.6% | yes |
| mem_read_64k | 10690.0 | 8386.0 | -21.6% | -28.2% to -21.5% | yes |
| spinlock_lock_unlock | 43.9 | 43.4 | -1.1% | -2.7% to +0.0% | yes |

Geometric mean: +14.2%. Worst: +273.0%. Limit: +5% per operation. **FAIL**


## Reading the numbers

- The C twin is the same first-fit algorithm as `kcore::heap`. With talc on the
  Rust side the row compares two different allocators, not two languages. Had
  talc passed, the row would no longer have measured the cost of Rust.
- The unchanged C twins did not time the same across these runs
  (`heap_8alloc_8free` 243 against 150 cycles, `frame_alloc_free` about 1826
  against 1083). A later independent run of the current heap measured the C
  twin at 149 cycles (Rust 157, still +6.2%, FAIL), so the gap is variance
  between runs or host, not a property of either image. The cause was not
  investigated. Compare ratios within a run, not absolute cycles.
- The benchmark is a favourable case for first fit: a nearly empty 64 KiB arena
  where all blocks merge back after every round. It says nothing about a
  fragmented heap, where first fit walks a long list and talc's bins should
  matter. No such measurement was made.
- `queue_2push_2pop` also failed for the current image (+6.6% over 10 boots, one
  run at +7.7%), with boots ranging from -2.0% to +8.0%. That path does not use
  the heap.

## The other adoption conditions

| Check | Result with talc |
|---|---|
| Boot and in-kernel tests, 10 KVM boots | pass (capabilities 50/50 and user-space self-test 58/58 in all 10); see below for the current heap |
| `cargo test --workspace` | pass (does not exercise talc: only the kernel links it) |
| `cargo deny check licenses`, both workspaces | pass |
| Perf gate, 5% | **fail** |

**The current tree did not boot clean every time.** In 4 of its 10 boots one
capability failed (49/50): `C47 smp_secondary_cpu` three times and
`C19 preemptive_scheduling` once. `perf_gate.sh` does not flag this, because the
boot script still succeeds. Both are timing-dependent checks on a loaded host;
the cause was not investigated, and 10 boots against 10 do not show that the
allocator plays any part.

Other costs seen while integrating it:

- It adds `talc`, `allocator-api2`, `lock_api` and `scopeguard` to the kernel.
- The kernel needs the free byte count. talc offers it only with its `counters`
  feature; the trial instead counted requested bytes in the kernel, which ignores
  allocator overhead. That is weaker than `Heap::free_bytes`.
- `talc` has its own `unsafe` code, not audited here and outside the scope of
  our proofs and tests.

## Reproducing the trial

Apply this to a copy of the tree, then run `scripts/bench/perf_gate.sh` in it.

```diff
--- a/kernel/x86_64/Cargo.toml
+++ b/kernel/x86_64/Cargo.toml
@@ -5,6 +5,7 @@
 license = "MIT"
 
 [dependencies]
+talc = { version = "=5.2.0", default-features = false }
 kcore = { path = "../../crates/kcore" }
 kernel_types = { path = "../../crates/kernel_types" }
 driver_pci_core = { path = "../../crates/driver_pci_core" }
--- a/kernel/x86_64/src/bench.rs
+++ b/kernel/x86_64/src/bench.rs
@@ -5,7 +5,11 @@
 use crate::sync::{Global, SpinLock};
 use crate::{cpu, frames, paging};
 use core::hint::black_box;
-use kcore::{bitmap::Bitmap, heap::Heap, queue::Queue};
+use core::alloc::Layout;
+use kcore::{bitmap::Bitmap, queue::Queue};
+use talc::{base::Talc, source::Manual, DefaultBinning};
+
+type Heap = Talc<Manual, DefaultBinning>;
 
 /// Many short samples: each times a few thousand cycles of work. A hypervisor
 /// or host interruption then spoils only the samples it lands in, which the
@@ -31,7 +35,7 @@
 static R_ARENA: Global<Buf> = Global::new(Buf([0; ARENA / 8]));
 static DATA: Global<Buf> = Global::new(Buf([1; ARENA / 8]));
 static MAP: Global<Bitmap<4096>> = Global::new(Bitmap::new());
-static HEAP: Global<Heap> = Global::new(Heap::new());
+static HEAP: Global<Heap> = Global::new(Talc::new(Manual));
 static QUEUE: Global<Queue<4>> = Global::new(Queue::new());
 static LOCK: SpinLock = SpinLock::new();
 static COUNTER: Global<u64> = Global::new(0);
@@ -55,13 +59,17 @@
 
 #[inline(never)]
 fn r_alloc(h: &mut Heap, size: usize) -> *mut u8 {
-    h.alloc(size)
+    // SAFETY: every size used here is nonzero.
+    unsafe {
+        let layout = Layout::from_size_align_unchecked(size, 16);
+        h.allocate(layout).map_or(core::ptr::null_mut(), |p| p.as_ptr())
+    }
 }
 
 #[inline(never)]
-fn r_free(h: &mut Heap, p: *mut u8) {
+fn r_free(h: &mut Heap, p: *mut u8, size: usize) {
     // SAFETY: `p` came from `r_alloc` on this heap and is freed once.
-    unsafe { h.free(p) }
+    unsafe { h.deallocate(p, Layout::from_size_align_unchecked(size, 16)) }
 }
 
 #[inline(never)]
@@ -77,12 +85,12 @@
         // Two plain index loops, as in the C twin.
         let mut i = 1;
         while i < 8 {
-            r_free(h, p[i]);
+            r_free(h, p[i], 32 + 48 * i);
             i += 2;
         }
         let mut i = 0;
         while i < 8 {
-            r_free(h, p[i]);
+            r_free(h, p[i], 32 + 48 * i);
             i += 2;
         }
         acc += p[7] as u64;
@@ -217,7 +225,7 @@
         }
         c_bitmap_init(FIRST_FREE);
         c_heap_init(C_ARENA.as_ptr().cast(), ARENA);
-        (*HEAP.as_ptr()).init(R_ARENA.as_ptr().cast(), ARENA);
+        assert!((*HEAP.as_ptr()).claim(R_ARENA.as_ptr().cast(), ARENA).is_some());
     }
 
     // SAFETY (all C calls below): the functions were initialised above and
--- a/kernel/x86_64/src/heap.rs
+++ b/kernel/x86_64/src/heap.rs
@@ -3,7 +3,12 @@
 // threads and other CPUs are safe.
 use crate::sync::{Global, SpinLock};
 use core::alloc::{GlobalAlloc, Layout};
-use kcore::heap::Heap;
+use talc::{base::Talc, source::Manual, DefaultBinning};
+
+type Heap = Talc<Manual, DefaultBinning>;
+
+// Requested bytes still free; allocator overhead is not counted.
+static FREE: Global<usize> = Global::new(HEAP_SIZE);
 
 const HEAP_SIZE: usize = 1 << 20;
 
@@ -11,7 +16,7 @@
 struct Arena([u8; HEAP_SIZE]);
 
 static ARENA: Global<Arena> = Global::new(Arena([0; HEAP_SIZE]));
-static HEAP_STATE: Global<Heap> = Global::new(Heap::new());
+static HEAP_STATE: Global<Heap> = Global::new(Talc::new(Manual));
 
 static LOCK: SpinLock = SpinLock::new();
 
@@ -28,7 +33,7 @@
 
 pub fn init() {
     // SAFETY: called once before the first allocation; ARENA is used only here.
-    unsafe { (*HEAP_STATE.as_ptr()).init(ARENA.as_ptr().cast(), HEAP_SIZE) };
+    unsafe { assert!((*HEAP_STATE.as_ptr()).claim(ARENA.as_ptr().cast(), HEAP_SIZE).is_some()) };
 }
 
 // SAFETY: every access to the heap state happens under `LOCK`.
@@ -37,16 +42,30 @@
         if layout.align() > kcore::heap::ALIGN {
             return core::ptr::null_mut();
         }
-        with_heap(|h| h.alloc(layout.size()))
+        with_heap(|h| {
+            // SAFETY: `GlobalAlloc` callers never pass a zero size; FREE is
+            // only touched under `LOCK`.
+            unsafe {
+                let p = h.allocate(layout).map_or(core::ptr::null_mut(), |p| p.as_ptr());
+                if !p.is_null() {
+                    *FREE.as_ptr() -= layout.size();
+                }
+                p
+            }
+        })
     }
 
-    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
+    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
         // SAFETY: `GlobalAlloc` callers pass a pointer this heap returned and
         // that has not been freed since.
-        with_heap(|h| unsafe { h.free(ptr) });
+        with_heap(|h| unsafe {
+            h.deallocate(ptr, layout);
+            *FREE.as_ptr() += layout.size();
+        });
     }
 }
 
 pub fn free_bytes() -> usize {
-    with_heap(|h| h.free_bytes())
+    // SAFETY: read under `LOCK`.
+    with_heap(|_| unsafe { *FREE.as_ptr() })
 }
```
