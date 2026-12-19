// Port I/O and the QEMU debug-exit device.
use core::arch::asm;

#[inline]
pub fn outb(port: u16, val: u8) {
    // SAFETY: `out dx, al` writes an I/O port. It touches no Rust-managed
    // memory; the caller chooses a port that is a documented device register.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
    }
}

#[inline]
pub fn inb(port: u16) -> u8 {
    let val: u8;
    // SAFETY: `in al, dx` reads an I/O port; it touches no Rust-managed memory.
    unsafe {
        asm!("in al, dx", out("al") val, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    val
}

#[inline]
pub fn outw(port: u16, val: u16) {
    // SAFETY: `out dx, ax` writes an I/O port. It touches no Rust-managed
    // memory; the caller chooses a port that is a documented device register.
    unsafe {
        asm!("out dx, ax", in("dx") port, in("ax") val, options(nomem, nostack, preserves_flags));
    }
}

/// Short I/O delay (write to the unused POST port 0x80), used between PIC
/// programming steps.
pub fn io_wait() {
    outb(0x80, 0);
}

/// QEMU isa-debug-exit: exit code = (value << 1) | 1.
/// 0x00 -> exit code 1 (run completed), 0x11 -> exit code 35 (fatal).
/// On hardware without the device the write is ignored and we halt.
pub fn qemu_exit(value: u8) -> ! {
    outb(0xF4, value);
    loop {
        // SAFETY: `hlt` takes no operands and touches no memory.
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}
