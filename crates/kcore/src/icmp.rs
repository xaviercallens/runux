//! ARP address resolution and ICMPv4 echo ("ping") over Ethernet, as pure
//! functions on frames, plus a small neighbour cache.
//!
//! Written from the specifications only: RFC 826 (ARP), RFC 792 (ICMP echo,
//! type 8 request and type 0 reply), RFC 1122 section 3.2.2.6 (a reply keeps
//! the identifier, sequence number and data of the request) and RFC 1071 (the
//! Internet checksum, `crate::udp::checksum`). Like `crate::udp`: no IPv4
//! options and no fragments; such frames are refused rather than half-read.

use crate::udp::checksum;

/// Ethernet header, IPv4 header without options, ICMP echo header.
const ETH: usize = 14;
const IP: usize = 20;
const ICMP: usize = 8;
/// Bytes before the echo data.
pub const ECHO_HEADERS: usize = ETH + IP + ICMP;
/// Largest echo data in one 1514-byte Ethernet frame.
pub const MAX_ECHO_DATA: usize = 1514 - ECHO_HEADERS;
/// An ARP frame for Ethernet and IPv4, without padding.
pub const ARP_FRAME: usize = 42;

const ECHO_REPLY: u8 = 0;
const ECHO_REQUEST: u8 = 8;
const PROTO_ICMP: u8 = 1;
const TTL: u8 = 64;

/// Ethernet/IPv4 ARP fixed fields (RFC 826): hardware type 1, protocol
/// 0x0800, address lengths 6 and 4.
const ARP_FIXED: [u8; 6] = [0, 1, 0x08, 0x00, 6, 4];

/// A MAC that can name one station: not all zero, not group (multicast or
/// broadcast, the low bit of the first byte).
pub fn unicast(mac: [u8; 6]) -> bool {
    mac != [0; 6] && mac[0] & 1 == 0
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn mac_at(b: &[u8], at: usize) -> [u8; 6] {
    [b[at], b[at + 1], b[at + 2], b[at + 3], b[at + 4], b[at + 5]]
}

fn ip_at(b: &[u8], at: usize) -> [u8; 4] {
    [b[at], b[at + 1], b[at + 2], b[at + 3]]
}

// ---------------------------------------------------------------- ARP

/// A broadcast ARP request from (`mac`, `ip`) asking who has `target`.
pub fn arp_request(mac: [u8; 6], ip: [u8; 4], target: [u8; 4]) -> [u8; ARP_FRAME] {
    let mut f = [0u8; ARP_FRAME];
    f[..6].fill(0xFF);
    f[6..12].copy_from_slice(&mac);
    f[12..14].copy_from_slice(&[0x08, 0x06]);
    f[14..20].copy_from_slice(&ARP_FIXED);
    f[20..22].copy_from_slice(&[0, 1]);
    f[22..28].copy_from_slice(&mac);
    f[28..32].copy_from_slice(&ip);
    // Target hardware address left zero: it is what is asked for.
    f[38..42].copy_from_slice(&target);
    f
}

/// The sender (IP, MAC) of an Ethernet/IPv4 ARP packet with `opcode`, if it
/// is well formed and its sender MAC is a unicast address that agrees with
/// the Ethernet source.
fn arp_sender(frame: &[u8], opcode: u16) -> Option<([u8; 4], [u8; 6])> {
    if frame.len() < ARP_FRAME || be16(frame, 12) != 0x0806 || frame[14..20] != ARP_FIXED || be16(frame, 20) != opcode {
        return None;
    }
    let mac = mac_at(frame, 22);
    if !unicast(mac) || mac != mac_at(frame, 6) || ip_at(frame, 28) == [0; 4] {
        return None;
    }
    Some((ip_at(frame, 28), mac))
}

/// If `frame` is an ARP reply addressed to (`mac`, `ip`), the sender's
/// (IP, MAC): the answer to an `arp_request` from us.
pub fn parse_arp_reply(frame: &[u8], mac: [u8; 6], ip: [u8; 4]) -> Option<([u8; 4], [u8; 6])> {
    let sender = arp_sender(frame, 2)?;
    if mac_at(frame, 0) != mac || mac_at(frame, 32) != mac || ip_at(frame, 38) != ip {
        return None;
    }
    Some(sender)
}

/// If `frame` is an ARP request for `ip`, the asker's (IP, MAC), which RFC 826
/// says to record before answering.
pub fn parse_arp_request(frame: &[u8], ip: [u8; 4]) -> Option<([u8; 4], [u8; 6])> {
    let sender = arp_sender(frame, 1)?;
    if ip_at(frame, 38) != ip {
        return None;
    }
    Some(sender)
}

// ---------------------------------------------------------------- IPv4

/// The IPv4 header of `frame` if it is a whole, unfragmented, option-less
/// datagram of `protocol` for `ip` with a good header checksum, and the
/// datagram's end in `frame`.
fn ipv4(frame: &[u8], ip: [u8; 4], protocol: u8) -> Option<usize> {
    if frame.len() < ETH + IP || be16(frame, 12) != 0x0800 {
        return None;
    }
    let h = &frame[ETH..ETH + IP];
    // Version 4 with IHL 5: any option (IHL > 5) is refused.
    if h[0] != 0x45 || h[9] != protocol || ip_at(h, 16) != ip || checksum(h) != 0 {
        return None;
    }
    // More-fragments flag or a non-zero offset: a fragment, refused.
    if h[6] & 0x3F != 0 || h[7] != 0 {
        return None;
    }
    let end = ETH + be16(h, 2) as usize;
    // Truncated (shorter than its total length) or a length below the header.
    if end < ETH + IP || end > frame.len() {
        return None;
    }
    Some(end)
}

/// The sender (IP, MAC) of any valid IPv4 datagram for `ip`: a neighbour
/// learnt from received traffic. Only unicast source MACs are returned.
pub fn ipv4_sender(frame: &[u8], ip: [u8; 4]) -> Option<([u8; 4], [u8; 6])> {
    let protocol = *frame.get(ETH + 9)?;
    ipv4(frame, ip, protocol)?;
    let mac = mac_at(frame, 6);
    let from = ip_at(frame, ETH + 12);
    (unicast(mac) && from != [0; 4]).then_some((from, mac))
}

// ---------------------------------------------------------------- ICMP echo

/// A checked echo message: who sent it and what it carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Echo<'a> {
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub id: u16,
    pub seq: u16,
    pub data: &'a [u8],
}

