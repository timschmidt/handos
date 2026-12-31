#!/usr/bin/env python3
"""Have the bench unit sleep for a while, and say how that went.

  doze.py SECONDS [motion]   it plays that USB is unplugged, 10 to 3600
  doze.py stuck              a sleep that only the watchdog can end
  doze.py tell               what the last trial came to
  doze.py compare            awake: its slow oscillator, and what would keep it awake

It needs a firmware with the feature `doze-trial`: fw/src/nap.rs. The unit
leaves USB for that time and comes back by itself. This program only waits for
that. It never resets anything, and neither should you: a unit that does not
come back has a watchdog, see `most`.

The clock of the unit is compared with that of the PC, before and after. The
answer is 0 if everything was right.
"""
import re
import sys
import time

import bench

# If nobody ends the trial: 30 s until the dog is not fed any more, 16.5 until it
# bites, then a start. The one restart for a computer that saw nothing comes
# after 20 s, and is over sooner.
LATE = 75
# Once it is back it may still go a second time, which would be wrong.
STAYS = 5


def most(what):
    """After so many seconds it must be back, whatever has happened."""
    # `stuck` lasts 160 s if the dog sleeps as well: NOT_BITTEN + 40.
    return (160 if what == "stuck" else int(what)) + LATE


def clock():
    """(PC, unit) in seconds, and how unsure that is. None: no answer."""
    best = None
    for _ in range(10):
        a = time.monotonic()
        heard = bench.talk("doze clock", 2, "hand_doze clock")
        b = time.monotonic()
        for line in heard:
            if (m := re.match(r"hand_doze clock us=(\d+)", line)) and (best is None or b - a < 2 * best[2]):
                best = ((a + b) / 2, int(m[1]) / 1e6, (b - a) / 2)
    return best


def there():
    return bench.os.path.exists(bench.PORT)


def away(seconds, began):
    """Watches the port. When it went and came, each in seconds since then."""
    moves, now = [], True
    while (t := time.monotonic() - began) < seconds:
        if there() != now:
            now = not now
            moves.append((t, "back" if now else "gone"))
        # It may go a second time.
        if now and moves and t > moves[-1][0] + STAYS:
            break
        time.sleep(0.02)
    return moves


def tell():
    """What the unit has noted, and whether it calls that right."""
    lines = [x for x in bench.talk("doze", 5, "hand_done") if x.startswith("hand_doze")]
    print("\n".join(lines) or "no answer")
    return any(x == "hand_doze verdict=right" for x in lines)


def trial(words):
    before = clock()
    if not before:
        return "the unit does not answer: is this a firmware with `doze-trial`?"
    heard = bench.talk("doze " + " ".join(words), 5, ("hand_ok", "hand_error"))
    if "hand_ok" not in heard:
        return "not begun: " + "; ".join(x for x in heard if x.startswith("hand_error"))
    began, limit = time.monotonic(), most(words[0])
    print(f"begun; back after {limit} s at the latest", flush=True)
    moves = away(limit, began)
    print("port: " + (", ".join(f"{what} after {t:.1f} s" for t, what in moves) or "it never went"))
    if not there():
        return f"NOT BACK after {limit} s. Do not reset USB and do not begin another trial."
    # A start takes some seconds, and until then nobody answers.
    after = None
    for _ in range(10):
        if after := clock():
            break
        time.sleep(1)
    if not after:
        return "it is back, but does not answer"
    passed, off = after[0] - before[0], (after[1] - after[0]) - (before[1] - before[0])
    # It begins no trial in its first 100 s, and then counts from 0 again.
    anew = off < -60
    if anew:
        print("the unit has started anew")
    else:
        unsure = before[2] + after[2]
        print(f"clock: {off * 1000:+.1f} ms in {passed:.1f} s, {off / passed * 1e6:+.0f} millionths, "
              f"unsure by {unsure * 1000:.1f} ms")
    right = tell()
    if [what for _, what in moves] != ["gone", "back"]:
        return "it did not leave USB once and come back once"
    if anew != (words[0] == "stuck"):
        return "it started anew" if words[0] != "stuck" else "it did not start anew"
    return None if right else "the unit itself says that something was wrong"


def compare():
    lines = [x for x in bench.talk("doze compare", 5, "hand_done") if x.startswith("hand_doze")]
    print("\n".join(lines) or "no answer")
    good = [x for x in lines if re.match(r"hand_doze compare crystal=\d+ New\(\d+\)$", x)]
    if len(good) != 5 or sum("compare" in x for x in lines) != 5:
        return "the slow oscillator could not be compared five times"
    locks = next((x for x in lines if " locks " in x), "")
    if not (m := re.search(r"looks=(\d+) locked=(\d+)", locks)) or int(m[2]) == int(m[1]):
        return "something keeps it awake all the time"
    return None


def main(words):
    if words == ["tell"]:
        return None if tell() else "not right, or no trial"
    if words == ["compare"]:
        return compare()
    good = words == ["stuck"] or (words and words[0].isdecimal() and 10 <= int(words[0]) <= 3600
                                  and words[1:] in ([], ["motion"]))
    return trial(words) if good else __doc__


if __name__ == "__main__":
    _lock = bench.lock()
    sys.exit(main(sys.argv[1:]))
