#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Summary of the resident-model stage of experiment.sh: reads the manifest
(one line per boot: name, shape L:K:M, server cpu, tpu or jax-cpu, input
seed) and each
boot's files (NAME.log guest output, NAME.server, NAME.ref reference check,
NAME.verdict), writes resident.json and prints a Markdown table.

Usage: resident_summary.py --out DIR --manifest FILE
Medians are over the chains of a boot, then over boots (range of the
per-boot medians in brackets). Exit status 0 if every boot was exact.
"""

from __future__ import annotations

import argparse
import json
import re
import statistics
import sys
from pathlib import Path


def fields(line: str) -> dict[str, str]:
    return dict(re.findall(r"(\w+)=(\S+)", line))


def tagged(text: str, tag: str) -> list[dict[str, str]]:
    out = []
    for line in text.splitlines():
        at = line.find(tag)
        if at >= 0:
            out.append(fields(line[at + len(tag):]))
    return out


def med(v: list[float]) -> float | None:
    return statistics.median(v) if v else None


def boot_record(out: Path, name: str, shape: str, server: str, seed: str) -> dict:
    def read(suffix: str) -> str:
        p = out / f"{name}.{suffix}"
        return p.read_text(errors="replace") if p.exists() else ""

    log = read("log")
    chains = tagged(log, "G4R CHAIN ")
    load = (tagged(log, "G4R LOAD ") or [{}])[0]
    naive = (tagged(log, "G4R NAIVE ") or [{}])[0]
    done = (tagged(log, "G4R DONE ") or [{}])[0]
    ref = (tagged(read("ref"), "G4R REFCHECK ") or [{}])[-1]
    num = lambda key: [float(c[key]) for c in chains if key in c]  # noqa: E731
    return {
        "name": name, "shape": shape, "server": server, "seed": int(seed),
        "verdict": read("verdict").strip() or "missing",
        "guest_ok": done.get("ok") == "true", "reference_ok": ref.get("ok") == "true",
        "chains": [{k: c.get(k) for k in ("index", "digest", "first", "compute_us", "server_total_us", "rtt_us",
                                          "local", "polls")} for c in chains],
        "load_us": int(load["load_us"]) if "load_us" in load else None,
        "load_rtt_us": float(load["rtt_us"]) if "rtt_us" in load else None,
        "model_digest": load.get("model_digest"),
        "compute_us_median": med(num("compute_us")),
        "server_total_us_median": med(num("server_total_us")),
        "rtt_us_median": med(num("rtt_us")),
        "naive": naive or None,
    }


def rng(v: list[float], scale: float) -> str:
    if not v:
        return "-"
    return f"{statistics.median(v) / scale:.1f} ({min(v) / scale:.1f}-{max(v) / scale:.1f})"


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--manifest", required=True)
    a = ap.parse_args(argv)
    out = Path(a.out)
    boots = []
    for line in Path(a.manifest).read_text().splitlines():
        if line.strip():
            name, shape, server, seed = line.split()
            boots.append(boot_record(out, name, shape, server, seed))
    ok = bool(boots) and all(b["verdict"] == "exact" for b in boots)
    result = {"ok": ok, "boots": boots}
    (out / "resident.json").write_text(json.dumps(result, indent=1))
    print("| shape L:K:M | server | boots exact | server compute ms | server total ms | guest round trip ms "
          "| load s | naive / resident round trip (small shape) |")
    print("|---|---|---|---|---|---|---|---|")
    for shape in dict.fromkeys(b["shape"] for b in boots):
        for server in dict.fromkeys(b["server"] for b in boots):
            these = [b for b in boots if b["shape"] == shape and b["server"] == server]
            if not these:
                continue
            exact = sum(b["verdict"] == "exact" for b in these)
            get = lambda key: [b[key] for b in these if b[key] is not None]  # noqa: E731
            naive = [float(b["naive"]["naive_rtt_us_median"]) / float(b["naive"]["resident_rtt_us_median"])
                     for b in these if b["naive"] and "naive_rtt_us_median" in b["naive"]]
            print(f"| {shape} | {server} | {exact}/{len(these)} | {rng(get('compute_us_median'), 1e3)} "
                  f"| {rng(get('server_total_us_median'), 1e3)} | {rng(get('rtt_us_median'), 1e3)} "
                  f"| {rng([float(x) for x in get('load_us')], 1e6)} "
                  f"| {rng(naive, 1) if naive else '-'} |")
    print(f"resident: ok={str(ok).lower()} boots={len(boots)}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
