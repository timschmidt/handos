#!/usr/bin/env python3
"""Look for what goes wrong with the stacks of a firmware.

  check_stack.py OBJDUMP FIRMWARE [aligned]

1. Functions that align their stack frame. The Xtensa compiler (LLVM of
   esp-1.100) does it wrong when a local variable wants more than 16 bytes: it
   moves a1 after `entry`, then reads arguments that came on the stack from the
   wrong place, and an interrupt in between spoils the caller's registers. The
   cure is a smaller alignment of that type.
2. Frames and paths of calls that take too much of their thread's stack
   (THREADS). What only the start calls may take more: it has a stack of
   3.5 MB, which is given back.

With `aligned` only the first: the Rune image has no threads of its own.

A call through a table (`dyn`, a waker) is not seen here. So the sums are the
least that a path needs: `memory` on the console says what was really used.
"""
import re
import subprocess
import sys

sys.setrecursionlimit(100_000)
LARGE = 8 * 1024
TASK = r"<embassy_executor::raw::TaskStorage<handos::"
# (thread, its stack in KB as in fw/src/main.rs and memory.rs, the largest frame
# in KB, where it begins). `far` polls futures through a table, so what it runs
# is named too. The one of `main` is what internal memory has left: section
# `.stack`, read from the firmware.
THREADS = (
    ("start", 3584, 3072, r"esp_rtos::thread::thread_entry::<handos::ui::build"),
    ("hardware", 8, 2, TASK + r"(hardware|charge|panel|input|card::__run|sound::__run)|handos::(hardware::run$|input::side_key|live::battery|nap::watch_charger)"),
    ("main", None, 8, TASK + r"(__main|dog|flash|port|stamp)"
     r"|handos::(port::run|console::run|apps::care|live::gps|live::minutes|doze::watch|nap::run)\b"),
    ("network", 96, 25, TASK + r"net|handos::(net::run|net::watch|card::desk|put::run|port::seal)\b|hand_system::fetch::run\b"
     r"|hand_net::tls::crypto::kem_\w+$"),
    # Before Rune starts, where Rune's stack is then: the update's signatures.
    ("check", 64, 22, r"esp_rtos::thread::thread_entry::<handos::rune::known\b"),
    ("ssh", 64, 12, r"handos::(ssh|post)::run\b|hand_system::ssh::(run|connect|session|login|talk)\b"
     r"|hand_system::post::(connected|changed)\b"),
    ("sound", 24, 10, r"handos::sound::speak\b|<hand_sound::voice::Voice>"),
    ("music", 28, 8, r"handos::music::read\b|handos::mic::(record|write|hear)\b|<hand_music::reader::Reader<"),
    ("decoder", 10, 5, r"<hand_music::engine::Engine<"),
    ("interface", 36, 18, TASK + r"ui|handos::port::serve\b"),
)
# Without the player nothing decodes: `PLAYER` in fw/src/music.rs.
OPTIONAL = ("decoder",)
# Frames that may be larger than their thread's limit: ML-KEM's matrices, and
# what wipes them. They still count in the path.
LATTICE = r"sunset::kex::(mlkem|sntrup|scrub)\b"
# So much of a stack one path may take, for the rest is not seen.
MOST = 0.75
# The least that must be left for `main`, in KB. Its deepest path is some 6.7 KB.
# The interrupts of this core run on the
# same stack: three levels inside each other, some 600 bytes each. With a panic,
# the executor and the guard that makes about 10 KB, reckoned and not
# measured. The rest is for calls through tables, which nobody sees here.
FLOOR = 16


def ends(objdump, firmware):
    """Where each function ends, as far as the firmware says it. Tables may
    follow, and some of their bytes look like a call of anything."""
    symbols = subprocess.run([objdump, "-t", firmware], capture_output=True, text=True, errors="replace", check=True)
    found = re.findall(r"^([0-9a-f]+) .{6}F \S+\t([0-9a-f]+)", symbols.stdout, re.M)
    if not found:
        sys.exit("the firmware names no functions: nothing was checked")
    return {at: int(at, 16) + int(size, 16) for at, size in found if int(size, 16)}


