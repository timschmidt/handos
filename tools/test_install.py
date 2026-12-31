#!/usr/bin/env python3
"""Tests for install.py, without any hardware: python3 -B tools/test_install.py"""
import os
import subprocess
import tempfile
import unittest
import unittest.mock
from pathlib import Path

import install


class FakeTool:
    """In place of esptool.cmds: notes what is asked of the chip."""

    def __init__(self, short=False, deaf=False):
        self.done, self.wrote, self.short, self.deaf, self._port = [], None, short, deaf, self

    def connect_esp(self, connect_attempts, open_port_attempts, **_):
        assert connect_attempts == open_port_attempts == 1
        self.done.append("connect")
        if self.deaf:
            raise OSError("no answer")
        return self

    def run_stub(self, chip):
        self.done.append("stub")
        return chip

    def attach_flash(self, _):
        self.done.append("attach")

    def read_flash(self, _, at, length, __):
        self.done.append("read")
        if at == install.TABLE:
            with tempfile.TemporaryDirectory() as d:
                return install.table(Path(d, "table")).read_bytes().ljust(length, b"\xff")
        return bytes([at >> 12 & 255]) * (length - self.short)

    def write_flash(self, _, all_, **__):
        self.done.append("write")
        self.wrote = all_

    def reset_chip(self, _, __):
        self.done.append("start")

    def close(self):
        self.done.append("close")


def fake_sys(folder):
    """One controller with the unit and a disk behind a hub, another disk on a
    second controller, and one inside the PC."""
    root = Path(folder)
    usb = root / "devices/pci0000:00/0000:02:00.0"
    places = {
        "sda": usb / "usb2/2-1/2-1.1/2-1.1:1.0/host0/block/sda",
        "sdb": root / "devices/pci0000:00/0000:00:14.0/usb3/3-1/3-1:1.0/host1/block/sdb",
        "nvme0n1": root / "devices/pci0000:00/0000:01:00.0/nvme/nvme0/nvme0n1",
    }
    (root / "block").mkdir()
    for name, place in places.items():
        place.mkdir(parents=True)
        stat(place, 100, 0)
        os.symlink(place, root / "block" / name)
    tty = usb / "usb1/1-1/1-1.4/1-1.4.1/1-1.4.1:1.0"
    tty.mkdir(parents=True)
    (tty.parent / "idVendor").write_text("303a\n")
    (tty.parent / "idProduct").write_text("1001\n")
    (root / "class/tty/ttyACM0").mkdir(parents=True)
    os.symlink(tty, root / "class/tty/ttyACM0/device")
    return root


def stat(place, sectors, waiting):
    (place / "stat").write_text(f"  5 0 40 1 7 0 {sectors} 2 {waiting} 3 4 0 0 0 0 0 0\n")


