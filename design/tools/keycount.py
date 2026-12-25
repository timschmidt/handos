#!/usr/bin/env python3
"""How many key presses a Rune file costs: python3 design/tools/keycount.py

"Plain" is HandOS's ordinary text field. "Code" is a small model of the code
editor with the rules of design/README.md, "Typing code". The program looks
for the cheapest presses and replays them, so every rule is known to give the
exact text. It counts no mistakes and assumes a person who knows the rules."""
import heapq
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ALT = dict(zip("#123()_-+@*456/:;'\"789?!,.", "qwertyuiopasdfghjklzxcvbnm")) | {"0": "mic"}
# After `mic` in code. The first eleven keys and ` \\ ^ are where the symbol sheet has them.
SHEET = dict(zip("=%&<>[]{}|~`\\^", "qwertyuiopasdf"))
KEYWORDS = "as async await break const continue else enum false fn for if impl in is let loop match mod not pub return select self struct true use while".split()
STD = "all any chain clear cloned contains count enumerate extend filter find fold get insert is_empty is_some iter join keys len map max min next pop push remove replace rev round skip sort split sum take to_string trim unwrap unwrap_or values".split()
# Arguments that are nearly always a text, or a list: their signs come along.
QUOTED, LISTED = {"title", "text", "label", "name", "key", "question", "verb", "url"}, {"parts", "values", "texts"}
PAIRS = {"(": ")", "[": "]", "{": "}", '"': '"', "`": "`", "|": "|"}


def api():
    """Functions and methods with their arguments, from rune-api.md."""
    s = (ROOT / "rune-api.md").read_text().partition("## Functions")[2].partition("## Permissions")[0]
    fn, me = {}, {}
    for m, n, a in re.findall(r"`(\w+)::(\w+)\(([^)]*)\)", s):
        fn.setdefault(m, {})[n] = a
    for n, a in re.findall(r"`c?\.(\w+)\(([^)]*)\)", s):
        me[n] = a
    recs = [n for n in ("all", "find", "get", "add", "change", "remove")]
    for m in ("calendar", "contacts", "tasks", "notes"):
        fn.setdefault(m, {}).update({n: "" if n == "all" else "what" for n in recs})
    return fn, me


FN, ME = api()


def plain(text):
    """Presses in the ordinary text field: alt or alt twice, sym twice for the sheet."""
    off, lock = 0, 2
    for ch in text:
        sign = 1 if ch in " \n" or ch == "$" else None
        if ch in ALT:
            a, b = off + 2, lock + 1
        elif sign:
            a, b = off + 1, lock + 1
        elif ch in SHEET:
            a, b = off + 3, lock + 3
        else:
            a, b = off + (2 if ch.isupper() else 1), 10**9
        off, lock = min(a, b + 1), min(b, a + 2)
    return off


def words(text):
    """The names in a text. One behind `::` is not offered alone: `row` of `ui::row` is no variable."""
    return re.findall(r"(?<!::)\b[A-Za-z_]\w*", re.sub(r"//.*", "", text))


def arguments(mod, name):
    if mod:
        return FN.get(mod, {}).get(name, "x")
    none = ("clear", "is_empty", "is_some", "iter", "keys", "len", "pop", "next", "to_string", "values", "unwrap")
    return ME.get(name, "" if name in none else "x")


def signs(args):
    first = args.split(", ")[0]
    return ('"', '"') if first in QUOTED else ("[", "]") if first in LISTED else ("", "")