/// If `frame` is an ICMP echo message of type `kind` (code 0) for `ip`, with
/// good IPv4 and ICMP checksums, its contents.
fn echo(frame: &[u8], ip: [u8; 4], kind: u8) -> Option<Echo<'_>> {
    let end = ipv4(frame, ip, PROTO_ICMP)?;
    let msg = &frame[ETH + IP..end];
    if msg.len() < ICMP || msg[0] != kind || msg[1] != 0 || checksum(msg) != 0 {
        return None;
    }
    Some(Echo {
        mac: mac_at(frame, 6),
        ip: ip_at(frame, ETH + 12),
        id: be16(msg, 4),
        seq: be16(msg, 6),
        data: &msg[ICMP..],
    })
}

/// If `frame` is an echo reply for `ip`, its contents.
pub fn parse_echo_reply(frame: &[u8], ip: [u8; 4]) -> Option<Echo<'_>> {
    echo(frame, ip, ECHO_REPLY)
}

/// The data of `frame` if it is the echo reply from `from` that answers our
/// request (`id`, `seq`).
pub fn match_echo_reply(frame: &[u8], ip: [u8; 4], from: [u8; 4], id: u16, seq: u16) -> Option<&[u8]> {
    let e = parse_echo_reply(frame, ip)?;
    (e.ip == from && e.id == id && e.seq == seq).then_some(e.data)
}

/// If `frame` is an echo request for `ip`, its contents.
pub fn parse_echo_request(frame: &[u8], ip: [u8; 4]) -> Option<Echo<'_>> {
    echo(frame, ip, ECHO_REQUEST)
}

/// Addresses of one frame: (source MAC, source IP) -> (destination MAC, IP).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Route {
    pub src_mac: [u8; 6],
    pub src_ip: [u8; 4],
    pub dst_mac: [u8; 6],
    pub dst_ip: [u8; 4],
}

