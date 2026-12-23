#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-only
"""Host-side recomputation of resident-model chains (docs/G4_OFFLOAD.md,
"Resident model"), written independently of the servers: it imports nothing
from tools/offload or the other files of this directory, only numpy.

For a model (``--layers L --k K --model-seed S [--shift S]``) and the inputs
``--seed X --chains N --m M`` it computes, for each chain index ``i``:

  weights  W_l[p][j] = top byte of SplitMix64(S) output number l*K*K + p*K + j
  input    x_0[r][c] = top byte of SplitMix64(X + i) output number r*K + c
  chain    acc = x_l @ W_l (float64 BLAS: every partial sum is an integer of
           magnitude <= K * 2^14 <= 2^27 < 2^53, so it is exact), then
           x_{l+1} = clamp(floor((acc + 2^(shift-1)) / 2^shift), -128, 127)
  digest   FNV-1a 64 of each row of x_L (K bytes), then FNV-1a 64 of the row
           hashes as 8 little-endian bytes each

and the model digest (the same two-level FNV-1a over the L x K matrix of
int32 little-endian column sums of each W_l).

Usage:
  resident_reference.py --layers L --k K --m M --model-seed S --seed X
                        [--chains N] [--shift S] [--check LOG] [--json FILE]
                        [--from-json FILE]
Prints one "G4R REF" line per chain. With --check, LOG is a guest's output:
every "G4R CHAIN" line of this shape (m, k, layers, seed, shift) must carry
the reference's digest, first row bytes and model digest, and there must be
N of them; prints "G4R REFCHECK ... ok=true|false" and exits 1 otherwise.
--json writes the reference; --from-json reads one written before for the
same parameters instead of recomputing (a large model takes minutes).
"""

from __future__ import annotations

import argparse
import json
import re
import sys

import numpy as np

M64 = (1 << 64) - 1
FNV_OFFSET = 14695981039346656037
FNV_PRIME = 1099511628211


def splitmix_top_bytes(seed: int, first: int, count: int) -> np.ndarray:
    """int8: the top byte of SplitMix64(seed)'s outputs first..first+count-1.
    SplitMix64: state += 0x9e3779b97f4a7c15; z = state;
    z = (z ^ z>>30) * 0xbf58476d1ce4e5b9; z = (z ^ z>>27) * 0x94d049bb133111eb;
    out = z ^ z>>31 (all mod 2^64). The state before output e is seed + e*gamma."""
    out = np.empty(count, dtype=np.int8)
    step = 1 << 22
    for lo in range(0, count, step):
        n = min(step, count - lo)
        state = (np.arange(n, dtype=np.uint64) + np.uint64(first + lo + 1)) * np.uint64(0x9E3779B97F4A7C15) \
            + np.uint64(seed & M64)
        z = (state ^ (state >> np.uint64(30))) * np.uint64(0xBF58476D1CE4E5B9)
        z = (z ^ (z >> np.uint64(27))) * np.uint64(0x94D049BB133111EB)
        z = z ^ (z >> np.uint64(31))
        out[lo:lo + n] = (z >> np.uint64(56)).astype(np.uint8).view(np.int8)
    return out


def fnv1a(data: bytes) -> int:
    h = FNV_OFFSET
    for b in data:
        h = ((h ^ b) * FNV_PRIME) & M64
    return h


def two_level_digest(rows: np.ndarray) -> int:
    """FNV-1a of each row's bytes, then FNV-1a of the 8-byte LE row hashes."""
    b = np.ascontiguousarray(rows).view(np.uint8)
    h = np.full(b.shape[0], FNV_OFFSET, dtype=np.uint64)
    for j in range(b.shape[1]):
        h = (h ^ b[:, j].astype(np.uint64)) * np.uint64(FNV_PRIME)
    return fnv1a(b"".join(int(v).to_bytes(8, "little") for v in h))


def default_shift(k: int) -> int:
    return (13 + (k - 1).bit_length()) // 2


