#!/usr/bin/env python3
"""Read a synced folder with other people's libraries: icalendar and vobject.

  HANDSYNC_OUT=dir cargo test -p handsync --lib export_for_check -- --ignored
  check.py dir
"""
import pathlib, sys
from datetime import datetime, timezone

import icalendar, vobject

dir = pathlib.Path(sys.argv[1])
calendar = icalendar.Calendar.from_ical((dir / "Calendar.ics").read_bytes())
events = calendar.walk("VEVENT")
assert calendar["X-WR-CALNAME"] == "Mine"
assert sorted(str(e["SUMMARY"]) for e in events) == [
    "Dentist moved", "Long lunch", "Morning", "New year", "Opera", "Standup early", "Standup late"]
by = {str(e["SUMMARY"]): e for e in events}
assert all(e["UID"] and e["DTSTAMP"] for e in events if str(e["SUMMARY"]) != "Opera")
series = by["Morning"]
assert series["RRULE"] == {"FREQ": ["DAILY"], "COUNT": [10]} and "EXDATE" not in series
start = series["DTSTART"].dt
for name, day in ("Standup late", 2), ("Standup early", 4):
    e = by[name]
    assert e["UID"] == series["UID"] and (e["RECURRENCE-ID"].dt - start).days == day
assert by["Opera"]["X-SEAT"] == "14b" and by["Opera"]["DTSTART"].dt == datetime(2026, 12, 30, 10, tzinfo=timezone.utc)
assert str(by["Morning"]["CATEGORIES"].cats[0]) == "Work"

todos = icalendar.Calendar.from_ical((dir / "Tasks.ics").read_bytes()).walk("VTODO")
assert sorted(str(t["SUMMARY"]) for t in todos) == ["Buy oat milk", "Buy two milk", "Pay rent now", "Without a name"]
assert len({str(t["UID"]) for t in todos}) == 4

# vobject wants contacts to have only properties it knows how to split.
cards = list(vobject.readComponents((dir / "Contacts.vcf").read_text()))
assert sorted(c.n.value.family for c in cards) == ["Bobsen", "Hopper", "Lovelace"]
assert [c.photo.value for c in cards if "photo" in c.contents] == ["abc"]
print("fine:", len(events), "events,", len(todos), "tasks,", len(cards), "contacts")