def read(objdump, firmware):
    """Of each function: its name, its frame, what it calls, whether it aligns."""
    end_of, end = ends(objdump, firmware), None
    dump = subprocess.Popen([objdump, "-d", "-C", firmware], stdout=subprocess.PIPE, text=True, errors="replace")
    names, size, calls, aligns = {}, {}, {}, []
    at, line, literal, values = "", 0, 0, {}
    for x in dump.stdout:
        if m := re.match(r"([0-9a-f]+) <(.*)>:$", x):
            at, line, values = m[1], 0, {}
            names[at], size[at], calls[at] = m[2], 0, set()
            end = end_of.get(at)
        elif end and (m := re.match(r"\s*([0-9a-f]+):", x)) and int(m[1], 16) >= end:
            continue
        line += 1
        # Always the first instruction. Further on it is a constant between the
        # functions, which objdump takes for one, or a nameless one of the radio.
        if line == 2 and (m := re.search(r"\tentry\s+a1, (\w+)", x)):
            size[at] = int(m[1], 0)
        if m := re.search(r"\tl32r\s+(a\d+), .*\(([0-9a-f]+)", x):
            values[m[1]] = m[2]
            # Too large for `entry`: the rest is a constant, subtracted from a1.
            if line < 14:
                literal = int(m[2], 16)
        if line < 14 and re.search(r"\tmovsp\s+a1, ", x):
            size[at] += literal
        if line < 14 and re.search(r"\badd(\.n)?\s+a1, a1, a\d", x):
            aligns.append(names[at])
        if m := re.search(r"\tcall(\d+)\s+([0-9a-f]+) <", x):
            # In flash the compilers only ever use `call8`. Others there are
            # constants between two functions that look like a call.
            if m[1] == "8" or not at.startswith("42"):
                calls[at].add(m[2])
        elif m := re.search(r"\tcallx\d+\s+(a\d+)", x):
            calls[at].add(values.get(m[1]))
    if dump.wait():
        sys.exit("objdump failed: nothing was checked")
    return names, size, {a: {c for c in to if c in names and c != a} for a, to in calls.items()}, aligns


def rest_of_memory(objdump, firmware):
    """The main stack of core 0, in KB."""
    parts = subprocess.run([objdump, "-h", firmware], capture_output=True, text=True, check=True).stdout
    if m := re.search(r"\s\.stack\s+([0-9a-f]+)", parts):
        return int(m[1], 16) / 1024
    sys.exit("the firmware has no section `.stack`")


def reached(roots, calls):
    seen, todo = set(roots), list(roots)
    while todo:
        new = calls[todo.pop()] - seen
        seen |= new
        todo += new
    return seen


def deepest(at, size, calls, known, above=()):
    """The most that a path of calls from here takes, and the path."""
    if at not in known:
        inner = [deepest(c, size, calls, known, (*above, at)) for c in calls[at] if c not in above]
        total, path = max(inner, default=(0, []), key=lambda t: t[0])
        known[at] = size[at] + total, [at, *path]
    return known[at]


def main(objdump, firmware, only=None):
    names, size, calls, aligns = read(objdump, firmware)
    print("\n".join(aligns) or "no function aligns its stack frame")
    if only == "aligned":
        sys.exit(bool(aligns))
    wrong, known = len(aligns), {}
    rest = set(names)
    for thread, kb, frame, begin in THREADS:
        if kb is None:
            kb = rest_of_memory(objdump, firmware)
            if kb < FLOOR:
                print(f"internal memory has only {kb * 1024:.0f} bytes left for `{thread}`: {FLOOR} KB is the least")
                wrong += 1
        roots = [a for a, n in names.items() if re.match("<?(" + begin + ")", n)]
        if not roots and thread in OPTIONAL:
            print(f"{thread}: not in this firmware")
            continue
        if not roots:
            sys.exit(f"nothing found where the thread `{thread}` begins: correct THREADS")
        mine = reached(roots, calls)
        rest -= mine
        for a in mine:
            if size[a] > frame * 1024 and not re.match(LATTICE, names[a]):
                print(f"{size[a]} bytes are too much for `{thread}` with {kb:.0f} KB: {names[a][:140]}")
                wrong += 1
        total, path = max((deepest(a, size, calls, known) for a in roots), key=lambda t: t[0])
        if not total:
            sys.exit(f"no stack frame found for `{thread}`: this script does not understand the listing")
        print(f"{thread}: {total} of {kb * 1024:.0f} bytes on the deepest path that is seen")
        bad = total > MOST * kb * 1024
        wrong += bad
        if bad:
            print("  that is too much:")
        for a in path if bad else ():
            if size[a] >= 512:
                print(f"  {size[a]:8} {names[a][:140]}")
    # Called through a table. Most of it is the interface's.
    thread, kb, frame, _ = THREADS[-1]
    for a in rest:
        if size[a] > frame * 1024:
            print(f"{size[a]} bytes are too much for `{thread}` with {kb} KB, or whoever calls it: {names[a][:140]}")
            wrong += 1
    for a in sorted(names, key=size.get, reverse=True):
        if size[a] >= LARGE:
            print(f"{size[a]:8} {names[a][:140]}", file=sys.stderr)
    sys.exit(bool(wrong))


if __name__ == "__main__":
    main(*sys.argv[1:]) if len(sys.argv) in (3, 4) else sys.exit(__doc__)
