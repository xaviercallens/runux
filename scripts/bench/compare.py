#!/usr/bin/env python3
"""Tabulates lmbench_lite output from RunuX and Linux serial logs.

compare.py <log-dir> --elf <binary> [--md FILE] [--linux-package P] [--cpu C]

The directory holds <config>-<n>.log files, config one of runux, linux,
linuxoff (Linux with mitigations=off). Fails if any run lacks a row, has a
failed check, or ran a binary whose sha256 differs from <binary>.
"""
import argparse
import hashlib
import platform
import re
import statistics
import subprocess
import sys
from pathlib import Path

CONFIGS = {"runux": "RunuX", "linux": "Linux", "linuxoff": "Linux mitigations=off"}

SYSCALL = ("Linux: Meltdown/Spectre/MDS entry and exit work (see the guest's boot lines below), "
           "seccomp/audit/ptrace hooks, preemptible kernel with locking. RunuX: a seccomp check "
           "(one load and compare without a filter) and none of the rest, but it switches CR3 twice per call (with PCID, where the CPU has it, the TLB is kept).")
PIPE = ("Linux: wait queues and real sleep/wakeup, per-pipe mutex, SMP-safe scheduler (CFS/EEVDF) "
        "with fairness accounting. RunuX: interrupts off instead of locks, one CPU, a blocked "
        "reader polls by yielding in round-robin order, 8 task slots.")
MMAP_LINUX = ("Linux: VMA tree, per-process locks, lazy page tables, TLB shootdown logic, memory "
              "cgroup accounting.")
MMAP = MMAP_LINUX + " RunuX: no demand paging, every page is allocated, zeroed and mapped inside mmap."
FILE_MMAP = (MMAP_LINUX + " For files Linux maps the page cache copy-on-write on first touch (and "
             "fault-around). RunuX: no demand paging; mmap maps every page, copy-on-write from a "
             "small page cache (256 pages) that the first mapping of a page fills.")
BW = ("Both run the same user-mode loop on the same CPU, so this mostly measures hardware. "
      "Linux may back large anonymous buffers with transparent huge pages; RunuX uses 4 KiB pages "
      "only. Tick rate and interrupt work differ (RunuX 100 Hz PIT). Differences between the "
      "columns here have not been explained and should not be credited to either kernel.")
# Applies to every row that enters the kernel.
ENTRY = "Linux: speculative-execution mitigations on every system call, fault and switch. "
NOTES = {
    "lat_syscall_null": SYSCALL.replace(
        "but it switches CR3 twice per call",
        "and getppid is answered on the process's own page tables (no CR3 switch; other calls switch twice)"),
    "lat_syscall_read": SYSCALL + " Linux also goes through VFS permission and LSM checks for read.",
    "lat_syscall_write": SYSCALL + " Linux also goes through VFS permission and LSM checks for write.",
    "lat_pipe": ENTRY + PIPE,
    "lat_ctx_pipe_overhead": "A write and a read with no switch. " + ENTRY + PIPE,
    "lat_ctx_2p_0k": ENTRY + PIPE,
    "lat_ctx_6p_0k": ENTRY + PIPE + " The ring order matches RunuX's round-robin order, which favours it.",
    "lat_proc_fork_exit_wait": ENTRY + (
        "Both copy on write. Linux also duplicates VMAs, credentials, signal handlers and file "
        "tables with reference counting and locks, allocates a kernel stack and task struct, "
        "charges cgroups, and schedules with RCU-deferred teardown. RunuX copies a fixed-size "
        "record and page tables; no threads, no namespaces."),
    "lat_sig_install": ENTRY + ("It also takes the signal-handler lock. RunuX stores into an array with "
                                "interrupts off, after switching CR3 as on every call."),
    "lat_sig_catch": ENTRY + (
        "Linux: siginfo queueing, full extended (AVX) state in the frame, locks. RunuX: a pending "
        "bit and a 512-byte FXSAVE image; no AVX state, no queued signals."),
    "lat_mmap_file_64k": ENTRY + FILE_MMAP + " Without touching, Linux does almost no per-page work.",
    "lat_mmap_file_64k_touch": ENTRY + FILE_MMAP,
    "lat_mmap_anon_1m_touch": ENTRY + MMAP + (" The program writes one word in each of 256 pages: Linux takes "
                                      "a page fault per page, RunuX takes none."),
    **{f"bw_mem_{op}_{size}": BW for op in ("rd", "wr", "cp") for size in ("32k", "16m")},
}


