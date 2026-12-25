#!/usr/bin/env python3
"""Opens a HandOS vault export on any computer and prints it as JSON.

    pip install argon2-cffi pynacl
    python3 open_export.py vault.hve

The form is described in crates/hand-vault/FORMAT.md. This program shares no
code with HandOS. Its output holds all passwords in the clear.
"""
import base64
import getpass
import hashlib
import json
import struct
import sys

import argon2.low_level as argon
from nacl import bindings as sodium

KINDS = {1: "login", 2: "note", 3: "ssh key", 4: "one-time code", 5: "card"}
ROLES = {1: "user", 2: "password", 3: "url", 4: "one-time code", 5: "notes", 6: "ssh private", 7: "ssh public", 8: "custom"}
LAST = 1 << 31


class Bad(Exception):
    pass


def bind(*context):
    parts = [b"HandOS sealed 1", *context]
    return hashlib.sha256(b"".join(struct.pack("<I", len(p)) + p for p in parts)).digest()


def unseal(key, sealed, *context):
    if len(sealed) < 41 or sealed[0] != 1:
        raise Bad("not a sealed piece")
    try:
        return sodium.crypto_aead_xchacha20poly1305_ietf_decrypt(sealed[25:], bind(*context), sealed[1:25], key)
    except Exception:
        raise Bad("wrong passphrase, or the file is damaged") from None


def value(role, v):
    if role == 4:
        alg, digits, form, number = struct.unpack("<BBBQ", v[:11])
        return {
            "algorithm": {1: "SHA1", 2: "SHA256", 3: "SHA512"}[alg],
            "digits": digits,
            ["period", "counter"][form]: number,
            "secret": base64.b32encode(v[11:]).decode().rstrip("="),
        }
    try:
        return v.decode()
    except UnicodeDecodeError:
        return {"base64": base64.b64encode(v).decode()}


def entry(plain):
    head, body = plain[:192], plain[192:]
    if head[0] != 1 or body[0] != 1:
        raise Bad("written by a newer version")
    t = 4 + head[3]
    out = {
        "kind": KINDS.get(head[1], head[1]),
        "favourite": bool(head[2] & 1),
        "title": head[4:t].decode(),
        "subtitle": head[t + 1 : t + 1 + head[t]].decode(),
        "fields": [],
    }
    at = 1
    while at + 3 <= len(body) and body[at]:
        role, flags, n = body[at : at + 3]
        label = body[at + 3 : at + 3 + n].decode()
        at += 3 + n
        (size,) = struct.unpack("<I", body[at : at + 4])
        v = body[at + 4 : at + 4 + size]
        at += 4 + size
        out["fields"].append(
            {"role": ROLES.get(role, role), "label": label, "hidden": bool(flags & 1), "value": value(role, v)}
        )
    return out


def read(data, passphrase):
    header = data[:40]
    magic, version, kdf, zero, kib, passes, lanes, salt = struct.unpack("<8sBBHIII16s", header)
    if magic != b"HVEXPORT" or (version, kdf, zero) != (1, 1, 0):
        raise Bad("not a vault export of a version known here")
    key = argon.hash_secret_raw(passphrase, salt, passes, kib, lanes, 64, argon.Type.ID)[:32]
    at, entries = 40, []
    while True:
        front = data[at : at + 4]
        if len(front) < 4:
            raise Bad("the end of the file is missing")
        (length,) = struct.unpack("<I", front)
        n = length & ~LAST
        plain = unseal(key, data[at + 4 : at + 4 + n], b"export", header, struct.pack("<I", len(entries)), front)
        at += 4 + n
        if length & LAST:
            if struct.unpack("<I", plain)[0] != len(entries) or at != len(data):
                raise Bad("entries are missing, or something follows the end")
            return entries
        entries.append(entry(plain))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    with open(sys.argv[1], "rb") as f:
        content = f.read()
    try:
        print(json.dumps(read(content, getpass.getpass("Passphrase: ").encode()), indent=2, ensure_ascii=False))
    except Bad as e:
        sys.exit(f"Cannot open it: {e}.")
