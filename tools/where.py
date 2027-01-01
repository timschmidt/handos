#!/usr/bin/env python3
"""Say where a firmware ended itself.

  where.py ADDR2LINE FIRMWARE [ADDRESS...]

Without addresses it reads what the console printed, as it stands there, and
takes the last fall that it tells of; or the report of a crash from the card.
The firmware must be the ELF file of that very build, as the functions of
another one lie elsewhere. The report names the image, and a file with another
name is refused; so is one in which there is no call at one of the addresses.
A `!` behind an address means that the instruction there failed or was
interrupted, and that need be no call.

First comes the handler, then the instruction that failed (`!`): a check ends in
one that the processor refuses. Then who had called it, up to the first function
of the thread. Several lines for one address are functions that the compiler put
into each other, the innermost first. The compiler may also have made one end of
several checks in a function: then the line says 0 or `?`, and the function is
right. A function whose last act
was to call another one may be missing.
"""
import re
import struct
import subprocess
import sys

ADDRESS = r"4[0-3][0-9a-f]{6}!?"
FALL = re.compile(rf"image ([0-9a-f]{{8}})(?: at)?((?:\s+{ADDRESS})*)(?!\S)")
# See fw/image.x.
NAME = ".flash.image_name"


def fell(text):
    """The name of the image and the addresses of the last fall in a text."""
    found = FALL.findall(text)
    return (found[-1][0], found[-1][1].split()) if found else None


def name(data):
    """The beginning of the name that the linker has given to an image."""
    start, size, count, names = struct.unpack_from("<I", data, 32)[0], *struct.unpack_from("<3H", data, 46)
    parts = [struct.unpack_from("<6I", data, start + i * size) for i in range(count)]
    for at, _, _, _, offset, length in parts:
        if data[parts[names][4] + at :].split(b"\0", 1)[0].decode() == NAME and length == 40:
            return data[offset + 20 :][:4].hex()
    return None


def word(data, at):
    """Three bytes at an address, from the parts of an ELF file that are loaded."""
    start, size, count = struct.unpack_from("<I", data, 28)[0], *struct.unpack_from("<HH", data, 42)
    for i in range(count):
        kind, offset, address, _, length = struct.unpack_from("<5I", data, start + i * size)
        if kind == 1 and address <= at and at + 3 <= address + length:
            return data[offset + at - address :][:3]
    return b""


def is_call(b):
    """CALL0 to CALL12 and CALLX0 to CALLX12, from the summary of the Xtensa ISA."""
    return len(b) == 3 and (b[0] & 0x0F == 5 or b[0] & 0xCF == 0xC0 and b[1] < 16 and b[2] == 0)


def places(output):
    """For each address the functions and places from `addr2line -a -f -i -C`."""
    all = []
    for x in output.splitlines():
        if re.fullmatch(r"0x[0-9a-f]+", x):
            all.append([])
        elif all:
            all[-1].append(x)
    return [list(zip(p[::2], p[1::2])) for p in all]


def main(addr2line, firmware, *given):
    image, words = (None, given) if given else fell(sys.stdin.read()) or (None, None)
    if words is None:
        return "no fall in that: a line with `image` and addresses"
    with open(firmware, "rb") as f:
        data = f.read()
    if image and image != name(data):
        return f"image {image} fell, and {firmware} is {name(data) or 'without a name'}"
    if not words:
        return "it kept no address"
    # The address, and whether there has to be a call.
    found = [(int(a.rstrip("!"), 16), not a.endswith("!")) for a in words]
    for at, call in found:
        if call and not is_call(word(data, at)):
            return f"no call at {at:08x}: that was another firmware than {firmware}"
    args = [addr2line, "-a", "-f", "-i", "-C", "-e", firmware, *(hex(a) for a, _ in found)]
    output = subprocess.run(args, stdout=subprocess.PIPE, text=True, errors="replace", check=True).stdout
    for (at, call), p in zip(found, places(output)):
        for i, (function, place) in enumerate(p):
            print(f"{at:08x}{' ' if call else '!'}" if i == 0 else " " * 9, place, function[:160])
    return None


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:]))
