// C48 and C49: real transfers through the virtio disk and network devices.
use crate::virtio_scsi::Scsi;
use crate::{frames, virtio};
use driver_pci_core::PciAddress;
use kcore::virtio as logic;
use kcore::{dhcp, gpt};

/// The test disk the boot scripts generate: 2048 sectors; sector 0 starts with
/// `MAGIC`, and byte `i` of sector 7 is `7 * i + 13` (mod 256). Only a disk
/// with this magic is ever written.
const MAGIC: &[u8; 8] = b"RUNUXDSK";
const SECTORS: u64 = 2048;
/// More than 2^16, so both 16-bit ring indices wrap.
const REQUESTS: u32 = 65_600;

/// What the two disk drivers share for the write test.
trait Disk {
    fn capacity(&self) -> u64;
    fn read(&mut self, sector: u64, out: &mut [u8; 512]) -> Result<(), virtio::Error>;
    fn write(&mut self, sector: u64, bytes: &[u8; 512]) -> Result<(), virtio::Error>;
}

macro_rules! disk {
    ($t:ty) => {
        impl Disk for $t {
            fn capacity(&self) -> u64 {
                self.capacity
            }
            fn read(&mut self, sector: u64, out: &mut [u8; 512]) -> Result<(), virtio::Error> {
                <$t>::read(self, sector, out)
            }
            fn write(&mut self, sector: u64, bytes: &[u8; 512]) -> Result<(), virtio::Error> {
                <$t>::write(self, sector, bytes)
            }
        }
    };
}
disk!(virtio::Block);
disk!(Scsi);

/// On the test disk: the known sector is read, the last sector written and read
/// back, a sector past the end refused, and `REQUESTS` reads return the data.
fn exercise(disk: &mut dyn Disk) -> Result<bool, virtio::Error> {
    let known: [u8; 512] = core::array::from_fn(|i| (i * 7 + 13) as u8);
    let mut got = [0u8; 512];
    disk.read(7, &mut got)?;
    let pattern_ok = got == known;

    let written: [u8; 512] = core::array::from_fn(|i| (i * 11 + 5) as u8);
    disk.write(SECTORS - 1, &written)?;
    let mut back = [0u8; 512];
    disk.read(SECTORS - 1, &mut back)?;
    let write_ok = back == written;

    let refused = matches!(disk.read(SECTORS, &mut got), Err(virtio::Error::OutOfRange));
    for n in 0..REQUESTS {
        // Alternate sectors so that stale data would be noticed.
        let (sector, want) = if n % 2 == 0 { (7, &known) } else { (SECTORS - 1, &written) };
        disk.read(sector, &mut got)?;
        if got != *want {
            kprintln!("[INFO] virtio disk: wrong data at request {}", n);
            return Ok(false);
        }
    }
    Ok(disk.capacity() == SECTORS && pattern_ok && write_ok && refused)
}

/// The virtio-blk device carrying the magic. Other disks are only read.
fn test_disk() -> Option<virtio::Block> {
    virtio::find_map(virtio::BLOCK_IDS, |a| {
        let mut disk = match virtio::Block::open(a) {
            Ok(d) => d,
            Err(e) => {
                kprintln!("[INFO] virtio-blk: {:?}", e);
                return None;
            }
        };
        let mut sector = [0u8; 512];
        if disk.read(0, &mut sector).is_ok() && sector.starts_with(MAGIC) {
            Some(disk)
        } else {
            disk.close();
            None
        }
    })
}

fn blk(mut disk: virtio::Block) -> Result<bool, virtio::Error> {
    // Three descriptors each, so a queue of 8 holds exactly two.
    let filled = disk.fill_queue();
    let ok = exercise(&mut disk);
    let (free, size) = disk.free_descriptors();
    kprintln!("[INFO] virtio-blk: capacity={} queued={:?} requests={} free={}/{}", disk.capacity, filled, REQUESTS, free, size);
    disk.close();
    Ok(ok? && filled? == 2 && free == size)
}

