/* ZirvOS Ring-3 Userland Bootstrap ELF Linker Script */

ENTRY(_start)

USER_VMA = 0x0000000000400000;

PHDRS
{
    text   PT_LOAD FLAGS(5); /* R | X */
    rodata PT_LOAD FLAGS(4); /* R */
    data   PT_LOAD FLAGS(6); /* R | W */
}

SECTIONS
{
    . = USER_VMA;

    .text ALIGN(4K) : {
        *(.text.boot)
        *(.text .text.*)
    } :text

    . = ALIGN(4K);
    .rodata ALIGN(4K) : {
        *(.rodata .rodata.*)
    } :rodata

    . = ALIGN(4K);
    .data ALIGN(4K) : {
        *(.data .data.*)
    } :data

    .bss ALIGN(4K) : {
        *(.bss .bss.*)
        *(COMMON)
    } :data

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note*)
        *(.comment*)
    }
}
