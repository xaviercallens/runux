// C50: the firmware's ACPI tables are found, validated and walked.
use crate::{acpi, mb2, port, smp};
use kcore::acpi as tables;

/// The CPU count QEMU was started with, from its fw_cfg device. `None` on
/// other machines. This is independent of the ACPI tables.
fn qemu_cpu_count() -> Option<usize> {
    let read = |key: u16, out: &mut [u8]| {
        port::outw(0x510, key);
        for b in out {
            *b = port::inb(0x511);
        }
    };
    let mut signature = [0u8; 4];
    read(0x0000, &mut signature);
    if &signature != b"QEMU" {
        return None;
    }
    let mut count = [0u8; 2];
    read(0x0005, &mut count);
    Some(usize::from(u16::from_le_bytes(count)))
}

/// A copy of the real RSDP with any one byte changed must be refused.
fn corruption_detected() -> bool {
    let Some(rsdp) = mb2::rsdp() else {
        return false;
    };
    let len = if rsdp.len() >= tables::RSDP_V2 && rsdp[15] >= 2 { tables::RSDP_V2 } else { tables::RSDP_V1 };
    let mut copy = [0u8; tables::RSDP_V2];
    copy[..len].copy_from_slice(&rsdp[..len]);
    tables::rsdp_valid(&copy[..len])
        && (0..len).all(|i| {
            let mut bad = copy;
            bad[i] ^= 0x40;
            !tables::rsdp_valid(&bad[..len])
        })
}

pub fn acpi_table_parsing() -> bool {
    let info = match acpi::discover() {
        Ok(info) => info,
        Err(e) => {
            kprintln!("[INFO] acpi: {:?}", e);
            return false;
        }
    };
    let ids = info.cpu_ids();
    let expected = qemu_cpu_count();
    kprintln!("[INFO] acpi: cpus={:?} lapic={:#x} qemu_cpus={:?}", ids, info.lapic_base, expected);
    let distinct = ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id));
    corruption_detected()
        && ids.contains(&smp::current_apic_id())
        && distinct
        && expected.is_none_or(|n| n == ids.len())
}
