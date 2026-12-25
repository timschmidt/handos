#!/usr/bin/env python3
"""List every function of a firmware that holds an atomic instruction.

  check_atomics.py OBJDUMP FIRMWARE [none | WORD ...]

S32C1I is not for PSRAM. It compares with the register SCOMPARE1, so a real one
has a write to that register shortly before it. Without one it is a table of
addresses between the functions, which objdump takes for code.

The checker cannot see which address a function gets, so it
lists the functions by crate; with words, only the functions that hold one of
them in full. With `none` it fails if there is any at all: right for the Rune
image, whose memory is PSRAM alone.
"""
import collections
import re
import subprocess
import sys


def main(objdump, firmware, *words):
    dump = subprocess.Popen([objdump, "-d", "-C", firmware], stdout=subprocess.PIPE, text=True, errors="replace")
    name, found, since, tables = "", collections.Counter(), 99, 0
    for x in dump.stdout:
        if m := re.match(r"[0-9a-f]+ <(.*)>:$", x):
            name = m[1]
        elif re.search(r"\twsr\.scompare1\b", x):
            since = 0
        elif re.search(r"\ts32c1i\b", x):
            found[name] += since < 16
            tables += since >= 16
        since += 1
    if dump.wait():
        sys.exit("objdump failed: nothing was checked")
    found = +found
    if words and words != ("none",):
        found = {n: c for n, c in found.items() if any(w in n for w in words)}
        print("\n".join(sorted(found)))
    else:
        crates = collections.Counter(re.sub(r"^<*([\w-]+).*", r"\1", n) for n in found)
        print("\n".join(f"{c:4} {n}" for n, c in crates.most_common()) or "no atomic instruction")
    print(f"{tables} more in tables", file=sys.stderr)
    sys.exit(words == ("none",) and bool(found))


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) > 2 else sys.exit(__doc__)
