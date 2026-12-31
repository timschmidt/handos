/* The linker's own name for this image, a hash of all of it, behind the code.
   src/last.rs keeps it with the addresses of a crash, and tools/where.py finds
   it under this name in the file with the names of all functions. The hash
   follows after a zero and a head of 16 bytes. Without the zero the section
   would count as a note, and espflash leaves those out of the image. */
SECTIONS {
  .flash.image_name : ALIGN(4) {
    LONG(0)
    _image_name = . + 16;
    KEEP(*(.note.gnu.build-id))
  } > ROTEXT
}

ASSERT(SIZEOF(.flash.image_name) == 40, "image.x: the linker gave no name. Is build.rs as it was?");
