# What is missing for a Linux-compatible kernel and system

From a source review by five parallel agents on 2026-12-20 (nothing was run for
the review itself). Sizes are rough.

## Latency ladder

Goal: RunuX time over Linux time (`mitigations=off`), in steps 1.10, 1.05,
1.00, 0.95, 0.90. A step counts only over 5 boots with every check passing.

| Row | Now | First step (1.10) | State |
|---|---|---|---|
| getppid / `lat_syscall_null` | 3.1x | 245 ns | not reached |
| `lat_mmap_file_64k` | 0.98x (was 3.7x) | 5.1 us | 1.10 and 1.05 reached; 1.00 within noise |

Proposed, in order, each measured separately:

1. **FPU save at task switch, not on every system call.** Measured: skipping
   the save takes `null` from 682 to 556 ns, but corrupts registers (two tests
   fail), so the save must move to the scheduler, signal, fork and exec paths.
2. Profile the rest with `rdtsc` per section; the review's estimates do not
   explain the whole gap. Candidates: two CR3 writes, repeated interrupt
   save/restore around the process table, locked atomics.
3. **`mmap`: a small page cache** so that a file page is shared, mapped
   copy-on-write, instead of zeroed and copied on every call. Done
   (`kcore::pagecache`, `kernel/x86_64/src/linux/pagecache.rs`). Measured
   on one pinned host CPU under KVM, `lat_mmap_file_64k` medians: before
   17,497 ns [17,156..21,039] and after 4,235 ns [4,201..4,421], 8 boots
   each alternated. Then 5 alternated pairs against Linux 7.0
   `mitigations=off`: RunuX 4,385 ns [4,232..5,143], Linux 4,480 ns
   [4,386..4,883], ratio 0.98x; the per-pair ratios run from 0.95 to 1.05,
   so parity is not resolved either way. Against Linux with mitigations:
   6,457 ns, 0.66x. `lat_mmap_file_64k_touch` went from 25,881 to
   12,771 ns. The mapping is still eager: every page is mapped in `mmap`.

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
`echo`, `uname -a`, shell arithmetic, shell redirections (`>`, `<`, `1>&2`,
through `fcntl` and `dup2`, with a subshell made by `clone`) and a line of
directory applets (compared with the same line run on Linux) pass (5 of 5).
Several calls still return `ENOSYS` and are tolerated: `set_robust_list`,
`rseq`, `prlimit64`, `readlinkat`, `rt_sigprocmask`, `time`. `getrandom` and
`getcwd` are provided; `prctl` answers only the seccomp and no_new_privs
options (`PR_{GET,SET}_SECCOMP`, `PR_{GET,SET}_NO_NEW_PRIVS`) and refuses the
others with `EINVAL`. `clone` is accepted only with the flags of a C library's
`fork()`. Missing next: other programs than busybox in the filesystem (for
`ls`, pipelines and child programs).

## Network today

`kcore::udp` and `kernel/x86_64/src/netsock.rs`: ARP replies and one IPv4 UDP
socket at 10.0.2.15, polled. `scripts/bench/dual_run.sh` runs the same server
(`bench/user/udp_server.c`) in both VMs and queries them in parallel: 6 of 6
replies identical; round trip about 991 us (RunuX) against 315 us (Linux).
