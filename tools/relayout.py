#!/usr/bin/env python3
"""Carry the bench unit over to the larger slots, with one single connection.

  relayout.py NAME NEW.elf RUNE.bin [--at-next-start S] [--make-only]
  relayout.py NAME NEW.elf RUNE.bin --on-file FLASH.bin [--cut N]

NAME-0xb000.bin and NAME-0xb10000.bin are the copies of the unit's stores. The
first run makes them, so give it a NAME that is not used yet. Every other run
takes them as they are, unless the old firmware ran again meanwhile and changed
something: then they are made anew, and the former ones end in .older. They
hold private data. NEW.elf and RUNE.bin are built for the new partitions
(fw/partitions.csv); take the same two for every run.

It can be repeated as a whole at any time: also when it was cut off anywhere,
and when the unit does not start any more, as the chip's own loader answers
then. What is there already is not written again. The order:

  1  ota_0    the unit still starts its old firmware from ota_1, with all data
  2  otadata  from here it starts the new one. That sees that the table is not
              its own, keeps to its memory and leaves the stores alone
  3  rune, records, and the other stores if they are not as in the copies
  4  table    4 KB, last of all. Only a cut in this moment, or before the table
              is whole, leaves a unit that does not start: repeat the command

--on-file does all this to a copy of the whole flash instead, and says what
the boot loader would start. --cut N stops in the N-th write, after the part
--written of it (0 to 1; 0 is: only erased).
"""
import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

import install

TABLE = install.TABLE
OLD_SLOT_1, OLD_RECORDS, OLD_STORES = 0x410000, 0xB10000, 0x4E0000
OLD_RECORDS_SIZE = 0x3C0000
LOCK, MESSAGES = (0xB000, 0x4000), 0xED0000
SECTOR = 4096
CHILD = "--child"


def crc_ok(record):
    return record[28:32] == install.record(struct.unpack_from("<I", record)[0], 0)[28:32]


def entries(flash):
    """The partitions, as (type, subtype): (offset, length)."""
    found = {}
    for i in range(0, 0xC00, 32):
        magic, kind, sub, at, length = struct.unpack_from("<HBBII", flash, TABLE + i)
        if magic == 0x50AA:
            found[kind, sub] = (at, length)
    return found


def image_ok(flash, at, room):
    """What the boot loader checks of a firmware."""
    if flash[at] != 0xE9:
        return False
    end, total = at + 24, 0xEF
    for _ in range(flash[at + 1]):
        length = struct.unpack_from("<I", flash, end + 4)[0]
        if end + 8 + length > at + room:
            return False
        for b in struct.iter_unpack("<I", flash[end + 8:end + 8 + length]):
            total ^= b[0] & 0xFF ^ b[0] >> 8 & 0xFF ^ b[0] >> 16 & 0xFF ^ b[0] >> 24
        end += 8 + length
    end = at + (end - at) // 16 * 16 + 16
    sound = flash[end - 1] == total
    return sound and flash[end:end + 32] == hashlib.sha256(flash[at:end]).digest()


def order(flash):
    """The slots in the order in which the boot loader tries them."""
    table = entries(flash)
    if (1, 0) not in table or (0, 0x10) not in table:
        return []
    at, best = table[1, 0][0], (0, 0)
    for i in (0, 1):
        r = flash[at + i * SECTOR:at + i * SECTOR + 32]
        number, state = struct.unpack_from("<I", r)[0], struct.unpack_from("<I", r, 24)[0]
        # 3 and 4: that firmware was given up.
        if number != 0xFFFFFFFF and crc_ok(r) and state not in (3, 4):
            best = max(best, (number, (number - 1) % 2))
    return [table[0, 0x10 + s] for s in (best[1], 1 - best[1]) if (0, 0x10 + s) in table]


def starts(flash):
    """Where the firmware lies that would start, or None."""
    return next((at for at, room in order(flash) if image_ok(flash, at, room)), None)


