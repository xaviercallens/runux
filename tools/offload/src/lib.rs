// SPDX-License-Identifier: GPL-2.0-only
//! Steps G4 and G4b (docs/CHANTIER_GPU_TPU.md, docs/G4_OFFLOAD.md): INT8
//! matrix products sent from a RunuX guest to a server on the host, over UDP
//! through QEMU's user network.
//!
//! The server here computes on the host CPU: it stands where a GPU service
//! would stand, but it is not an accelerator. Its product is written
//! independently of `kcore::int8::matmul_i8` (transposed right-hand side, a
//! different loop order, optionally split over threads) so that the guest's
//! bit-for-bit comparison checks two implementations, not one implementation
//! twice.
//!
//! # Protocol
//!
//! Every datagram starts with a 20-byte header, little-endian:
//!
//! | bytes | field |
//! |---|---|
//! | 0..2 | magic `G4` |
//! | 2 | kind ([`Kind`]) |
//! | 3 | flags: bit 0 [`FLAG_ACK`], the others zero |
//! | 4..8 | request id |
//! | 8..10, 10..12, 12..14 | `m`, `k`, `n` |
//! | 14..16 | chunk index |
//! | 16..18 | chunk count |
//! | 18..20 | window: chunks per burst (0: no bound), set by the client |
//!
//! A request is the bytes of `a` (`m x k`, `i8`) followed by those of `b`
//! (`n x k`, `i8`, the layout of `kcore::int8::matmul_i8`), cut into chunks of
//! [`CHUNK`] bytes; the result is `c` (`m x n`, `i32` little-endian), cut the
//! same way. Shapes up to 512 x 512 x 512: 375 request chunks, 749 result
//! chunks.
//!
//! Both directions go in bursts of at most `window` chunks (the client's
//! choice, carried in every header), and the last datagram of a burst carries
//! [`FLAG_ACK`]: the receiver answers it with the bitmap of the chunks it
//! holds (`Missing` from the server, `Poll` from the client), and the sender
//! sends the next burst: first the chunks of earlier bursts that are still
//! missing, then new ones. So at most one burst is in flight, which bounds what
//! QEMU's network queue and the guest's receive ring must absorb. Losses are
//! repaired the same way: when nothing arrives for its timeout the client
//! sends `Poll` with the bitmap of result chunks it holds; the server answers
//! with the next burst of missing result chunks, or, if the request is not
//! complete, with `Missing` and the bitmap of request chunks it holds.
//! Bitmaps are little-endian bit strings, chunk `i` in bit `i % 8` of byte
//! `i / 8`. No authentication: local network only.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const MAGIC: [u8; 2] = *b"G4";
pub const HEADER: usize = 20;
/// Data bytes per datagram: a multiple of 4, and header plus data fit in
/// one Ethernet frame (`kcore::udp::MAX_PAYLOAD` is 1472).
pub const CHUNK: usize = 1400;
/// Largest `m`, `k` and `n` accepted. With `|a|, |b| <= 128` a sum of `k`
/// products is at most `512 * 2^14 = 2^23` in magnitude: no `i32` overflow,
/// so the order of the additions cannot change a result.
pub const MAX_DIM: usize = 512;
/// Largest dimension of G4's random correctness shapes.
pub const SMALL_DIM: usize = 64;
/// Completed or partial requests the server remembers, oldest dropped first.
pub const SERVER_MEMORY: usize = 1024;
/// Bytes of requests and results the server keeps at most (oldest dropped
/// first, never the entry just answered); a 512 x 512 x 512 product holds
/// its 512 KiB request while it arrives, then only its 1 MiB result.
pub const SERVER_BYTES: usize = 64 << 20;
/// Header flag: the last datagram of a burst; answer with a bitmap.
pub const FLAG_ACK: u8 = 1;
/// Multiply-adds per server thread below which no more threads are started.
pub const MACS_PER_THREAD: usize = 1 << 18;
/// The server ignores a poll holding as many result chunks as the last one it
/// answered for the same request less than this long ago (the client's retry
/// period is 20 ms in the guest, 10 ms in the tests).
pub const REPEAT_GAP: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// Client to server; answered by `Welcome`. Data: echoed.
    Hello = 1,
    Welcome = 2,
    /// A chunk of the request.
    Request = 3,
    /// A chunk of the result.
    Result = 4,
    /// Client to server. Data: bitmap of the result chunks held.
    Poll = 5,
    /// Server to client. Data: bitmap of the request chunks held.
    Missing = 6,
    /// Server to client: the shape is refused.
    Refused = 7,
}

