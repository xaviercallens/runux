// CMOS real-time clock.
use crate::port::{inb, io_wait, outb};

fn cmos(reg: u8) -> u8 {
    outb(0x70, reg);
    io_wait();
    inb(0x71)
}

/// (year, month, day) from the CMOS clock.
pub fn rtc_date() -> (u16, u8, u8) {
    let mut spins = 0u32;
    while cmos(0x0A) & 0x80 != 0 && spins < 100_000 {
        spins += 1;
    }
    let binary = cmos(0x0B) & 0x04 != 0;
    let decode = |v: u8| if binary { v } else { (v >> 4) * 10 + (v & 0x0F) };
    (2000 + u16::from(decode(cmos(0x09))), decode(cmos(0x08)), decode(cmos(0x07)))
}

/// Busy-wait 10 ms on PIT channel 2, which needs no interrupts.
pub fn pit_wait_10ms() {
    const COUNT: u16 = 11_932; // 1.193182 MHz / 100
    outb(0x61, (inb(0x61) & !0x02) | 0x01); // gate on, speaker off
    outb(0x43, 0xB0); // channel 2, lobyte/hibyte, mode 0
    outb(0x42, (COUNT & 0xFF) as u8);
    outb(0x42, (COUNT >> 8) as u8);
    let mut spins = 0u32;
    while inb(0x61) & 0x20 == 0 && spins < 10_000_000 {
        spins += 1;
    }
}