def parse(path):
    run = {"rows": {}, "sha": None, "hz": None, "done": None}
    for line in path.read_text(errors="replace").splitlines():
        if m := re.search(r"LMB sha256 (\w+)", line):
            run["sha"] = m[1]
        elif m := re.search(r"LMB tsc_hz (\d+)", line):
            run["hz"] = int(m[1])
        elif m := re.search(r"LMB done (\d+)", line):
            run["done"] = int(m[1])
        elif m := re.search(r"LMB r (\w+) (ps|MBps) (\d+) (\d+) (\d+) (\d+) (\d+) (\d+) (ok|BAD)", line):
            if m[9] != "ok" or m[1] in run["rows"]:
                sys.exit(f"{path}: failed check or repeated row: {line}")
            values = [int(v) for v in m.groups()[2:7]]
            run["rows"][m[1]] = (m[2], *values)
    return run


def rescale(runs, hz):
    """Convert each run's values from its own calibrated TSC rate to `hz`."""
    for run in runs:
        factor = run["hz"] / hz
        for name, (unit, *values) in run["rows"].items():
            k = 1 / factor if unit == "MBps" else factor
            run["rows"][name] = (unit, *(v * k for v in values))


def show(unit, value):
    if unit == "MBps":
        return f"{value:,.0f}"
    ns = value / 1000
    return f"{ns:,.1f}" if ns < 1000 else f"{ns:,.0f}"


