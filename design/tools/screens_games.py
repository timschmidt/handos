"""The Games app: its list, the five games as they are played, and the pages
around them. The board of 4096 is `74-game` in screens_apps."""
import ui
from px import B, BOT, F, H, ROW, TITLE, TOP, W, Wh
from screens_apps import MED, board_4096
from screens_system import SCREENS, screen

# -- Parts --------------------------------------------------------------------
# Solid suits are black, outlined ones red.
SUITS = [
    "....#....|...###...|..#####..|.#######.|#########|#########|.##.#.##.|....#....|...###...",
    ".##...##.|#..#.#..#|#...#...#|#.......#|#.......#|.#.....#.|..#...#..|...#.#...|....#....",
    "...###...|...###...|...###...|.##.#.##.|#########|#########|.##.#.##.|....#....|...###...",
    "....#....|...#.#...|..#...#..|.#.....#.|#.......#|.#.....#.|..#...#..|...#.#...|....#....",
]
RANKS = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"]
CARD_W, CARD_H, PITCH = 32, 42, 34
TABLE = TOP + 52

# Cells of the seven pieces, as in hand-games.
PIECES = {
    "I": [(0, 1), (1, 1), (2, 1), (3, 1)], "O": [(0, 0), (1, 0), (0, 1), (1, 1)], "T": [(1, 0), (0, 1), (1, 1), (2, 1)],
    "S": [(1, 0), (2, 0), (0, 1), (1, 1)], "Z": [(0, 0), (1, 0), (1, 1), (2, 1)], "J": [(0, 0), (0, 1), (1, 1), (2, 1)],
    "L": [(2, 0), (0, 1), (1, 1), (2, 1)],
}
CELL = 13
WELL_X, WELL_Y = 6, TOP + 2


def bitmap(c, x, y, art, k=1, ink=B):
    for j, r in enumerate(art.split("|")):
        for i, v in enumerate(r):
            if v == "#":
                c.rect(x + i * k, y + j * k, k, k, ink)


