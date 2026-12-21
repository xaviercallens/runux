# What is missing for a Linux-compatible kernel and system

From a source review by five parallel agents on 2026-12-20 (nothing was run for
the review itself). Sizes are rough.

## Latency ladder

Goal: RunuX time over Linux time (`mitigations=off`), in steps 1.10, 1.05,
1.00, 0.95, 0.90. A step counts only over 5 boots with every check passing.

| Row | Now | First step (1.10) | State |
|---|---|---|---|
| getppid / `lat_syscall_null` | 0.71x (148 ns against 209 ns) | 230 ns | all five steps reached (5 boots, `scripts/bench/linux_compare.sh`) |
| `lat_mmap_file_64k` | 0.98x (was 3.7x) | 5.1 us | 1.10 and 1.05 reached; 1.00 within noise |

Done for `null`, each measured separately (A/B, alternating boots pinned to
one host CPU, 7 or 8 per side; medians with the range of the boot medians):

1. **FPU save only when needed.** The system call entry no longer runs
   FXSAVE/FXRSTOR. The kernel is soft-float, so the registers stay live; the
   trap's area is filled on demand by fork, execve, signal delivery and
   sigreturn, and by the scheduler before a switch. One test per path
   (switch, fork, signal entry and sigreturn, execve); removing either save
   makes them fail. `null` 666 [661..678] -> 543 [540..582] ns, `read` -13%,
   `write` -17%, `lat_pipe` -7%. `lat_ctx_*` rose 11-17%, but that row is the
   hop minus `lat_ctx_pipe_overhead`, which fell more: the whole 2-process
   hop went from 2,391 to 2,231 ns.
2. **rdtsc per section** (getppid, cycles, each section including one
   rdtsc): CR3 load to the kernel tables 328 and back 403, the seccomp check
   402 (likely the cost of the preceding CR3 load), counter 193, dispatch
   133, signal check 147, return checks 130, the rest under 120.
   **getpid, getppid and the id calls are now answered on the process's own
   page tables**: they touch only the kernel image, which every address
   space maps. The full path still runs when seccomp is on, a signal is
   deliverable, or the return checks fail. `null` 540 [538..638] ->
   147 [146..161] ns; every other row within 1.2%, ranges overlapping
   (testing the call number first was needed: without it `write`,
   `lat_pipe` and `lat_sig_install` were 4-6% slower).

Left: `read` and `write` (2.5x and 2.4x `mitigations=off`) still pay both
CR3 loads, since they touch memory the process's tables shadow (above
4 MiB); avoiding that needs the kernel's memory mapped outside the user
range. Locked atomics and the repeated interrupt save/restore around the
process table remain on the full path.

Then:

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
`socket` accepts `SOCK_CLOEXEC` (Rust's `std::net::UdpSocket` sets it) and
refuses `SOCK_NONBLOCK`; `scripts/h3_sweep.sh` runs a Rust worker on it (H3).
`setsockopt` accepts `SO_RCVTIMEO` only (Rust's `set_read_timeout`): `recvfrom`
then returns `EAGAIN` after that time, which lets a client retry lost
datagrams (G4, `scripts/g4_offload.sh`, [G4_OFFLOAD.md](G4_OFFLOAD.md)).
