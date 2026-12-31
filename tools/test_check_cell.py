#!/usr/bin/env python3
"""Tests of check_cell.py with firmware that is none."""
import unittest
from unittest import mock

import check_cell as c

PLAIN = b"\0_RNvNtCsabc_6handos5sound3run\0AT\0ATD\0"
CODE = b"\0_RNvMNtCsabc_9hand_cell5modemINtB4_5Modem3run\0_RNvNtCsabc_6handos4cell3run\0"
USED = [x for x in c.COMMANDS if x not in c.UNUSED]


def check(data, has=False):
    with mock.patch.object(c, "read", return_value=data), mock.patch("builtins.print"):
        return c.main("handos", has)


class Cell(unittest.TestCase):
    def test_the_usual_firmware_is_fine(self):
        self.assertIsNone(check(PLAIN))

    def test_each_command_is_found(self):
        for x in c.COMMANDS:
            self.assertIn(x, check(PLAIN + x.encode() + b"=1"))

    def test_the_code_is_found(self):
        for part in CODE.strip(b"\0").split(b"\0"):
            self.assertIn("could use a modem", check(PLAIN + part + b"\0"))

    def test_no_names_is_no_success(self):
        self.assertIn("cannot tell", check(b"\0\0"))

    def test_with_a_modem_all_must_be_there(self):
        whole = PLAIN + CODE + " ".join(USED).encode()
        self.assertIsNone(check(whole, True))
        self.assertIn("wrong things", check(PLAIN + CODE, True))
        self.assertIn("AT+CLCC", check(whole.replace(b"AT+CLCC", b""), True))
        self.assertIn("wrong things", check(whole.replace(b"9hand_cell", b""), True))


if __name__ == "__main__":
    unittest.main()
