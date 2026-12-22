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
//!
//! # Resident model mode
//!
//! Four more kinds, the messages above unchanged: `LoadModel` makes a model
//! of `L` int8 matrices `K x K` resident on the server, generated there from
//! a seed ([`model_weights`]; nothing is uploaded), answered by `ModelReady`
//! with the model's digest. `ChainRequest` carries one input `x` (`M x K`
//! int8; header `m` = `M`, `k` = `K`, `n` = model id) in chunks, with the
//! same bursts, `Missing`, `Poll` and repairs as `Request`; the server runs
//! the whole chain `x <- requant(x * W_l)` over the `L` layers and answers
//! with one `ChainResult` chunk: the digest of the final matrix, its first
//! row and the server's timings ([`ChainOutcome`]). Unknown model, wrong
//! `K` or a refused shape: `Refused`. docs/G4_OFFLOAD.md, "Resident model".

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
    /// Server to client: the shape (or, for the resident mode, the model or
    /// its parameters) is refused.
    Refused = 7,
    /// Resident mode, client to server: make a model resident (see
    /// [`ModelSpec`]); answered by `ModelReady` or `Refused`.
    LoadModel = 8,
    /// Server to client. Data: [`ModelReady`].
    ModelReady = 9,
    /// Resident mode: a chunk of the input of a chain (`m x k` `i8`); the
    /// header's `n` is the model id. Answered like `Request`.
    ChainRequest = 10,
    /// A chunk of the result of a chain ([`ChainOutcome`], one chunk).
    ChainResult = 11,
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
            8 => Kind::LoadModel,
            9 => Kind::ModelReady,
            10 => Kind::ChainRequest,
            11 => Kind::ChainResult,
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
///
/// Generic over the element type of `bt`: `i16` for the products of G4
/// (`b` widened once), `i8` for the resident weights of the chains, widened
/// in the loop so a model of `L x K x K` bytes is not held twice.
fn server_rows<T: Copy + Into<i16>>(a_rows: &[i8], bt: &[T], c_rows: &mut [i32], k: usize, n: usize) {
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
                    let y: i16 = brow[j].into();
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
                    *acc += i32::from(x * y.into());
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
    product_threads(a, &bt, shape, max_threads)
}

