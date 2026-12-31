#!/usr/bin/env python3
"""Let this PC play a Bluetooth LE keyboard, to try HandOS without one.

  play_keyboard.py                  says what it would do, and does nothing
  play_keyboard.py --go [hci1]      does it, until Ctrl-D or Ctrl-C

The name of the adapter is needed if the PC has more than one. The others, and
the devices that belong to them, are left alone.

It needs Linux with BlueZ, an adapter that is switched on and can do Bluetooth
4.2, and Python with `dbus` and `gi`. No root. Ask the owner of the PC first:

WHAT IT SENDS
  Adverts of a keyboard named "HandOS trial", by the Bluetooth radio of the PC,
  with the PC's own Bluetooth address, to everybody within some 10 to 30 m.
  Then the connection with whoever connects. It is encrypted once it is paired.
WHAT IT CHANGES ON THE PC, all of it through the service bluetoothd
  1. A service for keyboards (0x1812) and an advert, as long as it runs.
  2. It answers for pairing (the agent). Other pairings of the PC would ask
     here meanwhile.
  3. If the adapter is not pairable, it is made so.
  4. The device that pairs is remembered by bluetoothd.
HOW IT IS UNDONE, by itself at the end, also after a mistake or Ctrl-C
  1. and 2. are taken back; they also end if the program is killed.
  3. is set back to what it was.
  4. The device is removed, if the PC did not know it before.
  If it was killed (kill -9) only 3. and 4. stay: `bluetoothctl pairable off`,
  and `bluetoothctl remove ADDRESS`. bluetoothd may keep the name of a device it
  has seen in /var/lib/bluetooth/*/cache.
It never switches the adapter on or off, resets nothing, touches no other device
and no cable, and stops no program.

While it runs, a line is typed on the keyboard, with Enter behind it. A line that
begins with a point is keys with names, each pressed and let go, those with a +
together: `.ctrl+c up esc f5`. `.hold a` keeps a down until the next line, `.gone`
ends the connection with it held. The layout is the American one. After `.gone`
bluetoothd 5.88 was seen to end every later connection at once: then start anew
and pair again. To try coming back, switch Bluetooth off and on at the device.
"""
import re
import sys

NAME = "HandOS trial"
KEYBOARD = 0x03C1
BLUEZ = "org.bluez"
ROOT = "/handos_trial"
OBJECTS = "org.freedesktop.DBus.ObjectManager"
PROPERTIES = "org.freedesktop.DBus.Properties"

# The keyboard of HID 1.11, appendix E.6, without its lamps, as report 1.
MAP = bytes.fromhex(
    "05010906a1018501050719e029e71500250175019508810295017508810195067508150025650507190029658100c0"
)
MODIFIERS = {"ctrl": 0xE0, "shift": 0xE1, "alt": 0xE2, "win": 0xE3, "altgr": 0xE6}
NAMED = {
    "enter": 0x28, "esc": 0x29, "backspace": 0x2A, "tab": 0x2B, "space": 0x2C, "caps": 0x39, "home": 0x4A,
    "pageup": 0x4B, "delete": 0x4C, "end": 0x4D, "pagedown": 0x4E, "right": 0x4F, "left": 0x50, "down": 0x51,
    "up": 0x52, **{f"f{n}": 0x39 + n for n in range(1, 13)}, **MODIFIERS,
}
PLAIN = "abcdefghijklmnopqrstuvwxyz1234567890\n\x1b\b\t -=[]\\\0;'`,./"
SHIFTED = "ABCDEFGHIJKLMNOPQRSTUVWXYZ!@#$%^&*()\n\x1b\b\t _+{}|\0:\"~<>?"


def keys_of(c):
    """The keys that make this character on an American keyboard."""
    if c in PLAIN:
        return [PLAIN.index(c) + 4]
    if c in SHIFTED:
        return [0xE1, SHIFTED.index(c) + 4]
    raise ValueError(f"no key for {c!r}")


