/* What everybody takes of the PSRAM for ever, as src/memory.rs has noted it in
   a section that is not part of the image. 3840 KB are there for it; the last
   64 KB are for small stores that are made in memory when the flash fails. */
SECTIONS {
  .hand_psram 0 (INFO) : { *(.hand_psram) }
}

ASSERT(SIZEOF(.hand_psram) > 0, "psram.x: nobody takes any PSRAM. Is src/memory.rs as it was?");
ASSERT(SIZEOF(.hand_psram) <= (3840 - 64) * 1024, "PSRAM is full. Who takes how much: tools/check_psram.py OBJDUMP FIRMWARE all, with HAND_PSRAM=any set for this build");
