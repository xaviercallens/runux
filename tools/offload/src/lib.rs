// SPDX-License-Identifier: GPL-2.0-only
//! Step G4 (docs/CHANTIER_GPU_TPU.md, docs/G4_OFFLOAD.md): INT8 matrix
//! products sent from a RunuX guest to a server on the host, over UDP through
//! QEMU's user network.
//!
//! The server here computes on the host CPU: it stands where a GPU service
//! would stand, but it is not an accelerator. Its product is written
//! independently of `kcore::int8::matmul_i8` (transposed right-hand side, a
//! different loop order) so that the guest's bit-for-bit comparison checks
//! two implementations, not one implementation twice.
//!
//! # Protocol
//!
//! Every datagram starts with a 16-byte header, little-endian:
//!
//! | bytes | field |
//! |---|---|
//! | 0..2 | magic `G4` |
//! | 2 | kind ([`Kind`]) |
//! | 3 | chunk index |
//! | 4..8 | request id |
//! | 8..10, 10..12, 12..14 | `m`, `k`, `n` |
//! | 14 | chunk count |
//! | 15 | zero |
//!
//! A request is the bytes of `a` (`m x k`, `i8`) followed by those of `b`
//! (`n x k`, `i8`, the layout of `kcore::int8::matmul_i8`), cut into chunks of
//! [`CHUNK`] bytes; the result is `c` (`m x n`, `i32` little-endian), cut the
//! same way. Losses are repaired by the client: when nothing arrives for its
//! timeout it sends `Poll` with the bitmap of result chunks it holds; the
//! server answers with the missing result chunks, or, if the request is not
//! complete, with `Missing` and the bitmap of request chunks it holds, and the
//! client sends those again. No authentication: local network only.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const MAGIC: [u8; 2] = *b"G4";
pub const HEADER: usize = 16;
/// Data bytes per datagram: a multiple of 4, and header plus data fit in
/// one Ethernet frame (`kcore::udp::MAX_PAYLOAD` is 1472).
pub const CHUNK: usize = 1400;
/// Largest `m`, `k` and `n` accepted.
pub const MAX_DIM: usize = 64;
/// Completed or partial requests the server remembers, oldest dropped first.
pub const SERVER_MEMORY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// Client to server; answered by `Welcome`. Data: none.
    Hello = 1,
    Welcome = 2,
    /// A chunk of the request.
    Request = 3,
    /// A chunk of the result.
    Result = 4,
    /// Client to server. Data: `u32` bitmap of the result chunks held.
    Poll = 5,
    /// Server to client. Data: `u32` bitmap of the request chunks held.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub m: usize,
    pub k: usize,
    pub n: usize,
}

impl Shape {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub index: u8,
    pub id: u32,
    pub shape: Shape,
    pub count: u8,
}

impl Header {
    pub fn encode(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + data.len());
        out.extend_from_slice(&MAGIC);
        out.push(self.kind as u8);
        out.push(self.index);
        out.extend_from_slice(&self.id.to_le_bytes());
        for d in [self.shape.m, self.shape.k, self.shape.n] {
            out.extend_from_slice(&(d as u16).to_le_bytes());
        }
        out.push(self.count);
        out.push(0);
        out.extend_from_slice(data);
        out
    }

    /// The header and data of a datagram, or `None` if it is not ours.
    pub fn decode(datagram: &[u8]) -> Option<(Header, &[u8])> {
        if datagram.len() < HEADER || datagram[..2] != MAGIC || datagram[15] != 0 {
            return None;
        }
        let u16_at = |i: usize| u16::from_le_bytes([datagram[i], datagram[i + 1]]) as usize;
        let header = Header {
            kind: Kind::from_u8(datagram[2])?,
            index: datagram[3],
            id: u32::from_le_bytes([datagram[4], datagram[5], datagram[6], datagram[7]]),
            shape: Shape { m: u16_at(8), k: u16_at(10), n: u16_at(12) },
            count: datagram[14],
        };
        Some((header, &datagram[HEADER..]))
    }
}

