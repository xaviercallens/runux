// SPDX-License-Identifier: GPL-2.0-only
//! virtio-gpu control requests and the checks on the device's answers
//! (virtio 1.2, section 5.7). Only what the driver uses so far:
//! `VIRTIO_GPU_CMD_GET_DISPLAY_INFO`, with a fence.

/// `struct virtio_gpu_ctrl_hdr`: type, flags, fence id, context id, ring index
/// and padding.
pub const CTRL_HDR: usize = 24;
pub const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
pub const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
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
    let kind = le32(resp, 0);
    if kind != RESP_OK_DISPLAY_INFO {
        return Err(Reject::Type(kind));
    }
    let id = u64::from(le32(resp, 8)) | u64::from(le32(resp, 12)) << 32;
    if le32(resp, 4) & FLAG_FENCE == 0 || id != fence {
        return Err(Reject::Fence(id));
    }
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

    #[test]
    fn scanout_count_is_bounded() {
        assert_eq!(scanouts_ok(0), None);
        assert_eq!(scanouts_ok(1), Some(1));
        assert_eq!(scanouts_ok(16), Some(16));
        assert_eq!(scanouts_ok(17), None);
        assert_eq!(scanouts_ok(u32::MAX), None);
    }
}
