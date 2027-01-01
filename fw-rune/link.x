/* The image as it lies in the partition `rune`, and where HandOS shows it to
   the processor: fw/src/rune.rs has the same three addresses. One page table
   serves both buses, so a byte at offset N of the partition is data at
   DATA + N and code at CODE + N. */
DATA = 0x3da10000;
CODE = 0x43a10000;
RAM = 0x3d400000;

ENTRY(entry)
PHDRS { head PT_LOAD; text PT_LOAD; data PT_LOAD; ram PT_LOAD; }

SECTIONS {
  .rodata DATA : AT(0) {
    KEEP(*(.header))
    /* What the image needs besides hand-rune-abi's header. The tool that
       makes the file fills in the length. */
    LONG(0);
    LONG(_ram_end - RAM);
    /* Since version 3.2: where the reference is, and its length. */
    LONG(_reference - DATA);
    LONG(_reference_end - _reference);
    /* Since version 3.3: the same for the motion sensor's program. */
    LONG(_sensor - DATA);
    LONG(_sensor_end - _sensor);
    /* Since version 3.4: where the list of the pieces is, and how many there
       are. They follow the image: the tool that makes the file has both. */
    LONG(0);
    LONG(0);
    *(.rodata .rodata.* .srodata .srodata.*)
    _reference = .;
    KEEP(*(.reference))
    _reference_end = .;
    _sensor = .;
    KEEP(*(.sensor))
    _sensor_end = .;
    . = ALIGN(16);
  } :head

  .text CODE + SIZEOF(.rodata) : AT(SIZEOF(.rodata)) {
    *(.literal .literal.* .text .text.*)
    . = ALIGN(16);
  } :text

  .data RAM : AT(SIZEOF(.rodata) + SIZEOF(.text)) {
    _data = .;
    *(.data .data.* .sdata .sdata.*)
    . = ALIGN(16);
    _data_end = .;
  } :data
  _data_from = DATA + LOADADDR(.data);

  .bss (NOLOAD) : {
    _bss = .;
    *(.bss .bss.* .sbss .sbss.* COMMON)
    . = ALIGN(16);
    _ram_end = .;
  } :ram

  /DISCARD/ : { *(.eh_frame .eh_frame.* .gcc_except_table .gcc_except_table.*) }
}
