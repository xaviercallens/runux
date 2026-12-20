#!/usr/bin/env python3
"""Compare the Rust hot paths with their C twins from a RunuX serial log.

Exit 0 only if every operation is at most --max-degradation percent slower in
Rust than in C (ratio of medians). See docs/PERFORMANCE.md.
"""
import argparse
import math
import pathlib
import re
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
    ap.add_argument("--log", required=True)
    ap.add_argument("--env", default="local")
    ap.add_argument("--md")
    ap.add_argument("--max-degradation", type=float, default=10.0)
    args = ap.parse_args()

    text = pathlib.Path(args.log).read_text(errors="replace")
    rows = {m[1]: [int(v) / 1000 for v in m.groups()[1:]] for m in LINE.finditer(text)}
    missing = [n for n in EXPECTED if n not in rows]

    out = [
        f"# Rust vs C, like for like ({args.env})",
        "",
        "Median cycles per operation, 201 short samples; brackets give the ~95% interval of the median.",
        "Positive difference means Rust is slower.",
        "",
        "| Operation | C (gcc -O2) | RunuX Rust | Difference | Within limit |",
        "|---|---|---|---|---|",
    ]
    ratios, worst = [], None
    for name, (c, cl, ch, r, rl, rh) in rows.items():
        diff = (r / c - 1) * 100
        ratios.append(r / c)
        worst = diff if worst is None else max(worst, diff)
        verdict = "yes" if diff <= args.max_degradation else "**NO**"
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
