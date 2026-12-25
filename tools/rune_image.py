#!/usr/bin/env python3
"""Make the file for the partition `rune` from the linked image.

  rune_image.py OBJCOPY handos-rune OUT.bin

It fills in the length at byte 20 and puts the SHA-256 behind the end, as
fw/src/rune.rs expects them. Write it with
  espflash write-bin 0x810000 OUT.bin
"""
import hashlib
import struct
import subprocess
import sys

PARTITION = 3 << 20


def main(objcopy, elf, out):
    subprocess.run([objcopy, "-O", "binary", elf, out], check=True)
    with open(out, "rb") as f:
        image = bytearray(f.read())
    image += bytes(-len(image) % 4)
    magic, version, stack, heap, entry, length, ram = struct.unpack_from("<4s6I", image)
    if magic != b"HRim" or length != 0:
        sys.exit("this is no Rune image")
    struct.pack_into("<I", image, 20, len(image))
    image += hashlib.sha256(image).digest()
    if len(image) > PARTITION:
        sys.exit(f"{len(image)} bytes do not fit into {PARTITION}")
    with open(out, "wb") as f:
        f.write(image)
    part = len(image) * 100 // PARTITION
    print(f"version {version >> 16}.{version & 0xFFFF}, {len(image)} bytes, {part} % of its place")
    print(f"its own variables {ram} bytes, stack {stack}, heap at least {heap}, starts at {entry:#x}")


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) == 4 else sys.exit(__doc__)
