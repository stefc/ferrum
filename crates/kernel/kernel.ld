/* Linker-Skript für die FerrumOS-Kernel (ELF64, x86_64-unknown-none).
 *
 * Lädt die Segmente physisch ab 16 MiB (0x0100_0000), damit sie oberhalb von
 * typischem Low-Memory und getrennt von UEFI-Boot-Strukturen liegen.
 * Solange M4 noch keine eigenen Seitentabellen aktiviert, nutzt der Kernel das
 * 1:1-Identity-Mapping der UEFI-Firmware.
 */

OUTPUT_FORMAT(elf64-x86-64)
ENTRY(kernel_entry)

SECTIONS
{
    . = 0x04000000;

    .text ALIGN(4096) : {
        KEEP(*(.text.entry))
        *(.text .text.*)
    }

    .rodata ALIGN(4096) : {
        *(.rodata .rodata.*)
    }

    .data ALIGN(4096) : {
        *(.data .data.*)
    }

    .bss ALIGN(16384) : {
        *(.bss .bss.*)
        *(COMMON)
    }

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.comment)
        *(.note .note.*)
    }
}
