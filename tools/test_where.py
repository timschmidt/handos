#!/usr/bin/env python3
"""Tests of where.py with a firmware of three calls and an addr2line that is none."""
import io
import struct
import subprocess
import tempfile
import unittest
from unittest import mock

import where as w

CODE = 0x4200_0000
CALL8, CALLX8, OTHER = bytes([0x25, 1, 0]), bytes([0xE0, 8, 0]), bytes([0x36, 0x41, 0])
SHA = bytes(range(0xA0, 0xB4))


def firmware(sha=SHA):
    """An ELF file with some code and the name of the image."""
    code = CALL8 + CALLX8 + OTHER + bytes(3)
    note = struct.pack("<4I4s", 0, 4, 20, 3, b"GNU\0") + sha
    names = b"\0.text\0.flash.image_name\0.shstrtab\0"
    body = code + note + names
    first = 52 + 32
    sections = [(0, 0, 0, 0), (1, CODE, 0, 12), (7, CODE + 12, 12, 40), (25, 0, 52, len(names))]
    table = b"".join(struct.pack("<10I", n, 1, 0, at, first + off, size, 0, 0, 4, 0) for n, at, off, size in sections)
    head = b"\x7fELF\1\1\1" + bytes(9)
    head += struct.pack("<2H5I6H", 2, 94, 1, 0, 52, first + len(body), 0, 52, 32, 1, 40, 4, 3)
    return head + struct.pack("<8I", 1, first, CODE, CODE, 52, 52, 5, 4) + body + table


OUTPUT = """0x42000003
core::panicking::panic
library/core/src/panicking.rs:152
0x42000006
handos::tile::row
src/tile.rs:21
handos::tile::draw
src/tile.rs:88
"""


def run(text, *given, data=None):
    """What main says to a text, and what it prints."""
    with tempfile.NamedTemporaryFile() as f:
        f.write(data or firmware())
        f.flush()
        done = subprocess.CompletedProcess([], 0, OUTPUT)
        with (
            mock.patch("sys.stdin", io.StringIO(text)),
            mock.patch("subprocess.run", return_value=done),
            mock.patch("builtins.print") as p,
        ):
            return w.main("addr2line", f.name, *given), [" ".join(map(str, x.args)) for x in p.call_args_list]


SAID = [
    "42000003  library/core/src/panicking.rs:152 core::panicking::panic",
    "42000006! src/tile.rs:21 handos::tile::row",
    "          src/tile.rs:88 handos::tile::draw",
]


class Where(unittest.TestCase):
    def test_from_the_console(self):
        text = "hand_ok\r\nhand_boot fell: panic in build 7, image a0a1a2a3 at 42000003 42000006!\r\nhand_boot running\r\n"
        self.assertEqual(run(text), (None, SAID))

    def test_from_the_card(self):
        text = "HandOS 0.1.0\nRune took the processor down\npanic in build 7, image a0a1a2a3\n42000003\n42000006!\n"
        self.assertEqual(run(text), (None, SAID))
        self.assertEqual(run(text.replace("\n", "\r\n")), (None, SAID))

    def test_the_last_fall_counts(self):
        text = "image 00000000 at 42000009\nimage a0a1a2a3 at 42000003 42000006!\n"
        self.assertEqual(run(text), (None, SAID))

    def test_given_by_hand(self):
        self.assertEqual(run("", "42000003", "42000006!"), (None, SAID))

    def test_another_firmware(self):
        end, said = run("image a0a1a2a4 at 42000003\n")
        self.assertIn("is a0a1a2a3", end)
        self.assertEqual(said, [])
        self.assertIn("without a name", run("image a0a1a2a3 at 42000003", data=firmware().replace(b".flash.im", b".trash.im"))[0])

    def test_no_call_there(self):
        for at in ("42000006", "42000001", "42700000"):
            self.assertIn("no call at", run("", at)[0])

    def test_nothing_to_find(self):
        self.assertIn("no fall", run("hand_boot running")[0])
        self.assertIn("no address", run("panic in build 7, image a0a1a2a3 at \n")[0])


if __name__ == "__main__":
    unittest.main()
