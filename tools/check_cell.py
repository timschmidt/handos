#!/usr/bin/env python3
"""Show that a firmware cannot use a modem.

  check_cell.py FIRMWARE [with]

Nobody has allowed a transmission by the mobile network, and a modem that is
switched on registers there and so transmits. In every firmware but one with the
feature `cellular` there must be nothing that could do it. Looked at is the
finished firmware, not its source:

- no text of a command for a modem is in there,
- no code of the driver or of what serves it is, by the names that the compiler
  gave it.

With `with` it is the other way round: all of that must be found. If it were not,
this script would look for the wrong things, and the first answer would mean
nothing.
"""
import re
import sys

# From the manual (SIMCom, A76XX Series AT Command Manual) and not from our source: network, SIM, messages, calls,
# power. Three letters such as ATD are found anywhere by chance, so what dials is known by its neighbours and its code.
COMMANDS = ["AT+CFUN", "AT+COPS", "AT+CREG", "AT+CEREG", "AT+CGATT", "AT+CGACT", "AT+CPIN", "AT+CMGF", "AT+CMGS", "AT+CMSS",
            "AT+CNMI", "AT+CLCC", "AT+CLIP", "AT+CHUP", "AT+CSQ", "AT+CPOF", "AT+CRESET", "AT+VTS"]
# Of these our driver has no use.
UNUSED = {"AT+CFUN", "AT+CGATT", "AT+CGACT", "AT+CMSS", "AT+CRESET"}
# As in a name of the compiler's: the length, and the word.
CODE = [rb"9hand_cell[0-9]", rb"6handos4cell[0-9]"]


def read(firmware):
    with open(firmware, "rb") as f:
        return f.read()


def main(firmware, has=False):
    data = read(firmware)
    if not re.search(rb"6handos[0-9]", data):
        return "cannot tell: this is no firmware with its names"
    commands = [c for c in COMMANDS if c.encode() in data]
    code = [m[0].decode() for c in CODE if (m := re.search(c + rb"\w{0,40}", data))]
    if has:
        missing = [c for c in COMMANDS if c not in commands and c not in UNUSED]
        if missing or len(code) < len(CODE):
            return f"not found in a firmware that has a modem, so this looks for the wrong things: {missing} {code}"
        print(f"a modem is served: {len(commands)} commands, and its code")
        return None
    if commands or code:
        return f"this could use a modem: {', '.join(commands + code)}"
    print(f"no modem can be used: none of {len(COMMANDS)} commands, and no code for it")
    return None


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or sys.argv[2:] not in ([], ["with"]):
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1], len(sys.argv) == 3))
