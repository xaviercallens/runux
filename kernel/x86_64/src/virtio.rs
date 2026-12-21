// Virtio over PCI, polled: device discovery, the modern (1.x, memory BAR) and
// legacy (0.9.5, I/O BAR) transports, split virtqueues, one block request path
// and raw network frames. Bookkeeping and checks live in `kcore::virtio`
// (host-tested); this file touches the hardware.
use crate::{cpu, frames, paging, port};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};
use driver_pci_access::{pci_config_read32, pci_config_write32};
use driver_pci_core::{PciAddress, PciDeviceInfo, VIRTIO_VENDOR_ID};
use kcore::virtio as logic;

/// Transitional and modern device ids.
pub const BLOCK_IDS: [u16; 2] = [0x1001, 0x1042];
pub const NET_IDS: [u16; 2] = [0x1000, 0x1041];
pub const SCSI_IDS: [u16; 2] = [0x1004, 0x1048];

const QUEUE: usize = 8;
const PCD: u64 = 1 << 4;
const DESC_NEXT: u16 = 1;
const DESC_WRITE: u16 = 2;
const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FEATURES_OK: u8 = 8;
/// Upper bound on any wait for the device, in TSC cycles (seconds).
const TIMEOUT: u64 = 4_000_000_000;

#[derive(Clone, Copy, Debug)]
pub enum Error {
    /// Neither a modern nor a legacy virtio interface.
    NoInterface,
    BadBar,
    Refused,
    NoQueue,
    NoMemory,
    Timeout,
    BadCompletion,
    OutOfRange,
    DeviceStatus,
    /// The disk does not carry the test magic.
    WriteProtected,
    /// No SCSI target answered.
    NoDisk,
}

/// Call `f` for every virtio function whose device id is in `ids`, until it
/// returns a value.
pub fn find_map<R>(ids: [u16; 2], mut f: impl FnMut(PciAddress) -> Option<R>) -> Option<R> {
    let blank = PciDeviceInfo {
        address: PciAddress { bus: 0, device: 0, function: 0 },
        vendor_id: 0,
        device_id: 0,
        class: 0,
        subclass: 0,
        header_type: 0,
        multi_function: false,
    };
    let mut devices = [blank; driver_pci_probe::MAX_ENUMERATED_DEVICES];
    // SAFETY: CPL0 with full port access; the buffer is the required size.
    let n = unsafe { driver_pci_probe::pci_enumerate(&driver_pci_access::HardwareIo, &mut devices) };
    devices[..n]
        .iter()
        .filter(|d| d.vendor_id == VIRTIO_VENDOR_ID && ids.contains(&d.device_id))
        .find_map(|d| f(d.address))
}

fn config_read(a: PciAddress, offset: u8) -> u32 {
    // SAFETY: CPL0; reading configuration space of an enumerated function.
    unsafe { pci_config_read32(a.bus, a.device, a.function, offset) }
}

/// Log what each virtio function offers: ids, revision, BAR0 and the
/// capability list as `id/type` pairs, which decides the transport.
pub fn log_functions() {
    let mut seen = |a: PciAddress| {
        let id = config_read(a, 0x00);
        let status_caps = config_read(a, 0x04) & (1 << 20) != 0;
        kprint!(
            "[PCI] virtio {:02x}:{:02x}.{} device={:04x} rev={} bar0={:#x} caps:",
            a.bus, a.device, a.function, id >> 16, config_read(a, 0x08) & 0xFF, config_read(a, 0x10)
        );
        let mut at = if status_caps { (config_read(a, 0x34) & 0xFC) as u8 } else { 0 };
        for _ in 0..48 {
            if at < 0x40 {
                break;
            }
            let head = config_read(a, at);
            kprint!(" {:#04x}/{}", head & 0xFF, head >> 24);
            at = ((head >> 8) & 0xFC) as u8;
        }
        kprintln!("");
        None::<()>
    };
    for id in (0x1000..0x1006).chain(0x1041..0x1049) {
        find_map([id, id], &mut seen);
    }
}

