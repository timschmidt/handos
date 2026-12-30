"""Tests of check_stack.py, with a listing in place of a firmware."""

import os
import tempfile
import unittest

import check_stack

LISTING = """\
42000000 <panics>:
42000000:\tentry\ta1, 32
42000003:\tcall8\t42000100 <small>
42000006:\till
42000009:\tcall8\t42000200 <large>

42000100 <small>:
42000100:\tentry\ta1, 48

42000200 <large>:
42000200:\tentry\ta1, 0x1000
42000203:\tcall8\t42000100 <small>
"""
# The second one says no size, as what is written in assembly.
SYMBOLS = """\
42000000 l     F .text\t00000009 panics
42000200 g     F .text\t00000000 large
"""


class Read(unittest.TestCase):
    def test_a_table_behind_a_function_calls_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            tool = os.path.join(folder, "objdump")
            with open(tool, "w") as f:
                f.write(f"#!/bin/sh\nif [ $1 = -t ]; then cat <<'X'\n{SYMBOLS}X\nelse cat <<'X'\n{LISTING}X\nfi\n")
            os.chmod(tool, 0o700)
            names, size, calls, _ = check_stack.read(tool, "firmware")
        self.assertEqual(names["42000000"], "panics")
        self.assertEqual(size, {"42000000": 32, "42000100": 48, "42000200": 4096})
        self.assertEqual(calls, {"42000000": {"42000100"}, "42000100": set(), "42000200": {"42000100"}})


if __name__ == "__main__":
    unittest.main()