class Ed(tuple):
    """The editor: text before the caret and after it."""

    def __new__(cls, a="", b=""):
        return tuple.__new__(cls, (a, b))

    def popup(self):
        """What is typed of a word, and the first line of the list."""
        a, b = self
        line = a.rpartition("\n")[2]
        if "//" in line or line.count('"') % 2 or line.count("`") % 2 and not re.search(r"\$\{[^}]*$", line) or re.match(r"\w", b):
            return "", None
        if re.search(r"\b(let|for) \w*$", a):  # a new name: nothing to offer
            return "", None
        m = re.search(r"(?:(\w+)::|(\.))?([a-z_]\w*)?$", a)
        mod, dot, part = m[1], m[2], m[3] or ""
        own = words(a[:len(a) - len(part)] + " " + b)
        if mod:
            names = [(n, "(") for n in sorted(FN.get(mod, ()))]
        elif dot and not re.search(r"\d\.\w*$", a):
            seen = re.findall(r"[.{,(]\s*(\w+)(?=\s*[:.,)\]};\s])", a[:len(a) - len(part)] + " " + b)
            names = [(n, "(" if n in ME or n in STD else "") for n in dict.fromkeys(reversed(seen))] + [(n, "(") for n in sorted([*ME, *STD])]
        elif part and re.search(r"\bfn \w+$", a):  # used above, not written yet
            names = [(n, "") for n in dict.fromkeys(own) if n not in KEYWORDS and not re.search(rf"\bfn {n}\b", a[:len(a) - len(part)])]
        elif part:
            names = [(n, "") for n in dict.fromkeys(reversed(own)) if n not in FN] + [(n, "") for n in KEYWORDS] + [(n, "::") for n in sorted(FN)] + [(n, "!(") for n in ("dbg", "format", "println")]
        else:
            return "", None
        fits = [(n, tail, mod) for n, tail in names if part and n.startswith(part)]
        # A complete word closes the list, so that Enter is a new line again.
        return part, None if not fits or any(f[0] == part for f in fits) else fits[0]

    def settle(self):
        """Below a statement of several lines: back to the indent of its first line."""
        a, b = self
        lines = a.split("\n")
        i, deep = len(lines) - 2, 0
        if i < 1 or lines[-1].strip() or lines[i].lstrip()[:1] != "." or not self.end("\n".join(lines[:-1]), True).endswith(";"):
            return self
        while i > 0:
            deep += sum(c in ")]}" for c in lines[i]) - sum(c in "([{" for c in lines[i])
            if deep <= 0 and lines[i].lstrip()[:1] not in tuple(".)]}"):
                break
            i -= 1
        ind = lines[i][:len(lines[i]) - len(lines[i].lstrip())]
        return Ed("\n".join(lines[:-1] + [ind]), b) if len(ind) < len(lines[-1]) else self

    def key(self, k):
        if k not in "\n\b.":
            self = self.settle()
        a, b = self
        line = a.rpartition("\n")[2]
        ind = line[:len(line) - len(line.lstrip())]
        text = line.count('"') % 2 or (line.count("`") % 2 and not re.search(r"\$\{[^}]*$", line))
        if "//" in line:
            return Ed(a + k, b)
        if k == "\b":  # only this use of it is modelled: an empty line steps back
            return Ed(a[:-min(4, len(line))], b) if line and not line.strip() else self
        part, first = self.popup()
        if k == "\n" and first:  # Enter takes the marked line of the list
            n, tail, mod = first
            a += n[len(part):]
            if tail == "::":
                return Ed(a + "::", b)
            if tail:
                args = "x" if tail == "!(" else arguments(mod, n)
                p, q = signs(args)
                return Ed(a + tail + p, q + ")" + b) if args else Ed(a + "()", b)
            return Ed(a, b)
        if k == "\n" and a[-1:] not in "([{":  # or goes to the next argument
            m = re.match(r"[\"`]?(?=\))", b)
            args = self.call() if m else None
            if args:
                p, q = signs(args)
                return Ed(a + m[0] + ", " + p, q + b[len(m[0]):])
        if k == "\n":
            here = b.partition("\n")[0]
            if not line.strip() and not here:  # an empty line is left: out of the block
                m = re.match(r"\n(\s*[)\]}]+)(\n?)", b)
                if m and m[1].strip():
                    body = a[:len(a) - len(line) - 1]
                    body = self.end(body, bool(re.match("for|while|loop", self.open(body)[1])))
                    a = body + "\n" + m[1]
                    b = b[1 + len(m[1]):]
                    back = m[1][:len(m[1]) - len(m[1].lstrip())]
                    # Behind a whole function comes an empty line.
                    return Ed(a + ("\n" + back if back else "\n\n"), b) if "}" in m[1] else Ed(a, b)
            if line.strip() == "else" and a.endswith("}\n" + line):
                a, line = a[:-len(line) - 1] + " else", ind + "} else"
            if m := re.search(r"\bfn (\w+)$", line):  # every function of an app starts with the state
                a += "()" if m[1] in ("start", "main") else "(s)"
            if re.fullmatch(r"[\s)\]}\"`|]*", here):
                a = a[:-1] if a.endswith(", ") and not here.strip() else a
                line = a.rpartition("\n")[2]
                whole = a.rpartition("\n")[2] + here
                if line and line[-1] in "[{" and here[:1] == PAIRS[line[-1]]:  # behind `(` it goes past
                    return Ed(a + "\n" + ind + "    ", "\n" + ind + b)
                a, b = a + here, b[len(here):]
                if re.match(r"\s*(pub |async |fn |if |for |while |loop\b|else|match |\} else)", whole) and not whole.rstrip().endswith(("{", "}")):
                    return Ed(a + " {\n" + ind + "    ", "\n" + ind + "}" + b)
                a = self.end(a)
                return Ed(a + "\n" + ind, b)
            return Ed(a + "\n" + ind, b)
        over = b.lstrip(" ")
        if over[:1] == k and k in ")]}\"`|":  # typing over what is there
            return Ed(a + b[:len(b) - len(over)] + k, over[1:])
        if text:
            if k == "$" and "`" in line:
                return Ed(a + "${", "}" + b)
            return Ed(a + k, b)
        if k == "$":
            return Ed(a + "=", b)
        if k == "#":
            return Ed(a + "#{ ", " }" + b)
        if k in PAIRS:
            return Ed(a + k, PAIRS[k] + b)
        if k == ",":
            return Ed(a + ", ", b)
        if k == " " and re.search(r"\blet \w+$", line):
            return Ed(a + " = ", b)
        if k == " " and re.search(r"\bfor \w+$", line):
            return Ed(a + " in ", b)
        if k == "." and part in FN and not re.search(rf"\b(let|for) {part}\b", a):
            return Ed(a + "::", b)
        if not line.strip():  # a new line begins: does the one above need its semicolon?
            if k == ".":
                a = re.sub(r"[;,](\n\s*)$", r"\1", a)
                if not re.search(r"\n\s*\.[^\n]*\n\s*$", a) and not re.search(r"\n\s*[)\]}]+\n\s*$", a):
                    a += "    "
            elif k not in ")]}":
                m = re.search(r"\n\s*$", a)
                if m:
                    a = self.end(a[:m.start()], True) + a[m.start():]
        return Ed(a + k, b)

    def call(self):
        """The arguments still missing in the call at the caret."""
        deep, commas, quote, a = 0, 0, False, self[0]
        for i in range(len(a) - 1, -1, -1):
            c = a[i]
            if c == '"':
                quote = not quote
            elif c in ")]}":
                deep += 1
            elif c in "([{":
                deep -= 1
                if deep < 0:
                    m = re.search(r"(?:(\w+)::|\.)(\w+)$", a[:i])
                    if c != "(" or not m or not (m[1] in FN or m[2] in ME):
                        return None
                    return ", ".join(arguments(m[1], m[2]).split(", ")[commas + 1:])
            elif c == "," and deep == 0:
                commas += 1
        return None

    @staticmethod
    def open(a):
        """The bracket that the caret is in, and the line it ends."""
        deep = 0
        for i in range(len(a) - 1, -1, -1):
            if a[i] in ")]}":
                deep += 1
            elif a[i] in "([{":
                deep -= 1
                if deep < 0:
                    return (a[i], a[:i].rpartition("\n")[2].strip()) if a[i + 1:i + 2] == "\n" else ("", "")
        return "", ""

    def end(self, a, sure=False):
        """`a` with the comma or semicolon that its last line needs."""
        lines = a.split("\n")
        last = lines[-1]
        kind, head = self.open(a)
        if not last.strip() or last.rstrip()[-1] in ";{},([|&+-*/=" or "//" in last:
            return a
        if kind in ("(", "[") or head.endswith("#"):
            return a + ","
        i, ind = len(lines) - 1, lambda s: len(s) - len(s.lstrip())
        while i and (lines[i].lstrip()[:1] in tuple(".)]}") or ind(lines[i]) > ind(last)):
            i -= 1
        first = lines[i]
        if sure and kind or re.match(r"\s*(let|return|break|continue|const|use)\b", first) or kind and re.search(r"[^=<>!]=[^=>]", last):
            return a + ";"
        return a