/// Physical address of memory BAR `bar`.
fn bar_address(a: PciAddress, bar: u8) -> Result<u64, Error> {
    let low = config_read(a, 0x10 + 4 * bar);
    if low & 1 != 0 {
        return Err(Error::BadBar);
    }
    let mut addr = u64::from(low & !0xF);
    if low & 0b110 == 0b100 {
        if bar >= 5 {
            return Err(Error::BadBar);
        }
        addr |= u64::from(config_read(a, 0x14 + 4 * bar)) << 32;
    }
    if addr == 0 {
        return Err(Error::BadBar);
    }
    Ok(addr)
}

/// A mapped window of device registers.
#[derive(Clone, Copy)]
struct Mmio {
    base: u64,
    len: usize,
}

impl Mmio {
    fn map(a: PciAddress, r: logic::Region) -> Result<Self, Error> {
        let base = bar_address(a, r.bar)?.checked_add(u64::from(r.offset)).ok_or(Error::BadBar)?;
        // Device memory lies above the identity-mapped first GiB.
        let flags = paging::WRITABLE | paging::NO_EXECUTE | PCD;
        if base < 1 << 30 || !paging::ensure_identity(base, u64::from(r.length), flags) {
            return Err(Error::BadBar);
        }
        Ok(Self { base, len: r.length as usize })
    }

    fn at<T>(&self, offset: usize) -> *mut T {
        assert!(offset + size_of::<T>() <= self.len && offset % align_of::<T>() == 0);
        (self.base as usize + offset) as *mut T
    }

    fn read<T: Copy>(&self, offset: usize) -> T {
        // SAFETY: `at` checks bounds and alignment inside the mapped window,
        // and registers are only accessed with volatile operations.
        unsafe { read_volatile(self.at::<T>(offset)) }
    }

    fn write<T: Copy>(&self, offset: usize, value: T) {
        // SAFETY: as for `read`.
        unsafe { write_volatile(self.at::<T>(offset), value) }
    }
}

/// Zeroed, identity-mapped, physically contiguous frames the device may access.
#[derive(Clone, Copy)]
pub struct Dma {
    pub addr: u64,
    pages: usize,
}

impl Dma {
    pub fn new(pages: usize) -> Result<Self, Error> {
        let addr = match pages {
            1 => frames::alloc(),
            n => frames::alloc_contiguous(n),
        }
        .ok_or(Error::NoMemory)?;
        // SAFETY: freshly allocated, contiguous, identity-mapped frames with no
        // other user, `pages * 4096` bytes long.
        unsafe { core::ptr::write_bytes(addr as *mut u8, 0, pages * 4096) };
        Ok(Self { addr, pages })
    }

    /// `N` single frames, or none: a partial allocation is given back.
    pub fn many<const N: usize>() -> Result<[Self; N], Error> {
        let mut all = [Self { addr: 0, pages: 0 }; N];
        for i in 0..N {
            match Self::new(1) {
                Ok(dma) => all[i] = dma,
                Err(e) => {
                    all[..i].iter().for_each(|d| d.free());
                    return Err(e);
                }
            }
        }
        Ok(all)
    }

    fn free(self) {
        (0..self.pages as u64).for_each(|i| frames::free(self.addr + i * 4096));
    }

    fn at<T>(&self, offset: usize) -> *mut T {
        assert!(offset + size_of::<T>() <= self.pages * 4096 && offset % align_of::<T>() == 0);
        (self.addr as usize + offset) as *mut T
    }

    pub fn put<T: Copy>(&self, offset: usize, value: T) {
        // SAFETY: in bounds and aligned (checked by `at`) inside frames this
        // value owns; volatile because the device also accesses them.
        unsafe { write_volatile(self.at::<T>(offset), value) }
    }

    pub fn get<T: Copy>(&self, offset: usize) -> T {
        // SAFETY: as for `put`; the frames were zeroed, so they are initialised.
        unsafe { read_volatile(self.at::<T>(offset)) }
    }

