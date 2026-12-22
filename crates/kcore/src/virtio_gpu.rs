// SPDX-License-Identifier: GPL-2.0-only
//! virtio-gpu control requests and the checks on the device's answers
//! (virtio 1.2, section 5.7). Only what the driver uses so far:
//! `VIRTIO_GPU_CMD_GET_DISPLAY_INFO` and the 2D commands that put a
//! guest-filled framebuffer on a scanout (create, attach backing, set scanout,
//! transfer, flush, and the matching teardown), each with a fence.

/// `struct virtio_gpu_ctrl_hdr`: type, flags, fence id, context id, ring index
/// and padding.
pub const CTRL_HDR: usize = 24;
pub const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
pub const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
pub const CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
pub const CMD_RESOURCE_UNREF: u32 = 0x0102;
pub const CMD_SET_SCANOUT: u32 = 0x0103;
pub const CMD_RESOURCE_FLUSH: u32 = 0x0104;
pub const CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
pub const CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
pub const CMD_RESOURCE_DETACH_BACKING: u32 = 0x0107;
pub const RESP_OK_NODATA: u32 = 0x1100;
/// `VIRTIO_GPU_RESP_ERR_INVALID_RESOURCE_ID`.
pub const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
/// `VIRTIO_GPU_FORMAT_B8G8R8X8_UNORM`: bytes B, G, R, unused, in memory order.
pub const FORMAT_B8G8R8X8: u32 = 2;
/// Bytes per pixel of `FORMAT_B8G8R8X8`.
pub const BYTES_PER_PIXEL: usize = 4;
/// `struct virtio_gpu_mem_entry`: address, length, padding.
pub const MEM_ENTRY: usize = 16;
/// Longest request built here: `TRANSFER_TO_HOST_2D`.
pub const MAX_REQUEST: usize = CTRL_HDR + 32;
/// `VIRTIO_GPU_FLAG_FENCE`: the device answers only once the command is done,
/// and copies the fence id into the answer.
pub const FLAG_FENCE: u32 = 1;
/// `VIRTIO_GPU_MAX_SCANOUTS`.
pub const MAX_SCANOUTS: usize = 16;
/// One `virtio_gpu_display_one`: a rectangle, `enabled` and `flags`.
const DISPLAY_ONE: usize = 24;
/// `struct virtio_gpu_resp_display_info`.
pub const DISPLAY_INFO_LEN: usize = CTRL_HDR + MAX_SCANOUTS * DISPLAY_ONE;
/// Offset of `num_scanouts` in the device configuration.
pub const CONFIG_NUM_SCANOUTS: usize = 8;

/// The header of a control request of type `kind`, fenced with `fence`.
pub fn ctrl_hdr(kind: u32, fence: u64) -> [u8; CTRL_HDR] {
    let mut h = [0u8; CTRL_HDR];
    h[..4].copy_from_slice(&kind.to_le_bytes());
    h[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
    h[8..16].copy_from_slice(&fence.to_le_bytes());
    h
}

/// A rectangle in pixels: `struct virtio_gpu_rect`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A request: the bytes and how many of them are used.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub bytes: [u8; MAX_REQUEST],
    pub len: usize,
}

impl Request {
    fn new(kind: u32, fence: u64) -> Self {
        let mut bytes = [0u8; MAX_REQUEST];
        bytes[..CTRL_HDR].copy_from_slice(&ctrl_hdr(kind, fence));
        Self { bytes, len: CTRL_HDR }
    }

    fn u32(mut self, v: u32) -> Self {
        self.bytes[self.len..self.len + 4].copy_from_slice(&v.to_le_bytes());
        self.len += 4;
        self
    }

    fn u64(self, v: u64) -> Self {
        self.u32(v as u32).u32((v >> 32) as u32)
    }

