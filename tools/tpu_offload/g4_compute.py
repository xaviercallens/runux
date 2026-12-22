# SPDX-License-Identifier: GPL-2.0-only
"""The INT8 product of the Python offload server, computed with torch.

Two devices: ``cpu`` (tested on the host) and ``tpu`` through TorchTPU,
Google's PyTorch backend for Cloud TPUs (``torch.device("tpu")``). The TPU
path has never run: no TPU was used to write or test it. It is isolated in
``_tpu_device`` and guarded at start by ``self_check``, which compares
products computed on the device against an integer reference on the CPU and
refuses to serve if a single value differs.

Two arithmetics:

``int32``: ``a.int() @ b.int().T`` in integers. Exact as long as no sum
overflows int32, which ``k <= 512`` guarantees (below).

``float32`` (default): ``a.float() @ b.float().T``, then converted to int32.
Exact for int8 inputs and ``k <= 512``. Proof:

1. Every input is an integer in [-128, 127]; it is exact in float32, and in
   bfloat16 too (8 significant bits hold every integer of magnitude <= 256),
   so it does not matter whether the hardware first rounds float32 inputs to
   bfloat16 (one-pass TPU matrix unit) or splits them into several bfloat16
   parts (the low parts are then zero).
2. Every product ``x * y`` has magnitude <= 128 * 128 = 2^14: an integer
   exact in float32 (24 significant bits), and exact as the full-precision
   product a fused multiply-add rounds once.
3. Every partial sum, in whatever order or blocking the library or the
   hardware adds the products, is a sum of at most ``k`` of them, so an
   integer of magnitude <= k * 2^14 <= 512 * 2^14 = 2^23 < 2^24. Every
   integer of magnitude <= 2^24 is exact in float32, so no addition rounds,
   and the float32 result is the exact integer, which the final conversion
   to int32 keeps.

The proof needs float32 (or wider) accumulators and outputs. A bfloat16 or
float16 output is not exact (8 or 11 significant bits); a float32 sum is not
exact once ``k * 2^14`` passes 2^24, i.e. ``k > 1024`` (the host test shows
a wrong float32 result at ``k = 1026``). The protocol refuses ``k > 512``
already, and ``Torch.__call__`` checks it again. Whether a given device
honours float32 accumulation is not something this file can prove: that is
what the start-up self-check tests, with values chosen to reach 2^23.

torch's CPU float32 matrix product may use reduced-precision internal
formats when ``torch.set_float32_matmul_precision`` is not "highest"; this
module sets "highest".
"""

from __future__ import annotations

import sys
import time
from typing import Any

from g4_protocol import MAX_DIM, Shape, SplitMix64, reference_matmul

ARITHS = ("float32", "int32")
# Largest k for which a float32 sum of int8 products is exact (proof above).
FLOAT32_EXACT_K = 1024


class SelfCheckFailed(RuntimeError):
    pass


def _tpu_device(torch: Any) -> Any:
    """The TorchTPU device. Not tested: no TPU was available.

    TorchTPU registers itself as the PyTorch ``tpu`` device (PrivateUse1
    backend). Its Python package name is not verified here; the import is
    attempted and ``torch.device("tpu")`` must then work.
    """
    try:
        import torch_tpu  # noqa: F401  (name unverified; see docs/G4_OFFLOAD.md)
    except ImportError:
        pass
    dev = torch.device("tpu")
    torch.zeros(1, device=dev)  # fails here when no TPU backend is present
    return dev


