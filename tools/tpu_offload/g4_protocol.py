# SPDX-License-Identifier: GPL-2.0-only
"""The G4/G4b offload protocol, server side, in Python.

A line-by-line port of the server half of ``tools/offload/src/lib.rs``
(``Header``, ``Bitmap``, ``Assembly``, ``chunk_datagrams``, ``Server``,
``Dropper``, ``serve``); the byte layout and every rule are those of the Rust
code, which stays the reference (docs/G4_OFFLOAD.md). This module needs no
third-party package: the product itself is a function given to ``Server``
(``g4_compute.py`` has the torch ones, ``reference_matmul`` below is a plain
integer one).

Every datagram starts with a 20-byte little-endian header: magic ``G4``,
kind, flags (bit 0: ACK), request id (u32), ``m``, ``k``, ``n`` (u16 each),
chunk index, chunk count, window (u16 each). A request is ``a`` (``m x k``
int8) then ``b`` (``n x k`` int8) cut into 1400-byte chunks; the result is
``c`` (``m x n`` int32, little-endian) cut the same way.
"""

from __future__ import annotations

import socket
import struct
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Callable, Optional, Union

MAGIC = b"G4"
HEADER = 20
CHUNK = 1400
MAX_DIM = 512
SMALL_DIM = 64
SERVER_MEMORY = 1024
SERVER_BYTES = 64 << 20
FLAG_ACK = 1
# Seconds: a poll holding as many result chunks as the last one answered for
# the same request, less than this long ago, is not answered (lib.rs).
REPEAT_GAP = 0.005

HELLO, WELCOME, REQUEST, RESULT, POLL, MISSING, REFUSED = 1, 2, 3, 4, 5, 6, 7
KINDS = (HELLO, WELCOME, REQUEST, RESULT, POLL, MISSING, REFUSED)

_HEADER = struct.Struct("<2sBBIHHHHHH")
assert _HEADER.size == HEADER


@dataclass(frozen=True)
class Shape:
    m: int
    k: int
    n: int

    @staticmethod
    def cube(d: int) -> "Shape":
        return Shape(d, d, d)

    def valid(self) -> bool:
        return 1 <= self.m <= MAX_DIM and 1 <= self.k <= MAX_DIM and 1 <= self.n <= MAX_DIM

    def request_bytes(self) -> int:
        return (self.m + self.n) * self.k

    def result_bytes(self) -> int:
        return 4 * self.m * self.n

    def macs(self) -> int:
        return self.m * self.k * self.n


