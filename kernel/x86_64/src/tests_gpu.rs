// SPDX-License-Identifier: GPL-2.0-only
// G5, first step: GET_DISPLAY_INFO from a virtio-gpu device. Outside the scored
// catalogue, like the network test: it needs `-device virtio-gpu-pci`.
use crate::frames;
use crate::virtio_gpu::Gpu;

/// Two fenced requests: each answer must carry its own fence id, both must
/// agree, scanout 0 must be enabled with a non-empty size, every descriptor
/// must come back, and closing must return every frame. `None`: no device.
pub fn virtio_gpu_display_info() -> Option<bool> {
    let free = frames::free_count();
    let mut gpu = match Gpu::find()? {
        Ok(gpu) => gpu,
        Err(e) => {
            kprintln!("[INFO] virtio-gpu: open failed: {:?}", e);
            return Some(false);
        }
    };
    let first = gpu.display_info(1);
    let second = gpu.display_info(0x1_0000_0002);
    let idle = gpu.idle();
    let scanouts = gpu.scanouts;
    gpu.close();
    let returned = frames::free_count() == free;
    let (first, second) = match (first, second) {
        (Ok(a), Ok(b)) => (a, b),
        (a, b) => {
            kprintln!("[INFO] virtio-gpu: GET_DISPLAY_INFO failed: {:?} {:?}", a.err(), b.err());
            return Some(false);
        }
    };
    let s = first[0];
    let enabled = first[..scanouts].iter().filter(|s| s.enabled).count();
    kprintln!(
        "[GPU] virtio-gpu: scanouts={} enabled={} scanout0={}x{}+{}+{} enabled={} fences=2 idle={} frames_returned={}",
        scanouts, enabled, s.width, s.height, s.x, s.y, s.enabled, idle, returned
    );
    Some(first == second && s.enabled && s.width > 0 && s.height > 0 && idle && returned)
}
