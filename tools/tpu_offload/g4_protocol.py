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

Resident model mode (lib.rs, docs/G4_OFFLOAD.md "Resident model"):
``LOAD_MODEL`` / ``MODEL_READY`` make a model of ``L`` int8 matrices
``K x K`` resident (generated from a seed on the server, never uploaded);
``CHAIN_REQUEST`` carries one input ``x`` (``M x K`` int8) with the chunking,
bursts and repairs of ``REQUEST``, and ``CHAIN_RESULT`` brings back the digest
of the chain's final matrix, its first row and the server's timings. The
chain itself is a ``ChainEngine`` given to ``Server`` (``PyChainEngine`` below
in plain Python, ``g4_resident.py`` with numpy or JAX).
"""

from __future__ import annotations

import socket
import struct
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Callable, Optional, Protocol, Union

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
LOAD_MODEL, MODEL_READY, CHAIN_REQUEST, CHAIN_RESULT = 8, 9, 10, 11
KINDS = (HELLO, WELCOME, REQUEST, RESULT, POLL, MISSING, REFUSED, LOAD_MODEL, MODEL_READY, CHAIN_REQUEST, CHAIN_RESULT)
# What a request asks for: a product (REQUEST) or a chain (CHAIN_REQUEST).
OP_MATMUL, OP_CHAIN = 0, 1
RESULT_KIND = {OP_MATMUL: RESULT, OP_CHAIN: CHAIN_RESULT}

# Resident model mode, the constants of lib.rs.
MAX_CHAIN_K = 8192
MAX_LAYERS = 64
MAX_MODEL_BYTES = 1 << 31
MAX_CHAIN_M = 4096
MAX_CHAIN_INPUT = 1 << 22
MODEL_SLOTS = 2
FIRST_ROW_MAX = 1024
CHAIN_FIXED = 40
GAMMA = 0x9E37_79B9_7F4A_7C15
MASK64 = 0xFFFF_FFFF_FFFF_FFFF
FNV_OFFSET = 0xCBF2_9CE4_8422_2325
FNV_PRIME = 0x0100_0000_01B3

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
    op: int = OP_MATMUL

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
    op: int = OP_MATMUL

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
    loads: int = 0
    chains: int = 0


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
    # Resident mode: the engine (None: LOAD_MODEL is refused), the resident
    # models oldest first, and the logs the owner empties.
    chain: Optional["ChainEngine"] = None
    models: list["Model"] = field(default_factory=list)
    loaded: list["Loaded"] = field(default_factory=list)
    chained: list["Chained"] = field(default_factory=list)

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

    def load(self, spec: "ModelSpec") -> "ModelReady":
        """Make ``spec`` resident, or find it resident (idempotent); another
        model of the same id is replaced, past MODEL_SLOTS the oldest goes."""
        assert self.chain is not None
        for m in self.models:
            if m.ready.spec.same_model(spec):
                self.loaded.append(Loaded(m.ready, False))
                return m.ready
        self.models = [m for m in self.models if m.ready.spec.id != spec.id]
        while len(self.models) >= MODEL_SLOTS:
            self.models.pop(0)
        start = time.perf_counter()
        handle, model_dig = self.chain.prepare(spec)
        ready = ModelReady(model_dig, int((time.perf_counter() - start) * 1e6), spec)
        self.models.append(Model(ready, handle))
        self.loaded.append(Loaded(ready, True))
        return ready

    def find_model(self, shape: Shape) -> Optional["Model"]:
        return next((m for m in self.models if m.ready.spec.id == shape.n), None)

    def chain_input_bytes(self, shape: Shape) -> Optional[int]:
        m = self.find_model(shape)
        if m is None or m.ready.spec.k != shape.k or not 1 <= shape.m <= MAX_CHAIN_M \
                or shape.m * shape.k > MAX_CHAIN_INPUT:
            return None
        return shape.m * shape.k

    def compute_chain(self, shape: Shape, request: bytearray) -> bytes:
        assert self.chain is not None
        start = time.perf_counter()
        model = self.find_model(shape)
        assert model is not None
        spec = model.ready.spec
        y, compute, dig = self.chain.run(model.handle, bytes(request), shape.m)
        if len(y) != shape.m * spec.k:
            raise ValueError(f"chain of {shape} has {len(y)} bytes")
        out = ChainOutcome(dig, int(compute * 1e6), 0, model.ready.digest, spec.layers,
                           bytes(y[:min(spec.k, FIRST_ROW_MAX)]))
        out.total_us = int((time.perf_counter() - start) * 1e6)
        self.stats.chains += 1
        self.chained.append(Chained(spec.id, shape.m, spec.k, spec.layers, self.threads, compute,
                                    time.perf_counter() - start, dig))
        return out.encode()

    def result_burst(self, h: Header, c: bytes, held: Bitmap, sent: Bitmap, op: int = OP_MATMUL) -> list[bytes]:
        nxt = held.missing(h.window)
        out = chunk_datagrams(RESULT_KIND[op], h.id, h.shape, c, nxt, h.window)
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
        if h.kind == LOAD_MODEL:
            spec = ModelSpec.decode(h, data) if self.chain is not None else None
            if spec is None:
                self.stats.refused += 1
                return [reply(REFUSED, b"")]
            self.stats.loads += 1
            return [reply(MODEL_READY, self.load(spec).encode())]
        if h.kind in (REQUEST, CHAIN_REQUEST):
            op = OP_MATMUL if h.kind == REQUEST else OP_CHAIN
            if op == OP_MATMUL:
                length: Optional[int] = h.shape.request_bytes() if h.shape.valid() else None
            else:
                length = self.chain_input_bytes(h.shape)
            if length is None:
                self.stats.refused += 1
                return [reply(REFUSED, b"")]
            known = self.entries.pop(key, None)
            is_new = known is None
            if known is not None:
                self.nbytes -= known.nbytes()
                entry: Entry = known
            else:
                entry = Partial(h.shape, Assembly(length), op)
            out: list[bytes] = []
            if isinstance(entry, Partial) and entry.shape == h.shape and entry.op == op:
                asm = entry.asm
                if not asm.put(h.index, h.count, data):
                    self.stats.ignored += 1
                if asm.complete():
                    if op == OP_MATMUL:
                        c = self.compute(entry.shape, asm.bytes)
                    else:
                        c = self.compute_chain(entry.shape, asm.bytes)
                    sent = Bitmap(chunks(len(c)))
                    out = self.result_burst(h, c, Bitmap(sent.len), sent, op)
                    entry = Done(entry.shape, c, sent, 0, self.clock(), op)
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
                out = self.result_burst(h, e.c, held, e.sent, e.op)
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


# ---- Resident model mode ------------------------------------------------------


def requant(acc: int, shift: int) -> int:
    """``clamp((acc + 2^(shift-1)) >> shift, -128, 127)``, arithmetic shift
    (lib.rs ``requant``)."""
    return max(-128, min(127, (acc + (1 << (shift - 1))) >> shift))


def default_shift(k: int) -> int:
    """``(13 + ceil(log2 K)) / 2`` (lib.rs ``default_shift``)."""
    return (13 + max(0, (max(k, 1) - 1).bit_length())) // 2


def splitmix_i8s_at(seed: int, start: int, length: int) -> bytes:
    """``length`` int8 values (as bytes) of SplitMix64(``seed``) from its
    ``start``-th output (lib.rs)."""
    return SplitMix64((seed + start * GAMMA) & MASK64).i8s(length)


def model_weights(seed: int, layers: int, k: int) -> bytes:
    """The model's ``L*K*K`` weights, ``W_l[p][j]`` at ``l*K*K + p*K + j``."""
    return SplitMix64(seed).i8s(layers * k * k)


