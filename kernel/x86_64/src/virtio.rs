// Virtio 1.x over PCI, polled: device discovery, split virtqueues, one block
// request path and raw network frames. Bookkeeping and checks live in
// `kcore::virtio` (host-tested); this file touches the hardware.
use crate::{cpu, frames, paging};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};
use driver_pci_access::{pci_config_read32, pci_config_write32};
use driver_pci_core::{PciAddress, PciDeviceInfo, VIRTIO_VENDOR_ID};
use kcore::virtio as logic;

/// Transitional and modern device ids.
pub const BLOCK_IDS: [u16; 2] = [0x1001, 0x1042];
pub const NET_IDS: [u16; 2] = [0x1000, 0x1041];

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
    NoModernInterface,
    BadBar,
    Refused,
    NoQueue,
    NoMemory,
    Timeout,
    BadCompletion,
    OutOfRange,
    DeviceStatus,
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

/// A zeroed, identity-mapped frame the device may access.
#[derive(Clone, Copy)]
pub struct Page(u64);

impl Page {
    fn new() -> Result<Self, Error> {
        let addr = frames::alloc().ok_or(Error::NoMemory)?;
        // SAFETY: a freshly allocated, identity-mapped frame with no other user.
        unsafe { core::ptr::write_bytes(addr as *mut u8, 0, 4096) };
        Ok(Self(addr))
    }

    /// `N` frames, or none: a partial allocation is given back.
    fn many<const N: usize>() -> Result<[Self; N], Error> {
        let mut pages = [Self(0); N];
        for i in 0..N {
            match Self::new() {
                Ok(page) => pages[i] = page,
                Err(e) => {
                    pages[..i].iter().for_each(|p| frames::free(p.0));
                    return Err(e);
                }
            }
        }
        Ok(pages)
    }

    fn put<T: Copy>(&self, offset: usize, value: T) {
        assert!(offset + size_of::<T>() <= 4096 && offset % align_of::<T>() == 0);
        // SAFETY: in bounds and aligned (asserted) inside a frame this value
        // owns; volatile because the device also accesses it.
        unsafe { write_volatile((self.0 as usize + offset) as *mut T, value) }
    }

    fn get<T: Copy>(&self, offset: usize) -> T {
        assert!(offset + size_of::<T>() <= 4096 && offset % align_of::<T>() == 0);
        // SAFETY: as for `put`; the frame was zeroed, so it is initialised.
        unsafe { read_volatile((self.0 as usize + offset) as *const T) }
    }
}

struct Queue {
    desc: Page,
    avail: Page,
    used: Page,
    ids: logic::Descriptors<QUEUE>,
    next_avail: u16,
    last_used: u16,
    index: u16,
    notify_at: usize,
}

/// One buffer of a chain: physical address, length, device-writable.
type Buf = (u64, u32, bool);

impl Queue {
    /// Publish a chain; returns its head id. Buffers must be frames the driver
    /// does not touch again until the chain is returned.
    fn submit(&mut self, notify: Mmio, bufs: &[Buf]) -> Option<u16> {
        let mut ids = [0u16; QUEUE];
        let ids = ids.get_mut(..bufs.len())?;
        let head = self.ids.take(ids)?;
        for (i, &(addr, len, writable)) in bufs.iter().enumerate() {
            let at = usize::from(ids[i]) * 16;
            let next = ids.get(i + 1).copied();
            let flags = if writable { DESC_WRITE } else { 0 } | if next.is_some() { DESC_NEXT } else { 0 };
            self.desc.put::<u64>(at, addr);
            self.desc.put::<u32>(at + 8, len);
            self.desc.put::<u16>(at + 12, flags);
            self.desc.put::<u16>(at + 14, next.unwrap_or(0));
        }
        self.avail.put::<u16>(4 + 2 * (usize::from(self.next_avail) % QUEUE), head);
        self.next_avail = self.next_avail.wrapping_add(1);
        // The entries must be visible before the index, and the index before
        // the notification.
        fence(Ordering::SeqCst);
        self.avail.put::<u16>(2, self.next_avail);
        fence(Ordering::SeqCst);
        notify.write::<u16>(self.notify_at, self.index);
        Some(head)
    }

