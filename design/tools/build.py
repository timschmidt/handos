#!/usr/bin/env python3
"""Rebuild the HandOS design packet: python3 design/tools/build.py

Writes logo/, icons/, screens/ and the sheets, and checks every screen:
240 x 320, only allowed grey levels, black and white unless it is a picture."""
import json
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
from PIL import Image  # noqa: E402

import icons as I  # noqa: E402
import px  # noqa: E402
import screens_system as SY  # noqa: E402
import screens_apps  # noqa: E402,F401
import screens_more  # noqa: E402,F401
import screens_rune  # noqa: E402,F401
import screens_games  # noqa: E402,F401
import screens_large  # noqa: E402,F401
import sheets  # noqa: E402

R = px.ROOT


def examples():
    """rune-api.md quotes three files of rune/: keep them the same."""
    p = R / "rune-api.md"
    s = p.read_text()
    new = re.sub(r"```rune\n// (\w+):.*?```", lambda m: "```rune\n" + (R / f"rune/{m[1].lower()}.rn").read_text() + "```", s, flags=re.S)
    if new != s:
        p.write_text(new)


def main():
    for d in ("logo", "icons/app", "icons/action", "icons/status", "screens", "sheets"):
        (R / d).mkdir(parents=True, exist_ok=True)
    for n, o in I.APPS.items():
        (R / f"icons/app/{n}.svg").write_text(I.svg(o, 32, n))
        I.png(o, 32).convert("1").save(R / f"icons/app/{n}.png")
    for n, o in I.ACTIONS.items():
        (R / f"icons/action/{n}.svg").write_text(I.svg(o, 16, n))
        I.png(o, 16).convert("1").save(R / f"icons/action/{n}.png")
    for n in I.STATUS_ART:
        I.status(n).convert("1").save(R / f"icons/status/{n}.png")
    for n, im in (("battery-72", I.battery(72)), ("battery-charging", I.battery(40, True)), ("cell-3", I.cells(3))):
        im.convert("1").save(R / f"icons/status/{n}.png")
    (R / "logo/handos-mark.svg").write_text(I.svg(I.HAND, 32, "HandOS"))
    (R / "logo/handos-mark-small.svg").write_text(I.svg(I.HAND_SMALL, 16, "HandOS"))
    I.png(I.HAND_SMALL, 16).convert("1").save(R / "logo/handos-16.png")
    for k in (1, 2, 4, 16):
        I.png(I.HAND, 32, k).convert("1").save(R / f"logo/handos-{32 * k}.png")
    examples()
    meta, bad = [], []
    for n, (fn, note, group) in sorted(SY.SCREENS.items()):
        c = px.Canvas()
        fn(c)
        lv = {v for _, v in c.im.getcolors(256)}
        if c.im.size != (px.W, px.H):
            bad.append(f"{n}: size {c.im.size}")
        if not lv <= ({0, 85, 170, 255} if c.gray else {0, 255}):
            bad.append(f"{n}: levels {sorted(lv)[:8]}")
        (c.im if c.gray else c.im.convert("1")).save(R / f"screens/{n}.png", optimize=True)
        blk = c.im.histogram()[0] / (px.W * px.H)
        meta.append({"id": n, "group": group, "note": note, "black": round(blk, 3), "grey": c.gray})
    (R / "screens/index.json").write_text(json.dumps(meta, indent=1) + "\n")
    sheets.build(meta)
    if bad:
        sys.exit("\n".join(bad))
    print(f"{len(meta)} screens, {len(I.APPS)} app icons, {len(I.ACTIONS)} action icons, {len(I.STATUS_ART)} status icons")


if __name__ == "__main__":
    main()
