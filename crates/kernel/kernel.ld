/* Linker-Skript für die FerrumOS-Kernel (ELF64, x86_64-unknown-none).
 *
 * Lädt die Segmente physisch ab 64 MiB (0x0400_0000), damit sie kollisionsfrei
 * gegenüber QEMU/OVMF-UEFI-Strukturen liegen.
 * Exportiert 4-KiB-ausgerichtete Sektionssymbole für W^X-Paging (M4) sowie eine
 * 4-KiB-Stack-Guard-Page vor dem dedizierten 16-KiB-Kernel-Stack.
 */

OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_kernel_start)

SECTIONS
{
    . = 0x04000000;
    __kernel_start = .;

    .text ALIGN(4096) : {
        __text_start = .;
        KEEP(*(.text.entry))
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    }

    .rodata ALIGN(4096) : {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(4096);
        __rodata_end = .;
    }

    .data ALIGN(4096) : {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4096);
        __data_end = .;
    }

    .bss ALIGN(16384) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __stack_guard_page = .;
        . += 4096;
        __stack_bottom = .;
        . += 16384;
        __stack_top = .;
        __bss_end = .;
    }

    __kernel_end = .;

    .note.ferrum : {
        KEEP(*(.note.ferrum .note.ferrum.*))
    }

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.comment)
        *(.note .note.*)
    }
}
