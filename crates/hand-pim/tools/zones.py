#!/usr/bin/env python3
"""Write src/zone_table.rs and tests/data/zones.txt from the system's tz database.

usage: zones.py [windowsZones.xml]   (the CLDR file; without it the Windows names already present stay)

The number of a zone is stored in events, so numbers never change: zones already
in the table keep their place and new ones go to the end.
"""
import datetime as dt, os, re, sys, zoneinfo

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "../src/zone_table.rs")
VEC = os.path.join(HERE, "../tests/data/zones.txt")
DB = "/usr/share/zoneinfo"

old = open(OUT).read() if os.path.exists(OUT) else ""
names = re.findall(r'^    \("([^"]+)", \d+\),$', old.split("WINDOWS")[0], re.M)
windows = dict(re.findall(r'^    \("([^"]+)", "([^"]+)"\),$', old, re.M))

found = set()
for line in open(os.path.join(DB, "tzdata.zi")):
    f = line.split()
    if f[0] == "Z":
        found.add(f[1])
    elif f[0] == "L":
        found.add(f[2])
found = {n for n in found if "/" in n or n in ("GMT", "UTC")} - {"Etc/Unknown"}
names += sorted(found - set(names))


def footer(name):
    return open(os.path.join(DB, name), "rb").read().rsplit(b"\n", 2)[1].decode()


def parse(tz):
    """POSIX TZ string to (standard, None | (summer, start, end)); minutes east."""
    m = re.fullmatch(r"(<[^>]+>|[A-Za-z]+)([-+\d:]+)(?:(<[^>]+>|[A-Za-z]+)([-+\d:]+)?,(.+),(.+))?", tz)

    def minutes(s):
        sign = -1 if s[0] == "-" else 1
        p = [int(x) for x in s.lstrip("+-").split(":")] + [0, 0]
        assert p[2] == 0
        return sign * (p[0] * 60 + p[1])

    def change(s):
        d, _, t = s.partition("/")
        month, week, day = (int(x) for x in re.fullmatch(r"M(\d+)\.(\d)\.(\d)", d).groups())
        return month, week, (day + 6) % 7, minutes(t) if t else 120

    std = -minutes(m[2])
    if not m[3]:
        return std, None
    return std, (-minutes(m[4]) if m[4] else std + 60, change(m[5]), change(m[6]))


rules, zones = [], []
for n in names:
    r = parse(footer(n))
    if r not in rules:
        rules.append(r)
    zones.append((n, rules.index(r)))

if len(sys.argv) > 1:
    windows = dict(re.findall(r'other="([^"]+)" territory="001" type="([^" ]+)', open(sys.argv[1]).read()))
windows = {w: z for w, z in windows.items() if z in names}


def rust(r):
    c = lambda c: "Change { month: %d, week: %d, weekday: %d, minute: %d }" % c
    if r[1] is None:
        return "    ZoneRule { standard: %d, summer: None }," % r[0]
    return (
        "    ZoneRule {\n        standard: %d,\n        summer: Some(Summer {\n"
        "            offset: %d,\n            start: %s,\n            end: %s,\n        }),\n    },"
    ) % (r[0], r[1][0], c(r[1][1]), c(r[1][2]))


version = open(os.path.join(DB, "tzdata.zi")).readline().split()[-1]
with open(OUT, "w") as f:
    f.write(f"""//! Time zones and their present rules. Made by `tools/zones.py` from tz database {version}
//! (public domain) and CLDR's list of Windows names (Unicode licence). Do not edit:
//! the place of a zone in the table is its number in stored events.

use crate::zone::{{Change, Summer, ZoneRule}};

pub static RULES: &[ZoneRule] = &[
""" + "\n".join(map(rust, rules)))
    f.write("\n];\n\n/// Name and place in `RULES`.\n#[rustfmt::skip]\npub static ZONES: &[(&str, u8)] = &[\n")
    f.writelines(f'    ("{n}", {i}),\n' for n, i in zones)
    f.write("];\n\n/// The names Outlook and Exchange use.\n#[rustfmt::skip]\n")
    f.write("pub static WINDOWS: &[(&str, &str)] = &[\n")
    f.writelines(f'    ("{w}", "{z}"),\n' for w, z in sorted(windows.items()))
    f.write("];\n")

# One zone per rule: every change of offset from 2026 to 2045 as Python's zoneinfo sees it.
os.makedirs(os.path.dirname(VEC), exist_ok=True)
t0 = int(dt.datetime(2026, 1, 1, tzinfo=dt.timezone.utc).timestamp())
t1 = int(dt.datetime(2046, 1, 1, tzinfo=dt.timezone.utc).timestamp())
seen, odd = set(), []
with open(VEC, "w") as f:
    f.write("# zone, then offset in minutes at 2026-01-01, then time:offset at each change to 2046. tools/zones.py\n")
    for n, i in zones:
        z = zoneinfo.ZoneInfo(n)
        off = lambda t: int(dt.datetime.fromtimestamp(t, z).utcoffset().total_seconds()) // 60
        # These change their clocks around Ramadan, which no yearly rule can say.
        if n in ("Africa/Casablanca", "Africa/El_Aaiun", "Asia/Gaza", "Asia/Hebron"):
            continue
        if i in seen:
            continue
        seen.add(i)
        out, t, cur = [], t0, off(t0)
        first = cur
        while t < t1:
            n2 = t + 86400 * 5
            if off(n2) != cur:
                lo, hi = t, n2
                while hi - lo > 1:
                    mid = (lo + hi) // 2
                    lo, hi = (mid, hi) if off(mid) == cur else (lo, mid)
                cur = off(hi)
                out.append(f"{hi}:{cur}")
            t = n2
        f.write(" ".join([n, str(first)] + out) + "\n")
print(len(zones), "zones,", len(rules), "rules,", len(windows), "Windows names, tz", version)
