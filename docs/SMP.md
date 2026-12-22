<!-- SPDX-License-Identifier: GPL-2.0-only -->
# SMP: where RunuX stands and what a real SMP scheduler still needs

Step H5 of [CHANTIER_RUNUX_HPC.md](CHANTIER_RUNUX_HPC.md), first part.

## What runs today

At boot, after the scheduler is initialised, `smp::boot` (`kernel/x86_64/src/smp.rs`):

1. reads the CPU list from the ACPI MADT. Multiboot2 only hands over the RSDP;
   it has no CPU list. The kernel prints `[SMP] madt cpus=N apic_ids=[...]`.
2. measures the TSC rate against PIT channel 2 (10 ms, CPU 0, no interrupts).
3. starts each other processor, one at a time, with INIT, SIPI, SIPI through
   CPU 0's local APIC (xAPIC MMIO; x2APIC mode is refused), up to
   `MAX_CPUS = 4`, and prints `[SMP] cpus online=N`.

Each application processor (AP), in `ap_main`:

- runs on its own 16 KiB stack with an unmapped guard page below it
  (`STACKS`, `kcore::smp::StackArea`);
- loads its own GDT copy and its own TSS (`gdt::load_on_secondary`; rsp0 is
  its stack top) and checks the task register with `str` (0x28);
- loads the shared IDT;
- software-enables its local APIC, calibrates its local APIC timer against the
  TSC and starts it periodic at about 100 Hz on vector 0xF1;
- halts. The timer interrupt increments `smp::TICKS[cpu]` and nothing else.
  A job posted by CPU 0 (the C47 mailbox) wakes it with IPI 0xF0.

Before `[SUCCESS]`, `smp::report_ticks` prints one line per CPU and fails the
boot unless every AP's count grows by at least 2 within 2 s:

```
[SMP] cpu=0 apic=0 timer=pit ticks=616
[SMP] cpu=1 apic=1 timer=lapic count=644838 tr=0x28 ticks=3738 advancing=true ok
```

CPU 0 counts PIT interrupts (`irq::ticks`); only CPU 0 receives the PIC. The
scheduler, every process and every page-table change stay on CPU 0, so
behaviour on CPU 0 is unchanged. `scripts/x86_64_boot_test.sh` takes
`RUNUX_SMP=1..4` (default 2, as before) and checks that the MADT count and the
online count equal it and that `RUNUX_SMP - 1` APs report ticking.

