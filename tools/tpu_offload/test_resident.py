# SPDX-License-Identifier: GPL-2.0-only
"""Tests of the resident-model mode of the Python offload server
(tools/tpu_offload; docs/G4_OFFLOAD.md, "Resident model").

Run: python3 tools/tpu_offload/test_resident.py
Without numpy only the protocol tests run (plain-Python chain engine); the
numpy engine, the host reference and the self-check tests need numpy; the
JAX tests need jax (run them with a JAX venv's python). Optional environment:
  OFFLOAD_SERVER  the Rust offload-server: the same LoadModel and chain
                  datagrams to it and to the Python server, same digests
  OFFLOAD_GUEST   the Rust offload-guest (built for the host): the real
                  client against the Python server with losses, its digests
                  checked by resident_reference.py; and against a server
                  that returns a wrong (but self-consistent) chain, which
                  must be caught
"""

from __future__ import annotations

import os
import socket
import struct
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path
from typing import Any, Optional

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from g4_protocol import (  # noqa: E402
    CHAIN_FIXED, CHAIN_REQUEST, CHAIN_RESULT, CHUNK, FIRST_ROW_MAX, HEADER, LOAD_MODEL, MAX_CHAIN_INPUT, MAX_CHAIN_K,
    MAX_CHAIN_M, MAX_LAYERS, MISSING, MODEL_READY, MODEL_SLOTS, POLL, REFUSED, REQUEST, RESULT, SMALL_DIM, Assembly,
    Bitmap, ChainOutcome, Dropper, Header, ModelReady, ModelSpec, PyChainEngine, Server, Shape, SplitMix64,
    chain_input, chunk_datagrams, chunks, default_shift, fnv1a, model_digest_of, model_weights, py_chain,
    reference_matmul, requant, rows_digest, serve, splitmix_i8s_at,
)

try:
    import numpy as np
    HAVE_NUMPY = True
except ImportError:
    HAVE_NUMPY = False
try:
    import jax  # noqa: F401
    HAVE_JAX = HAVE_NUMPY
except ImportError:
    HAVE_JAX = False

ADDR = ("10.0.2.15", 7777)
# lib.rs `KAT_MODEL_DIGEST` and `KAT_CHAIN_DIGEST`: model seed 1, L=2, K=8;
# input chain_input(2, 0, 3, 8); shift 8.
KAT_MODEL_DIGEST = 0x1623BC712021A12F
KAT_CHAIN_DIGEST = 0x213A10117ED075AD


def decode_all(ds: list[bytes]) -> list[tuple[Header, bytes]]:
    out = []
    for d in ds:
        r = Header.decode(d)
        assert r is not None
        out.append(r)
    return out


def load(server: Server, spec: ModelSpec, rid: int) -> tuple[int, Optional[ModelReady]]:
    out = decode_all(server.handle(ADDR, spec.datagram(rid)))
    assert len(out) == 1
    h, data = out[0]
    return h.kind, ModelReady.decode(h, data)


class KnownAnswers(unittest.TestCase):
    def test_same_values_as_rust(self) -> None:
        self.assertEqual(fnv1a(b"a"), 0xAF63DC4C8601EC8C)
        self.assertEqual(rows_digest(b"ab", 1),
                         fnv1a(struct.pack("<QQ", fnv1a(b"a"), fnv1a(b"b"))))
        w = model_weights(1, 2, 8)
        self.assertEqual(list(struct.unpack("8b", w[:8])), [-111, -66, -8, 113, 113, -61, -32, -123])
        self.assertEqual(model_digest_of(w, 2, 8), KAT_MODEL_DIGEST)
        self.assertEqual(default_shift(8), 8)
        y = py_chain(w, 2, 8, 8, chain_input(2, 0, 3, 8), 3)
        self.assertEqual(list(struct.unpack("8b", y[:8])), [-44, 56, 2, -10, -47, 49, 47, -24])
        self.assertEqual(rows_digest(y, 8), KAT_CHAIN_DIGEST)

    def test_requant_and_default_shift(self) -> None:
        for shift in (1, 8, 13, 30):
            h = 1 << (shift - 1)
            self.assertEqual([requant(v, shift) for v in (0, h, h - 1, -h, -h - 1)], [0, 1, 0, 0, -1])
        self.assertEqual([requant(v << 8, 8) for v in (127, 128, -128, -129)], [127, 127, -128, -128])
        self.assertEqual([default_shift(k) for k in (1, 256, 512, 4096, 8192)], [6, 10, 11, 12, 13])

    def test_generator_streams(self) -> None:
        w = model_weights(99, 2, 30)
        self.assertEqual(splitmix_i8s_at(99, 1000, 5), w[1000:1005])
        self.assertEqual(chain_input(5, 3, 2, 4), SplitMix64(8).i8s(8))


