#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""JAX INT8 product on the TPU: lax.dot_general(int8, int8) with an int32
result, for S x K x S with K = 512 and K = 4096, compared bit for bit with a
float64 host product (exact below 2^53). Timed device-resident after warm-up,
with block_until_ready. Run it alone: one process owns the TPU at a time.
Usage: tpu_bench_jax.py --out FILE [--sizes 512,1024,...] [--repeats 7]"""
import argparse, json, statistics, sys, time


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--sizes", default="512,1024,2048,4096,8192")
    ap.add_argument("--ks", default="512,4096")
    ap.add_argument("--repeats", type=int, default=7)
    a = ap.parse_args()
    import jax, jax.numpy as jnp, numpy as np
    from jax import lax
    res = {"jax": jax.__version__, "devices": [str(d) for d in jax.devices()], "cases": []}
    f = jax.jit(lambda x, y: lax.dot_general(x, y, (((1,), (0,)), ((), ())), preferred_element_type=jnp.int32))
    rng = np.random.default_rng(1234)
    for K in [int(k) for k in a.ks.split(",")]:
        for S in [int(s) for s in a.sizes.split(",")]:
            e = {"shape": [S, K, S], "ops": 2 * S * K * S}
            try:
                ha = rng.integers(-128, 128, (S, K), dtype=np.int8)
                hb = rng.integers(-128, 128, (K, S), dtype=np.int8)
                da, db = jax.device_put(ha), jax.device_put(hb)
                out = f(da, db).block_until_ready()  # compile + first run
                ts = []
                for _ in range(a.repeats):
                    t0 = time.perf_counter()
                    out = f(da, db).block_until_ready()
                    ts.append((time.perf_counter() - t0) * 1e6)
                e["device_resident"] = {"median_us": statistics.median(ts), "min_us": min(ts), "max_us": max(ts), "n": len(ts)}
                t0 = time.perf_counter()
                ref = ha.astype(np.float64) @ hb.astype(np.float64)
                e["cpu_f64_ref_us"] = (time.perf_counter() - t0) * 1e6
                e["exact"] = bool(np.array_equal(np.asarray(out).astype(np.float64), ref))
                e["tops"] = e["ops"] / (e["device_resident"]["median_us"] * 1e-6) / 1e12
            except Exception as ex:
                e["error"] = f"{type(ex).__name__}: {str(ex)[:300]}"
            res["cases"].append(e)
            print(json.dumps(e), flush=True)
    res["ok"] = all(c.get("exact") is True for c in res["cases"])
    json.dump(res, open(a.out, "w"), indent=1)
    print(f"tpu_bench_jax: ok={res['ok']} cases={len(res['cases'])}")
    return 0 if res["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