With `-smp 1` the MADT lists one CPU and C47 cannot run code on a second CPU.
It then checks the single-CPU paths instead (nothing started, no job can be
posted, CPU 0's stack slot and guard page work) and passes; the boot test
still requires `cpus online=1`.

## Real work on an application processor (H5b)

`kernel/x86_64/src/smp_job.rs` adds one job slot per CPU on top of the C47
mailbox. CPU 0 writes a request (`seed`, `rounds`) into AP `i`'s slot and
posts the mailbox function `smp_job::run`, which wakes the AP with IPI 0xF0;
the AP runs `kcore::job::matmul_job`, a chain of `rounds` 16x16 INT8 matrix
products (`kcore::int8::matmul_i8`) whose inputs it draws from the seed on its
own stack, writes the 256 `i32` of the last product back into the slot, and
CPU 0 collects them.

- Shared state: the slot is atomics only (state, request, result, cycles).
  The job allocates nothing and reads no other static; it runs, like every
  mailbox job, with interrupts masked on the AP (the AP timer interrupt waits
  until the job returns).
- Protocol (`kcore::job::step`, host-tested): `EMPTY -> POSTED` (CPU 0),
  `POSTED -> RUNNING -> DONE` (AP), `DONE -> EMPTY` (CPU 0), and
  `POSTED -> EMPTY` for CPU 0 to withdraw a job the AP has not started (a post
  that cannot be delivered, or a time-out). Both sides leave `POSTED` by
  compare-and-swap, so exactly one wins; `DONE` is published with release
  ordering and read with acquire, so the result is complete when CPU 0 sees it.
- C47 now has every AP run a job at the same time and compares each result
  with the same job run on CPU 0: equal bit for bit, printed as
  `[SMP] job cpu=N matmul_i8 dim=16 rounds=32 digest=... equal=true`, which
  `scripts/x86_64_boot_test.sh` requires `RUNUX_SMP - 1` times. A post to a CPU
  that is not online must fail and leave every slot empty. The digest is the
  same under TCG and KVM (`0xae92541ca6b5fcb2`).
- `multiboot2 <kernel> smpjob=ROUNDS` times two independent jobs of `ROUNDS`
  rounds: both on CPU 0 one after the other ("serial"), or one on CPU 0 while
  AP 1 runs the other ("parallel"). Nine trials of each, alternated within the
  boot (which goes first alternates too), timed by CPU 0's TSC; every
  parallel result is checked against the serial one.

### Measurement (2026-12-21, shared and loaded 8-CPU host)

KVM (`-enable-kvm -cpu host`), `-smp 2`, QEMU pinned to host CPUs 4 and 5,
`smpjob=20000`, 7 boots of 9 alternated trials each. Per-boot medians:

| | median of 7 boots | range of boot medians |
|---|---|---|
| serial (both on CPU 0) | 137.3 ms | 136.2 to 183.9 ms |
| parallel (CPU 0 + AP 1) | 69.4 ms | 68.7 to 96.9 ms |
| speedup | 1.983 | 1.898 to 1.998 |

The one slow boot (serial 183.9 ms, parallel 96.9 ms) slowed both variants
alike; its speedup was still 1.90. Control: the same boot with QEMU pinned to
one host CPU (both vCPUs share it) gave serial 139.1 ms, parallel 139.4 ms,
speedup 0.997, so the gain comes from the second host CPU and not from the
measurement.

TCG (no KVM), `-smp 2`, QEMU pinned to host CPUs 4 and 5, `smpjob=2000`
(TCG runs this code about ten times slower than KVM), 10 boots of 9
alternated trials: serial median of boot medians 136.2 ms (131.2 to
337.2 ms), parallel 116.9 ms (68.5 to 145.3 ms), speedup median 1.89, boot
speedups 0.98 to 2.43. Under TCG the noise is as large as the effect: in one
boot the two variants came out equal, in another serial trials ranged from 236
to 573 ms. The KVM figures are the measurement; the TCG ones only show the
same direction.

Every result returned by an AP in these runs (C47 and all `smpjob` trials)
was equal to CPU 0's. Boot tests with this change, 2026-12-21: KVM
(`QEMU_EXTRA_ARGS="-enable-kvm -cpu host"`) 10 of 10 at `-smp 2`, 10 of 10 at
`-smp 4`, 1 of 1 at `-smp 1`, each boot about 33 s. Under TCG with the
script's 90 s time-out the host was too loaded that afternoon: the boot
reaches the virtio disk tests (65600 requests each) only near 90 s, and the
unchanged `main` failed the same way (alternated with this change: 3 of 3
time-outs each at `-smp 2` and at `-smp 4`, for both; `-smp 1` with this
change also timed out twice). With `--timeout 300`, used only to see whether
anything else fails, this change passed 10 of 10 at `-smp 2` (pinned, with
`smpjob=2000`) and 10 of 10 at `-smp 4`, and `main` and this change passed
7 of 7 each at `-smp 4`, alternated, in 98 to 152 s (median 118 s) and 75 to
133 s (median 116 s): no difference beyond the noise. The TCG 10-of-10 at
the 90 s time-out is still to be repeated on a quieter host or in CI.

## Ticket lock on the frame allocator (H6a)

First step towards running kernel code on an AP that allocates. Among the
globals of the audit below, the frame allocator is the one an AP reaches
first: a page table, a stack or a buffer for a job all need frames. It was
already behind the test-and-set `SpinLock`; that lock is correct but not fair
(a CPU that allocates in a loop can take it again before a waiting CPU sees it
free). It now uses a ticket lock.

- `kcore::ticket::TicketLock` (host-tested): `next.fetch_add(1)` takes a
  ticket, the CPU spins until `serving` equals it (acquire), and `unlock`
  stores `ticket + 1` into `serving` (release). Tickets wrap at 2^32.
  `sync::TicketLock` in the kernel masks interrupts while it is held, like
  `SpinLock`, and counts acquisitions that had to wait (`frames::contended`).
  `frames::LOCK` guards `MAP` and `SHARES` as before; nothing else changed
  owner. The SMP mailbox and the bench lock stay on `SpinLock`; the heap
  moved to the ticket lock in H6b (below).
- Host tests (`cargo test -p kcore ticket`): 16 threads x 5000 acquisitions
  (waiters yield, since a ticket lock with more threads than host CPUs stalls
  behind every preempted waiter), 2 purely spinning threads x 20000, 8 threads
  across the 2^32 wrap-around, served-in-ticket-order with 6 queued threads,
  and a control in which 8 unlocked threads lose increments. An exhaustive
  model of the three atomic steps explores every interleaving (2 threads x 3
  acquisitions: 184 states, 3 x 3: 2152, 4 x 1: 624, also across the
  wrap-around) and finds no state with two holders, a lost increment, a ticket
  served out of order or every thread waiting; the same checker finds the
  violation when the ticket is taken by a separate load and store, or when
  there is no lock. It is a model of the algorithm, not loom running the
  kernel code.
- Stress test, part of C47 (`tests_smp::frame_stress_all`): every online CPU
  runs 5000 rounds; each round moves the CPU's holding to a random size
  between 0 and 24 frames, allocating or freeing (a random one) as needed.
  Each frame taken is marked in a shared atomic bitmap (a mark already set is
  a double allocation) and tagged at both ends; the tags are checked and the
  mark cleared before the frame is freed. At the end the free count, a
  bit-by-bit recount of the allocator's map (`Bitmap::scan_free`) and the
  count before must be equal and no mark may remain. It prints
  `[SMP] frame-stress cpus=N ... double=0 torn=0 unowned=0 exhausted=0
  held_after=0 free=B/B/B ok`, which `scripts/x86_64_boot_test.sh` requires
  for `RUNUX_SMP` CPUs (it also runs, on CPU 0 alone, at `-smp 1`).

### Results (2026-12-22, shared and loaded 8-CPU host, KVM `-cpu host`)

- Stress: 10 of 10 boots at `-smp 2` and 10 of 10 at `-smp 4` passed the
  whole boot test (`QEMU_EXTRA_ARGS="-enable-kvm -cpu host"`; one more boot
  at each after a comment-only edit also passed); every boot reported `double=0 torn=0
  unowned=0` and an exact count (31805 frames free before and after at
  `-smp 2`, 31795 at `-smp 4`). 83009 allocations and frees in total at
  `-smp 2`, of which 3548 to 24093 (median 8301) had to wait for the other
  CPU; 165490 at `-smp 4`, of which 157962 to 163233 waited.
- Mutation: the lock removed from `frames::with_state` (interrupts still
  masked, so only the exclusion between CPUs is gone), 5 boots at `-smp 2`
  and 5 at `-smp 4`: 10 of 10 failed the stress, with 14 to 4779 double
  allocations at `-smp 2`, 5919 to 13555 at `-smp 4`; in every boot the
  free count after the stress, or the recount of the map, differed from the
  count before (by up to 9422 frames). The older C47 allocation check (4
  frames per round) missed it in 1 of the 10 boots.
- Single-CPU cost: lmbench-lite (`multiboot2 <kernel> lmbench`), `-smp 2`
  (only CPU 0 runs processes), QEMU pinned to host CPUs 4 and 5, baseline
  `main` (A) and this change (D) alternated with a control (C: this change
  but `frames::LOCK` back on `SpinLock`), 7 boots each, rotating order.
  Medians of the per-boot medians, range in brackets:

  | row | A main | D ticket lock | C control |
  |---|---|---|---|
  | lat_proc_fork_exit_wait | 41.80 us (41.65..42.13) | 41.83 us (41.50..42.08) | 42.61 us |
  | lat_mmap_anon_1m_touch | 272.4 us (270.6..278.2) | 272.7 us (271.1..273.4) | 273.5 us |
  | lat_mmap_file_64k | 3.853 us (3.824..3.871) | 3.848 us (3.817..3.857) | 4.100 us |
  | lat_mmap_file_64k_touch | 12.35 us (12.27..14.23) | 12.36 us (12.30..12.39) | 12.60 us |
  | lat_pipe | 4.439 us (4.416..4.481) | 4.456 us (4.444..4.868) | 4.602 us |
  | lat_ctx_2p_0k (no allocation) | 0.731 us (0.727..0.742) | 0.748 us (0.735..1.315) | 0.809 us |

  On every row that allocates, D's median is within 0.1% of A's (`lat_pipe`
  0.4%), less than the spread of A's own boots. `lat_ctx_2p_0k`, which does
  not allocate, is 2.3% higher, with ranges that overlap. The control C,
  whose frame allocator is the old code, is 2 to 10% slower than A on
  `lat_mmap_file_64k`, `lat_pipe` and `lat_ctx_2p_0k`: moving code and
  statics around changes these timings by that much, so a difference of a
  few percent between two builds is within the noise of this method.
- A first candidate whose `lock`/`unlock` were not inlined into the kernel
  (kcore is a separate crate and the kernel is built without LTO) was 10.7%
  slower on `lat_proc_fork_exit_wait` (46.1 us against 41.7 us, 7 boots each,
  ranges disjoint), while the control C was 2.3% slower. Marking them
  `#[inline]` removed the difference (D above).
- Duration of the stress (KVM): median 25 ms (16 to 109) at `-smp 2` and
  237 ms (173 to 554) at `-smp 4` over the 10 boots each. Almost every
  operation waits at `-smp 4`, and each hand-over waits for the virtual CPU
  holding the next ticket to run on a loaded host. Without the lock the same
  loop took 12 to 20 ms (and was wrong). A test-and-set lock was not timed
  on this stress. Under TCG (no KVM) one boot took 0.48 s at `-smp 2` and
  3.2 s at `-smp 4` for the stress (36 s and 40 s for the whole boot test).

## Ticket lock on the kernel heap (H6b)

The kernel heap (`heap.rs`, the global allocator: `kcore::heap`, first fit
with coalescing, over a 1 MiB static arena) was the next shared global an AP
reaches once it does more than a `smp_job`: any `Vec`, `Box` or `String`. It
was behind the test-and-set `SpinLock`; it now uses the same
`sync::TicketLock` as the frame allocator, which masks interrupts while held
(IRQ-save, so an interrupt handler that allocates on the same CPU cannot
deadlock against the code it interrupted) and counts waits
(`heap::contended`). The heap and frame locks never nest: the heap takes no
frames (its arena is static) and the frame allocator allocates nothing.

- Stress test, part of C47 (`tests_smp::heap_stress_all`), after the frame
  stress: every online CPU runs 5000 rounds through `alloc`/`dealloc` (the
  `GlobalAlloc` path, not `kcore::heap` directly); each round moves the CPU's
  holding to a random number of blocks between 0 and 16, of random sizes from
  1 to 2048 bytes (log-uniform), allocating or freeing (a random one) as
  needed. Every block is checked to lie inside the arena and be 16-byte
  aligned, marked in a shared atomic bitmap of the arena (one bit per 16
  bytes; a bit already set means two live blocks overlap) and filled
  entirely with words and bytes derived from CPU, round and address; the
  whole block is read back and the marks cleared before it is freed. At the
  end the free bytes must equal the count before and no mark may remain. It
  prints `[SMP] heap-stress cpus=N ... double=0 torn=0 stray=0 exhausted=0
  held_after=0 free_bytes=B/B ok`, which `scripts/x86_64_boot_test.sh`
  requires for `RUNUX_SMP` CPUs (at `-smp 1` it runs on CPU 0 alone).
- `bench.rs` prints one more line, `[LOCKCOST] heap_8alloc_8free raw=...
  global=...`: the pattern of the `heap_8alloc_8free` row (8 allocations, 8
  frees) on an unlocked `kcore::heap::Heap` and through the global allocator,
  sampled like the Rust-vs-C rows. `scripts/bench/perf.py` does not read it.

### Results (2026-12-22, shared and loaded 8-CPU host, KVM `-cpu host`)

- Stress: 10 of 10 boots at `-smp 2` and 10 of 10 at `-smp 4` passed the
  whole boot test (`QEMU_EXTRA_ARGS="-enable-kvm -cpu host"`, not pinned);
  every boot reported `double=0 torn=0 stray=0 exhausted=0 held_after=0` and
  `free_bytes=1048576/1048576` (the whole arena is free at that point of
  C47). 56640 allocations and frees per boot at `-smp 2` (4.8 MB
  allocated), of which 1111 to 11123 (median 3554) waited for the other
  CPU; 113539 at `-smp 4`, of which 93734 to 109638 waited. Duration of the
  stress: median 22 ms (12 to 77) at `-smp 2`, 159 ms (93 to 385) at
  `-smp 4`.
- Mutation: the lock removed from `heap::with_heap` (interrupts still
  masked, so only the exclusion between CPUs is gone). In the committed
  order C47 meets the broken heap first in its older `allocate` step (a `Vec`
  per round on every CPU): 2 boots, both failed (`-smp 2`: page fault in
  `Vec` construction in that step; `-smp 4`: hang). To see whether the new
  stress catches the bug on its own, a second mutant ran the heap stress
  first among C47's concurrent steps: 11 boots (6 at `-smp 2`, 5 at
  `-smp 4`), 11 failed. 3 stopped on a general-protection fault in
  `tests_smp::heap_stress` (the faulting address, the same in all 3, lies
  in that function), 8 hung inside C47 until the
  90 s time-out. None reached the `heap-stress` line: without the
  lock the free list breaks before a counter can report anything, so the
  mutant fails by crash or hang, not by `double=`/`torn=` counts. The boot
  test fails in every case (no `heap-stress` line, no `[SUCCESS]`).