/// Write an echo message of type `kind` into `out`; returns the frame length,
/// or None if `data` does not fit.
fn write_echo(out: &mut [u8; 1514], route: Route, kind: u8, id: u16, seq: u16, data: &[u8]) -> Option<usize> {
    if data.len() > MAX_ECHO_DATA {
        return None;
    }
    let len = ECHO_HEADERS + data.len();
    out[..ECHO_HEADERS].fill(0);
    out[..6].copy_from_slice(&route.dst_mac);
    out[6..12].copy_from_slice(&route.src_mac);
    out[12..14].copy_from_slice(&[0x08, 0x00]);
    let h = &mut out[ETH..ETH + IP];
    h[0] = 0x45;
    h[2..4].copy_from_slice(&((len - ETH) as u16).to_be_bytes());
    // Identification: the sequence number, so that datagrams differ.
    h[4..6].copy_from_slice(&seq.to_be_bytes());
    h[8] = TTL;
    h[9] = PROTO_ICMP;
    h[12..16].copy_from_slice(&route.src_ip);
    h[16..20].copy_from_slice(&route.dst_ip);
    let sum = checksum(h);
    h[10..12].copy_from_slice(&sum.to_be_bytes());
    let m = &mut out[ETH + IP..len];
    m[0] = kind;
    m[4..6].copy_from_slice(&id.to_be_bytes());
    m[6..8].copy_from_slice(&seq.to_be_bytes());
    m[ICMP..].copy_from_slice(data);
    let sum = checksum(m);
    m[2..4].copy_from_slice(&sum.to_be_bytes());
    Some(len)
}

/// Write an echo request (`id`, `seq`, `data`) into `out`; returns the frame
/// length, or None if `data` is longer than `MAX_ECHO_DATA`.
pub fn echo_request(out: &mut [u8; 1514], route: Route, id: u16, seq: u16, data: &[u8]) -> Option<usize> {
    write_echo(out, route, ECHO_REQUEST, id, seq, data)
}

/// If `frame` is an echo request for `ip`, write the reply into `out` and
/// return its length: MACs and IPs swapped, type 0, checksums recomputed,
/// identifier, sequence number and data unchanged (RFC 792, RFC 1122
/// 3.2.2.6). A request from a group MAC is not answered.
pub fn echo_reply(frame: &[u8], mac: [u8; 6], ip: [u8; 4], out: &mut [u8; 1514]) -> Option<usize> {
    let e = parse_echo_request(frame, ip)?;
    if !unicast(e.mac) {
        return None;
    }
    let route = Route { src_mac: mac, src_ip: ip, dst_mac: e.mac, dst_ip: e.ip };
    write_echo(out, route, ECHO_REPLY, e.id, e.seq, e.data)
}

// ---------------------------------------------------------------- neighbours

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Neighbour {
    pub ip: [u8; 4],
    pub mac: [u8; 6],
    /// When the entry was last confirmed, in the caller's clock.
    pub age: u64,
}

/// A fixed-size IP-to-MAC table. When full, a new address replaces the entry
/// confirmed longest ago.
pub struct Neighbours<const N: usize> {
    slots: [Option<Neighbour>; N],
}

impl<const N: usize> Default for Neighbours<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Neighbours<N> {
    pub const fn new() -> Self {
        Self { slots: [None; N] }
    }

    /// Record that `ip` is at `mac` at time `now`. Returns the entry it
    /// pushed out, if the table was full. Refuses (returns None, records
    /// nothing) the zero IP and non-unicast MACs.
    pub fn insert(&mut self, ip: [u8; 4], mac: [u8; 6], now: u64) -> Option<Neighbour> {
        if ip == [0; 4] || !unicast(mac) || N == 0 {
            return None;
        }
        let new = Neighbour { ip, mac, age: now };
        if let Some(slot) = self.slots.iter_mut().find(|s| s.is_some_and(|n| n.ip == ip)) {
            *slot = Some(new);
            return None;
        }
        if let Some(slot) = self.slots.iter_mut().find(|s| s.is_none()) {
            *slot = Some(new);
            return None;
        }
        let old = self.evict_oldest();
        let slot = self.slots.iter_mut().find(|s| s.is_none())?;
        *slot = Some(new);
        old
    }

    /// The MAC recorded for `ip`.
    pub fn lookup(&self, ip: [u8; 4]) -> Option<[u8; 6]> {
        self.slots.iter().flatten().find(|n| n.ip == ip).map(|n| n.mac)
    }

    /// Remove and return the entry confirmed longest ago.
    pub fn evict_oldest(&mut self) -> Option<Neighbour> {
        let slot = self.slots.iter_mut().filter(|s| s.is_some()).min_by_key(|s| s.map_or(0, |n| n.age))?;
        slot.take()
    }

