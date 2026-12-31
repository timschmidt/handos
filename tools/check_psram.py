#!/usr/bin/env python3
"""Add up the PSRAM that a firmware gives out for ever.

  check_psram.py OBJDUMP FIRMWARE [all]

fw/src/memory.rs notes each place in a section of the file that never gets to
the device: who asks, and for how many bytes. In front of Rune's window and of
the large room, without which no code can be compared, they must all fit, and
leave SPARE. This is a sum of what the program can ask for: of two that exclude
each other both count, and one that asks in a loop counts once.

With `all` it also names everybody.
"""
import re
import struct
import subprocess
import sys

KB = 1024
# As in fw/src/memory.rs and fw/src/rune.rs: all of it, Rune's window, and
# what comparing a code takes.
ROOM = (8192 - 36 * 64 - 2048) * KB
# For what has no size of its own: a store that is made in memory when the
# flash fails, and what is lost between two places.
SPARE = 64 * KB
SECTION = ".debug_hand_psram"


def out(objdump, firmware, *args):
    return subprocess.run([objdump, *args, firmware], stdout=subprocess.PIPE, text=True, errors="replace", check=True).stdout


def names(objdump, firmware):
    """The functions: where they begin and end, and what they are called."""
    all = []
    for x in out(objdump, firmware, "-t", "-C").splitlines():
        if m := re.match(r"([0-9a-f]+) .{7} \.\S+\s+([0-9a-f]+) (?:\.hidden )?(.+)$", x):
            all.append((int(m[1], 16), int(m[1], 16) + int(m[2], 16), m[3]))
    return all


def places(dump):
    """(address of the code, bytes) from `objdump -s`."""
    lines = re.findall(r"^ [0-9a-f]+ ((?:[0-9a-f]{2,8} ){1,4})", dump, re.M)
    data = bytes.fromhex("".join(lines).replace(" ", ""))
    # What is not in the program after all has no address.
    return [p for p in struct.iter_unpack("<II", data) if p[0]]


def main(objdump, firmware, show=False):
    found = places(out(objdump, firmware, "-s", "-j", SECTION))
    if not found:
        return "nobody takes any: is fw/src/memory.rs as it was?"
    total = sum((size + 15) // 16 * 16 for _, size in found)
    if show:
        known = names(objdump, firmware)
        for at, size in sorted(found, key=lambda p: -p[1]):
            who = next((n for a, b, n in known if a <= at < b), "?")
            print(f"{size:9} {who[:200]}")
    print(f"PSRAM: {-(-total // KB)} KB of {ROOM // KB} KB are given out, in {len(found)} places.")
    # First what somebody may still take: the reserve is not for that.
    print(f"Still free for something new: {max(ROOM - SPARE - total, 0) // KB} KB. "
          f"The reserve of {SPARE // KB} KB is not counted there.")
    if total + SPARE > ROOM:
        return f"{(total + SPARE - ROOM + KB - 1) // KB} KB too much: {SPARE // KB} KB have to stay free"
    return None


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:3], show=len(sys.argv) == 4))