impl Kind {
    fn from_u8(v: u8) -> Option<Kind> {
        Some(match v {
            1 => Kind::Hello,
            2 => Kind::Welcome,
            3 => Kind::Request,
            4 => Kind::Result,
            5 => Kind::Poll,
            6 => Kind::Missing,
            7 => Kind::Refused,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shape {
    pub m: usize,
    pub k: usize,
    pub n: usize,
}

impl Shape {
    pub fn cube(d: usize) -> Shape {
        Shape { m: d, k: d, n: d }
    }
    pub fn valid(self) -> bool {
        (1..=MAX_DIM).contains(&self.m) && (1..=MAX_DIM).contains(&self.k) && (1..=MAX_DIM).contains(&self.n)
    }
    pub fn request_bytes(self) -> usize {
        (self.m + self.n) * self.k
    }
    pub fn result_bytes(self) -> usize {
        4 * self.m * self.n
    }
    /// Multiply-adds of one product.
    pub fn macs(self) -> usize {
        self.m * self.k * self.n
    }
}

/// Chunks needed for `bytes` bytes (at least one).
pub fn chunks(bytes: usize) -> usize {
    bytes.div_ceil(CHUNK).max(1)
}

/// A set of chunk indices, `0..len`, as the bit string sent on the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    bits: Vec<u8>,
    len: usize,
    set: usize,
}

impl Bitmap {
    pub fn new(len: usize) -> Bitmap {
        Bitmap { bits: vec![0; len.div_ceil(8)], len, set: 0 }
    }
    /// The bitmap of `len` chunks in `data`; bits past `len` are ignored and
    /// missing bytes read as zero.
    pub fn from_bytes(data: &[u8], len: usize) -> Bitmap {
        let mut b = Bitmap::new(len);
        for i in 0..len {
            if data.get(i / 8).is_some_and(|byte| byte & (1 << (i % 8)) != 0) {
                b.insert(i);
            }
        }
        b
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn contains(&self, i: usize) -> bool {
        i < self.len && self.bits[i / 8] & (1 << (i % 8)) != 0
    }
    /// Add `i`; true if it was not there yet.
    pub fn insert(&mut self, i: usize) -> bool {
        if i >= self.len || self.contains(i) {
            return false;
        }
        self.bits[i / 8] |= 1 << (i % 8);
        self.set += 1;
        true
    }
    pub fn count(&self) -> usize {
        self.set
    }
    pub fn full(&self) -> bool {
        self.set == self.len
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bits
    }
    /// The first `window` indices (all if `window` is 0) not in the set,
    /// lowest first.
    pub fn missing(&self, window: usize) -> Vec<usize> {
        let limit = if window == 0 { usize::MAX } else { window };
        (0..self.len).filter(|&i| !self.contains(i)).take(limit).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub flags: u8,
    pub index: u16,
    pub id: u32,
    pub shape: Shape,
    pub count: u16,
    pub window: u16,
}

impl Header {
    pub fn new(kind: Kind, id: u32, shape: Shape) -> Header {
        Header { kind, flags: 0, index: 0, id, shape, count: 1, window: 0 }
    }

    pub fn encode(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + data.len());
        out.extend_from_slice(&MAGIC);
        out.push(self.kind as u8);
        out.push(self.flags);
        out.extend_from_slice(&self.id.to_le_bytes());
        for d in [self.shape.m, self.shape.k, self.shape.n] {
            out.extend_from_slice(&(d as u16).to_le_bytes());
        }
        out.extend_from_slice(&self.index.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.window.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    /// The header and data of a datagram, or `None` if it is not ours.
    pub fn decode(datagram: &[u8]) -> Option<(Header, &[u8])> {
        if datagram.len() < HEADER || datagram[..2] != MAGIC || datagram[3] & !FLAG_ACK != 0 {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([datagram[i], datagram[i + 1]]);
        let header = Header {
            kind: Kind::from_u8(datagram[2])?,
            flags: datagram[3],
            id: u32::from_le_bytes([datagram[4], datagram[5], datagram[6], datagram[7]]),
            shape: Shape { m: u16_at(8).into(), k: u16_at(10).into(), n: u16_at(12).into() },
            index: u16_at(14),
            count: u16_at(16),
            window: u16_at(18),
        };
        Some((header, &datagram[HEADER..]))
    }

    pub fn ack(&self) -> bool {
        self.flags & FLAG_ACK != 0
    }
}

/// The datagrams carrying chunks `indices` of `bytes` as `kind`, the last
/// one flagged [`FLAG_ACK`]. Every header carries `window`.
pub fn chunk_datagrams(kind: Kind, id: u32, shape: Shape, bytes: &[u8], indices: &[usize], window: u16) -> Vec<Vec<u8>> {
    let count = chunks(bytes.len());
    let indices: Vec<usize> = indices.iter().copied().filter(|&i| i < count).collect();
    indices
        .iter()
        .enumerate()
        .map(|(pos, &i)| {
            let end = ((i + 1) * CHUNK).min(bytes.len());
            let flags = if pos + 1 == indices.len() { FLAG_ACK } else { 0 };
            Header { kind, flags, index: i as u16, id, shape, count: count as u16, window }
                .encode(&bytes[i * CHUNK..end])
        })
        .collect()
}

/// Reassembly of one message cut into chunks.
#[derive(Clone, Debug)]
pub struct Assembly {
    pub bytes: Vec<u8>,
    pub held: Bitmap,
}

impl Assembly {
    pub fn new(len: usize) -> Assembly {
        Assembly { bytes: vec![0; len], held: Bitmap::new(chunks(len)) }
    }
    pub fn count(&self) -> usize {
        self.held.len()
    }
    /// Store chunk `index`; false if the index or its length is wrong.
    pub fn put(&mut self, index: usize, count: usize, data: &[u8]) -> bool {
        if count != self.count() || index >= count {
            return false;
        }
        let start = index * CHUNK;
        let end = (start + CHUNK).min(self.bytes.len());
        if data.len() != end - start {
            return false;
        }
        self.bytes[start..end].copy_from_slice(data);
        self.held.insert(index);
        true
    }
    pub fn complete(&self) -> bool {
        self.held.full()
    }
}

/// Rows of the server's product: `c_rows[i][j] = sum_p a_rows[i][p] * bt[p][j]`.
///
/// Four rows of `c` at a time, so each row of `bt` is read once per four rows
/// of output. A product `x * y` with `|x|, |y| <= 128` is at most `2^14` in
/// magnitude, so it is exact in `i16` (one SSE2 `pmullw` per 8 lanes) and only
/// the sums need `i32`.
fn server_rows(a_rows: &[i8], bt: &[i16], c_rows: &mut [i32], k: usize, n: usize) {
    c_rows.fill(0);
    let mut c_blocks = c_rows.chunks_mut(4 * n);
    let mut a_blocks = a_rows.chunks(4 * k);
    while let (Some(cb), Some(ab)) = (c_blocks.next(), a_blocks.next()) {
        if let ([c0, c1, c2, c3], [a0, a1, a2, a3]) = (
            &mut *cb.chunks_exact_mut(n).collect::<Vec<_>>(),
            &*ab.chunks_exact(k).collect::<Vec<_>>(),
        ) {
            let (c0, c1, c2, c3) = (&mut c0[..n], &mut c1[..n], &mut c2[..n], &mut c3[..n]);
            for p in 0..k {
                let (x0, x1, x2, x3) = (i16::from(a0[p]), i16::from(a1[p]), i16::from(a2[p]), i16::from(a3[p]));
                let brow = &bt[p * n..(p + 1) * n];
                for j in 0..n {
                    let y = brow[j];
                    c0[j] += i32::from(x0 * y);
                    c1[j] += i32::from(x1 * y);
                    c2[j] += i32::from(x2 * y);
                    c3[j] += i32::from(x3 * y);
                }
            }
            continue;
        }
        // Fewer than four rows left.
        for (row, arow) in cb.chunks_exact_mut(n).zip(ab.chunks_exact(k)) {
            for (p, &x) in arow.iter().enumerate() {
                let x = i16::from(x);
                for (acc, &y) in row.iter_mut().zip(&bt[p * n..(p + 1) * n]) {
                    *acc += i32::from(x * y);
                }
            }
        }
    }
}

/// Server threads used for `shape` when `max` are allowed: at most one per
/// row of `c` and one per [`MACS_PER_THREAD`] multiply-adds, so a small
/// product is not slowed down by starting threads.
pub fn threads_for(shape: Shape, max: usize) -> usize {
    max.min(shape.m).min(shape.macs().div_ceil(MACS_PER_THREAD)).max(1)
}

/// The server's product, written independently of `kcore::int8::matmul_i8`:
/// `b` is transposed first (`k x n`), then each row of `c` accumulates
/// `a[i][p] * bt[p][..]` over `p`, a loop the compiler vectorises. The rows of
/// `c` are split into contiguous blocks, one per thread (see [`threads_for`]).
/// Integer sums of at most 512 products of magnitude `<= 2^14` cannot
/// overflow, so neither the order of the additions nor the split changes the
/// result.
pub fn server_matmul_threads(a: &[i8], b: &[i8], shape: Shape, max_threads: usize) -> Vec<i32> {
    let Shape { m, k, n } = shape;
    assert!(a.len() == m * k && b.len() == n * k && k <= MAX_DIM);
    let mut bt = vec![0i16; k * n];
    for j in 0..n {
        for p in 0..k {
            bt[p * n + j] = i16::from(b[j * k + p]);
        }
    }
    let mut c = vec![0i32; m * n];
    let threads = threads_for(shape, max_threads);
    if threads == 1 {
        server_rows(a, &bt, &mut c, k, n);
        return c;
    }
    let rows = m.div_ceil(threads);
    std::thread::scope(|s| {
        let bt = &bt;
        let mut blocks = c.chunks_mut(rows * n).zip(a.chunks(rows * k));
        let first = blocks.next();
        for (c_rows, a_rows) in blocks {
            s.spawn(move || server_rows(a_rows, bt, c_rows, k, n));
        }
        if let Some((c_rows, a_rows)) = first {
            server_rows(a_rows, bt, c_rows, k, n);
        }
    });
    c
}

/// The single-threaded server product.
pub fn server_matmul(a: &[i8], b: &[i8], shape: Shape) -> Vec<i32> {
    server_matmul_threads(a, b, shape, 1)
}

pub fn i32s_to_bytes(v: &[i32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn bytes_to_i32s(b: &[u8]) -> Vec<i32> {
    b.chunks_exact(4).map(|w| i32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()
}

pub fn i8s_to_bytes(v: &[i8]) -> Vec<u8> {
    v.iter().map(|&x| x as u8).collect()
}

/// FNV-1a over the little-endian bytes of `words` (the same function as
/// `kcore::job::digest`): the hash printed for the large products, which the
/// host recomputes from the seed.
pub fn digest(words: &[i32]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for w in words {
        for b in w.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
        }
    }
    h
}

enum Entry {
    Partial(Shape, Assembly),
    /// The result, the result chunks sent so far, and the number of chunks
    /// the client held when last answered, with the time of that answer.
    Done(Shape, Vec<u8>, Bitmap, (usize, Instant)),
}

impl Entry {
    fn bytes(&self) -> usize {
        match self {
            Entry::Partial(_, asm) => asm.bytes.len(),
            Entry::Done(_, c, _, _) => c.len(),
        }
    }
}

/// Counters of the server, printed by `offload-server`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerStats {
    pub received: u64,
    pub ignored: u64,
    pub computed: u64,
    pub polls: u64,
    pub missing_sent: u64,
    pub result_chunks_sent: u64,
    pub result_chunks_resent: u64,
    pub refused: u64,
    pub hellos: u64,
    /// Polls not answered: a repeat of the last one answered (see
    /// [`REPEAT_GAP`]).
    pub repeats: u64,
}

/// One product computed by the server: its shape, the threads used and the
/// time from the complete request to the encoded result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Computed {
    pub shape: Shape,
    pub threads: usize,
    pub time: Duration,
}

/// The server as a function of the datagrams it receives: no socket, so
/// tests can drive it and lose datagrams on purpose.
pub struct Server {
    entries: HashMap<(SocketAddr, u32), Entry>,
    order: VecDeque<(SocketAddr, u32)>,
    bytes: usize,
    /// Threads allowed per product.
    pub threads: usize,
    pub stats: ServerStats,
    /// Products computed since the owner last emptied this list.
    pub computed: Vec<Computed>,
}

impl Default for Server {
    fn default() -> Server {
        Server::new()
    }
}

impl Server {
    pub fn new() -> Server {
        Server::with_threads(1)
    }

    pub fn with_threads(threads: usize) -> Server {
        Server {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            threads: threads.max(1),
            stats: ServerStats::default(),
            computed: Vec::new(),
        }
    }

    /// Store `entry` under `key` (taken out of `entries` beforehand, if
    /// known), as the newest if `is_new`, then evict.
    fn remember(&mut self, key: (SocketAddr, u32), entry: Entry, is_new: bool) {
        self.bytes += entry.bytes();
        self.entries.insert(key, entry);
        if is_new {
            self.order.push_back(key);
        }
        self.evict(key);
    }

    /// Drop the oldest entries other than `keep` while there are too many or
    /// they hold too many bytes; `keep` alone may exceed [`SERVER_BYTES`].
    fn evict(&mut self, keep: (SocketAddr, u32)) {
        while self.order.len() > SERVER_MEMORY || (self.bytes > SERVER_BYTES && self.order.len() > 1) {
            let Some(at) = self.order.iter().position(|k| *k != keep) else {
                break;
            };
            if let Some(old) = self.order.remove(at) {
                if let Some(e) = self.entries.remove(&old) {
                    self.bytes -= e.bytes();
                }
            }
        }
    }

    fn compute(&mut self, shape: Shape, request: &[u8]) -> Vec<u8> {
        let start = Instant::now();
        let split = shape.m * shape.k;
        let a: Vec<i8> = request[..split].iter().map(|&x| x as i8).collect();
        let b: Vec<i8> = request[split..].iter().map(|&x| x as i8).collect();
        let c = i32s_to_bytes(&server_matmul_threads(&a, &b, shape, self.threads));
        self.computed.push(Computed { shape, threads: threads_for(shape, self.threads), time: start.elapsed() });
        self.stats.computed += 1;
        c
    }

    /// The next burst of result chunks for a client holding `held`.
    fn result_burst(&mut self, h: &Header, c: &[u8], held: &Bitmap, sent: &mut Bitmap) -> Vec<Vec<u8>> {
        let next = held.missing(h.window.into());
        let out = chunk_datagrams(Kind::Result, h.id, h.shape, c, &next, h.window);
        self.stats.result_chunks_sent += out.len() as u64;
        for i in next {
            if !sent.insert(i) {
                self.stats.result_chunks_resent += 1;
            }
        }
        out
    }

    /// The datagrams to send back to `from` in answer to `datagram`.
    pub fn handle(&mut self, from: SocketAddr, datagram: &[u8]) -> Vec<Vec<u8>> {
        self.stats.received += 1;
        let Some((h, data)) = Header::decode(datagram) else {
            self.stats.ignored += 1;
            return Vec::new();
        };
        let key = (from, h.id);
        let reply = |kind: Kind, data: &[u8]| Header::new(kind, h.id, h.shape).encode(data);
        match h.kind {
            Kind::Hello => {
                self.stats.hellos += 1;
                vec![reply(Kind::Welcome, data)]
            }
            Kind::Request => {
                if !h.shape.valid() {
                    self.stats.refused += 1;
                    return vec![reply(Kind::Refused, &[])];
                }
                // A known entry is taken out and put back under the key that
                // `order` still holds; a new one becomes the newest.
                let known = self.entries.remove(&key);
                let is_new = known.is_none();
                let entry = match known {
                    Some(e) => {
                        self.bytes -= e.bytes();
                        e
                    }
                    None => Entry::Partial(h.shape, Assembly::new(h.shape.request_bytes())),
                };
                let mut out = Vec::new();
                let entry = match entry {
                    Entry::Partial(shape, mut asm) if shape == h.shape => {
                        if !asm.put(h.index.into(), h.count.into(), data) {
                            self.stats.ignored += 1;
                        }
                        if asm.complete() {
                            let c = self.compute(shape, &asm.bytes);
                            let mut sent = Bitmap::new(chunks(c.len()));
                            out = self.result_burst(&h, &c, &Bitmap::new(sent.len()), &mut sent);
                            Entry::Done(shape, c, sent, (0, Instant::now()))
                        } else {
                            if h.ack() {
                                self.stats.missing_sent += 1;
                                out = vec![reply(Kind::Missing, asm.held.as_bytes())];
                            }
                            Entry::Partial(shape, asm)
                        }
                    }
                    // A late copy of a chunk of a finished request, or a
                    // reused id with another shape: the client polls.
                    other => {
                        self.stats.ignored += 1;
                        other
                    }
                };
                // A partial request that completes grows into its result:
                // `remember` evicts on both paths.
                self.remember(key, entry, is_new);
                out
            }
            Kind::Poll => {
                self.stats.polls += 1;
                match self.entries.remove(&key) {
                    Some(Entry::Done(shape, c, mut sent, (count, at))) if shape == h.shape => {
                        let held = Bitmap::from_bytes(data, sent.len());
                        // Polls the client sent while the product was being
                        // computed arrive together, all holding as much as the
                        // first: answer one, not each with the same burst.
                        if held.count() == count && at.elapsed() < REPEAT_GAP {
                            self.stats.repeats += 1;
                            self.entries.insert(key, Entry::Done(shape, c, sent, (count, at)));
                            return Vec::new();
                        }
                        let out = self.result_burst(&h, &c, &held, &mut sent);
                        self.entries.insert(key, Entry::Done(shape, c, sent, (held.count(), Instant::now())));
                        out
                    }
                    other => {
                        self.stats.missing_sent += 1;
                        let out = match &other {
                            Some(Entry::Partial(shape, asm)) if *shape == h.shape => {
                                vec![reply(Kind::Missing, asm.held.as_bytes())]
                            }
                            _ => vec![reply(Kind::Missing, &[])],
                        };
                        if let Some(e) = other {
                            self.entries.insert(key, e);
                        }
                        out
                    }
                }
            }
            _ => {
                self.stats.ignored += 1;
                Vec::new()
            }
        }
    }
}

/// Drops every `every`-th datagram (never when `every` is 0): the injected
/// losses of the tests and of `offload-server --drop-in/--drop-out`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dropper {
    pub every: u64,
    pub seen: u64,
    pub dropped: u64,
}

impl Dropper {
    pub fn new(every: u64) -> Dropper {
        Dropper { every, seen: 0, dropped: 0 }
    }
    /// True if this datagram is to be lost.
    pub fn drop_next(&mut self) -> bool {
        self.seen += 1;
        let drop = self.every != 0 && self.seen.is_multiple_of(self.every);
        self.dropped += u64::from(drop);
        drop
    }
}

/// Serve on `socket` until `stop` returns true. It is called with the server
/// and the two droppers before each datagram and after each read timeout of
/// the socket.
pub fn serve(
    socket: &UdpSocket,
    drop_in: &mut Dropper,
    drop_out: &mut Dropper,
    server: &mut Server,
    mut stop: impl FnMut(&mut Server, &Dropper, &Dropper) -> bool,
) -> io::Result<()> {
    let mut buf = [0u8; 2048];
    while !stop(server, drop_in, drop_out) {
        let (len, from) = match socket.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e),
        };
        if drop_in.drop_next() {
            continue;
        }
        for reply in server.handle(from, &buf[..len]) {
            if !drop_out.drop_next() {
                socket.send_to(&reply, from)?;
            }
        }
    }
    Ok(())
}

/// What the client did for one product.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientStats {
    /// Read timeouts, each followed by a `Poll`.
    pub polls: u64,
    pub request_chunks_resent: u64,
    /// Datagrams of an earlier request or a duplicate chunk.
    pub stale: u64,
    /// Datagrams sent and received for this product.
    pub sent: u64,
    pub received: u64,
}

impl ClientStats {
    pub fn add(&mut self, o: ClientStats) {
        self.polls += o.polls;
        self.request_chunks_resent += o.request_chunks_resent;
        self.stale += o.stale;
        self.sent += o.sent;
        self.received += o.received;
    }
}

/// The client side; `socket` must have a read timeout (the retry period).
pub struct Client<'a> {
    pub socket: &'a UdpSocket,
    pub server: SocketAddr,
    /// Give up after this many polls for one request.
    pub max_polls: u64,
    pub next_id: u32,
    /// Chunks per burst in both directions (0: no bound). Must fit a `u16`.
    pub window: usize,
}

impl Client<'_> {
    /// `Hello` until `Welcome`; returns the round trip of the answered one.
    pub fn hello(&mut self) -> io::Result<Duration> {
        let mut buf = [0u8; 2048];
        for _ in 0..self.max_polls {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            let start = Instant::now();
            self.socket.send_to(&Header::new(Kind::Hello, id, Shape::cube(0)).encode(&[]), self.server)?;
            loop {
                match self.socket.recv_from(&mut buf) {
                    Ok((len, _)) => {
                        if let Some((h, _)) = Header::decode(&buf[..len]) {
                            if h.kind == Kind::Welcome && h.id == id {
                                return Ok(start.elapsed());
                            }
                        }
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "no answer to hello"))
    }

    fn send(&self, datagrams: Vec<Vec<u8>>, stats: &mut ClientStats) -> io::Result<()> {
        for d in datagrams {
            stats.sent += 1;
            self.socket.send_to(&d, self.server)?;
        }
        Ok(())
    }

    /// The next request burst after the server reported `held`: the chunks
    /// sent before and still missing, then new ones, `window` in all.
    fn request_burst(&self, held: &Bitmap, sent_upto: &mut usize, stats: &mut ClientStats) -> Vec<usize> {
        let next = held.missing(self.window);
        stats.request_chunks_resent += next.iter().filter(|&&i| i < *sent_upto).count() as u64;
        if let Some(&last) = next.last() {
            *sent_upto = (*sent_upto).max(last + 1);
        }
        next
    }

    /// `c = a * b^T` computed by the server (`a` is `m x k`, `b` is `n x k`).
    pub fn matmul(&mut self, a: &[i8], b: &[i8], shape: Shape) -> io::Result<(Vec<i32>, ClientStats)> {
        assert!(a.len() == shape.m * shape.k && b.len() == shape.n * shape.k);
        let window = u16::try_from(self.window).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "window"))?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut request = i8s_to_bytes(a);
        request.extend(i8s_to_bytes(b));
        let req_count = chunks(request.len());
        let mut stats = ClientStats::default();
        let mut sent_upto = 0;
        let first = self.request_burst(&Bitmap::new(req_count), &mut sent_upto, &mut stats);
        self.send(chunk_datagrams(Kind::Request, id, shape, &request, &first, window), &mut stats)?;
        let mut result = Assembly::new(shape.result_bytes());
        let poll = |held: &Bitmap| Header { window, ..Header::new(Kind::Poll, id, shape) }.encode(held.as_bytes());
        // Answer a burst only if it brought something: a `Missing` holding
        // more than the last one acted on (or answering a poll sent after a
        // timeout), a flagged result chunk after new chunks. Duplicate bursts
        // (several answers to several polls) then do not multiply.
        let (mut missing_acted, mut timed_out) = (0usize, false);
        let mut polled_at = 0usize;
        let mut buf = [0u8; 2048];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    stats.received += 1;
                    let Some((h, data)) = Header::decode(&buf[..len]) else {
                        stats.stale += 1;
                        continue;
                    };
                    if from != self.server || h.id != id || h.shape != shape {
                        stats.stale += 1;
                        continue;
                    }
                    match h.kind {
                        Kind::Result => {
                            let before = result.held.count();
                            if !result.put(h.index.into(), h.count.into(), data) || result.held.count() == before {
                                stats.stale += 1;
                            }
                            if result.complete() {
                                return Ok((bytes_to_i32s(&result.bytes), stats));
                            }
                            if h.ack() && result.held.count() > polled_at {
                                polled_at = result.held.count();
                                self.send(vec![poll(&result.held)], &mut stats)?;
                            }
                        }
                        Kind::Missing => {
                            let held = Bitmap::from_bytes(data, req_count);
                            if held.count() <= missing_acted && !timed_out {
                                stats.stale += 1;
                                continue;
                            }
                            (missing_acted, timed_out) = (held.count(), false);
                            let next = self.request_burst(&held, &mut sent_upto, &mut stats);
                            self.send(chunk_datagrams(Kind::Request, id, shape, &request, &next, window), &mut stats)?;
                        }
                        Kind::Refused => {
                            return Err(io::Error::new(io::ErrorKind::InvalidInput, "shape refused by the server"));
                        }
                        _ => stats.stale += 1,
                    }
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if stats.polls >= self.max_polls {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "no result after max_polls polls"));
                    }
                    stats.polls += 1;
                    timed_out = true;
                    polled_at = result.held.count();
                    self.send(vec![poll(&result.held)], &mut stats)?;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// SplitMix64: the random shapes and matrices of the guest and the tests.
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in `1..=max` (`max <= 2^32`; the bias is below `2^-26`).
    pub fn dim(&mut self, max: usize) -> usize {
        1 + (self.next_u64() >> 32) as usize % max
    }
    pub fn i8s(&mut self, len: usize) -> Vec<i8> {
        (0..len).map(|_| (self.next_u64() >> 56) as u8 as i8).collect()
    }
}

