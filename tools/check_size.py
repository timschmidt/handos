#!/usr/bin/env python3
"""Look for room that a firmware wastes in its flash slot.

  check_size.py OBJDUMP FIRMWARE [all]

A variable that begins with something else than zeros lies in the image as a
whole. If it is large and nearly all of it is one value, it can begin as zeros
and be filled at the start: a white picture of 10 KB cost 10 KB, the state of
the panel 49 KB. This finds those.

A value that is only copied from, such as a `const` in an array, has no name. So
of the constants the longest stretch of one value is looked for: a terminal with
its empty scrollback cost 55 KB.

With `all` it also tells the size of each crate's functions and named tables.
Generic functions count for the crate that wrote them. Texts, fonts and other
data without a name are not in that list, only in the last line of it.
"""
import collections
import re
import subprocess
import sys

# From this size on, and with fewer bytes than one in so many that differ.
LARGE, RARE = 2048, 16
# The longest stretch of one value among the constants. There are tables with 5.5 KB.
STRETCH = 8192


def out(objdump, firmware, *args):
    return subprocess.run([objdump, *args, firmware], stdout=subprocess.PIPE, text=True, errors="replace", check=True).stdout


def symbols(table):
    """(address, bytes, section, name) from `objdump -t`, each address once."""
    found = {}
    for x in table.splitlines():
        if m := re.match(r"([0-9a-f]+) .{7} (\S+)\s+([0-9a-f]+) (?:\.hidden )?(.+)$", x):
            size = int(m[3], 16)
            if size > found.get(int(m[1], 16), (0,))[0]:
                found[int(m[1], 16)] = (size, m[2], m[4])
    return [(at, *rest) for at, rest in sorted(found.items())]


def sections(headers):
    """{name: (address, bytes)} from `objdump -h -w` of what is loaded."""
    lines = re.findall(r"^\s*\d+ (\S+)\s+([0-9a-f]+)\s+([0-9a-f]+) .*\bLOAD\b", headers, re.M)
    return {name: (int(at, 16), int(size, 16)) for name, size, at in lines}


def content(dump):
    """The bytes from `objdump -s` of one section."""
    lines = re.findall(r"^ [0-9a-f]+ ((?:[0-9a-f]{2,8} ){1,4})", dump, re.M)
    return bytes.fromhex("".join(lines).replace(" ", ""))


def blank(all, data, start):
    """The large variables that are nearly all one value: (bytes, name)."""
    for at, size, _, name in all:
        if size >= LARGE and start <= at < start + len(data):
            own = data[at - start : at - start + size]
            if (size - max(collections.Counter(own).values())) * RARE < size:
                yield size, name


def stretch(data):
    """The longest run of one value."""
    return max((len(m[0]) for m in re.finditer(rb"(.)\1{1023,}", data, re.S)), default=0)


def crate(name):
    m = re.search(r"([a-z][a-z0-9_]*)::", name)
    return m[1] if m else "(C, and without a crate)"


def main(objdump, firmware, show=False):
    all = symbols(out(objdump, firmware, "-t", "-C"))
    loaded = sections(out(objdump, firmware, "-h", "-w"))
    if ".data" not in loaded or not all:
        return "no variables found: is this a firmware with its names?"
    if show:
        sums = collections.Counter()
        for _, size, section, name in all:
            if section in loaded:
                sums[crate(name)] += size
        for name, size in sums.most_common():
            print(f"{size:9} {name}")
        total = sum(size for _, size in loaded.values())
        print(f"{total - sum(sums.values()):9} without a name")
    waste = list(blank(all, content(out(objdump, firmware, "-s", "-j", ".data")), loaded[".data"][0]))
    for size, name in waste:
        print(f"{size:9} {name[:200]}")
    if waste:
        return f"{sum(size for size, _ in waste)} bytes of the image are nearly all one value: begin them as zeros"
    if ".rodata" in loaded:
        longest = stretch(content(out(objdump, firmware, "-s", "-j", ".rodata")))
        if longest > STRETCH:
            return f"{longest} bytes of the constants are one value: make it where it is needed, without `const`"
    print(f"no large variable is nearly empty, {loaded['.data'][1]} bytes begin with a value")
    return None


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:3], show=len(sys.argv) == 4))
