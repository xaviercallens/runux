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

31 samples per side, order alternating; the median and an approximately 95%
interval of the median are reported. Compilers: `rustc` (release, LLVM) and
`gcc -O2`, both without red zone or SSE, both with branches aligned within
32-byte boundaries. The gate is at most +20% per operation
(`scripts/bench/perf.py`). Timings from QEMU without KVM are ignored.

## Results

- [Google Compute Engine](benchmark/perf-gce.md)
- [Local KVM](benchmark/perf-kvm.md)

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
