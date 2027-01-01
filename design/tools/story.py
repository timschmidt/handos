"""The packet's one story: who, what and when. Everything is invented.

It is Thursday 24 December 2026, 10:41. The device is an audio model unless a
screen says otherwise. Screens take what they show from here, so that they
agree with each other; the fake services of `hand-apps` tell the same story."""

DAY = 24  # of December 2026; the 1st is a Tuesday

# First day, from and to in minutes, title, place, note, every so many days.
EVENTS = [
    (3, 570, 630, "Stand-up call", "", "", 7),
    (2, 840, 900, "Pick up the parcel", "Station", "", 0),
    (4, 1110, 1200, "Climbing hall", "", "", 14),
    (7, 720, 780, "Team lunch", "", "", 0),
    (9, 540, 570, "Eye test", "", "", 0),
    (10, 1170, 1320, "Concert", "Harbour hall", "", 0),
    (14, 480, 750, "Boiler service", "", "", 0),
    (16, 780, 810, "Call the bank", "", "", 0),
    (22, 600, 660, "Dentist", "", "", 0),
    (24, 690, 780, "Lunch with Priya", "Café Lindqvist", "Has the spare battery. Ask about the hut key.", 0),
    (24, 840, 930, "Fix the gate antenna", "", "Bring the 868 MHz whip", 0),
    (26, 540, 900, "Ridge walk", "", "Meet at the pier", 0),
    (29, 900, 960, "Return the rope", "", "", 0),
]


def events(day):
    """The entries of one day of December, by time."""
    on = [e for e in EVENTS if e[0] == day or e[6] and day > e[0] and (day - e[0]) % e[6] == 0]
    return sorted(on, key=lambda e: e[1])


def parts(day):
    """Which bars a day gets in the month: 1 before noon, 2 noon to 17:00, 4 later."""
    edges = (0, 720, 1020, 1440)
    return sum(1 << i for i in range(3) if any(e[1] < edges[i + 1] and e[2] > edges[i] for e in events(day)))


def hm(m):
    return f"{m // 60:02d}:{m % 60:02d}"


# Text, changed, category, private. The first line is the title.
NOTES = [
    ("Antenna lengths\n\nQuarter wave, in air:\n  433 MHz   173 mm\n  868 MHz    86 mm\n  915 MHz    82 mm\n\nCut 3 % short, then trim.\n"
     "The case detunes it: measure\nwith the lid on.\n\nAsk Sam for the analyser", "10:12", "Workshop", 0),
    ("Shopping\nRice, limes, AA cells, solder", "Wed", "", 0), ("", "Tue", "", 1), ("Hut rules\nBoots off, last out closes gas", "Mon", "", 0),
    ("Ideas\nWeather log over mesh?", "Sat", "", 0), ("Bike sizes\nTyre 40-622, chain 11 sp", "12 Dec", "", 0),
    ("Reading list\nThe map that came to life", "4 Dec", "", 0),
]


# A long message from Nora, by Reticulum.
LETTER = (
    "We are back from the ridge, and it was worth every step.\n\n"
    "Start before eight. The first hour is in the shade, and the bridge is slippery until the sun is there. Take the left path at the cairn: the right one ends at the old quarry.\n\n"
    "The hut is open. The key hangs where it always did, there is gas for three days, and somebody has left a pack of candles. Water only from the upper spring.\n\n"
    "The repeater answers from the saddle on, and from the hut itself if you stand at the west window. I left my old whip there for you.\n\n"
    "The door sticks. Lift it by the handle and push low, and it opens without a sound.\n\n"
    "Two warnings. The cable at the second pylon hangs low, so keep to the wall side. And the dog at the last farm is loud, but it only wants to be talked to.\n\n"
    "If the wind turns to the west, do not wait for the evening: the ladder ices over within the hour, and the way round by the road takes three.\n\n"
    "Bring back the rope, the small stove and my blue cup, please. And write when you are down again, however late it is."
)


def preview(text):
    """What follows the title, on one line."""
    return " ".join(" ".join(text.split("\n")[1:]).split())


def _wave(i, period, height):
    """A triangle wave in whole numbers, so that the firmware's fake draws the same."""
    p = i % period
    return height * (2 * min(p, period - p)) // period


def thumb(n, u, v):
    """A pixel of thumbnail n: a sun, a far ridge in hatch, a near one in black."""
    far = 44 - _wave(u + 13 * n, 46, 18)
    near = 60 - _wave(u + 29 * n, 62, 14)
    sun = (u - 20 - 5 * n % 40) ** 2 + (v - 14) ** 2 < 64
    if u in (0, 73) or v in (0, 73) or v >= near:
        return True
    if v >= far:
        return (u + v) % 2 == 0
    return not sun and u % 4 == 0 and v % 4 == 0


def hills(n, u, v):
    """A pixel of picture n as the firmware's fake has it: two ridges under a light sky."""
    d = v - 170 + _wave(u + 29 * n, 90, 40)
    if d >= 0:
        return True
    return (u + v) % 2 == 0 if d >= -40 else u % 4 == 0 and v % 4 == 0


# 30 s of acceleration, 1/128 g, a value for each pixel.
MOTION = [[15 + _wave(i, 23, 14) - _wave(i, 61, 22) for i in range(222)], [-40 + _wave(i + 9, 35, 18) - _wave(i, 17, 8) for i in range(222)],
          [120 - _wave(i, 41, 12) for i in range(222)]]
# The recorder's last levels, newest at the right.
LEVELS = [6 + _wave(i, 14, 30) + _wave(i * 5, 9, 14) for i in range(56)]
