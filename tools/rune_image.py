#!/usr/bin/env python3
"""Make the file for the partition `rune` from the linked image.

  rune_image.py OBJCOPY handos-rune OUT.bin [WORDS]

Behind the image it puts the pieces: data of HandOS that the firmware has no
room for and can do without for a while (docs/RUNE-ABI.md). The languages of
the screens are among them: from the folder WORDS, or without one from
`cargo xtask words --tables`. It fills in the
length at byte 20 and puts the SHA-256 behind the end, as fw/src/rune.rs
expects them. tools/install.py --rune writes the file over USB,
unsigned: only a firmware in development starts it. `cargo xtask sign update
--rune` puts it into a signed update.
"""
import hashlib
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

# The partition's last four sectors are not for the image: crates/hand-update,
# src/device.rs, keeps there which image it is.
ROOM = 0x280000 - 4 * 4096

ROOT = Path(__file__).resolve().parent.parent
# What the firmware asks for by name: crates/hand-system/src/pieces.rs.
PIECES = {
    "read": "crates/hand-ui/assets/read.hfnt",
    "read-bold": "crates/hand-ui/assets/read-bold.hfnt",
    "read-large": "crates/hand-ui/assets/read-large.hfnt",
    "read-large-bold": "crates/hand-ui/assets/read-large-bold.hfnt",
    "lexicon": "crates/hand-speech/src/lexicon.bin",
}
LINE = struct.Struct("<16s3I")
LIST_AT = 44


def with_pieces(image, pieces):
    """The image with the list of the pieces and the pieces behind it."""
    image = bytearray(image)
    struct.pack_into("<2I", image, LIST_AT, len(image), len(pieces))
    at = len(image) + len(pieces) * LINE.size
    lines, rest = bytearray(), bytearray()
    for name, data in pieces.items():
        if len(name.encode()) > 16 or not data:
            sys.exit(f"{name}: not a piece")
        rest += bytes(-len(rest) % 4)
        lines += LINE.pack(name.encode(), at + len(rest), len(data), zlib.crc32(data))
        rest += data
    return image + lines + rest + bytes(-len(rest) % 4)


def words(folder=None):
    """The packed languages, by the names of their pieces."""
    if folder is not None:
        return {f"words-{f.stem}": f.read_bytes() for f in sorted(Path(folder).glob("*.words"))}
    with tempfile.TemporaryDirectory() as made:
        make = ["cargo", "run", "-q", "-p", "xtask", "--", "words", "--tables", made]
        subprocess.run(make, cwd=ROOT, check=True)
        return words(made)


def main(objcopy, elf, out, folder=None):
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
    if version & 0xFFFF < 4 or struct.unpack_from("<2I", image, LIST_AT) != (0, 0):
        sys.exit("the image has no place for the list of pieces")
    linked = len(image)
    pieces = {name: (ROOT / file).read_bytes() for name, file in PIECES.items()} | words(folder)
    image = with_pieces(image, pieces)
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
    print(f"{len(pieces)} pieces for HandOS, {len(image) - linked - 32} bytes at {linked:#x}")


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) in (4, 5) else sys.exit(__doc__)
