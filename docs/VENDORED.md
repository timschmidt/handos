# Code taken from Orpheus

Orpheus is the owner's firmware for a music player, licensed MIT OR Apache-2.0 like HandOS. The crates below started as copies of its revision `162afc97caacc6f339e40978b9510dd5c1aa691d` (2026-11-28). They are now part of HandOS and changed here freely; nothing is synchronised. A crate named `orpheus-…` is unchanged in behaviour; one named `hand-…` is not.

What changed everywhere: files live under `/.handos` instead of `/.orpheus` (not in `orpheus-fs`, whose tests use the old path), references to Orpheus's plan are gone, tests use `hand-testkit`, and the fuzz inputs are a selection (a few dozen small files per target; Orpheus has the full set).

| Crate | From | Changes |
|---|---|---|
| `orpheus-fs` | `orpheus-fs` | None but comments and lint fixes. |
| `hand-testkit` | shared test files in `tests/` | Made a crate: damaged inputs, and replay of fuzz inputs. Tests only. |
| `hand-settings` | `orpheus-settings` | Reading of older stores removed. Two faults fixed: a failed write followed by another lost a value, and a read error during compaction lost keys. |
| `hand-otp` | `orpheus-otp` | Only codes, `otpauth://` links, Base32 and key entry. The vault, its key derivation and the clock-drift search are out: secrets get a store of their own here. |
| `hand-books` | `orpheus-books` | Larger page and read window. |
| `hand-stream` | `orpheus-audio` | The part that pictures and sound share: byte sources, ring, arena, bit reader, checksums. |
| `hand-audio` | `orpheus-audio`, `crates/codecs/*` | One crate, one feature per codec: WAV, MP3, FLAC, Ogg Vorbis, Ogg Opus. Without Speex, the scheduler and the memory ledger. New tests against `ffmpeg`'s output. |
| `hand-image` | `orpheus-img` | Scales to 8-bit grey instead of RGB565; dithering for e-paper is new; thumbnail files are grey, read asynchronously, and in sizes for this screen. |
| `hand-games` | `orpheus-games` | All five games always built in. Salvo and Bricks still have worlds made for 128×128. |
| `hand-update` | `orpheus-update` | Rewritten: a signed header, a writer for the free slot, a check before the slot may be chosen. |
| `hand-recorder` | `orpheus-rec` | FM source and its level control removed. Writes WAV (PCM or ADPCM) and FLAC, as before. |
| `hand-speech` | `orpheus-tts`, parts of `orpheus-synth` and `orpheus-dsp` | The dictionary is one piece instead of 16 KiB pages. The tool that builds it stays in Orpheus. |
| `hand-dsp` | `orpheus-dsp`, `rate` from `orpheus-audio` | The cycle estimates for the old processor are gone. |
| `hand-tags` | `orpheus-meta` | None but the dependencies. |
| `hand-index` | `orpheus-index`, names from `orpheus-apps` | What a file is and how names sort now live here (`names`), so nothing depends on the applications. |
| `hand-library` | `orpheus-library` | No longer depends on the applications. |
| `hand-player` | `orpheus-player` | Uses `hand-index`'s checksum. |

## Work of others inside these crates

| Where | What | Licence |
|---|---|---|
| `hand-audio`, `src/opus` | port of libopus | BSD-3-Clause, `crates/hand-audio/licenses/opus-BSD-3-Clause.txt` |
| `hand-audio`, `src/mp3` | based on mbop3, itself a port of minimp3 | MIT OR Apache-2.0, `crates/hand-audio/licenses/mp3-mbop3-*.txt`; minimp3 is CC0 |
| `hand-audio`, `src/vorbis` | one table from lewton | MIT OR Apache-2.0 |
| `hand-speech`, `src/lexicon.bin`, `data/eval.tsv` | made from the CMU Pronouncing Dictionary | BSD-2-Clause, `crates/hand-speech/data/LICENSE-CMUDICT` |

The licence texts must also reach the user of a finished firmware (an "About" page or a file beside the image).

## Not taken

Chip support, boot loader, pager, scheduler, Bluetooth, FM radio, tape, the 128×128 interface and its applications, the audio synthesiser and MIDI, Speex, the old update format, the full fuzz inputs, and the conformance suite of the codecs with its large files.
