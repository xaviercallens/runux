// CMOS real-time clock.
use crate::port::{inb, io_wait, outb};

fn cmos(reg: u8) -> u8 {
    outb(0x70, reg);
    io_wait();
    inb(0x71)
}

fn cmos_value(reg: u8) -> u8 {
    let binary = cmos(0x0B) & 0x04 != 0;
    let v = cmos(reg);
    if binary { v } else { (v >> 4) * 10 + (v & 0x0F) }
}

fn wait_for_stable_clock() {
    let mut spins = 0u32;
    while cmos(0x0A) & 0x80 != 0 && spins < 100_000 {
        spins += 1;
    }
}

/// (year, month, day) from the CMOS clock.
pub fn rtc_date() -> (u16, u8, u8) {
    wait_for_stable_clock();
    (2000 + u16::from(cmos_value(0x09)), cmos_value(0x08), cmos_value(0x07))
}

/// The CMOS clock as seconds since 1970, taken to be UTC and in 24-hour mode.
pub fn rtc_unix_seconds() -> u64 {
    let (year, month, day) = rtc_date();
    kcore::linux::unix_seconds(
        year.into(),
        month.into(),
        day.into(),
        cmos_value(0x04).into(),
        cmos_value(0x02).into(),
        cmos_value(0x00).into(),
    )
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