def notice(c, middle, head, lines):
    """What a game says, in a box over it."""
    w = max([F["uib"].width(head)] + [F["ui"].width(s) for s in lines]) + 28
    h = 26 + 16 * len(lines)
    x, y = (W - w) // 2, middle - h // 2
    c.rrect(x - 2, y - 2, w + 4, h + 4, 5, Wh)
    c.frame(x, y, w, h, 2, r=4, fill=Wh)
    c.text(W // 2, y + 9, head, "uib", align="c")
    for i, s in enumerate(lines):
        c.text(W // 2, y + 25 + 16 * i, s, "ui", align="c")


# -- The list -----------------------------------------------------------------
def small_cells(c, x, y, cells, ink, s=6):
    for i, j in cells:
        c.rect(x + i * s, y + j * s, s - 1, s - 1, ink)


def picture(c, x, y, game, ink):
    """32 x 32, one for each game."""
    if game == "4096":
        for i, j, fill in ((0, 0, 0), (1, 0, 1), (0, 1, 1), (1, 1, 0)):
            c.frame(x + 1 + i * 16, y + 1 + j * 16, 14, 14, 2, ink, 3, ink if fill else None)
    elif game == "Solitaire":
        c.frame(x + 2, y + 2, 20, 26, 2, ink, 3)
        c.frame(x + 9, y + 5, 21, 26, 2, ink, 3, Wh if ink == B else B)
        bitmap(c, x + 15, y + 13, SUITS[0], 1, ink)
    elif game == "Blocks":
        small_cells(c, x + 7, y + 2, PIECES["T"], ink)
        small_cells(c, x + 1, y + 20, [(0, 0), (4, 0), (0, 1), (1, 1), (2, 1), (4, 1)], ink)
    elif game == "Bricks":
        for i, j in ((0, 0), (1, 0), (2, 0), (0, 1), (2, 1)):
            c.rect(x + 1 + i * 10, y + 2 + j * 6, 9, 5, ink)
        c.d.ellipse((x + 13, y + 17, x + 18, y + 22), fill=ink)
        c.rect(x + 8, y + 27, 16, 3, ink)
    else:
        c.line([(x + 9, y + 21), (x + 18, y + 13)], 3, ink)
        c.rect(x + 3, y + 21, 12, 4, ink)
        c.rect(x + 1, y + 25, 16, 4, ink)
        for i, j in ((21, 9), (25, 8), (29, 10)):
            c.rect(x + i, y + j, 2, 2, ink)
        c.rect(x, y + 30, 32, 2, ink)


@screen("74a-games", "Every game goes on where it was left, also after a restart. Settings, Help and Scores belong to the game in focus.", MED)
def games(c):
    ui.title(c, "Games")
    rows = [("4096", "Saved: 3,268 points", "Best: 12,804"), ("Solitaire", "Saved: 9 of 52 cards", "Best: 745"),
            ("Blocks", "Saved: 4,260 points", "Best: 18,350"), ("Bricks", "Saved: 1,240 points", "Best: 2,310"),
            ("Salvo", "No saved game", "Not played to the end yet")]
    for i, (name, saved, best) in enumerate(rows):
        y = TOP + 52 * i
        if i == 0:
            c.rect(0, y, W, 52)
        ink = Wh if i == 0 else B
        picture(c, 10, y + 10, name, ink)
        c.text(54, y + 9, name, "uib", ink)
        c.text(54, y + 24, saved, "small", ink)
        c.text(54, y + 37, best, "small", ink)
        if i:
            c.dots(8, y + 51, 224)
    ui.bar(c, "Settings", "Help", right=("Scores",))


# -- Solitaire ----------------------------------------------------------------
def card(c, x, y, card_no, h=CARD_H, low=True):
    suit, rank = divmod(card_no, 13)
    c.frame(x, y, CARD_W, CARD_H, 1, r=4, fill=Wh)
    c.text(x + 3, y + 3, RANKS[rank], "uib")
    bitmap(c, x + 20, y + 3, SUITS[suit])
    if low:
        bitmap(c, x + 7, y + 19, SUITS[suit], 2)


def back(c, x, y):
    c.frame(x, y, CARD_W, CARD_H, 1, r=4, fill=Wh)
    c.pat(x + 3, y + 3, CARD_W - 6, CARD_H - 6, "p25")


def place(c, x, y, suit=None):
    c.frame(x, y, CARD_W, CARD_H, 1, r=4, fill=Wh)
    if suit is not None:
        bitmap(c, x + 11, y + 16, SUITS[suit])


def column_x(i):
    return 1 + i * PITCH


def offsets(down, up):
    """How far the cards of a column stand apart: closed, open."""
    room = BOT - 4 - TABLE - CARD_H - 5 * down
    return 5, min(16, room // max(1, up - 1))


SOL_TOPS = {"waste": [22], "found": [1, 14, None, 40]}
SOL_COLS = [(0, [12, 24, 10]), (1, [33]), (1, [48, 47 - 26 + 13, ]), (3, [9, 21, 7]), (3, [50, 11]), (5, [36]), (6, [5])]


def solitaire_board(c, cols, waste, found, stock=True):
    y = TOP + 4
    if stock:
        back(c, column_x(0), y)
    else:
        place(c, column_x(0), y)
    place(c, column_x(1), y)
    for i, n in enumerate(waste[-3:]):
        card(c, column_x(1) + 13 * i, y, n)
    for s, n in enumerate(found):
        if n is None:
            place(c, column_x(3 + s), y, s)
        else:
            card(c, column_x(3 + s), y, n)
    for i, (down, up) in enumerate(cols):
        x, y = column_x(i), TABLE
        d, u = offsets(down, len(up))
        if not down and not up:
            place(c, x, y)
        for _ in range(down):
            back(c, x, y)
            y += d
        for k, n in enumerate(up):
            card(c, x, y, n, low=k + 1 == len(up))
            y += u


def cards(s):
    """"Ks Qh": the numbers of these cards."""
    return [("shcd".index(t[-1])) * 13 + RANKS.index(t[:-1]) for t in s.split()]


SOL = dict(cols=[(0, cards("Kd Qs Jh")), (1, cards("9c 8d")), (2, cards("6s")), (1, cards("10s 9h 8s 7d")), (3, cards("Jc 10d")), (4, cards("5h")), (6, cards("4c"))],
           waste=cards("7h"), found=[cards("2s")[0], cards("3h")[0], cards("Ac")[0], cards("3d")[0]])


@screen("74b-solitaire", "Hearts and diamonds are outlined. A tap sends a card where it fits, a drag from pile to pile chooses. Black: what is picked up.", MED)
def solitaire(c):
    ui.title(c, "Solitaire", back=True)
    solitaire_board(c, **SOL)
    # The nine and all that lies on it are picked up.
    x, y = column_x(3), TABLE + 5 + 16
    c.invert(x + 1, y + 1, CARD_W - 2, 2 * 16 + CARD_H - 2)
    ui.bar(c, "New", "Undo", "Collect")
    c.text(232, BOT + 13, "110", "uib", align="r")


# -- Blocks -------------------------------------------------------------------
STACK = ["..........", "#.........", "##......##", "###..#.###", "####.#####", "####.#####", "#########."]


def blocks_side(c, score, lines, level, nxt, hold, stopped):
    c.text(146, TOP + 7, "Score", "smallb")
    c.text(232, TOP + 20, score, "head", align="r")
    for y, a, b in ((44, "Lines", lines), (60, "Level", level)):
        c.text(146, TOP + y, a, "small")
        c.text(232, TOP + y - 1, b, "uib", align="r")
    if stopped:
        return
    c.dots(146, TOP + 76, 86)
    c.text(146, TOP + 84, "Next", "smallb")
    for i, p in enumerate(nxt):
        small_cells(c, 160, TOP + 98 + 30 * i, [(x, y - (p == "I")) for x, y in PIECES[p]], B, 11)
    c.dots(146, TOP + 188, 86)
    c.text(146, TOP + 196, "Hold", "smallb")
    if hold:
        small_cells(c, 160, TOP + 212, [(x, y - (hold == "I")) for x, y in PIECES[hold]], B, 11)


def blocks_board(c, piece, at, ghost):
    c.frame(WELL_X - 2, WELL_Y - 2, 10 * CELL + 3, 20 * CELL + 3, 1)
    for j, r in enumerate(STACK):
        for i, v in enumerate(r):
            if v == "#":
                x, y = WELL_X + i * CELL, WELL_Y + (20 - len(STACK) + j) * CELL
                c.rect(x, y, CELL - 1, CELL - 1)
                c.rect(x + 4, y + 4, 4, 4, Wh)
    for i, j in PIECES[piece]:
        c.frame(WELL_X + (at[0] + i) * CELL, WELL_Y + (ghost + j) * CELL, CELL - 1, CELL - 1, 1)
        c.rect(WELL_X + (at[0] + i) * CELL, WELL_Y + (at[1] + j) * CELL, CELL - 1, CELL - 1)


def blocks_page(c, stopped=False):
    ui.title(c, "Blocks", back=True)
    blocks_board(c, "T", (3, 4), 14)
    blocks_side(c, "4,260", "12", "2", ["L", "O", "S"], "I", stopped)


@screen("74c-blocks", "The falling piece is solid, what lies still has a hole, the outline shows where it lands. Tap turns, a slide moves, a flick down drops.", MED)
def blocks(c):
    blocks_page(c)
    ui.bar(c, "Pause", right=("Hold", "Drop"))


@screen("74f-paused", "A game in real time stops when it is left, covered or locked, and waits. What comes next is hidden meanwhile.", MED)
def paused(c):
    blocks_page(c, stopped=True)
    notice(c, 154, "Paused", ["Tap or press P to go on"])
    ui.bar(c, ("Go on", {"default": True}), "New", right=("Scores",))


@screen("74g-game-over", "The end of a game with its result, and what it is worth.", MED)
def game_over(c):
    ui.title(c, "4096", back=True)
    board_4096(c, ((2, 4, 8, 2), (16, 8, 32, 4), (64, 32, 8, 16), (256, 128, 32, 4)))
    notice(c, 176, "Game over", ["3,268 points", "Best: 12,804"])
    ui.bar(c, ("New", {"default": True}), right=("Scores",))


# -- Bricks -------------------------------------------------------------------
BRICKS = ["............", "222222222222", "1.1.1..1.1.1", "#1.1.11.1.1#", "1.1.1..1.1.1", "222222222222", "............", "##.1....1.##"]
FIELD = TOP + 20


@screen("74d-bricks", "The ball is as large as a step it makes between two pictures, so its way has no gaps. The paddle follows the finger, wherever that is.", MED)
def bricks(c):
    ui.title(c, "Bricks", back=True)
    x = c.text(6, TOP + 5, "Score ")
    c.text(x, TOP + 5, "1,240", "uib")
    c.text(134, TOP + 5, "Level 5", align="c")
    for i in range(3):
        c.d.ellipse((W - 6 - 9 - 12 * i, TOP + 5, W - 6 - 12 * i, TOP + 14), fill=B)
    c.rect(0, FIELD - 1, W, 1)
    for j, r in enumerate(BRICKS):
        for i, v in enumerate(r):
            if v == ".":
                continue
            x, y = 13 + i * 18, FIELD + 15 + j * 13
            c.frame(x, y, 17, 12, 2 if v == "#" else 1)
            if v == "2":
                c.pat(x + 1, y + 1, 15, 10, "p50")
            elif v == "#":
                c.pat(x + 2, y + 2, 13, 8, "hatch")
    c.rrect(96, FIELD + 228, 48, 8, 4)
    c.d.ellipse((140, FIELD + 150, 151, FIELD + 161), fill=B)
    ui.bar(c, "Pause")


# -- Salvo --------------------------------------------------------------------
LAND = [(0, 60), (40, 66), (70, 52), (110, 110), (140, 118), (170, 74), (200, 58), (239, 64)]


def land(x):
    for (a, p), (b, q) in zip(LAND, LAND[1:]):
        if x <= b:
            return p + int((q - p) * (x - a) / (b - a))
    return 0


def tank(c, x, edge, tip, white, health):
    y = H - 34 - land(x)
    px, py = x, y - 7
    c.line([(px, py), (px + edge[0], py + edge[1])], 5, Wh)
    c.rrect(x - 7, y - 9, 15, 9, 2, Wh)
    c.line([(px, py), (px + tip[0], py + tip[1])], 3)
    c.rrect(x - 4, y - 8, 9, 5, 2)
    c.rrect(x - 6, y - 4, 13, 4, 1)
    if white:
        c.rect(x - 2, y - 6, 5, 2, Wh)
        c.rect(x - 4, y - 3, 9, 2, Wh)
    c.rect(x - 11, y - 30, 23, 7, Wh)
    c.frame(x - 10, y - 29, 21, 5)
    c.rect(x - 9, y - 28, health, 3)
    return px, py


def world(c):
    ui.title(c, "Salvo", back=True)
    y = TOP + 7
    x = c.text(6, y, "You", "uib")
    c.text(x + 8, y, "60°  52.0 %")
    x = c.text(232 + 2, y, "2.0", align="r") - F["ui"].width("2.0") - 5
    c.rect(x - 15, y + 3, 15, 2)
    for k in range(1, 5):
        c.rect(x - k, y + 4 - k, 1, 2 * k)
    c.rect(0, TOP + 23, W, 1)
    for x in range(W):
        c.rect(x, BOT - land(x), 1, land(x))


@screen("74e-salvo", "The barrel points at the finger, and the dots reach as far as the shot is strong. The arrow is the wind.", MED)
def salvo(c):
    world(c)
    px, py = tank(c, 30, (6, -10), (6, -9), False, 19)
    tank(c, 208, (-8, -8), (-8, -7), True, 12)
    y = BOT - land(30) - 8 - 21 - 7
    for k in range(4):
        c.rect(27 + k, y + k, 7 - 2 * k, 1)
    for d in range(20, 63, 10):
        size = 5 if d + 10 > 62 else 3
        x, y = int(px + .5 + .5 * d), int(py + 1 - .866 * d)
        c.d.ellipse((x - size // 2 - 1, y - size // 2 - 1, x - size // 2 + size, y - size // 2 + size), fill=Wh)
        c.d.ellipse((x - size // 2, y - size // 2, x - size // 2 + size - 1, y - size // 2 + size - 1), fill=B)
    ui.bar(c, "Fire", right=("pop:Heavy shell: 3",))


@screen("74k-weapons", "The weapons of Salvo, from the pop-up in its command bar or W.", MED)
def weapons(c):
    ui.title(c, "Salvo", back=True)
    c.text(8, TOP + 11, "Choose a weapon", "uib")
    rows = [("Shell", "Never runs out", None), ("Heavy shell", "A bigger blast", "3"), ("Cluster", "Splits into three at the top", "2"), ("Roller", "Rolls downhill, then goes off", "2"),
            ("Digger", "Cuts a trench first", "2"), ("Dirt bomb", "Buries, does not hurt", "2"), ("Smoke", "Shows the wind", "3")]
    c.rect(0, TOP + 32, W, 1)
    for i, (a, b, v) in enumerate(rows):
        ui.row(c, TOP + 33 + i * ROW, a, b, v, sel=i == 1)
    ui.bar(c, "Back")


# -- The pages around a game ---------------------------------------------------
@screen("74h-game-settings", "What a new game is like. The game that is open keeps its rules.", MED)
def game_settings(c):
    ui.title(c, "Solitaire", back=True)
    rows = [("Cards at a time", None, "One"), ("Through the stock", None, "No limit"), ("Counted", None, "Points"),
            ("Deals", "Checked: a way to win was found", "Checked"), ("Safe cards", "Go to their piles by themselves", "On")]
    for i, (a, b, v) in enumerate(rows):
        ui.row(c, TOP + i * ROW, a, b, v)
    c.text(8, BOT - 16, "A change counts from the next game", "small")
    ui.bar(c, "Help", "Scores", right=("pop:Solitaire",))


@screen("74i-scores", "Best results for each set of rules, the one in use first.", MED)
def scores(c):
    ui.title(c, "Scores", back=True)
    for x, n, s in ((40, "58", "Played"), (120, "21", "Won"), (200, "36 %", "Share")):
        c.text(x, TOP + 12, n, "num24", align="c")
        c.text(x, TOP + 38, s, "small", align="c")
    y = ui.section(c, TOP + 52, "Best results")
    rows = [("745", "One, no limit, points, checked", "41 played, 18 won"), ("610", "Three, 3 times, points, any", "12 played, 2 won"), ("6:42", "One, no limit, time, checked", "5 played, 1 won")]
    for i, (a, b, v) in enumerate(rows):
        ui.row(c, y + i * ROW, a, b, sel=i == 0, bold=True, corner=v)
    ui.bar(c, "Clear…", right=("pop:Solitaire",))


@screen("74j-game-help", "The rules in a few lines, then the keys. One page for each game.", MED)
def game_help(c):
    ui.title(c, "Help", back=True)
    y = c.para(8, TOP + 8, "Fill whole rows with the falling pieces; they go. The game ends when the pile reaches the top.", 224)
    y = ui.section(c, y + 1, "Keys")
    for keys, what in ((["S", "F"], "Left, right"), (["E"], "Turn"), (["D"], "Faster while held"), (["Space"], "Drop at once"), (["W"], "Hold for later"), (["P"], "Pause")):
        x = 8
        for k in keys:
            x = ui.keycap(c, x, y + 1, k) + 3
        c.text(66, y + 4, what)
        y += 18
    y = ui.section(c, y + 2, "Touch")
    c.para(8, y + 3, "Slide to move, tap to turn, flick down to drop and up to hold.", 224)
    ui.bar(c, "Settings", "Scores", right=("pop:Blocks",))
