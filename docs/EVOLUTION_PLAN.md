# Toward a Rust Linux, and RunuX inside Ubuntu

> Remplacé par `ROADMAP.md` et les fichiers `docs/CHANTIER_*.md` ; gardé pour l'analyse et les sources.

Written 2026-12-20. A step is done only when its command passes.

## What the literature says

Panter and Eisty, *Rusty Linux: Advances in Rust for Linux Kernel Development*
(ESEM 2024, [arXiv:2407.18431v2](https://arxiv.org/html/2407.18431v2)), a review
of 28 papers. It does not discuss Ubuntu.

- Three routes: a new kernel in Rust, Rust added piece by piece to Linux, and
  porting existing C kernels.
- Reported cost: a Rust OOM component added 0.7% (same interface as C) to 3%
  (encapsulated); a Rust UDP driver was slightly slower than C.
- Obstacles: C interoperability, soundness (`static mut`, aliasing), panics,
  binary size, missing tooling.
- Its conclusion: promising, still nascent; interoperability and performance
  are the open problems.

## Two tracks

RunuX is a new kernel: it cannot be "part of" Ubuntu's kernel. So:

### Track A: RunuX runs Ubuntu programs

| Step | Done when | State |
|---|---|---|
| A1 static glibc program | `scripts/ubuntu_busybox.sh` | 3 of 3 |
| A2 files and processes | busybox `ls`, pipelines, child programs: `clone`, `stat`, directory calls, `getcwd` | open |
| A3 a root filesystem | Ubuntu files read from a read-only ext4 disk | open |
| A4 dynamic programs | Ubuntu's `/bin/true`, then `dash`, through `ld-linux` | open |
| A5 threads | `clone` with shared memory and `futex` | open |
| A6 an init and a shell | interactive Ubuntu shell on the serial console | open |
| A7 services and network | TCP, then a small server answering the host | open |

systemd and a desktop are beyond this plan.

### Track B: Rust inside Ubuntu's Linux kernel

Ubuntu 26.04's kernel is built with `CONFIG_RUST=y`; the bindings are in
`linux-lib-rust-$(uname -r)`.

| Step | Done when | State |
|---|---|---|
| B1 toolchain | a Rust "hello" module loads in a VM running Ubuntu's kernel | open |
| B2 shared logic | a `kcore` module (no kernel dependency) used by both RunuX and a Linux module | open |
| B3 measured component | one Rust driver against its C equivalent, same VM, 5 runs, overhead reported | open |
| B4 packaging | DKMS package that builds on the current Ubuntu kernel | open |

Modules are tried in a VM first, never on a working machine.

## Order

A2, B1, B2, then A3 and B3. `kcore` is the bridge: host-tested, safe Rust that
both kernels can use.

## What is taken from xavuntu-AIRustLinux, and what is not

Taken as input ([repository](https://github.com/xaviercallens/xavuntu-AIRustLinux),
last commit 2026-10-03): the goal of an Ubuntu userspace on a Rust kernel, and
its roadmap's rule that every milestone is measured by a script.

Not taken: its Ubuntu parity and speed figures. In
`scripts/run_xavuntu_dual_kernel_gcp_benchmark.py` the RunuX latencies are
constants in the source (for example `xavuntu_getpid_us = 0.085`), and in
`scripts/test_gcp_spot_ubuntu_runux_boot.py` the parity of 1.0 and the status
are written literally; both run on Ubuntu's Linux kernel, not on RunuX. They
should be retracted or replaced by measurements. The measured figures here are
about three times Linux for a system call (`docs/LINUX_GAP.md`).
