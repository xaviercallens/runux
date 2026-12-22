#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Collects the files experiment.sh wrote into results.json and prints a
Markdown summary. Medians over boots of the per-boot medians, with the range
of the per-boot medians; says when the ranges of the CPU and TPU servers
overlap (noise as large as the difference)."""
from __future__ import annotations

import argparse
import json
import os
import re
import statistics


def fields(line: str) -> dict[str, str]:
    return dict(re.findall(r"(\w+)=([^\s]+)", line))


def read(path: str) -> str:
    try:
        return open(path, errors="replace").read()
    except OSError:
        return ""


def stat(v: list[float]) -> dict | None:
    if not v:
        return None
    return {"median": statistics.median(v), "min": min(v), "max": max(v), "n": len(v)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--boots", type=int, required=True)
    ap.add_argument("--accel", required=True)
    ap.add_argument("--large", required=True)
    ap.add_argument("--tpu-server", type=int, required=True)
    ap.add_argument("--failed", type=int, required=True)
    a = ap.parse_args()
    out = a.out

    def load_json(name: str) -> dict | None:
        p = os.path.join(out, name)
        return json.load(open(p)) if os.path.exists(p) else None

    res: dict = {
        "env": load_json("env.json"),
        "selfcheck": load_json("selfcheck.json"),
        "source": read(os.path.join(out, "SOURCE.txt")).strip(),
        "accel_offload_boots": a.accel,
        "default_boots": {},
        "offload_boots": [],
        "summary": {},
        "failed": bool(a.failed),
    }
    for name in ["default_tcg", "default_kvm"]:
        if os.path.exists(os.path.join(out, f"{name}.status")):
            log = read(os.path.join(out, f"{name}.log"))
            res["default_boots"][name] = {
                "exit": int(read(os.path.join(out, f"{name}.status")).strip()),
                "seconds": float(read(os.path.join(out, f"{name}.seconds")).strip() or "nan"),
                "summary_line": next((l for l in log.splitlines() if l.startswith("[SUMMARY]")), None),
                "pass": "PASS: RunuX boots" in log,
            }
    servers = ["cpu"] + (["tpu"] if a.tpu_server else [])
    for i in range(1, a.boots + 1):
        for s in servers:
            name = f"{s}{i}"
            log = read(os.path.join(out, f"{name}.log"))
            verdict = read(os.path.join(out, f"{name}.verdict")).strip()
            if not log and not verdict:
                continue
            bench = [fields(l) for l in log.splitlines() if l.startswith("G4B BENCH")]
            computed = [fields(l) for l in read(os.path.join(out, f"{name}.server")).splitlines()
                        if l.startswith("offload-server: computed")]
            loads = [float(l.split()[0]) for l in read(os.path.join(out, f"{name}.load")).splitlines() if l.strip()]
            res["offload_boots"].append({
                "name": name, "server": s, "order": len(res["offload_boots"]),
                "verdict": verdict,
                "done": next((l for l in log.splitlines() if l.startswith("G4 DONE")), None),
                "ping": next((fields(l) for l in log.splitlines() if l.startswith("G4 PING")), None),
                "bench": bench, "server_computed": computed, "load_1min": loads,
            })
    shapes = [f"{d}x{d}x{d}" for d in a.large.split(":")]
    lines = ["| shape | server | boots | local µs | offload µs | server compute µs | offload / local |", "|---|---|---|---|---|---|---|"]
    for shape in shapes:
        res["summary"][shape] = {}
        for s in servers:
            boots = [b for b in res["offload_boots"] if b["server"] == s and b["verdict"] == "exact"]
            loc, off, comp, ratio = [], [], [], []
            for b in boots:
                row = next((r for r in b["bench"] if r.get("shape") == shape), None)
                if row is None:
                    continue
                loc.append(float(row["local_us_median"]))
                off.append(float(row["offload_us_median"]))
                ratio.append(off[-1] / loc[-1])
                c = [float(x["us"]) for x in b["server_computed"] if x.get("shape") == shape and "us" in x]
                if c:
                    comp.append(statistics.median(c))
            res["summary"][shape][s] = {"local_us": stat(loc), "offload_us": stat(off),
                                        "server_compute_us": stat(comp), "offload_over_local": stat(ratio)}
            f = lambda st, d=1: "-" if not st else f"{st['median']:.{d}f} ({st['min']:.{d}f}-{st['max']:.{d}f})"
            r = res["summary"][shape][s]
            lines.append(f"| {shape} | {s} | {len(boots)} | {f(r['local_us'])} | {f(r['offload_us'])} "
                         f"| {f(r['server_compute_us'])} | {f(r['offload_over_local'], 2)} |")
        if a.tpu_server:
            c, t = res["summary"][shape]["cpu"]["offload_us"], res["summary"][shape]["tpu"]["offload_us"]
            if c and t:
                overlap = not (c["max"] < t["min"] or t["max"] < c["min"])
                res["summary"][shape]["cpu_tpu_ranges_overlap"] = overlap
                if overlap:
                    lines.append(f"| {shape} | note | | | ranges of CPU and TPU offload overlap: noise as large as the difference | | |")
    json.dump(res, open(os.path.join(out, "results.json"), "w"), indent=2)
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
