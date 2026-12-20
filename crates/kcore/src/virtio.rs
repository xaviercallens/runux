//! Split-virtqueue bookkeeping and request checks for virtio-blk and
//! virtio-net. Mirrors `specs/lean4/RunuxSpec/Virtio.lean`; also the PCI
//! capability walk and the ARP frames the network test exchanges.

/// Status byte, request types and sizes of virtio-blk.
pub const SECTOR: usize = 512;
/// `netHdr`: virtio-net header length. Modern (`VIRTIO_F_VERSION_1`) has a
/// `num_buffers` field that a legacy header without mergeable buffers lacks.
pub const fn net_hdr(modern: bool) -> usize {
    if modern { 12 } else { 10 }
}

/// Where the rings lie in a queue of `q` entries, as byte offsets from a
/// page-aligned base (`VirtioLegacy.lean`). A legacy device computes these
/// itself from the frame number; a modern one is told the three addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueLayout {
    pub avail: usize,
    pub used: usize,
    pub pages: usize,
}

pub fn queue_layout(q: u16) -> QueueLayout {
    let q = usize::from(q);
    let avail = 16 * q;
    let used = (avail + 6 + 2 * q).next_multiple_of(4096);
    QueueLayout { avail, used, pages: (used + 6 + 8 * q).div_ceil(4096) }
}

/// `sizeOk`: the device's queue size is usable by a driver needing `mine`
/// descriptors.
pub fn queue_size_ok(mine: u16, q: u16) -> bool {
    mine <= q && q.is_power_of_two()
}

/// `pending`: new ring entries, by 16-bit wrapping subtraction.
pub fn pending(idx: u16, last: u16) -> u16 {
    idx.wrapping_sub(last)
}

/// `blkInRange`: admission check that cannot overflow.
pub fn blk_in_range(capacity: u64, sector: u64, count: u64) -> bool {
    0 < count && sector <= capacity && count <= capacity - sector
}

/// `rxPayload`: frame length of a received buffer. `used_len` comes from the
/// device and is refused when shorter than the header or longer than the buffer.
pub fn rx_payload(modern: bool, buf_size: usize, used_len: u32) -> Option<usize> {
    let used = used_len as usize;
    let header = net_hdr(modern);
    (header <= used && used <= buf_size).then(|| used - header)
}

const FREE: u16 = u16::MAX;

/// Which descriptors belong to which outstanding chain. A chain is named by
/// its head id; its descriptors are unavailable until the device returns it.
pub struct Descriptors<const N: usize> {
    owner: [u16; N],
}

impl<const N: usize> Descriptors<N> {
    /// `slot_wrap` needs the queue size to divide 2^16.
    const SIZE_OK: () = assert!(N.is_power_of_two() && N <= 32768);

    pub const fn new() -> Self {
        let () = Self::SIZE_OK;
        Self { owner: [FREE; N] }
    }

    pub fn free_count(&self) -> usize {
        self.owner.iter().filter(|&&o| o == FREE).count()
    }

    /// Take `out.len()` free descriptors as one chain; returns the head.
    /// Takes nothing if the chain is empty or does not fit.
    pub fn take(&mut self, out: &mut [u16]) -> Option<u16> {
        if out.is_empty() || out.len() > self.free_count() {
            return None;
        }
        let mut ids = (0..N).filter(|&i| self.owner[i] == FREE);
        for slot in out.iter_mut() {
            *slot = ids.next()? as u16;
        }
        let head = out[0];
        for &id in out.iter() {
            self.owner[usize::from(id)] = head;
        }
        Some(head)
    }

    /// Reclaim the chain the device reports as used. Refuses an id that is out
    /// of range or not the head of an outstanding chain.
    pub fn reclaim(&mut self, id: u32) -> Option<u16> {
        let head = u16::try_from(id).ok().filter(|&h| usize::from(h) < N)?;
        if self.owner[usize::from(head)] != head {
            return None;
        }
        self.owner.iter_mut().filter(|o| **o == head).for_each(|o| *o = FREE);
        Some(head)
    }
}

impl<const N: usize> Default for Descriptors<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// One virtio PCI capability: a structure inside a BAR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub bar: u8,
    pub offset: u32,
    pub length: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub common: Region,
    pub notify: Region,
    pub notify_multiplier: u32,
    pub device: Region,
}

