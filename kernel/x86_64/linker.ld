ENTRY(_start)

SECTIONS {
    . = 1M;

    .boot :
    {
        KEEP(*(.multiboot2))
    }

    .text :
    {
        *(.text .text.*)
    }

    .rodata :
    {
        *(.rodata .rodata.*)
    }

    .data :
    {
        *(.data .data.*)
    }

    .bss :
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        __bss_end = .;
    }

    /* First byte after the kernel image and its .bss (frame allocator base). */
    __kernel_end = .;
    /* Linux programs are loaded from 4 MiB up (src/uspace.rs, LINUX_BASE). */
    ASSERT(__kernel_end <= 4M, "kernel image reaches the Linux program area")
}
