#!/usr/bin/env python3
"""Look for functions of the firmware that align their stack frame, and list
those whose frame is very large (from LARGE bytes): the interface has 36 KB.

  check_stack.py OBJDUMP FIRMWARE

The Xtensa compiler (LLVM of esp-1.100) does it wrong when a local variable
wants more than 16 bytes: it moves a1 after `entry`, then reads arguments that
came on the stack from the wrong place, and an interrupt in between spoils the
caller's registers. The cure is a smaller alignment of that type.
"""
import re
import subprocess
import sys


LARGE = 8 * 1024


def main(objdump, firmware):
    dump = subprocess.Popen([objdump, "-d", "-C", firmware], stdout=subprocess.PIPE, text=True, errors="replace")
    name, line, found, sizes, literal = "", 0, [], {}, 0
    for x in dump.stdout:
        if m := re.match(r"[0-9a-f]+ <(.*)>:$", x):
            name, line = m[1], 0
        line += 1
        if m := re.search(r"\tentry\s+a1, (\w+)", x):
            sizes[name] = int(m[1], 0)
        # Too large for `entry`: the rest is a constant, subtracted from a1.
        if line < 14 and (m := re.search(r"\tl32r\s.*\(([0-9a-f]+)", x)):
            literal = int(m[1], 16)
        if line < 14 and re.search(r"\tmovsp\s+a1, ", x):
            sizes[name] = sizes.get(name, 0) + literal
        if line < 14 and re.search(r"\badd(\.n)?\s+a1, a1, a\d", x):
            found.append(name)
    if dump.wait():
        sys.exit("objdump failed: nothing was checked")
    for size, name in sorted(((s, n) for n, s in sizes.items() if s >= LARGE), reverse=True):
        print(f"{size:8} {name[:140]}", file=sys.stderr)
    print("\n".join(found) or "no function aligns its stack frame")
    sys.exit(bool(found))


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) == 3 else sys.exit(__doc__)