def chunks(nbytes: int) -> int:
    """Chunks needed for ``nbytes`` bytes (at least one)."""
    return max(1, -(-nbytes // CHUNK))


class Bitmap:
    """A set of chunk indices ``0..len``, as the bit string sent on the wire
    (chunk ``i`` in bit ``i % 8`` of byte ``i // 8``)."""

    __slots__ = ("bits", "len", "set")

    def __init__(self, length: int) -> None:
        self.bits = bytearray(-(-length // 8))
        self.len = length
        self.set = 0

    @staticmethod
    def from_bytes(data: bytes, length: int) -> "Bitmap":
        """Bits past ``length`` are ignored, missing bytes read as zero."""
        b = Bitmap(length)
        for i in range(length):
            byte = i // 8
            if byte < len(data) and data[byte] & (1 << (i % 8)):
                b.insert(i)
        return b

    def contains(self, i: int) -> bool:
        return 0 <= i < self.len and bool(self.bits[i // 8] & (1 << (i % 8)))

    def insert(self, i: int) -> bool:
        """Add ``i``; true if it was not there yet."""
        if i >= self.len or self.contains(i):
            return False
        self.bits[i // 8] |= 1 << (i % 8)
        self.set += 1
        return True

    def count(self) -> int:
        return self.set

    def full(self) -> bool:
        return self.set == self.len

    def as_bytes(self) -> bytes:
        return bytes(self.bits)

    def missing(self, window: int) -> list[int]:
        """The first ``window`` indices (all if 0) not in the set."""
        limit = self.len if window == 0 else window
        out: list[int] = []
        for i in range(self.len):
            if len(out) >= limit:
                break
            if not self.contains(i):
                out.append(i)
        return out


@dataclass(frozen=True)
class Header:
    kind: int
    flags: int
    index: int
    id: int
    shape: Shape
    count: int
    window: int

    @staticmethod
    def new(kind: int, id: int, shape: Shape) -> "Header":
        return Header(kind, 0, 0, id, shape, 1, 0)

    def encode(self, data: bytes = b"") -> bytes:
        s = self.shape
        return _HEADER.pack(MAGIC, self.kind, self.flags, self.id & 0xFFFF_FFFF, s.m & 0xFFFF, s.k & 0xFFFF,
                            s.n & 0xFFFF, self.index, self.count, self.window) + bytes(data)

    @staticmethod
    def decode(datagram: bytes) -> Optional[tuple["Header", bytes]]:
        """The header and data of a datagram, or None if it is not ours."""
        if len(datagram) < HEADER:
            return None
        magic, kind, flags, id_, m, k, n, index, count, window = _HEADER.unpack_from(datagram)
        if magic != MAGIC or flags & ~FLAG_ACK & 0xFF or kind not in KINDS:
            return None
        return Header(kind, flags, index, id_, Shape(m, k, n), count, window), bytes(datagram[HEADER:])

    def ack(self) -> bool:
        return bool(self.flags & FLAG_ACK)


def chunk_datagrams(kind: int, id: int, shape: Shape, data: bytes, indices: list[int], window: int) -> list[bytes]:
    """The datagrams carrying chunks ``indices`` of ``data``, the last one
    flagged ACK. Every header carries ``window``."""
    count = chunks(len(data))
    idx = [i for i in indices if i < count]
    out = []
    for pos, i in enumerate(idx):
        end = min((i + 1) * CHUNK, len(data))
        flags = FLAG_ACK if pos + 1 == len(idx) else 0
        out.append(Header(kind, flags, i, id, shape, count, window).encode(data[i * CHUNK:end]))
    return out


class Assembly:
    """Reassembly of one message cut into chunks."""

    __slots__ = ("bytes", "held")

    def __init__(self, length: int) -> None:
        self.bytes = bytearray(length)
        self.held = Bitmap(chunks(length))

    def count(self) -> int:
        return self.held.len

    def put(self, index: int, count: int, data: bytes) -> bool:
        """Store chunk ``index``; false if the index or its length is wrong."""
        if count != self.count() or index >= count:
            return False
        start = index * CHUNK
        end = min(start + CHUNK, len(self.bytes))
        if len(data) != end - start:
            return False
        self.bytes[start:end] = data
        self.held.insert(index)
        return True

    def complete(self) -> bool:
        return self.held.full()


@dataclass
class Partial:
    shape: Shape
    asm: Assembly

    def nbytes(self) -> int:
        return len(self.asm.bytes)


@dataclass
class Done:
    """The result, the result chunks sent so far, and the number of chunks
    the client held when last answered, with the time of that answer."""

    shape: Shape
    c: bytes
    sent: Bitmap
    last_count: int
    last_at: float

    def nbytes(self) -> int:
        return len(self.c)


Entry = Union[Partial, Done]
Key = tuple[object, int]
# The product: (a bytes, b bytes, shape) -> c as little-endian int32 bytes.
Matmul = Callable[[bytes, bytes, Shape], bytes]


@dataclass
class ServerStats:
    received: int = 0
    ignored: int = 0
    computed: int = 0
    polls: int = 0
    missing_sent: int = 0
    result_chunks_sent: int = 0
    result_chunks_resent: int = 0
    refused: int = 0
    hellos: int = 0
    repeats: int = 0


@dataclass
class Computed:
    shape: Shape
    threads: int
    seconds: float


@dataclass
class Server:
    """The server as a function of the datagrams it receives: no socket, so
    tests can drive it and lose datagrams on purpose."""

    matmul: Matmul
    threads: int = 1
    entries: dict[Key, Entry] = field(default_factory=dict)
    order: deque[Key] = field(default_factory=deque)
    nbytes: int = 0
    stats: ServerStats = field(default_factory=ServerStats)
    computed: list[Computed] = field(default_factory=list)
    clock: Callable[[], float] = time.monotonic

    def remember(self, key: Key, entry: Entry, is_new: bool) -> None:
        self.nbytes += entry.nbytes()
        self.entries[key] = entry
        if is_new:
            self.order.append(key)
        self.evict(key)

    def evict(self, keep: Key) -> None:
        """Drop the oldest entries other than ``keep`` while there are too
        many or they hold too many bytes; ``keep`` alone may exceed
        SERVER_BYTES."""
        while len(self.order) > SERVER_MEMORY or (self.nbytes > SERVER_BYTES and len(self.order) > 1):
            at = next((i for i, k in enumerate(self.order) if k != keep), None)
            if at is None:
                break
            old = self.order[at]
            del self.order[at]
            e = self.entries.pop(old, None)
            if e is not None:
                self.nbytes -= e.nbytes()

    def compute(self, shape: Shape, request: bytearray) -> bytes:
        start = time.perf_counter()
        split = shape.m * shape.k
        c = self.matmul(bytes(request[:split]), bytes(request[split:]), shape)
        if len(c) != shape.result_bytes():
            raise ValueError(f"product of {shape} has {len(c)} bytes")
        self.computed.append(Computed(shape, self.threads, time.perf_counter() - start))
        self.stats.computed += 1
        return c

    def result_burst(self, h: Header, c: bytes, held: Bitmap, sent: Bitmap) -> list[bytes]:
        nxt = held.missing(h.window)
        out = chunk_datagrams(RESULT, h.id, h.shape, c, nxt, h.window)
        self.stats.result_chunks_sent += len(out)
        for i in nxt:
            if not sent.insert(i):
                self.stats.result_chunks_resent += 1
        return out

    def handle(self, sender: object, datagram: bytes) -> list[bytes]:
        """The datagrams to send back to ``sender`` in answer to ``datagram``."""
        self.stats.received += 1
        decoded = Header.decode(datagram)
        if decoded is None:
            self.stats.ignored += 1
            return []
        h, data = decoded
        key = (sender, h.id)

        def reply(kind: int, payload: bytes) -> bytes:
            return Header.new(kind, h.id, h.shape).encode(payload)

        if h.kind == HELLO:
            self.stats.hellos += 1
            return [reply(WELCOME, data)]
        if h.kind == REQUEST:
            if not h.shape.valid():
                self.stats.refused += 1
                return [reply(REFUSED, b"")]
            known = self.entries.pop(key, None)
            is_new = known is None
            if known is not None:
                self.nbytes -= known.nbytes()
                entry: Entry = known
            else:
                entry = Partial(h.shape, Assembly(h.shape.request_bytes()))
            out: list[bytes] = []
            if isinstance(entry, Partial) and entry.shape == h.shape:
                asm = entry.asm
                if not asm.put(h.index, h.count, data):
                    self.stats.ignored += 1
                if asm.complete():
                    c = self.compute(entry.shape, asm.bytes)
                    sent = Bitmap(chunks(len(c)))
                    out = self.result_burst(h, c, Bitmap(sent.len), sent)
                    entry = Done(entry.shape, c, sent, 0, self.clock())
                elif h.ack():
                    self.stats.missing_sent += 1
                    out = [reply(MISSING, asm.held.as_bytes())]
            else:
                # A late copy of a chunk of a finished request, or a reused id
                # with another shape: the client polls.
                self.stats.ignored += 1
            self.remember(key, entry, is_new)
            return out
        if h.kind == POLL:
            self.stats.polls += 1
            e = self.entries.pop(key, None)
            if isinstance(e, Done) and e.shape == h.shape:
                held = Bitmap.from_bytes(data, e.sent.len)
                # Polls sent while the product was computed arrive together,
                # all holding as much as the first: answer one.
                if held.count() == e.last_count and self.clock() - e.last_at < REPEAT_GAP:
                    self.stats.repeats += 1
                    self.entries[key] = e
                    return []
                out = self.result_burst(h, e.c, held, e.sent)
                e.last_count, e.last_at = held.count(), self.clock()
                self.entries[key] = e
                return out
            self.stats.missing_sent += 1
            if isinstance(e, Partial) and e.shape == h.shape:
                out = [reply(MISSING, e.asm.held.as_bytes())]
            else:
                out = [reply(MISSING, b"")]
            if e is not None:
                self.entries[key] = e
            return out
        self.stats.ignored += 1
        return []


@dataclass
class Dropper:
    """Drops every ``every``-th datagram (never when 0)."""

    every: int
    seen: int = 0
    dropped: int = 0

    def drop_next(self) -> bool:
        self.seen += 1
        drop = self.every != 0 and self.seen % self.every == 0
        self.dropped += int(drop)
        return drop


def serve(sock: socket.socket, drop_in: Dropper, drop_out: Dropper, server: Server,
          stop: Callable[[Server, Dropper, Dropper], bool]) -> None:
    """Serve on ``sock`` (which must have a timeout) until ``stop`` returns
    true; it is called before each datagram and after each timeout."""
    while not stop(server, drop_in, drop_out):
        try:
            data, sender = sock.recvfrom(2048)
        except (socket.timeout, BlockingIOError):
            continue
        if drop_in.drop_next():
            continue
        for r in server.handle(sender, data):
            if not drop_out.drop_next():
                sock.sendto(r, sender)


class SplitMix64:
    """The generator of the guest and the Rust tests (lib.rs)."""

    def __init__(self, seed: int) -> None:
        self.state = seed & 0xFFFF_FFFF_FFFF_FFFF

    def next_u64(self) -> int:
        mask = 0xFFFF_FFFF_FFFF_FFFF
        self.state = (self.state + 0x9E37_79B9_7F4A_7C15) & mask
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58_476D_1CE4_E5B9) & mask
        z = ((z ^ (z >> 27)) * 0x94D0_49BB_1331_11EB) & mask
        return z ^ (z >> 31)

    def dim(self, max_: int) -> int:
        return 1 + (self.next_u64() >> 32) % max_

    def i8s(self, length: int) -> bytes:
        return bytes((self.next_u64() >> 56) for _ in range(length))


def bench_inputs(seed: int, shape: Shape) -> tuple[bytes, bytes]:
    """The guest's G4b inputs for ``seed`` and ``shape`` (lib.rs)."""
    rng = SplitMix64(seed ^ (shape.m << 40) ^ (shape.k << 20) ^ shape.n)
    a = rng.i8s(shape.m * shape.k)
    b = rng.i8s(shape.n * shape.k)
    return a, b


def digest(c: bytes) -> int:
    """FNV-1a over the little-endian bytes of the result (lib.rs ``digest``)."""
    h = 0xCBF2_9CE4_8422_2325
    for byte in c:
        h = ((h ^ byte) * 0x0100_0000_01B3) & 0xFFFF_FFFF_FFFF_FFFF
    return h


def reference_matmul(a: bytes, b: bytes, shape: Shape) -> bytes:
    """``c = a * b^T`` in Python integers, the loop of
    ``kcore::int8::matmul_i8`` (exact: Python integers do not overflow, and
    every sum fits int32 for shapes the protocol accepts)."""
    m, k, n = shape.m, shape.k, shape.n
    av = struct.unpack(f"{m * k}b", a)
    bv = struct.unpack(f"{n * k}b", b)
    rows = [av[i * k:(i + 1) * k] for i in range(m)]
    cols = [bv[j * k:(j + 1) * k] for j in range(n)]
    c = [sum(x * y for x, y in zip(r, col)) for r in rows for col in cols]
    return struct.pack(f"<{m * n}i", *c)
