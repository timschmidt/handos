#!/usr/bin/env python3
"""Each test that docs/regressions.md names is there, and is not ignored."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TESTS = ["crates/**/*.rs", "crates/**/*.mjs", "tools/test_*.py"]
SKIP = {"target", "node_modules"}


def all_tests():
    found = {}
    for pattern in TESTS:
        for f in ROOT.glob(pattern):
            if SKIP.isdisjoint(f.relative_to(ROOT).parts):
                text = f.read_text()
                for head, name in re.findall(r"((?:^[ \t]*#\[.*\]\n)+)[ \t]*(?:async )?fn (\w+)\(", text, re.M):
                    if re.search(r"#\[(?:\w+::)?test\b", head):
                        found[name] = "#[ignore" not in head
                for name in re.findall(r'^ +async "([^"]+)"\(\)|^ +def (test_\w+)\(', text, re.M):
                    found[name[0] or name[1]] = True
    return found


def named(text):
    """What stands in the last column of the tables."""
    for line in text.splitlines():
        if line.startswith("|") and not line.startswith("|---") and not line.endswith("| Guard |"):
            guard = line.rstrip("|").rsplit("|", 1)[1]
            names = re.findall(r"`([^`]+)`", guard)
            yield line, [n for n in names if n != "handsync" and not re.search(r"\.\w+$", n)], names


class List(unittest.TestCase):
    def test_every_guard_is_there(self):
        there = all_tests()
        self.assertGreater(len(there), 1000)
        files = [*ROOT.glob("tools/*.py"), *ROOT.glob("crates/*/tests/*.mjs"), *ROOT.glob("fw/*.toml")]
        rows = list(named((ROOT / "docs/regressions.md").read_text()))
        self.assertGreater(len(rows), 30)
        for line, tests, names in rows:
            self.assertTrue(names, f"no guard: {line}")
            for t in tests:
                self.assertIn(t, there, line)
                self.assertTrue(there[t], f"{t} is ignored")
            # Files that stand for all that is in them, such as page.mjs.
            for name in [n for n in names if n not in tests and n != "handsync"]:
                self.assertTrue(any(p.name == name for p in files), name)


if __name__ == "__main__":
    unittest.main()
