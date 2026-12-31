#!/usr/bin/env python3
"""Tests for play_keyboard.py: python3 -B tools/test_play_keyboard.py

No Bluetooth is used. The second half plays bluetoothd on a message bus of its
own, and is left out where `dbus`, `gi` or `dbus-run-session` are missing.
"""
import os
import shutil
import subprocess
import sys
import unittest

import play_keyboard as pk

INSIDE = "HANDOS_TEST_BUS"


class Keys(unittest.TestCase):
    def test_reports(self):
        self.assertEqual(pk.report([]), bytes(8))
        self.assertEqual(pk.report([0xE1, 4]), b"\x02\0\x04\0\0\0\0\0")
        out, held = pk.strokes("Hi")
        self.assertEqual([r[0] for r in out], [2, 0, 0, 0, 0, 0])
        self.assertEqual([r[2] for r in out], [11, 0, 12, 0, 0x28, 0])
        self.assertFalse(held)

    def test_names(self):
        self.assertEqual(pk.strokes(".ctrl+c up f12")[0][::2],
                         [pk.report([0xE0, 6]), pk.report([0x52]), pk.report([0x45])])
        self.assertEqual(pk.strokes(".hold a"), ([pk.report([4])], True))
        self.assertRaises(ValueError, pk.strokes, "ü")
        self.assertRaises(ValueError, pk.strokes, ".ctrl+nothing")
        self.assertEqual((len(pk.PLAIN), len(pk.SHIFTED)), (53, 53))

    def test_never_guesses_between_two_adapters(self):
        able = {"org.bluez.Adapter1": {}, "org.bluez.LEAdvertisingManager1": {}, "org.bluez.GattManager1": {}}
        one, two = {"/org/bluez/hci1": able}, {"/org/bluez/hci0": able, "/org/bluez/hci1": able}
        self.assertEqual(pk.choose(one, None)[0], "/org/bluez/hci1")
        self.assertEqual(pk.choose(two, "hci1")[0], "/org/bluez/hci1")
        for objects, wanted in [(two, None), (two, "hci7"), (one, "hci0"), ({}, None)]:
            self.assertRaises(SystemExit, pk.choose, objects, wanted)

    def test_nothing_happens_without_go(self):
        out = subprocess.run([sys.executable, "-B", pk.__file__], capture_output=True, text=True, check=True).stdout
        self.assertIn("HOW IT IS UNDONE", out)


def can_play():
    try:
        import dbus.mainloop.glib  # noqa: F401
        from gi.repository import GLib  # noqa: F401
    except ImportError:
        return False
    return shutil.which("dbus-run-session") is not None


@unittest.skipIf(INSIDE in os.environ or not can_play(), "no message bus to play on")
class OnABus(unittest.TestCase):
    def test_everything_is_undone(self):
        # Neither the bus of this PC nor the one of its owner can be reached from in there.
        own = {k: v for k, v in os.environ.items() if not k.startswith("DBUS_")}
        own.update({INSIDE: "1", "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/nowhere"})
        run = ["dbus-run-session", "--", sys.executable, "-B", __file__, "inside"]
        done = subprocess.run(run, capture_output=True, text=True, timeout=60, env=own)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)


