#!/usr/bin/env python3
"""Tests of check_psram.py with an objdump that is none."""
import struct
import unittest
from unittest import mock

import check_psram as c


def dump(*places):
    data = b"".join(struct.pack("<II", *p) for p in places)
    lines = [data[i : i + 16] for i in range(0, len(data), 16)]
    text = [f" {16 * i:04x} {b.hex(' ', 4):35}  {'a1b2c3d4 .........'[:16]}" for i, b in enumerate(lines)]
    return "\n".join(["", "handos:     file format elf32-xtensa-le", "", "Contents of section:", *text, ""])


def check(*places):
    with mock.patch.object(c, "out", return_value=dump(*places)), mock.patch("builtins.print"):
        return c.main("objdump", "handos")


def said(*places):
    with mock.patch.object(c, "out", return_value=dump(*places)), mock.patch("builtins.print") as p:
        c.main("objdump", "handos")
    return " ".join(call.args[0] for call in p.call_args_list)


class Sum(unittest.TestCase):
    def test_what_is_read(self):
        places = [(0x4200_1000, 5), (0x4200_2000, 1 << 20), (0x4037_0000, 77)]
        self.assertEqual(c.places(dump(*places)), places)
        self.assertEqual(c.places(dump((0, 1 << 20), places[0])), places[:1])

    def test_all_must_fit_and_leave_some(self):
        most = c.ROOM - c.SPARE
        self.assertIsNone(check((1, most - 16), (2, 1)))
        self.assertIn("1 KB too much", check((1, most), (2, 1)))

    def test_the_reserve_is_not_called_free(self):
        most = c.ROOM - c.SPARE
        self.assertIn("something new: 2 KB. The reserve of 64 KB is not", said((1, most - 2 * c.KB - 16), (2, 1)))
        self.assertIn("something new: 0 KB.", said((1, most)))
        self.assertIn("something new: 0 KB.", said((1, most + 5 * c.KB)))

    def test_nothing_found_is_no_success(self):
        self.assertIn("nobody", check())
        self.assertIn("nobody", check((0, 100)))


if __name__ == "__main__":
    unittest.main()