- Which benchmarks reach the heap lock: no lmbench-lite row, and not the
  Rust-vs-C row `heap_8alloc_8free`. A counting build (not committed) printed the number of global
  allocations before each lmbench-lite row: it stays at 33634 from
  `lat_syscall_null` to `lat_sig_catch` and at 33643 from `lat_mmap_file_64k`
  on (9 allocations while setting up the file); `fork` and `mmap`
  allocate frames, not heap blocks. The Rust-vs-C row
  `heap_8alloc_8free` times `kcore::heap` on its own arena, without the
  kernel lock. Both can only move through code placement; the `[LOCKCOST]`
  line is the direct measurement.
- Single-CPU cost, lmbench-lite and the Rust-vs-C rows in the same boots
  (`multiboot2 <kernel> lmbench`, `-smp 2`, QEMU pinned to host CPUs 4 and 5),
  baseline `main` (A), this change (B) and a control (C: this change with the
  heap back on `SpinLock`), 7 boots each, order rotated. Medians of the
  per-boot medians, range in brackets:

  | row | A main | B ticket lock | C control |
  |---|---|---|---|
  | lat_proc_fork_exit_wait | 41.92 us (41.24..54.39) | 41.65 us (41.55..56.20) | 42.13 us (41.50..47.38) |
  | lat_mmap_anon_1m_touch | 273.5 us (269.2..276.7) | 273.9 us (272.1..283.8) | 272.8 us (269.7..290.4) |
  | lat_mmap_file_64k | 3.874 us (3.787..3.984) | 3.903 us (3.870..4.053) | 3.863 us (3.815..3.965) |
  | lat_mmap_file_64k_touch | 12.40 us (12.22..13.79) | 12.42 us (12.31..13.10) | 12.43 us (12.28..13.64) |
  | lat_pipe | 4.536 us (4.440..4.837) | 4.508 us (4.488..4.631) | 4.491 us (4.426..5.845) |
  | heap_8alloc_8free, Rust vs C (`perf.py`) | +3.6% (+3.2..+5.0) | +4.2% (+3.2..+6.9) | -15.9% (-19.5..+5.1) |
  | `[LOCKCOST]` global minus raw, cycles per 8+8 | (no line) | 487.5 (486.7..512.0) | 533.1 (532.0..535.0) |

  The lmbench rows of A and B differ by less than 1%, inside the spread of
  each. In C the C twin of `heap_8alloc_8free`, which no variant changes,
  took 186 to 196 cycles instead of about 149 in 6 of 7 boots: moving code around changes
  this row by 25% on its own, much more than any lock could. The
  `[LOCKCOST]` line says that going through the global allocator adds about
  490 cycles per 16 operations, about 30 per operation (call, `pushf`/`cli`/
  `popf`, the locked `fetch_add` and the release store), and that with the
  ticket lock this was 46 cycles per 16 operations less than with the
  test-and-set lock, ranges disjoint. Part of that may be placement as well;
  what the figures show is that the ticket lock costs no more than the old
  lock on one CPU.