def inside():
    """Our program and a bluetoothd that is none, in one process on two connections."""
    import dbus
    import dbus.mainloop.glib
    import dbus.service
    from gi.repository import GLib

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    theirs, ours = dbus.SessionBus(private=True), dbus.SessionBus(private=True)
    name = dbus.service.BusName(pk.BLUEZ, theirs)
    log, state = [], {"Powered": True, "Pairable": False}
    # What belongs to the other adapter must never be touched.
    foreign = "/org/bluez/hci1/dev_foreign"
    devices = {"/org/bluez/hci0/dev_old", foreign}

    class Root(dbus.service.Object):
        @dbus.service.method(pk.OBJECTS, out_signature="a{oa{sa{sv}}}")
        def GetManagedObjects(self):
            adapter = {"org.bluez.Adapter1": dbus.Dictionary(state, signature="sv")}
            for i in ("LEAdvertisingManager1", "GattManager1"):
                adapter[f"org.bluez.{i}"] = dbus.Dictionary({}, signature="sv")
            device = {"org.bluez.Device1": dbus.Dictionary({}, signature="sv")}
            return {"/org/bluez/hci1": adapter, "/org/bluez/hci0": adapter, **{d: device for d in devices}}

    class Manager(dbus.service.Object):
        @dbus.service.method("org.bluez.AgentManager1", in_signature="os")
        def RegisterAgent(self, path, can):
            log.append(f"agent {can}")

        @dbus.service.method("org.bluez.AgentManager1", in_signature="o")
        def RequestDefaultAgent(self, path):
            pass

        @dbus.service.method("org.bluez.AgentManager1", in_signature="o")
        def UnregisterAgent(self, path):
            log.append("no agent")

    class Adapter(dbus.service.Object):
        @dbus.service.method(pk.PROPERTIES, in_signature="ssv")
        def Set(self, interface, key, value):
            state[str(key)] = bool(value)
            log.append(f"{key} {bool(value)}")

        @dbus.service.method("org.bluez.GattManager1", in_signature="oa{sv}", sender_keyword="sender")
        def RegisterApplication(self, path, options, sender=None):
            log.append("service")
            self.sender = sender

        @dbus.service.method("org.bluez.GattManager1", in_signature="o")
        def UnregisterApplication(self, path):
            log.append("no service")

        @dbus.service.method("org.bluez.LEAdvertisingManager1", in_signature="oa{sv}")
        def RegisterAdvertisement(self, path, options):
            log.append("advert")

        @dbus.service.method("org.bluez.LEAdvertisingManager1", in_signature="o")
        def UnregisterAdvertisement(self, path):
            log.append("no advert")

        @dbus.service.method("org.bluez.Adapter1", in_signature="o")
        def RemoveDevice(self, path):
            devices.discard(str(path))
            log.append(f"forgets {path}")

    class Device(dbus.service.Object):
        @dbus.service.signal(pk.PROPERTIES, signature="sa{sv}as")
        def PropertiesChanged(self, interface, changed, gone):
            pass

    _root, _manager, adapter = Root(theirs, "/"), Manager(theirs, "/org/bluez"), Adapter(theirs, "/org/bluez/hci0")
    # A call to oneself would wait for ever if it waited: the trial's calls run in a thread of their own.
    import threading

    said, got = [], []
    dbus.mainloop.glib.threads_init()
    loop = GLib.MainLoop()
    failed = []

    def trial():
        try:
            t = pk.Trial(ours, say=said.append, passkey=lambda: "012345", adapter="hci0")
            t.start()
            wait(lambda: "advert" in log and "service" in log)
            hid = f"{pk.ROOT}/app/hid"
            call = lambda path, i, m, *a: getattr(  # noqa: E731
                dbus.Interface(theirs.get_object(adapter.sender, path), i), m)(*a)
            tree = call(f"{pk.ROOT}/app", pk.OBJECTS, "GetManagedObjects")
            assert {str(p) for p in tree} >= {hid, f"{hid}/map", f"{hid}/report", f"{hid}/report/which"}, tree
            assert "encrypt-read" in tree[f"{hid}/map"]["org.bluez.GattCharacteristic1"]["Flags"]
            value = "org.bluez.GattCharacteristic1"
            assert bytes(call(f"{hid}/map", value, "ReadValue", {"offset": dbus.UInt16(5)})) == pk.MAP[5:]
            assert bytes(call(f"{hid}/report/which", "org.bluez.GattDescriptor1", "ReadValue",
                              dbus.Dictionary({}, signature="sv"))) == b"\x01\x01"
            advert = call(f"{pk.ROOT}/advert", pk.PROPERTIES, "GetAll", "org.bluez.LEAdvertisement1")
            assert advert["LocalName"] == pk.NAME and advert["Appearance"] == pk.KEYBOARD
            assert call(f"{pk.ROOT}/agent", "org.bluez.Agent1", "RequestPasskey", "/org/bluez/hci0/dev_new") == 12345
            try:
                call(f"{pk.ROOT}/agent", "org.bluez.Agent1", "RequestPasskey", foreign)
                raise AssertionError("answered for another adapter")
            except dbus.DBusException as e:
                assert e.get_dbus_name() == "org.bluez.Error.Rejected", e
            # Somebody new comes, and somebody who was known before.
            devices.add("/org/bluez/hci0/dev_new")
            for d in sorted(devices):
                told = {"Paired" if d.endswith("new") else "Connected": True}
                Device(theirs, d).PropertiesChanged("org.bluez.Device1", told, [])
            wait(lambda: len(t.met) == 2)
            assert foreign not in t.met and t.devices() == devices - {foreign}, t.met
            t.type("a")
            assert not t.queue, "nobody listens yet"
            theirs.add_signal_receiver(
                lambda i, v, g: got.append(bytes(v["Value"])), "PropertiesChanged", pk.PROPERTIES,
                path=f"{hid}/report")
            call(f"{hid}/report", value, "StartNotify")
            t.type("a")
            while t.queue:
                t.step()
            wait(lambda: len(got) == 5)
            assert got == [pk.report([]), pk.report([4]), pk.report([]), pk.report([0x28]), pk.report([])], got
            t.stop()
            assert log[-5:] == ["no advert", "no service", "forgets /org/bluez/hci0/dev_new", "Pairable False",
                                "no agent"], log
            assert devices == {"/org/bluez/hci0/dev_old", foreign} and state == {"Powered": True, "Pairable": False}
        except BaseException as e:  # noqa: BLE001
            failed.append(repr(e))
            raise
        finally:
            loop.quit()

    def wait(done):
        import time

        for _ in range(500):
            if done():
                return
            time.sleep(0.01)
        raise AssertionError(f"never: {log} {said}")

    threading.Thread(target=trial, daemon=True).start()
    loop.run()
    del name
    print(failed, log, said)
    return 1 if failed else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["inside"]:
        sys.exit(inside())
    unittest.main()