/// The `kcore` reference: `kcore::int8::matmul_i8`, the code RunuX runs.
pub fn reference(a: &[i8], b: &[i8], shape: Shape) -> Vec<i32> {
    let mut c = vec![0i32; shape.m * shape.n];
    assert!(kcore::int8::matmul_i8(a, b, &mut c, shape.m, shape.k, shape.n));
    c
}

/// The matrices of the guest's benchmark products, from `seed` and the shape
/// alone, so the host can recompute the digest of their `kcore` product.
pub fn bench_inputs(seed: u64, shape: Shape) -> (Vec<i8>, Vec<i8>) {
    let mut rng = SplitMix64(seed ^ ((shape.m as u64) << 40) ^ ((shape.k as u64) << 20) ^ shape.n as u64);
    let a = rng.i8s(shape.m * shape.k);
    let b = rng.i8s(shape.n * shape.k);
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn addr() -> SocketAddr {
        "10.0.2.15:7777".parse().unwrap()
    }

    #[test]
    fn server_matmul_equals_kcore() {
        let mut rng = SplitMix64(1);
        for _ in 0..300 {
            let shape = Shape { m: rng.dim(SMALL_DIM), k: rng.dim(SMALL_DIM), n: rng.dim(SMALL_DIM) };
            let a = rng.i8s(shape.m * shape.k);
            let b = rng.i8s(shape.n * shape.k);
            assert_eq!(server_matmul(&a, &b, shape), reference(&a, &b, shape), "{shape:?}");
        }
    }

    /// Larger shapes, single- and multi-threaded (ragged row blocks too).
    #[test]
    fn threaded_server_matmul_equals_kcore() {
        let mut rng = SplitMix64(2);
        let mut shapes = vec![Shape { m: 97, k: MAX_DIM, n: 131 }, Shape { m: 200, k: 300, n: 7 }, Shape::cube(128)];
        for _ in 0..12 {
            shapes.push(Shape { m: rng.dim(MAX_DIM), k: rng.dim(MAX_DIM), n: rng.dim(160) });
        }
        for shape in shapes {
            let a = rng.i8s(shape.m * shape.k);
            let b = rng.i8s(shape.n * shape.k);
            let want = reference(&a, &b, shape);
            for threads in [1, 3, 8] {
                assert_eq!(server_matmul_threads(&a, &b, shape, threads), want, "{shape:?} threads={threads}");
            }
        }
    }

    #[test]
    fn server_matmul_extremes() {
        for d in [SMALL_DIM, MAX_DIM] {
            // The rows of `c` are all equal here, so a few rows check the whole.
            let shape = Shape { m: 9, k: d, n: d };
            for (x, y) in [(-128i8, -128i8), (-128, 127), (127, 127)] {
                let a = vec![x; shape.m * d];
                let b = vec![y; d * d];
                let c = server_matmul_threads(&a, &b, shape, 4);
                assert!(c.iter().all(|&v| v == i32::from(x) * i32::from(y) * d as i32));
                assert_eq!(c, reference(&a, &b, shape));
            }
        }
    }

    #[test]
    fn threads_for_small_and_large() {
        assert_eq!(threads_for(Shape::cube(8), 8), 1);
        assert_eq!(threads_for(Shape::cube(64), 8), 1);
        assert_eq!(threads_for(Shape::cube(128), 8), 8);
        assert_eq!(threads_for(Shape { m: 3, k: 512, n: 512 }, 8), 3);
        assert_eq!(threads_for(Shape::cube(512), 1), 1);
        assert_eq!(threads_for(Shape::cube(512), 0), 1);
    }

    #[test]
    fn header_round_trip_and_rejects() {
        let h = Header {
            kind: Kind::Result,
            flags: FLAG_ACK,
            index: 700,
            id: 0xdead_beef,
            shape: Shape { m: 512, k: 3, n: 17 },
            count: 749,
            window: 32,
        };
        let d = h.encode(b"xyz");
        assert_eq!(d.len(), HEADER + 3);
        assert_eq!(Header::decode(&d), Some((h, &b"xyz"[..])));
        assert!(Header::decode(&d).unwrap().0.ack());
        assert_eq!(Header::decode(&d[..HEADER - 1]), None);
        let mut bad = d.clone();
        bad[0] = b'X';
        assert_eq!(Header::decode(&bad), None);
        let mut bad = d.clone();
        bad[2] = 99;
        assert_eq!(Header::decode(&bad), None);
        let mut bad = d;
        bad[3] = 2;
        assert_eq!(Header::decode(&bad), None);
    }

    #[test]
    fn chunk_sizes_fit_a_frame() {
        let largest = Shape::cube(MAX_DIM);
        const { assert!(HEADER + CHUNK <= 1472) };
        assert_eq!(chunks(largest.request_bytes()), 375);
        assert_eq!(chunks(largest.result_bytes()), 749);
        // The largest bitmap fits one datagram, and every count a u16.
        assert!(HEADER + chunks(largest.result_bytes()).div_ceil(8) <= 1472);
        assert_eq!(chunks(0), 1);
        assert_eq!(chunks(CHUNK), 1);
        assert_eq!(chunks(CHUNK + 1), 2);
    }

    #[test]
    fn bitmap_basics() {
        let mut b = Bitmap::new(20);
        assert!(b.insert(0) && b.insert(9) && b.insert(19));
        assert!(!b.insert(9) && !b.insert(20));
        assert_eq!(b.count(), 3);
        assert_eq!(b.as_bytes(), &[0b1, 0b10, 0b1000]);
        assert_eq!(b.missing(3), vec![1, 2, 3]);
        assert_eq!(b.missing(0).len(), 17);
        let c = Bitmap::from_bytes(&[0xff, 0x02, 0xf8, 0xff], 20);
        assert_eq!(c.count(), 10);
        assert!(c.contains(19) && !c.contains(20) && c.contains(9) && !c.contains(8));
        assert_eq!(Bitmap::from_bytes(&[], 20).count(), 0);
        let mut f = Bitmap::new(3);
        for i in 0..3 {
            assert!(f.insert(i));
        }
        assert!(f.full() && f.missing(5).is_empty());
    }

    #[test]
    fn assembly_rejects_wrong_chunks() {
        let mut asm = Assembly::new(CHUNK + 10);
        assert!(!asm.put(0, 1, &[0; CHUNK]));
        assert!(!asm.put(2, 2, &[0; 10]));
        assert!(!asm.put(1, 2, &[0; 9]));
        assert!(asm.put(1, 2, &[7; 10]));
        assert!(!asm.complete());
        assert!(asm.put(0, 2, &[5; CHUNK]));
        assert!(asm.complete());
        assert_eq!(asm.bytes[CHUNK], 7);
    }

    fn decode_all(ds: &[Vec<u8>]) -> Vec<(Header, Vec<u8>)> {
        ds.iter().map(|d| Header::decode(d).map(|(h, x)| (h, x.to_vec())).unwrap()).collect()
    }

    /// Drive `Server::handle` directly with bursts of 4 chunks, losing chunks
    /// in both directions: the bitmaps must bring everything through, and
    /// each burst must end with the one flagged datagram.
    #[test]
    fn server_windows_and_recovers_from_lost_chunks() {
        let mut server = Server::with_threads(2);
        let mut rng = SplitMix64(7);
        let shape = Shape::cube(64);
        let (a, b) = (rng.i8s(64 * 64), rng.i8s(64 * 64));
        let mut request = i8s_to_bytes(&a);
        request.extend(i8s_to_bytes(&b));
        let count = chunks(request.len());
        assert_eq!(count, 6);
        let w = 4u16;
        // First burst 0..4: chunk 1 is lost; the flagged chunk 3 gets an answer.
        let burst = chunk_datagrams(Kind::Request, 5, shape, &request, &[0, 1, 2, 3], w);
        let flags: Vec<bool> = decode_all(&burst).iter().map(|(h, _)| h.ack()).collect();
        assert_eq!(flags, [false, false, false, true]);
        assert!(server.handle(addr(), &burst[0]).is_empty());
        assert!(server.handle(addr(), &burst[2]).is_empty());
        let answer = decode_all(&server.handle(addr(), &burst[3]));
        assert_eq!(answer[0].0.kind, Kind::Missing);
        let held = Bitmap::from_bytes(&answer[0].1, count);
        assert_eq!(held.missing(0), vec![1, 4, 5]);
        // Next burst: the missing chunk, then the new ones.
        let next = held.missing(w.into());
        let mut results = Vec::new();
        for d in chunk_datagrams(Kind::Request, 5, shape, &request, &next, w) {
            results.extend(server.handle(addr(), &d));
        }
        // The request is complete: the first result burst, 4 chunks of 12.
        let results = decode_all(&results);
        assert_eq!(results.len(), 4);
        assert!(results.iter().all(|(h, _)| h.kind == Kind::Result && h.count == 12));
        assert_eq!(results.iter().filter(|(h, _)| h.ack()).count(), 1);
        assert!(results[3].0.ack());
        let mut asm = Assembly::new(shape.result_bytes());
        // Result chunk 2 is lost.
        for (h, data) in results.iter().filter(|(h, _)| h.index != 2) {
            assert!(asm.put(h.index.into(), h.count.into(), data));
        }
        let poll = |held: &Bitmap| Header { window: w, ..Header::new(Kind::Poll, 5, shape) }.encode(held.as_bytes());
        loop {
            let more = decode_all(&server.handle(addr(), &poll(&asm.held)));
            assert!(!more.is_empty() && more.len() <= 4);
            for (h, data) in &more {
                assert!(asm.put(h.index.into(), h.count.into(), data));
            }
            if asm.complete() {
                break;
            }
        }
        assert_eq!(bytes_to_i32s(&asm.bytes), reference(&a, &b, shape));
        assert_eq!(server.stats.computed, 1);
        assert_eq!(server.stats.result_chunks_sent, 13);
        assert_eq!(server.stats.result_chunks_resent, 1);
        assert_eq!(server.computed.len(), 1);
        assert_eq!(server.computed[0].shape, shape);
        // A late duplicate of a request chunk does not recompute.
        assert!(server.handle(addr(), &burst[0]).is_empty());
        assert_eq!(server.stats.computed, 1);
        // A poll for an unknown id asks for everything.
        let unknown = Header::new(Kind::Poll, 99, shape).encode(&[]);
        let answer = decode_all(&server.handle(addr(), &unknown));
        assert_eq!(answer[0].0.kind, Kind::Missing);
        assert_eq!(Bitmap::from_bytes(&answer[0].1, count).count(), 0);
    }

    #[test]
    fn server_refuses_bad_shapes_and_junk() {
        let mut server = Server::new();
        for shape in [Shape { m: 0, k: 1, n: 1 }, Shape { m: 513, k: 1, n: 1 }, Shape { m: 1, k: 1, n: 513 }] {
            let d = Header::new(Kind::Request, 1, shape).encode(&[0]);
            let (h, _) = Header::decode(&server.handle(addr(), &d)[0]).unwrap();
            assert_eq!(h.kind, Kind::Refused);
        }
        assert!(server.handle(addr(), b"not a G4 datagram").is_empty());
        assert_eq!(server.stats.refused, 3);
        assert_eq!(server.stats.ignored, 1);
    }

    #[test]
    fn server_forgets_the_oldest() {
        let mut server = Server::new();
        let shape = Shape { m: 1, k: 1, n: 1 };
        for id in 0..(SERVER_MEMORY as u32 + 10) {
            let d = Header::new(Kind::Request, id, shape).encode(&[3, 4]);
            assert_eq!(server.handle(addr(), &d).len(), 1);
        }
        assert_eq!(server.entries.len(), SERVER_MEMORY);
        assert!(!server.entries.contains_key(&(addr(), 0)));
    }

    #[test]
    fn server_bounds_its_bytes() {
        let mut server = Server::new();
        let shape = Shape::cube(MAX_DIM);
        // One chunk each: every entry is a partial request of 512 KiB.
        let per = shape.request_bytes();
        for id in 0..(SERVER_BYTES / per + 20) as u32 {
            let d = Header { count: 375, ..Header::new(Kind::Request, id, shape) }.encode(&[0; CHUNK]);
            assert!(server.handle(addr(), &d).is_empty());
        }
        assert_eq!(server.bytes, server.entries.values().map(Entry::bytes).sum::<usize>());
        assert_eq!(server.entries.len(), SERVER_BYTES / per);
        assert!(server.bytes <= SERVER_BYTES);
        assert!(!server.entries.contains_key(&(addr(), 0)));
    }

    #[test]
    fn server_bounds_its_bytes_when_requests_complete() {
        let mut server = Server::new();
        // A 3 KiB request in 3 chunks whose result is 1 MiB: completing a
        // known partial entry must evict like a new entry does.
        let shape = Shape { m: MAX_DIM, k: 3, n: MAX_DIM };
        let request = vec![1u8; shape.request_bytes()];
        assert_eq!(chunks(request.len()), 3);
        let send = |server: &mut Server, id: u32, i: usize| {
            let end = ((i + 1) * CHUNK).min(request.len());
            let h = Header { index: i as u16, count: 3, ..Header::new(Kind::Request, id, shape) };
            server.handle(addr(), &h.encode(&request[i * CHUNK..end]))
        };
        let ids = 200u32;
        for id in 0..ids {
            assert!(send(&mut server, id, 0).is_empty());
        }
        for id in 0..ids {
            assert!(send(&mut server, id, 1).is_empty());
            assert!(!send(&mut server, id, 2).is_empty());
            assert!(server.entries.contains_key(&(addr(), id)), "the entry just answered stays");
            assert!(server.bytes <= SERVER_BYTES);
            assert_eq!(server.bytes, server.entries.values().map(Entry::bytes).sum::<usize>());
        }
        assert_eq!(server.stats.computed, ids as u64);
        assert_eq!(server.entries.len(), server.order.len());
        assert_eq!(server.entries.len(), SERVER_BYTES / shape.result_bytes());
    }

    #[test]
    fn server_keeps_one_entry_over_its_bytes() {
        let mut server = Server::new();
        let key = (addr(), 7);
        let big = Entry::Done(Shape { m: 1, k: 1, n: 1 }, vec![0; SERVER_BYTES + 4], Bitmap::new(1), (0, Instant::now()));
        server.remember((addr(), 6), Entry::Partial(Shape { m: 1, k: 1, n: 1 }, Assembly::new(2)), true);
        server.remember(key, big, true);
        assert_eq!(server.order.len(), 1);
        assert!(server.entries.contains_key(&key));
        assert_eq!(server.bytes, SERVER_BYTES + 4);
    }

    #[test]
    fn dropper_drops_every_nth() {
        let mut d = Dropper::new(3);
        let lost: Vec<bool> = (0..7).map(|_| d.drop_next()).collect();
        assert_eq!(lost, [false, false, true, false, false, true, false]);
        assert_eq!(d.dropped, 2);
        let mut never = Dropper::new(0);
        assert!((0..100).all(|_| !never.drop_next()));
    }

    #[test]
    fn bench_inputs_depend_on_seed_and_shape() {
        let s = Shape { m: 3, k: 4, n: 5 };
        assert_eq!(bench_inputs(1, s), bench_inputs(1, s));
        assert_ne!(bench_inputs(1, s).0, bench_inputs(2, s).0);
        assert_ne!(bench_inputs(1, s).0, bench_inputs(1, Shape { m: 3, k: 4, n: 6 }).0);
        assert_eq!(digest(&[]), 0xCBF2_9CE4_8422_2325);
        assert_eq!(digest(&[1, -7, 1 << 30]), kcore::job::digest(&[1, -7, 1 << 30]));
    }

    /// The server and the client over real UDP sockets on the loopback, with
    /// datagrams lost in both directions: every result must still be exact,
    /// and both sides must have repaired losses.
    fn loopback(window: usize, threads: usize, shapes: &[Shape], random: usize) {
        let server_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        server_socket.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let server_addr = server_socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            let (mut din, mut dout) = (Dropper::new(5), Dropper::new(7));
            let mut server = Server::with_threads(threads);
            serve(&server_socket, &mut din, &mut dout, &mut server, |_, _, _| stop2.load(Ordering::Relaxed)).unwrap();
            (server.stats, din.dropped, dout.dropped)
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let mut client = Client { socket: &socket, server: server_addr, max_polls: 400, next_id: 1, window };
        client.hello().unwrap();
        let mut rng = SplitMix64(42);
        let mut total = ClientStats::default();
        let mut all: Vec<Shape> = shapes.to_vec();
        all.extend((0..random).map(|_| Shape { m: rng.dim(SMALL_DIM), k: rng.dim(SMALL_DIM), n: rng.dim(SMALL_DIM) }));
        for (i, &shape) in all.iter().enumerate() {
            let a = rng.i8s(shape.m * shape.k);
            let b = rng.i8s(shape.n * shape.k);
            let (c, stats) = client.matmul(&a, &b, shape).unwrap();
            assert_eq!(c, reference(&a, &b, shape), "request {i} {shape:?}");
            total.add(stats);
        }
        stop.store(true, Ordering::Relaxed);
        let (stats, dropped_in, dropped_out) = thread.join().unwrap();
        assert!(dropped_in > 0 && dropped_out > 0);
        assert!(total.request_chunks_resent > 0, "{total:?}");
        assert!(stats.result_chunks_resent > 0, "{stats:?}");
        assert!(total.sent > 0 && total.received > 0);
        assert_eq!(stats.refused, 0);
    }

    #[test]
    fn loopback_with_losses_is_exact() {
        loopback(0, 1, &[Shape::cube(SMALL_DIM)], 59);
    }

    #[test]
    fn loopback_large_windowed_with_losses_is_exact() {
        loopback(16, 4, &[Shape::cube(MAX_DIM), Shape { m: 300, k: 77, n: 450 }], 10);
    }
}