    fn rect(self, r: Rect) -> Self {
        self.u32(r.x).u32(r.y).u32(r.width).u32(r.height)
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// The command type, from the header.
    pub fn kind(&self) -> u32 {
        le32(&self.bytes, 0)
    }

    /// The fence id, from the header.
    pub fn fence(&self) -> u64 {
        u64::from(le32(&self.bytes, 8)) | u64::from(le32(&self.bytes, 12)) << 32
    }
}

/// `VIRTIO_GPU_CMD_RESOURCE_CREATE_2D`: resource id, format, width, height.
pub fn resource_create_2d(fence: u64, resource: u32, format: u32, width: u32, height: u32) -> Request {
    Request::new(CMD_RESOURCE_CREATE_2D, fence).u32(resource).u32(format).u32(width).u32(height)
}

/// `VIRTIO_GPU_CMD_RESOURCE_UNREF`: resource id, padding.
pub fn resource_unref(fence: u64, resource: u32) -> Request {
    Request::new(CMD_RESOURCE_UNREF, fence).u32(resource).u32(0)
}

/// `VIRTIO_GPU_CMD_RESOURCE_ATTACH_BACKING`: resource id and the number of
/// `virtio_gpu_mem_entry` that follow the request (see `mem_entry`).
pub fn attach_backing(fence: u64, resource: u32, entries: u32) -> Request {
    Request::new(CMD_RESOURCE_ATTACH_BACKING, fence).u32(resource).u32(entries)
}

/// One `virtio_gpu_mem_entry`: guest physical address and length in bytes.
pub fn mem_entry(addr: u64, length: u32) -> [u8; MEM_ENTRY] {
    let mut e = [0u8; MEM_ENTRY];
    e[..8].copy_from_slice(&addr.to_le_bytes());
    e[8..12].copy_from_slice(&length.to_le_bytes());
    e
}

/// `VIRTIO_GPU_CMD_RESOURCE_DETACH_BACKING`: resource id, padding.
pub fn detach_backing(fence: u64, resource: u32) -> Request {
    Request::new(CMD_RESOURCE_DETACH_BACKING, fence).u32(resource).u32(0)
}

/// `VIRTIO_GPU_CMD_SET_SCANOUT`: rectangle, scanout id, resource id (0 turns
/// the scanout off).
pub fn set_scanout(fence: u64, r: Rect, scanout: u32, resource: u32) -> Request {
    Request::new(CMD_SET_SCANOUT, fence).rect(r).u32(scanout).u32(resource)
}

/// `VIRTIO_GPU_CMD_TRANSFER_TO_HOST_2D`: rectangle, byte offset of its first
/// pixel in the backing, resource id, padding.
pub fn transfer_to_host_2d(fence: u64, r: Rect, offset: u64, resource: u32) -> Request {
    Request::new(CMD_TRANSFER_TO_HOST_2D, fence).rect(r).u64(offset).u32(resource).u32(0)
}

/// `VIRTIO_GPU_CMD_RESOURCE_FLUSH`: rectangle, resource id, padding.
pub fn resource_flush(fence: u64, r: Rect, resource: u32) -> Request {
    Request::new(CMD_RESOURCE_FLUSH, fence).rect(r).u32(resource).u32(0)
}

/// Check the answer to a fenced command that returns no data: it must be
/// `expect` (`RESP_OK_NODATA`, or the error a deliberately bad request must
/// get), at least a header long, and carry the request's fence.
pub fn parse_nodata(resp: &[u8; CTRL_HDR], used: u32, fence: u64, expect: u32) -> Result<(), Reject> {
    if (used as usize) < CTRL_HDR {
        return Err(Reject::Short(used));
    }
    check_hdr(resp, fence, expect)
}

fn check_hdr(resp: &[u8], fence: u64, expect: u32) -> Result<(), Reject> {
    let kind = le32(resp, 0);
    if kind != expect {
        return Err(Reject::Type(kind));
    }
    let id = u64::from(le32(resp, 8)) | u64::from(le32(resp, 12)) << 32;
    if le32(resp, 4) & FLAG_FENCE == 0 || id != fence {
        return Err(Reject::Fence(id));
    }
    Ok(())
}

/// The test pattern at pixel (`x`, `y`) of a `width`-pixel-wide frame, as
/// (red, green, blue). Every channel depends on both coordinates, so a
/// transposed, shifted or mirrored copy does not match.
pub fn pattern(x: u32, y: u32, width: u32) -> [u8; 3] {
    let i = y.wrapping_mul(width).wrapping_add(x);
    let r = x.wrapping_mul(3) ^ y;
    let g = y.wrapping_mul(5).wrapping_add(x >> 2);
    let b = i.wrapping_mul(0x9E37_79B1) >> 24;
    [r as u8, g as u8, b as u8]
}

/// The pattern pixel in `FORMAT_B8G8R8X8` memory order.
pub fn pattern_bgrx(x: u32, y: u32, width: u32) -> [u8; BYTES_PER_PIXEL] {
    let [r, g, b] = pattern(x, y, width);
    [b, g, r, 0]
}

/// FNV-1a 64-bit offset basis; feed bytes with `fnv1a`.
pub const FNV_START: u64 = 0xCBF2_9CE4_8422_2325;

/// One FNV-1a step over `bytes`.
pub fn fnv1a(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
    }
    h
}

