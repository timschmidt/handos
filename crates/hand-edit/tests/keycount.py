#!/usr/bin/env python3
"""Writes the shortest presses that design/tools/keycount.py finds for its
samples, with the texts: python3 crates/hand-edit/tests/keycount.py > crates/hand-edit/tests/keycount.txt

A sample is a line `= name presses`, a line with the keys (`~` is Enter, `<`
is backspace; both signs are not typed as such in the samples), and the text
with a `|` before each line."""
import pathlib
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "design/tools"))
import keycount as k  # noqa: E402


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