class Messages(unittest.TestCase):
    def test_round_trips_and_rejects(self) -> None:
        spec = ModelSpec(7, 16, 8192, 0xDEADBEEF01234567, 13, 256)
        self.assertTrue(spec.valid())
        h, data = Header.decode(spec.datagram(42))  # type: ignore[misc]
        self.assertEqual((h.kind, h.id, h.shape), (LOAD_MODEL, 42, Shape(16, 8192, 7)))
        self.assertEqual(data, struct.pack("<QII", 0xDEADBEEF01234567, 13, 256))
        self.assertEqual(ModelSpec.decode(h, data), spec)
        self.assertIsNone(ModelSpec.decode(h, data[:15]))
        for bad in (ModelSpec(7, 0, 8, 1, 8), ModelSpec(7, MAX_LAYERS + 1, 8, 1, 8), ModelSpec(7, 1, MAX_CHAIN_K + 1, 1, 8),
                    ModelSpec(7, 33, 8192, 1, 13), ModelSpec(7, 1, 8, 1, 0), ModelSpec(7, 1, 8, 1, 31),
                    ModelSpec(7, 1, 8, 1, 8, MAX_CHAIN_M + 1)):
            self.assertFalse(bad.valid(), bad)
        ready = ModelReady(1, 2, spec)
        self.assertEqual(ModelReady.decode(h, ready.encode()), ready)
        self.assertIsNone(ModelReady.decode(h, ready.encode()[:31]))
        out = ChainOutcome(3, 4, 5, 6, 7, bytes([255, 2, 127]))
        enc = out.encode()
        self.assertEqual(len(enc), CHAIN_FIXED + 3)
        self.assertEqual(enc[:CHAIN_FIXED], struct.pack("<QQQQII", 3, 4, 5, 6, 7, 3))
        self.assertEqual(ChainOutcome.decode(enc), out)
        self.assertIsNone(ChainOutcome.decode(enc[:-1]))
        self.assertIsNone(ChainOutcome.decode(enc[:20]))
        self.assertEqual(ChainOutcome.len_for(8192), CHAIN_FIXED + FIRST_ROW_MAX)
        self.assertLessEqual(ChainOutcome.len_for(MAX_CHAIN_K), CHUNK)
        self.assertLessEqual(HEADER + -(-chunks(MAX_CHAIN_INPUT) // 8), 1472)


class ServerLogic(unittest.TestCase):
    def server(self) -> Server:
        return Server(reference_matmul, chain=PyChainEngine())

    def test_loads_idempotently_and_evicts(self) -> None:
        server = self.server()
        spec = ModelSpec(1, 2, 8, 1, 8)
        kind, ready = load(server, spec, 10)
        self.assertEqual(kind, MODEL_READY)
        assert ready is not None
        self.assertEqual(ready.digest, KAT_MODEL_DIGEST)
        _, again = load(server, ModelSpec(1, 2, 8, 1, 8, 3), 11)
        assert again is not None
        self.assertEqual((again.digest, again.load_us), (ready.digest, ready.load_us))
        self.assertEqual([ld.fresh for ld in server.loaded], [True, False])
        _, other = load(server, ModelSpec(1, 2, 8, 2, 8), 12)
        assert other is not None
        self.assertNotEqual(other.digest, ready.digest)
        self.assertEqual(len(server.models), 1)
        for i in range(2, MODEL_SLOTS + 2):
            load(server, ModelSpec(i, 2, 8, 1, 8), 20 + i)
        self.assertEqual(len(server.models), MODEL_SLOTS)
        self.assertTrue(all(m.ready.spec.id != 1 for m in server.models))
        self.assertEqual(load(server, ModelSpec(1, 2, 8, 1, 0), 30)[0], REFUSED)
        short = Header.new(LOAD_MODEL, 31, spec.shape()).encode(bytes(15))
        self.assertEqual(decode_all(server.handle(ADDR, short))[0][0].kind, REFUSED)
        self.assertEqual(server.stats.refused, 2)

    def test_no_engine_refuses_load(self) -> None:
        server = Server(reference_matmul)
        self.assertEqual(load(server, ModelSpec(1, 2, 8, 1, 8), 1)[0], REFUSED)

    def test_chain_with_lost_chunks(self) -> None:
        """lib.rs `server_chain_with_lost_chunks`, smaller."""
        server = self.server()
        k, m = 64, 60
        spec = ModelSpec(5, 2, k, 77, default_shift(k))
        _, ready = load(server, spec, 1)
        assert ready is not None
        x = chain_input(9, 0, m, k)
        count = chunks(len(x))
        self.assertEqual(count, 3)
        shape = Shape(m, k, 5)
        w = 2
        burst = chunk_datagrams(CHAIN_REQUEST, 8, shape, x, [0, 1], w)
        self.assertEqual(server.handle(ADDR, burst[0]), [])
        ans = decode_all(server.handle(ADDR, burst[1]))
        self.assertEqual(ans[0][0].kind, MISSING)
        self.assertEqual(Bitmap.from_bytes(ans[0][1], count).missing(0), [2])

        def poll(held: Bitmap) -> bytes:
            return Header(POLL, 0, 0, 8, shape, 1, w).encode(held.as_bytes())

        self.assertEqual(decode_all(server.handle(ADDR, poll(Bitmap(1))))[0][0].kind, MISSING)
        res = decode_all(server.handle(ADDR, chunk_datagrams(CHAIN_REQUEST, 8, shape, x, [2], w)[0]))
        self.assertEqual(len(res), 1)
        self.assertEqual((res[0][0].kind, res[0][0].count), (CHAIN_RESULT, 1))
        got = ChainOutcome.decode(res[0][1])
        assert got is not None
        want = py_chain(model_weights(77, 2, k), 2, k, spec.shift, x, m)
        self.assertEqual(got.digest, rows_digest(want, k))
        self.assertEqual(got.first_row, want[:k])
        self.assertEqual((got.model_digest, got.layers), (ready.digest, 2))
        self.assertGreaterEqual(got.total_us, got.compute_us)
        again = decode_all(server.handle(ADDR, poll(Bitmap(1))))
        self.assertEqual(again[0][0].kind, CHAIN_RESULT)
        self.assertEqual(ChainOutcome.decode(again[0][1]), got)
        self.assertEqual(server.stats.chains, 1)
        # A late copy does not recompute; the same id as a product is ignored.
        self.assertEqual(server.handle(ADDR, burst[0]), [])
        self.assertEqual(server.handle(ADDR, Header.new(REQUEST, 8, shape).encode(bytes(10))), [])
        self.assertEqual(server.stats.chains, 1)

    def test_refuses_chains_without_their_model(self) -> None:
        server = self.server()

        def kind(shape: Shape) -> int:
            return decode_all(server.handle(ADDR, Header.new(CHAIN_REQUEST, 1, shape).encode(b"\0")))[0][0].kind

        self.assertEqual(kind(Shape(1, 8, 1)), REFUSED)
        load(server, ModelSpec(1, 1, 8, 1, 8), 2)
        for shape in (Shape(1, 9, 1), Shape(0, 8, 1), Shape(MAX_CHAIN_M + 1, 8, 1), Shape(1, 8, 2)):
            self.assertEqual(kind(shape), REFUSED, shape)
        d = Header.new(CHAIN_REQUEST, 3, Shape(1, 8, 1)).encode(bytes([1]) * 8)
        self.assertEqual(decode_all(server.handle(ADDR, d))[0][0].kind, CHAIN_RESULT)
        self.assertEqual(server.stats.refused, 5)

    def test_products_still_served(self) -> None:
        server = self.server()
        rng = SplitMix64(3)
        shape = Shape(5, 7, 3)
        a, b = rng.i8s(35), rng.i8s(21)
        out = decode_all(server.handle(ADDR, chunk_datagrams(REQUEST, 1, shape, a + b, [0], 0)[0]))
        self.assertEqual((out[0][0].kind, out[0][1]), (RESULT, reference_matmul(a, b, shape)))


class Client:
    """The resident client of lib.rs (`load_model`, `run_chain`, and the
    exchange shared with `matmul`), for the loopback tests."""

    def __init__(self, sock: socket.socket, server: tuple[str, int], window: int, max_polls: int = 400) -> None:
        self.sock, self.server, self.window, self.max_polls = sock, server, window, max_polls
        self.next_id = 1
        self.polls = self.resent = self.load_sends = 0

    def load_model(self, spec: ModelSpec, max_wait: float = 20.0) -> ModelReady:
        rid = self.next_id
        self.next_id += 1
        d = spec.datagram(rid)
        start = sent_at = time.monotonic()
        self.sock.sendto(d, self.server)
        self.load_sends += 1
        while True:
            try:
                data, sender = self.sock.recvfrom(2048)
                r = Header.decode(data)
                if r is not None and sender == self.server and r[0].id == rid:
                    if r[0].kind == MODEL_READY:
                        ready = ModelReady.decode(*r)
                        assert ready is not None and ready.spec == spec
                        return ready
                    if r[0].kind == REFUSED:
                        raise ValueError("model refused")
            except socket.timeout:
                pass
            if time.monotonic() - start > max_wait:
                raise TimeoutError("no answer to LoadModel")
            if time.monotonic() - sent_at >= 0.5:
                sent_at = time.monotonic()
                self.sock.sendto(d, self.server)
                self.load_sends += 1

    def exchange(self, kind: int, shape: Shape, request: bytes, result_len: int) -> bytes:
        result_kind = CHAIN_RESULT if kind == CHAIN_REQUEST else RESULT
        i = self.next_id
        self.next_id += 1
        req_count = chunks(len(request))
        sent_upto = 0

        def burst(held: Bitmap) -> list[int]:
            nonlocal sent_upto
            nxt = held.missing(self.window)
            self.resent += sum(1 for j in nxt if j < sent_upto)
            if nxt:
                sent_upto = max(sent_upto, nxt[-1] + 1)
            return nxt

        def send(ds: list[bytes]) -> None:
            for d in ds:
                self.sock.sendto(d, self.server)

        def poll(held: Bitmap) -> bytes:
            return Header(POLL, 0, 0, i, shape, 1, self.window).encode(held.as_bytes())

        send(chunk_datagrams(kind, i, shape, request, burst(Bitmap(req_count)), self.window))
        result = Assembly(result_len)
        missing_acted, timed_out, polled_at, polls = 0, False, 0, 0
        while True:
            try:
                data, sender = self.sock.recvfrom(2048)
            except socket.timeout:
                if polls >= self.max_polls:
                    raise TimeoutError("no result")
                polls += 1
                self.polls += 1
                timed_out = True
                polled_at = result.held.count()
                send([poll(result.held)])
                continue
            r = Header.decode(data)
            if r is None or sender != self.server or r[0].id != i or r[0].shape != shape:
                continue
            h, payload = r
            if h.kind == result_kind:
                result.put(h.index, h.count, payload)
                if result.complete():
                    return bytes(result.bytes)
                if h.ack() and result.held.count() > polled_at:
                    polled_at = result.held.count()
                    send([poll(result.held)])
            elif h.kind == MISSING:
                held = Bitmap.from_bytes(payload, req_count)
                if held.count() <= missing_acted and not timed_out:
                    continue
                missing_acted, timed_out = held.count(), False
                send(chunk_datagrams(kind, i, shape, request, burst(held), self.window))
            elif h.kind == REFUSED:
                raise ValueError("refused")

    def run_chain(self, model: int, x: bytes, m: int, k: int) -> ChainOutcome:
        out = ChainOutcome.decode(self.exchange(CHAIN_REQUEST, Shape(m, k, model), x, ChainOutcome.len_for(k)))
        assert out is not None
        return out

    def matmul(self, a: bytes, b: bytes, shape: Shape) -> bytes:
        return self.exchange(REQUEST, shape, a + b, shape.result_bytes())


def server_thread(server: Server, drop_in: Dropper, drop_out: Dropper) -> tuple[tuple[str, int], threading.Event,
                                                                                    threading.Thread]:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    sock.settimeout(0.005)
    stop = threading.Event()
    t = threading.Thread(target=serve, args=(sock, drop_in, drop_out, server, lambda *_: stop.is_set()), daemon=True)
    t.start()
    return sock.getsockname(), stop, t


class Loopback(unittest.TestCase):
    def test_resident_with_losses_is_exact(self) -> None:
        """Real UDP, every 5th datagram in and 7th out lost, the LoadModel
        itself lost once (resent): chains and products all exact."""
        server = Server(reference_matmul, chain=PyChainEngine())
        din = Dropper(5, seen=4)  # the first datagram received is lost
        addr, stop, t = server_thread(server, din, Dropper(7))
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.settimeout(0.01)
        client = Client(sock, addr, 2)
        layers, k, m = 2, 48, 40
        spec = ModelSpec(9, layers, k, 5, default_shift(k), m)
        rng = SplitMix64(4)
        try:
            ready = client.load_model(spec)
            self.assertEqual(ready.digest, model_digest_of(model_weights(5, layers, k), layers, k))
            self.assertGreaterEqual(client.load_sends, 2)
            for index in range(4):
                x = chain_input(17, index, m, k)
                out = client.run_chain(9, x, m, k)
                want = py_chain(model_weights(5, layers, k), layers, k, spec.shift, x, m)
                self.assertEqual((out.digest, out.first_row), (rows_digest(want, k), want[:k]), index)
                s = Shape(rng.dim(24), rng.dim(24), rng.dim(24))
                a, b = rng.i8s(s.m * s.k), rng.i8s(s.n * s.k)
                self.assertEqual(client.matmul(a, b, s), reference_matmul(a, b, s))
            with self.assertRaises(ValueError):
                client.run_chain(3, bytes(8), 1, 8)
        finally:
            stop.set()
            t.join()
            sock.close()
        self.assertTrue(din.dropped > 0)
        self.assertGreater(client.resent + client.polls, 0)
        self.assertEqual(server.stats.chains, 4)


@unittest.skipUnless(HAVE_NUMPY, "numpy is not installed")
class NumpyEngineAndReference(unittest.TestCase):
    def test_vectorised_helpers_equal_plain_python(self) -> None:
        from g4_resident import np_model_digest, np_rows_digest, splitmix_i8

        self.assertEqual(splitmix_i8(99, 1000, 300).tobytes(), splitmix_i8s_at(99, 1000, 300))
        rng = SplitMix64(1)
        data = rng.i8s(7 * 33)
        self.assertEqual(np_rows_digest(np.frombuffer(data, dtype=np.int8).reshape(7, 33)), rows_digest(data, 33))
        w = model_weights(3, 3, 20)
        self.assertEqual(np_model_digest(np.frombuffer(w, dtype=np.int8).reshape(3, 20, 20)),
                         model_digest_of(w, 3, 20))

    def test_numpy_chain_equals_python_chain(self) -> None:
        from g4_resident import NumpyEngine

        rng = SplitMix64(31)
        for cache in (1 << 30, 0):  # float64 weights kept, and widened per chain
            eng = NumpyEngine(cache_bytes=cache)
            for layers, k, m in ((1, 1, 1), (2, 40, 3), (3, 17, 9)):
                spec = ModelSpec(1, layers, k, rng.next_u64(), default_shift(k))
                handle, dig = eng.prepare(spec)
                w = model_weights(spec.seed, layers, k)
                self.assertEqual(dig, model_digest_of(w, layers, k))
                x = rng.i8s(m * k)
                y, secs, d = eng.run(handle, x, m)
                want = py_chain(w, layers, k, spec.shift, x, m)
                self.assertEqual((y, d), (want, rows_digest(want, k)), (layers, k, m))
                self.assertGreaterEqual(secs, 0)
        s = Shape(9, 31, 5)
        a, b = rng.i8s(9 * 31), rng.i8s(5 * 31)
        self.assertEqual(NumpyEngine().matmul(a, b, s), reference_matmul(a, b, s))

    def test_self_check_passes(self) -> None:
        from g4_resident import NumpyEngine, self_check

        self.assertGreater(self_check(NumpyEngine()), 0)

    def test_self_check_catches_float32_accumulation(self) -> None:
        """An engine summing in float32 (exact only up to 2^24) must be
        refused: the K = 8192 product reaches 2^27 with an odd sum."""
        from g4_resident import NumpyEngine, SelfCheckFailed, adversarial_case, self_check

        class Float32(NumpyEngine):
            def acc(self, x: Any, w: Any) -> Any:
                return (x.astype(np.float32) @ w.astype(np.float32)).astype(np.int64)

        x, w, want = adversarial_case(MAX_CHAIN_K)
        self.assertEqual(int(want[0, 0]), ((MAX_CHAIN_K - 1) << 14) + 1)
        self.assertFalse(np.array_equal(Float32().acc(x, w), want))
        with self.assertRaises(SelfCheckFailed):
            self_check(Float32())

    def test_self_check_catches_wrong_rounding(self) -> None:
        """Ties rounded down instead of up: a different chain, refused."""
        import g4_resident
        from g4_resident import NumpyEngine, SelfCheckFailed, self_check

        class TiesDown(NumpyEngine):
            def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
                spec, w, _ = handle
                cur = np.frombuffer(x, dtype=np.int8).reshape(m, spec.k).astype(np.int64)
                for layer in range(spec.layers):
                    acc = cur @ w[layer].astype(np.int64)
                    cur = np.clip(-((-acc + (1 << (spec.shift - 1))) >> spec.shift), -128, 127)
                y = cur.astype(np.int8)
                return y.tobytes(), 0.0, g4_resident.np_rows_digest(y)

        with self.assertRaises(SelfCheckFailed):
            self_check(TiesDown())

    def test_reference_script_agrees_and_catches_corruption(self) -> None:
        import resident_reference as rr

        ref = rr.reference(2, 8, 3, 1, 8, 2, 2)
        self.assertEqual(ref["model_digest"], KAT_MODEL_DIGEST)
        self.assertEqual(ref["chains"][0]["digest"], KAT_CHAIN_DIGEST)
        layers, k, m, seed = 3, 40, 6, 11
        ref = rr.reference(layers, k, m, 77, default_shift(k), seed, 3)
        w = model_weights(77, layers, k)
        lines = []
        for c in ref["chains"]:
            y = py_chain(w, layers, k, default_shift(k), chain_input(seed, c["index"], m, k), m)
            self.assertEqual(c["digest"], rows_digest(y, k))
            self.assertEqual(c["first"], y[:16].hex())
            lines.append(f"[serial] G4R CHAIN index={c['index']} m={m} k={k} layers={layers} shift={default_shift(k)} "
                         f"seed={seed} digest={c['digest']:#018x} first={c['first']} compute_us=1 "
                         f"model_digest={ref['model_digest']:#018x} local=skipped")
        log = "\n".join(lines)
        self.assertEqual(rr.check(ref, log)[:2], (True, 3))
        # A wrong digest, a wrong first row, a wrong model, a missing chain:
        # each is caught.
        d0 = f"{ref['chains'][0]['digest']:#018x}"
        bad_digest = log.replace(f"digest={d0}", f"digest={ref['chains'][0]['digest'] ^ 1:#018x}", 1)
        first0 = ref["chains"][0]["first"]
        bad_first = log.replace(f"first={first0}", f"first={'00' * 16}", 1)
        bad_model = log.replace(f"model_digest={ref['model_digest']:#018x}", "model_digest=0x0000000000000001", 1)
        missing = "\n".join(lines[:2])
        for bad in (bad_digest, bad_first, bad_model, missing):
            self.assertNotEqual(bad, log)
            self.assertFalse(rr.check(ref, bad)[0])

    def test_reference_cli(self) -> None:
        import resident_reference as rr

        log = HERE / "__resident_test.log"
        ref = rr.reference(2, 8, 3, 1, 8, 2, 1)
        c = ref["chains"][0]
        try:
            log.write_text(f"G4R CHAIN index=0 m=3 k=8 layers=2 shift=8 seed=2 digest={c['digest']:#018x} "
                           f"first={c['first']} model_digest={ref['model_digest']:#018x}\n")
            args = ["--layers", "2", "--k", "8", "--m", "3", "--model-seed", "1", "--seed", "2", "--chains", "1",
                    "--check", str(log)]
            self.assertEqual(rr.main(args), 0)
            saved = HERE / "__resident_test.json"
            self.assertEqual(rr.main(args + ["--json", str(saved)]), 0)
            self.assertEqual(rr.main(args + ["--from-json", str(saved)]), 0)
            with self.assertRaises(SystemExit):
                rr.main(args[:-2] + ["--seed", "3", "--from-json", str(saved)])
            log.write_text(log.read_text().replace(f"{c['digest']:#018x}", f"{c['digest'] ^ 2:#018x}"))
            self.assertEqual(rr.main(args), 1)
            self.assertEqual(rr.main(args + ["--from-json", str(saved)]), 1)
        finally:
            log.unlink(missing_ok=True)
            (HERE / "__resident_test.json").unlink(missing_ok=True)


@unittest.skipUnless(HAVE_JAX, "jax is not installed")
class JaxCpuSimulator(unittest.TestCase):
    """The JAX engine with device "jax-cpu": the TPU server's code on JAX's
    CPU backend (it has not run on a TPU; only the platform differs)."""

    def engine(self) -> Any:
        from g4_resident import JaxEngine

        return JaxEngine("jax-cpu")

    def test_chain_equals_python_and_host_reference(self) -> None:
        import resident_reference as rr

        eng = self.engine()
        self.assertEqual(eng.platform, "cpu")
        self.assertIn("simulator", eng.description)
        rng = SplitMix64(5)
        for layers, k, m in ((1, 1, 1), (3, 40, 5), (2, 64, 16)):
            spec = ModelSpec(1, layers, k, rng.next_u64(), default_shift(k), m)
            handle, dig = eng.prepare(spec)
            w = model_weights(spec.seed, layers, k)
            self.assertEqual(dig, model_digest_of(w, layers, k))
            x = rng.i8s(m * k)
            y, _, d = eng.run(handle, x, m)
            want = py_chain(w, layers, k, spec.shift, x, m)
            self.assertEqual((y, d), (want, rows_digest(want, k)))
        # A larger shape against the independent host reference.
        layers, k, m, seed = 3, 512, 32, 77
        spec = ModelSpec(2, layers, k, 1592590337, default_shift(k), m)
        handle, dig = eng.prepare(spec)
        ref = rr.reference(layers, k, m, spec.seed, spec.shift, seed, 2)
        self.assertEqual(dig, ref["model_digest"])
        for c in ref["chains"]:
            y, _, d = eng.run(handle, chain_input(seed, c["index"], m, k), m)
            self.assertEqual((d, y[:16].hex()), (c["digest"], c["first"]))

    def test_self_check_passes_and_refuses_a_corrupted_result(self) -> None:
        from g4_resident import JaxEngine, SelfCheckFailed, self_check

        self.assertGreater(self_check(self.engine()), 0)

        class OneValueOff(JaxEngine):
            def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
                y, secs, _ = super().run(handle, x, m)
                y = bytes([y[0] ^ 1]) + y[1:]
                return y, secs, rows_digest(y, handle[0].k)

        with self.assertRaises(SelfCheckFailed):
            self_check(OneValueOff("jax-cpu"))

    def test_loopback_with_losses(self) -> None:
        """The simulator behind the real protocol, losses both ways."""
        import resident_reference as rr

        eng = self.engine()
        server = Server(eng.matmul, chain=eng)
        addr, stop, t = server_thread(server, Dropper(5, seen=4), Dropper(7))
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.settimeout(0.02)
        client = Client(sock, addr, 4)
        layers, k, m, seed = 2, 256, 24, 9
        spec = ModelSpec(3, layers, k, 41, default_shift(k), m)
        ref = rr.reference(layers, k, m, 41, spec.shift, seed, 3)
        rng = SplitMix64(8)
        try:
            self.assertEqual(client.load_model(spec, 60).digest, ref["model_digest"])
            for c in ref["chains"]:
                out = client.run_chain(3, chain_input(seed, c["index"], m, k), m, k)
                self.assertEqual((out.digest, out.first_row[:16].hex()), (c["digest"], c["first"]))
                s = Shape(rng.dim(SMALL_DIM), rng.dim(SMALL_DIM), rng.dim(SMALL_DIM))
                a, b = rng.i8s(s.m * s.k), rng.i8s(s.n * s.k)
                self.assertEqual(client.matmul(a, b, s), reference_matmul(a, b, s))
        finally:
            stop.set()
            t.join()
            sock.close()
        self.assertGreater(client.resent + client.polls + client.load_sends - 1, 0)

    def test_tpu_absent_is_an_error(self) -> None:
        from g4_resident import JaxEngine

        try:
            JaxEngine("tpu")
        except RuntimeError:
            return
        self.skipTest("a TPU is present")

    def test_server_refuses_jax_cpu_without_resident(self) -> None:
        out = subprocess.run([sys.executable, str(HERE / "server.py"), "--device", "jax-cpu", "--self-check-only"],
                             capture_output=True, text=True, timeout=120)
        self.assertEqual(out.returncode, 2)
        self.assertIn("needs --resident", out.stderr)


def free_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def start(cmd: list[str]) -> subprocess.Popen:
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True)
    while True:
        line = proc.stdout.readline() if proc.stdout else ""
        if "listening" in line:
            return proc
        if not line:
            proc.wait()
            raise RuntimeError(f"{cmd} exited before listening")


@unittest.skipUnless(HAVE_NUMPY and os.environ.get("OFFLOAD_SERVER"), "needs numpy and OFFLOAD_SERVER")
class SameOutcomesAsRust(unittest.TestCase):
    """The same LoadModel and chain datagrams to the Rust server and to the
    Python one (numpy engine): same model digest, chain digest, first row
    (the timings differ)."""

    def outcomes(self, cmd: list[str]) -> list[tuple[int, Any]]:
        port = free_port()
        proc = start(cmd + ["--listen", f"127.0.0.1:{port}"])
        try:
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sock.settimeout(0.02)
            client = Client(sock, ("127.0.0.1", port), 8)
            got: list[tuple[int, Any]] = []
            for spec in (ModelSpec(1, 3, 200, 42, default_shift(200)), ModelSpec(2, 2, 1024, 43, 9)):
                got.append((0, client.load_model(spec).digest))
                for index in range(2):
                    m = 3 + 30 * index
                    out = client.run_chain(spec.id, chain_input(7, index, m, spec.k), m, spec.k)
                    got.append((1, (out.digest, out.first_row, out.model_digest, out.layers)))
            sock.close()
            return got
        finally:
            proc.terminate()
            proc.wait()

    def test_same_outcomes(self) -> None:
        rust = self.outcomes([os.environ["OFFLOAD_SERVER"], "--threads", "2"])
        py = self.outcomes([sys.executable, str(HERE / "server.py"), "--resident"])
        self.assertEqual(len(rust), 6)
        self.assertEqual(rust, py)


@unittest.skipUnless(HAVE_NUMPY and os.environ.get("OFFLOAD_GUEST"), "needs numpy and OFFLOAD_GUEST")
class RustGuest(unittest.TestCase):
    def guest(self, port: int, *extra: str) -> subprocess.CompletedProcess:
        return subprocess.run([os.environ["OFFLOAD_GUEST"], "127.0.0.1", str(port), "--resident", "3:256:24",
                               "--chains", "3", "--seed", "1234", "--model-seed", "99", *extra],
                              capture_output=True, text=True, timeout=600)

    def test_guest_against_python_server_with_losses(self) -> None:
        import resident_reference as rr

        port = free_port()
        srv = start([sys.executable, str(HERE / "server.py"), "--resident", "--listen", f"127.0.0.1:{port}",
                     "--drop-in", "13", "--drop-out", "17"])
        try:
            out = self.guest(port, "--naive", "2:128:16")
        finally:
            srv.terminate()
            srv.wait()
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn("G4R DONE ok=true chains=3/3 naive=match local=3/3", out.stdout)
        ref = rr.reference(3, 256, 24, 99, default_shift(256), 1234, 3)
        self.assertEqual(rr.check(ref, out.stdout)[:2], (True, 3))

    @unittest.skipUnless(HAVE_JAX, "jax is not installed")
    def test_guest_against_jax_cpu_simulator_with_losses(self) -> None:
        import resident_reference as rr

        port = free_port()
        srv = start([sys.executable, str(HERE / "server.py"), "--resident", "--device", "jax-cpu",
                     "--listen", f"127.0.0.1:{port}", "--drop-in", "13", "--drop-out", "17"])
        try:
            out = self.guest(port, "--naive", "2:128:16")
        finally:
            srv.terminate()
            srv.wait()
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn("G4R DONE ok=true chains=3/3 naive=match local=3/3", out.stdout)
        ref = rr.reference(3, 256, 24, 99, default_shift(256), 1234, 3)
        self.assertEqual(rr.check(ref, out.stdout)[:2], (True, 3))

    def test_wrong_chain_is_caught(self) -> None:
        """A server whose chain is wrong but self-consistent (one value of
        the final matrix changed, digest recomputed): the guest's own check
        fails, and so does the host reference."""
        import resident_reference as rr

        class OneValueOff(PyChainEngine):
            def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
                y, secs, _ = super().run(handle, x, m)
                k = handle[0].k
                y = bytes([y[0] ^ 1]) + y[1:]
                return y, secs, rows_digest(y, k)

        server = Server(reference_matmul, chain=OneValueOff())
        addr, stop, t = server_thread(server, Dropper(0), Dropper(0))
        try:
            out = subprocess.run([os.environ["OFFLOAD_GUEST"], "127.0.0.1", str(addr[1]), "--resident", "2:32:4",
                                  "--chains", "2", "--seed", "5", "--model-seed", "6"],
                                 capture_output=True, text=True, timeout=300)
        finally:
            stop.set()
            t.join()
        self.assertEqual(out.returncode, 1, out.stdout)
        self.assertIn("local=MISMATCH", out.stdout)
        self.assertIn("G4R DONE ok=false", out.stdout)
        ref = rr.reference(2, 32, 4, 6, default_shift(32), 5, 2)
        self.assertFalse(rr.check(ref, out.stdout)[0])


if __name__ == "__main__":
    unittest.main(verbosity=2)