/// Read-only checks for a disk that must not be written, such as the boot disk:
/// the partition table arrives with both its CRC32s right, more than 2^16
/// INQUIRY requests (which touch no medium, so a cloud disk's I/O limits do not
/// apply) return the same data, and a write is refused.
fn read_only(disk: &mut Scsi) -> Result<bool, virtio::Error> {
    let mut sector = [0u8; 512];
    disk.read(1, &mut sector)?;
    let Some(table) = gpt::header(&sector) else {
        kprintln!("[INFO] virtio-scsi: no valid partition table header");
        return Ok(false);
    };
    let (mut crc, mut left) = (0, table.entries_bytes);
    let mut lba = table.entries_lba;
    while left > 0 {
        disk.read(lba, &mut sector)?;
        let n = left.min(sector.len());
        crc = gpt::crc32(crc, &sector[..n]);
        left -= n;
        lba += 1;
    }

    let mut first = [0u8; 36];
    disk.inquiry(&mut first)?;
    let mut got = [0u8; 36];
    for n in 0..REQUESTS {
        disk.inquiry(&mut got)?;
        if got != first {
            kprintln!("[INFO] virtio-scsi: INQUIRY changed at request {}", n);
            return Ok(false);
        }
    }
    // Past the end, so even a broken guard would write nothing.
    let guarded = matches!(disk.write(disk.capacity, &[0; 512]), Err(virtio::Error::WriteProtected));
    kprintln!(
        "[INFO] virtio-scsi: read-only capacity={} vendor={:?} gpt_entries_crc={:#010x} match={} requests={}",
        disk.capacity,
        core::str::from_utf8(&first[8..16]).unwrap_or("?"),
        crc,
        crc == table.entries_crc,
        REQUESTS
    );
    // Direct-access block device.
    Ok(first[0] & 0x1F == 0 && crc == table.entries_crc && guarded)
}

fn scsi(a: PciAddress) -> Result<bool, virtio::Error> {
    let mut disk = Scsi::open(a)?;
    let ok = disk.unlock_writes(MAGIC).and_then(|test| {
        if !test {
            return read_only(&mut disk);
        }
        let ok = exercise(&mut disk)?;
        kprintln!("[INFO] virtio-scsi: write test capacity={} requests={}", disk.capacity, REQUESTS);
        Ok(ok)
    });
    disk.close();
    ok
}

/// Call `check` for every function in `ids`; returns (checked, all passed).
fn each(ids: [u16; 2], name: &str, mut check: impl FnMut(PciAddress) -> Result<bool, virtio::Error>) -> (usize, bool) {
    let (mut count, mut ok) = (0, true);
    virtio::find_map(ids, |a| {
        count += 1;
        ok &= check(a).unwrap_or_else(|e| {
            kprintln!("[INFO] {}: {:?}", name, e);
            false
        });
        None::<()>
    });
    (count, ok)
}

/// Every virtio disk that can be checked must pass, and there must be one:
/// the virtio-blk test disk if present, and every virtio-scsi controller.
pub fn virtio_block_io() -> bool {
    virtio::log_functions();
    // The first use of a device maps its registers, which keeps page tables;
    // after it, a whole open, use and close must return every frame.
    if let Some(disk) = test_disk() {
        disk.close();
    }
    virtio::find_map(virtio::SCSI_IDS, |a| {
        if let Ok(disk) = Scsi::open(a) {
            disk.close();
        }
        None::<()>
    });
    let before = frames::free_count();
    let block = test_disk().map(|disk| {
        blk(disk).unwrap_or_else(|e| {
            kprintln!("[INFO] virtio-blk: {:?}", e);
            false
        })
    });
    let (controllers, ok) = each(virtio::SCSI_IDS, "virtio-scsi", scsi);
    if block.is_none() && controllers == 0 {
        kprintln!("[INFO] virtio disk: none to test");
    }
    (block.is_some() || controllers > 0) && block != Some(false) && ok && frames::free_count() == before
}

const EXCHANGES: usize = 12;

