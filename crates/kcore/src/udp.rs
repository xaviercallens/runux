//! Just enough Ethernet, ARP, IPv4 and UDP to serve datagrams: no options,
//! no fragments, no UDP checksum on send (allowed in IPv4).

/// Largest UDP payload in one Ethernet frame.
pub const MAX_PAYLOAD: usize = 1472;
const HEADERS: usize = 14 + 20 + 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Peer {
    pub mac: [u8; 6],
    pub ip: [u8; 4],
    pub port: u16,
}

/// Internet checksum (RFC 1071) of `bytes`, an odd last byte padded with 0.
///
/// Written with an index loop rather than `chunks(2)` so that Charon/Aeneas
/// translate it without opaque library iterators; see
/// `specs/aeneas/` for the generated Lean code and the proof about it.
pub fn checksum(bytes: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut i = 0;
    while i + 1 < bytes.len() {
        sum += (bytes[i] as u32) << 8 | bytes[i + 1] as u32;
        i += 2;
    }
    if i < bytes.len() {
        sum += (bytes[i] as u32) << 8;
    }
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// If `frame` is an ARP request for `ip`, the reply to send.
pub fn arp_reply(frame: &[u8], mac: [u8; 6], ip: [u8; 4]) -> Option<[u8; 42]> {
    let f = frame.get(..42)?;
    // Ethernet/IPv4 request (opcode 1) whose target is us.
    if f[12..14] != [0x08, 0x06] || f[14..22] != [0, 1, 8, 0, 6, 4, 0, 1] || f[38..42] != ip {
        return None;
    }
    let mut r = [0u8; 42];
    r[..6].copy_from_slice(&f[22..28]);
    r[6..12].copy_from_slice(&mac);
    r[12..22].copy_from_slice(&[0x08, 0x06, 0, 1, 8, 0, 6, 4, 0, 2]);
    r[22..28].copy_from_slice(&mac);
    r[28..32].copy_from_slice(&ip);
    r[32..38].copy_from_slice(&f[22..28]);
    r[38..42].copy_from_slice(&f[28..32]);
    Some(r)
}

/// If `frame` is a whole UDP datagram for `ip`:`port`, its sender and payload.
pub fn parse(frame: &[u8], ip: [u8; 4], port: u16) -> Option<(Peer, &[u8])> {
    if frame.len() < HEADERS || frame[12..14] != [0x08, 0x00] || frame[14] != 0x45 {
        return None;
    }
    let header = &frame[14..34];
    let total = usize::from(u16::from_be_bytes([header[2], header[3]]));
    // UDP, not a fragment, for us, with a good header checksum.
    if header[9] != 17 || header[6] & 0x3F != 0 || header[7] != 0 || header[16..20] != ip || checksum(header) != 0 {
        return None;
    }
    let udp = frame.get(34..14 + total)?;
    if udp.len() < 8 || u16::from_be_bytes([udp[2], udp[3]]) != port {
        return None;
    }
    let len = usize::from(u16::from_be_bytes([udp[4], udp[5]]));
    let payload = udp.get(8..len)?;
    let peer = Peer {
        mac: frame[6..12].try_into().ok()?,
        ip: header[12..16].try_into().ok()?,
        port: u16::from_be_bytes([udp[0], udp[1]]),
    };
    Some((peer, payload))
}

/// Write a datagram into `out`; returns the frame length.
pub fn build(out: &mut [u8; 1514], mac: [u8; 6], ip: [u8; 4], port: u16, to: Peer, payload: &[u8]) -> Option<usize> {
    if payload.len() > MAX_PAYLOAD {
        return None;
    }
    let len = HEADERS + payload.len();
    out[..HEADERS].fill(0);
    out[..6].copy_from_slice(&to.mac);
    out[6..12].copy_from_slice(&mac);
    out[12..16].copy_from_slice(&[0x08, 0x00, 0x45, 0]);
    out[16..18].copy_from_slice(&((len - 14) as u16).to_be_bytes());
    out[22..24].copy_from_slice(&[64, 17]);
    out[26..30].copy_from_slice(&ip);
    out[30..34].copy_from_slice(&to.ip);
    let sum = checksum(&out[14..34]);
    out[24..26].copy_from_slice(&sum.to_be_bytes());
    out[34..36].copy_from_slice(&port.to_be_bytes());
    out[36..38].copy_from_slice(&to.port.to_be_bytes());
    out[38..40].copy_from_slice(&((len - 34) as u16).to_be_bytes());
    out[HEADERS..len].copy_from_slice(payload);
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Peer = Peer { mac: [2; 6], ip: [10, 0, 2, 2], port: 4000 };

    #[test]
    fn a_built_datagram_parses_back() {
        let mut f = [0u8; 1514];
        let n = build(&mut f, A.mac, A.ip, A.port, Peer { mac: [4; 6], ip: [10, 0, 2, 15], port: 7777 }, b"hello").unwrap();
        assert_eq!(parse(&f[..n], [10, 0, 2, 15], 7777), Some((A, &b"hello"[..])));
        assert_eq!(parse(&f[..n], [10, 0, 2, 15], 7778), None);
        assert_eq!(parse(&f[..n - 1], [10, 0, 2, 15], 7777), None, "truncated");
        f[24] ^= 1;
        assert_eq!(parse(&f[..n], [10, 0, 2, 15], 7777), None, "bad checksum");
    }

    #[test]
    fn answers_arp_for_its_own_address_only() {
        let mut f = [0u8; 42];
        f[12..22].copy_from_slice(&[0x08, 0x06, 0, 1, 8, 0, 6, 4, 0, 1]);
        f[22..28].fill(9);
        f[28..32].copy_from_slice(&[10, 0, 2, 2]);
        f[38..42].copy_from_slice(&[10, 0, 2, 15]);
        let r = arp_reply(&f, [2; 6], [10, 0, 2, 15]).unwrap();
        assert_eq!((&r[..6], r[21], &r[38..42]), (&[9u8; 6][..], 2, &[10u8, 0, 2, 2][..]));
        assert_eq!(arp_reply(&f, [2; 6], [10, 0, 2, 16]), None);
        assert_eq!(arp_reply(&f[..20], [2; 6], [10, 0, 2, 15]), None);
    }

    /// The `chunks(2)` version that `checksum` replaced, kept as the reference.
    fn checksum_by_chunks(bytes: &[u8]) -> u16 {
        let mut sum = 0u32;
        for pair in bytes.chunks(2) {
            sum += u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]));
        }
        while sum > 0xFFFF {
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
        !(sum as u16)
    }

    #[test]
    fn checksum_matches_the_chunks_version() {
        // RFC 1071 section 3 example: words 0001 f203 f4f5 f6f7 sum to ddf2.
        assert_eq!(checksum(&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]), !0xddf2);
        assert_eq!(checksum(&[]), 0xFFFF);
        assert_eq!(checksum(&[0xAB]), !0xAB00);
        // Pseudo-random bytes (xorshift), every length up to 2000, odd and even.
        let mut x = 0x2545_F491u32;
        let mut buf = [0u8; 2000];
        for b in buf.iter_mut() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        for n in 0..=buf.len() {
            assert_eq!(checksum(&buf[..n]), checksum_by_chunks(&buf[..n]), "length {n}");
        }
        // Carries: all 0xFF, long enough to wrap several times.
        let ff = [0xFFu8; 4001];
        for n in [1, 2, 3, 4, 1000, 4000, 4001] {
            assert_eq!(checksum(&ff[..n]), checksum_by_chunks(&ff[..n]), "0xFF length {n}");
        }
    }
}
