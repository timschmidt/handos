#!/usr/bin/env python3
"""Show that a firmware cannot send by LoRa.

  check_radio.py OBJDUMP FIRMWARE

Nothing may be sent before the owner has confirmed the module's band and an
antenna. Three things are looked at in the finished firmware, not in its source:

- the code that sends is not in there, by the names that the compiler gave it,
- the driver talks to the bus through the lock and in no other way,
- the table of the lock has no command that sends or prepares it.

What the lock does with the table is tested on the PC, for every command there
is: crates/hand-radio/tests/lock.rs. If the radio's code is not found at all,
that is no success either.
"""
import re
import subprocess
import sys

# From the data sheet of the SX1262, chapter 13, and not from our source.
SENDS = {
    0x83: "SetTx",
    0xD1: "SetTxContinuousWave",
    0xD2: "SetTxInfinitePreamble",
    0xC5: "SetCad",
    0x88: "SetCadParams",
    0x0E: "WriteBuffer",
    0x8E: "SetTxParams",
    0x95: "SetPaConfig",
}
# Without these it does not listen, so the table is not what it seems.
LISTENS = {0x82: "SetRx", 0x15: "GetRssiInst", 0x1E: "ReadBuffer"}
TABLE = "hand_radio::lock::ALLOWED"


def out(objdump, firmware, *args):
    return subprocess.run([objdump, *args, firmware], stdout=subprocess.PIPE, text=True, errors="replace", check=True).stdout


def read(firmware):
    with open(firmware, "rb") as f:
        return f.read()


def table(symbols, dump):
    """The bytes of the table. `dump(from, to)` gives what `objdump -s` says."""
    found = re.findall(rf"^([0-9a-f]+) .{{7}} \S+\s+([0-9a-f]+) (?:\.hidden )?{TABLE}$", symbols, re.M)
    if len(found) != 1 or int(found[0][1], 16) != 32:
        return None
    at = int(found[0][0], 16)
    lines = re.findall(r"^ [0-9a-f]+ ((?:[0-9a-f]{2,8} ){1,4})", dump(at, at + 32), re.M)
    data = bytes.fromhex("".join(lines).replace(" ", ""))
    return data if len(data) == 32 else None


def main(objdump, firmware):
    symbols = out(objdump, firmware, "-t", "-C")
    buses = set(re.findall(r"hand_radio::driver::Radio<([\w:]+)", symbols))
    if not buses:
        return "cannot tell: no radio found. Is this a firmware with its names?"
    if other := buses - {"hand_radio::lock::ListenOnly"}:
        return f"the radio has the bus without its lock: {', '.join(sorted(other))}"
    # Also what was put into other functions leaves its name in what is there for a debugger.
    if m := re.search(rb"10hand_radio6driver8transmit\w{0,40}", read(firmware)):
        return f"the code that sends is in there: {m[0].decode()}"
    dump = lambda a, b: out(objdump, firmware, "-s", f"--start-address={a:#x}", f"--stop-address={b:#x}")
    allowed = table(symbols, dump)
    if allowed is None:
        return f"cannot tell: {TABLE} is not there once"
    has = lambda op: allowed[op // 8] >> op % 8 & 1
    if missing := [name for op, name in LISTENS.items() if not has(op)]:
        return f"cannot tell: the table does not know {', '.join(missing)}"
    if bad := [f"{name} ({op:#04x})" for op, name in SENDS.items() if has(op)]:
        return f"the lock of the radio lets through what sends: {', '.join(bad)}"
    print(f"the radio cannot send: {sum(map(int.bit_count, allowed))} commands pass, none of {', '.join(SENDS.values())}")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(main(*sys.argv[1:]))
