//! virtio-scsi requests and the SCSI commands the driver uses. Mirrors
//! `specs/lean4/RunuxSpec/VirtioScsi.lean`.

/// `reqLen`: LUN, tag, attributes and a 32-byte CDB.
pub const REQ_LEN: usize = 51;
/// `respLen`: residual, status, response and 96 bytes of sense data.
pub const RESP_LEN: usize = 108;
pub const INQUIRY_LEN: usize = 36;
pub const CAPACITY_LEN: usize = 8;

/// Offsets inside the response.
pub const RESIDUAL_AT: usize = 4;
pub const STATUS_AT: usize = 10;
pub const RESPONSE_AT: usize = 11;

/// SCSI status of a command that wants its sense data read, as after a reset.
pub const CHECK_CONDITION: u8 = 2;

pub const TEST_UNIT_READY: [u8; 10] = [0; 10];
pub const INQUIRY: [u8; 10] = [0x12, 0, 0, 0, INQUIRY_LEN as u8, 0, 0, 0, 0, 0];
pub const READ_CAPACITY: [u8; 10] = [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// READ(10) or WRITE(10) of one block.
pub fn rw10(write: bool, lba: u32) -> [u8; 10] {
    let a = lba.to_be_bytes();
    [if write { 0x2A } else { 0x28 }, 0, a[0], a[1], a[2], a[3], 0, 0, 1, 0]
}

/// The request header addressing `target`, LUN 0.
pub fn request(target: u8, cdb: [u8; 10]) -> [u8; REQ_LEN] {
    let mut r = [0; REQ_LEN];
    r[..4].copy_from_slice(&lun_bytes(target, 0));
    r[19..29].copy_from_slice(&cdb);
    r
}

/// `lunBytes`: single-level LUN in flat space form, for `lun < 16384`.
pub fn lun_bytes(target: u8, lun: u16) -> [u8; 4] {
    [1, target, 0x40 | ((lun >> 8) as u8 & 0x3F), lun as u8]
}

/// `capacity`: blocks on the disk from READ CAPACITY(10) data. Refuses disks
/// that need the 16-byte command and block sizes other than 512.
pub fn capacity(data: [u8; CAPACITY_LEN]) -> Option<u64> {
    let last = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let block = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    (last < u32::MAX && block == 512).then(|| u64::from(last) + 1)
}

/// `accepted`: the transport and the target both succeeded, in full.
pub fn accepted(response: u8, status: u8, residual: u32) -> bool {
    response == 0 && status == 0 && residual == 0
}

/// `writeAllowed`: only a disk carrying the test magic is ever written.
pub fn write_allowed(test_magic: bool, capacity: u64, sector: u64, count: u64) -> bool {
    test_magic && crate::virtio::blk_in_range(capacity, sector, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_carry_address_and_command() {
        let r = request(3, rw10(false, 0x0102_0304));
        assert_eq!(r[..4], [1, 3, 0x40, 0]);
        assert_eq!(r[19..29], [0x28, 0, 1, 2, 3, 4, 0, 0, 1, 0]);
        assert_eq!(rw10(true, 7)[0], 0x2A);
        assert_eq!(lun_bytes(1, 0x0102), [1, 1, 0x41, 2]);
    }

    #[test]
    fn capacity_and_responses_are_checked() {
        assert_eq!(capacity([0, 0, 7, 0xFF, 0, 0, 2, 0]), Some(2048));
        assert_eq!(capacity([0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 2, 0]), None);
        assert_eq!(capacity([0, 0, 7, 0xFF, 0, 0, 16, 0]), None);
        assert!(accepted(0, 0, 0));
        assert!(!accepted(3, 0, 0) && !accepted(0, 2, 0) && !accepted(0, 0, 1));
    }

    #[test]
    fn a_disk_without_the_magic_is_never_written() {
        for sector in [0, 1, 34, 2047, 2048, u64::MAX] {
            assert!(!write_allowed(false, 2048, sector, 1));
        }
        assert!(write_allowed(true, 2048, 2047, 1));
        assert!(!write_allowed(true, 2048, 2048, 1));
    }
}