- Perf gate (`scripts/bench/perf_gate.sh`'s method: boot test,
  `QEMU_PIN=2`, KVM, judged by `perf.py --max-degradation 5`), A and B
  alternated, 7 boots each: `heap_8alloc_8free` +4.4% (+3.4..+5.8) on `main`
  and +4.0% (+3.4..+4.8) with this change; both pass. The +6% failure seen
  earlier on this host did not reproduce today on either build, so this
  change neither caused nor fixed it; the limit is unchanged. One `main`
  boot ran in the slow mode noted in `PERFORMANCE.md` (C 250 and Rust 265
  cycles), which the per-boot ratio absorbs.
- TCG and CI-equivalent runs, same day (the host was loaded by other QEMU
  runs): the default boot test (`-smp 2`, 90 s) timed out at the virtio
  disk tests after C47 had passed, and so did `main`'s, which needed 101 s
  and 71 s with `--timeout 300` against 79 s and 119 s for this change
  (alternated; the heap stress takes 0.35 s of that under TCG, 3.9 s at
  `-smp 4`). `scripts/ubuntu_busybox.sh --timeout 300` passed (6 of 6, same
  output as Linux); `RUNUX_SMP=1` under KVM passed. `scripts/bench/coverage.sh`
  failed for this change and for `main` alike: in the UEFI boot under tracing
  `[KLOG]` reaches its 3000-tick deadline (`status None`) and the boot then
  hits the 1800 s time-out (2 of 2 runs of this change, 1 of 1 of `main`);
  the BIOS boot failed the same way in 1 of the 2 runs of this change and
  passed in `main`'s run, too few runs to tell a difference. Under tracing the heap stress took 4.5 to 4.8 s
  (BIOS) and 14 to 20 s (UEFI) of guest time, the frame stress 3.2 to 3.5 s
  and 6.6 to 14.6 s.

