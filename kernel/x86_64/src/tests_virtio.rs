// C48 and C49: real transfers through the virtio block and network devices.
use crate::{frames, virtio};
use kcore::virtio as logic;

/// The test disk the boot scripts generate: 2048 sectors; sector 0 starts with
/// `MAGIC`, and byte `i` of sector 7 is `7 * i + 13` (mod 256).
const MAGIC: &[u8; 8] = b"RUNUXDSK";
const SECTORS: u64 = 2048;
/// More than 2^16, so both 16-bit ring indices wrap.
const REQUESTS: u32 = 65_600;

/// The block device carrying the magic. Other disks (the UEFI boot disk) are
/// only read.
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

fn exercise(disk: &mut virtio::Block) -> Result<bool, virtio::Error> {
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
    // Three descriptors each, so a queue of 8 holds exactly two.
    let filled = disk.fill_queue()?;

    for n in 0..REQUESTS {
        // Alternate sectors so that stale data would be noticed.
        let (sector, want) = if n % 2 == 0 { (7, &known) } else { (SECTORS - 1, &written) };
        disk.read(sector, &mut got)?;
        if got != *want {
            kprintln!("[INFO] virtio-blk: wrong data at request {}", n);
            return Ok(false);
        }
    }
    let (free, size) = disk.free_descriptors();
    kprintln!("[INFO] virtio-blk: capacity={} queued={} requests={} free={}/{}", disk.capacity, filled, REQUESTS, free, size);
    Ok(pattern_ok && write_ok && refused && filled == 2 && free == size)
}

pub fn virtio_block_io() -> bool {
    // The first discovery maps the device registers, which keeps page tables;
    // after it, a whole open, use and close must return every frame.
    if let Some(disk) = test_disk() {
        disk.close();
    }
    let before = frames::free_count();
    let Some(mut disk) = test_disk() else {
        kprintln!("[INFO] virtio-blk: no test disk found");
        return false;
    };
    let ok = disk.capacity == SECTORS
        && exercise(&mut disk).unwrap_or_else(|e| {
            kprintln!("[INFO] virtio-blk: {:?}", e);
            false
        });
    disk.close();
    ok && frames::free_count() == before
}

// QEMU user networking: the guest is 10.0.2.15, the gateway 10.0.2.2.
const GUEST: [u8; 4] = [10, 0, 2, 15];
const GATEWAY: [u8; 4] = [10, 0, 2, 2];

fn arp(net: &mut virtio::Net) -> Result<bool, virtio::Error> {
    let request = logic::arp_request(net.mac, GUEST, GATEWAY);
    let mut frame = [0u8; 2048];
    // Several exchanges, more than the receive buffers, so they are reposted.
    for _ in 0..12 {
        net.send(&request)?;
        let mut answered = false;
        // Unrelated frames are skipped, but only a bounded number of them.
        for _ in 0..16 {
            let len = net.receive(&mut frame)?;
            if let Some(peer) = logic::arp_reply(&frame[..len], net.mac, GUEST, GATEWAY) {
                answered = peer != [0; 6] && peer != net.mac;
                break;
            }
        }
        if !answered {
            return Ok(false);
        }
    }
    kprintln!("[INFO] virtio-net: mac={:02x?} 12 ARP replies from 10.0.2.2", net.mac);
    Ok(true)
}

pub fn virtio_net_io() -> bool {
    let Some(mut net) = virtio::find_map(virtio::NET_IDS, |a| {
        virtio::Net::open(a).map_err(|e| kprintln!("[INFO] virtio-net: {:?}", e)).ok()
    }) else {
        kprintln!("[INFO] virtio-net: no usable device");
        return false;
    };
    let ok = arp(&mut net).unwrap_or_else(|e| {
        kprintln!("[INFO] virtio-net: {:?}", e);
        false
    });
    net.close();
    ok
}