def norm(s):
    """Text without what the editor adds or joins a little later."""
    return re.sub(r"(?m)^(\s*)\} else\b", r"\1}\n\1else", re.sub(r"[;,](?=\s*\n)", "", s))


def fit(goal, a):
    """How far `a` agrees with the goal, or None."""
    n = norm(a)
    if goal.startswith(n):
        return len(n)
    n = norm(a[:-1])
    return len(n) if a[-1:] in tuple(",;") and goal.startswith(n + "\n") else None


def presses(ch):
    if ch in ALT or ch.isupper():
        return 2, ("alt " + ALT[ch]) if ch in ALT else "⇧ " + ch.lower()
    if ch in SHEET:
        return 2, "mic " + SHEET[ch]
    return 1, {"\n": "⏎", "\b": "⌫", " ": "space"}.get(ch, ch)


def code(target, start=("", "")):
    """The cheapest presses for `target` in the code editor."""
    goal = norm(target)
    heap, best, n = [(0, 0, Ed(*start), None)], {}, 0
    prev = {}
    while heap:
        cost, _, e, _ = heapq.heappop(heap)
        if best.get(e, 1 << 30) < cost:
            continue
        if e[0] + e[1] == target and not e[1].strip(")]} \n"):
            out = []
            while e in prev:
                e, k = prev[e]
                out.append(k)
            return cost, out[::-1]
        have = fit(goal, e[0]) or fit(goal, e[0].rstrip(" ")) or 0
        rest = goal[have:].lstrip("\n")
        want = {"." if rest.startswith("::") else "", "\n", "\b", goal[have:have + 1], rest.lstrip()[:1], "$", " ", target[len(e[0]):len(e[0]) + 1]} - {""}
        for ch in sorted(want):  # sorted: the same presses every time
            f = e.key(ch)
            # An indented empty line may still be left again with Enter.
            if f == e or fit(goal, f[0]) is None and (ch not in "\n\b" or fit(goal, f[0].rstrip(" ")) is None):
                continue
            c, name = presses(ch)
            if cost + c < best.get(f, 1 << 30):
                best[f], prev[f] = cost + c, (e, name)
                n += 1
                heapq.heappush(heap, (cost + c, n, f, None))
    return None, []


# Ten lines as they come in most apps.
TEN = """pub fn view(s) {
    let rows = [];
    for h in s.habits {
        let done = h.last == clock::today();
        rows.push(ui::row(h.name).ticked(done));
    }
    let list = ui::list(rows).tick(flip);
    ui::page("Habits", [list])
        .button("Add", add)
}"""


def main():
    print("file            lines  signs  plain   code")
    for name, s in [("ten lines", TEN)] + [(p.name, p.read_text().rstrip("\n")) for p in sorted((ROOT / "rune").glob("*.rn"))]:
        cost, keys = code(s)
        print(f"{name:<15}{s.count(chr(10)) + 1:>6}{len(s):>7}{plain(s):>7}{cost or 'none':>7}")
        if "-v" in sys.argv:
            print("   ", " ".join(keys))


if __name__ == "__main__":
    main()
