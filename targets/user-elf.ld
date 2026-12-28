/* Gemeinsames statisches W^X-Linker-Skript für alle FerrumOS Ring-3-Utilities
 * (`coreutils.elf`, `fsutils.elf`, `kbdutils.elf`, `hudutils.elf`).
 *
 * Alle PT_LOAD-Segmente liegen im Lower-Half-Fenster ab 0x0040_1000,
 * strikt 4-KiB-aligned (`p_offset % 4096 == p_vaddr % 4096`) und streng W^X:
 * - text   : PF_R | PF_X (5)
 * - rodata : PF_R        (4)
 * - data   : PF_R | PF_W (6)
 */

ENTRY(_start)

PHDRS
{
    text   PT_LOAD FLAGS(5); /* PF_R | PF_X */
    rodata PT_LOAD FLAGS(4); /* PF_R */
    data   PT_LOAD FLAGS(6); /* PF_R | PF_W */
}

SECTIONS
{
    . = 0x0000000000401000;

    .text ALIGN(4096) : {
        *(.text._start)
        *(.text .text.*)
    } :text

    . = ALIGN(4096);

    .rodata ALIGN(4096) : {
        KEEP(*(.rodata.applets_keep))
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4096);

    .data ALIGN(4096) : {
        *(.data .data.*)
    } :data

    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data

    /DISCARD/ : {
        *(.eh_frame*)
        *(.comment*)
        *(.note*)
    }
}
