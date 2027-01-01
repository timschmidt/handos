#!/usr/bin/env python3
"""Tests of check_size.py with an objdump that is none."""
import unittest
from unittest import mock

import check_size as c

START = 0x3FCA_0000
HEADERS = """
Idx Name          Size      VMA       LMA       File off  Algn  Flags
  0 .text         00000200  42000020  42000020  00001000  2**2  CONTENTS, ALLOC, LOAD, READONLY, CODE
  1 .data         {:08x}  3fca0000  3fca0000  00002000  2**2  CONTENTS, ALLOC, LOAD, DATA
  2 .bss          00009000  3fcb0000  3fcb0000  00003000  2**2  ALLOC
"""


def dump(data):
    lines = [data[i : i + 16] for i in range(0, len(data), 16)]
    return "\n".join(["Contents of section .data:", *(f" {START + 16 * i:08x} {b.hex(' ', 4):35}  ......" for i, b in enumerate(lines))])


def check(*variables, show=False, constants=b""):
    """What main says to variables (name, bytes), and what it prints."""
    data, table = b"", "42000020 l     F .text\t00000123 <hand_ui::Ui>::draw\n"
    for name, value in variables:
        table += f"{START + len(data):08x} l     O .data\t{len(value):08x} {name}\n"
        data += value
    table += "3fcb0000 g     O .bss\t00009000 .hidden handos::ROOM\n"
    headers = HEADERS.format(len(data))
    if constants:
        headers += f"  3 .rodata       {len(constants):08x}  3c000000  3c000000  00004000  2**2  CONTENTS, ALLOC, LOAD, DATA\n"
    said = {"-t": table, "-h": headers, ".data": dump(data), ".rodata": dump(constants)}
    with mock.patch.object(c, "out", side_effect=lambda _, __, kind, *more: said[more[1] if kind == "-s" else kind]), mock.patch("builtins.print") as p:
        return c.main("objdump", "handos", show), [x.args[0] for x in p.call_args_list]


class Size(unittest.TestCase):
    def test_a_white_picture_is_found(self):
        end, said = check(("handos::PICTURE", b"\xff" * 9600 + bytes(28)), ("handos::NAMES", bytes(range(256)) * 16))
        self.assertIn("9628 bytes", end)
        self.assertEqual(said, ["     9628 handos::PICTURE"])

    def test_small_and_full_ones_are_fine(self):
        full = bytes([0] * 7 + [1]) * 512
        end, said = check(("handos::A", bytes(2000) + b"\1"), ("handos::B", full))
        self.assertIsNone(end)
        self.assertIn(f"{2001 + 4096} bytes", said[-1])

    def test_a_constant_of_zeros_is_found(self):
        names = bytes(range(256)) * 8
        end, _ = check(("handos::NAMES", names), constants=names + bytes(54784) + names)
        self.assertIn("54785 bytes of the constants", end)
        end, _ = check(("handos::NAMES", names), constants=names + bytes(5553) + names)
        self.assertIsNone(end)

    def test_crates_are_added_up(self):
        _, said = check(("handos::A", bytes(100)), ("handos::b::C", bytes(20)), ("phy", bytes(8)), show=True)
        rows = [s.split(None, 1) for s in said[:-1]]
        self.assertEqual(rows[:3], [["291", "hand_ui"], ["120", "handos"], ["8", "(C, and without a crate)"]])
        self.assertEqual(rows[3][0], str(0x200 - 291))

    def test_nothing_found_is_no_success(self):
        with mock.patch.object(c, "out", return_value=""):
            self.assertIn("no variables", c.main("objdump", "handos"))


if __name__ == "__main__":
    unittest.main()
