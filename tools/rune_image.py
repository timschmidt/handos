#!/usr/bin/env python3
"""Make the file for the partition `rune` from the linked image.

  rune_image.py OBJCOPY handos-rune OUT.bin

It fills in the length at byte 20 and puts the SHA-256 behind the end, as
fw/src/rune.rs expects them. tools/install.py --rune writes the file over USB,
unsigned: only a firmware in development starts it. `cargo xtask sign update
--rune` puts it into a signed update.
"""
import hashlib
import struct
import subprocess
import sys

# The partition's last four sectors are not for the image: crates/hand-update,
# src/device.rs, keeps there which image it is.
ROOM = (3 << 20) - 4 * 4096


def main(objcopy, elf, out):
    subprocess.run([objcopy, "-O", "binary", elf, out], check=True)
    with open(out, "rb") as f:
        image = bytearray(f.read())
    image += bytes(-len(image) % 4)
    magic, version, stack, heap, entry, length, ram = struct.unpack_from("<4s6I", image)
    if magic != b"HRim" or length != 0:
        sys.exit("this is no Rune image")
    at, size = struct.unpack_from("<2I", image, 28)
    if version & 0xFFFF >= 2 and image[at : at + 4] != b"HREF":
        sys.exit("the image does not say where the reference is")
    from_, long = struct.unpack_from("<2I", image, 36)
    if version & 0xFFFF >= 3 and image[from_ : from_ + 2] != b"+f":
        sys.exit("the image does not say where the motion sensor's program is")
    struct.pack_into("<I", image, 20, len(image))
    image += hashlib.sha256(image).digest()
    if len(image) > ROOM:
        sys.exit(f"{len(image)} bytes do not fit into {ROOM}")
    with open(out, "wb") as f:
        f.write(image)
    part = len(image) * 100 // ROOM
    print(f"version {version >> 16}.{version & 0xFFFF}, {len(image)} bytes, {part} % of its place")
    print(f"its own variables {ram} bytes, stack {stack}, heap at least {heap}, starts at {entry:#x}")
    print(f"the reference {size} bytes at {at:#x}")
    print(f"the motion sensor's program {long} bytes at {from_:#x}")


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) == 4 else sys.exit(__doc__)
