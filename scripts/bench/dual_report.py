#!/usr/bin/env python3
"""Compare the logs of scripts/bench/dual_run.sh.

Functionality: every selftest must have the same result on both kernels.
Performance: median of the per-boot medians; a row is won when RunuX is at
least 5% better and the two ranges do not overlap.

Exit 0 only if functionality matches and every benchmark row verified on both.
"""

import argparse
import re
import statistics
import sys
from pathlib import Path

CHECK = re.compile(r"^KST (ok|not ok) \d+ (\w+)", re.M)
ROW = re.compile(r"LMB r (\w+) (ps|MBps) (\d+) .* (ok|BAD)\s*$", re.M)
MARGIN = 0.05


def checks(path: Path) -> dict[str, str]:
    return {name: res for res, name in CHECK.findall(path.read_text(errors="replace"))}


def rows(paths: list[Path]) -> tuple[dict[str, list[int]], dict[str, str], set[str]]:
    values: dict[str, list[int]] = {}
    units: dict[str, str] = {}
    bad: set[str] = set()
    for path in paths:
        for name, unit, median, result in ROW.findall(path.read_text(errors="replace")):
            values.setdefault(name, []).append(int(median))
            units[name] = unit
            if result != "ok":
                bad.add(name)
    return values, units, bad


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("out", type=Path)
    ap.add_argument("--md", type=Path)
    args = ap.parse_args()

    linux = checks(args.out / "linux-selftest.log")
    runux_logs = sorted(args.out.glob("runux-[0-9]*.log"))
    runux = [checks(p) for p in runux_logs]
    names = sorted(set(linux).union(*runux))
    differ = [n for n in names if any(r.get(n) != linux.get(n) for r in runux) or linux.get(n) != "ok"]
    out = ["# Dual run: RunuX and Linux (mitigations=off), two KVM VMs in parallel", ""]
    out += ["## Functionality", "", f"{len(names) - len(differ)} of {len(names)} selftests pass on both."]
    out += [f"- differs: {n}" for n in differ]

    r_vals, units, r_bad = rows(runux_logs)
    l_vals, _, l_bad = rows(sorted(args.out.glob("linux-[0-9]*.log")))
    out += ["", "## Performance", "", "| Row | unit | RunuX | Linux | RunuX vs Linux | Won |", "|---|---|---|---|---|---|"]
    won = 0
    for name in sorted(set(r_vals) & set(l_vals)):
        r, l = r_vals[name], l_vals[name]
        mr, ml = statistics.median(r), statistics.median(l)
        higher = units[name] == "MBps"
        ratio = mr / ml
        apart = min(r) > max(l) if higher else max(r) < min(l)
        win = apart and (ratio >= 1 + MARGIN if higher else ratio <= 1 - MARGIN)
        won += win
        scale, unit = (1, "MB/s") if higher else (1000, "ns")
        out.append(
            f"| {name} | {unit} | {mr / scale:,.0f} | {ml / scale:,.0f} | "
            f"{ratio:.2f}x {'bandwidth' if higher else 'time'} | {'yes' if win else 'no'} |"
        )
    total = len(set(r_vals) & set(l_vals))
    broken = sorted(r_bad | l_bad | (set(r_vals) ^ set(l_vals)))
    out += ["", f"Rows won: {won} of {total}, over {len(runux_logs)} boots per side."]
    out += [f"- failed or missing on one side: {n}" for n in broken]

    text = "\n".join(out) + "\n"
    print(text)
    if args.md:
        args.md.write_text(text)
    return 0 if names and total and not differ and not broken else 1


if __name__ == "__main__":
    sys.exit(main())
