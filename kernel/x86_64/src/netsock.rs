//! The one UDP socket: the first virtio network card, a fixed address (the one
//! QEMU's user network gives its guest), ARP (answers, requests and a
//! neighbour cache), ICMP echo (answers and `ping`) and datagrams. Polled; no
//! interrupts, no routing, no TCP. Only CPU 0 runs processes, and every caller
//! is a system call with interrupts off, or a boot test.

use crate::cpu;
use crate::sync::Global;
use crate::virtio;
use kcore::icmp::{self, Neighbours, Route};
use kcore::udp::{self, Peer};

pub const IP: [u8; 4] = [10, 0, 2, 15];
const FRAME: usize = 2048;
/// How long `send` waits for an ARP reply, in TSC cycles (about 0.5 s at 2 GHz).
const RESOLVE_TSC: u64 = 1_000_000_000;
/// Identifier of our echo requests ("RX").
pub const ECHO_ID: u16 = 0x5258;
/// Data carried by `ping`: the classic 56 bytes.
pub const PING_DATA: usize = 56;

struct Socket {
    net: virtio::Net,
    port: u16,
    neighbours: Neighbours<8>,
    /// One datagram that arrived while waiting for ARP or an echo reply,
    /// returned by the next `poll`.
    held: Option<(Peer, usize)>,
    held_data: [u8; udp::MAX_PAYLOAD],
    /// Frame buffers, here rather than on the 16 KiB kernel stack of the
    /// system call that uses them.
    rx: [u8; FRAME],
    tx: [u8; 1514],
}

static SOCKET: Global<Option<Socket>> = Global::new(None);

fn socket() -> &'static mut Option<Socket> {
    // SAFETY: see the module note: one CPU, interrupts off, no re-entry.
    unsafe { &mut *SOCKET.as_ptr() }
}

/// The open socket, opening the card on first use.
fn open() -> Option<&'static mut Socket> {
    if socket().is_none() {
        let Some(Ok(net)) = virtio::find_map(virtio::NET_IDS, |a| Some(virtio::Net::open(a))) else {
            return None;
        };
        *socket() = Some(Socket {
            net,
            port: 0,
            neighbours: Neighbours::new(),
            held: None,
            held_data: [0; udp::MAX_PAYLOAD],
            rx: [0; FRAME],
            tx: [0; 1514],
        });
    }
    socket().as_mut()
}

/// Open the card (once) and listen on `port`.
pub fn bind(port: u16) -> bool {
    match open() {
        Some(s) => {
            s.port = port;
            true
        }
        None => false,
    }
}

/// Close the card and forget every neighbour and held datagram; the next use
/// opens it again. Seen in a `netsrv` boot under QEMU user networking: a
/// card left open but not polled for several seconds while datagrams came in
/// delivered three frames when polling resumed, then nothing more (cause not
/// found), so a test that opens the card closes it when done.
pub fn close() {
    if let Some(s) = socket().take() {
        s.net.close();
    }
}

/// The card's MAC address, opening it if needed.
pub fn mac() -> Option<[u8; 6]> {
    open().map(|s| s.net.mac)
}

/// The MAC recorded for `ip`, if any.
pub fn neighbour(ip: [u8; 4]) -> Option<[u8; 6]> {
    socket().as_ref()?.neighbours.lookup(ip)
}

/// Forget `ip`, so that the next use resolves it again.
pub fn forget(ip: [u8; 4]) -> bool {
    socket().as_mut().is_some_and(|s| s.neighbours.remove(ip))
}

/// Receive one frame into `s.rx` if one is waiting; returns its length.
fn receive(s: &mut Socket) -> Option<usize> {
    s.net.try_receive(&mut s.rx).ok()?
}

/// Handle the frame of `len` bytes in `s.rx`: answer ARP requests and echo
/// requests for us, learn neighbours, and return a datagram for our port as
/// its sender and the payload's range in `s.rx`.
fn handle(s: &mut Socket, len: usize) -> Option<(Peer, usize, usize)> {
    let Socket { net, port, neighbours, rx, tx, .. } = s;
    let frame = &rx[..len];
    let now = cpu::rdtsc();
    if let Some(reply) = udp::arp_reply(frame, net.mac, IP) {
        if let Some((ip, mac)) = icmp::parse_arp_request(frame, IP) {
            neighbours.insert(ip, mac, now);
        }
        let _ = net.send(&reply);
        return None;
    }
    if let Some((ip, mac)) = icmp::parse_arp_reply(frame, net.mac, IP) {
        neighbours.insert(ip, mac, now);
        return None;
    }
    if let Some((ip, mac)) = icmp::ipv4_sender(frame, IP) {
        neighbours.insert(ip, mac, now);
    }
    if let Some(n) = icmp::echo_reply(frame, net.mac, IP, tx) {
        let _ = net.send(&tx[..n]);
        return None;
    }
    let (peer, payload) = udp::parse(frame, IP, *port)?;
    let at = payload.as_ptr() as usize - frame.as_ptr() as usize;
    Some((peer, at, payload.len()))
}