def chain_input(seed: int, index: int, m: int, k: int) -> bytes:
    """Input number ``index`` of a run with input seed ``seed`` (lib.rs)."""
    return SplitMix64((seed + index) & MASK64).i8s(m * k)


def fnv1a(data: bytes) -> int:
    h = FNV_OFFSET
    for byte in data:
        h = ((h ^ byte) * FNV_PRIME) & MASK64
    return h


def rows_digest(data: bytes, cols: int) -> int:
    """FNV-1a of each row of ``cols`` bytes, then FNV-1a of the row hashes
    as 8 little-endian bytes each (lib.rs ``rows_digest``)."""
    cols = max(cols, 1)
    hashes = b"".join(struct.pack("<Q", fnv1a(data[i:i + cols])) for i in range(0, len(data), cols))
    return fnv1a(hashes)


def model_digest_of(weights: bytes, layers: int, k: int) -> int:
    """``rows_digest`` of the ``L x K`` int32 column sums (lib.rs
    ``model_digest``), in plain Python."""
    vals = struct.unpack(f"{layers * k * k}b", weights[:layers * k * k])
    sums = bytearray()
    for layer in range(layers):
        base = layer * k * k
        col = [sum(vals[base + p * k + j] for p in range(k)) for j in range(k)]
        sums += struct.pack(f"<{k}i", *col)
    return rows_digest(bytes(sums), 4 * k)


def py_chain(weights: bytes, layers: int, k: int, shift: int, x: bytes, m: int) -> bytes:
    """The chain in Python integers: ``x <- requant(x * W_l)`` (``x`` is
    ``m x k``, ``W_l`` is ``k x k``)."""
    w = struct.unpack(f"{layers * k * k}b", weights[:layers * k * k])
    rows = [list(struct.unpack(f"{k}b", x[i * k:(i + 1) * k])) for i in range(m)]
    for layer in range(layers):
        base = layer * k * k
        cols = [w[base + j:base + k * k:k] for j in range(k)]
        rows = [[requant(sum(a * b for a, b in zip(r, col)), shift) for col in cols] for r in rows]
    return struct.pack(f"{m * k}b", *[v for r in rows for v in r])


