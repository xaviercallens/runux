# SPDX-License-Identifier: GPL-2.0-only
"""Resident-model engines of the Python offload server (docs/G4_OFFLOAD.md,
"Resident model"): numpy on the host CPU, or JAX (on a TPU, or on the CPU for
tests). Both keep the model's ``L`` weight matrices (``K x K`` int8) resident
and run a whole chain per request:

    acc = x @ W_l                       (int32, exact)
    x   = clamp((acc + 2^(shift-1)) >> shift, -128, 127)   (int8)

Exactness. Every product of two int8 values has magnitude <= 2^14, so a
sum of K <= 8192 of them has magnitude <= 2^27: exact in int32 (JAX
``lax.dot_general`` int8 x int8 with ``preferred_element_type=int32``) and in
float64 (numpy BLAS: every partial sum is an integer below 2^53, so no
addition rounds, whatever the order). float32 is NOT exact here (2^27 >
2^24); ``self_check`` contains a product that a float32 accumulation gets
wrong.

The weights are generated on the host from the model's seed (SplitMix64,
counter form: output ``e`` of the stream of ``seed`` mixes the state
``seed + (e + 1) * GAMMA``, so blocks are generated independently), which
stands for "load a model from storage"; nothing is uploaded by the client.

numpy is imported here; JAX only by ``JaxEngine`` (so the CPU tests need no
JAX). One process owns a TPU: in resident mode server.py does not import
torch or torch_tpu.
"""

from __future__ import annotations

import os
import time
from typing import Any

import numpy as np

from g4_protocol import (
    FNV_OFFSET, FNV_PRIME, GAMMA, MAX_CHAIN_K, ModelSpec, PyChainEngine, Shape, SplitMix64, chain_input, default_shift,
    fnv1a, reference_matmul,
)

_C1 = np.uint64(0xBF58_476D_1CE4_E5B9)
_C2 = np.uint64(0x94D0_49BB_1331_11EB)
# Elements generated per numpy block (bounds the temporaries to ~32 MiB each).
_BLOCK = 1 << 22


class SelfCheckFailed(RuntimeError):
    pass


def _splitmix_block(seed: int, first: int, out: np.ndarray) -> None:
    n = out.shape[0]
    z = np.arange(first + 1, first + 1 + n, dtype=np.uint64)
    z *= np.uint64(GAMMA)
    z += np.uint64(seed & 0xFFFF_FFFF_FFFF_FFFF)
    z ^= z >> np.uint64(30)
    z *= _C1
    z ^= z >> np.uint64(27)
    z *= _C2
    z ^= z >> np.uint64(31)
    z >>= np.uint64(56)
    out[:] = z.astype(np.uint8).view(np.int8)


def splitmix_i8(seed: int, start: int, length: int) -> np.ndarray:
    """int8 array: top byte of SplitMix64(``seed``) outputs ``start ..
    start + length - 1`` (g4_protocol ``splitmix_i8s_at``), vectorised, in
    blocks spread over threads (numpy releases the GIL)."""
    out = np.empty(length, dtype=np.int8)
    blocks = [(lo, min(_BLOCK, length - lo)) for lo in range(0, length, _BLOCK)]
    if len(blocks) <= 1:
        for lo, n in blocks:
            _splitmix_block(seed, start + lo, out[lo:lo + n])
        return out
    from concurrent.futures import ThreadPoolExecutor

    with ThreadPoolExecutor(max_workers=min(len(blocks), os.cpu_count() or 1, 32)) as pool:
        list(pool.map(lambda b: _splitmix_block(seed, start + b[0], out[b[0]:b[0] + b[1]]), blocks))
    return out


def np_weights(spec: ModelSpec) -> np.ndarray:
    """The model's weights, shape (L, K, K) int8."""
    k = spec.k
    w = np.empty((spec.layers, k, k), dtype=np.int8)
    for layer in range(spec.layers):
        w[layer] = splitmix_i8(spec.seed, layer * k * k, k * k).reshape(k, k)
    return w


def np_rows_digest(rows: np.ndarray) -> int:
    """``rows_digest`` of a 2-D array of bytes (uint8 or int8 view): FNV-1a
    of each row, vectorised across rows, then FNV-1a of the row hashes."""
    b = np.ascontiguousarray(rows).view(np.uint8)
    h = np.full(b.shape[0], FNV_OFFSET, dtype=np.uint64)
    prime = np.uint64(FNV_PRIME)
    with np.errstate(over="ignore"):
        for j in range(b.shape[1]):
            h ^= b[:, j]
            h *= prime
    return fnv1a(h.astype("<u8").tobytes())


def np_model_digest(w: np.ndarray) -> int:
    """``model_digest``: rows_digest of the (L, K) int32 column sums."""
    sums = w.sum(axis=1, dtype=np.int64).astype("<i4")
    return np_rows_digest(sums.view(np.uint8).reshape(w.shape[0], 4 * w.shape[2]))


def np_requant(acc: np.ndarray, shift: int) -> np.ndarray:
    a = acc.astype(np.int64)
    return np.clip((a + (1 << (shift - 1))) >> shift, -128, 127).astype(np.int8)


