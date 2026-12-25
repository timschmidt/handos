#!/usr/bin/env python3
"""Write tests/data/recurrence.txt: generated rules expanded by python-dateutil.

Needs python-dateutil 2.9 (any throwaway environment). Two cases are left out
because dateutil departs from RFC 5545 there: BYSETPOS with WEEKLY (it cuts the
first week at the start day) and plain weekdays mixed with numbered ones (it
asks for both instead of either).
"""
import os, random
from datetime import datetime, timedelta, timezone
from itertools import islice
from zoneinfo import ZoneInfo
from dateutil.rrule import rrulestr

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../tests/data/recurrence.txt")
ZONES = ["America/New_York", "Europe/Berlin", "Australia/Sydney", "Australia/Lord_Howe", "Europe/Dublin",
         "America/Santiago", "Asia/Kolkata", "UTC", "America/Nuuk", "Africa/Cairo", "Pacific/Auckland",
         "America/Los_Angeles"]
WD = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
UTC = timezone.utc
LIMIT = 60
rnd = random.Random(20261224)
pick = lambda xs, lo, hi: sorted(rnd.sample(xs, rnd.randint(lo, hi)))
days = [d for d in range(-31, 32) if d]


def rule():
    freq = rnd.choice(["DAILY", "WEEKLY", "WEEKLY", "MONTHLY", "MONTHLY", "YEARLY"])
    p = ["FREQ=" + freq]
    if rnd.random() < 0.5:
        p.append(f"INTERVAL={rnd.choice([1, 2, 2, 3, 4, 5, 6, 7, 10, 13])}")
    byday = rnd.random() < {"DAILY": 0.25, "WEEKLY": 0.7, "MONTHLY": 0.5, "YEARLY": 0.45}[freq]
    monthday = freq != "WEEKLY" and rnd.random() < (0.15 if byday else 0.45)
    if byday:
        if freq in ("MONTHLY", "YEARLY") and rnd.random() < 0.6:
            top = 5 if freq == "MONTHLY" else rnd.choice([5, 53])
            n = lambda: rnd.choice([-1, 1]) * rnd.randint(1, top)
            p.append("BYDAY=" + ",".join(f"{n()}{d}" for d in pick(WD, 1, 3)))
        else:
            p.append("BYDAY=" + ",".join(pick(WD, 1, 5)))
    if monthday:
        p.append("BYMONTHDAY=" + ",".join(map(str, pick(days, 1, 5))))
    if rnd.random() < (0.5 if freq == "YEARLY" else 0.15):
        p.append("BYMONTH=" + ",".join(map(str, pick(range(1, 13), 1, 4))))
    if freq in ("MONTHLY", "YEARLY") and (byday or monthday) and rnd.random() < 0.3:
        p.append("BYSETPOS=" + ",".join(map(str, pick([-3, -2, -1, 1, 2, 3, 4], 1, 3))))
    if rnd.random() < 0.3:
        p.append("WKST=" + rnd.choice(WD))
    return p


def fnv(values):
    h = 0xCBF29CE484222325
    for v in values:
        for b in v.to_bytes(8, "little", signed=True):
            h = (h ^ b) * 0x100000001B3 % 2**64
    return h


out = []
while len(out) < 5000:
    name = rnd.choice(ZONES)
    zone = ZoneInfo(name)
    start = datetime(2026, 1, 1) + timedelta(days=rnd.randrange(3650))
    # Often in the hour that daylight saving skips or repeats.
    h, m = rnd.choice([(0, 0), (0, 30), (1, 30), (1, 45), (2, 0), (2, 15), (2, 30), (3, 0), (9, 0), (23, 30), (18, 5)])
    start = start.replace(hour=h, minute=m)
    p = rule()
    end = rnd.random()
    if end < 0.3:
        p.append(f"COUNT={rnd.choice([1, 2, 3, 5, 10, 24, 50])}")
    elif end < 0.6:
        until = start + timedelta(days=rnd.randrange(1, 2500), minutes=rnd.choice([0, 0, 7, -7]))
        # The same moment in the zone, to test the edge itself.
        p.append("UNTIL=" + until.replace(tzinfo=zone).astimezone(UTC).strftime("%Y%m%dT%H%M%SZ"))
    text = ";".join(p)
    r = rrulestr(text, dtstart=start.replace(tzinfo=zone))
    last = datetime(2060, 1, 1, tzinfo=zone)
    times = []
    try:
        for t in r.xafter(start.replace(tzinfo=zone) - timedelta(days=1), count=LIMIT, inc=True):
            if t > last:
                break
            times.append(int(t.astimezone(UTC).timestamp()))
    except IndexError:
        continue  # dateutil fails on a 53rd weekday near the end of its year table.
    begin = start.strftime("%Y%m%dT%H%M%S")
    out.append(" ".join([name, begin, text, str(len(times)), f"{fnv(times):016x}", *map(str, times[:2])]))

with open(OUT, "w") as f:
    f.write("# zone start rule | how many before 2060 (at most 60) | FNV-1a of all as i64 | the first two. ")
    f.write("tools/recurrence.py\n")
    f.write("\n".join(out) + "\n")