/// `c = a * bt` (`a` is `m x k`, `bt` is `k x n`), the rows of `c` split into
/// contiguous blocks, one per thread (see [`threads_for`]).
fn product_threads<T: Copy + Into<i16> + Sync>(a: &[i8], bt: &[T], shape: Shape, max_threads: usize) -> Vec<i32> {
    let Shape { m, k, n } = shape;
    let mut c = vec![0i32; m * n];
    let threads = threads_for(shape, max_threads);
    if threads == 1 {
        server_rows(a, bt, &mut c, k, n);
        return c;
    }
    let rows = m.div_ceil(threads);
    std::thread::scope(|s| {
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

/// What a request asks for: a product (`Request`, G4) or a chain on a
/// resident model (`ChainRequest`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Matmul,
    Chain,
}

impl Op {
    fn result_kind(self) -> Kind {
        match self {
            Op::Matmul => Kind::Result,
            Op::Chain => Kind::ChainResult,
        }
    }
}

enum Entry {
    Partial(Shape, Assembly, Op),
    /// The result, the result chunks sent so far, and the number of chunks
    /// the client held when last answered, with the time of that answer.
    Done(Shape, Vec<u8>, Bitmap, (usize, Instant), Op),
}

impl Entry {
    fn bytes(&self) -> usize {
        match self {
            Entry::Partial(_, asm, _) => asm.bytes.len(),
            Entry::Done(_, c, _, _, _) => c.len(),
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
    /// `LoadModel` accepted (a repeat of a resident model's is counted too)
    /// and chains computed.
    pub loads: u64,
    pub chains: u64,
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
    /// Resident models, oldest first, at most [`MODEL_SLOTS`].
    models: Vec<Model>,
    /// Models made resident and chains computed since the owner last emptied
    /// these lists.
    pub loaded: Vec<Loaded>,
    pub chained: Vec<Chained>,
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
            models: Vec::new(),
            loaded: Vec::new(),
            chained: Vec::new(),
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
    fn result_burst(&mut self, h: &Header, op: Op, c: &[u8], held: &Bitmap, sent: &mut Bitmap) -> Vec<Vec<u8>> {
        let next = held.missing(h.window.into());
        let out = chunk_datagrams(op.result_kind(), h.id, h.shape, c, &next, h.window);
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
            Kind::LoadModel => match ModelSpec::decode(&h, data) {
                Some(spec) => {
                    self.stats.loads += 1;
                    let ready = self.load(spec);
                    vec![reply(Kind::ModelReady, &ready.encode())]
                }
                None => {
                    self.stats.refused += 1;
                    vec![reply(Kind::Refused, &[])]
                }
            },
            Kind::Request | Kind::ChainRequest => {
                let op = if h.kind == Kind::Request { Op::Matmul } else { Op::Chain };
                let len = match op {
                    Op::Matmul => h.shape.valid().then(|| h.shape.request_bytes()),
                    Op::Chain => self.chain_input_bytes(h.shape),
                };
                let Some(len) = len else {
                    self.stats.refused += 1;
                    return vec![reply(Kind::Refused, &[])];
                };
                // A known entry is taken out and put back under the key that
                // `order` still holds; a new one becomes the newest.
                let known = self.entries.remove(&key);
                let is_new = known.is_none();
                let entry = match known {
                    Some(e) => {
                        self.bytes -= e.bytes();
                        e
                    }
                    None => Entry::Partial(h.shape, Assembly::new(len), op),
                };
                let mut out = Vec::new();
                let entry = match entry {
                    Entry::Partial(shape, mut asm, e_op) if shape == h.shape && e_op == op => {
                        if !asm.put(h.index.into(), h.count.into(), data) {
                            self.stats.ignored += 1;
                        }
                        if asm.complete() {
                            let c = match op {
                                Op::Matmul => self.compute(shape, &asm.bytes),
                                Op::Chain => self.compute_chain(shape, &asm.bytes),
                            };
                            let mut sent = Bitmap::new(chunks(c.len()));
                            out = self.result_burst(&h, op, &c, &Bitmap::new(sent.len()), &mut sent);
                            Entry::Done(shape, c, sent, (0, Instant::now()), op)
                        } else {
                            if h.ack() {
                                self.stats.missing_sent += 1;
                                out = vec![reply(Kind::Missing, asm.held.as_bytes())];
                            }
                            Entry::Partial(shape, asm, op)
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
                    Some(Entry::Done(shape, c, mut sent, (count, at), op)) if shape == h.shape => {
                        let held = Bitmap::from_bytes(data, sent.len());
                        // Polls the client sent while the product was being
                        // computed arrive together, all holding as much as the
                        // first: answer one, not each with the same burst.
                        if held.count() == count && at.elapsed() < REPEAT_GAP {
                            self.stats.repeats += 1;
                            self.entries.insert(key, Entry::Done(shape, c, sent, (count, at), op));
                            return Vec::new();
                        }
                        let out = self.result_burst(&h, op, &c, &held, &mut sent);
                        self.entries.insert(key, Entry::Done(shape, c, sent, (held.count(), Instant::now()), op));
                        out
                    }
                    other => {
                        self.stats.missing_sent += 1;
                        let out = match &other {
                            Some(Entry::Partial(shape, asm, _)) if *shape == h.shape => {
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
        let mut request = i8s_to_bytes(a);
        request.extend(i8s_to_bytes(b));
        let (c, stats) = self.exchange(Kind::Request, shape, &request, shape.result_bytes())?;
        Ok((bytes_to_i32s(&c), stats))
    }

    /// One request (`kind` chunks of `request`) and its result
    /// (`result_len` bytes of the matching result kind), with the bursts,
    /// polls and repairs described at the top of this file.
    fn exchange(&mut self, kind: Kind, shape: Shape, request: &[u8], result_len: usize) -> io::Result<(Vec<u8>, ClientStats)> {
        let window = u16::try_from(self.window).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "window"))?;
        let result_kind = if kind == Kind::ChainRequest { Kind::ChainResult } else { Kind::Result };
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let req_count = chunks(request.len());
        let mut stats = ClientStats::default();
        let mut sent_upto = 0;
        let first = self.request_burst(&Bitmap::new(req_count), &mut sent_upto, &mut stats);
        self.send(chunk_datagrams(kind, id, shape, request, &first, window), &mut stats)?;
        let mut result = Assembly::new(result_len);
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
                        k if k == result_kind => {
                            let before = result.held.count();
                            if !result.put(h.index.into(), h.count.into(), data) || result.held.count() == before {
                                stats.stale += 1;
                            }
                            if result.complete() {
                                return Ok((result.bytes, stats));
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
                            self.send(chunk_datagrams(kind, id, shape, request, &next, window), &mut stats)?;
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

// ---- Resident model mode ----------------------------------------------------
//
// The server keeps `L` int8 weight matrices `W_0 .. W_{L-1}` (`K x K`)
// resident and runs a whole chain on one input `x_0` (`M x K` int8) per
// request: for each layer `acc = x_l * W_l` (`i32`, exact), then
// `x_{l+1} = requant(acc, shift)`. Only the input travels to the server; a
// digest of `x_L`, its first row (at most [`FIRST_ROW_MAX`] bytes) and the
// server's timings come back. The weights are NOT sent: both sides generate
// them from the model's seed ([`model_weights`]), which stands for "load a
// model from storage". docs/G4_OFFLOAD.md, "Resident model", has the layout.

/// Largest `K` of a resident model: `|acc| <= 8192 * 2^14 = 2^27`.
pub const MAX_CHAIN_K: usize = 8192;
/// Most layers of a resident model.
pub const MAX_LAYERS: usize = 64;
/// Largest `L * K * K` (bytes of weights) of one resident model.
pub const MAX_MODEL_BYTES: usize = 1 << 31;
/// Largest `M` of a chain, and largest `M * K` (bytes of one input: at most
/// 2997 chunks, a bitmap of 375 bytes).
pub const MAX_CHAIN_M: usize = 4096;
pub const MAX_CHAIN_INPUT: usize = 1 << 22;
/// Models a server keeps resident; loading one more drops the oldest.
pub const MODEL_SLOTS: usize = 2;
/// Bytes of the final matrix's first row sent back at most.
pub const FIRST_ROW_MAX: usize = 1024;
/// Bytes of a [`ChainOutcome`] before the first row.
pub const CHAIN_FIXED: usize = 40;
/// The increment of [`SplitMix64`]'s state.
pub const GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// Round to nearest (ties towards +infinity) after an arithmetic shift right
/// by `shift` (`1..=30`), then saturate to `i8`:
/// `clamp((acc + 2^(shift-1)) >> shift, -128, 127)`. No overflow: `|acc| <=
/// 2^27` and `2^27 + 2^29 < 2^31`.
pub fn requant(acc: i32, shift: u32) -> i8 {
    ((acc + (1 << (shift - 1))) >> shift).clamp(-128, 127) as i8
}

/// The default shift for `K`: `(13 + ceil(log2 K)) / 2`, about
/// `log2(74 * sqrt(K))`, so a layer neither blows up nor shrinks its input
/// much (74 is the standard deviation of a uniform int8).
pub fn default_shift(k: usize) -> u32 {
    (13 + k.max(1).next_power_of_two().trailing_zeros()) / 2
}

/// `len` int8 values from the SplitMix64 stream of `seed` starting at its
/// `start`-th output: value `e` is the top byte of output `start + e`, whose
/// state is `seed + (start + e + 1) * GAMMA` (mod 2^64).
pub fn splitmix_i8s_at(seed: u64, start: u64, len: usize) -> Vec<i8> {
    SplitMix64(seed.wrapping_add(start.wrapping_mul(GAMMA))).i8s(len)
}

/// The weights of a model, `layers` matrices `K x K` row-major one after the
/// other (`W_l[p][j]` at `l*K*K + p*K + j`): the first `L*K*K` outputs of
/// SplitMix64(`seed`), top byte of each. Generated in `threads` blocks
/// (on the calling thread alone when `threads` is 1).
pub fn model_weights(seed: u64, layers: usize, k: usize, threads: usize) -> Vec<i8> {
    let len = layers * k * k;
    let threads = threads.clamp(1, 64).min(len.div_ceil(1 << 20)).max(1);
    if threads == 1 {
        // No thread is started: the guest calls this too, and RunuX
        // processes have one thread.
        return SplitMix64(seed).i8s(len);
    }
    let block = len.div_ceil(threads);
    let mut w = vec![0i8; len];
    std::thread::scope(|s| {
        for (b, out) in w.chunks_mut(block).enumerate() {
            s.spawn(move || out.copy_from_slice(&splitmix_i8s_at(seed, (b * block) as u64, out.len())));
        }
    });
    w
}

/// The input of chain number `index` of a run with input seed `seed`: the
/// first `M*K` outputs of SplitMix64(`seed + index`), top byte of each.
pub fn chain_input(seed: u64, index: u64, m: usize, k: usize) -> Vec<i8> {
    SplitMix64(seed.wrapping_add(index)).i8s(m * k)
}

/// FNV-1a, 64 bits, over `bytes`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
    }
    h
}

/// The digest of a matrix of `bytes` with rows of `cols` bytes: FNV-1a of
/// each row, then FNV-1a of those row hashes as 8 little-endian bytes each.
/// (Two levels, so a server can hash the rows in parallel.)
pub fn rows_digest(bytes: &[u8], cols: usize) -> u64 {
    let hashes: Vec<u8> = bytes.chunks(cols.max(1)).flat_map(|r| fnv1a(r).to_le_bytes()).collect();
    fnv1a(&hashes)
}

/// The digest of a model: [`rows_digest`] of the `L x K` matrix of column
/// sums `sum_p W_l[p][j]`, each an `i32` little-endian (rows of `4K` bytes).
pub fn model_digest(weights: &[i8], layers: usize, k: usize) -> u64 {
    let mut sums = Vec::with_capacity(layers * k * 4);
    for w in weights.chunks(k * k).take(layers) {
        let mut col = vec![0i32; k];
        for row in w.chunks(k) {
            for (c, &x) in col.iter_mut().zip(row) {
                *c += i32::from(x);
            }
        }
        sums.extend(col.iter().flat_map(|c| c.to_le_bytes()));
    }
    rows_digest(&sums, 4 * k)
}

/// The server's chain: each layer with the threaded product of G4
/// (`W_l` is already `k x n`), then [`requant`].
pub fn chain_threads(weights: &[i8], layers: usize, k: usize, x: &[i8], m: usize, shift: u32, threads: usize) -> Vec<i8> {
    assert!(weights.len() >= layers * k * k && x.len() == m * k && k <= MAX_CHAIN_K);
    let mut x = x.to_vec();
    for w in weights.chunks(k * k).take(layers) {
        let acc = product_threads(&x, w, Shape { m, k, n: k }, threads);
        x = acc.iter().map(|&a| requant(a, shift)).collect();
    }
    x
}

/// The same chain written independently: the weights generated one layer at
/// a time from one SplitMix64 stream, transposed, multiplied by
/// `kcore::int8::matmul_i8` (the code RunuX runs), rounded in `i64`. The
/// guest uses it to check small chains itself.
pub fn chain_reference(seed: u64, layers: usize, k: usize, shift: u32, x: &[i8], m: usize) -> Vec<i8> {
    let mut rng = SplitMix64(seed);
    let mut x = x.to_vec();
    let half = 1i64 << (shift - 1);
    for _ in 0..layers {
        let w = rng.i8s(k * k);
        let mut wt = vec![0i8; k * k];
        for p in 0..k {
            for j in 0..k {
                wt[j * k + p] = w[p * k + j];
            }
        }
        let acc = reference(&x, &wt, Shape { m, k, n: k });
        x = acc.iter().map(|&a| ((i64::from(a) + half) >> shift).clamp(-128, 127) as i8).collect();
    }
    x
}

/// A model to make resident. On the wire (`LoadModel`): the header's shape is
/// (`m` = layers, `k`, `n` = id), the data `seed` (u64), `shift` (u32),
/// `warm_m` (u32: an `M` the server may prepare for, 0 for none), all
/// little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelSpec {
    pub id: u16,
    pub layers: usize,
    pub k: usize,
    pub seed: u64,
    pub shift: u32,
    pub warm_m: usize,
}

impl ModelSpec {
    pub fn valid(&self) -> bool {
        (1..=MAX_LAYERS).contains(&self.layers)
            && (1..=MAX_CHAIN_K).contains(&self.k)
            && self.layers * self.k * self.k <= MAX_MODEL_BYTES
            && (1..=30).contains(&self.shift)
            && self.warm_m <= MAX_CHAIN_M
    }
    /// The same weights and shift (`warm_m` aside).
    pub fn same_model(&self, o: &ModelSpec) -> bool {
        (self.id, self.layers, self.k, self.seed, self.shift) == (o.id, o.layers, o.k, o.seed, o.shift)
    }
    pub fn shape(&self) -> Shape {
        Shape { m: self.layers, k: self.k, n: self.id.into() }
    }
    pub fn data(&self) -> Vec<u8> {
        let mut d = self.seed.to_le_bytes().to_vec();
        d.extend_from_slice(&self.shift.to_le_bytes());
        d.extend_from_slice(&(self.warm_m as u32).to_le_bytes());
        d
    }
    pub fn datagram(&self, id: u32) -> Vec<u8> {
        Header::new(Kind::LoadModel, id, self.shape()).encode(&self.data())
    }
    /// The spec of a `LoadModel` datagram, `None` if malformed or invalid.
    pub fn decode(h: &Header, data: &[u8]) -> Option<ModelSpec> {
        let d: &[u8; 16] = data.try_into().ok()?;
        let spec = ModelSpec {
            id: u16::try_from(h.shape.n).ok()?,
            layers: h.shape.m,
            k: h.shape.k,
            seed: u64::from_le_bytes(d[0..8].try_into().ok()?),
            shift: u32::from_le_bytes(d[8..12].try_into().ok()?),
            warm_m: u32::from_le_bytes(d[12..16].try_into().ok()?) as usize,
        };
        spec.valid().then_some(spec)
    }
}

/// The answer to `LoadModel`: the model digest ([`model_digest`]), the time
/// the server took to make it resident (generation, upload, warm-up), then
/// the 16 data bytes of the request, echoed. 32 bytes, little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelReady {
    pub digest: u64,
    pub load_us: u64,
    pub spec: ModelSpec,
}

impl ModelReady {
    pub fn encode(&self) -> Vec<u8> {
        let mut d = self.digest.to_le_bytes().to_vec();
        d.extend_from_slice(&self.load_us.to_le_bytes());
        d.extend(self.spec.data());
        d
    }
    pub fn decode(h: &Header, data: &[u8]) -> Option<ModelReady> {
        if data.len() != 32 {
            return None;
        }
        Some(ModelReady {
            digest: u64::from_le_bytes(data[0..8].try_into().ok()?),
            load_us: u64::from_le_bytes(data[8..16].try_into().ok()?),
            spec: ModelSpec::decode(h, &data[16..])?,
        })
    }
}

/// The result of a chain: digest of `x_L` ([`rows_digest`], rows of `K`
/// bytes), the server's compute time (the `L` layers, input already in
/// place, until the result is ready), its total time (complete request to
/// encoded result, as the `computed` line of G4), the model digest, `L`, the
/// length of the first row sent, and that many bytes of `x_L`'s first row.
/// Little-endian: u64 x 4, u32 x 2, then the row ([`CHAIN_FIXED`] + row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainOutcome {
    pub digest: u64,
    pub compute_us: u64,
    pub total_us: u64,
    pub model_digest: u64,
    pub layers: u32,
    pub first_row: Vec<i8>,
}

impl ChainOutcome {
    pub fn encode(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(CHAIN_FIXED + self.first_row.len());
        for v in [self.digest, self.compute_us, self.total_us, self.model_digest] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&self.layers.to_le_bytes());
        d.extend_from_slice(&(self.first_row.len() as u32).to_le_bytes());
        d.extend(i8s_to_bytes(&self.first_row));
        d
    }
    pub fn decode(data: &[u8]) -> Option<ChainOutcome> {
        let u64_at = |i: usize| data.get(i..i + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
        let u32_at = |i: usize| data.get(i..i + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        let len = u32_at(36)? as usize;
        let row = data.get(CHAIN_FIXED..)?;
        if row.len() != len {
            return None;
        }
        Some(ChainOutcome {
            digest: u64_at(0)?,
            compute_us: u64_at(8)?,
            total_us: u64_at(16)?,
            model_digest: u64_at(24)?,
            layers: u32_at(32)?,
            first_row: row.iter().map(|&b| b as i8).collect(),
        })
    }
    /// Bytes of the outcome of a chain with rows of `k` bytes.
    pub fn len_for(k: usize) -> usize {
        CHAIN_FIXED + k.min(FIRST_ROW_MAX)
    }
}

/// A resident model of the CPU server.
struct Model {
    ready: ModelReady,
    weights: Vec<i8>,
}

/// A model made resident, for the server's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub ready: ModelReady,
    /// False when the model was already resident (a repeated `LoadModel`).
    pub fresh: bool,
}

/// A chain computed, for the server's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chained {
    pub model: u16,
    pub m: usize,
    pub k: usize,
    pub layers: usize,
    pub threads: usize,
    pub compute: Duration,
    pub total: Duration,
    pub digest: u64,
}

impl Server {
    /// Make `spec` resident, or find it resident already (idempotent: a
    /// repeated `LoadModel` does not regenerate). Another model of the same
    /// id is replaced; past [`MODEL_SLOTS`] the oldest is dropped.
    fn load(&mut self, spec: ModelSpec) -> ModelReady {
        if let Some(m) = self.models.iter().find(|m| m.ready.spec.same_model(&spec)) {
            let ready = m.ready;
            self.loaded.push(Loaded { ready, fresh: false });
            return ready;
        }
        self.models.retain(|m| m.ready.spec.id != spec.id);
        while self.models.len() >= MODEL_SLOTS {
            self.models.remove(0);
        }
        let start = Instant::now();
        let weights = model_weights(spec.seed, spec.layers, spec.k, self.threads);
        let digest = model_digest(&weights, spec.layers, spec.k);
        let ready = ModelReady { digest, load_us: start.elapsed().as_micros() as u64, spec };
        self.models.push(Model { ready, weights });
        self.loaded.push(Loaded { ready, fresh: true });
        ready
    }

    /// Bytes of the input of a chain of `shape` (`m`, `k`, `n` = model id),
    /// `None` if no such model is resident or the shape is refused.
    fn chain_input_bytes(&self, shape: Shape) -> Option<usize> {
        let m = self.models.iter().find(|m| usize::from(m.ready.spec.id) == shape.n)?;
        (m.ready.spec.k == shape.k && (1..=MAX_CHAIN_M).contains(&shape.m) && shape.m * shape.k <= MAX_CHAIN_INPUT)
            .then_some(shape.m * shape.k)
    }

    /// The encoded [`ChainOutcome`] of a complete chain request (checked by
    /// `chain_input_bytes` in the same `handle` call).
    fn compute_chain(&mut self, shape: Shape, request: &[u8]) -> Vec<u8> {
        let start = Instant::now();
        let model = self.models.iter().find(|m| usize::from(m.ready.spec.id) == shape.n).expect("model checked");
        let spec = model.ready.spec;
        let x: Vec<i8> = request.iter().map(|&b| b as i8).collect();
        let t = Instant::now();
        let y = chain_threads(&model.weights, spec.layers, spec.k, &x, shape.m, spec.shift, self.threads);
        let compute = t.elapsed();
        let bytes = i8s_to_bytes(&y);
        let mut out = ChainOutcome {
            digest: rows_digest(&bytes, spec.k),
            compute_us: compute.as_micros() as u64,
            total_us: 0,
            model_digest: model.ready.digest,
            layers: spec.layers as u32,
            first_row: y[..spec.k.min(FIRST_ROW_MAX)].to_vec(),
        };
        out.total_us = start.elapsed().as_micros() as u64;
        self.stats.chains += 1;
        self.chained.push(Chained {
            model: spec.id,
            m: shape.m,
            k: spec.k,
            layers: spec.layers,
            threads: threads_for(Shape { m: shape.m, k: spec.k, n: spec.k }, self.threads),
            compute,
            total: start.elapsed(),
            digest: out.digest,
        });
        out.encode()
    }
}

/// How often a client resends an unanswered `LoadModel`: the server may be
/// generating (and, on an accelerator, uploading and compiling) a large
/// model, during which it answers nothing.
pub const LOAD_RESEND: Duration = Duration::from_millis(500);

impl Client<'_> {
    /// Make `spec` resident on the server; returns the server's answer and
    /// the round trip. Resends every [`LOAD_RESEND`] until `max_wait`.
    pub fn load_model(&mut self, spec: &ModelSpec, max_wait: Duration) -> io::Result<(ModelReady, Duration)> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let datagram = spec.datagram(id);
        let start = Instant::now();
        let mut sent_at = start;
        self.socket.send_to(&datagram, self.server)?;
        let mut buf = [0u8; 2048];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    let Some((h, data)) = Header::decode(&buf[..len]) else { continue };
                    if from != self.server || h.id != id {
                        continue;
                    }
                    match h.kind {
                        Kind::ModelReady => match ModelReady::decode(&h, data) {
                            Some(r) if r.spec == *spec => return Ok((r, start.elapsed())),
                            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "ModelReady does not echo the model")),
                        },
                        Kind::Refused => return Err(io::Error::new(io::ErrorKind::InvalidInput, "model refused by the server")),
                        _ => {}
                    }
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(e) => return Err(e),
            }
            if start.elapsed() >= max_wait {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer to LoadModel"));
            }
            if sent_at.elapsed() >= LOAD_RESEND {
                sent_at = Instant::now();
                self.socket.send_to(&datagram, self.server)?;
            }
        }
    }

    /// Run the resident model `model` on `x` (`m x k`): only `x` is sent,
    /// the [`ChainOutcome`] comes back.
    pub fn run_chain(&mut self, model: u16, x: &[i8], m: usize, k: usize) -> io::Result<(ChainOutcome, ClientStats)> {
        assert_eq!(x.len(), m * k);
        let shape = Shape { m, k, n: model.into() };
        let (bytes, stats) = self.exchange(Kind::ChainRequest, shape, &i8s_to_bytes(x), ChainOutcome::len_for(k))?;
        let out = ChainOutcome::decode(&bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed chain result"))?;
        Ok((out, stats))
    }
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
        let big = Entry::Done(
            Shape { m: 1, k: 1, n: 1 },
            vec![0; SERVER_BYTES + 4],
            Bitmap::new(1),
            (0, Instant::now()),
            Op::Matmul,
        );
        server.remember((addr(), 6), Entry::Partial(Shape { m: 1, k: 1, n: 1 }, Assembly::new(2), Op::Matmul), true);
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
    // ---- Resident model mode ----

    /// Pinned values, asserted by tools/tpu_offload/test_resident.py too: the
    /// Rust and Python generators, chains and digests agree bit for bit.
    pub const KAT_MODEL_DIGEST: u64 = 0x1623_bc71_2021_a12f;
    pub const KAT_CHAIN_DIGEST: u64 = 0x213a_1011_7ed0_75ad;

    #[test]
    fn resident_known_answers() {
        // FNV-1a 64 of "a", the published test vector.
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(rows_digest(b"ab", 1), fnv1a(&[fnv1a(b"a").to_le_bytes(), fnv1a(b"b").to_le_bytes()].concat()));
        let w = model_weights(1, 2, 8, 1);
        assert_eq!(&w[..8], &[-111, -66, -8, 113, 113, -61, -32, -123]);
        assert_eq!(model_digest(&w, 2, 8), KAT_MODEL_DIGEST);
        let x = chain_input(2, 0, 3, 8);
        assert_eq!(default_shift(8), 8);
        let y = chain_threads(&w, 2, 8, &x, 3, 8, 1);
        assert_eq!(&y[..8], &[-44, 56, 2, -10, -47, 49, 47, -24]);
        assert_eq!(rows_digest(&i8s_to_bytes(&y), 8), KAT_CHAIN_DIGEST);
        assert_eq!(chain_reference(1, 2, 8, 8, &x, 3), y);
    }

    #[test]
    fn requant_rounds_and_saturates() {
        for shift in [1u32, 8, 13, 30] {
            let h = 1i32 << (shift - 1);
            assert_eq!(requant(0, shift), 0);
            assert_eq!(requant(h, shift), 1, "a tie rounds up");
            assert_eq!(requant(h - 1, shift), 0);
            assert_eq!(requant(-h, shift), 0, "a negative tie rounds up too");
            assert_eq!(requant(-h - 1, shift), -1);
            assert_eq!(requant(1 << 27, shift), if shift >= 21 { ((1i64 << 27) + i64::from(h)) as i32 >> shift } else { 127 } as i8);
            assert_eq!(requant(-(1 << 27), shift), if shift >= 21 { ((h - (1 << 27)) >> shift) as i8 } else { -128 });
        }
        assert_eq!(requant(127 << 8, 8), 127);
        assert_eq!(requant(128 << 8, 8), 127);
        assert_eq!(requant(-128 << 8, 8), -128);
        assert_eq!(requant(-129 << 8, 8), -128);
        assert_eq!([default_shift(1), default_shift(256), default_shift(512), default_shift(4096), default_shift(8192)], [6, 10, 11, 12, 13]);
    }

    #[test]
    fn weights_are_one_stream_whatever_the_threads() {
        // 2 x 800 x 800 = 1.28 M values: two blocks of 1 MiB or more.
        let want = SplitMix64(99).i8s(2 * 800 * 800);
        for threads in [1, 2, 3, 7] {
            assert_eq!(model_weights(99, 2, 800, threads), want, "threads={threads}");
        }
        assert_eq!(splitmix_i8s_at(99, 1000, 5), want[1000..1005]);
        assert_eq!(chain_input(5, 3, 2, 4), SplitMix64(8).i8s(8));
    }

    #[test]
    fn server_chain_equals_kcore_reference() {
        let mut rng = SplitMix64(31);
        let mut cases = vec![(3, 600, 5), (1, 1, 1), (2, 256, 8), (4, 97, 33)];
        for _ in 0..6 {
            cases.push((rng.dim(4), rng.dim(200), rng.dim(40)));
        }
        for (layers, k, m) in cases {
            let seed = rng.next_u64();
            let w = model_weights(seed, layers, k, 2);
            let x = rng.i8s(m * k);
            let shift = default_shift(k);
            let want = chain_reference(seed, layers, k, shift, &x, m);
            for threads in [1, 3, 8] {
                assert_eq!(chain_threads(&w, layers, k, &x, m, shift, threads), want, "{layers}:{k}:{m} threads={threads}");
            }
        }
    }

    /// K = MAX_CHAIN_K with extreme values: sums of `2^27`, no overflow.
    #[test]
    fn chain_extremes_at_max_k() {
        let k = MAX_CHAIN_K;
        let w = vec![-128i8; k * k];
        let x = vec![-128i8; 2 * k];
        let acc = product_threads(&x, &w, Shape { m: 2, k, n: k }, 2);
        assert!(acc.iter().all(|&a| a == 1 << 27));
        assert_eq!(chain_threads(&w, 1, k, &x, 2, 20, 2), vec![127i8; 2 * k], "2^27 + 2^19 >> 20 = 128 saturates");
        assert_eq!(chain_threads(&w, 1, k, &x, 2, 21, 4), vec![64i8; 2 * k]);
    }

    #[test]
    fn model_spec_ready_and_outcome_round_trip() {
        let spec = ModelSpec { id: 7, layers: 16, k: 8192, seed: 0xdead_beef_0123_4567, shift: 13, warm_m: 256 };
        assert!(spec.valid());
        let d = spec.datagram(42);
        let (h, data) = Header::decode(&d).unwrap();
        assert_eq!((h.kind, h.id, h.shape), (Kind::LoadModel, 42, Shape { m: 16, k: 8192, n: 7 }));
        assert_eq!(data.len(), 16);
        assert_eq!(ModelSpec::decode(&h, data), Some(spec));
        assert_eq!(ModelSpec::decode(&h, &data[..15]), None);
        for bad in [
            ModelSpec { layers: 0, ..spec },
            ModelSpec { layers: MAX_LAYERS + 1, k: 8, ..spec },
            ModelSpec { k: MAX_CHAIN_K + 1, layers: 1, ..spec },
            ModelSpec { layers: 33, ..spec },
            ModelSpec { shift: 0, ..spec },
            ModelSpec { shift: 31, ..spec },
            ModelSpec { warm_m: MAX_CHAIN_M + 1, ..spec },
        ] {
            assert!(!bad.valid(), "{bad:?}");
            let (h, data) = Header::decode(&bad.datagram(1)).map(|(h, d)| (h, d.to_vec())).unwrap();
            assert_eq!(ModelSpec::decode(&h, &data), None);
        }
        assert!(spec.same_model(&ModelSpec { warm_m: 1, ..spec }));
        assert!(!spec.same_model(&ModelSpec { seed: 1, ..spec }));
        let ready = ModelReady { digest: 1, load_us: 2, spec };
        assert_eq!(ModelReady::decode(&h, &ready.encode()), Some(ready));
        assert_eq!(ModelReady::decode(&h, &ready.encode()[..31]), None);
        let out = ChainOutcome { digest: 3, compute_us: 4, total_us: 5, model_digest: 6, layers: 7, first_row: vec![-1, 2, 127] };
        let enc = out.encode();
        assert_eq!(enc.len(), CHAIN_FIXED + 3);
        assert_eq!(ChainOutcome::decode(&enc), Some(out));
        assert_eq!(ChainOutcome::decode(&enc[..enc.len() - 1]), None);
        assert_eq!(ChainOutcome::decode(&enc[..20]), None);
        assert_eq!(ChainOutcome::len_for(8192), CHAIN_FIXED + FIRST_ROW_MAX);
        assert!(HEADER + ChainOutcome::len_for(MAX_CHAIN_K) <= HEADER + CHUNK);
        // The largest input's chunk count and bitmap fit the header and a datagram.
        assert!(chunks(MAX_CHAIN_INPUT) <= usize::from(u16::MAX) && HEADER + chunks(MAX_CHAIN_INPUT).div_ceil(8) <= 1472);
    }

    fn load(server: &mut Server, spec: ModelSpec, id: u32) -> (Kind, Option<ModelReady>) {
        let out = server.handle(addr(), &spec.datagram(id));
        assert_eq!(out.len(), 1);
        let (h, data) = Header::decode(&out[0]).unwrap();
        (h.kind, ModelReady::decode(&h, data))
    }

    #[test]
    fn server_loads_models_idempotently_and_evicts() {
        let mut server = Server::with_threads(2);
        let spec = ModelSpec { id: 1, layers: 2, k: 8, seed: 1, shift: 8, warm_m: 0 };
        let (kind, ready) = load(&mut server, spec, 10);
        assert_eq!(kind, Kind::ModelReady);
        let ready = ready.unwrap();
        assert_eq!(ready.digest, KAT_MODEL_DIGEST);
        // A repeat (a retry, another warm_m): the same answer, no regeneration.
        let (_, again) = load(&mut server, ModelSpec { warm_m: 3, ..spec }, 11);
        assert_eq!(again.unwrap().digest, ready.digest);
        assert_eq!(again.unwrap().load_us, ready.load_us);
        assert_eq!(server.loaded.iter().map(|l| l.fresh).collect::<Vec<_>>(), [true, false]);
        // Same id, another seed: replaced.
        let (_, other) = load(&mut server, ModelSpec { seed: 2, ..spec }, 12);
        assert_ne!(other.unwrap().digest, ready.digest);
        assert_eq!(server.models.len(), 1);
        // More models than slots: the oldest goes.
        for id in 2..=(MODEL_SLOTS as u16 + 1) {
            load(&mut server, ModelSpec { id, ..spec }, 20 + u32::from(id));
        }
        assert_eq!(server.models.len(), MODEL_SLOTS);
        assert!(server.models.iter().all(|m| m.ready.spec.id != 1));
        // Invalid parameters: refused.
        assert_eq!(load(&mut server, ModelSpec { shift: 0, ..spec }, 30).0, Kind::Refused);
        let short = Header::new(Kind::LoadModel, 31, spec.shape()).encode(&[0; 15]);
        assert_eq!(Header::decode(&server.handle(addr(), &short)[0]).unwrap().0.kind, Kind::Refused);
        assert_eq!(server.stats.refused, 2);
        assert_eq!(server.stats.loads, 2 + MODEL_SLOTS as u64 + 1);
    }

    /// A chain driven through `Server::handle` in bursts, with lost input
    /// chunks and a lost result: the outcome must equal the reference.
    #[test]
    fn server_chain_with_lost_chunks() {
        let mut server = Server::with_threads(3);
        let spec = ModelSpec { id: 5, layers: 3, k: 300, seed: 77, shift: default_shift(300), warm_m: 0 };
        let ready = load(&mut server, spec, 1).1.unwrap();
        let (m, k) = (20, 300);
        let x = chain_input(9, 0, m, k);
        let input = i8s_to_bytes(&x);
        let count = chunks(input.len());
        assert_eq!(count, 5);
        let shape = Shape { m, k, n: 5 };
        let w = 2u16;
        let burst = chunk_datagrams(Kind::ChainRequest, 8, shape, &input, &[0, 1], w);
        assert!(server.handle(addr(), &burst[0]).is_empty());
        // Chunk 1 (flagged) arrives; chunk 0 is "lost" on the second try.
        let answer = decode_all(&server.handle(addr(), &burst[1]));
        assert_eq!(answer[0].0.kind, Kind::Missing);
        assert_eq!(Bitmap::from_bytes(&answer[0].1, count).missing(0), vec![2, 3, 4]);
        // A poll before the input is complete: Missing again.
        let poll = |held: &Bitmap| Header { window: w, ..Header::new(Kind::Poll, 8, shape) }.encode(held.as_bytes());
        let answer = decode_all(&server.handle(addr(), &poll(&Bitmap::new(1))));
        assert_eq!(answer[0].0.kind, Kind::Missing);
        let mut out = Vec::new();
        for d in chunk_datagrams(Kind::ChainRequest, 8, shape, &input, &[2, 3, 4], w) {
            out.extend(server.handle(addr(), &d));
        }
        let res = decode_all(&out);
        assert_eq!(res.len(), 1);
        assert_eq!((res[0].0.kind, res[0].0.count), (Kind::ChainResult, 1));
        let got = ChainOutcome::decode(&res[0].1).unwrap();
        let want = chain_reference(77, 3, k, spec.shift, &x, m);
        assert_eq!(got.digest, rows_digest(&i8s_to_bytes(&want), k));
        assert_eq!(got.first_row, want[..k]);
        assert_eq!((got.model_digest, got.layers), (ready.digest, 3));
        assert!(got.total_us >= got.compute_us);
        // The result is lost: a poll gets it again, as a ChainResult.
        let again = decode_all(&server.handle(addr(), &poll(&Bitmap::new(1))));
        assert_eq!(again[0].0.kind, Kind::ChainResult);
        assert_eq!(ChainOutcome::decode(&again[0].1).unwrap(), got);
        assert_eq!(server.stats.chains, 1);
        assert_eq!(server.chained.len(), 1);
        assert_eq!(server.chained[0].digest, got.digest);
        // A late copy does not recompute; the same id as a product is ignored.
        assert!(server.handle(addr(), &burst[0]).is_empty());
        let as_product = Header::new(Kind::Request, 8, Shape { m: 20, k: 300, n: 5 }).encode(&[0; 10]);
        assert!(server.handle(addr(), &as_product).is_empty());
        assert_eq!(server.stats.chains, 1);
    }

    #[test]
    fn server_refuses_chains_without_their_model() {
        let mut server = Server::new();
        let refused = |server: &mut Server, shape: Shape| {
            let d = Header::new(Kind::ChainRequest, 1, shape).encode(&[0]);
            Header::decode(&server.handle(addr(), &d)[0]).unwrap().0.kind
        };
        assert_eq!(refused(&mut server, Shape { m: 1, k: 8, n: 1 }), Kind::Refused);
        load(&mut server, ModelSpec { id: 1, layers: 1, k: 8, seed: 1, shift: 8, warm_m: 0 }, 2);
        assert_eq!(refused(&mut server, Shape { m: 1, k: 9, n: 1 }), Kind::Refused, "wrong K");
        assert_eq!(refused(&mut server, Shape { m: 0, k: 8, n: 1 }), Kind::Refused, "M = 0");
        assert_eq!(refused(&mut server, Shape { m: MAX_CHAIN_M + 1, k: 8, n: 1 }), Kind::Refused);
        assert_eq!(refused(&mut server, Shape { m: 1, k: 8, n: 2 }), Kind::Refused, "unknown model");
        // One complete one-chunk chain: answered.
        let d = Header::new(Kind::ChainRequest, 3, Shape { m: 1, k: 8, n: 1 }).encode(&[1; 8]);
        assert_eq!(Header::decode(&server.handle(addr(), &d)[0]).unwrap().0.kind, Kind::ChainResult);
        assert_eq!(server.stats.refused, 5);
    }

    /// Load and chains over real UDP with losses both ways (the `LoadModel`
    /// itself is resent), mixed with ordinary products: all exact.
    #[test]
    fn loopback_resident_with_losses_is_exact() {
        let server_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        server_socket.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let server_addr = server_socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            // The first datagram received (the LoadModel) is lost.
            let (mut din, mut dout) = (Dropper::new(5), Dropper::new(7));
            din.seen = 4;
            let mut server = Server::with_threads(2);
            serve(&server_socket, &mut din, &mut dout, &mut server, |_, _, _| stop2.load(Ordering::Relaxed)).unwrap();
            (server.stats, din.dropped, dout.dropped)
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let mut client = Client { socket: &socket, server: server_addr, max_polls: 400, next_id: 1, window: 8 };
        let (layers, k, m) = (3, 256, 40);
        let spec = ModelSpec { id: 9, layers, k, seed: 5, shift: default_shift(k), warm_m: m };
        let (ready, _) = client.load_model(&spec, Duration::from_secs(20)).unwrap();
        assert_eq!(ready.digest, model_digest(&model_weights(5, layers, k, 1), layers, k));
        let mut rng = SplitMix64(4);
        let mut total = ClientStats::default();
        for index in 0..6 {
            let x = chain_input(17, index, m, k);
            let (out, stats) = client.run_chain(9, &x, m, k).unwrap();
            total.add(stats);
            let want = chain_reference(5, layers, k, spec.shift, &x, m);
            assert_eq!(out.digest, rows_digest(&i8s_to_bytes(&want), k), "chain {index}");
            assert_eq!(out.first_row, want[..k]);
            let shape = Shape { m: rng.dim(SMALL_DIM), k: rng.dim(SMALL_DIM), n: rng.dim(SMALL_DIM) };
            let (a, b) = (rng.i8s(shape.m * shape.k), rng.i8s(shape.n * shape.k));
            assert_eq!(client.matmul(&a, &b, shape).unwrap().0, reference(&a, &b, shape));
        }
        // A chain on a model the server does not have: an error, not a hang.
        assert_eq!(client.run_chain(3, &[0; 8], 1, 8).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(client.load_model(&ModelSpec { shift: 0, ..spec }, Duration::from_secs(5)).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        stop.store(true, Ordering::Relaxed);
        let (stats, dropped_in, dropped_out) = thread.join().unwrap();
        assert!(dropped_in > 0 && dropped_out > 0);
        assert!(total.request_chunks_resent > 0 || total.polls > 0, "{total:?}");
        assert_eq!(stats.chains, 6);
        assert!(stats.loads >= 1);
    }

    #[test]
    fn load_model_times_out_without_a_server() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let mut client = Client { socket: &socket, server: silent.local_addr().unwrap(), max_polls: 3, next_id: 1, window: 0 };
        let spec = ModelSpec { id: 1, layers: 1, k: 8, seed: 1, shift: 8, warm_m: 0 };
        let start = Instant::now();
        assert_eq!(client.load_model(&spec, LOAD_RESEND * 2).unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= LOAD_RESEND * 2);
        // It was resent: the silent socket holds more than one LoadModel.
        silent.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut buf = [0u8; 64];
        let mut n = 0;
        while silent.recv_from(&mut buf).is_ok() {
            assert_eq!(Header::decode(&buf[..HEADER + 16]).unwrap().0.kind, Kind::LoadModel);
            n += 1;
        }
        assert!(n >= 2, "{n}");
        assert_eq!(client.run_chain(1, &[0; 8], 1, 8).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
