#!/usr/bin/env python3
"""Writes the shortest presses that design/tools/keycount.py finds for its
samples, with the texts. Two rules are better here than in its model, and
patched below: python3 crates/hand-edit/tests/keycount.py > crates/hand-edit/tests/keycount.txt

A sample is a line `= name presses`, a line with the keys (`~` is Enter, `<`
is backspace; both signs are not typed as such in the samples), and the text
with a `|` before each line."""
import pathlib
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "design/tools"))
import keycount as k  # noqa: E402



# 1. A name behind `::` is not offered alone: `row` of `ui::row` is no variable.
k.words = lambda text: re.findall(r"(?<!::)\b[A-Za-z_]\w*", re.sub(r"//.*", "", text))


# 2. What follows a statement of several lines stands below its first line,
#    without a backspace.
class Ed(k.Ed):
    def key(self, ch):
        a, b = self
        lines = a.split("\n")
        i, depth = len(lines) - 2, 0
        if i > 0 and not lines[-1].strip() and ch not in "\n\b." and self.end("\n".join(lines[:-1]), True).endswith(";"):
            while i > 0:
                depth += sum(lines[i].count(c) for c in ")]}") - sum(lines[i].count(c) for c in "([{")
                if depth <= 0 and lines[i].lstrip()[:1] not in tuple(".)]}"):
                    break
                i -= 1
            indent = " " * (len(lines[i]) - len(lines[i].lstrip()))
            if len(indent) < len(lines[-1]) and lines[-2].lstrip()[0] == ".":
                return Model.key(Ed("\n".join(lines[:-1] + [indent]), b), ch)
        return super().key(ch)


Model = k.Ed
k.Ed = Ed

BACK = {"alt " + v: c for c, v in k.ALT.items()} | {"mic " + v: c for c, v in k.SHEET.items()}
NAMES = {"⏎": "~", "⌫": "<", "space": " "}

samples = [("ten-lines", k.TEN)]
samples += [(p.name, p.read_text().rstrip("\n")) for p in sorted((k.ROOT / "rune").glob("*.rn"))]
for name, text in samples:
    cost, keys = k.code(text)
    line = ""
    for key in keys:
        # A sign of the second level that is also a mark here would be lost.
        c = BACK.get(key) or NAMES.get(key) or (key[2:].upper() if key.startswith("⇧ ") else key)
        assert not (key in BACK and c in "~"), key
        line += "\\<" if key in BACK and c == "<" else c
    print(f"= {name} {cost}\n{line}")
    print("\n".join("|" + t for t in text.split("\n")), flush=True)