class NumpyEngine:
    """The chain on the host CPU, float64 BLAS (exact, see above). Weights
    are kept as float64 while they fit ``cache_bytes``, otherwise as int8
    and widened layer by layer at each chain (counted in the compute time)."""

    def __init__(self, cache_bytes: int = 2 << 30) -> None:
        self.cache_bytes = cache_bytes
        self.description = f"numpy {np.__version__} float64 (host CPU)"
        self.threads = 0

    def prepare(self, spec: ModelSpec) -> tuple[Any, int]:
        w = np_weights(spec)
        dig = np_model_digest(w)
        wf = w.astype(np.float64) if w.size * 8 <= self.cache_bytes else None
        return (spec, w, wf), dig

    def acc(self, x: np.ndarray, w: np.ndarray) -> np.ndarray:
        """``x @ w`` exact, as int64 (self-check)."""
        return np.rint(x.astype(np.float64) @ w.astype(np.float64)).astype(np.int64)

    def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
        spec, w, wf = handle
        k = spec.k
        start = time.perf_counter()
        cur = np.frombuffer(x, dtype=np.int8).reshape(m, k).astype(np.float64)
        y = np.empty((m, k), dtype=np.int8)
        for layer in range(spec.layers):
            wl = wf[layer] if wf is not None else w[layer].astype(np.float64)
            y = np_requant(np.rint(cur @ wl), spec.shift)
            cur = y.astype(np.float64)
        compute = time.perf_counter() - start
        return y.tobytes(), compute, np_rows_digest(y)

    def matmul(self, a: bytes, b: bytes, shape: Shape) -> bytes:
        """The product of G4 (``a b^T``) for ordinary requests, float64."""
        ta = np.frombuffer(a, dtype=np.int8).reshape(shape.m, shape.k).astype(np.float64)
        tb = np.frombuffer(b, dtype=np.int8).reshape(shape.n, shape.k).astype(np.float64)
        return np.rint(ta @ tb.T).astype("<i4").tobytes()


# Platform of each JAX device name of server.py. "jax-cpu" is the JAX CPU
# simulator: the same JaxEngine, the same jitted functions, only the
# platform differs (JAX_PLATFORMS=cpu is forced before jax is imported).
JAX_PLATFORMS = {"tpu": "tpu", "jax-cpu": "cpu", "cpu": "cpu"}


class JaxEngine:
    """The chain with JAX, one code path for the TPU and the JAX CPU
    simulator (``device`` "tpu" or "jax-cpu"; "cpu" is an alias): weights stacked (L, K, K) int8 on the device,
    ``lax.scan`` over the layers of ``lax.dot_general(int8, int8) -> int32``
    then the requantisation, all in one ``jax.jit``. ``prepare`` uploads the
    weights and, when the spec gives ``warm_m``, compiles and runs the chain
    once for that M (counted in the load time). ``run`` times the chain
    alone (input already uploaded, until ``block_until_ready``)."""

    def __init__(self, device: str = "tpu") -> None:
        platform = JAX_PLATFORMS.get(device)
        if platform is None:
            raise ValueError(f"JAX device must be one of {sorted(JAX_PLATFORMS)}")
        if platform == "cpu":
            # Forced, not defaulted: the simulator must not pick a TPU or GPU.
            os.environ["JAX_PLATFORMS"] = "cpu"
        import jax
        import jax.numpy as jnp
        from jax import lax

        self.jax, self.jnp, self.lax = jax, jnp, lax
        devices = jax.devices(platform)
        if not devices or devices[0].platform != platform:
            raise RuntimeError(f"no {platform} device for JAX: {devices}")
        self.platform = platform
        self.device = devices[0]
        self.threads = 1
        sim = " (JAX CPU simulator of the TPU path)" if platform == "cpu" else ""
        self.description = f"jax {jax.__version__}, device {self.device}{sim}, int8 dot_general -> int32"
        dims = (((1,), (0,)), ((), ()))
        self._dot = jax.jit(lambda x, w: lax.dot_general(x, w, dims, preferred_element_type=jnp.int32))
        self._dot_t = jax.jit(lambda a, b: lax.dot_general(a, b, (((1,), (1,)), ((), ())),
                                                           preferred_element_type=jnp.int32))
        self._chains: dict[int, Any] = {}

    def _chain_fn(self, shift: int) -> Any:
        if shift not in self._chains:
            jnp, lax = self.jnp, self.lax
            dims = (((1,), (0,)), ((), ()))
            half = 1 << (shift - 1)

            def layer(x: Any, w: Any) -> tuple[Any, None]:
                acc = lax.dot_general(x, w, dims, preferred_element_type=jnp.int32)
                y = jnp.right_shift(acc + jnp.int32(half), jnp.int32(shift))
                return jnp.clip(y, -128, 127).astype(jnp.int8), None

            self._chains[shift] = self.jax.jit(lambda x, ws: lax.scan(layer, x, ws)[0])
        return self._chains[shift]

    def prepare(self, spec: ModelSpec) -> tuple[Any, int]:
        w = np_weights(spec)
        dig = np_model_digest(w)
        ws = self.jax.device_put(w, self.device)
        ws.block_until_ready()
        del w
        fn = self._chain_fn(spec.shift)
        if spec.warm_m:
            x = self.jax.device_put(np.zeros((spec.warm_m, spec.k), dtype=np.int8), self.device)
            fn(x, ws).block_until_ready()
        return (spec, ws, fn), dig

    def acc(self, x: np.ndarray, w: np.ndarray) -> np.ndarray:
        dx = self.jax.device_put(x, self.device)
        dw = self.jax.device_put(w, self.device)
        return np.asarray(self._dot(dx, dw).block_until_ready()).astype(np.int64)

    def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
        spec, ws, fn = handle
        xd = self.jax.device_put(np.frombuffer(x, dtype=np.int8).reshape(m, spec.k), self.device)
        xd.block_until_ready()
        start = time.perf_counter()
        yd = fn(xd, ws).block_until_ready()
        compute = time.perf_counter() - start
        y = np.asarray(yd)
        return y.tobytes(), compute, np_rows_digest(y)

    def matmul(self, a: bytes, b: bytes, shape: Shape) -> bytes:
        """The product of G4 (``a b^T``), int8 x int8 -> int32 on the device."""
        ta = np.frombuffer(a, dtype=np.int8).reshape(shape.m, shape.k)
        tb = np.frombuffer(b, dtype=np.int8).reshape(shape.n, shape.k)
        c = self._dot_t(self.jax.device_put(ta, self.device), self.jax.device_put(tb, self.device))
        return np.asarray(c.block_until_ready()).astype("<i4").tobytes()


