// SPDX-License-Identifier: GPL-2.0-only
// G5: GET_DISPLAY_INFO and the 2D path of a virtio-gpu device. Outside the
// scored catalogue, like the network test: they need `-device virtio-gpu-pci`.
use crate::frames;
use crate::virtio::{Dma, Error};
use crate::virtio_gpu::Gpu;
use kcore::virtio_gpu as logic;
use kcore::virtio_gpu::{Rect, RESP_ERR_INVALID_RESOURCE_ID as BAD_ID, RESP_OK_NODATA as OK};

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
    gpu.close(None);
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

/// The resource the test creates; resource 2 never exists.
const RESOURCE: u32 = 1;

/// Fill `fb` with the test pattern, then hash what it holds, read back pixel
/// by pixel as R, G, B: the hash a P6 screendump of the scanout must have.
fn draw(fb: &Dma, width: u32, height: u32) -> u64 {
    for y in 0..height {
        for x in 0..width {
            let at = (y * width + x) as usize * logic::BYTES_PER_PIXEL;
            fb.put(at, u32::from_le_bytes(logic::pattern_bgrx(x, y, width)));
        }
    }
    (0..(width * height) as usize).fold(logic::FNV_START, |h, i| {
        let px = fb.get::<u32>(i * logic::BYTES_PER_PIXEL);
        logic::fnv1a_bgrx_as_rgb(h, px.to_le_bytes())
    })
}

/// Put the pattern on scanout 0 of a `width` x `height` display: create the
/// resource, attach `fb` as its backing, set the scanout, transfer and flush.
/// Every answer must be OK_NODATA with its fence, and a flush of a resource
/// that does not exist must be refused with ERR_INVALID_RESOURCE_ID (and
/// reported as an error when OK was expected). Returns
/// the number of backing entries.
fn show(gpu: &mut Gpu, fb: &Dma, width: u32, height: u32) -> Result<usize, (&'static str, Error)> {
    let all = Rect { x: 0, y: 0, width, height };
    let format = logic::FORMAT_B8G8R8X8;
    let bytes = (width * height) as usize * logic::BYTES_PER_PIXEL;
    gpu.command(&logic::resource_create_2d(0x20, RESOURCE, format, width, height), &[], OK)
        .map_err(|e| ("create", e))?;
    let entries = gpu.attach_backing(0x21, RESOURCE, fb, bytes).map_err(|e| ("attach", e))?;
    gpu.command(&logic::set_scanout(0x22, all, 0, RESOURCE), &[], OK).map_err(|e| ("scanout", e))?;
    gpu.command(&logic::transfer_to_host_2d(0x23, all, 0, RESOURCE), &[], OK).map_err(|e| ("transfer", e))?;
    gpu.command(&logic::resource_flush(0x24, all, RESOURCE), &[], OK).map_err(|e| ("flush", e))?;
    gpu.command(&logic::resource_flush(0x25, all, 2), &[], BAD_ID).map_err(|e| ("bad_flush", e))?;
    // The driver itself must not take that refusal for success, nor send an
    // empty scatter list.
    if !matches!(gpu.command(&logic::resource_flush(0x26, all, 2), &[], OK), Err(Error::DeviceStatus)) {
        return Err(("refusal_seen", Error::DeviceStatus));
    }
    if !matches!(gpu.attach_backing(0x27, RESOURCE, fb, 0), Err(Error::OutOfRange)) {
        return Err(("empty_backing_refused", Error::OutOfRange));
    }
    Ok(entries)
}

/// Turn the scanout off, detach the backing and drop the resource; a flush of
/// the dropped resource must then be refused.
fn tear_down(gpu: &mut Gpu, width: u32, height: u32) -> Result<(), (&'static str, Error)> {
    let all = Rect { x: 0, y: 0, width, height };
    let none = Rect { x: 0, y: 0, width: 0, height: 0 };
    gpu.command(&logic::set_scanout(0x30, none, 0, 0), &[], OK).map_err(|e| ("scanout_off", e))?;
    gpu.command(&logic::detach_backing(0x31, RESOURCE), &[], OK).map_err(|e| ("detach", e))?;
    gpu.command(&logic::resource_unref(0x32, RESOURCE), &[], OK).map_err(|e| ("unref", e))?;
    gpu.command(&logic::resource_flush(0x33, all, RESOURCE), &[], BAD_ID).map_err(|e| ("flush_after_unref", e))
}

/// The 2D path on scanout 0, at the size the device reports. With `hold`,
/// the frame is left on the scanout and the CPU halts for good, so that the
/// host can take a screendump (scripts/virtio_gpu_screendump.sh). `None`: no
/// device.
pub fn virtio_gpu_2d(hold: bool) -> Option<bool> {
    let free = frames::free_count();
    let mut gpu = match Gpu::find()? {
        Ok(gpu) => gpu,
        Err(e) => {
            kprintln!("[INFO] virtio-gpu: open failed: {:?}", e);
            return Some(false);
        }
    };
    // Scanout 0 must be usable, and its framebuffer must fit in memory.
    let setup = gpu.display_info(0x10).and_then(|s| {
        let s = s[0];
        if !s.enabled || s.width == 0 || s.height == 0 {
            return Err(Error::OutOfRange);
        }
        let bytes = (s.width * s.height) as usize * logic::BYTES_PER_PIXEL;
        Ok((s.width, s.height, Dma::new(bytes.div_ceil(frames::PAGE as usize))?))
    });
    let (w, h, fb) = match setup {
        Ok(v) => v,
        Err(e) => {
            kprintln!("[INFO] virtio-gpu 2d: no usable scanout 0 or framebuffer: {:?}", e);
            gpu.close(None);
            return Some(false);
        }
    };
    let hash = draw(&fb, w, h);
    let shown = show(&mut gpu, &fb, w, h);
    if let Ok(entries) = shown {
        kprintln!(
            "[GPU] virtio-gpu 2d: resource={} {}x{} format=B8G8R8X8 backing_entries={} create=ok attach=ok scanout=ok transfer=ok flush=ok bad_flush=refused frame_fnv1a={:#018x}",
            RESOURCE, w, h, entries, hash
        );
    }
    if hold && shown.is_ok() {
        kprintln!("[GPU] hold: frame on scanout 0, waiting for the host screendump");
        loop {
            // SAFETY: `hlt` takes no operands and touches no memory.
            unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        }
    }
    let down = shown.and_then(|_| tear_down(&mut gpu, w, h));
    let idle = gpu.idle();
    gpu.close(Some(fb));
    let returned = frames::free_count() == free;
    kprintln!(
        "[GPU] virtio-gpu 2d teardown (scanout off, detach, unref, flush of the dropped resource refused): ok={} idle={} frames_returned={} failed_step={:?}",
        down.is_ok(), idle, returned, down.err()
    );
    Some(down.is_ok() && idle && returned)
}