/// FNV-1a over a `FORMAT_B8G8R8X8` pixel taken as R, G, B: hashing a frame
/// pixel by pixel this way gives the hash of the body of a binary PPM (P6)
/// image of it, which is what QEMU's `screendump` writes.
pub fn fnv1a_bgrx_as_rgb(h: u64, px: [u8; BYTES_PER_PIXEL]) -> u64 {
    fnv1a(h, &[px[2], px[1], px[0]])
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scanout {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub enabled: bool,
    pub flags: u32,
}

/// Why an answer is refused.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// The device wrote fewer bytes than the answer needs.
    Short(u32),
    /// Not the expected response type (a `VIRTIO_GPU_RESP_ERR_*` code, or
    /// garbage).
    Type(u32),
    /// The fence flag is missing or the fence id is not the request's.
    Fence(u64),
    /// `enabled` is neither 0 nor 1.
    Enabled(u32),
}

/// Written out rather than derived: the kernel prints refusals, and
/// source-based coverage does not see derived code, so host tests could not
/// check what is printed.
impl core::fmt::Debug for Reject {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (what, value) = match *self {
            Reject::Short(n) => ("Short", u64::from(n)),
            Reject::Type(kind) => ("Type", u64::from(kind)),
            Reject::Fence(id) => ("Fence", id),
            Reject::Enabled(v) => ("Enabled", u64::from(v)),
        };
        write!(f, "{what}({value})")
    }
}

