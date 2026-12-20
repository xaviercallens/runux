// Exhaustion and driver refusal paths: each operation must fail cleanly, give
// back every frame it took, and work again once memory returns. Like the
// [LINUX] tests these are not part of the capability score; a failure fails
// the boot.
use crate::uspace::{self, LoadError};
use crate::tests_linux::program;
use crate::virtio_scsi::Scsi;
use crate::{frames, process, virtio};
use driver_pci_core::PciAddress;

/// Holds frames to make memory scarce. The list runs through the frames.
pub struct Hog(u64);

impl Hog {
    /// Take frames until only `left` stay free.
    pub fn leaving(left: usize) -> Self {
        let mut hog = Self(0);
        let mut last = 0;
        for _ in left..frames::free_count() {
            let Some(frame) = frames::alloc_from(last) else {
                break;
            };
            // SAFETY: a freshly allocated, identity-mapped, aligned frame that
            // only this list refers to.
            unsafe { (frame as *mut u64).write(hog.0) };
            hog.0 = frame;
            last = frame;
        }
        hog
    }

    /// Return one frame.
    fn give(&mut self) -> bool {
        let frame = self.0;
        if frame == 0 {
            return false;
        }
        // SAFETY: `leaving` wrote the link into this frame, still owned here.
        self.0 = unsafe { (frame as *const u64).read() };
        frames::free(frame);
        true
    }

    pub fn release(mut self) {
        while self.give() {}
    }
}

/// Run `attempt` with 0, 1, 2, ... free frames until it succeeds. Every failure
/// must leave the free count as it was. Returns the number of failures.
fn starve(mut attempt: impl FnMut() -> Result<bool, ()>) -> Option<usize> {
    let mut hog = Hog::leaving(0);
    let mut failures = 0;
    let result = loop {
        let free = frames::free_count();
        match attempt() {
            Ok(true) => break Some(failures),
            Ok(false) => break None,
            Err(()) if frames::free_count() == free => failures += 1,
            Err(()) => break None,
        }
        if !hog.give() {
            break None;
        }
    };
    hog.release();
    result
}

fn loaders() -> bool {
    let free = frames::free_count();
    let legacy = starve(|| match uspace::load(process::USER_ELF) {
        Ok((space, _)) => {
            space.destroy();
            Ok(true)
        }
        Err(e) => {
            if e == LoadError::OutOfMemory {
                Err(())
            } else {
                Ok(false)
            }
        }
    });
    let linux_program = starve(|| match uspace::load_linux(program::bytes(), &[b"x"], &[]) {
        Ok((space, _, _)) => {
            space.destroy();
            Ok(true)
        }
        Err(LoadError::OutOfMemory) => Err(()),
        Err(_) => Ok(false),
    });
    legacy.is_some_and(|n| n > 4) && linux_program.is_some_and(|n| n > 32) && frames::free_count() == free
}

fn forks() -> bool {
    let free = frames::free_count();
    let Ok((space, _, sp)) = uspace::load_linux(program::bytes(), &[b"x"], &[]) else {
        return false;
    };
    let before = space.frame_of(sp);
    let failures = starve(|| match space.fork() {
        Some(child) => {
            let shared = child.frame_of(sp).map(|f| f.0) == before.map(|f| f.0);
            child.destroy();
            Ok(shared)
        }
        // A failed fork must not take write access from the parent.
        None if space.frame_of(sp) == before => Err(()),
        None => Ok(false),
    });
    space.destroy();
    failures.is_some_and(|n| n > 4) && frames::free_count() == free
}

fn block_address() -> Option<PciAddress> {
    virtio::find_map(virtio::BLOCK_IDS, Some)
}

fn scsi_address() -> Option<PciAddress> {
    virtio::find_map(virtio::SCSI_IDS, Some)
}

/// Run `check` on every network card; `None` if there is none.
fn each_net(mut check: impl FnMut(PciAddress) -> bool) -> Option<bool> {
    let mut all = None;
    virtio::find_map(virtio::NET_IDS, |a| {
        all = Some(check(a) & all.unwrap_or(true));
        None::<()>
    });
    all
}

