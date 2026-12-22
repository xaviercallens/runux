#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Compute-only crossover: INT8 products of size S x 512 x S (K = 512, so the
float32 product of int8-valued inputs is exact) on the device and on the host
CPU, and a batch of 64 products of 512^3.

Each case is timed three ways, median of --repeats after --warmup runs:
  device_resident  inputs already on the device, result left on the device
                   (synchronised), i.e. the compute alone;
  with_transfer    host tensors in, host tensor out: copy in, compute, copy out;
  cpu              the same product with torch on the host CPU (float32,
                   all threads).
Every device result is compared bit for bit with the CPU result (itself exact
for K <= 512). Writes JSON to --out. `--device cpu` is a test of the script.

Usage: tpu_bench.py --out FILE [--device tpu|cpu] [--sizes 512,1024,...]
                    [--repeats 7] [--warmup 3] [--batch 64]
"""
import argparse
import json
import statistics
import sys
import time


def sync(torch, dev, x=None):
    """Wait for the device. Falls back to reading one element back."""
    try:
        torch.accelerator.synchronize()
        return
    except Exception:
        pass
    if x is not None:
        float(x.reshape(-1)[0].cpu())


def timed(fn, torch, dev, warmup, repeats):
    out = None
    for _ in range(warmup):
        out = fn()
        sync(torch, dev, out)
    ts = []
    for _ in range(repeats):
        t0 = time.perf_counter()
        out = fn()
        sync(torch, dev, out)
        ts.append((time.perf_counter() - t0) * 1e6)
    return out, {"median_us": statistics.median(ts), "min_us": min(ts), "max_us": max(ts), "n": len(ts)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--device", default="tpu", choices=["tpu", "cpu"])
    ap.add_argument("--sizes", default="512,1024,2048,4096,8192")
    ap.add_argument("--repeats", type=int, default=7)
    ap.add_argument("--warmup", type=int, default=3)
    ap.add_argument("--batch", type=int, default=64)
    a = ap.parse_args()

    import torch
    if a.device == "tpu":
        import torch_tpu  # noqa: F401  (registers the device)
        dev = torch.device("tpu")
    else:
        dev = torch.device("cpu")
    gen = torch.Generator().manual_seed(1234)
    res = {"device": a.device, "torch": torch.__version__, "cpu_threads": torch.get_num_threads(), "cases": []}

    def case(name, shape, make, mm):
        M, K, N = shape
        assert K <= 512, "float32 is exact for int8 inputs only up to K = 512"
        ha, hb = make(gen)
        entry = {"name": name, "shape": list(shape), "ops": 2 * M * K * N * (ha.shape[0] if ha.dim() == 3 else 1)}
        try:
            ref, entry["cpu"] = timed(lambda: mm(ha, hb), torch, torch.device("cpu"), a.warmup, a.repeats)
            da, db = ha.to(dev), hb.to(dev)
            sync(torch, dev, da)
            out, entry["device_resident"] = timed(lambda: mm(da, db), torch, dev, a.warmup, a.repeats)
            entry["exact"] = bool(torch.equal(out.cpu(), ref))
            _, entry["with_transfer"] = timed(lambda: mm(ha.to(dev), hb.to(dev)).cpu(), torch, dev, a.warmup, a.repeats)
            cpu_us = entry["cpu"]["median_us"]
            entry["resident_over_cpu"] = entry["device_resident"]["median_us"] / cpu_us
            entry["transfer_over_cpu"] = entry["with_transfer"]["median_us"] / cpu_us
        except Exception as e:  # keep going: one failing size must not hide the others
            entry["error"] = f"{type(e).__name__}: {str(e)[:300]}"
        res["cases"].append(entry)
        print(json.dumps({k: v for k, v in entry.items()}), flush=True)

    for S in [int(x) for x in a.sizes.split(",")]:
        case(f"{S}x512x{S}", (S, 512, S),
             lambda g, S=S: (torch.randint(-128, 128, (S, 512), generator=g, dtype=torch.int8).to(torch.float32),
                             torch.randint(-128, 128, (512, S), generator=g, dtype=torch.int8).to(torch.float32)),
             lambda x, y: torch.mm(x, y))
    B = a.batch
    case(f"batch{B}x512^3", (512, 512, 512),
         lambda g: (torch.randint(-128, 128, (B, 512, 512), generator=g, dtype=torch.int8).to(torch.float32),
                    torch.randint(-128, 128, (B, 512, 512), generator=g, dtype=torch.int8).to(torch.float32)),
         lambda x, y: torch.bmm(x, y))

    res["ok"] = all(c.get("exact") is True for c in res["cases"])
    with open(a.out, "w") as f:
        json.dump(res, f, indent=1)
    print(f"tpu_bench: ok={res['ok']} cases={len(res['cases'])}")
    return 0 if res["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