    /// Forget `ip`; returns whether it was known.
    pub fn remove(&mut self, ip: [u8; 4]) -> bool {
        match self.slots.iter_mut().find(|s| s.is_some_and(|n| n.ip == ip)) {
            Some(slot) => {
                *slot = None;
                true
            }
            None => false,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME_MAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
    const ME: [u8; 4] = [10, 0, 2, 15];
    const GW_MAC: [u8; 6] = [0x52, 0x55, 10, 0, 2, 2];
    const GW: [u8; 4] = [10, 0, 2, 2];
    const OUT: Route = Route { src_mac: ME_MAC, src_ip: ME, dst_mac: GW_MAC, dst_ip: GW };
    const BACK: Route = Route { src_mac: GW_MAC, src_ip: GW, dst_mac: ME_MAC, dst_ip: ME };

    fn pattern(n: usize) -> [u8; 56] {
        core::array::from_fn(|i| (i * 3 + n) as u8)
    }

    /// The reply the gateway would send to our request, built by hand.
    fn gateway_arp_reply() -> [u8; 60] {
        let mut f = [0u8; 60];
        f[..6].copy_from_slice(&ME_MAC);
        f[6..12].copy_from_slice(&GW_MAC);
        f[12..22].copy_from_slice(&[0x08, 0x06, 0, 1, 0x08, 0, 6, 4, 0, 2]);
        f[22..28].copy_from_slice(&GW_MAC);
        f[28..32].copy_from_slice(&GW);
        f[32..38].copy_from_slice(&ME_MAC);
        f[38..42].copy_from_slice(&ME);
        f
    }

    /// Recompute the IPv4 header checksum after editing the header.
    fn reseal_ip(f: &mut [u8]) {
        f[24..26].fill(0);
        let sum = checksum(&f[14..34]);
        f[24..26].copy_from_slice(&sum.to_be_bytes());
    }

    #[test]
    fn arp_request_layout_follows_rfc_826() {
        let r = arp_request(ME_MAC, ME, GW);
        assert_eq!(&r[..6], &[0xFF; 6]);
        assert_eq!(&r[6..12], &ME_MAC);
        assert_eq!(&r[12..22], &[0x08, 0x06, 0, 1, 0x08, 0, 6, 4, 0, 1]);
        assert_eq!((&r[22..28], &r[28..32]), (&ME_MAC[..], &ME[..]));
        assert_eq!((&r[32..38], &r[38..42]), (&[0u8; 6][..], &GW[..]));
        // Same bytes as the request the virtio test already uses.
        assert_eq!(r[..], crate::virtio::arp_request(ME_MAC, ME, GW)[..ARP_FRAME]);
        // Our own request is not a reply to us, and asks for GW, not us.
        assert_eq!(parse_arp_reply(&r, ME_MAC, ME), None);
        assert_eq!(parse_arp_request(&r, GW), Some((ME, ME_MAC)));
        assert_eq!(parse_arp_request(&r, ME), None);
    }

    #[test]
    fn arp_reply_to_us_gives_the_sender() {
        let f = gateway_arp_reply();
        assert_eq!(parse_arp_reply(&f, ME_MAC, ME), Some((GW, GW_MAC)));
        assert_eq!(parse_arp_reply(&f[..42], ME_MAC, ME), Some((GW, GW_MAC)));
        assert_eq!(parse_arp_reply(&f[..41], ME_MAC, ME), None, "truncated");
        assert_eq!(parse_arp_reply(&f, ME_MAC, [10, 0, 2, 16]), None, "other IP");
        assert_eq!(parse_arp_reply(&f, [2; 6], ME), None, "other MAC");
        // A reply is not a request.
        assert_eq!(parse_arp_request(&f, ME), None);
        let edits: [(usize, u8); 7] = [
            (12, 0x09), // not ARP
            (15, 6),    // hardware type
            (16, 0x86), // protocol
            (18, 8),    // address length
            (21, 1),    // opcode: request
            (22, 0x53), // sender MAC is a group address, and differs from source
            (32, 0),    // target hardware address
        ];
        for (at, v) in edits {
            let mut g = f;
            g[at] = v;
            assert_eq!(parse_arp_reply(&g, ME_MAC, ME), None, "byte {at}");
        }
        // Ethernet source differs from the ARP sender.
        let mut g = f;
        g[11] ^= 2;
        assert_eq!(parse_arp_reply(&g, ME_MAC, ME), None);
        // Zero sender IP (an ARP probe).
        let mut g = f;
        g[28..32].fill(0);
        assert_eq!(parse_arp_reply(&g, ME_MAC, ME), None);
        // Ethernet destination is not us.
        let mut g = f;
        g[..6].fill(0xFF);
        assert_eq!(parse_arp_reply(&g, ME_MAC, ME), None);
    }

    #[test]
    fn echo_request_round_trips() {
        let mut f = [0u8; 1514];
        let data = pattern(1);
        let n = echo_request(&mut f, OUT, 0x5258, 7, &data).unwrap();
        assert_eq!(n, ECHO_HEADERS + 56);
        // RFC 1071: a header or message containing its checksum sums to zero.
        assert_eq!(checksum(&f[14..34]), 0);
        assert_eq!(checksum(&f[34..n]), 0);
        assert_eq!((f[34], f[35]), (8, 0));
        let e = parse_echo_request(&f[..n], GW).unwrap();
        assert_eq!(e, Echo { mac: ME_MAC, ip: ME, id: 0x5258, seq: 7, data: &data });
        assert_eq!(parse_echo_request(&f[..n], ME), None, "not for us");
        assert_eq!(parse_echo_reply(&f[..n], GW), None, "a request is not a reply");
        // Ethernet padding after the datagram is ignored.
        assert!(parse_echo_request(&f[..n + 10], GW).is_some());
        // Empty data and the largest data both fit; one byte more does not.
        assert_eq!(echo_request(&mut f, OUT, 1, 1, &[]), Some(ECHO_HEADERS));
        assert!(parse_echo_request(&f[..ECHO_HEADERS], GW).unwrap().data.is_empty());
        let big = [0xA5u8; MAX_ECHO_DATA + 1];
        assert_eq!(echo_request(&mut f, OUT, 1, 1, &big[..MAX_ECHO_DATA]), Some(1514));
        assert_eq!(parse_echo_request(&f, GW).unwrap().data, &big[..MAX_ECHO_DATA]);
        assert_eq!(echo_request(&mut f, OUT, 1, 1, &big), None);
    }

    #[test]
    fn reply_swaps_addresses_and_keeps_id_seq_and_data() {
        let mut req = [0u8; 1514];
        // Odd data length: the checksum pads the last byte.
        let data = b"RunuX echo, odd length!";
        let n = echo_request(&mut req, BACK, 0xBEEF, 0xFFFF, data).unwrap();
        let mut rep = [0u8; 1514];
        let m = echo_reply(&req[..n], ME_MAC, ME, &mut rep).unwrap();
        assert_eq!(m, n);
        assert_eq!((&rep[..6], &rep[6..12]), (&GW_MAC[..], &ME_MAC[..]));
        assert_eq!((&rep[26..30], &rep[30..34]), (&ME[..], &GW[..]));
        assert_eq!((rep[34], rep[35]), (0, 0));
        assert_eq!(&rep[38..m], &req[38..n], "id, seq and data unchanged");
        assert_eq!(checksum(&rep[14..34]), 0);
        assert_eq!(checksum(&rep[34..m]), 0);
        let e = parse_echo_reply(&rep[..m], GW).unwrap();
        assert_eq!((e.mac, e.ip, e.id, e.seq, e.data), (ME_MAC, ME, 0xBEEF, 0xFFFF, &data[..]));
        assert_eq!(match_echo_reply(&rep[..m], GW, ME, 0xBEEF, 0xFFFF), Some(&data[..]));
        // Not answered: a reply, a request for someone else, a group source.
        assert_eq!(echo_reply(&rep[..m], GW_MAC, GW, &mut [0; 1514]), None);
        assert_eq!(echo_reply(&req[..n], ME_MAC, [10, 0, 2, 16], &mut [0; 1514]), None);
        req[6] |= 1;
        assert_eq!(echo_reply(&req[..n], ME_MAC, ME, &mut [0; 1514]), None);
    }

    /// A reply from the gateway to our request (id 0x5258, seq 3).
    fn good_reply() -> ([u8; 1514], usize) {
        let mut f = [0u8; 1514];
        let n = write_echo(&mut f, BACK, ECHO_REPLY, 0x5258, 3, &pattern(3)).unwrap();
        (f, n)
    }

    fn accepted(f: &[u8]) -> bool {
        match_echo_reply(f, ME, GW, 0x5258, 3) == Some(&pattern(3)[..])
    }

    #[test]
    fn reply_with_wrong_id_seq_or_sender_is_not_ours() {
        let (f, n) = good_reply();
        assert!(accepted(&f[..n]));
        assert_eq!(match_echo_reply(&f[..n], ME, GW, 0x5259, 3), None, "wrong id");
        assert_eq!(match_echo_reply(&f[..n], ME, GW, 0x5258, 4), None, "wrong seq");
        assert_eq!(match_echo_reply(&f[..n], ME, [10, 0, 2, 3], 0x5258, 3), None, "wrong sender");
        assert_eq!(match_echo_reply(&f[..n], [10, 0, 2, 16], GW, 0x5258, 3), None, "not for us");
    }

    #[test]
    fn bad_checksums_are_refused() {
        let (f, n) = good_reply();
        // Every single-bit flip of the IP header or ICMP message is refused
        // (by a checksum or by a field check).
        for at in 14..n {
            for bit in 0..8 {
                let mut g = f;
                g[at] ^= 1 << bit;
                assert!(!accepted(&g[..n]), "byte {at} bit {bit}");
            }
        }
        // The ICMP checksum alone.
        let mut g = f;
        g[36] ^= 0x80;
        assert_eq!(parse_echo_reply(&g[..n], ME), None);
        // The IPv4 header checksum alone.
        let mut g = f;
        g[25] ^= 1;
        assert_eq!(parse_echo_reply(&g[..n], ME), None);
    }

    #[test]
    fn truncated_frames_are_refused() {
        let (f, n) = good_reply();
        for cut in 0..n {
            assert!(!accepted(&f[..cut]), "cut at {cut}");
            assert_eq!(parse_echo_reply(&f[..cut], ME), None, "cut at {cut}");
            assert_eq!(ipv4_sender(&f[..cut], ME), None, "cut at {cut}");
        }
        // A total length below the IPv4 header, or one with no room for the
        // ICMP header, with a correct header checksum.
        for total in [0u16, 19, 20, 27] {
            let mut g = f;
            g[16..18].copy_from_slice(&total.to_be_bytes());
            reseal_ip(&mut g);
            assert_eq!(parse_echo_reply(&g[..n], ME), None, "total {total}");
        }
    }

    #[test]
    fn fragments_are_refused() {
        let (f, n) = good_reply();
        // More-fragments, offset in the high bits, offset in the low byte.
        for (b6, b7) in [(0x20, 0), (0x01, 0), (0, 1), (0x1F, 0xFF)] {
            let mut g = f;
            g[20] = b6;
            g[21] = b7;
            reseal_ip(&mut g);
            assert_eq!(checksum(&g[14..34]), 0);
            assert_eq!(parse_echo_reply(&g[..n], ME), None, "{b6:#x} {b7:#x}");
            assert_eq!(ipv4_sender(&g[..n], ME), None);
        }
        // Don't-fragment alone is a whole datagram.
        let mut g = f;
        g[20] = 0x40;
        reseal_ip(&mut g);
        assert!(accepted(&g[..n]));
    }

    #[test]
    fn ip_options_are_refused() {
        let (f, n) = good_reply();
        // IHL 6: a 24-byte header with one 4-byte option (four NOPs).
        let mut g = [0u8; 1514];
        g[..34].copy_from_slice(&f[..34]);
        g[14] = 0x46;
        g[34..38].fill(1);
        g[38..n + 4].copy_from_slice(&f[34..n]);
        g[16..18].copy_from_slice(&((n + 4 - 14) as u16).to_be_bytes());
        g[24..26].fill(0);
        let sum = checksum(&g[14..38]);
        g[24..26].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(checksum(&g[14..38]), 0, "a well-formed header with options");
        assert_eq!(parse_echo_reply(&g[..n + 4], ME), None);
        assert_eq!(ipv4_sender(&g[..n + 4], ME), None);
        // Not IPv4 (version 6), and not ICMP.
        for (at, v) in [(14usize, 0x65u8), (23, 17)] {
            let mut g = f;
            g[at] = v;
            reseal_ip(&mut g);
            assert_eq!(parse_echo_reply(&g[..n], ME), None, "byte {at}");
        }
        // A wrong EtherType.
        let mut g = f;
        g[12] = 0x86;
        assert_eq!(parse_echo_reply(&g[..n], ME), None);
    }

    #[test]
    fn wrong_type_or_code_is_refused() {
        let (f, n) = good_reply();
        for (at, v) in [(34usize, 3u8), (34, 8), (35, 1)] {
            let mut g = f;
            g[at] = v;
            // Keep the ICMP checksum right, so only the field is wrong.
            g[36..38].fill(0);
            let sum = checksum(&g[34..n]);
            g[36..38].copy_from_slice(&sum.to_be_bytes());
            assert_eq!(parse_echo_reply(&g[..n], ME), None, "byte {at} = {v}");
        }
    }

    #[test]
    fn senders_are_learnt_from_valid_ipv4_only() {
        let (f, n) = good_reply();
        assert_eq!(ipv4_sender(&f[..n], ME), Some((GW, GW_MAC)));
        assert_eq!(ipv4_sender(&f[..n], GW), None, "not for us");
        // A UDP datagram counts too.
        let mut u = [0u8; 1514];
        let peer = crate::udp::Peer { mac: ME_MAC, ip: ME, port: 7777 };
        let m = crate::udp::build(&mut u, GW_MAC, GW, 53, peer, b"x").unwrap();
        assert_eq!(ipv4_sender(&u[..m], ME), Some((GW, GW_MAC)));
        // Group source MAC, zero source IP, and an ARP frame: nothing learnt.
        let mut g = f;
        g[6] = 0x01;
        assert_eq!(ipv4_sender(&g[..n], ME), None);
        let mut g = f;
        g[26..30].fill(0);
        reseal_ip(&mut g);
        assert_eq!(ipv4_sender(&g[..n], ME), None);
        assert_eq!(ipv4_sender(&gateway_arp_reply(), ME), None);
        assert_eq!(ipv4_sender(&f[..20], ME), None);
    }

    #[test]
    fn unicast_excludes_zero_and_group_macs() {
        assert!(unicast(GW_MAC));
        assert!(!unicast([0; 6]));
        assert!(!unicast([0xFF; 6]));
        assert!(!unicast([0x01, 0, 0x5E, 0, 0, 1]));
    }

    #[test]
    fn neighbour_cache_inserts_updates_and_evicts_the_oldest() {
        let mut t: Neighbours<3> = Neighbours::default();
        assert!(t.is_empty());
        assert_eq!(t.evict_oldest(), None);
        let ip = |n: u8| [10, 0, 2, n];
        let mac = |n: u8| [2, 0, 0, 0, 0, n];
        assert_eq!(t.insert(ip(1), mac(1), 10), None);
        assert_eq!(t.insert(ip(2), mac(2), 5), None);
        assert_eq!(t.insert(ip(3), mac(3), 20), None);
        assert_eq!(t.len(), 3);
        assert_eq!(t.lookup(ip(2)), Some(mac(2)));
        assert_eq!(t.lookup(ip(4)), None);
        // Refreshing ip(2) makes ip(1) the oldest; the MAC is replaced.
        assert_eq!(t.insert(ip(2), mac(9), 30), None);
        assert_eq!(t.lookup(ip(2)), Some(mac(9)));
        assert_eq!(t.len(), 3);
        // Full: a new address pushes out the oldest.
        assert_eq!(t.insert(ip(4), mac(4), 40), Some(Neighbour { ip: ip(1), mac: mac(1), age: 10 }));
        assert_eq!(t.lookup(ip(1)), None);
        assert_eq!(t.lookup(ip(4)), Some(mac(4)));
        assert_eq!(t.evict_oldest(), Some(Neighbour { ip: ip(3), mac: mac(3), age: 20 }));
        assert_eq!(t.len(), 2);
        // Invalid entries are refused.
        assert_eq!(t.insert([0; 4], mac(5), 50), None);
        assert_eq!(t.insert(ip(5), [0xFF; 6], 50), None);
        assert_eq!(t.insert(ip(5), [0; 6], 50), None);
        assert_eq!(t.len(), 2);
        assert!(t.remove(ip(4)));
        assert!(!t.remove(ip(4)));
        assert_eq!(t.len(), 1);
        let mut none: Neighbours<0> = Neighbours::new();
        assert_eq!(none.insert(ip(1), mac(1), 0), None);
        assert_eq!(none.lookup(ip(1)), None);
    }
}
