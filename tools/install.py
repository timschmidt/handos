#!/usr/bin/env python3
"""Put a firmware on trial onto the bench unit, with one single connection.

  install.py NEW.elf [--old OLD.elf] [--rune rune.bin] [--fresh] [--save NAME]
             [--at-next-start S] [--dry-run]

NEW goes into the second slot and starts next. It counts its own starts, and
after three that did not get well the firmware in the first slot is back
(crates/hand-trial). --old writes that one too, --rune the Rune image, and
--fresh erases lock, records, messages and settings; --save first copies them
to new files NAME-0x….bin on this PC, which can hold secrets. The boot loader and the
partition table stay as they are.

--at-next-start is for a unit whose firmware or USB hangs soon after its start:
it only reads /sys until the unit connects anew, at most S seconds, and goes on
then if the disks have been quiet for 10 s. Somebody has to restart the unit
from its power menu, or its watchdog does.

This never resets USB. It tries to connect once. If that fails, do not run it
again: ask the owner. It also refuses while a disk on the same USB controller
is written; only the owner may decide on --owner-allows-busy-disk.

Needs esptool, in the Python that runs this or in fw/target/esptool:

  python3 -m venv fw/target/esptool
  fw/target/esptool/bin/pip install esptool==5.7.0
"""
import argparse
import fcntl
import importlib.util
import os
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

import check_paths

ROOT = Path(__file__).resolve().parent.parent
# fw/build.rs compares these with fw/partitions.csv.
TABLE, OTADATA, SLOT_0, SLOT_1, SLOT_SIZE = 0x8000, 0x9000, 0x10000, 0x4D0000, 0x4C0000
RUNE, RUNE_SIZE, RECORDS = 0x990000, 0x300000, 0xC90000
# (start, length): lock, and records to settings.
STORES = ((0xB000, 0x4000), (RECORDS, 0x360000))
# What the guard of the charger says: nothing without it may be installed.
GUARD = b"hand_charge limits set"
TRIAL = b"hand_trial slot="
# fw/src/update.rs: a release without its key, to look at.
CHECK_ONLY = b"HandOS for checks only."
VALID, NEW = 2, 0
CHILD = "--child"


def record(number, state):
    """One record of the boot data; slot (number - 1) % 2 starts."""
    seq = struct.pack("<I", number)
    return seq + b"\xff" * 20 + struct.pack("<II", state, zlib.crc32(seq, 0xFFFFFFFF))


def boot_data():
    """The first slot is good, the second is new and comes next."""
    return b"".join(r.ljust(4096, b"\xff") for r in (record(1, VALID), record(2, NEW)))


def controller(path):
    """The part of a /sys path up to the USB controller, or None."""
    parts = Path(os.path.realpath(path)).parts
    for i, p in enumerate(parts):
        if p.startswith("usb") and p[3:].isdigit():
            return Path(*parts[:i])
    return None


def disks_beside(port, sys_dir="/sys"):
    """The disks on the same USB controller as `port`, as folders of /sys."""
    ours = controller(f"{sys_dir}/class/tty/{os.path.basename(os.path.realpath(port))}/device")
    if ours is None:
        sys.exit(f"{port} is not there, or not on USB. Nothing was done.")
    # A phone on the same hub gets such a port as well.
    usb = Path(os.path.realpath(f"{sys_dir}/class/tty/{os.path.basename(os.path.realpath(port))}/device")).parent
    if [(usb / n).read_text().strip() for n in ("idVendor", "idProduct")] != ["303a", "1001"]:
        sys.exit(f"{port} is not the USB port of an ESP32-S3. Nothing was done.")
    return [b for b in sorted(Path(sys_dir, "block").iterdir()) if controller(b) == ours]


def written(disk):
    """Sectors written so far, and requests on their way."""
    f = (disk / "stat").read_text().split()
    return int(f[6]), int(f[8])


def busy_disks(disks, seconds, sleep=time.sleep):
    """Those that are written while we watch."""
    before, busy = {d: written(d)[0] for d in disks}, set()
    for i in range(seconds + 1):
        for d in disks:
            sectors, waiting = written(d)
            if waiting or sectors != before[d]:
                busy.add(d.name)
        if busy == {d.name for d in disks}:
            break
        if i < seconds:
            sleep(1)
    return sorted(busy)