def named(chord):
    """The keys of `ctrl+c`."""
    out = []
    for k in chord.split("+"):
        if k in NAMED:
            out.append(NAMED[k])
        elif len(k) == 1:
            out += keys_of(k)
        else:
            raise ValueError(f"no key {k!r}")
    return out


def report(keys):
    """What the keyboard says while these keys are down."""
    modifiers = sum(1 << (k - 0xE0) for k in set(keys) if k >= 0xE0)
    rest = [k for k in keys if k < 0xE0][:6]
    return bytes([modifiers, 0, *rest, *[0] * (6 - len(rest))])


def strokes(line):
    """The reports for a line, and whether the last keys stay down."""
    if line == ".gone":
        return [], True
    if line.startswith(".hold "):
        return [report(named(line[6:].strip()))], True
    if line.startswith("."):
        chords = [named(c) for c in line[1:].split()]
    else:
        chords = [keys_of(c) for c in line + "\n"]
    out = []
    for c in chords:
        out += [report(c), report([])]
    return out, False


def choose(objects, wanted):
    """The path and the state of the adapter to use. Never guesses between two."""
    able = {
        path.rsplit("/", 1)[-1]: (path, i["org.bluez.Adapter1"])
        for path, i in objects.items()
        if "org.bluez.LEAdvertisingManager1" in i and "org.bluez.GattManager1" in i
    }
    names = ", ".join(sorted(able))
    if not able:
        raise SystemExit("There is no Bluetooth adapter that can play a keyboard.")
    if wanted is None and len(able) > 1:
        raise SystemExit(f"Say which adapter: {names}")
    if wanted is not None and wanted not in able:
        raise SystemExit(f"No adapter {wanted} that can play a keyboard, only: {names}")
    return able[wanted or names]


