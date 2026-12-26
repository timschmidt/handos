#!/usr/bin/env python3
"""Look for paths of the PC that built a firmware: they say who that was.

  check_paths.py FIRMWARE...

Takes ELF files, of which only what goes into the flash counts (the rest helps
to find faults and stays on the PC), and finished images, of which all counts.
"""
import os
import re
import struct
import sys

HOME = re.compile(rb"(?:/home/|/Users/|/root/|/tmp/|[A-Za-z]:\\Users\\)[\x20-\x7e]*")


def parts(data):
    """What of an ELF file is loaded, or all of another one."""
    if data[:4] != b"\x7fELF":
        return [data]
    if data[4:6] != b"\x01\x01":
        sys.exit("not for a processor with 32 bits")
    at, = struct.unpack_from("<I", data, 32)
    size, count = struct.unpack_from("<HH", data, 46)
    found = []
    for i in range(count):
        kind, flags, _, start, length = struct.unpack_from("<5I", data, at + i * size + 4)
        # Is in memory, and has bytes in the file.
        if flags & 2 and kind != 8:
            found.append(data[start:start + length])
    return found


def paths(data):
    names = [HOME, re.compile(re.escape(os.path.expanduser("~").encode()) + rb"[\x20-\x7e]*")]
    return sorted({m[0][:100] for p in parts(data) for n in names for m in n.finditer(p)})


def main(files):
    bad = False
    for name in files:
        with open(name, "rb") as f:
            found = paths(f.read())
        print(f"{name}: {len(found)} paths of a PC")
        # Not all of them, and without the part that says who it was.
        for p in found[:5]:
            print("  ..." + p.decode()[-60:])
        bad |= bool(found)
    sys.exit(bad)


if __name__ == "__main__":
    main(sys.argv[1:]) if len(sys.argv) > 1 else sys.exit(__doc__)
