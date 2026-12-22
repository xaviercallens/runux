# SPDX-License-Identifier: GPL-2.0-only
"""Tests of the Python G4 offload server (tools/tpu_offload).

Run: python3 tools/tpu_offload/test_server.py
Without torch, the protocol tests run against the pure-Python integer
product and the torch tests are skipped. Optional environment:
  OFFLOAD_SERVER  path of the Rust offload-server: replies compared byte for
                  byte with the Python server's on the same datagrams
  OFFLOAD_GUEST   path of the Rust offload-guest (built for the host): the
                  real client against the Python server, with losses (torch)
"""

from __future__ import annotations

import os
import re
import socket
import struct
import subprocess
import sys
import threading
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from g4_protocol import (  # noqa: E402
    CHUNK, FLAG_ACK, HEADER, MAX_DIM, MISSING, POLL, REFUSED, REQUEST, RESULT, SERVER_BYTES, SERVER_MEMORY,
    SMALL_DIM, Assembly, Bitmap, Done, Dropper, Header, Partial, Server, Shape, SplitMix64, HELLO, WELCOME,
    bench_inputs, chunk_datagrams, chunks, digest, reference_matmul, serve,
)

try:
    import torch  # noqa: F401
    import numpy  # noqa: F401
    HAVE_TORCH = True
except ImportError:
    HAVE_TORCH = False

ADDR = ("10.0.2.15", 7777)


def decode_all(ds: list[bytes]) -> list[tuple[Header, bytes]]:
    out = []
    for d in ds:
        r = Header.decode(d)
        assert r is not None
        out.append(r)
    return out


def i32s(b: bytes) -> list[int]:
    return list(struct.unpack(f"<{len(b) // 4}i", b))


def constant_product(a: bytes, b: bytes, shape: Shape) -> bytes:
    """The product of two constant matrices (``k * x * y`` everywhere);
    asserts the inputs are constant. Used where a test is about memory, not
    arithmetic, and the Python loop would be too slow."""
    assert len(set(a)) == 1 and len(set(b)) == 1
    x, y = struct.unpack("bb", bytes([a[0], b[0]]))
    return struct.pack(f"<{shape.m * shape.n}i", *([shape.k * x * y] * (shape.m * shape.n)))


class FakeClock:
    def __init__(self) -> None:
        self.t = 100.0

    def __call__(self) -> float:
        return self.t


