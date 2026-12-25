#!/usr/bin/env python3
"""Look for functions of the firmware that align their stack frame.

  check_stack.py OBJDUMP FIRMWARE

The Xtensa compiler (LLVM of esp-1.100) does it wrong when a local variable
wants more than 16 bytes: it moves a1 after `entry`, then reads arguments that
came on the stack from the wrong place, and an interrupt in between spoils the
caller's registers. The cure is a smaller alignment of that type.
"""
import re
import subprocess
import sys


def main(objdump, firmware):
    text = subprocess.Popen([objdump, "-d", "-C", firmware], stdout=subprocess.PIPE, text=True, errors="replace").stdout
    name, line, found = "", 0, []
    for x in text:
        if m := re.match(r"[0-9a-f]+ <(.*)>:$", x):
            name, line = m[1], 0
        line += 1
        if line < 14 and re.search(r"\badd(\.n)?\s+a1, a1, a\d", x):
            found.append(name)
    print("\n".join(found) or "no function aligns its stack frame")
    sys.exit(bool(found))


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) == 3 else sys.exit(__doc__)