## Measurements (2026-12-21, QEMU TCG, shared and loaded 8-CPU host)

- `RUNUX_SMP=2 scripts/x86_64_boot_test.sh`: 10 of 10 passed; `RUNUX_SMP=4`:
  10 of 10; `RUNUX_SMP=1`: passed (50 of 50 capabilities).
- Calibrated AP timer counts (divide by 16, 10 ms): 640450 to 651715, which is
  QEMU's 1 GHz local APIC clock; about 3500 to 3700 ticks per AP over a boot.
- Boot time, baseline (before this change) against this change, `-smp 2`,
  same devices as the boot test, QEMU pinned to two host CPUs, alternated
  A/B 7 times each: baseline median 41.6 s (38.5 to 43.1), candidate 41.9 s
  (39.3 to 42.4). The 0.3 s difference is far inside the 4.6 s spread: no
  measurable effect.
- If the AP timer is never started (initial count 0), the boot fails with
  `advancing=false FAIL` and the script reports 0 of 1 APs ticking.

## Lock audit: global state reached from interrupt or trap context

Today mutual exclusion on CPU 0 is "interrupts are masked" (`cpu::irq_save`):
`Semaphore`, `Mutex`, `Channel`, the scheduler and most `Global<T>` users rely
on it. Masking interrupts excludes nothing on another CPU. Only `SpinLock`
(SMP mailbox, bench), `TicketLock` (frames, H6a; kernel heap, H6b) and the
console lock (`serial.rs`) are correct across CPUs.

