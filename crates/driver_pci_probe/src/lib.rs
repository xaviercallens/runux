#![no_std]
#![warn(clippy::pedantic)]
#![deny(clippy::all)]
//! PCI device probing
//!
//! This module implements driver_pci_probe functionality for the Rust Linux Mini Kernel.
//! Based on Linux kernel drivers/pci

use core::ffi::c_int;
use driver_pci_core::{PciAddress, PciConfigBackend, PciDeviceInfo, SafePciDevice};
use kernel_types::{ensures, requires};


#[no_mangle]
pub static DRIVER_PCI_PROBE_INITIALIZED: bool = false;

/// Probe a PCI device
///
/// # Panics
/// Panics if the device is null.
#[no_mangle]
pub extern "C" fn pci_probe_device(dev: &SafePciDevice) -> c_int {
    requires!(!dev.as_ptr().is_null(), "Device pointer must not be null");

    // Mock implementation of probe -- see pci_enumerate below for the
    // real bus walk; this C ABI entry point still does nothing real
    // and is not yet wired to it (SafePciDevice has no bus/device/
    // function fields to probe against -- see driver_pci_access's note
    // on the same limitation).

    ensures!(true, "Probe successful");
    0
}

/// Maximum devices a single [`pci_enumerate`] call can record. No
/// allocator is available in this `#![no_std]` context, so the result
/// is a fixed-size buffer rather than a growable `Vec`; 64 covers any
/// QEMU machine and most real systems' visible root-complex devices.
pub const MAX_ENUMERATED_DEVICES: usize = 64;

/// Real PCI bus enumeration via Configuration Mechanism #1 (see
/// `driver_pci_access`): walks every bus/device/function combination,
/// reads the vendor ID first (0xFFFF means "no device present" and is
/// skipped), and for anything present reads the rest of the header
/// (device ID, class, subclass, header type) into a `PciDeviceInfo`.
///
/// This does not use ACPI MCFG / ECAM, so on real multi-segment
/// hardware it only sees devices reachable through the legacy
/// mechanism -- true for a standard single-segment x86_64 desktop or
/// server root complex, including QEMU's `q35`/`i440fx` machines, but
/// not guaranteed on more exotic topologies. It also does a flat scan
/// of all 256 buses rather than recursively walking PCI-PCI bridges
/// (as Linux's real `pci_scan_bus` does) -- valid because Mechanism #1
/// addresses bus numbers directly, but slower and unable to discover
/// bus numbers a BIOS/firmware assigned non-contiguously behind a
/// bridge that itself sits on an unscanned bus. Good enough to find
/// every device on a flat single-bus QEMU machine; a real multi-bridge
/// system needs the recursive walk as follow-up work.
///
/// Returns the number of devices found and written into `out`.
///
/// Generic over `B: PciConfigBackend` so the exact same bus-walk logic
/// can run against real hardware (`driver_pci_access::HardwareIo`) or
/// against a captured fixture in test code (see
/// `tests/replay_gce_tpu_v5e.rs`) -- monomorphized at compile time, no
/// `dyn`/`alloc` needed, so this remains callable from the `#![no_std]`
/// kernel boot path.
///
/// # Safety
/// Same preconditions as the backend's `read32`: for
/// `driver_pci_access::HardwareIo`, only valid on x86_64 with I/O-port
/// access permitted. A replay backend has no such precondition.
#[cfg(target_arch = "x86_64")]
pub unsafe fn pci_enumerate<B: PciConfigBackend>(backend: &B, out: &mut [PciDeviceInfo; MAX_ENUMERATED_DEVICES]) -> usize {
    let mut count = 0usize;

    for bus in 0..=255u16 {
        let bus = bus as u8;
        for device in 0..32u8 {
            let mut is_multi_function = true; // assume until function 0 says otherwise
            for function in 0..8u8 {
                if function > 0 && !is_multi_function {
                    // Function 0 reported this isn't a multi-function
                    // device; skip the remaining functions.
                    break;
                }

                let id_word = backend.read32(bus, device, function, 0x00);
                let vendor_id = (id_word & 0xFFFF) as u16;
                if vendor_id == 0xFFFF {
                    if function == 0 {
                        break; // No device at this device number at all.
                    }
                    continue;
                }
                let device_id = (id_word >> 16) as u16;

                let class_word = backend.read32(bus, device, function, 0x08);
                let subclass = ((class_word >> 16) & 0xFF) as u8;
                let class = ((class_word >> 24) & 0xFF) as u8;

                let htype_word = backend.read32(bus, device, function, 0x0C);
                let raw_header_type = ((htype_word >> 16) & 0xFF) as u8;
                let multi_function = raw_header_type & 0x80 != 0;
                let header_type = raw_header_type & 0x7F;

                if function == 0 {
                    is_multi_function = multi_function;
                }

                if count < MAX_ENUMERATED_DEVICES {
                    out[count] = PciDeviceInfo {
                        address: PciAddress { bus, device, function },
                        vendor_id,
                        device_id,
                        class,
                        subclass,
                        header_type,
                        multi_function,
                    };
                    count += 1;
                }
            }
        }
    }

    count
}


#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    /// Every slot of the first `devices` device numbers answers; function 0
    /// says whether the device has more than one function.
    struct Fake {
        devices: u8,
        multi: bool,
    }

    impl PciConfigBackend for Fake {
        unsafe fn read32(&self, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            match offset {
                _ if bus != 0 || device >= self.devices || function == 5 => u32::MAX,
                0x00 => u32::from(function) << 16 | 0x1234,
                0x08 => 0x0203_0000,
                _ => u32::from(self.multi) << 23 | 1 << 16,
            }
        }
    }

    fn scan(fake: &Fake) -> (usize, [PciDeviceInfo; MAX_ENUMERATED_DEVICES]) {
        let blank = PciDeviceInfo {
            address: PciAddress { bus: 0, device: 0, function: 0 },
            vendor_id: 0,
            device_id: 0,
            class: 0,
            subclass: 0,
            header_type: 0,
            multi_function: false,
        };
        let mut out = [blank; MAX_ENUMERATED_DEVICES];
        // SAFETY: the fake backend touches no hardware.
        let n = unsafe { pci_enumerate(fake, &mut out) };
        (n, out)
    }

    #[test]
    fn functions_are_probed_only_on_multi_function_devices() {
        let (n, out) = scan(&Fake { devices: 2, multi: false });
        assert_eq!(n, 2);
        assert_eq!((out[1].address.device, out[1].address.function), (1, 0));
        assert_eq!((out[0].vendor_id, out[0].class, out[0].subclass, out[0].header_type), (0x1234, 2, 3, 1));
        // A hole at function 5 does not end the scan of the later functions.
        let (n, out) = scan(&Fake { devices: 1, multi: true });
        assert_eq!(n, 7);
        assert_eq!((out[5].address.function, out[5].device_id, out[5].multi_function), (6, 6, true));
    }

    #[test]
    fn the_result_buffer_is_never_overrun() {
        let (n, out) = scan(&Fake { devices: 32, multi: true });
        assert_eq!(n, MAX_ENUMERATED_DEVICES);
        assert_ne!(out[MAX_ENUMERATED_DEVICES - 1].vendor_id, 0);
    }
}