class Trial:
    """Everything that is asked of bluetoothd, and taken back. `bus` is another one in the test."""

    def __init__(self, bus, say=print, passkey=None, adapter=None):
        import dbus
        import dbus.service

        self.dbus, self.bus, self.say, self.passkey = dbus, bus, say, passkey
        self.undo, self.listens, self.queue = [], False, []
        self.known, self.met = set(), set()
        self.wanted, self.adapter = adapter, None
        self.make_objects(dbus.service)

    def make_objects(self, service):
        dbus, trial = self.dbus, self
        array = lambda b: dbus.Array([dbus.Byte(x) for x in b], signature="y")  # noqa: E731

        class Thing(service.Object):
            def __init__(self, path, interface, **properties):
                self.path, self.interface, self.properties = path, interface, properties
                super().__init__(trial.bus, path)

            @service.method(PROPERTIES, in_signature="s", out_signature="a{sv}")
            def GetAll(self, interface):
                return self.properties if interface == self.interface else {}

            @service.signal(PROPERTIES, signature="sa{sv}as")
            def PropertiesChanged(self, interface, changed, gone):
                pass

        class Value(Thing):
            def __init__(self, path, interface, value, **more):
                self.value = value
                super().__init__(path, interface, **more)

            @service.method("org.bluez.GattCharacteristic1", in_signature="a{sv}", out_signature="ay")
            def ReadValue(self, options):
                return array(self.value[int(options.get("offset", 0)):])

            @service.method("org.bluez.GattCharacteristic1", in_signature="aya{sv}")
            def WriteValue(self, value, options):
                pass

            @service.method("org.bluez.GattCharacteristic1")
            def StartNotify(self):
                trial.listens = True
                trial.say("The device listens to the keys now. Type a line.")

            @service.method("org.bluez.GattCharacteristic1")
            def StopNotify(self):
                trial.listens = False
                trial.queue.clear()

        class Note(Thing):
            @service.method("org.bluez.GattDescriptor1", in_signature="a{sv}", out_signature="ay")
            def ReadValue(self, options):
                return array(b"\x01\x01"[int(options.get("offset", 0)):])

        class Tree(service.Object):
            @service.method(OBJECTS, out_signature="a{oa{sa{sv}}}")
            def GetManagedObjects(self):
                return {t.path: {t.interface: t.properties} for t in trial.things}

        class Agent(service.Object):
            @service.method("org.bluez.Agent1", in_signature="o", out_signature="u")
            def RequestPasskey(self, device):
                if not trial.is_ours(device):
                    raise dbus.DBusException("not this adapter", name="org.bluez.Error.Rejected")
                trial.say("The device shows a number of six digits.")
                try:
                    return dbus.UInt32(int(trial.passkey()))
                except (ValueError, EOFError) as e:
                    raise dbus.DBusException("no number", name="org.bluez.Error.Rejected") from e

            @service.method("org.bluez.Agent1", in_signature="o")
            def RequestAuthorization(self, device):
                raise dbus.DBusException("only with a number", name="org.bluez.Error.Rejected")

            @service.method("org.bluez.Agent1", in_signature="os")
            def AuthorizeService(self, device, uuid):
                pass

            @service.method("org.bluez.Agent1")
            def Cancel(self):
                trial.say("The pairing was given up.")

            @service.method("org.bluez.Agent1")
            def Release(self):
                pass

        class Advert(Thing):
            @service.method("org.bluez.LEAdvertisement1")
            def Release(self):
                pass

        gatt = "org.bluez.Gatt%s1"
        hid, strings = f"{ROOT}/app/hid", lambda *s: dbus.Array(s, signature="s")
        place = dbus.ObjectPath
        self.report = Value(
            f"{hid}/report", gatt % "Characteristic", report([]), UUID="2a4d", Service=place(hid),
            Flags=strings("encrypt-read", "notify"),
        )
        self.things = [
            Thing(hid, gatt % "Service", UUID="1812", Primary=True),
            Value(f"{hid}/info", gatt % "Characteristic", b"\x11\x01\x00\x02", UUID="2a4a", Service=place(hid),
                  Flags=strings("read")),
            Value(f"{hid}/map", gatt % "Characteristic", MAP, UUID="2a4b", Service=place(hid),
                  Flags=strings("encrypt-read")),
            self.report,
            Note(f"{hid}/report/which", gatt % "Descriptor", UUID="2908",
                 Characteristic=place(f"{hid}/report"), Flags=strings("read")),
            Value(f"{hid}/control", gatt % "Characteristic", b"", UUID="2a4c", Service=place(hid),
                  Flags=strings("write-without-response")),
        ]
        self.tree = Tree(self.bus, f"{ROOT}/app")
        self.agent = Agent(self.bus, f"{ROOT}/agent")
        self.advert = Advert(
            f"{ROOT}/advert", "org.bluez.LEAdvertisement1", Type="peripheral", LocalName=NAME,
            ServiceUUIDs=strings("1812"), Appearance=dbus.UInt16(KEYBOARD),
        )

    def at(self, path, interface):
        return self.dbus.Interface(self.bus.get_object(BLUEZ, path), interface)

    def objects(self):
        return self.at("/", OBJECTS).GetManagedObjects()

    def is_ours(self, path):
        return self.adapter is not None and str(path).startswith(f"{self.adapter}/")

    def devices(self):
        return {p for p, i in self.objects().items() if "org.bluez.Device1" in i and self.is_ours(p)}

    def start(self):
        dbus = self.dbus
        self.adapter, state = choose(self.objects(), self.wanted)
        if not state["Powered"]:
            raise SystemExit("Bluetooth is off on this PC. This program does not switch it on.")
        self.known = self.devices()
        self.bus.add_signal_receiver(
            self.changed, "PropertiesChanged", PROPERTIES, BLUEZ, path_keyword="path"
        )
        agents, agent = self.at("/org/bluez", "org.bluez.AgentManager1"), dbus.ObjectPath(f"{ROOT}/agent")
        # Each thing to undo is noted before it is done: what is not there can be taken back too.
        self.undo.append(("the agent", lambda: agents.UnregisterAgent(agent)))
        agents.RegisterAgent(agent, "KeyboardOnly")
        agents.RequestDefaultAgent(agent)
        if not state["Pairable"]:
            mine = self.at(self.adapter, PROPERTIES)
            self.undo.append(("pairable", lambda: mine.Set("org.bluez.Adapter1", "Pairable", False)))
            mine.Set("org.bluez.Adapter1", "Pairable", True)
        self.undo.append(("the paired device", self.forget))
        # bluetoothd asks us about the objects before it answers, so these two must not wait.
        for what, manager, add, remove, path in [
            ("the service", "GattManager1", "RegisterApplication", "UnregisterApplication", "app"),
            ("the advert", "LEAdvertisingManager1", "RegisterAdvertisement", "UnregisterAdvertisement", "advert"),
        ]:
            to, path = self.at(self.adapter, f"org.bluez.{manager}"), dbus.ObjectPath(f"{ROOT}/{path}")
            self.undo.append((what, lambda to=to, remove=remove, path=path: getattr(to, remove)(path)))
            getattr(to, add)(
                path, {}, reply_handler=lambda what=what: self.say(f"{what}: ready"),
                error_handler=lambda e, what=what: self.say(f"{what}: refused, {e}"),
            )

    def changed(self, interface, values, _gone, path=None):
        if interface != "org.bluez.Device1" or not self.is_ours(path):
            return
        # bluetoothd does not always tell of a connection that others began, but of what follows.
        if values.get("Connected") or values.get("Paired"):
            self.met.add(path)
        if values.get("Connected"):
            self.say("A device is connected.")
        elif "Connected" in values and path in self.met:
            # bluetoothd remembers for a paired device that it listens, and does not tell again.
            self.say("The connection has ended.")
            self.queue.clear()
        if values.get("Paired"):
            self.say("Paired.")

    def forget(self):
        """Only what came while this ran, and was not known before."""
        for path in (self.met & self.devices()) - self.known:
            self.at(self.adapter, "org.bluez.Adapter1").RemoveDevice(path)

    def drop(self):
        for path in self.met & self.devices():
            self.at(path, "org.bluez.Device1").Disconnect()

    def step(self):
        """Sends one report. To be called often."""
        if self.queue and self.listens:
            self.report.value = self.queue.pop(0)
            value = self.dbus.Array([self.dbus.Byte(b) for b in self.report.value], signature="y")
            self.report.PropertiesChanged(self.report.interface, {"Value": value}, [])
        return True

    def type(self, line):
        try:
            reports, _ = strokes(line)
        except ValueError as e:
            return self.say(str(e))
        if line == ".gone":
            return self.drop()
        if not self.listens:
            return self.say("Nobody listens to the keys yet.")
        # Whatever was held is let go.
        self.queue += [report([]), *reports]

    def stop(self):
        while self.undo:
            what, back = self.undo.pop()
            try:
                back()
            except self.dbus.DBusException as e:
                self.say(f"{what}: {e.get_dbus_name()}")
        self.say("Everything is as it was before.")


def main(args):
    if "--go" not in args:
        print(__doc__)
        return 0
    if args[0] != "--go" or len(args) > 2:
        print("play_keyboard.py [--go [ADAPTER]]")
        return 2
    import dbus.mainloop.glib
    from gi.repository import GLib

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    loop = GLib.MainLoop()

    def passkey():
        return re.sub(r"\D", "", input("Type it here: "))

    trial = Trial(dbus.SystemBus(), passkey=passkey, adapter=args[1] if len(args) > 1 else None)

    def line(source, _):
        text = source.readline()
        if not text:
            loop.quit()
            return False
        trial.type(text.rstrip("\n"))
        return True

    try:
        trial.start()
        GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, line)
        GLib.timeout_add(15, trial.step)
        print(f"“{NAME}” can be found now. Ctrl-D ends it.")
        loop.run()
    except KeyboardInterrupt:
        pass
    finally:
        trial.stop()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
