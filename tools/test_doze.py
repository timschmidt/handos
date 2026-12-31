#!/usr/bin/env python3
"""Tests for doze.py, with a unit of its own on a terminal: python3 -B tools/test_doze.py"""
import contextlib
import io
import os
import tempfile
import threading
import time
import tty
import unittest
import unittest.mock
from pathlib import Path

import bench
import doze


class Unit:
    """Answers like fw/src/nap.rs, and goes away like it. `away` seconds each."""

    def __init__(self, port, away=(0.4,), says="right", anew=False, rate=1.0, busy=False):
        self.port, self.away, self.says, self.anew, self.rate, self.busy = port, away, says, anew, rate, busy
        self.began, self.asked = time.monotonic() - 100, []
        self.fd, self.slave = os.openpty()
        tty.setraw(self.fd)
        tty.setraw(self.slave)
        os.symlink(os.ttyname(self.slave), port)
        self.ends = False
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    compares = "hand_doze locks looks=20 locked=2 by spi"

    def say(self, text):
        os.write(self.fd, text.encode() + b"\r\n")

    def run(self):
        heard = b""
        while not self.ends:
            if not bench.select.select([self.fd], [], [], 0.02)[0]:
                continue
            heard += os.read(self.fd, 100)
            while b"\n" in heard:
                line, heard = heard.split(b"\n", 1)
                self.answer(line.decode())

    def answer(self, line):
        self.asked.append(line)
        if line == "doze clock":
            return self.say(f"hand_doze clock us={int((time.monotonic() - self.began) * self.rate * 1e6)} ticks=1 "
                            "period=1\r\nhand_done")
        if line == "doze":
            return self.say(f"hand_doze sleeps=3\r\nhand_doze verdict={self.says}\r\nhand_doze runs=false\r\nhand_done")
        if line == "doze compare":
            return self.say(self.compares + "\r\nhand_done")
        if self.busy:
            return self.say("hand_error A trial runs")
        self.say("hand_doze begins, 10 s\r\nhand_ok")
        for t in self.away:
            time.sleep(0.2)
            os.unlink(self.port)
            time.sleep(t)
            if t < 50:
                os.symlink(os.ttyname(self.slave), self.port)
        if self.anew:
            self.began = time.monotonic()

    def close(self):
        self.ends = True
        self.thread.join(1)
        os.close(self.fd)
        os.close(self.slave)


class Doze(unittest.TestCase):
    def go(self, words, seconds=20, **unit):
        with tempfile.TemporaryDirectory() as d:
            port = str(Path(d, "port"))
            unit = Unit(port, **unit)
            out = io.StringIO()
            with unittest.mock.patch.object(bench, "PORT", port), contextlib.redirect_stdout(out), \
                    unittest.mock.patch.object(doze, "most", lambda _: seconds), \
                    unittest.mock.patch.object(doze, "STAYS", 0.5):
                end = doze.main(words)
            unit.close()
            return end, out.getvalue(), unit

    def test_compare(self):
        one = "hand_doze compare crystal=254800 New(3262054)\r\n"
        locks = "hand_doze locks looks=20 locked={} by spi"
        for lines, good in ((one * 5 + locks.format(2), True), (one * 5 + locks.format(20), False),
                            (one * 5, False), (one * 4 + "hand_doze compare gave_up Old\r\n" + locks.format(0), False)):
            with unittest.mock.patch.object(Unit, "compares", lines):
                end, out, unit = self.go(["compare"])
            self.assertEqual(end is None, good, out)
            self.assertEqual(unit.asked, ["doze compare"])

    def test_right(self):
        end, out, unit = self.go(["10"])
        self.assertIsNone(end, out)
        self.assertIn("gone after 0.", out)
        self.assertIn("verdict=right", out)
        self.assertEqual([x for x in unit.asked if "clock" not in x], ["doze 10", "doze"])

    def test_the_clock_is_compared(self):
        end, out, _ = self.go(["10", "motion"], rate=1.01)
        off = int(out.split(" millionths")[0].split()[-1])
        self.assertTrue(end is None and 7000 < off < 13000, out)

    def test_it_must_go_and_come_once(self):
        self.assertIn("once", self.go(["10"], away=(0.3, 0.3))[0])
        self.assertIn("once", self.go(["10"], away=(), seconds=1)[0])

    def test_what_the_unit_calls_wrong_is_wrong(self):
        end, out, _ = self.go(["10"], says="wrong: an alarm of the trial was late")
        self.assertIn("something was wrong", end)
        self.assertIn("was late", out)

    def test_only_the_dog_may_restart_it(self):
        self.assertIsNone(self.go(["stuck"], anew=True)[0])
        self.assertIn("did not start anew", self.go(["stuck"])[0])
        self.assertIn("it started anew", self.go(["10"], anew=True)[0])

    def test_one_that_stays_away(self):
        end, _, unit = self.go(["10"], away=(60,), seconds=1)
        self.assertIn("NOT BACK", end)
        self.assertEqual([x for x in unit.asked if "clock" not in x], ["doze 10"])

    def test_it_does_not_begin_twice(self):
        end, _, unit = self.go(["10"], busy=True)
        self.assertIn("A trial runs", end)
        self.assertNotIn("doze", unit.asked)

    def test_words(self):
        for words in ([], ["9"], ["3601"], ["10", "stuck"], ["stuck", "10"], ["-10"]):
            self.assertEqual(doze.main(words), doze.__doc__)

    def test_how_long_it_may_take(self):
        self.assertEqual((doze.most("60"), doze.most("stuck")), (60 + doze.LATE, 160 + doze.LATE))


if __name__ == "__main__":
    unittest.main()