/// Walk the PCI capability list (virtio 1.x, 4.1.4). `read` returns the
/// configuration dword at a 4-byte-aligned offset. `None` if the device has no
/// complete modern interface. The first capability of each type wins.
pub fn find_layout(read: impl Fn(u8) -> u32) -> Option<Layout> {
    if read(0x04) & (1 << 20) == 0 {
        return None;
    }
    let (mut common, mut notify, mut device) = (None, None, None);
    let mut multiplier = 0;
    let mut at = (read(0x34) & 0xFC) as u8;
    // At most 48 capabilities fit, so a looping list still terminates.
    for _ in 0..48 {
        if at < 0x40 {
            break;
        }
        let head = read(at);
        let len = (head >> 16) as u8;
        // 0x09 is the vendor-specific capability id.
        if head & 0xFF == 0x09 && len >= 16 && at <= 0xEC {
            let region = Region {
                bar: read(at + 4) as u8,
                offset: read(at + 8),
                length: read(at + 12),
            };
            if region.bar <= 5 {
                match head >> 24 {
                    1 if common.is_none() => common = Some(region),
                    2 if notify.is_none() && len >= 20 && at <= 0xE8 => {
                        notify = Some(region);
                        multiplier = read(at + 16);
                    }
                    4 if device.is_none() => device = Some(region),
                    _ => {}
                }
            }
        }
        at = ((head >> 8) & 0xFC) as u8;
    }
    Some(Layout { common: common?, notify: notify?, notify_multiplier: multiplier, device: device? })
}

pub const ARP_FRAME: usize = 60;

/// Ethernet broadcast asking who has `target_ip`, padded to the minimum frame.
pub fn arp_request(mac: [u8; 6], ip: [u8; 4], target_ip: [u8; 4]) -> [u8; ARP_FRAME] {
    let mut f = [0u8; ARP_FRAME];
    f[..6].fill(0xFF);
    f[6..12].copy_from_slice(&mac);
    // EtherType ARP; Ethernet/IPv4, address lengths 6 and 4, opcode 1.
    f[12..22].copy_from_slice(&[0x08, 0x06, 0, 1, 0x08, 0x00, 6, 4, 0, 1]);
    f[22..28].copy_from_slice(&mac);
    f[28..32].copy_from_slice(&ip);
    f[38..42].copy_from_slice(&target_ip);
    f
}