def image(elf, out, trial):
    """The file for a slot, made from an ELF file."""
    data = Path(elf).read_bytes()
    if CHECK_ONLY in data:
        sys.exit(f"{elf} is only for checks: it was built with HANDOS_CHECK_ONLY. Nothing was done.")
    if GUARD not in data:
        sys.exit(f"{elf} does not set the limits of the charger (fw/src/charge.rs). Nothing was done.")
    if trial and TRIAL not in data:
        sys.exit(f"{elf} does not know how to go back (fw/src/trial.rs). Nothing was done.")
    subprocess.run(["espflash", "save-image", "--skip-update-check", "--chip", "esp32s3", "-s", "16mb",
                    "-m", "dio", "-f", "80mhz", str(elf), str(out)], check=True, stdout=subprocess.DEVNULL)
    size = out.stat().st_size
    if size > SLOT_SIZE or out.read_bytes()[:1] != b"\xe9":
        sys.exit(f"{elf} makes no image that fits into a slot. Nothing was done.")
    if check_paths.paths(out.read_bytes()):
        print(f"{elf} names folders of this PC. Do not give it to anybody (tools/check_paths.py).")
    return out


def table(out):
    """The partition table as it lies in the flash."""
    subprocess.run(["espflash", "partition-table", "--to-binary", "-o", str(out), str(ROOT / "fw/partitions.csv")],
                   check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return out


def pieces(args, folder):
    """What goes where. The boot data last: until then the present start stays."""
    all_ = [(SLOT_1, image(args.new, folder / "new.bin", True))]
    if args.rune:
        all_.append((RUNE, Path(args.rune)))
    if args.fresh:
        for i, (at, length) in enumerate(STORES):
            (folder / f"empty{i}.bin").write_bytes(b"\xff" * length)
            all_.append((at, folder / f"empty{i}.bin"))
    if args.old:
        all_.append((SLOT_0, image(args.old, folder / "old.bin", False)))
    (folder / "boot.bin").write_bytes(boot_data())
    all_.append((OTADATA, folder / "boot.bin"))
    return all_


def find_unit(sys_dir="/sys"):
    """The port of the unit and the number of its present connection, by
    reading /sys alone, or None. A phone on the same hub has such a port too."""
    for t in sorted(Path(sys_dir, "class/tty").glob("ttyACM*")):
        usb = Path(os.path.realpath(t / "device")).parent
        try:
            ids = [(usb / n).read_text().strip() for n in ("idVendor", "idProduct", "devnum")]
        except OSError:
            continue
        if ids[:2] == ["303a", "1001"]:
            return f"/dev/{t.name}", ids[2]
    return None


def next_start(seconds, quiet, sys_dir="/sys", now=time.monotonic, sleep=time.sleep):
    """Wait until the unit has a new connection, which it gets when it starts,
    while no disk beside it was written for `quiet` seconds. Returns its port,
    or None. Touches no port: one that is stuck must be left alone."""
    begin = now()
    old, last, before = find_unit(sys_dir), {}, {}
    while now() < begin + seconds:
        # All disks on USB: until it is there, nobody knows beside which it is.
        for d in Path(sys_dir, "block").iterdir():
            if not controller(d):
                continue
            try:
                sectors, waiting = written(d)
            except (OSError, IndexError):
                continue  # unplugged: it cannot be harmed
            if waiting or before.get(d.name) != sectors:
                last[d.name] = now()
            before[d.name] = sectors
        unit = find_unit(sys_dir)
        if unit and unit != old and os.access(unit[0], os.W_OK):
            beside = disks_beside(unit[0], sys_dir)
            if all(now() - last.get(d.name, now()) >= quiet for d in beside):
                return unit[0]
            print("It started, but a disk beside it was just written: waiting for the next start.", flush=True)
            old = unit
        sleep(0.05)
    return None


def transfer(tool, port, partitions, all_, save):
    """One connection: copy the stores, write everything, start the unit."""
    chip = tool.connect_esp(port=port, chip="esp32s3", connect_attempts=1, open_port_attempts=1)
    try:
        chip = tool.run_stub(chip)
        tool.attach_flash(chip)
        want = Path(partitions).read_bytes()
        if (tool.read_flash(chip, TABLE, 4096, None) or b"")[:len(want)] != want:
            raise RuntimeError("The unit has other partitions: see tools/relayout.py. Nothing was written.")
        if save:
            for at, length in STORES:
                data = tool.read_flash(chip, at, length, None)
                if data is None or len(data) != length:
                    raise RuntimeError("The copy is not whole, so nothing was written.")
                fd = os.open(f"{save}-{at:#x}.bin", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                with os.fdopen(fd, "wb") as f:
                    f.write(data)
                print(f"copied {length} bytes from {at:#x}", flush=True)
        tool.write_flash(chip, all_, flash_freq="keep", flash_mode="keep", flash_size="keep")
    finally:
        # Also after an error: the boot data come last, so the unit still has a
        # firmware to start, or its loader waits.
        tool.reset_chip(chip, "hard-reset")
        chip._port.close()


def child(seconds, port, partitions, save, *arguments):
    """Runs esptool in this process, loaded beforehand: starting it takes longer
    than the unit may live."""
    import esptool.cmds
    if float(seconds):
        print(f"Restart the unit now. Waiting for {seconds} s.", flush=True)
        port = next_start(float(seconds), 10)
        if not port:
            sys.exit("It did not start again while the disks were quiet, so nothing was sent.")
        print("It started. Connecting.", flush=True)
    all_ = [(int(at, 16), f) for at, f in zip(arguments[::2], arguments[1::2], strict=True)]
    transfer(esptool.cmds, port, partitions, all_, save)


def python_with_esptool():
    if importlib.util.find_spec("esptool"):
        return sys.executable
    own = ROOT / "fw/target/esptool/bin/python"
    return str(own) if own.exists() else None


def command(port, partitions, all_, wait=0, save=""):
    c = [__file__, CHILD, str(wait), port, str(partitions), str(save)]
    for at, f in all_:
        c += [hex(at), str(f)]
    return c


def common_options(p):
    p.add_argument("--at-next-start", type=int, default=0, metavar="S")
    p.add_argument("--port", default=os.environ.get("HAND_PORT", "/dev/ttyACM0"))
    p.add_argument("--watch", type=int, default=35, metavar="S", help="watch the disks so long (35 s)")
    p.add_argument("--owner-allows-busy-disk", action="store_true")


def on_the_unit(args, c, after="Do not try again and do not reset USB: ask the owner."):
    """Runs `c`, a script that opens the port, when nobody else uses the unit
    and no disk beside it is written."""
    python = python_with_esptool()
    if not python:
        sys.exit("esptool is missing, see install.py --help. Nothing was done.")
    held = open("/tmp/handos-bench.lock", "w")  # shared with bench.py
    try:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit("Somebody else is using the unit. Nothing was done.")
    disks = [] if args.at_next_start else disks_beside(args.port)
    if disks:
        print(f"On the same USB controller: {', '.join(d.name for d in disks)}. Watching for {args.watch} s.")
    busy = busy_disks(disks, args.watch)
    if busy and not args.owner_allows_busy_disk:
        sys.exit(f"{', '.join(busy)} is being written. Nothing was done.")
    with subprocess.Popen([python, "-B", *c], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                          errors="replace") as run:
        for line in run.stdout:
            # The unit's address belongs into no log.
            if "MAC" not in line:
                print(line, end="", flush=True)
    if run.returncode:
        sys.exit(f"It failed. {after}")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("new")
    p.add_argument("--old")
    p.add_argument("--rune")
    p.add_argument("--fresh", action="store_true")
    p.add_argument("--save", default="", metavar="NAME")
    p.add_argument("--dry-run", action="store_true", help="make the files and show the command; touch no port")
    common_options(p)
    args = p.parse_args()

    for at, _ in STORES if args.save else ():
        if os.path.exists(f"{args.save}-{at:#x}.bin"):
            sys.exit(f"{args.save}-{at:#x}.bin exists already. Nothing was done.")
    with tempfile.TemporaryDirectory(prefix="handos-install-") as d:
        all_ = pieces(args, Path(d))
        for at, f in all_:
            print(f"{at:#010x} {f.stat().st_size:9} bytes  {f.name}")
        c = command(args.port, table(Path(d) / "table.bin"), all_, args.at_next_start, args.save)
        if args.dry_run:
            return print(" ".join(c))
        on_the_unit(args, c)


if __name__ == "__main__":
    child(*sys.argv[2:]) if sys.argv[1:2] == [CHILD] else main()
