#!/usr/bin/env python3
"""Read what hand-pim writes with other people's libraries.

Needs icalendar, vobject and python-dateutil in a throwaway environment. The
folder given as argument holds the output of the ignored test:

  HAND_PIM_OUT=dir cargo test -p hand-pim export_for_interop -- --ignored
  interop.py dir
"""
import ast, sys
from datetime import date, datetime, timezone
from itertools import islice
from zoneinfo import ZoneInfo

import icalendar, vobject
from dateutil import rrule, tz

dir = sys.argv[1]
UTC = timezone.utc
text = open(f"{dir}/out.ics", newline="").read()
zones = tz.tzical(f"{dir}/out.ics")
want = {}
for l in open(f"{dir}/out.txt"):
    uid, length, times, title, notes = l.rstrip("\n").split("\t")
    want[uid] = (int(length), [int(t) for t in times.split(",") if t], ast.literal_eval(title), ast.literal_eval(notes))

n = 0
for e in icalendar.Calendar.from_ical(text).walk("VEVENT"):
    length, times, title, notes = want.pop(str(e["UID"]))
    assert str(e.get("SUMMARY", "")) == title, (title, e.get("SUMMARY"))
    assert str(e.get("DESCRIPTION", "")) == notes, (notes, e.get("DESCRIPTION"))
    prop = e["DTSTART"]
    raw = prop.to_ical().decode()
    day = "T" not in raw
    if day:
        start = datetime.strptime(raw, "%Y%m%d")
        assert (e["DTEND"].dt - prop.dt).total_seconds() == length
    else:
        start = datetime.strptime(raw.rstrip("Z"), "%Y%m%dT%H%M%S")
        assert e["DURATION"].dt.total_seconds() == length
        name = prop.params.get("TZID")
        # Without a zone the times stay as they are until the end.
        zone = zones.get(name) if name else UTC if raw.endswith("Z") else None
        assert zone or not name, name
        start = start.replace(tzinfo=zone)
    # dateutil's own zones end in 2037; the ones read from the file do not.
    if "RRULE" in e:
        s = rrule.rruleset()
        s.rrule(rrule.rrulestr(e["RRULE"].to_ical().decode(), dtstart=start))
        ex = e.get("EXDATE", [])
        for x in ex if isinstance(ex, list) else [ex]:
            v = x.to_ical().decode()
            t = datetime.strptime(v.rstrip("Z"), "%Y%m%d" if day else "%Y%m%dT%H%M%S")
            s.exdate(t.replace(tzinfo=start.tzinfo))
        got = list(islice(s, 12))
    else:
        got = [start]
    got = [t for t in got if t.year < 2045]
    if not day:
        got = [t if t.tzinfo else t.replace(tzinfo=ZoneInfo("Europe/Berlin")) for t in got]
    got = [(t - datetime(1970, 1, 1)).days if day else int(t.astimezone(UTC).timestamp()) for t in got]
    assert got == times, (str(e["UID"]), raw, e.get("RRULE"), got, times)
    n += 1
assert not want
print(n, "events agree with icalendar and dateutil")

for v in "34":
    rows = [[ast.literal_eval(f) for f in l.rstrip("\n").split("\t")] for l in open(f"{dir}/out{v}.txt")]
    cards = list(vobject.readComponents(open(f"{dir}/out{v}.vcf", newline="").read()))
    assert len(cards) == len(rows)
    for c, (family, given, notes) in zip(cards, rows):
        assert (c.n.value.family, c.n.value.given) == (family, given), (c.n.value, family, given)
        assert (c.note.value if hasattr(c, "note") else "") == notes
        assert c.tel.value == "+49 30 1234" and c.version.value == v + ".0"
        if v == "3":
            c.validate(raiseException=True)
    print(len(cards), f"contacts {v}.0 agree with vobject")