### Hardware interrupt handlers (`idt::trap_dispatch`, `process::user_trap`, `linux::user_trap`)

| Vector | Runs on | Statics touched | Safe on more CPUs? |
|---|---|---|---|
| 32 (PIT) | CPU 0 | `irq::TICKS` (atomic) | yes |
| 32 | CPU 0 | `deferred::TIMERS` (`Global`, irq-masked) and whatever the expired callbacks touch (tests: `deferred::WORK`, `WORKER`) | no: needs a lock or per-CPU timer wheels |
| 32 | CPU 0 | `sched::SCHED`, `sched::STACKS`, `PREEMPT`, `IDLE` via `sched::on_tick` / `schedule` | no: one run queue, one `current` |
| 32 | CPU 0 | `gdt::TSS` (rsp0), `entry::SYSCALL_KERNEL_RSP`, `entry::FPU_PENDING` via `schedule` | no: these are per-CPU by nature |
| 32 | CPU 0 | `cpu::USER_ROOT`, `USER_CHANGES`, `TABLE_CHANGES`, `PCID` (CR3 switch) | no: PCID 1 ownership is per CPU; needs TLB shootdown |
| 32 from ring 3 | CPU 0 | `process::TABLE` (`preemptions`), `linux::PREEMPTIONS` | `TABLE` no, counter yes |
| 0xF0 (wake IPI) | APs | `smp::LAPIC` (read) | yes |
| mailbox job `smp_job::run` (IF clear, after 0xF0) | APs | `smp_job::SLOTS[cpu]` | yes: atomics, own slot, protocol `kcore::job::step` |
| 0xF1 (AP timer) | APs | `smp::LAPIC`, `smp::APIC_IDS` (read), `smp::TICKS[cpu]` | yes: atomics, own slot |
| 0xFF (spurious) | any | none | yes |
| 0..31 in ring 0 | any | `idt::PROBE_ARMED`, `LAST_FAULT_VECTOR/ADDR/ERROR`, `BREAKPOINT_HITS` | no: one global probe; a fault on one CPU can consume another CPU's armed probe. Needs per-CPU state |
| 0..31 fatal | any | serial `LOG`, `KLOG`, `CONSOLE` | yes (console lock, bounded wait) |

