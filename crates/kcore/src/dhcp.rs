//! The two DHCP messages the network test needs: DISCOVER out, OFFER back.
//! The offer tells this machine's address and router on any network with a
//! DHCP server (QEMU user networking and Compute Engine both have one). No
//! lease is requested.

pub const DISCOVER: usize = 289;
/// Offset of the BOOTP message in an Ethernet frame with a 20-byte IP header.
const BOOTP: usize = 14 + 20 + 8;
const COOKIE: [u8; 4] = [99, 130, 83, 99];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub address: [u8; 4],
    pub router: [u8; 4],
}

/// Ones' complement sum of an IPv4 header: 0 over a header with a right checksum.
fn checksum(header: &[u8]) -> u16 {
    let mut sum: u32 = header.chunks(2).map(|w| u32::from(u16::from_be_bytes([w[0], w[1]]))).sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// A broadcast DHCPDISCOVER asking for the router option.
pub fn discover(mac: [u8; 6], xid: u32) -> [u8; DISCOVER] {
    let mut f = [0u8; DISCOVER];
    f[..6].fill(0xFF);
    f[6..12].copy_from_slice(&mac);
    f[12..14].copy_from_slice(&[0x08, 0x00]);
    // IPv4, no options, UDP, TTL 64, from 0.0.0.0 to 255.255.255.255.
    f[14] = 0x45;
    f[16..18].copy_from_slice(&((DISCOVER - 14) as u16).to_be_bytes());
    f[22..24].copy_from_slice(&[64, 17]);
    f[30..34].fill(0xFF);
    let sum = checksum(&f[14..34]);
    f[24..26].copy_from_slice(&sum.to_be_bytes());
    // Ports 68 to 67; a zero UDP checksum means none in IPv4.
    f[34..38].copy_from_slice(&[0, 68, 0, 67]);
    f[38..40].copy_from_slice(&((DISCOVER - 34) as u16).to_be_bytes());
    // BOOTREQUEST over Ethernet, broadcast reply wanted.
    f[BOOTP..BOOTP + 3].copy_from_slice(&[1, 1, 6]);
    f[BOOTP + 4..BOOTP + 8].copy_from_slice(&xid.to_be_bytes());
    f[BOOTP + 10] = 0x80;
    f[BOOTP + 28..BOOTP + 34].copy_from_slice(&mac);
    f[BOOTP + 236..BOOTP + 240].copy_from_slice(&COOKIE);
    f[BOOTP + 240..].copy_from_slice(&[53, 1, 1, 55, 1, 3, 255]);
    f
}

/// The offer in `frame`, if it is one answering transaction `xid` of `mac`.
pub fn offer(frame: &[u8], mac: [u8; 6], xid: u32) -> Option<Offer> {
    if frame.len() < BOOTP || frame[12..14] != [0x08, 0x00] || frame[14] >> 4 != 4 {
        return None;
    }
    let ip = usize::from(frame[14] & 0xF) * 4;
    let header = frame.get(14..14 + ip)?;
    if ip < 20 || header[9] != 17 || checksum(header) != 0 {
        return None;
    }
    let udp = frame.get(14 + ip..)?;
    let bootp = udp.get(8..)?;
    if udp[..4] != [0, 67, 0, 68]
        || bootp.len() < 240
        || bootp[0] != 2
        || bootp[4..8] != xid.to_be_bytes()
        || bootp[28..34] != mac
        || bootp[236..240] != COOKIE
    {
        return None;
    }
    let (mut kind, mut router) = (None, None);
    let mut options = &bootp[240..];
    while let [code, rest @ ..] = options {
        match *code {
            0 => options = rest,
            255 => break,
            _ => {
                let (&len, rest) = rest.split_first()?;
                let value = rest.get(..usize::from(len))?;
                match *code {
                    53 => kind = value.first().copied(),
                    3 => router = value.get(..4).and_then(|r| r.try_into().ok()),
                    _ => {}
                }
                options = &rest[usize::from(len)..];
            }
        }
    }
    let address = [bootp[16], bootp[17], bootp[18], bootp[19]];
    (kind == Some(2) && address != [0; 4]).then_some(Offer { address, router: router? })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
    const XID: u32 = 0x1234_5678;

    /// A DISCOVER turned into the server's answer.
    fn answer(options: &[u8]) -> Vec<u8> {
        let mut f = discover(MAC, XID).to_vec();
        f[34..38].copy_from_slice(&[0, 67, 0, 68]);
        f[BOOTP] = 2;
        f[BOOTP + 16..BOOTP + 20].copy_from_slice(&[10, 0, 2, 15]);
        f.truncate(BOOTP + 240);
        f.extend_from_slice(options);
        f
    }

    #[test]
    fn discover_is_a_checksummed_broadcast() {
        let f = discover(MAC, XID);
        assert_eq!(checksum(&f[14..34]), 0);
        assert_eq!(f[..6], [0xFF; 6]);
        assert_eq!(offer(&f, MAC, XID), None);
    }

    #[test]
    fn offer_must_answer_this_transaction() {
        let good = [0, 53, 1, 2, 1, 4, 255, 255, 255, 0, 3, 4, 10, 0, 2, 2, 255];
        let f = answer(&good);
        let want = Offer { address: [10, 0, 2, 15], router: [10, 0, 2, 2] };
        assert_eq!(offer(&f, MAC, XID), Some(want));
        assert_eq!(offer(&f, MAC, XID + 1), None);
        assert_eq!(offer(&f, [2; 6], XID), None);
        assert_eq!(offer(&f[..BOOTP + 100], MAC, XID), None);
        for at in [12, 14, 24, 35, BOOTP, BOOTP + 236] {
            let mut bad = f.clone();
            bad[at] ^= 0x40;
            assert_eq!(offer(&bad, MAC, XID), None, "byte {at}");
        }
        // Not an offer, no router, and an option that runs past the end.
        assert_eq!(offer(&answer(&[53, 1, 5, 3, 4, 1, 2, 3, 4, 255]), MAC, XID), None);
        assert_eq!(offer(&answer(&[53, 1, 2, 255]), MAC, XID), None);
        assert_eq!(offer(&answer(&[53, 1, 2, 3, 200, 1]), MAC, XID), None);
        assert_eq!(offer(&answer(&[53]), MAC, XID), None);
    }
}