    /// The next returned chain as (head id, bytes written), if any.
    fn poll(&mut self) -> Result<Option<(u16, u32)>, Error> {
        if logic::pending(self.used.get::<u16>(2), self.last_used) == 0 {
            return Ok(None);
        }
        // Read the entry only after the index that covers it.
        fence(Ordering::SeqCst);
        let at = 4 + 8 * (usize::from(self.last_used) % QUEUE);
        let head = self.ids.reclaim(self.used.get::<u32>(at)).ok_or(Error::BadCompletion)?;
        self.last_used = self.last_used.wrapping_add(1);
        Ok(Some((head, self.used.get::<u32>(at + 4))))
    }

    fn wait(&mut self) -> Result<(u16, u32), Error> {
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

struct Device {
    common: Mmio,
    notify: Mmio,
    multiplier: u32,
    config: Mmio,
}

impl Device {
    /// Reset the device and negotiate `VIRTIO_F_VERSION_1` plus `features`.
    fn open(a: PciAddress, features: u32) -> Result<Self, Error> {
        let layout = logic::find_layout(|o| config_read(a, o)).ok_or(Error::NoModernInterface)?;
        // Memory decoding and bus mastering on, legacy interrupt line off.
        let command = (config_read(a, 0x04) & 0xFFFF) | 0b110 | (1 << 10);
        // SAFETY: CPL0; sets only those command bits of a virtio function that
        // no other driver uses. The status half is written as zero: no effect.
        unsafe { pci_config_write32(a.bus, a.device, a.function, 0x04, command) };
        let d = Self {
            common: Mmio::map(a, layout.common)?,
            notify: Mmio::map(a, layout.notify)?,
            multiplier: layout.notify_multiplier,
            config: Mmio::map(a, layout.device)?,
        };
        d.reset()?;
        d.common.write::<u8>(0x14, ACKNOWLEDGE);
        d.common.write::<u8>(0x14, ACKNOWLEDGE | DRIVER);
        // Feature bit 32 (VERSION_1) is bit 0 of word 1.
        for (word, wanted) in [(0u32, features), (1, 1)] {
            d.common.write::<u32>(0x00, word);
            if d.common.read::<u32>(0x04) & wanted != wanted {
                return Err(Error::Refused);
            }
            d.common.write::<u32>(0x08, word);
            d.common.write::<u32>(0x0C, wanted);
        }
        let status = ACKNOWLEDGE | DRIVER | FEATURES_OK;
        d.common.write::<u8>(0x14, status);
        if d.common.read::<u8>(0x14) & FEATURES_OK == 0 {
            return Err(Error::Refused);
        }
        Ok(d)
    }

    /// Stops all device DMA; returns once the device confirms.
    fn reset(&self) -> Result<(), Error> {
        self.common.write::<u8>(0x14, 0);
        let start = cpu::rdtsc();
        while self.common.read::<u8>(0x14) != 0 {
            if cpu::rdtsc().wrapping_sub(start) > TIMEOUT {
                return Err(Error::Timeout);
            }
        }
        Ok(())
    }

    fn queue(&self, index: u16) -> Result<Queue, Error> {
        let c = self.common;
        c.write::<u16>(0x16, index);
        let max = c.read::<u16>(0x18);
        if usize::from(max) < QUEUE {
            return Err(Error::NoQueue);
        }
        c.write::<u16>(0x18, QUEUE as u16);
        let notify_at = usize::from(c.read::<u16>(0x1E)) * self.multiplier as usize;
        if notify_at + 2 > self.notify.len {
            return Err(Error::NoQueue);
        }
        let [desc, avail, used] = Page::many()?;
        // VIRTQ_AVAIL_F_NO_INTERRUPT: completions are polled.
        avail.put::<u16>(0, 1);
        for (reg, page) in [(0x20, desc), (0x28, avail), (0x30, used)] {
            c.write::<u32>(reg, page.0 as u32);
            c.write::<u32>(reg + 4, (page.0 >> 32) as u32);
        }
        c.write::<u16>(0x1C, 1);
        Ok(Queue { desc, avail, used, ids: logic::Descriptors::new(), next_avail: 0, last_used: 0, index, notify_at })
    }

    fn start(&self) {
        self.common.write::<u8>(0x14, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK);
    }

    /// Reset, then return the frames. A device that does not confirm the reset
    /// may still write to them, so they are then left allocated.
    fn close(&self, queues: &[&Queue], buffers: &[Page]) {
        if self.reset().is_ok() {
            for q in queues {
                for p in [q.desc, q.avail, q.used] {
                    frames::free(p.0);
                }
            }
            buffers.iter().for_each(|p| frames::free(p.0));
        }
    }
}

// Offsets inside the block driver's buffer frames: header at 0, status byte at
// 16; data occupies a second frame.
const STATUS: usize = 16;

pub struct Block {
    device: Device,
    queue: Queue,
    control: Page,
    data: Page,
    pub capacity: u64,
}

impl Block {
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, 0)?;
        let queue = device.queue(0)?;
        let [control, data] = Page::many().inspect_err(|_| device.close(&[&queue], &[]))?;
        let low = device.config.read::<u32>(0);
        let capacity = u64::from(device.config.read::<u32>(4)) << 32 | u64::from(low);
        device.start();
        Ok(Self { device, queue, control, data, capacity })
    }

