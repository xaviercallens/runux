// COM1 16550 UART: console output and a loopback self-test.
use crate::port::{inb, outb};
use core::fmt;

pub const COM1: u16 = 0x3F8;
const LSR: u16 = COM1 + 5;
const LSR_DATA_READY: u8 = 1 << 0;
const LSR_THR_EMPTY: u8 = 1 << 5;
const LSR_TX_IDLE: u8 = 1 << 6;
const WAIT_LIMIT: u32 = 1_000_000;

/// 38400 baud, 8N1, FIFO enabled and cleared, interrupts masked.
/// Firmware can leave the UART in a state that garbles raw writes, so the
/// kernel programs it itself.
pub fn init() {
    outb(COM1 + 1, 0x00);
    outb(COM1 + 3, 0x80); // DLAB on
    outb(COM1, 0x03); // divisor low  (115200 / 3 = 38400)
    outb(COM1 + 1, 0x00); // divisor high
    outb(COM1 + 3, 0x03); // DLAB off, 8N1
    outb(COM1 + 2, 0xC7); // FIFO enable, clear, 14-byte threshold
    outb(COM1 + 4, 0x0B); // DTR, RTS, OUT2
}

/// Send one byte, waiting a bounded time for the transmit register to be
/// empty. A byte is dropped rather than hanging when no UART answers.
pub fn write_byte(byte: u8) {
    let mut spins = 0u32;
    while inb(LSR) & LSR_THR_EMPTY == 0 {
        spins += 1;
        if spins > WAIT_LIMIT {
            return;
        }
    }
    outb(COM1, byte);
}

/// Internal loopback (MCR bit 4): a byte written to THR must come back in RBR.
/// Returns true if the UART echoes the test byte.
pub fn loopback_selftest() -> bool {
    const TEST_BYTE: u8 = 0x5A;
    // Console bytes still in the transmit FIFO would be looped back and lost,
    // so let the transmitter drain, then discard anything already received.
    let mut spins = 0u32;
    while inb(LSR) & LSR_TX_IDLE == 0 && spins < WAIT_LIMIT {
        spins += 1;
    }
    outb(COM1 + 4, 0x10 | 0x0B);
    spins = 0;
    while inb(LSR) & LSR_DATA_READY != 0 && spins < 64 {
        inb(COM1);
        spins += 1;
    }
    spins = 0;
    while inb(LSR) & LSR_THR_EMPTY == 0 && spins < WAIT_LIMIT {
        spins += 1;
    }
    outb(COM1, TEST_BYTE);
    spins = 0;
    while inb(LSR) & LSR_DATA_READY == 0 && spins < WAIT_LIMIT {
        spins += 1;
    }
    let echoed = if inb(LSR) & LSR_DATA_READY != 0 { inb(COM1) } else { 0 };
    outb(COM1 + 4, 0x0B);
    echoed == TEST_BYTE
}

static LOG: crate::sync::Global<kcore::logring::LogRing<4096>> =
    crate::sync::Global::new(kcore::logring::LogRing::new());

/// Whether `needle` is in the retained console output.
pub fn log_contains(needle: &str) -> bool {
    let flags = crate::cpu::irq_save();
    // SAFETY: interrupts masked, single core.
    let found = unsafe { (*LOG.as_ptr()).contains(needle.as_bytes()) };
    crate::cpu::irq_restore(flags);
    found
}

/// `core::fmt` sink for the serial console.
pub struct Serial;

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            write_byte(byte);
        }
        let flags = crate::cpu::irq_save();
        // SAFETY: interrupts masked, single core.
        unsafe { (*LOG.as_ptr()).push(s.as_bytes()) };
        crate::cpu::irq_restore(flags);
        Ok(())
    }
}

#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => {{
        use core::fmt::Write as _;
        let _ = write!($crate::serial::Serial, $($arg)*);
    }};
}

#[macro_export]
macro_rules! kprintln {
    () => { $crate::kprint!("\n") };
    ($($arg:tt)*) => {{
        $crate::kprint!($($arg)*);
        $crate::kprint!("\n");
    }};
}