@dataclass(frozen=True)
class ModelSpec:
    """A model to make resident; on the wire the header's shape is (``m`` =
    layers, ``k``, ``n`` = id), the data ``seed`` u64, ``shift`` u32,
    ``warm_m`` u32 (lib.rs ``ModelSpec``)."""

    id: int
    layers: int
    k: int
    seed: int
    shift: int
    warm_m: int = 0

    def valid(self) -> bool:
        return (1 <= self.layers <= MAX_LAYERS and 1 <= self.k <= MAX_CHAIN_K
                and self.layers * self.k * self.k <= MAX_MODEL_BYTES and 1 <= self.shift <= 30
                and 0 <= self.warm_m <= MAX_CHAIN_M)

    def same_model(self, o: "ModelSpec") -> bool:
        return (self.id, self.layers, self.k, self.seed, self.shift) == (o.id, o.layers, o.k, o.seed, o.shift)

    def shape(self) -> Shape:
        return Shape(self.layers, self.k, self.id)

    def data(self) -> bytes:
        return struct.pack("<QII", self.seed, self.shift, self.warm_m)

    def datagram(self, id_: int) -> bytes:
        return Header.new(LOAD_MODEL, id_, self.shape()).encode(self.data())

    @staticmethod
    def decode(h: Header, data: bytes) -> Optional["ModelSpec"]:
        if len(data) != 16:
            return None
        seed, shift, warm_m = struct.unpack("<QII", data)
        spec = ModelSpec(h.shape.n, h.shape.m, h.shape.k, seed, shift, warm_m)
        return spec if spec.valid() else None


@dataclass(frozen=True)
class ModelReady:
    """digest u64, load_us u64, then the 16 data bytes of the request."""

    digest: int
    load_us: int
    spec: ModelSpec

    def encode(self) -> bytes:
        return struct.pack("<QQ", self.digest, self.load_us) + self.spec.data()

    @staticmethod
    def decode(h: Header, data: bytes) -> Optional["ModelReady"]:
        if len(data) != 32:
            return None
        digest, load_us = struct.unpack("<QQ", data[:16])
        spec = ModelSpec.decode(h, data[16:])
        return None if spec is None else ModelReady(digest, load_us, spec)


@dataclass
class ChainOutcome:
    """u64 digest, compute_us, total_us, model_digest; u32 layers, row
    length; then the first row (lib.rs ``ChainOutcome``)."""

    digest: int
    compute_us: int
    total_us: int
    model_digest: int
    layers: int
    first_row: bytes

    def encode(self) -> bytes:
        return struct.pack("<QQQQII", self.digest, self.compute_us, self.total_us, self.model_digest,
                           self.layers, len(self.first_row)) + bytes(self.first_row)

    @staticmethod
    def decode(data: bytes) -> Optional["ChainOutcome"]:
        if len(data) < CHAIN_FIXED:
            return None
        d, c, t, md, layers, n = struct.unpack("<QQQQII", data[:CHAIN_FIXED])
        row = bytes(data[CHAIN_FIXED:])
        return ChainOutcome(d, c, t, md, layers, row) if len(row) == n else None

    @staticmethod
    def len_for(k: int) -> int:
        return CHAIN_FIXED + min(k, FIRST_ROW_MAX)


class ChainEngine(Protocol):
    """What computes the chains: ``prepare`` makes a model resident and
    returns (handle, model digest); ``run`` returns (the final ``m x K``
    int8 bytes, compute seconds, ``rows_digest`` of those bytes)."""

    description: str

    def prepare(self, spec: ModelSpec) -> tuple[Any, int]: ...

    def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]: ...


@dataclass
class Model:
    ready: ModelReady
    handle: Any


@dataclass
class Loaded:
    ready: ModelReady
    fresh: bool


@dataclass
class Chained:
    model: int
    m: int
    k: int
    layers: int
    threads: int
    seconds: float
    total: float
    digest: int


class PyChainEngine:
    """The chain in plain Python: no third-party package, slow (tests and
    the reference of the start-up self-checks only)."""

    description = "python integers"

    def prepare(self, spec: ModelSpec) -> tuple[Any, int]:
        w = model_weights(spec.seed, spec.layers, spec.k)
        return (spec, w), model_digest_of(w, spec.layers, spec.k)

    def run(self, handle: Any, x: bytes, m: int) -> tuple[bytes, float, int]:
        spec, w = handle
        start = time.perf_counter()
        y = py_chain(w, spec.layers, spec.k, spec.shift, x, m)
        return y, time.perf_counter() - start, rows_digest(y, spec.k)
