#!/usr/bin/env python3
"""Tests for tools/relayout.py on a made-up flash; no unit is needed."""
import contextlib
import hashlib
import io
import os
import random
import struct
import tempfile
import unittest
from pathlib import Path

import install
import relayout

OLD_PARTS = [("otadata", 1, 0, 0x9000, 0x2000), ("lock", 0x40, 0, 0xB000, 0x4000),
             ("ota_0", 0, 0x10, 0x10000, 0x400000), ("ota_1", 0, 0x11, 0x410000, 0x400000),
             ("rune", 0x40, 1, 0x810000, 0x300000), ("records", 0x40, 2, 0xB10000, 0x3C0000),
             ("messages", 0x40, 3, 0xED0000, 0x100000), ("settings", 0x40, 4, 0xFD0000, 0x20000)]
OLD_STORES = ((0xB000, 0x4000), (0xB10000, 0x4E0000))


def firmware(name, size):
    """An image as the boot loader wants it."""
    body = random.Random(name).randbytes(size // 4 * 4)
    head = struct.pack("<BBBBI", 0xE9, 1, 2, 0x4F, 0x40000000) + bytes(16) + struct.pack("<II", 0x3C000020, len(body))
    total = 0xEF
    for b in body:
        total ^= b
    data = (head + body).ljust(len(head + body) // 16 * 16 + 15, b"\0") + bytes([total])
    return data + hashlib.sha256(data).digest()


class Relayout(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)
        table = b"".join(struct.pack("<HBBII16sI", 0x50AA, k, s, at, n, name.encode(), 0)
                         for name, k, s, at, n in OLD_PARTS)
        flash = bytearray(b"\xff" * (16 << 20))
        self.old, self.new = firmware("old", 300_000), firmware("new", 250_000)
        self.rune, self.table = b"HRim" + bytes(5000), install.table(self.dir / "table").read_bytes()
        for at, data in ((0x8000, table), (0x9000, install.boot_data()), (0x10000, firmware("older", 280_000)),
                         (0x410000, self.old), (0xB000, b"lock" * 4096), (0xB10000, b"records" * 9000),
                         (0xED0000, b"messages" * 100), (0xFD0000, b"settings" * 50)):
            flash[at:at + len(data)] = data
        self.before = bytes(flash)
        # In place of xtask, whose own tests are in xtask/src/flash.rs.
        self.xtask = self.dir / "xtask"
        self.xtask.write_text(f'#!/bin/sh\nhead -c {0x240000} "$3" > "$4"\n')
        self.xtask.chmod(0o755)

    def unit(self, name, **cut):
        path = self.dir / f"{name}.flash"
        if not path.exists():
            path.write_bytes(self.before)
        return relayout.OnFile(path, **cut)

    def carry(self, unit, name, new=None):
        """What it said."""
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            relayout.carry(unit, str(self.dir / name), new or self.new, self.rune, self.table, str(self.xtask))
        return out.getvalue()

    def check(self, flash):
        self.assertEqual(relayout.starts(flash), 0x10000)
        self.assertEqual(relayout.entries(flash)[0x40, 2], (install.RECORDS, 0x240000))
        self.assertEqual(flash[install.RECORDS:][:0x240000], self.before[0xB10000:][:0x240000])
        self.assertEqual(flash[0xB000:0xF000], self.before[0xB000:0xF000])
        self.assertEqual(flash[0xED0000:0xFF0000], self.before[0xED0000:0xFF0000])
        self.assertEqual(flash[install.RUNE:][:len(self.rune)], self.rune)

    def test_it_can_be_cut_anywhere_and_repeated(self):
        whole = self.unit("whole")
        self.assertEqual(relayout.starts(whole.flash), 0x410000)
        self.carry(whole, "whole")
        self.check(whole.flash)
        for at, _ in OLD_STORES:
            self.assertEqual(os.stat(self.dir / f"whole-{at:#x}.bin").st_mode & 0o777, 0o600)
        # A second run finds all in place.
        self.assertEqual(self.carry(whole, "whole").count("is there"), 7)
        writes = 5
        for cut in range(1, writes + 1):
            for written in (0, 0.5, 1):
                with self.subTest(cut=cut, written=written):
                    name = f"cut{cut}-{written}"
                    with self.assertRaises(SystemExit):
                        self.carry(self.unit(name, cut=cut, written=written), name)
                    start = relayout.starts(self.unit(name).flash)
                    # Only the table takes the start away, while it is erased.
                    want = None if (cut, written) == (writes, 0) else 0x410000 if cut == 1 else 0x10000
                    self.assertEqual(start, want)
                    self.carry(self.unit(name), name)
                    self.check(self.unit(name).flash)
                    (self.dir / f"{name}.flash").unlink()

    def test_what_changed_since_the_copy_is_copied_again(self):
        with self.assertRaises(SystemExit):
            self.carry(self.unit("a", cut=1), "a")
        unit = self.unit("a")
        unit.flash[0xB10000:0xB10004] = b"new!"
        self.before = bytes(unit.flash)
        self.assertEqual(self.carry(unit, "a").count("copied"), 2)
        self.check(unit.flash)

    def test_it_refuses(self):
        def refuses(unit, name, **more):
            flash = bytes(unit.flash)
            with self.assertRaises(SystemExit) as e:
                self.carry(unit, name, **more)
            self.assertIn("Nothing was written", str(e.exception))
            self.assertEqual(unit.flash, flash)

        # The firmware in use lies where the first write goes.
        unit = self.unit("first")
        unit.flash[0x9000:0x9020], unit.flash[0xA000:0xA020] = install.record(3, 2), install.record(2, 2)
        refuses(unit, "first")
        # Begun, and the copies are gone.
        unit = self.unit("lost")
        self.carry(unit, "lost")
        os.unlink(self.dir / "lost-0xb10000.bin")
        refuses(unit, "lost")
        # The records cannot be carried over.
        self.xtask.write_text("#!/bin/sh\nexit 1\n")
        refuses(self.unit("bad"), "bad")

    def test_the_real_esptool_takes_these_calls(self):
        python = install.python_with_esptool()
        if not python:
            self.skipTest("no esptool here")
        check = "import inspect, esptool.loader as l; inspect.signature(l.ESPLoader.flash_md5sum).bind(0, 0, 0)"
        install.subprocess.run([python, "-c", check], check=True)


if __name__ == "__main__":
    unittest.main()
