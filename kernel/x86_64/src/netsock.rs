//! The one UDP socket: the first virtio network card, a fixed address (the one
//! QEMU's user network gives its guest), ARP replies and datagrams. Polled; no
//! interrupts, no routing, no TCP. Only CPU 0 runs processes, and every caller
//! is a system call with interrupts off.

use crate::sync::Global;
use crate::virtio;
use kcore::udp::{self, Peer};

pub const IP: [u8; 4] = [10, 0, 2, 15];
const FRAME: usize = 2048;

struct Socket {
    net: virtio::Net,
    port: u16,
    /// Who has sent to us, so that a reply has a MAC address.
    peers: [Option<Peer>; 4],
    next: usize,
}

static SOCKET: Global<Option<Socket>> = Global::new(None);

fn socket() -> &'static mut Option<Socket> {
    // SAFETY: see the module note: one CPU, interrupts off, no re-entry.
    unsafe { &mut *SOCKET.as_ptr() }
}

/// Open the card (once) and listen on `port`.
pub fn bind(port: u16) -> bool {
    if let Some(s) = socket() {
        s.port = port;
        return true;
    }
    let Some(Ok(net)) = virtio::find_map(virtio::NET_IDS, |a| Some(virtio::Net::open(a))) else {
        return false;
    };
    *socket() = Some(Socket { net, port, peers: [None; 4], next: 0 });
    true
}

/// Handle at most one received frame. A datagram for us is copied into `out`.
pub fn poll(out: &mut [u8; udp::MAX_PAYLOAD]) -> Option<(Peer, usize)> {
    let s = socket().as_mut()?;
    let mut frame = [0u8; FRAME];
    let len = s.net.try_receive(&mut frame).ok()??;
    if let Some(reply) = udp::arp_reply(&frame[..len], s.net.mac, IP) {
        let _ = s.net.send(&reply);
        return None;
    }
    let (peer, payload) = udp::parse(&frame[..len], IP, s.port)?;
    let n = payload.len().min(out.len());
    out[..n].copy_from_slice(&payload[..n]);
    if !s.peers.contains(&Some(peer)) {
        s.peers[s.next] = Some(peer);
        s.next = (s.next + 1) % s.peers.len();
    }
    Some((peer, n))
}

/// Send to an address that has sent to us.
pub fn send(ip: [u8; 4], port: u16, payload: &[u8]) -> bool {
    let Some(s) = socket().as_mut() else {
        return false;
    };
    let Some(mac) = s.peers.iter().flatten().find(|p| p.ip == ip).map(|p| p.mac) else {
        return false;
    };
    let mut frame = [0u8; 1514];
    let Some(n) = udp::build(&mut frame, s.net.mac, IP, s.port, Peer { mac, ip, port }, payload) else {
        return false;
    };
    s.net.send(&frame[..n]).is_ok()
}