class Protocol(unittest.TestCase):
    def test_header_round_trip_and_rejects(self) -> None:
        h = Header(RESULT, FLAG_ACK, 700, 0xDEADBEEF, Shape(512, 3, 17), 749, 32)
        d = h.encode(b"xyz")
        self.assertEqual(len(d), HEADER + 3)
        self.assertEqual(Header.decode(d), (h, b"xyz"))
        self.assertTrue(h.ack())
        self.assertIsNone(Header.decode(d[:HEADER - 1]))
        for at, v in ((0, ord("X")), (2, 99), (3, 2)):
            bad = bytearray(d)
            bad[at] = v
            self.assertIsNone(Header.decode(bytes(bad)))
        # Byte layout of lib.rs, field by field.
        self.assertEqual(d[:4], b"G4\x04\x01")
        self.assertEqual(d[4:8], (0xDEADBEEF).to_bytes(4, "little"))
        self.assertEqual(d[8:20], struct.pack("<6H", 512, 3, 17, 700, 749, 32))

    def test_chunk_sizes_fit_a_frame(self) -> None:
        largest = Shape.cube(MAX_DIM)
        self.assertLessEqual(HEADER + CHUNK, 1472)
        self.assertEqual(chunks(largest.request_bytes()), 375)
        self.assertEqual(chunks(largest.result_bytes()), 749)
        self.assertLessEqual(HEADER + -(-chunks(largest.result_bytes()) // 8), 1472)
        self.assertEqual((chunks(0), chunks(CHUNK), chunks(CHUNK + 1)), (1, 1, 2))

    def test_bitmap_basics(self) -> None:
        b = Bitmap(20)
        self.assertTrue(b.insert(0) and b.insert(9) and b.insert(19))
        self.assertFalse(b.insert(9) or b.insert(20))
        self.assertEqual(b.count(), 3)
        self.assertEqual(b.as_bytes(), bytes([0b1, 0b10, 0b1000]))
        self.assertEqual(b.missing(3), [1, 2, 3])
        self.assertEqual(len(b.missing(0)), 17)
        c = Bitmap.from_bytes(bytes([0xFF, 0x02, 0xF8, 0xFF]), 20)
        self.assertEqual(c.count(), 10)
        self.assertTrue(c.contains(19) and not c.contains(20) and c.contains(9) and not c.contains(8))
        self.assertEqual(Bitmap.from_bytes(b"", 20).count(), 0)
        f = Bitmap(3)
        for i in range(3):
            self.assertTrue(f.insert(i))
        self.assertTrue(f.full() and f.missing(5) == [])

    def test_assembly_rejects_wrong_chunks(self) -> None:
        asm = Assembly(CHUNK + 10)
        self.assertFalse(asm.put(0, 1, bytes(CHUNK)))
        self.assertFalse(asm.put(2, 2, bytes(10)))
        self.assertFalse(asm.put(1, 2, bytes(9)))
        self.assertTrue(asm.put(1, 2, bytes([7]) * 10))
        self.assertFalse(asm.complete())
        self.assertTrue(asm.put(0, 2, bytes([5]) * CHUNK))
        self.assertTrue(asm.complete())
        self.assertEqual(asm.bytes[CHUNK], 7)

    def test_dropper_drops_every_nth(self) -> None:
        d = Dropper(3)
        self.assertEqual([d.drop_next() for _ in range(7)], [False, False, True, False, False, True, False])
        self.assertEqual(d.dropped, 2)
        never = Dropper(0)
        self.assertFalse(any(never.drop_next() for _ in range(100)))

    def test_reference_matches_kcore_examples(self) -> None:
        # 2x3 times (2x3)^T, by hand.
        a = struct.pack("6b", 1, -2, 3, -128, 127, 0)
        b = struct.pack("6b", 4, 5, -6, -1, 0, 2)
        self.assertEqual(i32s(reference_matmul(a, b, Shape(2, 3, 2))), [-24, 5, 123, 128])

    def test_splitmix_and_digest_match_rust(self) -> None:
        # Values of lib.rs: SplitMix64(0) first output, and the FNV-1a of
        # its test (`digest(&[1, -7, 1 << 30])` equals kcore's).
        self.assertEqual(SplitMix64(0).next_u64(), 0xE220A8397B1DCDAF)
        self.assertEqual(digest(b""), 0xCBF29CE484222325)
        a, b = bench_inputs(1, Shape(3, 4, 5))
        self.assertEqual((len(a), len(b)), (12, 20))
        self.assertNotEqual(bench_inputs(1, Shape(3, 4, 5))[0], bench_inputs(2, Shape(3, 4, 5))[0])


class ServerLogic(unittest.TestCase):
    def test_windows_and_recovers_from_lost_chunks(self) -> None:
        """lib.rs `server_windows_and_recovers_from_lost_chunks`, same counts."""
        server = Server(reference_matmul)
        rng = SplitMix64(7)
        shape = Shape.cube(64)
        a, b = rng.i8s(64 * 64), rng.i8s(64 * 64)
        request = a + b
        count = chunks(len(request))
        self.assertEqual(count, 6)
        w = 4
        burst = chunk_datagrams(REQUEST, 5, shape, request, [0, 1, 2, 3], w)
        self.assertEqual([h.ack() for h, _ in decode_all(burst)], [False, False, False, True])
        self.assertEqual(server.handle(ADDR, burst[0]), [])
        self.assertEqual(server.handle(ADDR, burst[2]), [])
        answer = decode_all(server.handle(ADDR, burst[3]))
        self.assertEqual(answer[0][0].kind, MISSING)
        held = Bitmap.from_bytes(answer[0][1], count)
        self.assertEqual(held.missing(0), [1, 4, 5])
        results: list[bytes] = []
        for d in chunk_datagrams(REQUEST, 5, shape, request, held.missing(w), w):
            results.extend(server.handle(ADDR, d))
        res = decode_all(results)
        self.assertEqual(len(res), 4)
        self.assertTrue(all(h.kind == RESULT and h.count == 12 for h, _ in res))
        self.assertEqual(sum(h.ack() for h, _ in res), 1)
        self.assertTrue(res[3][0].ack())
        asm = Assembly(shape.result_bytes())
        for h, data in res:
            if h.index != 2:  # result chunk 2 is lost
                self.assertTrue(asm.put(h.index, h.count, data))

        def poll(held: Bitmap) -> bytes:
            return Header(POLL, 0, 0, 5, shape, 1, w).encode(held.as_bytes())

        while True:
            more = decode_all(server.handle(ADDR, poll(asm.held)))
            self.assertTrue(0 < len(more) <= 4)
            for h, data in more:
                self.assertTrue(asm.put(h.index, h.count, data))
            if asm.complete():
                break
        self.assertEqual(bytes(asm.bytes), reference_matmul(a, b, shape))
        self.assertEqual(server.stats.computed, 1)
        self.assertEqual(server.stats.result_chunks_sent, 13)
        self.assertEqual(server.stats.result_chunks_resent, 1)
        self.assertEqual(len(server.computed), 1)
        self.assertEqual(server.handle(ADDR, burst[0]), [])
        self.assertEqual(server.stats.computed, 1)
        unknown = decode_all(server.handle(ADDR, Header.new(POLL, 99, shape).encode()))
        self.assertEqual(unknown[0][0].kind, MISSING)
        self.assertEqual(Bitmap.from_bytes(unknown[0][1], count).count(), 0)

    def test_refuses_bad_shapes_and_junk(self) -> None:
        server = Server(reference_matmul)
        for shape in (Shape(0, 1, 1), Shape(513, 1, 1), Shape(1, 1, 513), Shape(1, 513, 1)):
            out = decode_all(server.handle(ADDR, Header.new(REQUEST, 1, shape).encode(b"\0")))
            self.assertEqual(out[0][0].kind, REFUSED)
        self.assertEqual(server.handle(ADDR, b"not a G4 datagram"), [])
        self.assertEqual((server.stats.refused, server.stats.ignored), (4, 1))

    def test_hello_echoes(self) -> None:
        server = Server(reference_matmul)
        out = decode_all(server.handle(ADDR, Header.new(HELLO, 42, Shape.cube(0)).encode(b"ping")))
        self.assertEqual((out[0][0].kind, out[0][0].id, out[0][1]), (WELCOME, 42, b"ping"))

    def test_forgets_the_oldest(self) -> None:
        server = Server(reference_matmul)
        shape = Shape(1, 1, 1)
        for i in range(SERVER_MEMORY + 10):
            self.assertEqual(len(server.handle(ADDR, Header.new(REQUEST, i, shape).encode(bytes([3, 4])))), 1)
        self.assertEqual(len(server.entries), SERVER_MEMORY)
        self.assertNotIn((ADDR, 0), server.entries)

    def test_bounds_its_bytes(self) -> None:
        server = Server(reference_matmul)
        shape = Shape.cube(MAX_DIM)
        per = shape.request_bytes()
        for i in range(SERVER_BYTES // per + 20):
            d = Header(REQUEST, 0, 0, i, shape, 375, 0).encode(bytes(CHUNK))
            self.assertEqual(server.handle(ADDR, d), [])
        self.assertEqual(server.nbytes, sum(e.nbytes() for e in server.entries.values()))
        self.assertEqual(len(server.entries), SERVER_BYTES // per)
        self.assertLessEqual(server.nbytes, SERVER_BYTES)
        self.assertNotIn((ADDR, 0), server.entries)

    def test_bounds_its_bytes_when_requests_complete(self) -> None:
        server = Server(constant_product)
        shape = Shape(MAX_DIM, 3, MAX_DIM)
        request = bytes([1]) * shape.request_bytes()
        self.assertEqual(chunks(len(request)), 3)

        def send(i: int, idx: int) -> list[bytes]:
            end = min((idx + 1) * CHUNK, len(request))
            return server.handle(ADDR, Header(REQUEST, 0, idx, i, shape, 3, 0).encode(request[idx * CHUNK:end]))

        ids = 200
        for i in range(ids):
            self.assertEqual(send(i, 0), [])
        for i in range(ids):
            self.assertEqual(send(i, 1), [])
            out = send(i, 2)
            self.assertTrue(out)
            self.assertIn((ADDR, i), server.entries)
            self.assertLessEqual(server.nbytes, SERVER_BYTES)
            self.assertEqual(server.nbytes, sum(e.nbytes() for e in server.entries.values()))
        self.assertEqual(server.stats.computed, ids)
        self.assertEqual(len(server.entries), len(server.order))
        self.assertEqual(len(server.entries), SERVER_BYTES // shape.result_bytes())
        h, data = decode_all(out)[0]
        self.assertEqual(i32s(data)[:3], [3, 3, 3])

    def test_keeps_one_entry_over_its_bytes(self) -> None:
        server = Server(reference_matmul)
        key = (ADDR, 7)
        big = Done(Shape(1, 1, 1), bytes(SERVER_BYTES + 4), Bitmap(1), 0, 0.0)
        server.remember((ADDR, 6), Partial(Shape(1, 1, 1), Assembly(2)), True)
        server.remember(key, big, True)
        self.assertEqual(len(server.order), 1)
        self.assertIn(key, server.entries)
        self.assertEqual(server.nbytes, SERVER_BYTES + 4)

    def test_repeated_polls_within_the_gap_are_ignored(self) -> None:
        clock = FakeClock()
        server = Server(reference_matmul, clock=clock)
        shape = Shape(40, 8, 40)  # 6400-byte result: 5 chunks
        rng = SplitMix64(3)
        req = rng.i8s(shape.request_bytes())
        first = server.handle(ADDR, chunk_datagrams(REQUEST, 9, shape, req, [0], 2)[0])
        self.assertEqual(len(first), 2)
        poll = Header(POLL, 0, 0, 9, shape, 1, 2).encode(Bitmap(5).as_bytes())
        # Same count (0) as the burst answered at clock t, within 5 ms: ignored.
        clock.t += 0.004
        self.assertEqual(server.handle(ADDR, poll), [])
        self.assertEqual(server.stats.repeats, 1)
        clock.t += 0.002
        self.assertEqual(len(server.handle(ADDR, poll)), 2)

    def test_reused_id_other_shape_is_ignored(self) -> None:
        server = Server(reference_matmul)
        s1, s2 = Shape(1, 1, 1), Shape(2, 1, 1)
        self.assertEqual(len(server.handle(ADDR, Header.new(REQUEST, 1, s1).encode(b"\x02\x03"))), 1)
        self.assertEqual(server.handle(ADDR, Header.new(REQUEST, 1, s2).encode(b"\x01\x01\x01")), [])
        out = decode_all(server.handle(ADDR, Header.new(POLL, 1, s2).encode()))
        self.assertEqual((out[0][0].kind, out[0][1]), (MISSING, b""))
        self.assertEqual(server.stats.computed, 1)


class Client:
    """The client of lib.rs (`Client::matmul`), for the loopback tests."""

    def __init__(self, sock: socket.socket, server: tuple[str, int], window: int, max_polls: int = 400) -> None:
        self.sock, self.server, self.window, self.max_polls = sock, server, window, max_polls
        self.next_id = 1
        self.polls = self.resent = 0

    def matmul(self, a: bytes, b: bytes, shape: Shape) -> bytes:
        i = self.next_id
        self.next_id += 1
        request = a + b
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

        send(chunk_datagrams(REQUEST, i, shape, request, burst(Bitmap(req_count)), self.window))
        result = Assembly(shape.result_bytes())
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
            if h.kind == RESULT:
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
                send(chunk_datagrams(REQUEST, i, shape, request, burst(held), self.window))
            elif h.kind == REFUSED:
                raise ValueError("refused")


def run_server_thread(matmul, drop_in: int, drop_out: int):  # type: ignore[no-untyped-def]
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    sock.settimeout(0.005)
    server = Server(matmul)
    din, dout = Dropper(drop_in), Dropper(drop_out)
    stop = threading.Event()
    t = threading.Thread(target=serve, args=(sock, din, dout, server, lambda *_: stop.is_set()), daemon=True)
    t.start()
    return sock.getsockname(), server, din, dout, stop, t


class Loopback(unittest.TestCase):
    """Real UDP sockets on the loopback, datagrams lost both ways."""

    def loopback(self, matmul, window: int, shapes: list[Shape], random: int, max_dim: int) -> None:  # type: ignore[no-untyped-def]
        addr, server, din, dout, stop, t = run_server_thread(matmul, 5, 7)
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.settimeout(0.01)
        client = Client(sock, addr, window)
        rng = SplitMix64(42)
        all_shapes = list(shapes) + [Shape(rng.dim(max_dim), rng.dim(max_dim), rng.dim(max_dim)) for _ in range(random)]
        try:
            for n, shape in enumerate(all_shapes):
                a, b = rng.i8s(shape.m * shape.k), rng.i8s(shape.n * shape.k)
                self.assertEqual(client.matmul(a, b, shape), reference_matmul(a, b, shape), f"request {n} {shape}")
        finally:
            stop.set()
            t.join()
            sock.close()
        self.assertTrue(din.dropped > 0 and dout.dropped > 0)
        self.assertGreater(client.resent, 0)
        self.assertGreater(server.stats.result_chunks_resent, 0)
        self.assertEqual(server.stats.refused, 0)

    def test_loopback_with_losses_is_exact(self) -> None:
        self.loopback(reference_matmul, 0, [Shape(SMALL_DIM, 8, SMALL_DIM)], 40, 24)

    def test_loopback_windowed_with_losses_is_exact(self) -> None:
        self.loopback(reference_matmul, 4, [Shape(48, 40, 48)], 10, 32)

    @unittest.skipUnless(HAVE_TORCH, "torch is not installed")
    def test_loopback_large_torch_with_losses_is_exact(self) -> None:
        from g4_compute import Torch

        self.loopback(Torch("cpu", "float32"), 16, [Shape.cube(MAX_DIM), Shape(300, 77, 450)], 10, SMALL_DIM)


@unittest.skipUnless(HAVE_TORCH, "torch is not installed")
class TorchCompute(unittest.TestCase):
    def test_both_ariths_equal_the_integer_loop(self) -> None:
        from g4_compute import Torch

        rng = SplitMix64(11)
        shapes = [Shape(rng.dim(SMALL_DIM), rng.dim(SMALL_DIM), rng.dim(SMALL_DIM)) for _ in range(40)]
        shapes += [Shape(3, MAX_DIM, 5), Shape(1, 1, 1)]
        for arith in ("float32", "int32"):
            mm = Torch("cpu", arith)
            for s in shapes:
                a, b = rng.i8s(s.m * s.k), rng.i8s(s.n * s.k)
                self.assertEqual(mm(a, b, s), reference_matmul(a, b, s), f"{arith} {s}")

    def test_self_check_passes_and_reaches_the_bound(self) -> None:
        from g4_compute import Torch, integer_reference, self_check, self_check_cases

        for arith in ("float32", "int32"):
            self_check(Torch("cpu", arith, threads=2))
        name, s, a, b = self_check_cases()[0]
        self.assertEqual(i32s(integer_reference(__import__("torch"), a, b, s))[0], 1 << 23)

    def test_self_check_catches_an_inexact_device(self) -> None:
        """A product with bfloat16 output (what the proof excludes) must be
        caught by the start-up check."""
        import torch
        from g4_compute import SelfCheckFailed, Torch, self_check

        class Bf16Output(Torch):
            def __call__(self, a: bytes, b: bytes, shape: Shape) -> bytes:
                ta = torch.frombuffer(bytearray(a), dtype=torch.int8).view(shape.m, shape.k).to(torch.bfloat16)
                tb = torch.frombuffer(bytearray(b), dtype=torch.int8).view(shape.n, shape.k).to(torch.bfloat16)
                return (ta @ tb.T).to(torch.int32).contiguous().numpy().tobytes()

        with self.assertRaises(SelfCheckFailed):
            self_check(Bf16Output("cpu", "float32"))

    def test_float32_bound_is_real(self) -> None:
        """Above k = 1024 a float32 sum of int8 products can round: 1024
        products of 2^14, one of 0 and one of 1 sum to 2^24 + 1, which is
        not a float32. The k <= 512 limit is needed, not decorative."""
        import torch

        k = 1026
        a = torch.full((1, k), -128.0)
        b = torch.full((1, k), -128.0)
        a[0, -1], b[0, -1] = 1.0, 1.0
        a[0, -2], b[0, -2] = 0.0, 0.0
        exact = 1024 * 16384 + 1
        self.assertNotEqual(int((a @ b.T).item()), exact)
        self.assertEqual(int((a.long() @ b.long().T).item()), exact)

    def test_refuses_k_above_512(self) -> None:
        from g4_compute import Torch

        with self.assertRaises(ValueError):
            Torch("cpu", "float32")(bytes(513), bytes(513), Shape(1, 513, 1))

    def test_tpu_absent_is_an_error(self) -> None:
        """Without TorchTPU, asking for the TPU fails before serving."""
        from g4_compute import Torch

        try:
            Torch("tpu")
        except Exception:
            return
        self.skipTest("a tpu device is present: the start-up self-check is what guards it")


def free_port() -> int:
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


@unittest.skipUnless(os.environ.get("OFFLOAD_SERVER"), "OFFLOAD_SERVER (Rust offload-server) not given")
class SameRepliesAsRust(unittest.TestCase):
    """The same datagrams to the Rust server and to the Python one: every
    reply equal byte for byte, losses included."""

    def script(self) -> list[tuple[bytes, float]]:
        """Datagrams with the pause after each (polls of equal count are
        spaced past REPEAT_GAP so timing cannot change an answer)."""
        rng = SplitMix64(99)
        out: list[tuple[bytes, float]] = [(Header.new(HELLO, 1, Shape.cube(0)).encode(b"hi"), 0)]
        for i, (shape, w) in enumerate([(Shape(40, 33, 50), 3), (Shape(64, 64, 64), 0), (Shape(5, 7, 3), 1)]):
            rid = 100 + i
            req = rng.i8s(shape.request_bytes())
            n = chunks(len(req))
            first = list(range(min(n, w or n)))
            for j, d in enumerate(chunk_datagrams(REQUEST, rid, shape, req, first, w)):
                if j != 1:  # chunk 1 lost
                    out.append((d, 0))
            out.append((Header(POLL, 0, 0, rid, shape, 1, w).encode(), 0.02))
            rest = [j for j in range(n) if j == 1 or j >= len(first)]
            for d in chunk_datagrams(REQUEST, rid, shape, req, rest, w):
                out.append((d, 0))
            m = chunks(shape.result_bytes())
            held = Bitmap(m)
            for j in range(0, m, 2):
                held.insert(j)
                out.append((Header(POLL, 0, 0, rid, shape, 1, w).encode(held.as_bytes()), 0.02))
        out.append((Header.new(REQUEST, 7, Shape(513, 1, 1)).encode(b"\0"), 0))
        out.append((b"junk", 0))
        return out

    def replies(self, cmd: list[str], port: int) -> list[list[bytes]]:
        proc = subprocess.Popen(cmd + ["--listen", f"127.0.0.1:{port}"], stdout=subprocess.PIPE, text=True)
        try:
            while "listening" not in (proc.stdout.readline() if proc.stdout else "listening"):
                pass
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sock.bind(("127.0.0.1", 0))
            sock.settimeout(0.5)
            got = []
            for d, pause in self.script():
                sock.sendto(d, ("127.0.0.1", port))
                time.sleep(pause + 0.05)
                sock.settimeout(0.05)
                these = []
                while True:
                    try:
                        these.append(sock.recvfrom(2048)[0])
                    except socket.timeout:
                        break
                got.append(these)
            sock.close()
            return got
        finally:
            proc.terminate()
            proc.wait()

    def test_same_replies(self) -> None:
        rust = self.replies([os.environ["OFFLOAD_SERVER"]], free_port())
        args = [sys.executable, str(HERE / "server.py")] if HAVE_TORCH else []
        if not args:
            self.skipTest("the Python server needs torch")
        py = self.replies(args, free_port())
        self.assertEqual(len(rust), len(py))
        self.assertGreater(sum(len(r) for r in rust), 50)
        for n, (r, p) in enumerate(zip(rust, py)):
            self.assertEqual(r, p, f"datagram {n}")


@unittest.skipUnless(HAVE_TORCH and os.environ.get("OFFLOAD_GUEST"), "needs torch and OFFLOAD_GUEST")
class RustClient(unittest.TestCase):
    def test_rust_client_against_python_server_with_losses(self) -> None:
        port = free_port()
        srv = subprocess.Popen([sys.executable, str(HERE / "server.py"), "--listen", f"127.0.0.1:{port}",
                                "--drop-in", "13", "--drop-out", "17"], stdout=subprocess.PIPE, text=True)
        try:
            while "listening" not in (srv.stdout.readline() if srv.stdout else "listening"):
                pass
            seed = 12345
            out = subprocess.run([os.environ["OFFLOAD_GUEST"], "127.0.0.1", str(port), "--requests", "30",
                                  "--samples", "3", "--seed", str(seed), "--large", "512", "--large-samples", "1"],
                                 capture_output=True, text=True, timeout=600)
        finally:
            srv.terminate()
            srv.wait()
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
        self.assertIn("G4 DONE exact=30/30 large_exact=1/1", out.stdout)
        a, b = bench_inputs(seed, Shape.cube(512))
        from g4_compute import Torch

        want = digest(Torch("cpu", "int32")(a, b, Shape.cube(512)))
        m = re.search(r"G4B CHECK shape=512x512x512 .* digest=(0x[0-9a-f]+) offload_digest=(0x[0-9a-f]+)", out.stdout)
        self.assertIsNotNone(m)
        assert m is not None
        self.assertEqual(int(m.group(1), 16), want)
        self.assertEqual(int(m.group(2), 16), want)


if __name__ == "__main__":
    unittest.main(verbosity=2)