    fn chain(&self, write: bool) -> [Buf; 3] {
        [
            (self.control.0, 16, false),
            (self.data.0, logic::SECTOR as u32, !write),
            (self.control.0 + STATUS as u64, 1, true),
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
        let head = self.queue.submit(self.device.notify, &chain).ok_or(Error::NoQueue)?;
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
        while self.queue.submit(self.device.notify, &chain).is_some() {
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
    buffers: [Page; RX_BUFFERS],
    heads: [u16; RX_BUFFERS],
    send_buffer: Page,
    pub mac: [u8; 6],
}

impl Net {
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, NET_MAC)?;
        let rx = device.queue(0)?;
        let tx = device.queue(1).inspect_err(|_| device.close(&[&rx], &[]))?;
        let pages: [Page; RX_BUFFERS + 1] = Page::many().inspect_err(|_| device.close(&[&rx, &tx], &[]))?;
        let mut buffers = [Page(0); RX_BUFFERS];
        buffers.copy_from_slice(&pages[..RX_BUFFERS]);
        let mac = core::array::from_fn(|i| device.config.read::<u8>(i));
        let mut net = Self { device, rx, tx, buffers, heads: [0; RX_BUFFERS], send_buffer: pages[RX_BUFFERS], mac };
        net.device.start();
        for i in 0..RX_BUFFERS {
            net.post(i)?;
        }
        Ok(net)
    }

    fn post(&mut self, i: usize) -> Result<(), Error> {
        let buf = [(self.buffers[i].0, RX_SIZE as u32, true)];
        self.heads[i] = self.rx.submit(self.device.notify, &buf).ok_or(Error::NoQueue)?;
        Ok(())
    }

    /// Send one Ethernet frame (at most 1514 bytes) and wait until the device
    /// has taken it.
    pub fn send(&mut self, frame: &[u8]) -> Result<(), Error> {
        if frame.len() > 1514 {
            return Err(Error::OutOfRange);
        }
        // A zeroed header: no checksum or segmentation offload.
        for i in 0..logic::NET_HDR {
            self.send_buffer.put::<u8>(i, 0);
        }
        for (i, &b) in frame.iter().enumerate() {
            self.send_buffer.put(logic::NET_HDR + i, b);
        }
        let chain = [
            (self.send_buffer.0, logic::NET_HDR as u32, false),
            (self.send_buffer.0 + logic::NET_HDR as u64, frame.len() as u32, false),
        ];
        let head = self.tx.submit(self.device.notify, &chain).ok_or(Error::NoQueue)?;
        if self.tx.wait()?.0 != head {
            return Err(Error::BadCompletion);
        }
        Ok(())
    }

    /// The next received frame, copied into `out`; returns its length.
    pub fn receive(&mut self, out: &mut [u8; RX_SIZE]) -> Result<usize, Error> {
        let (head, used) = self.rx.wait()?;
        let i = self.heads.iter().position(|&h| h == head).ok_or(Error::BadCompletion)?;
        let len = logic::rx_payload(RX_SIZE, used).ok_or(Error::BadCompletion)?;
        for (k, b) in out[..len].iter_mut().enumerate() {
            *b = self.buffers[i].get(logic::NET_HDR + k);
        }
        self.post(i)?;
        Ok(len)
    }

    pub fn close(self) {
        let mut pages = [self.send_buffer; RX_BUFFERS + 1];
        pages[..RX_BUFFERS].copy_from_slice(&self.buffers);
        self.device.close(&[&self.rx, &self.tx], &pages);
    }
}