    pub fn fill(&self, offset: usize, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            self.put(offset + i, b);
        }
    }

    pub fn copy_to(&self, offset: usize, out: &mut [u8]) {
        for (i, b) in out.iter_mut().enumerate() {
            *b = self.get(offset + i);
        }
    }
}

/// How the driver tells the device that a queue has new entries.
#[derive(Clone, Copy)]
enum Notify {
    Mmio(Mmio, usize),
    Port(u16),
}

pub struct Queue {
    ring: Dma,
    layout: logic::QueueLayout,
    /// Ring entries. The driver only ever uses `QUEUE` descriptors of them.
    size: u16,
    ids: logic::Descriptors<QUEUE>,
    next_avail: u16,
    last_used: u16,
    index: u16,
    notify: Notify,
}

/// One buffer of a chain: physical address, length, device-writable.
pub type Buf = (u64, u32, bool);

impl Queue {
    fn new(size: u16, index: u16, notify: Notify) -> Result<Self, Error> {
        let layout = logic::queue_layout(size);
        let ring = Dma::new(layout.pages)?;
        // VIRTQ_AVAIL_F_NO_INTERRUPT: completions are polled.
        ring.put::<u16>(layout.avail, 1);
        Ok(Self { ring, layout, size, ids: logic::Descriptors::new(), next_avail: 0, last_used: 0, index, notify })
    }

    /// Publish a chain; returns its head id. Buffers must be frames the driver
    /// does not touch again until the chain is returned.
    pub fn submit(&mut self, bufs: &[Buf]) -> Option<u16> {
        let mut ids = [0u16; QUEUE];
        let ids = ids.get_mut(..bufs.len())?;
        let head = self.ids.take(ids)?;
        for (i, &(addr, len, writable)) in bufs.iter().enumerate() {
            let at = usize::from(ids[i]) * 16;
            let next = ids.get(i + 1).copied();
            let flags = if writable { DESC_WRITE } else { 0 } | if next.is_some() { DESC_NEXT } else { 0 };
            self.ring.put::<u64>(at, addr);
            self.ring.put::<u32>(at + 8, len);
            self.ring.put::<u16>(at + 12, flags);
            self.ring.put::<u16>(at + 14, next.unwrap_or(0));
        }
        let slot = usize::from(self.next_avail % self.size);
        self.ring.put::<u16>(self.layout.avail + 4 + 2 * slot, head);
        self.next_avail = self.next_avail.wrapping_add(1);
        // The entries must be visible before the index, and the index before
        // the notification.
        fence(Ordering::SeqCst);
        self.ring.put::<u16>(self.layout.avail + 2, self.next_avail);
        fence(Ordering::SeqCst);
        match self.notify {
            Notify::Mmio(window, offset) => window.write::<u16>(offset, self.index),
            Notify::Port(at) => port::outw(at, self.index),
        }
        Some(head)
    }

    /// The next returned chain as (head id, bytes written), if any.
    fn poll(&mut self) -> Result<Option<(u16, u32)>, Error> {
        if logic::pending(self.ring.get::<u16>(self.layout.used + 2), self.last_used) == 0 {
            return Ok(None);
        }
        // Read the entry only after the index that covers it.
        fence(Ordering::SeqCst);
        let at = self.layout.used + 4 + 8 * usize::from(self.last_used % self.size);
        let head = self.ids.reclaim(self.ring.get::<u32>(at)).ok_or(Error::BadCompletion)?;
        self.last_used = self.last_used.wrapping_add(1);
        Ok(Some((head, self.ring.get::<u32>(at + 4))))
    }

    /// No chain is outstanding: every descriptor is back with the driver.
    pub fn idle(&self) -> bool {
        self.ids.free_count() == QUEUE
    }

    pub fn wait(&mut self) -> Result<(u16, u32), Error> {
        let start = cpu::rdtsc();
        loop {
            if let Some(done) = self.poll()? {
                return Ok(done);
            }
            if cpu::rdtsc().wrapping_sub(start) > TIMEOUT {
                return Err(Error::Timeout);
            }
            core::hint::spin_loop();
        }
    }
}