class Torch:
    """``matmul(a, b, shape) -> c bytes`` on a torch device."""

    def __init__(self, device: str = "cpu", arith: str = "float32", threads: int = 1) -> None:
        import torch

        if sys.byteorder != "little":
            raise RuntimeError("the wire format is little-endian; this host is not")
        if arith not in ARITHS:
            raise ValueError(f"arith must be one of {ARITHS}")
        self.torch = torch
        self.arith = arith
        torch.set_float32_matmul_precision("highest")
        if threads > 0:
            torch.set_num_threads(threads)
        self.threads = torch.get_num_threads()
        if device == "cpu":
            self.device = torch.device("cpu")
        elif device == "tpu":
            self.device = _tpu_device(torch)
        else:
            raise ValueError("device must be cpu or tpu")
        self.description = f"torch {torch.__version__}, device {self.device}, arith {arith}, threads {self.threads}"

    def __call__(self, a: bytes, b: bytes, shape: Shape) -> bytes:
        torch = self.torch
        m, k, n = shape.m, shape.k, shape.n
        if not 1 <= k <= MAX_DIM:
            raise ValueError(f"k={k}: exactness is proved for k <= {MAX_DIM} only")
        if len(a) != m * k or len(b) != n * k:
            raise ValueError("a or b has the wrong length")
        ta = torch.frombuffer(bytearray(a), dtype=torch.int8).view(m, k)
        tb = torch.frombuffer(bytearray(b), dtype=torch.int8).view(n, k)
        dtype = torch.float32 if self.arith == "float32" else torch.int32
        ta = ta.to(self.device).to(dtype)
        tb = tb.to(self.device).to(dtype)
        c = torch.matmul(ta, tb.T)
        if c.dtype != dtype:
            raise RuntimeError(f"product came back as {c.dtype}, not {dtype}")
        c = c.to(torch.int32).to("cpu").contiguous()
        return c.numpy().tobytes()


def integer_reference(torch: Any, a: bytes, b: bytes, shape: Shape) -> bytes:
    """``c = a * b^T`` in int64 on the CPU, then int32: an integer product
    independent of the device and arithmetic being checked."""
    ta = torch.frombuffer(bytearray(a), dtype=torch.int8).view(shape.m, shape.k).to(torch.int64)
    tb = torch.frombuffer(bytearray(b), dtype=torch.int8).view(shape.n, shape.k).to(torch.int64)
    c = ta @ tb.T
    assert int(c.abs().max()) <= 1 << 23
    return c.to(torch.int32).contiguous().numpy().tobytes()


def self_check_cases(seed: int = 0x5E1F) -> list[tuple[str, Shape, bytes, bytes]]:
    """Products that reach the bound of the proof (sums of +-2^23 at
    k = 512), mixed signs, ragged shapes and random data."""
    rng = SplitMix64(seed)
    cases = []
    for name, x, y in (("min*min", -128, -128), ("min*max", -128, 127), ("max*max", 127, 127)):
        s = Shape(8, MAX_DIM, 8)
        cases.append((name, s, bytes([x & 0xFF]) * (s.m * s.k), bytes([y & 0xFF]) * (s.n * s.k)))
    for s in (Shape(64, 512, 64), Shape(37, 511, 19), Shape(1, 1, 1), Shape(130, 77, 257)):
        cases.append((f"random {s.m}x{s.k}x{s.n}", s, rng.i8s(s.m * s.k), rng.i8s(s.n * s.k)))
    # Alternating extremes, so partial sums swing between large values.
    s = Shape(16, 512, 16)
    a = bytes(((-128 if i % 2 else 127) & 0xFF) for i in range(s.m * s.k))
    b = bytes(((-128 if (i // 3) % 2 else -127) & 0xFF) for i in range(s.n * s.k))
    cases.append(("alternating extremes", s, a, b))
    return cases


def self_check(matmul: Torch) -> float:
    """Compare ``matmul`` with the CPU integer reference on every case; raise
    ``SelfCheckFailed`` on the first difference. Returns seconds taken."""
    start = time.perf_counter()
    torch = matmul.torch
    for name, shape, a, b in self_check_cases():
        want = integer_reference(torch, a, b, shape)
        got = matmul(a, b, shape)
        if got != want:
            raise SelfCheckFailed(f"{matmul.description}: {name} {shape} differs from the integer reference")
    # The pure-Python loop of kcore on one small case: the reference itself
    # is checked against a second implementation.
    name, shape, a, b = next(c for c in self_check_cases() if c[1] == Shape(37, 511, 19))
    if integer_reference(torch, a, b, shape) != reference_matmul(a, b, shape):
        raise SelfCheckFailed("the CPU integer reference differs from the Python loop")
    return time.perf_counter() - start
