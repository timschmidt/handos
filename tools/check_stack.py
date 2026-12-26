#!/usr/bin/env python3
"""Look for functions of the firmware that align their stack frame, and list
those whose frame is very large (from LARGE bytes). A frame that takes too much
of its thread's stack (THREADS) is an error too. That is one frame, not the sum
of all that call each other: `memory` on the console says what was used.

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
# (thread, its stack in KB as in fw/src/main.rs and memory.rs, the largest frame
# in KB, what runs there and nowhere else). A function belongs to the first that
# fits, and to the interface if none does: it calls most of the crates.
THREADS = (
    # Makes the services once, on a stack that is given back afterwards.
    # `place` moves each of them over the stack into its place in PSRAM.
    ("start", 3584, 3072, r"handos::memory::place::<|handos::system::(stores|start)\b"),
    # Panel, keys, touch, battery, card reader and the charger's guard.
    ("hardware", 8, 2, r"handos::(hardware|input|charge|panel|spi|card::__run)\b|handos::live::__battery|uc8253::"),
    # Wi-Fi, downloads, SSH, the files on the card, updates.
    ("network", 96, 24, r"handos::(net|card|update)\b|hand_system::fetch::run\b|hand_net::|crypto_bigint::|rustls::"),
    ("interface", 36, 18, r""),
)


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
    large = 0
    for name, size in sizes.items():
        # Where the name of the function begins, also in `<Type as Trait>::f`,
        # and the names of tasks, which only appear inside another's.
        whose = next(t for t in THREADS if re.match(r"<*(embassy_executor::raw::TaskStorage<)?(" + t[3] + ")", name))
        if size > whose[2] * 1024:
            print(f"{size} bytes are too much for the thread `{whose[0]}` with {whose[1]} KB: {name[:140]}")
            large += 1
    sys.exit(bool(found or large))


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) == 3 else sys.exit(__doc__)