// Legacy registers, as offsets from the I/O BAR (MSI-X disabled).
const L_FEATURES: u16 = 0x00;
const L_GUEST_FEATURES: u16 = 0x04;
const L_QUEUE_PFN: u16 = 0x08;
const L_QUEUE_SIZE: u16 = 0x0C;
const L_QUEUE_SELECT: u16 = 0x0E;
const L_QUEUE_NOTIFY: u16 = 0x10;
const L_STATUS: u16 = 0x12;
const L_CONFIG: u16 = 0x14;

#[derive(Clone, Copy)]
enum Transport {
    Modern { common: Mmio, notify: Mmio, multiplier: u32, config: Mmio },
    Legacy { io: u16 },
}

/// The I/O base of a legacy or transitional function: revision 0, a
/// transitional device id and an I/O-port BAR0.
fn legacy_io(a: PciAddress) -> Option<u16> {
    let id = config_read(a, 0x00);
    let bar = config_read(a, 0x10);
    let transitional = id as u16 == VIRTIO_VENDOR_ID && (0x1000..=0x103F).contains(&(id >> 16));
    (transitional && config_read(a, 0x08) & 0xFF == 0 && bar & 1 == 1)
        .then(|| u16::try_from(bar & !3).ok())
        .flatten()
        .filter(|&io| io != 0)
}

/// Turn MSI-X off: with it on, a legacy device moves its configuration space.
fn disable_msix(a: PciAddress) {
    if config_read(a, 0x04) & (1 << 20) == 0 {
        return;
    }
    let mut at = (config_read(a, 0x34) & 0xFC) as u8;
    for _ in 0..48 {
        if at < 0x40 {
            break;
        }
        let head = config_read(a, at);
        if head & 0xFF == 0x11 {
            // SAFETY: CPL0; clears the enable bit of this function's MSI-X
            // capability, which no driver here uses.
            unsafe { pci_config_write32(a.bus, a.device, a.function, at, head & !(1 << 31)) };
        }
        at = ((head >> 8) & 0xFC) as u8;
    }
}

pub struct Device {
    transport: Transport,
}

impl Device {
    /// Reset the device and negotiate `features`, plus `VIRTIO_F_VERSION_1` on
    /// the modern interface, which is preferred when the device offers both.
    pub fn open(a: PciAddress, features: u32) -> Result<Self, Error> {
        let layout = logic::find_layout(|o| config_read(a, o));
        let legacy = if layout.is_none() { legacy_io(a) } else { None };
        if layout.is_none() && legacy.is_none() {
            return Err(Error::NoInterface);
        }
        // I/O and memory decoding and bus mastering on, legacy interrupt off.
        let command = (config_read(a, 0x04) & 0xFFFF) | 0b111 | (1 << 10);
        // SAFETY: CPL0; sets only those command bits of a virtio function that
        // no other driver uses. The status half is written as zero: no effect.
        unsafe { pci_config_write32(a.bus, a.device, a.function, 0x04, command) };
        let transport = match (layout, legacy) {
            (Some(l), _) => Transport::Modern {
                common: Mmio::map(a, l.common)?,
                notify: Mmio::map(a, l.notify)?,
                multiplier: l.notify_multiplier,
                config: Mmio::map(a, l.device)?,
            },
            (None, Some(io)) => {
                disable_msix(a);
                Transport::Legacy { io }
            }
            (None, None) => return Err(Error::NoInterface),
        };
        let d = Self { transport };
        d.reset()?;
        d.set_status(ACKNOWLEDGE);
        d.set_status(ACKNOWLEDGE | DRIVER);
        d.negotiate(features)?;
        Ok(d)
    }