/// The datagrams carrying `bytes` as chunks of `kind`, all of them or only
/// those whose bit is clear in `held`.
pub fn chunk_datagrams(kind: Kind, id: u32, shape: Shape, bytes: &[u8], held: u32) -> Vec<Vec<u8>> {
    let count = chunks(bytes.len());
    (0..count)
        .filter(|&i| held & (1 << i) == 0)
        .map(|i| {
            let end = ((i + 1) * CHUNK).min(bytes.len());
            Header { kind, index: i as u8, id, shape, count: count as u8 }.encode(&bytes[i * CHUNK..end])
        })
        .collect()
}

/// Reassembly of one message cut into chunks.
#[derive(Clone, Debug)]
pub struct Assembly {
    pub bytes: Vec<u8>,
    pub held: u32,
    pub count: usize,
}

impl Assembly {
    pub fn new(len: usize) -> Assembly {
        Assembly { bytes: vec![0; len], held: 0, count: chunks(len) }
    }
    /// Store chunk `index`; false if the index or its length is wrong.
    pub fn put(&mut self, index: usize, count: usize, data: &[u8]) -> bool {
        if count != self.count || index >= count {
            return false;
        }
        let start = index * CHUNK;
        let end = (start + CHUNK).min(self.bytes.len());
        if data.len() != end - start {
            return false;
        }
        self.bytes[start..end].copy_from_slice(data);
        self.held |= 1 << index;
        true
    }
    pub fn complete(&self) -> bool {
        self.held == (1u64 << self.count).wrapping_sub(1) as u32
    }
}