### Traps from ring 3 (`syscall`, `int 0x80`, faults) on CPU 0

These run with interrupts masked and rely on that for exclusion:

- `linux::TABLE`, `START`, `START_FS`, `IO`, `SYSCALLS`; `process::TABLE`, `SAVED`;
- `seccomp::STATE`, `MODE`, `POOL`;
- `random::CRNG`, `netsock::SOCKET`, `linux::syslog::STATE`;
- the user page tables (`uspace`, copy-on-write in `break_cow` / `resolve_write`)
  and `frames::SHARES` (under the frames `SpinLock`, but the page-table edits
  around it are not);
- `entry::SYSCALL_USER_RSP`, `SYSCALL_KERNEL_RSP`, `FPU_PENDING` (single
  globals used by the `syscall` entry stub);
- `cpu::*` PCID bookkeeping on every return to ring 3.

### Written only at boot (CPU 0, before any AP starts)

`idt::IDT`, `gdt::GDT`, `smp::TSC_PER_10MS`, the trampoline page. APs read them
afterwards; they are not changed later.

## What a real SMP scheduler would still need

H5b shows that an AP can do useful work, but only work shaped like the
`smp_job` slot: a pure function of a few numbers, results through atomics,
no page-table change, interrupts masked, one job per CPU at a time and CPU 0
always the one that posts and collects. Since H6a and H6b such a job may
also take frames and heap blocks (`Vec`, `Box`): both allocators are behind
ticket locks and pass a concurrent stress on every CPU. That removes the two
allocators from the list; it does not let a task run on an AP. A general scheduler
that moves tasks between CPUs is still blocked by everything below; in
particular a task cannot run on an AP until items 1, 2, 3 and 5 are done,
because every task switch touches `sched::SCHED`, the TSS, the `syscall`
globals and CR3. Two smaller gaps from H5b itself:

