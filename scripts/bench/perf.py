#!/usr/bin/env python3
"""Compare the Rust hot paths with their C twins from a RunuX serial log.

Exit 0 only if every operation is at most --max-degradation percent slower in
Rust than in C (ratio of medians). With several --log files (one per boot), the
verdict of an operation is the median of its per-boot differences, and an
operation missing from any boot fails. See docs/PERFORMANCE.md.
"""
import argparse
import math
import pathlib
import re
import statistics
import sys

LINE = re.compile(
    r"\[BENCH\] (\w+) c=(\d+) c_lo=(\d+) c_hi=(\d+) rust=(\d+) rust_lo=(\d+) rust_hi=(\d+)"
)
EXPECTED = (
    "frame_alloc_free",
    "heap_8alloc_8free",
    "queue_2push_2pop",
    "page_map_unmap",
    "mem_read_64k",
    "spinlock_lock_unlock",
)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--log", required=True, nargs="+", help="one serial log per boot")
    ap.add_argument("--env", default="local")
    ap.add_argument("--md")
    ap.add_argument("--max-degradation", type=float, default=10.0)
    args = ap.parse_args()

    boots = []
    for log in args.log:
        text = pathlib.Path(log).read_text(errors="replace")
        boots.append({m[1]: [int(v) / 1000 for v in m.groups()[1:]] for m in LINE.finditer(text)})
    missing = [n for n in EXPECTED if any(n not in b for b in boots)]
    names = list(dict.fromkeys(n for b in boots for n in b))
    several = len(boots) > 1

    out = [f"# Rust vs C, like for like ({args.env})", ""]
    if several:
        out += [
            f"{len(boots)} boots. Per boot: median cycles per operation over 201 short samples.",
            "Columns give the median over boots; the difference is the median of the",
            "per-boot differences (positive means Rust is slower), with its range.",
            "",
            "| Operation | C (gcc -O2) | RunuX Rust | Difference | Range over boots | Within limit |",
            "|---|---|---|---|---|---|",
        ]
    else:
        out += [
            "Median cycles per operation, 201 short samples; brackets give the ~95% interval of the median.",
            "Positive difference means Rust is slower.",
            "",
            "| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |",
            "|---|---|---|---|---|",
        ]
    ratios, worst = [], None
    for name in names:
        runs = [b[name] for b in boots if name in b]
        per_boot = [r[3] / r[0] for r in runs]
        ratio = statistics.median(per_boot)
        diff = (ratio - 1) * 100
        ratios.append(ratio)
        worst = diff if worst is None else max(worst, diff)
        verdict = "yes" if diff <= args.max_degradation else "**NO**"
        if several:
            c = statistics.median(r[0] for r in runs)
            r = statistics.median(r[3] for r in runs)
            out.append(
                f"| {name} | {c:.1f} | {r:.1f} | {diff:+.1f}% "
                f"| {(min(per_boot) - 1) * 100:+.1f}% to {(max(per_boot) - 1) * 100:+.1f}% | {verdict} |"
            )
        else:
            c, cl, ch, r, rl, rh = runs[0]
            out.append(
                f"| {name} | {c:.1f} [{cl:.1f}, {ch:.1f}] | {r:.1f} [{rl:.1f}, {rh:.1f}] "
                f"| {diff:+.1f}% | {verdict} |"
            )
    ok = not missing and worst is not None and worst <= args.max_degradation
    if ratios:
        geo = (math.prod(ratios) ** (1 / len(ratios)) - 1) * 100
        out += ["", f"Geometric mean: {geo:+.1f}%. Worst: {worst:+.1f}%. "
                    f"Limit: +{args.max_degradation:.0f}% per operation. "
                    f"**{'PASS' if ok else 'FAIL'}**"]
    if missing:
        out += ["", f"Missing from log (counts as failure): {', '.join(missing)}"]
    report = "\n".join(out) + "\n"
    print(report)
    if args.md:
        pathlib.Path(args.md).write_text(report)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
