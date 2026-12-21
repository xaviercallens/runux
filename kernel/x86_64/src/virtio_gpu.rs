// SPDX-License-Identifier: GPL-2.0-only
// virtio-gpu (G5, first step): discovery, feature negotiation, the control
// queue and fenced GET_DISPLAY_INFO, polled. The transport is the kernel's own
// virtio code (`virtio.rs`); request encoding and answer checks live in
// `kcore::virtio_gpu` (host-tested).
use crate::virtio::{self, Device, Dma, Error, Queue};
use driver_pci_core::{PciAddress, VIRTIO_GPU_DEVICE_ID};
use kcore::virtio_gpu as logic;

/// Queue 0 carries control requests, queue 1 cursor updates (unused).
const CONTROL_QUEUE: u16 = 0;
/// Offset of the answer in the request frame; the request header is at 0.
const ANSWER: usize = 512;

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

    pub fn idle(&self) -> bool {
        self.control.idle()
    }

    pub fn close(self) {
        self.device.close(&[&self.control], &[self.frame]);
    }
}
