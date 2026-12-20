// virtio-scsi, one request at a time on the first disk found. The disk may be
// the boot disk, so writes stay refused until `unlock_writes` has seen the test
// magic in sector 0. Encoding and checks live in `kcore::scsi` (host-tested).
use crate::virtio::{Buf, Device, Dma, Error, Queue};
use driver_pci_core::PciAddress;
use kcore::scsi as logic;
use kcore::virtio::{blk_in_range, SECTOR};

// Offsets in the control frame: the request at 0, the response after it.
const RESPONSE: usize = 512;
/// Queue 0 is control, 1 events, 2 the first request queue.
const REQUEST_QUEUE: u16 = 2;
/// Targets probed; Compute Engine's boot disk is target 1.
const TARGETS: u8 = 8;

/// The data phase of a command: none, bytes to the device or bytes from it.
#[derive(Clone, Copy)]
enum Data {
    None,
    In(usize),
    Out(usize),
}

pub struct Scsi {
    device: Device,
    queue: Queue,
    control: Dma,
    data: Dma,
    target: u8,
    writable: bool,
    pub capacity: u64,
}

impl Scsi {
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, 0)?;
        let queue = device.queue(REQUEST_QUEUE)?;
        let [control, data] = Dma::many().inspect_err(|_| device.close(&[&queue], &[]))?;
        device.start();
        let mut disk = Self { device, queue, control, data, target: 0, writable: false, capacity: 0 };
        match disk.find_disk() {
            Ok(()) => Ok(disk),
            Err(e) => {
                disk.close();
                Err(e)
            }
        }
    }

    /// Select the first target that answers and read its size.
    fn find_disk(&mut self) -> Result<(), Error> {
        for target in 0..TARGETS {
            self.target = target;
            // After a reset a target first reports a unit attention.
            let mut ready = false;
            for _ in 0..4 {
                let (response, status, _) = self.command(logic::TEST_UNIT_READY, Data::None)?;
                ready = response == 0 && status == 0;
                if response != 0 || status != logic::CHECK_CONDITION {
                    break;
                }
            }
            if ready {
                self.execute(logic::READ_CAPACITY, Data::In(logic::CAPACITY_LEN))?;
                let mut data = [0; logic::CAPACITY_LEN];
                self.data.copy_to(0, &mut data);
                self.capacity = logic::capacity(data).ok_or(Error::NoDisk)?;
                return Ok(());
            }
        }
        Err(Error::NoDisk)
    }

    /// Run one command and return (response, status, residual).
    fn command(&mut self, cdb: [u8; 10], data: Data) -> Result<(u8, u8, u32), Error> {
        self.control.fill(0, &logic::request(self.target, cdb));
        // Poison the verdict so a device that writes nothing cannot pass.
        self.control.fill(RESPONSE, &[0xFF; logic::RESP_LEN]);
        let request: Buf = (self.control.addr, logic::REQ_LEN as u32, false);
        let response: Buf = (self.control.addr + RESPONSE as u64, logic::RESP_LEN as u32, true);
        // Device-readable buffers come first.
        let (chain, n) = match data {
            Data::None => ([request, response, response], 2),
            Data::In(len) => ([request, response, (self.data.addr, len as u32, true)], 3),
            Data::Out(len) => ([request, (self.data.addr, len as u32, false), response], 3),
        };
        let head = self.queue.submit(&chain[..n]).ok_or(Error::NoQueue)?;
        if self.queue.wait()?.0 != head {
            return Err(Error::BadCompletion);
        }
        Ok((
            self.control.get::<u8>(RESPONSE + logic::RESPONSE_AT),
            self.control.get::<u8>(RESPONSE + logic::STATUS_AT),
            self.control.get::<u32>(RESPONSE + logic::RESIDUAL_AT),
        ))
    }

    /// A command that must succeed with all of its data transferred.
    fn execute(&mut self, cdb: [u8; 10], data: Data) -> Result<(), Error> {
        let (response, status, residual) = self.command(cdb, data)?;
        if !logic::accepted(response, status, residual) {
            kprintln!("[INFO] virtio-scsi: response={} status={} residual={}", response, status, residual);
            return Err(Error::DeviceStatus);
        }
        Ok(())
    }

    fn read_into(&mut self, cdb: [u8; 10], out: &mut [u8]) -> Result<(), Error> {
        self.data.fill(0, &[0xAA; SECTOR][..out.len()]);
        self.execute(cdb, Data::In(out.len()))?;
        self.data.copy_to(0, out);
        Ok(())
    }

    /// The device's identification data; no access to the medium.
    pub fn inquiry(&mut self, out: &mut [u8; logic::INQUIRY_LEN]) -> Result<(), Error> {
        self.read_into(logic::INQUIRY, out)
    }

    fn lba(&self, sector: u64) -> Result<u32, Error> {
        // `capacity` came from a 32-bit field, so an admitted sector fits.
        if !blk_in_range(self.capacity, sector, 1) {
            return Err(Error::OutOfRange);
        }
        u32::try_from(sector).map_err(|_| Error::OutOfRange)
    }

    pub fn read(&mut self, sector: u64, out: &mut [u8; SECTOR]) -> Result<(), Error> {
        let lba = self.lba(sector)?;
        self.read_into(logic::rw10(false, lba), out)
    }

    /// Allow writing if sector 0 starts with `magic`; returns whether it does.
    pub fn unlock_writes(&mut self, magic: &[u8]) -> Result<bool, Error> {
        let mut sector = [0; SECTOR];
        self.read(0, &mut sector)?;
        self.writable = sector.starts_with(magic);
        Ok(self.writable)
    }

    pub fn write(&mut self, sector: u64, bytes: &[u8; SECTOR]) -> Result<(), Error> {
        if !self.writable {
            return Err(Error::WriteProtected);
        }
        if !logic::write_allowed(self.writable, self.capacity, sector, 1) {
            return Err(Error::OutOfRange);
        }
        let lba = self.lba(sector)?;
        self.data.fill(0, bytes);
        self.execute(logic::rw10(true, lba), Data::Out(SECTOR))
    }

    pub fn close(self) {
        self.device.close(&[&self.queue], &[self.control, self.data]);
    }
}
