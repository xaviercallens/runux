#!/usr/bin/env python3
"""Score a RunuX serial log against the capability benchmark (docs/BENCHMARK.md).

Reads the `[CAP] Cxx PASS|FAIL name` lines the kernel prints during its test
run. A capability that is missing from the log counts as not passed. Writes a
markdown scorecard and/or a JSON record, and exits 0 only when the score meets
the target (default 60%).

Usage:
  score.py --log serial.log [--env qemu-bios] [--md out.md] [--json out.json]
           [--target 60]
"""

import argparse
import datetime as dt
import json
import re
import sys
from pathlib import Path

# The benchmark catalogue. Keep in sync with kernel/x86_64/src/tests.rs and
# docs/BENCHMARK.md (the scorer warns when the kernel reports an unknown id).
CATALOGUE = [
    ("C01", "multiboot2_handoff", "Boot handoff (Linux: arch/x86/boot, Multiboot2 info)"),
    ("C02", "serial_uart_loopback", "Early console (Linux: drivers/tty/serial/8250)"),
    ("C03", "cpu_identification", "CPU feature detection (Linux: arch/x86/kernel/cpu)"),
    ("C04", "memory_map_parsing", "Firmware memory map (Linux: arch/x86/kernel/e820.c)"),
    ("C05", "physical_frame_allocator", "Page allocator (Linux: mm/page_alloc.c)"),
    ("C06", "kernel_heap", "Kernel object allocator (Linux: mm/slub.c)"),
    ("C07", "paging_map_new_page", "Page-table management (Linux: arch/x86/mm/pgtable.c)"),
    ("C08", "segment_registers", "Segmentation / GDT state (Linux: arch/x86/kernel/cpu/common.c)"),
    ("C09", "idt_breakpoint_roundtrip", "Trap entry and return (Linux: arch/x86/entry)"),
    ("C10", "page_fault_handler", "Page-fault exception path (Linux: arch/x86/mm/fault.c)"),
    ("C11", "pit_timer_interrupt", "Timer interrupt (Linux: kernel/time, arch/x86/kernel/i8259.c)"),
    ("C12", "context_switch_state", "Context switch (Linux: arch/x86/entry/entry_64.S switch_to)"),
    ("C13", "round_robin_scheduler", "Scheduler fairness (Linux: kernel/sched)"),
    ("C14", "syscall_int80_dispatch", "System-call dispatch (Linux: arch/x86/entry/syscall_32.c)"),
    ("C15", "pci_config_enumeration", "PCI bus enumeration (Linux: drivers/pci/probe.c)"),
    ("C16", "heap_stress_1000_cycles", "Allocator under churn (Linux: kselftest/mm style)"),
    ("C17", "fpu_sse_enabled", "FPU/SSE state (Linux: arch/x86/kernel/fpu)"),
    ("C18", "bootloader_identity_tag", "Bootloader handoff metadata (Linux: boot_params / Multiboot2 tags)"),
]

CAP_LINE = re.compile(r"\[CAP\] (C\d{2}) (PASS|FAIL) (\S+)")


def parse(log_text: str):
    results = {}
    unknown = []
    for match in CAP_LINE.finditer(log_text):
        cap_id, status, _name = match.groups()
        if cap_id not in {c[0] for c in CATALOGUE}:
            unknown.append(cap_id)
            continue
        results[cap_id] = status == "PASS"
    return results, unknown


def build_record(env: str, log_path: Path):
    text = log_path.read_text(errors="replace")
    results, unknown = parse(text)
    completed = "[SUCCESS] RunuX x86_64 kernel finished its test run" in text
    rows = []
    for cap_id, name, reference in CATALOGUE:
        if cap_id not in results:
            status = "NOT RUN"
        else:
            status = "PASS" if results[cap_id] else "FAIL"
        rows.append({"id": cap_id, "name": name, "reference": reference, "status": status})
    passed = sum(1 for r in rows if r["status"] == "PASS")
    total = len(CATALOGUE)
    return {
        "env": env,
        "log": str(log_path),
        "generated": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
        "completed_run": completed,
        "passed": passed,
        "total": total,
        "percent": round(100.0 * passed / total, 1),
        "capabilities": rows,
        "unknown_ids": unknown,
    }


def to_markdown(record: dict, target: float) -> str:
    verdict = "MEETS" if record["percent"] >= target else "BELOW"
    lines = [
        f"# RunuX capability scorecard: {record['percent']}% ({record['passed']}/{record['total']})",
        "",
        f"- Environment: `{record['env']}`",
        f"- Generated: {record['generated']}",
        f"- Test run completed: {'yes' if record['completed_run'] else 'no'}",
        f"- Target: {target:.0f}% -> **{verdict}** target",
        "",
        "| ID | Capability | Status | Reference subsystem |",
        "|---|---|---|---|",
    ]
    for r in record["capabilities"]:
        lines.append(f"| {r['id']} | {r['name']} | {r['status']} | {r['reference']} |")
    if record["unknown_ids"]:
        lines += ["", f"Unknown capability ids in log: {', '.join(sorted(set(record['unknown_ids'])))}"]
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--log", required=True, type=Path)
    ap.add_argument("--env", default="unknown")
    ap.add_argument("--md", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--target", type=float, default=60.0)
    args = ap.parse_args()

    record = build_record(args.env, args.log)
    md = to_markdown(record, args.target)
    print(md)
    if args.md:
        args.md.parent.mkdir(parents=True, exist_ok=True)
        args.md.write_text(md)
    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(record, indent=2) + "\n")
    return 0 if record["percent"] >= args.target and record["completed_run"] else 1


if __name__ == "__main__":
    sys.exit(main())
