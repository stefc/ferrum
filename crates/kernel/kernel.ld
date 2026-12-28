/* Linker-Skript für die FerrumOS-Kernel (ELF64, x86_64-unknown-none, Higher-Half).
 *
 * Virtuelle Basis (VMA): 0xFFFF_FFFF_8400_0000 (code-model = "kernel", [-2 GiB, 0))
 * Physische Ladeadresse (LMA): 0x0400_0000 (64 MiB, ZoneDma32 < 4 GiB, kompatibel
 * mit BOOTX64.EFI und BOOTIA32.EFI sowie kollisionsfrei zu OVMF/Apple-EFI).
 * Exportiert 4-KiB-ausgerichtete Sektionssymbole für W^X-Paging sowie eine
 * ungemappte 4-KiB-Stack-Guard-Page vor dem dedizierten 16-KiB-Kernel-Stack.
 */

OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_kernel_start)

KERNEL_VIRT_OFFSET = 0xFFFFFFFF80000000;

SECTIONS
{
    . = 0xFFFFFFFF84000000;
    __kernel_start = .;

    .text ALIGN(4096) : AT(ADDR(.text) - KERNEL_VIRT_OFFSET) {
        __text_start = .;
        KEEP(*(.text.entry))
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    }

    .rodata ALIGN(4096) : AT(ADDR(.rodata) - KERNEL_VIRT_OFFSET) {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(4096);
        __rodata_end = .;
    }

    .data ALIGN(4096) : AT(ADDR(.data) - KERNEL_VIRT_OFFSET) {
        __data_start = .;
        *(.data .data.*)
        . = ALIGN(4096);
        __data_end = .;
    }

    .bss ALIGN(16384) : AT(ADDR(.bss) - KERNEL_VIRT_OFFSET) {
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

    .note.ferrum : AT(ADDR(.note.ferrum) - KERNEL_VIRT_OFFSET) {
        KEEP(*(.note.ferrum .note.ferrum.*))
    }

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.comment)
        *(.note .note.*)
    }
}