/// Send `frame` until `accept` takes one of the frames that arrive.
fn request<T>(
    net: &mut virtio::Net,
    frame: &[u8],
    accept: impl Fn(&[u8]) -> Option<T>,
) -> Result<Option<T>, virtio::Error> {
    let mut got = [0u8; 2048];
    for _ in 0..3 {
        net.send(frame)?;
        // Unrelated frames are skipped, but only a bounded number of them.
        for _ in 0..32 {
            match net.receive(&mut got) {
                Ok(len) => {
                    if let Some(found) = accept(&got[..len]) {
                        return Ok(Some(found));
                    }
                }
                Err(virtio::Error::Timeout) => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(None)
}

/// A DHCP offer gives this machine's address and router on whatever network the
/// card is on; ARP exchanges with that router then follow.
fn exchange(net: &mut virtio::Net) -> Result<bool, virtio::Error> {
    let mac = net.mac;
    let xid = crate::cpu::rdtsc() as u32;
    let discover = dhcp::discover(mac, xid);
    let Some(offer) = request(net, &discover, |f| dhcp::offer(f, mac, xid))? else {
        kprintln!("[INFO] virtio-net: no DHCP offer");
        return Ok(false);
    };
    let arp = logic::arp_request(mac, offer.address, offer.router);
    // More exchanges than receive buffers, so they are reposted.
    for _ in 0..EXCHANGES {
        let peer = request(net, &arp, |f| logic::arp_reply(f, mac, offer.address, offer.router))?;
        if !peer.is_some_and(|p| p != [0; 6] && p != mac) {
            return Ok(false);
        }
    }
    kprintln!(
        "[INFO] virtio-net: {} mac={:02x?} offered {:?}, {} ARP replies from {:?}",
        if net.modern() { "modern" } else { "legacy" },
        mac,
        offer.address,
        EXCHANGES,
        offer.router
    );
    Ok(true)
}

/// Every virtio network card must pass, and there must be one.
pub fn virtio_net_io() -> bool {
    let (cards, ok) = each(virtio::NET_IDS, "virtio-net", |a| {
        let mut net = virtio::Net::open(a)?;
        let ok = exchange(&mut net);
        net.close();
        ok
    });
    if cards == 0 {
        kprintln!("[INFO] virtio-net: no device");
    }
    cards > 0 && ok
}

/// QEMU's user network: the gateway, which answers ARP and ICMP echo.
const GATEWAY: [u8; 4] = [10, 0, 2, 2];
const PINGS: usize = 10;
/// Upper bound on one ARP or echo exchange, in TSC cycles.
const NET_TIMEOUT: u64 = 2_000_000_000;

/// The DHCP offer on the first card, which `netsock` uses, read before
/// `netsock` opens it.
fn first_card_offer() -> Option<dhcp::Offer> {
    virtio::find_map(virtio::NET_IDS, |a| {
        let mut net = virtio::Net::open(a).ok()?;
        let (mac, xid) = (net.mac, crate::cpu::rdtsc() as u32);
        let offer = request(&mut net, &dhcp::discover(mac, xid), |f| dhcp::offer(f, mac, xid));
        net.close();
        offer.ok().flatten()
    })
}

/// ARP and ICMP echo through `netsock` on the first card: the gateway's MAC is
/// learnt from the ARP reply it sends, ten echo requests with distinct
/// sequence numbers and 56 bytes of data each get their matching replies, and
/// a datagram to an address with no known MAC is sent after resolving it by
/// ARP. `netsock` has the fixed address of QEMU's user network, so the test
/// runs (Some) only where DHCP offers that address and gateway; None elsewhere.
pub fn net_arp_icmp() -> Option<bool> {
    let offer = first_card_offer();
    if offer.is_none_or(|o| o.address != crate::netsock::IP || o.router != GATEWAY) {
        kprintln!("[INFO] net_arp_icmp: first card is not on a QEMU user network (offer {:?})", offer.map(|o| (o.address, o.router)));
        return None;
    }
    let start = crate::cpu::rdtsc();
    crate::time::pit_wait_10ms();
    let per_10ms = crate::cpu::rdtsc().wrapping_sub(start).max(1);
    let Some(mac) = crate::netsock::mac() else {
        kprintln!("[INFO] net_arp_icmp: no network card");
        return Some(false);
    };
    crate::netsock::forget(GATEWAY);
    let Some(gateway) = crate::netsock::resolve(GATEWAY, NET_TIMEOUT) else {
        kprintln!("[INFO] net_arp_icmp: no ARP reply from {:?}", GATEWAY);
        return Some(false);
    };
    let learnt = kcore::icmp::unicast(gateway) && gateway != mac && crate::netsock::neighbour(GATEWAY) == Some(gateway);
    let mut rtts = [0u64; PINGS];
    for (i, rtt) in rtts.iter_mut().enumerate() {
        let seq = 0x0100 + i as u16;
        match crate::netsock::ping(GATEWAY, seq, NET_TIMEOUT) {
            Some(cycles) => *rtt = cycles,
            None => {
                kprintln!("[INFO] net_arp_icmp: no matching echo reply for seq {}", seq);
                return Some(false);
            }
        }
    }
    // Nothing answers for an unused address: the replies above came from the
    // network, not from this kernel.
    let unused = [10, 0, 2, 99];
    let silent = crate::netsock::ping(unused, 1, NET_TIMEOUT / 8).is_none() && crate::netsock::neighbour(unused).is_none();
    rtts.sort_unstable();
    let median = (rtts[PINGS / 2 - 1] + rtts[PINGS / 2]) / 2;
    // send() to an address it has no MAC for: it must ask by ARP first. The
    // datagram goes to the discard port of the host's loopback.
    crate::netsock::forget(GATEWAY);
    let sent = crate::netsock::send(GATEWAY, 9, b"RunuX ARP-resolved send");
    let relearnt = crate::netsock::neighbour(GATEWAY) == Some(gateway);
    // Leave the card closed, as the boot found it (see `netsock::close`).
    crate::netsock::close();
    kprintln!(
        "[INFO] net_arp_icmp: gateway {:?} at {:02x?} from an ARP reply; {}/{} echo replies (id {:#06x}, {} bytes of data); median rtt {} cycles = {} us; ARP-resolved send {}; {:?} silent {}",
        GATEWAY,
        gateway,
        PINGS,
        PINGS,
        crate::netsock::ECHO_ID,
        crate::netsock::PING_DATA,
        median,
        median * 10_000 / per_10ms,
        if sent && relearnt { "ok" } else { "failed" },
        unused,
        silent
    );
    Some(learnt && silent && sent && relearnt)
}