/// A function that is not virtio, a device of the wrong type, a frame or sector
/// out of range and a write to a disk without the test magic are refused.
/// `None`: what ran passed, but a device is absent so the rest was skipped.
fn virtio_refusals() -> Option<bool> {
    let free = frames::free_count();
    let host_bridge = PciAddress { bus: 0, device: 0, function: 0 };
    let mut ok = matches!(virtio::Block::open(host_bridge), Err(virtio::Error::NoInterface))
        && matches!(virtio::Net::open(host_bridge), Err(virtio::Error::NoInterface))
        && matches!(Scsi::open(host_bridge), Err(virtio::Error::NoInterface));
    let block = block_address();
    if let Some(block) = block {
        // A disk does not offer the network card's MAC feature.
        ok &= matches!(virtio::Net::open(block), Err(virtio::Error::Refused));
        ok &= virtio::Block::open(block).is_ok_and(|mut disk| {
            let past = disk.capacity;
            let ok = matches!(disk.write(past, &[0; 512]), Err(virtio::Error::OutOfRange))
                && matches!(disk.read(u64::MAX, &mut [0; 512]), Err(virtio::Error::OutOfRange));
            disk.close();
            ok
        });
    }
    let scsi = scsi_address();
    if let Some(scsi) = scsi {
        ok &= Scsi::open(scsi).is_ok_and(|mut disk| {
            // Past the end, so even a broken guard would write nothing.
            let past = disk.capacity;
            let ok = matches!(disk.unlock_writes(b"not the magic"), Ok(false))
                && matches!(disk.write(past, &[0; 512]), Err(virtio::Error::WriteProtected))
                && matches!(disk.read(past, &mut [0; 512]), Err(virtio::Error::OutOfRange));
            disk.close();
            ok
        });
    }
    let net = each_net(|a| {
        virtio::Net::open(a).is_ok_and(|mut net| {
            let ok = matches!(net.send(&[0; 1515]), Err(virtio::Error::OutOfRange));
            net.close();
            ok
        })
    });
    ok &= net != Some(false) && frames::free_count() == free;
    (!ok || (block.is_some() || scsi.is_some()) && net.is_some()).then_some(ok)
}

/// Open and close once to learn how many frames that takes, then repeat with
/// 0, 1, 2, ... free frames: exactly that many attempts must fail.
fn starved(open: impl Fn() -> Result<usize, virtio::Error>) -> bool {
    let free = frames::free_count();
    let Ok(held) = open() else {
        return false;
    };
    let need = free - held;
    starve(|| match open() {
        Ok(_) => Ok(true),
        Err(virtio::Error::NoMemory) => Err(()),
        Err(_) => Ok(false),
    }) == Some(need)
}

/// Opening a device without memory fails and keeps no frame. `None`: what ran
/// passed, but there is no disk or no network card.
fn virtio_without_memory() -> Option<bool> {
    let free = frames::free_count();
    // Each closure returns the free count while the device is open.
    let block = block_address().map(|a| {
        starved(|| {
            virtio::Block::open(a).map(|d| {
                let held = frames::free_count();
                d.close();
                held
            })
        })
    });
    let scsi = scsi_address().map(|a| {
        starved(|| {
            Scsi::open(a).map(|d| {
                let held = frames::free_count();
                d.close();
                held
            })
        })
    });
    let card = each_net(|a| {
        starved(|| {
            virtio::Net::open(a).map(|n| {
                let held = frames::free_count();
                n.close();
                held
            })
        })
    });
    let ok = ![block, scsi, card].contains(&Some(false)) && frames::free_count() == free;
    (!ok || (block.is_some() || scsi.is_some()) && card.is_some()).then_some(ok)
}

pub fn run_all() -> bool {
    let cases: [(&str, fn() -> Option<bool>); 4] = [
        ("loaders", || Some(loaders())),
        ("forks", || Some(forks())),
        ("virtio_refusals", virtio_refusals),
        ("virtio_without_memory", virtio_without_memory),
    ];
    let (mut passed, mut skipped) = (0, 0);
    for (name, case) in cases {
        let result = case();
        passed += usize::from(result == Some(true));
        skipped += usize::from(result.is_none());
        let word = match result {
            Some(true) => "PASS",
            Some(false) => "FAIL",
            None => "SKIP",
        };
        kprintln!("[ERRORS] {} {}", word, name);
    }
    kprintln!("[ERRORS] passed={} of {} skipped={}", passed, cases.len(), skipped);
    passed + skipped == cases.len()
}
