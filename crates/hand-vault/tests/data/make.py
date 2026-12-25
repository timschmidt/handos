"""Makes the test vectors in this folder, with libsodium (pynacl), the Argon2
reference code (argon2-cffi) and Python's own hashlib, hmac and csv.

    pip install argon2-cffi pynacl
    python3 make.py            writes the vectors
    python3 make.py check      opens export-by-handos.bin, which the Rust test wrote
"""
import csv
import hashlib
import hmac
import io
import json
import pathlib
import random
import struct
import sys

import argon2.low_level as argon
from nacl import bindings as sodium

here = pathlib.Path(__file__).parent
sys.path.insert(0, str(here.parent.parent / "tools"))
import open_export  # noqa: E402

r = random.Random(5)


def kdf(code, salt, kib, passes):
    return argon.hash_secret_raw(code, salt, passes, kib, 1, 64, argon.Type.ID)


def seal(pair, plain, *context, salt=None):
    bound = open_export.bind(*context)
    salt = salt or r.randbytes(24)
    nonce = hmac.new(pair[32:], salt + bound + plain, hashlib.sha256).digest()[:24]
    return b"\x01" + nonce + sodium.crypto_aead_xchacha20poly1305_ietf_encrypt(plain, bound, nonce, pair[:32])


def text(max_bytes, letters="abcXYZ 019,\";'\\\r\n\tåß€京🔑"):
    s = ""
    n = r.randrange(max_bytes)
    while len((s + "🔑").encode()) < n:
        s += r.choice(letters)
    return s


def pad(b, step):
    return b + bytes(-len(b) % step)


def make_entry():
    """The bytes of an entry and what a reader must find."""
    kind, title, subtitle = r.randrange(1, 6), text(97), text(89)
    t, s = title.encode(), subtitle.encode()
    favourite = r.random() < 0.3
    head = pad(bytes([1, kind, favourite, len(t)]) + t + bytes([len(s)]) + s, 192)
    body, fields = b"\x01", []
    for _ in range(r.choice([0, 1, 3, 8])):
        role, label, hidden = r.randrange(1, 9), text(40), r.random() < 0.5
        if role == 4:
            alg, form = r.randrange(1, 4), r.randrange(2)
            number = r.choice([30, 60]) if form == 0 else r.randrange(1 << 40)
            v = struct.pack("<BBBQ", alg, r.randrange(6, 9), form, number) + r.randbytes(r.randrange(1, 65))
        elif role == 6:
            v = b"\xff" + r.randbytes(r.randrange(400))
        else:
            v = text(r.choice([10, 100, 1000])).encode()
        body += bytes([role, hidden, len(label.encode())]) + label.encode() + struct.pack("<I", len(v)) + v
        shown = open_export.value(role, v)
        fields.append({"role": open_export.ROLES[role], "label": label, "hidden": hidden, "value": shown, "raw": v.hex()})
    out = {"kind": open_export.KINDS[kind], "favourite": favourite, "title": title, "subtitle": subtitle, "fields": fields}
    return head + pad(body, 64), out


def make_export(passphrase, count):
    salt = r.randbytes(16)
    header = struct.pack("<8sBBHIII16s", b"HVEXPORT", 1, 1, 0, 256, 2, 1, salt)
    pair = kdf(passphrase, salt, 256, 2)
    out, entries = header, []

    def piece(plain, last=0):
        front = struct.pack("<I", len(plain) + 41 | last)
        return front + seal(pair, plain, b"export", header, struct.pack("<I", len(entries)), front)

    for _ in range(count):
        plain, e = make_entry()
        out += piece(plain)
        entries.append(e)
    return out + piece(struct.pack("<I", count), open_export.LAST), entries


def lines(entries):
    """One line per entry and field, simple enough for a test without a JSON reader."""
    for e in entries:
        kind = {v: k for k, v in open_export.KINDS.items()}[e["kind"]]
        yield f"entry {kind} {int(e['favourite'])} -{e['title'].encode().hex()} -{e['subtitle'].encode().hex()}"
        for f in e["fields"]:
            role = {v: k for k, v in open_export.ROLES.items()}[f["role"]]
            yield f"field {role} {int(f['hidden'])} -{f['label'].encode().hex()} -{f['raw']}"


def write():
    with open(here / "argon2.txt", "w") as f:
        for kib, passes in [(8, 1), (8, 3), (9, 1), (63, 2), (64, 1), (1000, 3), (2048, 2), (2048, 6)]:
            code, salt = r.randbytes(r.randrange(4, 40)), r.randbytes(16)
            print(kib, passes, code.hex(), salt.hex(), kdf(code, salt, kib, passes).hex(), file=f)
    with open(here / "sealed.txt", "w") as f:
        for n in [0, 1, 31, 32, 63, 64, 65, 200]:
            pair, a, b, plain, salt = r.randbytes(64), r.randbytes(n % 7), r.randbytes(9), r.randbytes(n), r.randbytes(24)
            sealed = seal(pair, plain, a, b, salt=salt)
            print(pair.hex(), "-" + a.hex(), b.hex(), "-" + plain.hex(), sealed.hex(), salt.hex(), file=f)
    data, entries = make_export(b"correct horse battery", 12)
    shown = [dict(e, fields=[{k: v for k, v in f.items() if k != "raw"} for f in e["fields"]]) for e in entries]
    assert open_export.read(data, b"correct horse battery") == shown
    (here / "export-by-python.bin").write_bytes(data)
    (here / "export-by-python.txt").write_text("\n".join(lines(entries)) + "\n")

    out = io.StringIO()
    w = csv.writer(out)
    w.writerow(["Group", "Title", "Username", "Password", "URL", "Notes", "Odd one"])
    with open(here / "random-csv.txt", "w") as f:
        for _ in range(300):
            row = [text(30) for _ in range(7)]
            row[1] = "t" + row[1]
            w.writerow(row)
            print(*("-" + c.encode().hex() for c in row), file=f)
    (here / "random.csv").write_bytes(out.getvalue().encode())


def check():
    entries = open_export.read((here / "export-by-handos.bin").read_bytes(), b"correct horse battery")
    want = json.loads((here / "export-by-handos.json").read_text())
    assert entries == want, json.dumps(entries, indent=1, ensure_ascii=False)
    print("opened", len(entries), "entries, all as expected")


check() if sys.argv[1:] == ["check"] else write()