/// `num_scanouts` from the device configuration, if the specification allows
/// it (1 to 16).
pub fn scanouts_ok(n: u32) -> Option<usize> {
    let n = usize::try_from(n).ok()?;
    (1..=MAX_SCANOUTS).contains(&n).then_some(n)
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Check the answer to a fenced `GET_DISPLAY_INFO`. `used` is the length the
/// device reports having written and is not trusted beyond the buffer.
pub fn parse_display_info(
    resp: &[u8; DISPLAY_INFO_LEN],
    used: u32,
    fence: u64,
) -> Result<[Scanout; MAX_SCANOUTS], Reject> {
    if (used as usize) < DISPLAY_INFO_LEN {
        return Err(Reject::Short(used));
    }
    check_hdr(resp, fence, RESP_OK_DISPLAY_INFO)?;
    let mut out = [Scanout::default(); MAX_SCANOUTS];
    for (i, s) in out.iter_mut().enumerate() {
        let at = CTRL_HDR + i * DISPLAY_ONE;
        let enabled = le32(resp, at + 16);
        if enabled > 1 {
            return Err(Reject::Enabled(enabled));
        }
        *s = Scanout {
            x: le32(resp, at),
            y: le32(resp, at + 4),
            width: le32(resp, at + 8),
            height: le32(resp, at + 12),
            enabled: enabled == 1,
            flags: le32(resp, at + 20),
        };
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(fence: u64) -> [u8; DISPLAY_INFO_LEN] {
        let mut r = [0u8; DISPLAY_INFO_LEN];
        r[..4].copy_from_slice(&RESP_OK_DISPLAY_INFO.to_le_bytes());
        r[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
        r[8..16].copy_from_slice(&fence.to_le_bytes());
        let one = CTRL_HDR + DISPLAY_ONE;
        for (k, v) in [3u32, 4, 1024, 768, 1, 0].into_iter().enumerate() {
            r[one + 4 * k..one + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
        }
        r
    }

    #[test]
    fn request_header_layout() {
        let h = ctrl_hdr(CMD_GET_DISPLAY_INFO, 0x0102_0304_0506_0708);
        assert_eq!(&h[..8], &[0x00, 0x01, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&h[8..16], &[8, 7, 6, 5, 4, 3, 2, 1]);
        assert!(h[16..].iter().all(|&b| b == 0));
        assert_eq!(DISPLAY_INFO_LEN, 408);
    }

    #[test]
    fn display_info_is_decoded() {
        let s = parse_display_info(&answer(1 << 40 | 9), 408, 1 << 40 | 9).unwrap();
        assert_eq!(s[0], Scanout::default());
        assert_eq!(s[1], Scanout { x: 3, y: 4, width: 1024, height: 768, enabled: true, flags: 0 });
        assert!(s[2..].iter().all(|s| *s == Scanout::default()));
    }

    #[test]
    fn bad_answers_are_refused() {
        let good = answer(7);
        assert_eq!(parse_display_info(&good, 407, 7), Err(Reject::Short(407)));
        assert_eq!(parse_display_info(&good, 408, 8), Err(Reject::Fence(7)));
        let mut unfenced = good;
        unfenced[4] = 0;
        assert_eq!(parse_display_info(&unfenced, 408, 7), Err(Reject::Fence(7)));
        let mut error = good;
        // VIRTIO_GPU_RESP_ERR_UNSPEC.
        error[..4].copy_from_slice(&0x1200u32.to_le_bytes());
        assert_eq!(parse_display_info(&error, 408, 7), Err(Reject::Type(0x1200)));
        let mut odd = good;
        odd[CTRL_HDR + 5 * DISPLAY_ONE + 16] = 2;
        assert_eq!(parse_display_info(&odd, 408, 7), Err(Reject::Enabled(2)));
    }

    /// The kernel prints refusals and scanouts with `{:?}` when the test fails;
    /// each variant must name itself and carry its value.
    #[test]
    fn refusals_and_scanouts_are_printable() {
        for (r, want) in [
            (Reject::Short(1), "Short(1)"),
            (Reject::Type(2), "Type(2)"),
            (Reject::Fence(3), "Fence(3)"),
            (Reject::Enabled(4), "Enabled(4)"),
        ] {
            assert_eq!(format!("{r:?}"), want);
        }
        let s = Scanout { x: 1, y: 2, width: 3, height: 4, enabled: true, flags: 5 };
        assert_eq!(
            format!("{s:?}"),
            "Scanout { x: 1, y: 2, width: 3, height: 4, enabled: true, flags: 5 }"
        );
    }

    fn words(r: &Request) -> Vec<u32> {
        r.as_slice().chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
    }

    /// Each request is the header (type, fence flag, fence id, context 0,
    /// ring 0) followed by the fields of virtio 1.2, section 5.7.6.8, in
    /// order, at the size the specification gives.
    #[test]
    fn command_encodings() {
        let fence = 0x0000_0009_0000_0007u64;
        let hdr = |kind: u32| vec![kind, 1, 7, 9, 0, 0];
        let r = Rect { x: 1, y: 2, width: 1024, height: 768 };
        let cases: [(Request, &[u32]); 7] = [
            (resource_create_2d(fence, 5, FORMAT_B8G8R8X8, 1024, 768), &[0x101, 5, 2, 1024, 768]),
            (resource_unref(fence, 5), &[0x102, 5, 0]),
            (set_scanout(fence, r, 0, 5), &[0x103, 1, 2, 1024, 768, 0, 5]),
            (resource_flush(fence, r, 5), &[0x104, 1, 2, 1024, 768, 5, 0]),
            (transfer_to_host_2d(fence, r, 0x1_0000_0010, 5), &[0x105, 1, 2, 1024, 768, 0x10, 1, 5, 0]),
            (attach_backing(fence, 5, 3), &[0x106, 5, 3]),
            (detach_backing(fence, 5), &[0x107, 5, 0]),
        ];
        for (req, fields) in cases {
            let mut want = hdr(fields[0]);
            want.extend_from_slice(&fields[1..]);
            assert_eq!(words(&req), want);
            assert_eq!((req.kind(), req.fence()), (fields[0], fence));
            assert_eq!(req.len, CTRL_HDR + 4 * (fields.len() - 1));
        }
        assert_eq!(transfer_to_host_2d(0, r, 0, 1).len, MAX_REQUEST);
        assert_eq!(
            mem_entry(0x0102_0304_0506_0708, 0x0030_0000),
            [8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 0x30, 0, 0, 0, 0, 0]
        );
    }

    fn nodata(kind: u32, flags: u32, fence: u64) -> [u8; CTRL_HDR] {
        let mut a = [0u8; CTRL_HDR];
        a[..4].copy_from_slice(&kind.to_le_bytes());
        a[4..8].copy_from_slice(&flags.to_le_bytes());
        a[8..16].copy_from_slice(&fence.to_le_bytes());
        a
    }

    #[test]
    fn nodata_answers_are_checked() {
        let ok = nodata(RESP_OK_NODATA, FLAG_FENCE, 1 << 33 | 4);
        assert_eq!(parse_nodata(&ok, 24, 1 << 33 | 4, RESP_OK_NODATA), Ok(()));
        assert_eq!(parse_nodata(&ok, 23, 1 << 33 | 4, RESP_OK_NODATA), Err(Reject::Short(23)));
        assert_eq!(parse_nodata(&ok, 24, 4, RESP_OK_NODATA), Err(Reject::Fence(1 << 33 | 4)));
        let unfenced = nodata(RESP_OK_NODATA, 0, 4);
        assert_eq!(parse_nodata(&unfenced, 24, 4, RESP_OK_NODATA), Err(Reject::Fence(4)));
        let refused = nodata(RESP_ERR_INVALID_RESOURCE_ID, FLAG_FENCE, 6);
        assert_eq!(
            parse_nodata(&refused, 24, 6, RESP_OK_NODATA),
            Err(Reject::Type(RESP_ERR_INVALID_RESOURCE_ID))
        );
        // A deliberately bad request must get exactly the expected error.
        assert_eq!(parse_nodata(&refused, 24, 6, RESP_ERR_INVALID_RESOURCE_ID), Ok(()));
        assert_eq!(
            parse_nodata(&ok, 24, 1 << 33 | 4, RESP_ERR_INVALID_RESOURCE_ID),
            Err(Reject::Type(RESP_OK_NODATA))
        );
    }

    #[test]
    fn pattern_is_fixed_and_asymmetric() {
        assert_eq!(pattern(0, 0, 1024), [0, 0, 0]);
        // r = 3*10 ^ 20, g = 5*20 + 10/4, b = top byte of (20*1024+10) * 0x9E3779B1.
        let b = ((20u32 * 1024 + 10).wrapping_mul(0x9E37_79B1) >> 24) as u8;
        assert_eq!(pattern(10, 20, 1024), [30 ^ 20, 102, b]);
        assert_ne!(pattern(10, 20, 1024), pattern(20, 10, 1024));
        assert_ne!(pattern(1, 0, 1024), pattern(0, 1, 1024));
        assert_eq!(pattern_bgrx(10, 20, 1024), [b, 102, 30 ^ 20, 0]);
    }

    /// Computed by a separate Python implementation of `pattern` and FNV-1a.
    const FULL_FRAME_HASH: u64 = 0x14F1_BA2D_1EC2_EE38;

    /// The hash of the frame hashed pixel by pixel in BGRX order is the
    /// FNV-1a of its RGB bytes, i.e. of the body of a P6 PPM of it. The known
    /// value is the one the guest prints for a 1024x768 frame and the host
    /// script recomputes independently (scripts/virtio_gpu_screendump.sh).
    #[test]
    fn frame_hash_is_the_ppm_body_hash() {
        let (w, h) = (16u32, 4u32);
        let mut rgb = Vec::new();
        let mut guest = FNV_START;
        for y in 0..h {
            for x in 0..w {
                rgb.extend_from_slice(&pattern(x, y, w));
                guest = fnv1a_bgrx_as_rgb(guest, pattern_bgrx(x, y, w));
            }
        }
        assert_eq!(guest, fnv1a(FNV_START, &rgb));
        assert_eq!(fnv1a(FNV_START, b"a"), 0xAF63_DC4C_8601_EC8C);
        let mut full = FNV_START;
        for y in 0..768 {
            for x in 0..1024 {
                full = fnv1a_bgrx_as_rgb(full, pattern_bgrx(x, y, 1024));
            }
        }
        assert_eq!(full, FULL_FRAME_HASH);
    }

    #[test]
    fn scanout_count_is_bounded() {
        assert_eq!(scanouts_ok(0), None);
        assert_eq!(scanouts_ok(1), Some(1));
        assert_eq!(scanouts_ok(16), Some(16));
        assert_eq!(scanouts_ok(17), None);
        assert_eq!(scanouts_ok(u32::MAX), None);
    }
}