    fn negotiate(&self, features: u32) -> Result<(), Error> {
        match self.transport {
            Transport::Modern { common, .. } => {
                // Feature bit 32 (VERSION_1) is bit 0 of word 1.
                for (word, wanted) in [(0u32, features), (1, 1)] {
                    common.write::<u32>(0x00, word);
                    if common.read::<u32>(0x04) & wanted != wanted {
                        return Err(Error::Refused);
                    }
                    common.write::<u32>(0x08, word);
                    common.write::<u32>(0x0C, wanted);
                }
                self.set_status(ACKNOWLEDGE | DRIVER | FEATURES_OK);
                if self.status() & FEATURES_OK == 0 {
                    return Err(Error::Refused);
                }
            }
            Transport::Legacy { io } => {
                if port::inl(io + L_FEATURES) & features != features {
                    return Err(Error::Refused);
                }
                port::outl(io + L_GUEST_FEATURES, features);
            }
        }
        Ok(())
    }

    pub fn modern(&self) -> bool {
        matches!(self.transport, Transport::Modern { .. })
    }

    fn status(&self) -> u8 {
        match self.transport {
            Transport::Modern { common, .. } => common.read::<u8>(0x14),
            Transport::Legacy { io } => port::inb(io + L_STATUS),
        }
    }

    fn set_status(&self, value: u8) {
        match self.transport {
            Transport::Modern { common, .. } => common.write::<u8>(0x14, value),
            Transport::Legacy { io } => port::outb(io + L_STATUS, value),
        }
    }

    /// A byte of the device-specific configuration.
    pub fn config(&self, offset: usize) -> u8 {
        match self.transport {
            Transport::Modern { config, .. } => config.read::<u8>(offset),
            Transport::Legacy { io } => port::inb(io + L_CONFIG + offset as u16),
        }
    }

    pub fn config32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(core::array::from_fn(|i| self.config(offset + i)))
    }

    /// Stops all device DMA; returns once the device confirms.
    fn reset(&self) -> Result<(), Error> {
        self.set_status(0);
        let start = cpu::rdtsc();
        while self.status() != 0 {
            if cpu::rdtsc().wrapping_sub(start) > TIMEOUT {
                return Err(Error::Timeout);
            }
        }
        Ok(())
    }

    pub fn queue(&self, index: u16) -> Result<Queue, Error> {
        match self.transport {
            Transport::Modern { common: c, notify, multiplier, .. } => {
                c.write::<u16>(0x16, index);
                if !logic::queue_size_ok(QUEUE as u16, c.read::<u16>(0x18)) {
                    return Err(Error::NoQueue);
                }
                c.write::<u16>(0x18, QUEUE as u16);
                let at = usize::from(c.read::<u16>(0x1E)) * multiplier as usize;
                if at + 2 > notify.len {
                    return Err(Error::NoQueue);
                }
                let q = Queue::new(QUEUE as u16, index, Notify::Mmio(notify, at))?;
                let rings = [0, q.layout.avail, q.layout.used].map(|o| q.ring.addr + o as u64);
                for (reg, addr) in [0x20, 0x28, 0x30].into_iter().zip(rings) {
                    c.write::<u32>(reg, addr as u32);
                    c.write::<u32>(reg + 4, (addr >> 32) as u32);
                }
                c.write::<u16>(0x1C, 1);
                Ok(q)
            }
            Transport::Legacy { io } => {
                port::outw(io + L_QUEUE_SELECT, index);
                // The size is the device's choice and fixes the ring layout.
                let size = port::inw(io + L_QUEUE_SIZE);
                if !logic::queue_size_ok(QUEUE as u16, size) {
                    return Err(Error::NoQueue);
                }
                let q = Queue::new(size, index, Notify::Port(io + L_QUEUE_NOTIFY))?;
                // Frames lie in the first GiB, so the frame number fits.
                port::outl(io + L_QUEUE_PFN, (q.ring.addr / 4096) as u32);
                Ok(q)
            }
        }
    }

    pub fn start(&self) {
        let features_ok = if self.modern() { FEATURES_OK } else { 0 };
        self.set_status(ACKNOWLEDGE | DRIVER | features_ok | DRIVER_OK);
    }

    /// Reset, then return the frames. A device that does not confirm the reset
    /// may still write to them, so they are then left allocated.
    pub fn close(&self, queues: &[&Queue], buffers: &[Dma]) {
        if self.reset().is_ok() {
            queues.iter().for_each(|q| q.ring.free());
            buffers.iter().for_each(|d| d.free());
        }
    }
}

