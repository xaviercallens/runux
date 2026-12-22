// SPDX-License-Identifier: GPL-2.0-only
// virtio-gpu (G5): discovery, feature negotiation, the control queue,
// fenced GET_DISPLAY_INFO and the 2D path (a guest-filled resource put on a
// scanout, transferred and flushed), polled. The transport is the kernel's own
// virtio code (`virtio.rs`); request encoding and answer checks live in
// `kcore::virtio_gpu` (host-tested).
use crate::virtio::{self, Device, Dma, Error, Queue};
use driver_pci_core::{PciAddress, VIRTIO_GPU_DEVICE_ID};
use kcore::virtio_gpu as logic;

/// Queue 0 carries control requests, queue 1 cursor updates (unused).
const CONTROL_QUEUE: u16 = 0;
/// Offset of the answer in the request frame; the request header is at 0.
const ANSWER: usize = 512;
/// Bytes of framebuffer per `virtio_gpu_mem_entry`: the backing is given to
/// the device as several entries so that the scatter list is exercised.
const BACKING_CHUNK: usize = 1 << 20;
/// Most entries that fit between the request and the answer.
const MAX_ENTRIES: usize = (ANSWER - logic::CTRL_HDR - 8) / logic::MEM_ENTRY;

pub struct Gpu {
    device: Device,
    control: Queue,
    frame: Dma,
    /// `num_scanouts` from the device configuration.
    pub scanouts: usize,
}

impl Gpu {
    /// The first virtio-gpu function, opened; `None` if there is none.
    pub fn find() -> Option<Result<Self, Error>> {
        virtio::find_map([VIRTIO_GPU_DEVICE_ID; 2], |a| Some(Self::open(a)))
    }

    /// Reset the device and negotiate `VIRTIO_F_VERSION_1` only (no 3D, no
    /// EDID): virtio-gpu has no legacy interface.
    pub fn open(a: PciAddress) -> Result<Self, Error> {
        let device = Device::open(a, 0)?;
        // Reset the device if the queue cannot be set up: nothing to free yet.
        let control = device.queue(CONTROL_QUEUE).inspect_err(|_| device.close(&[], &[]))?;
        let [frame] = Dma::many().inspect_err(|_| device.close(&[&control], &[]))?;
        let Some(scanouts) = logic::scanouts_ok(device.config32(logic::CONFIG_NUM_SCANOUTS)) else {
            device.close(&[&control], &[frame]);
            return Err(Error::OutOfRange);
        };
        device.start();
        Ok(Self { device, control, frame, scanouts })
    }

    /// Ask for the scanouts, fenced with `fence`, and wait for the answer.
    pub fn display_info(&mut self, fence: u64) -> Result<[logic::Scanout; logic::MAX_SCANOUTS], Error> {
        self.frame.fill(0, &logic::ctrl_hdr(logic::CMD_GET_DISPLAY_INFO, fence));
        // Poison the answer so a device that writes nothing cannot pass.
        self.frame.fill(ANSWER, &[0xAA; logic::DISPLAY_INFO_LEN]);
        let chain = [
            (self.frame.addr, logic::CTRL_HDR as u32, false),
            (self.frame.addr + ANSWER as u64, logic::DISPLAY_INFO_LEN as u32, true),
        ];
        let head = self.control.submit(&chain).ok_or(Error::NoQueue)?;
        let (done, used) = self.control.wait()?;
        if done != head {
            return Err(Error::BadCompletion);
        }
        let mut answer = [0u8; logic::DISPLAY_INFO_LEN];
        self.frame.copy_to(ANSWER, &mut answer);
        logic::parse_display_info(&answer, used, fence).map_err(|e| {
            kprintln!("[INFO] virtio-gpu: answer refused: {:?}", e);
            Error::DeviceStatus
        })
    }

    /// Send `req` followed by `tail` (the memory entries of ATTACH_BACKING)
    /// and wait for an answer without data, which must be `expect` and carry
    /// the request's fence.
    pub fn command(&mut self, req: &logic::Request, tail: &[u8], expect: u32) -> Result<(), Error> {
        let len = req.len + tail.len();
        if len > ANSWER {
            return Err(Error::OutOfRange);
        }
        self.frame.fill(0, req.as_slice());
        self.frame.fill(req.len, tail);
        self.frame.fill(ANSWER, &[0xAA; logic::CTRL_HDR]);
        let chain = [
            (self.frame.addr, len as u32, false),
            (self.frame.addr + ANSWER as u64, logic::CTRL_HDR as u32, true),
        ];
        let head = self.control.submit(&chain).ok_or(Error::NoQueue)?;
        let (done, used) = self.control.wait()?;
        if done != head {
            return Err(Error::BadCompletion);
        }
        let mut answer = [0u8; logic::CTRL_HDR];
        self.frame.copy_to(ANSWER, &mut answer);
        logic::parse_nodata(&answer, used, req.fence(), expect).map_err(|e| {
            kprintln!("[INFO] virtio-gpu: answer to command {:#x} refused: {:?}", req.kind(), e);
            Error::DeviceStatus
        })
    }

    /// Give `fb` to the device as the backing of `resource`, in entries of at
    /// most `BACKING_CHUNK` bytes. Returns the number of entries.
    pub fn attach_backing(&mut self, fence: u64, resource: u32, fb: &Dma, bytes: usize) -> Result<usize, Error> {
        let n = bytes.div_ceil(BACKING_CHUNK);
        if n == 0 || n > MAX_ENTRIES {
            return Err(Error::OutOfRange);
        }
        let mut tail = [0u8; MAX_ENTRIES * logic::MEM_ENTRY];
        for i in 0..n {
            let at = i * BACKING_CHUNK;
            let len = (bytes - at).min(BACKING_CHUNK) as u32;
            tail[i * logic::MEM_ENTRY..][..logic::MEM_ENTRY].copy_from_slice(&logic::mem_entry(fb.addr + at as u64, len));
        }
        let req = logic::attach_backing(fence, resource, n as u32);
        self.command(&req, &tail[..n * logic::MEM_ENTRY], logic::RESP_OK_NODATA)?;
        Ok(n)
    }

    pub fn idle(&self) -> bool {
        self.control.idle()
    }

    /// Reset the device, then free its frames and `fb`, a framebuffer it
    /// may have read.
    pub fn close(self, fb: Option<Dma>) {
        match fb {
            Some(fb) => self.device.close(&[&self.control], &[self.frame, fb]),
            None => self.device.close(&[&self.control], &[self.frame]),
        }
    }
}