/// The hardware address in `frame`, if it is an ARP reply from `target_ip`
/// addressed to (`mac`, `ip`).
pub fn arp_reply(frame: &[u8], mac: [u8; 6], ip: [u8; 4], target_ip: [u8; 4]) -> Option<[u8; 6]> {
    if frame.len() < 42
        || frame[..6] != mac
        || frame[12..22] != [0x08, 0x06, 0, 1, 0x08, 0x00, 6, 4, 0, 2]
        || frame[28..32] != target_ip
        || frame[32..38] != mac
        || frame[38..42] != ip
    {
        return None;
    }
    frame[22..28].try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_survives_wrap_around() {
        assert_eq!(pending(2, 65534), 4);
        assert_eq!(pending(7, 7), 0);
    }

    #[test]
    fn block_requests_stay_inside_the_disk() {
        assert!(blk_in_range(8, 0, 8));
        assert!(blk_in_range(8, 7, 1));
        assert!(!blk_in_range(8, 8, 1));
        assert!(!blk_in_range(8, 0, 0));
        assert!(!blk_in_range(8, 1, u64::MAX));
        assert!(!blk_in_range(8, u64::MAX, 1));
    }

    #[test]
    fn received_length_is_not_trusted() {
        assert_eq!(rx_payload(true, 2048, 54), Some(42));
        assert_eq!(rx_payload(true, 2048, 12), Some(0));
        assert_eq!(rx_payload(true, 2048, 11), None);
        assert_eq!(rx_payload(true, 2048, 2049), None);
        assert_eq!(rx_payload(false, 2048, 52), Some(42));
        assert_eq!(rx_payload(false, 2048, 9), None);
    }

    #[test]
    fn queue_rings_do_not_overlap_and_used_starts_a_page() {
        assert_eq!(queue_layout(8), QueueLayout { avail: 128, used: 4096, pages: 2 });
        assert_eq!(queue_layout(256), QueueLayout { avail: 4096, used: 8192, pages: 3 });
        for shift in 0..=15 {
            let q = 1u16 << shift;
            let l = queue_layout(q);
            let q = usize::from(q);
            assert!(16 * q <= l.avail && l.avail + 6 + 2 * q <= l.used);
            assert!(l.used % 4096 == 0 && l.used + 6 + 8 * q <= l.pages * 4096);
        }
        assert!(queue_size_ok(8, 8) && queue_size_ok(8, 4096));
        assert!(!queue_size_ok(8, 4) && !queue_size_ok(8, 0) && !queue_size_ok(8, 24));
    }

    #[test]
    fn descriptors_are_conserved_and_exclusive() {
        let mut q = Descriptors::<8>::new();
        let (mut a, mut b, mut c) = ([0; 3], [0; 3], [0; 3]);
        let ha = q.take(&mut a).unwrap();
        let hb = q.take(&mut b).unwrap();
        assert!(a.iter().all(|x| !b.contains(x)));
        assert_eq!(q.take(&mut c), None);
        assert_eq!(q.free_count(), 2);
        // Out of order, then refusals: a second return, a non-head, out of range.
        assert_eq!(q.reclaim(u32::from(hb)), Some(hb));
        assert_eq!(q.reclaim(u32::from(hb)), None);
        assert_eq!(q.reclaim(u32::from(a[1])), None);
        assert_eq!(q.reclaim(8), None);
        assert_eq!(q.reclaim(0x1_0000 + u32::from(ha)), None);
        assert_eq!(q.reclaim(u32::from(ha)), Some(ha));
        assert_eq!(q.free_count(), 8);
        assert_eq!(q.take(&mut []), None);
    }

    fn config(words: &[(u8, u32)]) -> impl Fn(u8) -> u32 + '_ {
        |at| words.iter().find(|w| w.0 == at).map_or(0, |w| w.1)
    }

    #[test]
    fn capability_walk_finds_the_three_regions() {
        let words = [
            (0x04, 1 << 20),
            (0x34, 0x40),
            (0x40, 0x0110_5009),
            (0x44, 4),
            (0x4C, 0x38),
            (0x50, 0x0214_6409),
            (0x54, 4),
            (0x58, 0x3000),
            (0x5C, 0x1000),
            (0x60, 4),
            (0x64, 0x0410_0009),
            (0x68, 4),
            (0x6C, 0x2000),
            (0x70, 0x1000),
        ];
        let l = find_layout(config(&words)).unwrap();
        assert_eq!(l.common, Region { bar: 4, offset: 0, length: 0x38 });
        assert_eq!(l.notify.offset, 0x3000);
        assert_eq!(l.notify_multiplier, 4);
        assert_eq!(l.device.offset, 0x2000);
    }

    #[test]
    fn capability_walk_rejects_legacy_and_looping_lists() {
        assert_eq!(find_layout(config(&[])), None);
        assert_eq!(find_layout(config(&[(0x04, 1 << 20), (0x34, 0x40), (0x40, 0x4005)])), None);
    }

    #[test]
    fn arp_reply_must_answer_this_request() {
        let (mac, ip, gw) = ([2, 0, 0, 0, 0, 1], [10, 0, 2, 15], [10, 0, 2, 2]);
        let request = arp_request(mac, ip, gw);
        assert_eq!(&request[38..42], &gw);
        assert_eq!(arp_reply(&request, mac, ip, gw), None);
        let peer = [2, 0, 0, 0, 0, 9];
        let mut reply = arp_request(peer, gw, ip);
        reply[..6].copy_from_slice(&mac);
        reply[21] = 2;
        reply[32..38].copy_from_slice(&mac);
        assert_eq!(arp_reply(&reply, mac, ip, gw), Some(peer));
        assert_eq!(arp_reply(&reply[..41], mac, ip, gw), None);
        assert_eq!(arp_reply(&reply, mac, ip, [10, 0, 2, 3]), None);
    }
}
