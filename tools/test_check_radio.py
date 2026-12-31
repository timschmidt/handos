#!/usr/bin/env python3
"""Tests of check_radio.py with an objdump that is none."""
import unittest
from unittest import mock

import check_radio as c

AT = 0x3C06_CAF8
LOCKED = "hand_radio::lock::ListenOnly<handos::lora::Wire>"
# What a receiver needs, by the data sheet.
RECEIVER = [0x02, 0x12, 0x13, 0x14, 0x15, 0x1D, 0x1E, 0x80, 0x82, 0x86, 0x8B, 0x8C, 0x94]


def check(commands=RECEIVER, bus=LOCKED, raw=b"\0debug\0", table=True):
    """What main says to a firmware whose lock lets these through, and what it prints."""
    data = bytearray(32)
    for op in commands:
        data[op // 8] |= 1 << op % 8
    # objdump begins a line at each address that ends in 0 only.
    lines, at = [], 0
    while at < 32:
        n = min(16 - (AT + at) % 16, 32 - at)
        lines.append(f" {AT + at:08x} {bytes(data[at : at + n]).hex(' ', 4):35}  ................")
        at += n
    symbols = "3fccbc58 l     O .bss\t0000000c handos::sound::ALLOWED\n"
    if bus:
        symbols += f"421c13e8 l     F .text\t00000630 <hand_radio::driver::Radio<{bus}, esp_hal::gpio::Output>>::commands::{{closure#0}}\n"
    if table:
        symbols += f"{AT:08x} g     O .rodata\t00000020 hand_radio::lock::ALLOWED\n"
    said = {"-t": symbols, "-s": "\nContents of section .rodata:\n" + "\n".join(lines) + "\n"}
    with (
        mock.patch.object(c, "out", side_effect=lambda _, __, kind, *___: said[kind]),
        mock.patch.object(c, "read", return_value=raw),
        mock.patch("builtins.print") as p,
    ):
        return c.main("objdump", "handos"), [x.args[0] for x in p.call_args_list]


class Radio(unittest.TestCase):
    def test_a_receiver_is_fine(self):
        end, said = check()
        self.assertIsNone(end)
        self.assertIn(f"{len(RECEIVER)} commands", said[0])

    def test_each_command_that_sends_is_found(self):
        self.assertGreaterEqual(len(c.SENDS), 8)
        for op, name in c.SENDS.items():
            self.assertIn(name, check([*RECEIVER, op])[0])

    def test_the_code_that_sends_is_found(self):
        self.assertIn("in there", check(raw=b"_RNvMNtNtCsabc_10hand_radio6driver8transmitINtB4_5Radio4send\0")[0])

    def test_a_bus_without_the_lock_is_found(self):
        self.assertIn("without its lock: handos::lora::Wire", check(bus="handos::lora::Wire")[0])

    def test_nothing_found_is_no_success(self):
        self.assertIn("cannot tell", check(bus=None)[0])
        self.assertIn("cannot tell", check(table=False)[0])
        self.assertIn("cannot tell", check([])[0])


if __name__ == "__main__":
    unittest.main()