/// The server's product, written independently of `kcore::int8::matmul_i8`:
/// `b` is transposed first (`k x n`), then each row of `c` accumulates
/// `a[i][p] * bt[p][..]` over `p`, a loop the compiler vectorises. Integer
/// sums of at most 64 products of magnitude `<= 2^14` cannot overflow, so the
/// order of the additions does not change the result.
pub fn server_matmul(a: &[i8], b: &[i8], shape: Shape) -> Vec<i32> {
    let Shape { m, k, n } = shape;
    assert!(a.len() == m * k && b.len() == n * k && k <= MAX_DIM);
    let mut bt = vec![0i32; k * n];
    for j in 0..n {
        for p in 0..k {
            bt[p * n + j] = i32::from(b[j * k + p]);
        }
    }
    let mut c = vec![0i32; m * n];
    for (row, arow) in c.chunks_exact_mut(n).zip(a.chunks_exact(k)) {
        for (p, &x) in arow.iter().enumerate() {
            let x = i32::from(x);
            for (acc, &y) in row.iter_mut().zip(&bt[p * n..(p + 1) * n]) {
                *acc += x * y;
            }
        }
    }
    c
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

enum Entry {
    Partial(Shape, Assembly),
    Done(Shape, Vec<u8>),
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
}

/// The server as a function of the datagrams it receives: no socket, so
/// tests can drive it and lose datagrams on purpose.
#[derive(Default)]
pub struct Server {
    entries: HashMap<(SocketAddr, u32), Entry>,
    order: VecDeque<(SocketAddr, u32)>,
    pub stats: ServerStats,
}

impl Server {
    pub fn new() -> Server {
        Server::default()
    }

    fn remember(&mut self, key: (SocketAddr, u32), entry: Entry) {
        if self.entries.insert(key, entry).is_none() {
            self.order.push_back(key);
            while self.order.len() > SERVER_MEMORY {
                if let Some(old) = self.order.pop_front() {
                    self.entries.remove(&old);
                }
            }
        }
    }

    /// The datagrams to send back to `from` in answer to `datagram`.
    pub fn handle(&mut self, from: SocketAddr, datagram: &[u8]) -> Vec<Vec<u8>> {
        self.stats.received += 1;
        let Some((h, data)) = Header::decode(datagram) else {
            self.stats.ignored += 1;
            return Vec::new();
        };
        let key = (from, h.id);
        let reply = |kind: Kind, data: &[u8]| Header { kind, index: 0, id: h.id, shape: h.shape, count: 1 }.encode(data);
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
                let entry = self
                    .entries
                    .remove(&key)
                    .unwrap_or_else(|| Entry::Partial(h.shape, Assembly::new(h.shape.request_bytes())));
                let mut out = Vec::new();
                let entry = match entry {
                    Entry::Partial(shape, mut asm) if shape == h.shape => {
                        if !asm.put(h.index as usize, h.count as usize, data) {
                            self.stats.ignored += 1;
                        }
                        if asm.complete() {
                            let split = shape.m * shape.k;
                            let a: Vec<i8> = asm.bytes[..split].iter().map(|&x| x as i8).collect();
                            let b: Vec<i8> = asm.bytes[split..].iter().map(|&x| x as i8).collect();
                            let c = i32s_to_bytes(&server_matmul(&a, &b, shape));
                            self.stats.computed += 1;
                            out = chunk_datagrams(Kind::Result, h.id, shape, &c, 0);
                            self.stats.result_chunks_sent += out.len() as u64;
                            Entry::Done(shape, c)
                        } else {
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
                self.remember(key, entry);
                out
            }
            Kind::Poll => {
                self.stats.polls += 1;
                let held = u32::from_le_bytes(data.get(..4).and_then(|d| d.try_into().ok()).unwrap_or([0; 4]));
                match self.entries.get(&key) {
                    Some(Entry::Done(shape, c)) if *shape == h.shape => {
                        let out = chunk_datagrams(Kind::Result, h.id, *shape, c, held);
                        self.stats.result_chunks_sent += out.len() as u64;
                        self.stats.result_chunks_resent += out.len() as u64;
                        out
                    }
                    Some(Entry::Partial(shape, asm)) if *shape == h.shape => {
                        self.stats.missing_sent += 1;
                        vec![reply(Kind::Missing, &asm.held.to_le_bytes())]
                    }
                    _ => {
                        self.stats.missing_sent += 1;
                        vec![reply(Kind::Missing, &0u32.to_le_bytes())]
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
    mut stop: impl FnMut(&Server, &Dropper, &Dropper) -> bool,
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
}

impl ClientStats {
    pub fn add(&mut self, o: ClientStats) {
        self.polls += o.polls;
        self.request_chunks_resent += o.request_chunks_resent;
        self.stale += o.stale;
    }
}

/// The client side; `socket` must have a read timeout (the retry period).
pub struct Client<'a> {
    pub socket: &'a UdpSocket,
    pub server: SocketAddr,
    /// Give up after this many polls for one request.
    pub max_polls: u64,
    pub next_id: u32,
}

impl Client<'_> {
    /// `Hello` until `Welcome`; returns the round trip of the answered one.
    pub fn hello(&mut self) -> io::Result<Duration> {
        let mut buf = [0u8; 2048];
        for _ in 0..self.max_polls {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            let shape = Shape { m: 0, k: 0, n: 0 };
            let start = Instant::now();
            self.socket.send_to(&Header { kind: Kind::Hello, index: 0, id, shape, count: 1 }.encode(&[]), self.server)?;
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

    /// `c = a * b^T` computed by the server (`a` is `m x k`, `b` is `n x k`).
    pub fn matmul(&mut self, a: &[i8], b: &[i8], shape: Shape) -> io::Result<(Vec<i32>, ClientStats)> {
        assert!(a.len() == shape.m * shape.k && b.len() == shape.n * shape.k);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut request = i8s_to_bytes(a);
        request.extend(i8s_to_bytes(b));
        let mut stats = ClientStats::default();
        for d in chunk_datagrams(Kind::Request, id, shape, &request, 0) {
            self.socket.send_to(&d, self.server)?;
        }
        let mut result = Assembly::new(shape.result_bytes());
        let mut buf = [0u8; 2048];
        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((len, from)) => {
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
                            let before = result.held;
                            if !result.put(h.index as usize, h.count as usize, data) || result.held == before {
                                stats.stale += 1;
                            }
                            if result.complete() {
                                return Ok((bytes_to_i32s(&result.bytes), stats));
                            }
                        }
                        Kind::Missing => {
                            let held = u32::from_le_bytes(data.get(..4).and_then(|d| d.try_into().ok()).unwrap_or([0; 4]));
                            for d in chunk_datagrams(Kind::Request, id, shape, &request, held) {
                                stats.request_chunks_resent += 1;
                                self.socket.send_to(&d, self.server)?;
                            }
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
                    let poll = Header { kind: Kind::Poll, index: 0, id, shape, count: 1 };
                    self.socket.send_to(&poll.encode(&result.held.to_le_bytes()), self.server)?;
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
            let shape = Shape { m: rng.dim(MAX_DIM), k: rng.dim(MAX_DIM), n: rng.dim(MAX_DIM) };
            let a = rng.i8s(shape.m * shape.k);
            let b = rng.i8s(shape.n * shape.k);
            assert_eq!(server_matmul(&a, &b, shape), reference(&a, &b, shape), "{shape:?}");
        }
    }

    #[test]
    fn server_matmul_extremes() {
        let shape = Shape { m: MAX_DIM, k: MAX_DIM, n: MAX_DIM };
        for (x, y) in [(-128i8, -128i8), (-128, 127), (127, 127)] {
            let a = vec![x; MAX_DIM * MAX_DIM];
            let b = vec![y; MAX_DIM * MAX_DIM];
            let c = server_matmul(&a, &b, shape);
            assert!(c.iter().all(|&v| v == i32::from(x) * i32::from(y) * MAX_DIM as i32));
            assert_eq!(c, reference(&a, &b, shape));
        }
    }

    #[test]
    fn header_round_trip_and_rejects() {
        let h = Header { kind: Kind::Result, index: 11, id: 0xdead_beef, shape: Shape { m: 64, k: 3, n: 17 }, count: 12 };
        let d = h.encode(b"xyz");
        assert_eq!(d.len(), HEADER + 3);
        assert_eq!(Header::decode(&d), Some((h, &b"xyz"[..])));
        assert_eq!(Header::decode(&d[..HEADER - 1]), None);
        let mut bad = d.clone();
        bad[0] = b'X';
        assert_eq!(Header::decode(&bad), None);
        let mut bad = d.clone();
        bad[2] = 99;
        assert_eq!(Header::decode(&bad), None);
        let mut bad = d;
        bad[15] = 1;
        assert_eq!(Header::decode(&bad), None);
    }

    #[test]
    fn chunk_sizes_fit_a_frame() {
        let largest = Shape { m: MAX_DIM, k: MAX_DIM, n: MAX_DIM };
        const { assert!(HEADER + CHUNK <= 1472) };
        assert!(chunks(largest.request_bytes()) <= 32 && chunks(largest.result_bytes()) <= 32);
        assert_eq!(chunks(0), 1);
        assert_eq!(chunks(CHUNK), 1);
        assert_eq!(chunks(CHUNK + 1), 2);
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

    /// Drive `Server::handle` directly, losing every request chunk once and
    /// every result chunk once: the poll/missing exchange must recover.
    #[test]
    fn server_recovers_from_lost_chunks() {
        let mut server = Server::new();
        let mut rng = SplitMix64(7);
        let shape = Shape { m: 64, k: 64, n: 64 };
        let (a, b) = (rng.i8s(64 * 64), rng.i8s(64 * 64));
        let mut request = i8s_to_bytes(&a);
        request.extend(i8s_to_bytes(&b));
        let sent = chunk_datagrams(Kind::Request, 5, shape, &request, 0);
        // The odd chunks get through; the even ones are lost.
        for d in sent.iter().skip(1).step_by(2) {
            assert!(server.handle(addr(), d).is_empty());
        }
        let poll = |held: u32| Header { kind: Kind::Poll, index: 0, id: 5, shape, count: 1 }.encode(&held.to_le_bytes());
        let answer = server.handle(addr(), &poll(0));
        let (h, data) = Header::decode(&answer[0]).unwrap();
        assert_eq!(h.kind, Kind::Missing);
        let held = u32::from_le_bytes(data.try_into().unwrap());
        assert_eq!(held, 0b101010);
        let resend = chunk_datagrams(Kind::Request, 5, shape, &request, held);
        assert_eq!(resend.len(), 3);
        let mut results = Vec::new();
        for d in &resend {
            results.extend(server.handle(addr(), d));
        }
        assert_eq!(results.len(), chunks(shape.result_bytes()));
        // Every result chunk is lost but the first; a poll brings the rest.
        let mut asm = Assembly::new(shape.result_bytes());
        let (h, data) = Header::decode(&results[0]).unwrap();
        assert!(asm.put(h.index as usize, h.count as usize, data));
        let again = server.handle(addr(), &poll(asm.held));
        assert_eq!(again.len(), results.len() - 1);
        for d in &again {
            let (h, data) = Header::decode(d).unwrap();
            assert!(asm.put(h.index as usize, h.count as usize, data));
        }
        assert!(asm.complete());
        assert_eq!(bytes_to_i32s(&asm.bytes), reference(&a, &b, shape));
        assert_eq!(server.stats.computed, 1);
        // A late duplicate of a request chunk does not recompute.
        assert!(server.handle(addr(), &sent[0]).is_empty());
        assert_eq!(server.stats.computed, 1);
        // A poll for an unknown id asks for everything.
        let unknown = Header { kind: Kind::Poll, index: 0, id: 99, shape, count: 1 }.encode(&0u32.to_le_bytes());
        let answer = server.handle(addr(), &unknown);
        let (h, data) = Header::decode(&answer[0]).unwrap();
        assert_eq!((h.kind, data), (Kind::Missing, &0u32.to_le_bytes()[..]));
    }

    #[test]
    fn server_refuses_bad_shapes_and_junk() {
        let mut server = Server::new();
        for shape in [Shape { m: 0, k: 1, n: 1 }, Shape { m: 65, k: 1, n: 1 }, Shape { m: 1, k: 1, n: 65 }] {
            let d = Header { kind: Kind::Request, index: 0, id: 1, shape, count: 1 }.encode(&[0]);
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
            let d = Header { kind: Kind::Request, index: 0, id, shape, count: 1 }.encode(&[3, 4]);
            assert_eq!(server.handle(addr(), &d).len(), 1);
        }
        assert_eq!(server.entries.len(), SERVER_MEMORY);
        assert!(!server.entries.contains_key(&(addr(), 0)));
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

    /// The server and the client over real UDP sockets on the loopback, with
    /// datagrams lost in both directions: every result must still be exact,
    /// and the client must have polled.
    #[test]
    fn loopback_with_losses_is_exact() {
        let server_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        server_socket.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let server_addr = server_socket.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            let (mut din, mut dout) = (Dropper::new(5), Dropper::new(7));
            let mut server = Server::new();
            serve(&server_socket, &mut din, &mut dout, &mut server, |_, _, _| stop2.load(Ordering::Relaxed)).unwrap();
            (server.stats, din.dropped, dout.dropped)
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        let mut client = Client { socket: &socket, server: server_addr, max_polls: 200, next_id: 1 };
        client.hello().unwrap();
        let mut rng = SplitMix64(42);
        let mut total = ClientStats::default();
        for i in 0..60 {
            let shape = if i == 0 {
                Shape { m: 64, k: 64, n: 64 }
            } else {
                Shape { m: rng.dim(MAX_DIM), k: rng.dim(MAX_DIM), n: rng.dim(MAX_DIM) }
            };
            let a = rng.i8s(shape.m * shape.k);
            let b = rng.i8s(shape.n * shape.k);
            let (c, stats) = client.matmul(&a, &b, shape).unwrap();
            assert_eq!(c, reference(&a, &b, shape), "request {i} {shape:?}");
            total.add(stats);
        }
        stop.store(true, Ordering::Relaxed);
        let (stats, dropped_in, dropped_out) = thread.join().unwrap();
        assert!(dropped_in > 0 && dropped_out > 0);
        assert!(total.polls > 0, "{total:?}");
        assert!(total.request_chunks_resent > 0, "{total:?}");
        assert!(stats.result_chunks_resent > 0, "{stats:?}");
        assert_eq!(stats.refused, 0);
    }
}