// Offsets inside the block driver's buffer frames: header at 0, status byte at
// 16; data occupies a second frame.
const STATUS: usize = 16;

pub struct Block {
    device: Device,
    queue: Queue,
    control: Dma,
    data: Dma,
    pub capacity: u64,
}

impl Block {
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, 0)?;
        let queue = device.queue(0)?;
        let [control, data] = Dma::many().inspect_err(|_| device.close(&[&queue], &[]))?;
        let low = device.config32(0);
        let capacity = u64::from(device.config32(4)) << 32 | u64::from(low);
        device.start();
        Ok(Self { device, queue, control, data, capacity })
    }

    fn chain(&self, write: bool) -> [Buf; 3] {
        [
            (self.control.addr, 16, false),
            (self.data.addr, logic::SECTOR as u32, !write),
            (self.control.addr + STATUS as u64, 1, true),
        ]
    }

    /// Transfer one sector between the disk and the driver's data frame.
    fn transfer(&mut self, write: bool, sector: u64) -> Result<(), Error> {
        if !logic::blk_in_range(self.capacity, sector, 1) {
            return Err(Error::OutOfRange);
        }
        self.control.put::<u32>(0, u32::from(write));
        self.control.put::<u32>(4, 0);
        self.control.put::<u64>(8, sector);
        self.control.put::<u8>(STATUS, 0xFF);
        let chain = self.chain(write);
        let head = self.queue.submit(&chain).ok_or(Error::NoQueue)?;
        let (done, _) = self.queue.wait()?;
        let status = self.control.get::<u8>(STATUS);
        if done != head {
            return Err(Error::BadCompletion);
        }
        if status != 0 {
            kprintln!("[INFO] virtio-blk: status byte {}", status);
            return Err(Error::DeviceStatus);
        }
        Ok(())
    }

    pub fn read(&mut self, sector: u64, out: &mut [u8; logic::SECTOR]) -> Result<(), Error> {
        // Poison the frame so a device that writes nothing cannot pass.
        for i in 0..logic::SECTOR {
            self.data.put::<u8>(i, 0xAA);
        }
        self.transfer(false, sector)?;
        for (i, b) in out.iter_mut().enumerate() {
            *b = self.data.get(i);
        }
        Ok(())
    }

    pub fn write(&mut self, sector: u64, bytes: &[u8; logic::SECTOR]) -> Result<(), Error> {
        for (i, &b) in bytes.iter().enumerate() {
            self.data.put(i, b);
        }
        self.transfer(true, sector)
    }

    /// Submit read requests for sector 0 without collecting them until the
    /// queue refuses one, then collect all. Returns how many were accepted.
    /// All of them share one buffer, so the data is meaningless; the status of
    /// the device is checked by the requests that follow.
    pub fn fill_queue(&mut self) -> Result<usize, Error> {
        self.control.put::<u32>(0, 0);
        self.control.put::<u32>(4, 0);
        self.control.put::<u64>(8, 0);
        let chain = self.chain(false);
        let mut n = 0;
        while self.queue.submit(&chain).is_some() {
            n += 1;
        }
        for _ in 0..n {
            self.queue.wait()?;
        }
        Ok(n)
    }

    pub fn free_descriptors(&self) -> (usize, usize) {
        (self.queue.ids.free_count(), QUEUE)
    }

    pub fn close(self) {
        self.device.close(&[&self.queue], &[self.control, self.data]);
    }
}

const RX_BUFFERS: usize = 4;
const RX_SIZE: usize = 2048;
/// `VIRTIO_NET_F_MAC`.
const NET_MAC: u32 = 1 << 5;