def reference(layers: int, k: int, m: int, model_seed: int, shift: int, seed: int, chains: int) -> dict:
    """Digest, first row and model digest of every chain (all chains go
    through each layer together: the weights are generated once)."""
    x = np.concatenate([splitmix_top_bytes((seed + i) & M64, 0, m * k).reshape(m, k) for i in range(chains)])
    cur = x.astype(np.float64)
    col_sums = []
    half = 1 << (shift - 1)
    for layer in range(layers):
        w = splitmix_top_bytes(model_seed, layer * k * k, k * k).reshape(k, k)
        col_sums.append(w.astype(np.int64).sum(axis=0))
        acc = cur @ w.astype(np.float64)
        assert np.abs(acc).max() <= k * (1 << 14) < 2 ** 53
        y = np.clip(np.floor((acc + half) / (1 << shift)), -128, 127)
        cur = y
    final = cur.astype(np.int8)
    sums = np.stack(col_sums).astype("<i4")
    model = two_level_digest(sums.view(np.uint8).reshape(layers, 4 * k))
    out = []
    for i in range(chains):
        rows = final[i * m:(i + 1) * m]
        out.append({"index": i, "digest": two_level_digest(rows),
                    "first": rows[0, :min(k, 16)].view(np.uint8).tobytes().hex()})
    return {"layers": layers, "k": k, "m": m, "model_seed": model_seed, "shift": shift, "seed": seed,
            "model_digest": model, "chains": out}


def check(ref: dict, log: str) -> tuple[bool, int, list[str]]:
    """Compare the guest's "G4R CHAIN" lines of this shape with ``ref``."""
    problems = []
    seen = 0
    want = {c["index"]: c for c in ref["chains"]}
    for line in log.splitlines():
        at = line.find("G4R CHAIN ")
        if at < 0:
            continue
        f = dict(re.findall(r"(\w+)=(\S+)", line[at:]))
        key = (int(f.get("m", -1)), int(f.get("k", -1)), int(f.get("layers", -1)), int(f.get("seed", -1)),
               int(f.get("shift", -1)))
        if key != (ref["m"], ref["k"], ref["layers"], ref["seed"], ref["shift"]):
            continue
        seen += 1
        i = int(f["index"])
        c = want.get(i)
        if c is None:
            problems.append(f"chain {i}: no reference (raise --chains)")
            continue
        if int(f["digest"], 16) != c["digest"]:
            problems.append(f"chain {i}: digest {f['digest']} != reference {c['digest']:#018x}")
        if f.get("first") != c["first"]:
            problems.append(f"chain {i}: first row {f.get('first')} != reference {c['first']}")
        if int(f.get("model_digest", "0"), 16) != ref["model_digest"]:
            problems.append(f"chain {i}: model digest {f.get('model_digest')} != {ref['model_digest']:#018x}")
    if seen != len(ref["chains"]):
        problems.append(f"{seen} chain lines of this shape, {len(ref['chains'])} expected")
    return not problems, seen, problems


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--layers", type=int, required=True)
    ap.add_argument("--k", type=int, required=True)
    ap.add_argument("--m", type=int, required=True)
    ap.add_argument("--model-seed", type=int, required=True)
    ap.add_argument("--seed", type=int, required=True)
    ap.add_argument("--chains", type=int, default=5)
    ap.add_argument("--shift", type=int, default=None)
    ap.add_argument("--check", default=None, help="guest output to check")
    ap.add_argument("--json", default=None)
    ap.add_argument("--from-json", default=None)
    a = ap.parse_args(argv)
    if not (1 <= a.layers <= 64 and 1 <= a.k <= 8192 and 1 <= a.m <= 4096 and a.chains >= 1):
        ap.error("shape out of range")
    shift = a.shift if a.shift is not None else default_shift(a.k)
    if not 1 <= shift <= 30:
        ap.error("shift must be in 1..30")
    if a.from_json:
        with open(a.from_json) as fh:
            ref = json.load(fh)
        ref.pop("check", None)
        given = (a.layers, a.k, a.m, a.model_seed, shift, a.seed, a.chains)
        if (ref["layers"], ref["k"], ref["m"], ref["model_seed"], ref["shift"], ref["seed"], len(ref["chains"])) != given:
            ap.error(f"{a.from_json} is the reference of other parameters")
    else:
        ref = reference(a.layers, a.k, a.m, a.model_seed, shift, a.seed, a.chains)
    for c in ref["chains"]:
        print(f"G4R REF index={c['index']} m={a.m} k={a.k} layers={a.layers} shift={shift} seed={a.seed} "
              f"digest={c['digest']:#018x} first={c['first']} model_digest={ref['model_digest']:#018x}")
    ok = True
    if a.check is not None:
        with open(a.check, errors="replace") as fh:
            ok, seen, problems = check(ref, fh.read())
        for p in problems:
            print(f"G4R REFCHECK problem: {p}")
        print(f"G4R REFCHECK m={a.m} k={a.k} layers={a.layers} chains={seen}/{a.chains} ok={str(ok).lower()}")
        ref["check"] = {"ok": ok, "seen": seen, "problems": problems}
    if a.json:
        with open(a.json, "w") as fh:
            json.dump(ref, fh, indent=1)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
