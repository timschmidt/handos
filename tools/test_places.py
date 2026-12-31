#!/usr/bin/env python3
"""Counts who asks for a place among the tasks of fw/src/memory.rs: python3 -B tools/test_places.py

A spawn that finds none panics, and only on the device.
"""
import re
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parent.parent / "fw/src"
# This one line is reached once for each of its threads.
TWICE = "music.rs"


def asked(source=SOURCE):
    """{file: how many of its lines start such a task}"""
    count = {}
    for f in source.glob("*.rs"):
        code = re.sub(r"//.*", "", f.read_text())
        # Each of them stands in a spawn, perhaps on the next line.
        n = len(re.findall(r"spawn\(\s*(?:crate::)?memory::far\(", code))
        if n:
            count[f.name] = 2 * n if f.name == TWICE else n
    return count


class Places(unittest.TestCase):
    def test_there_is_one_to_spare(self):
        places = int(re.search(r"pool_size = (\d+)\)\]\s*pub async fn far\(", (SOURCE / "memory.rs").read_text())[1])
        count = asked()
        self.assertGreater(places, sum(count.values()), count)

    def test_nobody_is_missed(self):
        count = asked()
        # Every other mention of it would be one that this does not count.
        for f in SOURCE.glob("*.rs"):
            if f.name != "memory.rs":
                code = re.sub(r"//.*", "", f.read_text())
                n = len(re.findall(r"memory::far\(", code))
                self.assertEqual(n * (2 if f.name == TWICE else 1), count.get(f.name, 0), f.name)
        self.assertEqual((SOURCE / TWICE).read_text().count("    run::<"), 2)


if __name__ == "__main__":
    unittest.main()