/// Handle a frame while waiting for something else: a datagram is kept for
/// the next `poll` if there is room (one), else dropped as any lost datagram.
fn handle_aside(s: &mut Socket, len: usize) {
    let Some((peer, at, n)) = handle(s, len) else {
        return;
    };
    if s.held.is_none() {
        let n = n.min(s.held_data.len());
        s.held_data[..n].copy_from_slice(&s.rx[at..at + n]);
        s.held = Some((peer, n));
    }
}

/// Handle at most one received frame. A datagram for us is copied into `out`.
pub fn poll(out: &mut [u8; udp::MAX_PAYLOAD]) -> Option<(Peer, usize)> {
    let s = socket().as_mut()?;
    if let Some((peer, n)) = s.held.take() {
        out[..n].copy_from_slice(&s.held_data[..n]);
        return Some((peer, n));
    }
    let len = receive(s)?;
    let (peer, at, n) = handle(s, len)?;
    let n = n.min(out.len());
    out[..n].copy_from_slice(&s.rx[at..at + n]);
    Some((peer, n))
}

/// Ask for `ip`'s MAC with an ARP request and wait up to `timeout_tsc` cycles
/// for the reply, handling other frames meanwhile. The MAC returned is the
/// one in the reply, which is also recorded.
pub fn resolve(ip: [u8; 4], timeout_tsc: u64) -> Option<[u8; 6]> {
    let s = open()?;
    let request = icmp::arp_request(s.net.mac, IP, ip);
    let start = cpu::rdtsc();
    // Ask up to four times, spread over the wait, in case a frame is lost.
    let mut asked = 0u64;
    loop {
        let waited = cpu::rdtsc().wrapping_sub(start);
        if waited > timeout_tsc {
            return None;
        }
        if asked < 4 && waited >= asked * (timeout_tsc / 4) {
            s.net.send(&request).ok()?;
            asked += 1;
        }
        let Some(len) = receive(s) else {
            continue;
        };
        if let Some((from, mac)) = icmp::parse_arp_reply(&s.rx[..len], s.net.mac, IP) {
            s.neighbours.insert(from, mac, cpu::rdtsc());
            if from == ip {
                return Some(mac);
            }
            continue;
        }
        handle_aside(s, len);
    }
}

/// The MAC to send to `ip`: from the cache, else from ARP.
fn mac_for(ip: [u8; 4], timeout_tsc: u64) -> Option<[u8; 6]> {
    match open()?.neighbours.lookup(ip) {
        Some(mac) => Some(mac),
        None => resolve(ip, timeout_tsc),
    }
}

/// Send a datagram to `ip`:`port`. The MAC comes from the neighbour cache,
/// or, for an address not seen yet, from an ARP request.
pub fn send(ip: [u8; 4], port: u16, payload: &[u8]) -> bool {
    let Some(mac) = mac_for(ip, RESOLVE_TSC) else {
        return false;
    };
    let Some(s) = socket().as_mut() else {
        return false;
    };
    let Some(n) = udp::build(&mut s.tx, s.net.mac, IP, s.port, Peer { mac, ip, port }, payload) else {
        return false;
    };
    s.net.send(&s.tx[..n]).is_ok()
}

/// The data `ping` sends with sequence number `seq`.
pub fn ping_data(seq: u16) -> [u8; PING_DATA] {
    core::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(seq as u8) ^ (seq >> 8) as u8)
}

/// Send one echo request (`ECHO_ID`, `seq`, `ping_data(seq)`) to `ip` and wait
/// up to `timeout_ticks` TSC cycles for the matching reply: from `ip`, same
/// identifier, sequence number and data, good checksums. Returns the round
/// trip in TSC cycles. Other frames are handled meanwhile.
pub fn ping(ip: [u8; 4], seq: u16, timeout_ticks: u64) -> Option<u64> {
    let dst_mac = mac_for(ip, timeout_ticks)?;
    let s = socket().as_mut()?;
    let data = ping_data(seq);
    let route = Route { src_mac: s.net.mac, src_ip: IP, dst_mac, dst_ip: ip };
    let n = icmp::echo_request(&mut s.tx, route, ECHO_ID, seq, &data)?;
    let start = cpu::rdtsc();
    s.net.send(&s.tx[..n]).ok()?;
    loop {
        let now = cpu::rdtsc();
        if now.wrapping_sub(start) > timeout_ticks {
            return None;
        }
        let Some(len) = receive(s) else {
            continue;
        };
        let frame = &s.rx[..len];
        if icmp::match_echo_reply(frame, IP, ip, ECHO_ID, seq) == Some(&data[..]) {
            let rtt = cpu::rdtsc().wrapping_sub(start);
            if let Some((from, mac)) = icmp::ipv4_sender(frame, IP) {
                s.neighbours.insert(from, mac, now);
            }
            return Some(rtt);
        }
        handle_aside(s, len);
    }
}