def make_engine(name: str, device: str) -> Any:
    """``numpy`` (``device`` cpu) or ``jax`` (``device`` tpu, jax-cpu, or
    cpu meaning jax-cpu)."""
    if name == "numpy":
        if device != "cpu":
            raise ValueError("the numpy engine runs on the host CPU only (--device cpu)")
        return NumpyEngine()
    if name == "jax":
        return JaxEngine(device)
    raise ValueError("engine must be numpy or jax")


def adversarial_case(k: int, n: int = 256) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """``x`` (2 x k), ``w`` (k x n) and the exact ``x @ w`` (int64): row 0
    of ``x`` is -128 but its last entry 1, every column of ``w`` too, so
    ``acc = (k-1) * 2^14 + 1``: odd and above 2^24 for k >= 1026, which a
    float32 accumulation cannot hold; row 1 and the odd columns mix signs.
    The even columns are all equal, the odd ones too: the exact product is
    two integer dot products per row."""
    x = np.full((2, k), -128, dtype=np.int8)
    x[0, -1] = 1
    x[1, ::2] = 127
    w = np.full((k, n), -128, dtype=np.int8)
    w[-1, :] = 1
    w[::3, 1::2] = 127
    x64 = x.astype(np.int64)
    want = np.empty((2, n), dtype=np.int64)
    for j in (0, 1):
        col = w[:, j].astype(np.int64)
        want[:, j::2] = np.array([[int(np.dot(x64[i], col))] for i in range(2)])
    return x, w, want


def self_check(engine: Any, chain_k: int = 256) -> float:
    """Refuse to serve unless ``engine`` agrees with independent references:
    a chain L=2, K=``chain_k``, M=8 against the plain-Python chain
    (g4_protocol); the product at K = MAX_CHAIN_K with sums above 2^24
    against numpy int64; G4 products against the Python loop. Raises
    ``SelfCheckFailed``; returns seconds taken."""
    start = time.perf_counter()
    spec = ModelSpec(0xFFFF, 2, chain_k, 0x5E1F_C4A1, default_shift(chain_k), 8)
    handle, dig = engine.prepare(spec)
    ref_handle, ref_dig = PyChainEngine().prepare(spec)
    if dig != ref_dig:
        raise SelfCheckFailed(f"{engine.description}: model digest {dig:#x} != reference {ref_dig:#x}")
    for index in range(2):
        x = chain_input(0xC0FFEE, index, 8, chain_k)
        y, _, d = engine.run(handle, x, 8)
        want, _, want_d = PyChainEngine().run(ref_handle, x, 8)
        if y != want or d != want_d:
            raise SelfCheckFailed(f"{engine.description}: chain {index} differs from the Python reference")
    x, w, want = adversarial_case(MAX_CHAIN_K)
    if not np.array_equal(engine.acc(x, w), want):
        raise SelfCheckFailed(f"{engine.description}: int8 product at K={MAX_CHAIN_K} is not exact")
    rng = SplitMix64(0x5E1F)
    for s in (Shape(64, 512, 64), Shape(37, 511, 19), Shape(1, 1, 1), Shape(16, 256, 256)):
        a, b = rng.i8s(s.m * s.k), rng.i8s(s.n * s.k)
        if engine.matmul(a, b, s) != reference_matmul(a, b, s):
            raise SelfCheckFailed(f"{engine.description}: product {s} differs from the Python loop")
    return time.perf_counter() - start

