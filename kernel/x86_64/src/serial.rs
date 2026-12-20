// COM1 16550 UART: console output and a loopback self-test.
use crate::port::{inb, outb};
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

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
    // Another CPU's console output must not enter the loopback.
    let (flags, held) = console_lock();
    let echoed = loopback();
    console_unlock(flags, held);
    echoed
}

fn loopback() -> bool {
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

/// Records of kernel messages, read by `syslog(2)` and `/dev/kmsg`. Program
/// output (`write_bytes`) is not part of it.
pub const KLOG_RECORDS: usize = 256;
pub type Klog = kcore::klog::KernelLog<KLOG_RECORDS>;
static KLOG: crate::sync::Global<Klog> = crate::sync::Global::new(Klog::new());

/// Run `f` on the kernel log. `f` must not print. None if the console lock
/// could not be taken.
pub fn with_klog<R>(f: impl FnOnce(&mut Klog) -> R) -> Option<R> {
    let (flags, held) = console_lock();
    // SAFETY: the console lock is held, so this is the only reference.
    let r = held.then(|| f(unsafe { &mut *KLOG.as_ptr() }));
    console_unlock(flags, held);
    r
}

/// Held for one whole message, so CPUs do not interleave their output.
static CONSOLE: AtomicBool = AtomicBool::new(false);

/// Mask interrupts and take the console. The wait is bounded so that a panic
/// while printing still reaches the UART; the flag says whether it is held.
fn console_lock() -> (u64, bool) {
    let flags = crate::cpu::irq_save();
    let held = (0..50_000_000u32).any(|_| {
        core::hint::spin_loop();
        !CONSOLE.swap(true, Ordering::Acquire)
    });
    (flags, held)
}

fn console_unlock(flags: u64, held: bool) {
    if held {
        CONSOLE.store(false, Ordering::Release);
    }
    crate::cpu::irq_restore(flags);
}

/// Whether `needle` is in the retained console output.
pub fn log_contains(needle: &str) -> bool {
    let (flags, held) = console_lock();
    // SAFETY: the console lock is held, so no one is writing the ring.
    let found = held && unsafe { (*LOG.as_ptr()).contains(needle.as_bytes()) };
    console_unlock(flags, held);
    found
}

/// `core::fmt` sink for the serial console. `keep` is true only while the
/// console lock is held.
struct Serial {
    keep: bool,
    level: u32,
}

impl fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            write_byte(byte);
        }
        if self.keep {
            // SAFETY: the console lock is held, so this is the only reference.
            unsafe {
                (*LOG.as_ptr()).push(s.as_bytes());
                (*KLOG.as_ptr()).write(self.level, crate::cpu::rdtsc(), s.as_bytes());
            }
        }
        Ok(())
    }
}

/// Write raw bytes, such as a program's output, to the console.
pub fn write_bytes(bytes: &[u8]) {
    let (flags, held) = console_lock();
    bytes.iter().for_each(|&b| write_byte(b));
    if held {
        // SAFETY: the console lock is held, so this is the only reference.
        unsafe { (*LOG.as_ptr()).push(bytes) };
    }
    console_unlock(flags, held);
}

/// Write one message to the console.
pub fn print(args: fmt::Arguments) {
    print_level(kcore::klog::INFO, args);
}

/// `print` with a `syslog` level, 0 (emergency) to 7 (debug).
pub fn print_level(level: u32, args: fmt::Arguments) {
    let (flags, held) = console_lock();
    let _ = fmt::Write::write_fmt(&mut Serial { keep: held, level }, args);
    console_unlock(flags, held);
}

#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => {
        $crate::serial::print(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! kprintln {
    () => { $crate::kprint!("\n") };
    ($($arg:tt)*) => {
        $crate::kprint!("{}\n", format_args!($($arg)*))
    };
}