def cell(runs, name):
    """Median of the runs' medians, their range, and the median in-run IQR."""
    unit = runs[0]["rows"][name][0]
    medians = [r["rows"][name][1] for r in runs]
    iqr = statistics.median(r["rows"][name][3] - r["rows"][name][2] for r in runs)
    mid = statistics.median(medians)
    return mid, (f"{show(unit, mid)} [{show(unit, min(medians))}..{show(unit, max(medians))}] "
                 f"iqr {show(unit, iqr)}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("logs", type=Path)
    ap.add_argument("--elf", type=Path, required=True)
    ap.add_argument("--md", type=Path)
    ap.add_argument("--linux-package", default="(unspecified)")
    ap.add_argument("--cpu", default="(unpinned)")
    ap.add_argument("--common-tsc", action="store_true",
                    help="all guests ran on this host's TSC: convert with Linux's rate")
    args = ap.parse_args()

    sha = hashlib.sha256(args.elf.read_bytes()).hexdigest()
    data = {c: [parse(p) for p in sorted(args.logs.glob(f"{c}-*.log"))] for c in CONFIGS}
    data = {c: runs for c, runs in data.items() if runs}
    if "runux" not in data or "linux" not in data:
        sys.exit("need at least one runux and one linux log")
    names = list(data["runux"][0]["rows"])
    for config, runs in data.items():
        for i, run in enumerate(runs, 1):
            if run["sha"] != sha:
                sys.exit(f"{config} run {i}: sha256 {run['sha']} is not {sha}")
            if run["done"] != 0 or list(run["rows"]) != names or set(names) - set(NOTES):
                sys.exit(f"{config} run {i}: incomplete or unexpected rows")

    configs = list(data)
    rates = "\n".join(
        f"- {CONFIGS[c]}: {min(r['hz'] for r in data[c]):,} .. {max(r['hz'] for r in data[c]):,} Hz"
        for c in configs)
    common = statistics.median(r["hz"] for r in data["linux"])
    errors = [r["hz"] / common - 1 for r in data["runux"]]
    if args.common_tsc:
        for runs in data.values():
            rescale(runs, common)
    lines = [
        "| Operation | unit | " + " | ".join(f"{CONFIGS[c]} ({len(data[c])} runs)" for c in configs)
        + " | RunuX vs Linux |",
        "|---|---|" + "---|" * (len(configs) + 1),
    ]
    for name in names:
        unit = data["runux"][0]["rows"][name][0]
        cells = {c: cell(data[c], name) for c in configs}
        ours, theirs = cells["runux"][0], cells["linux"][0]
        if unit == "MBps":
            ratio = f"{ours / theirs:.2f}x the bandwidth"
        else:
            ratio = f"{ours / theirs:.2f}x the time" if theirs else "n/a"
        spans = [[r["rows"][name][1] for r in data[c]] for c in ("runux", "linux")]
        if min(map(max, spans)) >= max(map(min, spans)):
            ratio += " (ranges overlap)"
        lines.append(f"| {name} | {'MB/s' if unit == 'MBps' else 'ns'} | "
                     + " | ".join(cells[c][1] for c in configs) + f" | {ratio} |")
    table = "\n".join(lines)
    print(table)
    if not args.common_tsc and max(map(abs, errors)) > 0.01:
        print(f"WARNING: TSC calibrations differ by {min(errors):+.1%} to {max(errors):+.1%}; "
              "values are not converted (the guests may be on different machines)")
    print(f"sha256 {sha}: identical in all {sum(map(len, data.values()))} runs")
    if not args.md:
        return

    mitigations = []
    for config in configs:
        if config == "runux":
            continue
        log = sorted(args.logs.glob(f"{config}-*.log"))[0].read_text(errors="replace")
        found = [re.sub(r"^.*?\[\s*\d+\.\d+\]\s*", "", line.strip()) for line in log.splitlines()
                 if re.search(r"Spectre|Speculative Store|MDS:|L1TF|Meltdown|page tables isolation|"
                              r"TAA:|MMIO Stale|SRBDS|GDS:|[Mm]itigations?:|Linux version", line)]
        mitigations.append(f"**{CONFIGS[config]}**\n\n```\n" + "\n".join(found) + "\n```")
    cpu_model = next((l.split(":", 1)[1].strip() for l in Path("/proc/cpuinfo").read_text().splitlines()
                      if l.startswith("model name")), "unknown")
    qemu = subprocess.run(["qemu-system-x86_64", "--version"], capture_output=True, text=True,
                          check=True).stdout.splitlines()[0]
    notes = "\n".join(f"| {n} | {NOTES[n]} |" for n in names)
    args.md.write_text(f"""# RunuX and Linux on the same benchmark binary

Generated by `scripts/bench/compare.py`; regenerate with
`scripts/bench/linux_compare.sh`. Do not edit the numbers by hand.

**A lower time here does not make RunuX the better kernel.** RunuX does far
less work per operation. The last table says what is missing, row by row.

## What was run

- `bench/user/lmbench_lite.c`, **lmbench-style, not lmbench**. Ubuntu's `lmbench`
  package ships programs built against libc, which RunuX cannot load, and this
  program was written from lmbench's methods; no lmbench source is in it.
  Its numbers are not comparable with published lmbench results.
- One binary for every column, sha256 `{sha}`,
  printed by the program itself from inside each guest.
- Host: {cpu_model}, Linux {platform.release()}; {qemu}.
- Guests: `-enable-kvm -cpu host -smp 2 -m 512`, same devices, QEMU pinned with
  `taskset` to host CPU {args.cpu} (both vCPUs share it). The host was not isolated
  or idle-controlled, and its CPU frequency was not fixed.
- Linux: `{args.linux_package}`, a minimal initramfs with the binary as `/init`,
  `isolcpus=1` so that all processes share CPU 0 as they do on RunuX.
- RunuX: the release kernel, the benchmark embedded in it, run after its boot
  tests when the command line says `lmbench`.

## Results

Each cell: median of the runs' medians [lowest..highest run median], then `iqr`,
the median over runs of the in-run interquartile range (11 repetitions, each at
least 10 ms). Latencies in ns (lower is better), bandwidth in MB/s (10^6 bytes,
higher is better). `lat_pipe` is a round trip; `lat_ctx` is per switch with the
pipe overhead subtracted (add `lat_ctx_pipe_overhead` for the whole hop: the
subtraction makes a small difference in hop time look like a large ratio). A range that overlaps between columns is not a
difference.

{table}

Calibrated `rdtsc` rate that each guest reported:

{rates}

All guests read the same host TSC, so every value above is converted with the
median Linux rate, {common:,.0f} Hz. **RunuX's own calibration differs from it by
{min(errors):+.1%} to {max(errors):+.1%}**: that is an error in RunuX's clock
(the shortest of five 10 ms PIT intervals at boot), and times a program measures with its
`clock_gettime` are off by the same fraction.

## Checks

Every operation's result is verified in the program (return values, bytes
passed around rings, exit statuses, handler counts, page contents, sums of
read, written and copied buffers). A failed check, a missing row or a different
binary makes `compare.py` fail.

## What Linux does that RunuX does not

| Operation | Difference |
|---|---|
{notes}

## Mitigations the Linux guest reported

{chr(10).join(mitigations)}

RunuX applies no speculative-execution mitigation at all.

## Not covered

No multi-CPU measurement, no I/O, no network, no `exec`, no working-set sizes
in `lat_ctx`, one machine. Nothing here was measured on Compute Engine
(`scripts/gce/linux_compare_gce.sh` exists but has not been run).
""")
    print(f"wrote {args.md}")


if __name__ == "__main__":
    main()