- jobs cannot take input data from memory: passing a buffer needs a rule
  for who owns it while the job runs (a `SpinLock`, or handing over pages
  that no one else maps) and, for user memory, TLB shootdown. G4b
  (`smp_rows.rs`, [G4_OFFLOAD.md](G4_OFFLOAD.md)) does it for kernel buffers
  only: a second slot carries the addresses of a block of rows, and the
  `kcore::job::step` states are the ownership rule (the AP alone writes its
  rows until CPU 0 takes `DONE` back). A user program still cannot hand its
  own memory to an AP;
- a job runs with interrupts masked, so a long job delays the AP's timer
  and cannot be preempted; running jobs with interrupts on needs the
  per-CPU state of item 1 for anything the interrupt handler touches.

What still blocks a multi-CPU scheduler, in the order a task meets it:

1. Per-CPU data reached through GS (or `rdtscp`/`rdpid`): current task, TSS,
   kernel and user `syscall` stacks, `FPU_PENDING`, PCID bookkeeping, probe
   state. Then `entry.rs` must `swapgs` and the `syscall` MSRs must be set on
   each AP.
2. Replace interrupt masking as the lock: `Semaphore`/`Mutex`/`Channel`, the
   run queue, `deferred` timers and work, the process and Linux tables, seccomp,
   CRNG, syslog and socket state each need a `SpinLock` (IRQ-save) or per-CPU
   copies. Lock order and IRQ-safety of every lock written down and tested
   (the chantier names loom for the host-side models).
3. TLB shootdown: an IPI that makes other CPUs `invlpg` or reload CR3 after
   unmapping or changing a page that they may have cached (user tables,
   copy-on-write, `paging::map_page` of kernel memory).
4. A timer per CPU driving preemption (the local APIC timer is running on the
   APs already; CPU 0 still uses the PIT) and reschedule IPIs.
5. User mode on APs: `entry::install` (STAR/LSTAR/SFMASK, EFER.SCE), CR4.PCIDE
   (cleared by the trampoline today) and the FS base per CPU.
6. Run-queue policy: per-CPU queues with load balancing, CPU affinity
   (`sched_getaffinity` is not implemented), and idle CPUs halting.
7. x2APIC support for more than 255 CPUs or firmware that enables it, and more
   than `MAX_CPUS = 4`.
8. Allocator scalability: the heap and the frame allocator are one global
   lock each. At `-smp 4` almost every heap operation of the stress waited
   (93734 to 109638 of 113539) and the stress ran 7 times longer than at
   `-smp 2`. A scheduler that allocates on every CPU will want per-CPU
   caches in front of both (free lists or magazines per CPU, refilled under
   the global lock). The heap is also a fixed 1 MiB static arena that cannot
   grow, and nothing yet frees a heap block allocated on one CPU on another
   CPU except through the global lock (correct, but not cheap).
9. Lock rules written down and checked: today there are three cross-CPU
   locks besides the console (frames, heap: ticket; mailbox: test-and-set),
   none nested in another. Each new lock from item 2 needs its place in an
   order and its IRQ rule (every one so far masks interrupts); nothing checks
   this at run time yet (no lockdep-like debug build), and the host model of
   `kcore::ticket` is an exhaustive interleaving check of the algorithm, not
   loom on the kernel code.
