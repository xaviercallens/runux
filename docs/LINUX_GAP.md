# What is missing for a Linux-compatible kernel and system

From a source review by five parallel agents on 2026-12-20 (nothing was run for
the review itself). Sizes are rough.

## Latency ladder

Goal: RunuX time over Linux time (`mitigations=off`), in steps 1.10, 1.05,
1.00, 0.95, 0.90. A step counts only over 5 boots with every check passing.

| Row | Now | First step (1.10) | State |
|---|---|---|---|
| getppid / `lat_syscall_null` | 3.1x | 245 ns | not reached |
| `lat_mmap_file_64k` | 3.7x | 5.1 us | not reached |

Proposed, in order, each measured separately:

1. **FPU save at task switch, not on every system call.** Measured: skipping
   the save takes `null` from 682 to 556 ns, but corrupts registers (two tests
   fail), so the save must move to the scheduler, signal, fork and exec paths.
2. Profile the rest with `rdtsc` per section; the review's estimates do not
   explain the whole gap. Candidates: two CR3 writes, repeated interrupt
   save/restore around the process table, locked atomics.
3. **`mmap`: a small page cache** so that a file page is shared, mapped
   copy-on-write, instead of zeroed and copied on every call.

Reaching parity is not established to be possible with these.

## Gaps

| Area | Missing | Size |
|---|---|---|
| Programs | `arch_prctl` and TLS, full auxiliary vector, `brk`, `mprotect`, `writev`, `stat`, directory calls | medium |
| Threads | `clone` with shared memory, `futex`, user processes on more than CPU 0 | large |
| Network | TCP, routing, interrupts, more than one socket, `poll`/`epoll` | large |
| Files | on-disk filesystem, permissions, a VFS layer | large |
| System | users and capabilities, init, `/proc`, `/dev` | large |
| Real programs | static musl or busybox first, dynamic loading later | medium, then large |

## Ubuntu programs today

`scripts/ubuntu_busybox.sh` downloads Ubuntu's `busybox-static` and runs it unmodified:
`echo`, `uname -a` and shell arithmetic pass (3 of 3). Seven calls still return
`ENOSYS` and are tolerated: `set_robust_list`, `rseq`, `prlimit64`, `getrandom`,
`readlinkat`, `prctl`, `getcwd`. Missing next: `clone`, `stat` and directory
calls (for `ls`, pipelines and child programs).

## Network today

`kcore::udp` and `kernel/x86_64/src/netsock.rs`: ARP replies and one IPv4 UDP
socket at 10.0.2.15, polled. `scripts/bench/dual_run.sh` runs the same server
(`bench/user/udp_server.c`) in both VMs and queries them in parallel: 6 of 6
replies identical; round trip about 991 us (RunuX) against 315 us (Linux).