class Install(unittest.TestCase):
    def test_records_are_what_the_boot_loader_reads(self):
        # The CRCs of crates/hand-update/src/boot.rs, which are otatool.py's.
        b = install.boot_data()
        self.assertEqual(len(b), 0x2000)
        self.assertEqual(b[:32], bytes.fromhex("01000000" + "ff" * 20 + "02000000" + "9a984347"))
        self.assertEqual(b[4096:4128], bytes.fromhex("02000000" + "ff" * 20 + "00000000" + "7437f655"))
        self.assertEqual(set(b[32:4096] + b[4128:]), {0xFF})

    def test_only_disks_of_the_same_controller_count(self):
        with tempfile.TemporaryDirectory() as d:
            root = fake_sys(d)
            self.assertEqual([x.name for x in install.disks_beside("/dev/ttyACM0", root)], ["sda"])
            with self.assertRaises(SystemExit):
                install.disks_beside("/dev/ttyY", root)
            # A phone has the port.
            next(root.glob("devices/**/idVendor")).write_text("18d1\n")
            with self.assertRaises(SystemExit):
                install.disks_beside("/dev/ttyACM0", root)

    def test_a_disk_that_is_written_is_seen(self):
        with tempfile.TemporaryDirectory() as d:
            disks = install.disks_beside("/dev/ttyACM0", fake_sys(d))
            naps = []
            self.assertEqual(install.busy_disks(disks, 5, naps.append), [])
            self.assertEqual(len(naps), 5)
            # In the last second of watching.
            later = lambda _: (naps.append(1), len(naps) == 10 and stat(disks[0], 101, 0))  # noqa: E731
            self.assertEqual(install.busy_disks(disks, 5, later), ["sda"])
            # Nothing finished yet, but on its way.
            stat(disks[0], 101, 1)
            self.assertEqual(install.busy_disks(disks, 0), ["sda"])

    def test_a_firmware_without_guard_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            elf = Path(d, "x.elf")
            elf.write_bytes(b"\x7fELF nothing")
            with self.assertRaises(SystemExit):
                install.image(elf, Path(d, "x.bin"), False)
            elf.write_bytes(install.GUARD)
            with self.assertRaises(SystemExit):
                install.image(elf, Path(d, "x.bin"), True)

    def test_a_release_without_its_key_is_refused(self):
        source = (install.ROOT / "fw/src/update.rs").read_text()
        self.assertIn(install.CHECK_ONLY.decode(), source)
        with tempfile.TemporaryDirectory() as d:
            elf = Path(d, "x.elf")
            elf.write_bytes(install.CHECK_ONLY)
            with self.assertRaisesRegex(SystemExit, "only for checks"):
                install.image(elf, Path(d, "x.bin"), True)

    def test_the_boot_data_come_last(self):
        c = install.command("/dev/ttyX", "t", [(0x500000, Path("n")), (0x9000, Path("b"))], save="s")
        self.assertEqual(c[1:], [install.CHILD, "0", "/dev/ttyX", "t", "s", "0x500000", "n", "0x9000", "b"])

    def test_one_connection_copies_then_writes_then_starts(self):
        with tempfile.TemporaryDirectory() as d:
            name, all_ = f"{d}/old", [(0x500000, "n"), (0x9000, "b")]
            table = install.table(Path(d, "table"))
            tool = FakeTool()
            install.transfer(tool, "/dev/ttyX", table, all_, name)
            # The first of the three is the partition table.
            self.assertEqual(" ".join(tool.done), "connect stub attach read read read write start close")
            self.assertEqual(tool.wrote, all_)
            for at, length in install.STORES:
                copy = Path(f"{name}-{at:#x}.bin")
                self.assertEqual(copy.read_bytes(), bytes([at >> 12 & 255]) * length)
                self.assertEqual(copy.stat().st_mode & 0o777, 0o600)
            # A copy is never written over, and a copy that failed stops all.
            for tool in FakeTool(), FakeTool(short=True):
                with self.assertRaises((FileExistsError, RuntimeError)):
                    install.transfer(tool, "/dev/ttyX", table, all_, name)
                self.assertNotIn("write", tool.done)
                self.assertEqual(tool.done.count("connect"), 1)
                self.assertEqual(tool.done[-2:], ["start", "close"])

    def test_other_partitions_are_left_alone(self):
        tool = FakeTool()
        with tempfile.TemporaryDirectory() as d:
            Path(d, "t").write_bytes(b"another table")
            with self.assertRaises(RuntimeError):
                install.transfer(tool, "/dev/ttyX", Path(d, "t"), [(0x9000, "b")], "")
        self.assertNotIn("write", tool.done)

    def test_a_failed_connection_is_not_repeated(self):
        tool = FakeTool(deaf=True)
        with self.assertRaises(OSError):
            install.transfer(tool, "/dev/ttyX", "", [], "")
        self.assertEqual(tool.done, ["connect"])

    def test_the_real_esptool_takes_these_calls(self):
        python = install.python_with_esptool()
        if not python:
            self.skipTest("no esptool here")
        check = """if True:
            import inspect, esptool.cmds as t
            def fits(f, *a, **k): inspect.signature(f).bind(*a, **k)
            fits(t.connect_esp, port="", chip="", connect_attempts=1, open_port_attempts=1)
            fits(t.run_stub, 0); fits(t.attach_flash, 0); fits(t.read_flash, 0, 0, 0, None)
            fits(t.write_flash, 0, [], flash_freq="", flash_mode="", flash_size=""); fits(t.reset_chip, 0, "")"""
        subprocess.run([python, "-c", check], check=True)

    def test_it_waits_for_a_new_connection(self):
        with tempfile.TemporaryDirectory() as d:
            root, clock = fake_sys(d), [0.0]
            usb = Path(os.path.realpath(root / "class/tty/ttyACM0/device")).parent
            (usb / "devnum").write_text("37")
            disk = Path(os.path.realpath(root / "block/sda"))
            what = {}

            def sleep(s):
                clock[0] += s
                for at in [t for t in what if t <= clock[0]]:
                    what.pop(at)()

            def wait(seconds, events):
                what.clear()
                what.update({clock[0] + t: f for t, f in events.items()})
                begin = clock[0]
                with unittest.mock.patch("os.access", return_value=True):
                    port = install.next_start(seconds, 10, str(root), lambda: clock[0], sleep)
                return port, round(clock[0] - begin)

            new = lambda n: lambda: (usb / "devnum").write_text(str(n))
            # Nothing happens: the old connection is never used.
            self.assertEqual(wait(30, {}), (None, 30))
            self.assertEqual(wait(60, {20: new(38)}), ("/dev/ttyACM0", 20))
            # The disk was written 5 s before: only the next start counts.
            events = {15: lambda: stat(disk, 900, 0), 20: new(39), 40: new(40)}
            self.assertEqual(wait(60, events), ("/dev/ttyACM0", 40))
            # It is not connected at all when the waiting begins.
            link = root / "class/tty/ttyACM0/device"
            goal = os.readlink(link)
            os.remove(link)
            self.assertEqual(wait(60, {20: lambda: os.symlink(goal, link)}), ("/dev/ttyACM0", 20))
            # Somebody else's device in its place is not the unit.
            self.assertEqual(wait(30, {5: lambda: (usb / "idVendor").write_text("18d1"), 6: new(41)}), (None, 30))


if __name__ == "__main__":
    unittest.main()