pub struct Net {
    device: Device,
    rx: Queue,
    tx: Queue,
    buffers: [Dma; RX_BUFFERS],
    heads: [u16; RX_BUFFERS],
    send_buffer: Dma,
    pub mac: [u8; 6],
}

impl Net {
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, NET_MAC)?;
        let rx = device.queue(0)?;
        let tx = device.queue(1).inspect_err(|_| device.close(&[&rx], &[]))?;
        let pages: [Dma; RX_BUFFERS + 1] = Dma::many().inspect_err(|_| device.close(&[&rx, &tx], &[]))?;
        let mut buffers = [pages[0]; RX_BUFFERS];
        buffers.copy_from_slice(&pages[..RX_BUFFERS]);
        let mac = core::array::from_fn(|i| device.config(i));
        let mut net = Self { device, rx, tx, buffers, heads: [0; RX_BUFFERS], send_buffer: pages[RX_BUFFERS], mac };
        net.device.start();
        for i in 0..RX_BUFFERS {
            net.post(i)?;
        }
        Ok(net)
    }

    fn post(&mut self, i: usize) -> Result<(), Error> {
        let at = self.buffers[i].addr;
        let header = logic::net_hdr(self.device.modern());
        // A legacy device wants the header in a descriptor of its own.
        let split = [(at, header as u32, true), (at + header as u64, (RX_SIZE - header) as u32, true)];
        let whole = [(at, RX_SIZE as u32, true)];
        let chain: &[Buf] = if self.device.modern() { &whole } else { &split };
        self.heads[i] = self.rx.submit(chain).ok_or(Error::NoQueue)?;
        Ok(())
    }

    pub fn modern(&self) -> bool {
        self.device.modern()
    }

    /// Send one Ethernet frame (at most 1514 bytes) and wait until the device
    /// has taken it.
    pub fn send(&mut self, frame: &[u8]) -> Result<(), Error> {
        if frame.len() > 1514 {
            return Err(Error::OutOfRange);
        }
        // A zeroed header: no checksum or segmentation offload.
        let header = logic::net_hdr(self.device.modern());
        self.send_buffer.fill(0, &[0; 12][..header]);
        self.send_buffer.fill(header, frame);
        let chain = [
            (self.send_buffer.addr, header as u32, false),
            (self.send_buffer.addr + header as u64, frame.len() as u32, false),
        ];
        let head = self.tx.submit(&chain).ok_or(Error::NoQueue)?;
        if self.tx.wait()?.0 != head {
            return Err(Error::BadCompletion);
        }
        Ok(())
    }

    /// A received frame if one is waiting, without blocking.
    pub fn try_receive(&mut self, out: &mut [u8; RX_SIZE]) -> Result<Option<usize>, Error> {
        match self.rx.poll()? {
            Some((head, used)) => self.take(head, used, out).map(Some),
            None => Ok(None),
        }
    }

    /// The next received frame, copied into `out`; returns its length.
    pub fn receive(&mut self, out: &mut [u8; RX_SIZE]) -> Result<usize, Error> {
        let (head, used) = self.rx.wait()?;
        self.take(head, used, out)
    }

    fn take(&mut self, head: u16, used: u32, out: &mut [u8; RX_SIZE]) -> Result<usize, Error> {
        let i = self.heads.iter().position(|&h| h == head).ok_or(Error::BadCompletion)?;
        let len = logic::rx_payload(self.device.modern(), RX_SIZE, used).ok_or(Error::BadCompletion)?;
        self.buffers[i].copy_to(logic::net_hdr(self.device.modern()), &mut out[..len]);
        self.post(i)?;
        Ok(len)
    }

    pub fn close(self) {
        let mut pages = [self.send_buffer; RX_BUFFERS + 1];
        pages[..RX_BUFFERS].copy_from_slice(&self.buffers);
        self.device.close(&[&self.rx, &self.tx], &pages);
    }
}
