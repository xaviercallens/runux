# Rust vs C performance

## What is compared

Six hot paths, each written twice: the Rust the kernel uses, and a C twin in
`kernel/x86_64/c/twins.c` with the same algorithm and data layout. Both are
linked into the same kernel image and timed in the same boot, on the same CPU,
with interrupts off.

| Operation | Work |
|---|---|
| frame_alloc_free | Bitmap allocate and release after scanning 1024 full words |
| heap_8alloc_8free | Eight first-fit allocations and eight coalescing frees |
| queue_2push_2pop | Bounded FIFO |
| page_map_unmap | Four-level walk, write the entry, `invlpg`, clear, `invlpg` |
| mem_read_64k | Sum 8192 words |
| spinlock_lock_unlock | `pushfq; cli`, atomic exchange, increment, release |

The style follows lmbench micro-operations, but **this is not lmbench or any
other published suite**, and **it is not a comparison with Linux**. lmbench needs
a POSIX user space, which RunuX does not have, and a Linux system call or page
fault does much more work than the RunuX path of the same name. The comparison
answers one question: what does writing the same kernel code in Rust cost?

## Method

201 short samples per side (a few thousand cycles each; one pass over the buffer
for `mem_read_64k`), order alternating; the median and an approximately 95%
interval of the median are reported. Compilers: `rustc` (release, LLVM) and
`gcc -O2`, both without red zone or SSE, both with branches aligned within
32-byte boundaries. The gate is at most +5% per operation
(`scripts/bench/perf.py`). Timings from QEMU without KVM are ignored.

### Local gate

One boot is not enough: `heap_8alloc_8free` and `queue_2push_2pop` move by
several points between boots of the same image. `scripts/bench/perf_gate.sh`
boots 5 times under KVM with the guest pinned to one host CPU (`PERF_CPUS`,
`PERF_BOOTS`), takes for each operation the median of the per-boot Rust/C
differences, and applies the same 5% limit. A failed boot fails the gate. The
GCE run is still judged from its single boot.

## Results

- [Google Compute Engine](benchmark/perf-gce.md)
- [Local KVM](benchmark/perf-kvm.md)

Earlier results of this page (31 samples of ~2000 operations) were misleading in
two ways, both found on 2026-12-19 and both fixed in the harness or kernel:

- **Page tables.** After `invlpg` a guest can lose its whole TLB, so every code
  page touched between two `invlpg` instructions costs a walk. The Rust paging
  path spanned three code pages and the C twin one, which showed as
  `page_map_unmap` +16% to +18% on local KVM. Now `map_page`, `unmap_4k` and the
  harness loop are in one page-aligned block (`.text.hot.r_paging`) and the C
  twin's paging functions in another (`.text.hot.c_paging`), see `linker.ld`;
  the allocation of a missing table is out of line (`paging::new_table`).
- **Host interruptions.** On the local machine the guest is interrupted for about
  25 microseconds every ~20 microseconds of running (probe: a register-only loop
  showed it too, with the PIC masked and the PIT stopped, so it is not the
  kernel). A long sample always contained interruptions, which inflated every
  operation by up to 2.4x (`queue_2push_2pop` read 65 cycles; its real cost is
  27) and made medians flip between two modes (`heap_8alloc_8free` +12% on one
  boot and +2% on the next). Samples are now short, so only some are hit and the
  median ignores them. The gate itself did not change.

## How to read them

- The loops are small, so code placement and compiler choices move individual
  results by tens of percent. A negative difference is not evidence that Rust is
  faster in general; it compares LLVM with GCC as much as Rust with C.
- Changes made while bringing the gate to pass: removed a bounds check in the
  queue; wrote the bitmap scan as a plain loop, as in C; made the Rust harness
  free blocks with the same two loops as the C harness; added branch alignment to
  both compilers. Before the last two, the GCE run showed frame allocation +22%
  and heap +23%.
- `e2-micro` is a shared-core VM, so expect run-to-run variation there.
