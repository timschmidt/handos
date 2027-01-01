#!/usr/bin/env python3
"""Does rune_image.py write the pieces as crates/hand-rune-abi, src/image.rs, reads them?"""
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rune_image


class Pieces(unittest.TestCase):
    def test_each_is_where_the_list_says(self):
        pieces = {"read": b"abc", "a-name-of-16-byt": b"defgh", "lexicon": bytes(range(250))}
        old = bytes(range(64))
        image = rune_image.with_pieces(old, pieces)
        self.assertEqual(image[:44] + image[52:64], old[:44] + old[52:])
        self.assertEqual(len(image) % 4, 0)
        at, count = struct.unpack_from("<2I", image, 44)
        self.assertEqual((at, count), (64, 3))
        for i, (name, data) in enumerate(pieces.items()):
            line = image[at + 28 * i : at + 28 * i + 28]
            from_, length, sum_ = struct.unpack_from("<3I", line, 16)
            self.assertEqual(line[:16], name.encode().ljust(16, b"\0"))
            self.assertEqual((image[from_ : from_ + length], sum_), (data, zlib.crc32(data)))
            self.assertEqual(from_ % 4, 0)

    def test_the_languages_are_among_them(self):
        with tempfile.TemporaryDirectory() as d:
            for code in ("fr", "de"):
                (Path(d) / f"{code}.words").write_bytes(code.encode())
            self.assertEqual(rune_image.words(d), {"words-de": b"de", "words-fr": b"fr"})

    def test_the_files_are_there(self):
        for file in rune_image.PIECES.values():
            self.assertTrue((rune_image.ROOT / file).is_file(), file)


if __name__ == "__main__":
    unittest.main()
