#!/usr/bin/env python3
"""Faults of the firmware that no test on a PC can show, because they need the
chip. Each was there once; here at least its cause is looked for in the source.
docs/regressions.md lists them with the others."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def source(folder):
    """Each file without its comments, which may name what they warn of."""
    files = sorted((ROOT / folder).rglob("*.rs"))
    return {f.relative_to(ROOT): re.sub(r"//.*", "", f.read_text()) for f in files}


class Firmware(unittest.TestCase):
    def setUp(self):
        self.files = source("fw/src")
        self.assertGreater(len(self.files), 30)

    def test_the_panel_gets_its_data_slowly_enough(self):
        """At 40 MHz the panel lost single bytes, and pictures were torn. It
        does not answer, so nothing in the device notices that."""
        khz = re.search(r"\bFAST_KHZ: u32 = ([\d_]+);", self.files[Path("fw/src/spi.rs")])
        self.assertLessEqual(int(khz[1]), 20_000)

    def test_the_watchdog_counts_in_sleep(self):
        """`Rwdt::enable` of esp-hal lets it pause in light sleep, so a sleep
        without an end would have stayed for ever."""
        for path, text in self.files.items():
            starts = re.findall(r"\bdog\.enable\(\);\s*(\S*)", text)
            self.assertEqual(starts, ["count_in_sleep();"] if path.name == "dog.rs" else [], path)
        dog = self.files[Path("fw/src/dog.rs")]
        self.assertIn("wdt_pause_in_slp().clear_bit()", dog)
        users = [p.name for p, t in self.files.items() if "Rwdt" in t or ".rwdt" in t]
        self.assertEqual(users, ["dog.rs"])

    def test_a_card_that_cannot_be_written_is_told(self):
        """The simulator told the owner, and the device said nothing."""
        news = re.search(r"\nfn news\(.*?\n}\n", self.files[Path("fw/src/ui.rs")], re.S)[0]
        for what in ["organiser.problem()", "card_failed()", "not_kept()"]:
            self.assertIn(what, news)


if __name__ == "__main__":
    unittest.main()
