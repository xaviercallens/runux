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
