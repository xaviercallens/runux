# Target: beat Linux by 5% where it is meaningful

Research note, 2026-12-20. Sources were read as search summaries, not in full;
check them before citing.

## Definition

An lmbench-style row is **won** when RunuX is at least 5% better than Linux
(time at most 0.95x, or bandwidth at least 1.05x), with non-overlapping ranges,
over at least 5 boots per side, on the same VM type, with Linux booted with
`mitigations=off` (RunuX applies none).

## Baseline

From `LINUX_COMPARISON_GCE.md` (one RunuX boot, five Linux runs, Linux **with**
mitigations, so it does not yet meet the definition above): 11 of 19 rows are
at least 5% better.

| Not won | RunuX vs Linux | Note |
|---|---|---|
| lat_mmap_file_64k | 2.49x time | Largest real gap |
| lat_mmap_file_64k_touch | 1.09x time | Same path |
| bw_mem_{rd,wr,cp}_32k | about 1.00x | User code in L1 cache; the kernel cannot win this. Exclude |
| bw_mem_rd_16m, wr_16m | 0.76x, 0.67x bandwidth | Cause unknown; check page size and cache attributes |
| bw_mem_cp_16m | 0.96x bandwidth | Ranges overlap |

The wins do not show a better kernel: RunuX does much less work per operation.

## Goals

1. Re-measure under the definition above. Expect fewer than 11 wins.
2. `lat_mmap_file_64k`: from 2.49x to at most 1.0x, then 0.95x.
3. 16 MiB bandwidth: reach 1.0x, then decide whether 1.05x is possible.
4. Win all 16 rows that the kernel can affect. No selftest or capability may fail.

## More test suites and dual runs

| Suite | Use | What RunuX needs |
|---|---|---|
| Dual run (same static binary, compare output) | Already used by `kselftest_lite.c`; extend it | Nothing new |
| [Linux kselftest](https://kernel.org/doc/html/latest/dev-tools/testing-overview.html) | Syscall behaviour from user space | libc-style static loading, more syscalls |
| [LTP](https://linux-test-project.readthedocs.io/) | Large syscall suite | Same, plus many more syscalls; musl builds are a third-party route |
| [syzkaller syz-verifier](https://fuchsia.googlesource.com/third_party/syzkaller/+/refs/heads/upstream/master/docs/syz_verifier.md) | Random programs compared across kernels | An executor; start with a small random syscall-sequence generator instead |
| UnixBench, real lmbench | Comparable published figures | libc and POSIX user space |

will-it-scale, hackbench and stress-ng were not covered by the searches.

## Literature

- [Asterinas, USENIX ATC 2025](https://www.usenix.org/system/files/atc25-peng-yuke.pdf):
  a Rust, Linux-ABI kernel reporting a mean LMbench score of 1.08 against Linux 5.15
  in a single-core VM. An [independent rerun](https://efraingaray.com/en/blog/asterinas-0-19-contra-linux/)
  on other hardware was less favourable.
- [C vs Rust network driver](https://arxiv.org/pdf/1909.06344): more instructions, about 4% slower (user space).
- [Cross-layer C-to-Rust study](https://arxiv.org/pdf/2611.33490): bounds checks alone need not cause large slowdowns.
- [Rust for Linux study, USENIX ATC 2024](https://usenix.org/system/files/atc24-li-hongyu.pdf).

## Rust practices to try, one at a time, each measured

From the [Rust Performance Book](https://nnethercote.github.io/perf-book/build-configuration.html):
`codegen-units = 1`, fat LTO, PGO from a boot-test profile (check that it works
for this bare-metal target), iterators or proven bounds in hot loops, and
`#[inline]` only where a measurement supports it. Check what the kernel build
already sets before changing it.

## Local KVM baseline with mitigations off (2026-12-20, 5 runs)

This replaces the GCE baseline as the one that matches the definition. Ratios are
RunuX against Linux `mitigations=off`, from `LINUX_COMPARISON.md`; timings on
this host vary by about 10% between sessions.

- **System calls are the largest gap:** `lat_syscall_null` 1,144 ns against
  209 ns (about 5.5x). `read`, `write` and `sig_install` need the same check.
- **`lat_mmap_file_64k`:** 30,326 ns before and 16,948 ns after removing the
  kernel buffer copy in `mmap`; Linux takes 4,545 ns. The rest is likely eager
  population of all pages, which needs demand paging.

Revised order: system-call entry and exit first, then demand paging.

## After PCID (2026-12-20, local KVM, 5 runs)

Against Linux `mitigations=off`, RunuX is at least 5% better with
non-overlapping ranges on **10 of 19** rows. The other nine:

| Row | RunuX / Linux off |
|---|---|
| lat_syscall_null, read, write | 687/215, 849/287, 782/274 ns (about 3x) |
| lat_sig_install | 795/288 ns |
| lat_ctx_pipe_overhead | 1,773/1,016 ns |
| lat_mmap_file_64k | 17,196/4,397 ns |
| lat_mmap_file_64k_touch | 25,770/26,240 ns (within 5%) |
| bw_mem_rd_32k, bw_mem_cp_16m | ahead, but ranges overlap |

Next: profile the system-call path (the FXSAVE/FXRSTOR pair, the two CR3 loads
and the process-table accesses are candidates, none measured yet), then demand
paging for file mappings.
