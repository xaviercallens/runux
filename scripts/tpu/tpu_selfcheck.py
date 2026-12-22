#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""TorchTPU self-check of a RunuX TPU session (docs/TPU_SESSION.md).

1. Device: torch and torch_tpu import, an accelerator of type "tpu" is
   present, with its name, count and versions.
2. INT8 exactness: the product RunuX offloads (tools/offload/src/lib.rs:
   a is m x k, b is n x k, both int8, c = a b^T in int32) computed on the
   device by several paths, each compared bit for bit with an int64 NumPy
   reference, on random shapes and on the extreme values (k = 512 with every
   entry -128 gives 2^23, the largest sum). A path counts as exact only if it
   is exact on every case. With |a|, |b| <= 128 and k <= 512 every partial
   sum is an integer below 2^24, so a float32 accumulation can be exact; a
   path that rounds the inputs or the output (bfloat16) cannot.
3. Timing of each exact path at 512 x 512 x 512, host to device and back
   (what an offload server pays), median of --repeats.

Writes a JSON report; exit status 0 only if the device is a TPU (or the
--device asked for) and at least one path is exact.

Usage: tpu_selfcheck.py --out FILE [--device tpu|cpu] [--repeats N] [--seed S]
--device cpu runs the same checks on the CPU (tests of this script).
"""
from __future__ import annotations

import argparse
import importlib.metadata
import json
import statistics
import sys
import time
import traceback
from typing import Callable

import numpy as np


def version(dist: str) -> str | None:
    try:
        return importlib.metadata.version(dist)
    except importlib.metadata.PackageNotFoundError:
        return None


def cases(rng: np.random.Generator) -> list[tuple[str, np.ndarray, np.ndarray]]:
    out = []
    for m, k, n in [(64, 64, 64), (256, 256, 256), (512, 512, 512), (1, 512, 1), (37, 129, 5), (8, 8, 8)]:
        a = rng.integers(-128, 128, size=(m, k), dtype=np.int8)
        b = rng.integers(-128, 128, size=(n, k), dtype=np.int8)
        out.append((f"random_{m}x{k}x{n}", a, b))
    neg = np.full((16, 512), -128, dtype=np.int8)
    pos = np.full((16, 512), 127, dtype=np.int8)
    out.append(("extreme_min_min_k512", neg, neg))
    out.append(("extreme_min_max_k512", neg, pos))
    return out


def reference(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    return a.astype(np.int64) @ b.astype(np.int64).T


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--device", default="tpu", choices=["tpu", "cpu"])
    ap.add_argument("--repeats", type=int, default=7)
    ap.add_argument("--seed", type=int, default=0x7E57)
    args = ap.parse_args()
    report: dict = {
        "device_requested": args.device,
        "versions": {d: version(d) for d in ["torch", "torch_tpu", "torch-tpu", "libtpu", "numpy"]},
        "python": sys.version.split()[0],
    }
    try:
        import torch
        if args.device == "tpu":
            import torch_tpu  # noqa: F401  (registers the "tpu" device)
    except Exception as e:  # import failures are the result, not a crash
        report["import_error"] = f"{type(e).__name__}: {e}"
        report["ok"] = False
        json.dump(report, open(args.out, "w"), indent=2)
        print(json.dumps(report, indent=2))
        return 1

    dev_info: dict = {}
    for name, fn in [
        ("accelerator_available", lambda: torch.accelerator.is_available()),
        ("accelerator_count", lambda: torch.accelerator.device_count()),
        ("current_accelerator", lambda: str(torch.accelerator.current_accelerator())),
        ("device_name", lambda: torch.tpu.get_device_name(0)),
        ("device_properties", lambda: str(torch.tpu.get_device_properties(0))),
    ]:
        try:
            dev_info[name] = fn()
        except Exception as e:
            dev_info[name] = f"error: {type(e).__name__}: {e}"
    report["device_info"] = dev_info
    try:
        dev = torch.device(args.device)
        torch.zeros(1, device=dev).cpu()
        device_ok = True
        if args.device == "tpu":
            device_ok = dev_info.get("current_accelerator") == "tpu" and isinstance(dev_info.get("accelerator_count"), int) \
                and dev_info["accelerator_count"] >= 1
    except Exception as e:
        report["device_error"] = f"{type(e).__name__}: {e}"
        device_ok = False
    report["device_ok"] = device_ok
    if not device_ok:
        report["ok"] = False
        json.dump(report, open(args.out, "w"), indent=2)
        print(f"selfcheck: no usable {args.device} device: {report.get('device_error', dev_info)}")
        return 1

    def precision(mode: str) -> Callable[[], None]:
        return lambda: torch.set_float32_matmul_precision(mode)

    paths: dict[str, tuple[Callable[[], None], Callable]] = {
        "int32_matmul": (precision("highest"), lambda a, b: a.to(torch.int32) @ b.to(torch.int32).T),
        "int_mm_int8": (precision("highest"), lambda a, b: torch._int_mm(a, b.T.contiguous())),
        "float32_highest": (precision("highest"), lambda a, b: a.to(torch.float32) @ b.to(torch.float32).T),
        "float32_high": (precision("high"), lambda a, b: a.to(torch.float32) @ b.to(torch.float32).T),
        "float32_medium": (precision("medium"), lambda a, b: a.to(torch.float32) @ b.to(torch.float32).T),
        "bfloat16": (precision("highest"), lambda a, b: a.to(torch.bfloat16) @ b.to(torch.bfloat16).T),
    }
    rng = np.random.default_rng(args.seed)
    tests = cases(rng)
    results: dict = {}
    for name, (setup, fn) in paths.items():
        r: dict = {"cases": {}}
        try:
            setup()
            for cname, a, b in tests:
                ta = torch.from_numpy(a).to(dev)
                tb = torch.from_numpy(b).to(dev)
                got = fn(ta, tb).cpu()
                g = got.to(torch.float64).numpy() if got.is_floating_point() else got.to(torch.int64).numpy()
                want = reference(a, b)
                exact = bool(g.shape == want.shape and np.array_equal(g, want))
                r["cases"][cname] = {"exact": exact, "dtype": str(got.dtype),
                                     "max_abs_err": float(np.max(np.abs(g - want))) if g.shape == want.shape else None}
            r["exact"] = all(c["exact"] for c in r["cases"].values())
        except Exception as e:
            r["error"] = f"{type(e).__name__}: {e}"
            r["trace"] = traceback.format_exc(limit=3)
            r["exact"] = False
        if r["exact"]:
            a = rng.integers(-128, 128, size=(512, 512), dtype=np.int8)
            b = rng.integers(-128, 128, size=(512, 512), dtype=np.int8)
            setup()
            fn(torch.from_numpy(a).to(dev), torch.from_numpy(b).to(dev)).cpu()  # compile / warm up
            us = []
            for _ in range(args.repeats):
                t0 = time.perf_counter()
                fn(torch.from_numpy(a).to(dev), torch.from_numpy(b).to(dev)).cpu()
                us.append((time.perf_counter() - t0) * 1e6)
            r["us_512_round_trip"] = {"median": statistics.median(us), "min": min(us), "max": max(us), "n": len(us)}
        results[name] = r
        print(f"selfcheck: {name}: exact={r['exact']} {r.get('error', '')} {r.get('us_512_round_trip', '')}", flush=True)
    report["int8_paths"] = results
    report["exact_paths"] = [n for n, r in results.items() if r["exact"]]
    report["ok"] = bool(device_ok and report["exact_paths"])
    json.dump(report, open(args.out, "w"), indent=2)
    print(f"selfcheck: device_ok={device_ok} exact_paths={report['exact_paths']} ok={report['ok']}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