class Unit:
    """The unit, through esptool."""

    def __init__(self, tool, chip):
        self.tool, self.chip = tool, chip

    def read(self, at, length):
        data = self.tool.read_flash(self.chip, at, length, None)
        if data is None or len(data) != length:
            sys.exit("The copy is not whole, so nothing was written.")
        return data

    def holds(self, at, data):
        return self.chip.flash_md5sum(at, len(data)) == hashlib.md5(data).hexdigest()

    def write(self, at, data):
        self.tool.write_flash(self.chip, [(at, data)], flash_freq="keep", flash_mode="keep", flash_size="keep")


class OnFile:
    """A copy of the whole flash that stands for the unit."""

    def __init__(self, path, cut=0, written=0.5):
        self.path, self.left, self.written = path, cut, written
        self.flash = bytearray(Path(path).read_bytes())
        if len(self.flash) != 16 << 20:
            sys.exit(f"{path} is no copy of 16 MB")

    def read(self, at, length):
        return bytes(self.flash[at:at + length])

    def holds(self, at, data):
        return self.flash[at:at + len(data)] == data

    def write(self, at, data):
        self.left -= 1
        end = at + -(-len(data) // SECTOR) * SECTOR
        self.flash[at:end] = b"\xff" * (end - at)
        n = int(len(data) * self.written) if self.left == 0 else len(data)
        self.flash[at:at + n] = data[:n]
        Path(self.path).write_bytes(self.flash)
        if self.left == 0:
            print(f"cut off at {at:#x}, after {n} of {len(data)} bytes")
            raise SystemExit(3)


def keep(path, data):
    """A file for its owner alone, there as a whole or not at all."""
    part = f"{path}.part"
    fd = os.open(part, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.rename(part, path)


def carry(unit, name, new, rune, table, xtask):
    """All of it. Can stop anywhere, and begin again."""
    copies = [(f"{name}-{at:#x}.bin", at, length) for at, length in (LOCK, (OLD_RECORDS, OLD_STORES))]
    start = bytearray(b"\xff" * install.SLOT_0)
    start[TABLE:TABLE + SECTOR] = unit.read(TABLE, SECTOR)
    start[install.OTADATA:install.OTADATA + 2 * SECTOR] = unit.read(install.OTADATA, 2 * SECTOR)
    first = order(start)[:1]
    old_table = entries(start).get((0x40, 2)) == (OLD_RECORDS, OLD_RECORDS_SIZE)
    if old_table and first and first[0][0] == install.SLOT_0 and not unit.holds(install.SLOT_0, new):
        sys.exit("The unit runs from its first slot, which would be overwritten first. Take the same NEW.elf as"
                 " before. If this is the first run: install a firmware with the install.py of the old layout and"
                 " let it pass its trial. Nothing was written.")
    # Only the old firmware changes the old stores, and nothing of ours has been
    # written there while that is the one to start.
    untouched = old_table and bool(first) and first[0][0] == OLD_SLOT_1
    there = all(os.path.exists(f) for f, _, _ in copies)
    if not there and not untouched:
        sys.exit(f"This unit was begun already, or has unknown partitions, and {copies[0][0]} and {copies[1][0]} are"
                 " not both there. Nothing was written.")
    if not there or untouched and not all(unit.holds(at, Path(f).read_bytes()) for f, at, _ in copies):
        data = [unit.read(at, length) for _, at, length in copies]
        for (f, at, length), d in zip(copies, data):
            if os.path.exists(f):
                os.replace(f, f"{f}.older")
            keep(f, d)
            print(f"copied {length} bytes from {at:#x}", flush=True)
    lock, stores = (Path(f).read_bytes() for f, _, _ in copies)
    if (len(lock), len(stores)) != (LOCK[1], OLD_STORES):
        sys.exit("The copies do not have the right lengths. Nothing was written.")

    # Before the first write everything is ready and compared.
    records = f"{name}-records.bin"
    if subprocess.run([xtask, "flash", "records", copies[1][0], records]).returncode:
        sys.exit("The records could not be carried over. Nothing was written.")

    pieces = [
        ("firmware", install.SLOT_0, new),
        ("boot data", install.OTADATA, (install.record(1, install.VALID)).ljust(2 * SECTOR, b"\xff")),
        # All of the place, as old records lie there.
        ("rune", install.RUNE, rune.ljust(install.RUNE_SIZE, b"\xff")),
        ("records", install.RECORDS, Path(records).read_bytes()),
        ("lock", LOCK[0], lock),
        ("messages, settings", MESSAGES, stores[MESSAGES - OLD_RECORDS:]),
        ("table", TABLE, table),
    ]
    for what, at, data in pieces:
        if unit.holds(at, data):
            print(f"{at:#010x} {len(data):9} bytes  {what}: is there", flush=True)
            continue
        print(f"{at:#010x} {len(data):9} bytes  {what}", flush=True)
        unit.write(at, data)
        if not unit.holds(at, data):
            sys.exit(f"{what} does not read back. Repeat the command.")
    print("All is in its place.")


def make(new, rune, folder):
    """The files for the new layout, and the tool that carries the records."""
    firmware = install.image(new, folder / "new.bin", True).read_bytes()
    # It has to start under the old table too, and must not reach the old one.
    if len(firmware) > OLD_SLOT_1 - install.SLOT_0:
        sys.exit("The new firmware reaches into the old second slot. Nothing was done.")
    if b"hand_flash another layout" not in Path(new).read_bytes():
        sys.exit(f"{new} does not say that it leaves the stores alone under the old table (fw/src/flash.rs)."
                 " Nothing was done.")
    image = Path(rune).read_bytes()
    entry = struct.unpack_from("<I", image, 16)[0] - 0x43000000
    if image[:4] != b"HRim" or not install.RUNE <= entry < install.RECORDS:
        sys.exit(f"{rune} is not made for the new place. Nothing was done.")
    if len(image) > install.RUNE_SIZE - 2 * SECTOR:
        sys.exit(f"{rune} is too long. Nothing was done.")
    install.table(folder / "table.bin")
    run = subprocess.run(["cargo", "build", "--quiet", "-p", "xtask", "--message-format=json-render-diagnostics"],
                         cwd=install.ROOT, check=True, stdout=subprocess.PIPE, text=True)
    built = [m["executable"] for m in map(json.loads, run.stdout.splitlines()) if m.get("executable")]
    (folder / "rune.bin").write_bytes(image)
    return [folder / "new.bin", folder / "rune.bin", folder / "table.bin", built[-1]]


def child(seconds, port, name, *files):
    """In a process of its own, with esptool loaded beforehand."""
    import esptool.cmds as tool
    if float(seconds):
        print(f"Restart the unit now. Waiting for {seconds} s.", flush=True)
        port = install.next_start(float(seconds), 10)
        if not port:
            sys.exit("It did not start again while the disks were quiet, so nothing was sent.")
    new, rune, table = (Path(f).read_bytes() for f in files[:3])
    chip = tool.connect_esp(port=port, chip="esp32s3", connect_attempts=1, open_port_attempts=1)
    try:
        chip = tool.run_stub(chip)
        tool.attach_flash(chip)
        carry(Unit(tool, chip), name, new, rune, table, files[3])
    finally:
        tool.reset_chip(chip, "hard-reset")
        chip._port.close()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("name")
    p.add_argument("new")
    p.add_argument("rune")
    p.add_argument("--on-file", metavar="FLASH.bin")
    p.add_argument("--cut", type=int, default=0, metavar="N")
    p.add_argument("--written", type=float, default=0.5, metavar="PART")
    p.add_argument("--make-only", action="store_true", help="make and check the files; touch no port")
    install.common_options(p)
    args = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="handos-relayout-") as d:
        files = make(args.new, args.rune, Path(d))
        if args.on_file:
            unit = OnFile(args.on_file, args.cut, args.written)
            try:
                return carry(unit, args.name, *(f.read_bytes() for f in files[:3]), files[3])
            finally:
                at = starts(unit.flash)
                print("It would not start: only the chip's own loader answers." if at is None else
                      f"It would start the firmware at {at:#x}.")
        if args.make_only:
            return print("The files are good. No port was touched.")
        install.on_the_unit(args, [__file__, CHILD, str(args.at_next_start), args.port, args.name, *map(str, files)],
                            "Do not reset USB. The same command can be repeated; if it fails again, ask the owner.")


if __name__ == "__main__":
    child(*sys.argv[2:]) if sys.argv[1:2] == [CHILD] else main()
