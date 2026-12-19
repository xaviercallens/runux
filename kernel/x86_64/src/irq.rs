// Legacy 8259 PIC remap and 8254 PIT timer (IRQ0 -> vector 32).
use crate::port::{io_wait, outb};
use core::sync::atomic::{AtomicU64, Ordering};

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIT_CHANNEL0: u16 = 0x40;
const PIT_COMMAND: u16 = 0x43;
const PIT_BASE_HZ: u32 = 1_193_182;
const TIMER_HZ: u32 = 100;
const EOI: u8 = 0x20;

static TICKS: AtomicU64 = AtomicU64::new(0);

/// Remap IRQs 0-15 to vectors 32-47, unmask only IRQ0, and start the PIT at
/// 100 Hz. Interrupts stay disabled (IF clear) until a caller executes `sti`.
pub fn init() {
    // ICW1: begin initialisation (edge, cascade, ICW4 needed).
    outb(PIC1_CMD, 0x11);
    io_wait();
    outb(PIC2_CMD, 0x11);
    io_wait();
    // ICW2: vector offsets.
    outb(PIC1_DATA, 0x20);
    io_wait();
    outb(PIC2_DATA, 0x28);
    io_wait();
    // ICW3: master has slave on IRQ2; slave cascade identity 2.
    outb(PIC1_DATA, 0x04);
    io_wait();
    outb(PIC2_DATA, 0x02);
    io_wait();
    // ICW4: 8086 mode.
    outb(PIC1_DATA, 0x01);
    io_wait();
    outb(PIC2_DATA, 0x01);
    io_wait();
    // OCW1: mask everything except IRQ0 (timer) on the master; mask all on the slave.
    outb(PIC1_DATA, 0xFE);
    outb(PIC2_DATA, 0xFF);

    // PIT channel 0, mode 3 (square wave), lobyte/hibyte.
    let divisor = (PIT_BASE_HZ / TIMER_HZ) as u16;
    outb(PIT_COMMAND, 0x36);
    outb(PIT_CHANNEL0, (divisor & 0xFF) as u8);
    outb(PIT_CHANNEL0, (divisor >> 8) as u8);
}

/// Called from the timer interrupt (vector 32).
pub fn on_timer() {
    let now = TICKS.fetch_add(1, Ordering::SeqCst) + 1;
    crate::deferred::run_timers(now);
}

/// Acknowledge an interrupt so the PIC will deliver the next one.
pub fn eoi(vector: u8) {
    if vector >= 40 {
        outb(PIC2_CMD, EOI);
    }
    outb(PIC1_CMD, EOI);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::SeqCst)
}
