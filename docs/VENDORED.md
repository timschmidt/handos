# Code taken from Orpheus

Orpheus is the owner's firmware for a music player, licensed MIT OR Apache-2.0 like HandOS. The crates below started as copies of its revision `162afc97caacc6f339e40978b9510dd5c1aa691d` (2026-11-28). They are now part of HandOS and changed here freely; nothing is synchronised. Single later fixes were brought over by hand; the table says which, and the list [below](#taken-later).

What changed everywhere: files live under `/.handos` instead of `/.orpheus`, references to Orpheus's plan are gone, tests use `hand-testkit`, leave no files behind and do not pass when a tool or an input is missing, and the fuzz inputs are a selection (a few dozen small files per target; Orpheus has the full set).

| Crate | From | Changes |
|---|---|---|
| `hand-fs` | `orpheus-fs` | A power cut during `rename` no longer loses the file: the move is noted in `/.handos/rename.jnl` and finished at the next mount. New folder clusters are linked only when they are ready, and an exFAT entry never starts in the last slot of a sector, so that a cut cannot tear it. From `post-0.1` of Orpheus (2026-12-31): the order in which the FAT, the bitmap and folders are written, FAT12 entries and foreign exFAT sets across two sectors, growing a file without walking its chain anew, and the tests `powercut_every`, `check` and `write_cost`. After its example, but our own: long files freed in steps, the count after a cut, refusing old handles, and what cards that were used further after a cut showed, see below. |
| `hand-testkit` | shared test files in `tests/` | Made a crate: damaged inputs, replay of fuzz inputs, a scratch folder that goes when the test ends, and a clear failure when a tool is missing. Tests only. |
| `hand-settings` | `orpheus-settings` | Another format on flash; a store of the old one is erased. The checksum covers key, length and value and is checked by every `get`, which falls back to the previous value. A failed write followed by another no longer loses a value, nor a read error during compaction a key. |
| `hand-otp` | `orpheus-otp` | Only codes, `otpauth://` links, Base32 and key entry. The vault, its key derivation and the clock-drift search are out: secrets get a store of their own here. |
| `hand-books` | `orpheus-books` | Larger page and read window. Books open while they are still being made ready, and that goes on after a restart. Taken over later, adapted: what `dfcfa1c2`, `0deefb30` and `5d238ea1` mend (text formats, damaged EPUB files, a card that fails for a moment or is full, places that move with a text made anew), with their tests. |
| `hand-stream` | `orpheus-audio` | The part that pictures and sound share: byte sources, ring, arena, bit reader, checksums. The ring also takes bytes from a buffer of the reader's own (`want`, `put`), so that nobody holds it while the card works. |
| `hand-audio` | `orpheus-audio`, `crates/codecs/*` | One crate, one feature per codec: WAV, MP3, FLAC, Ogg Vorbis, Ogg Opus. Without Speex, the scheduler and the memory ledger. New tests against `ffmpeg`'s output. A chunk of nearly 4 GB in a WAV or AIFF file no longer overflows on a 32-bit processor. |
| `hand-image` | `orpheus-img` | Scales to 8-bit grey instead of RGB565; dithering for e-paper is new; thumbnail files are grey, read asynchronously, and in sizes for this screen. Taken over later: `6b3502d2`, by which the work on a picture ends with its data, with its tests. |
| `hand-games` | `orpheus-games` | All five games always built in. Bricks and Salvo have new worlds for 240×320 and can be played by touch; `shelf` keeps the five games, their rules and scores. The screens are in `hand-apps`. Saved games of these two in the old format are refused. |
| `hand-update` | `orpheus-update` | Rewritten: a signed header, a writer for the free slot, a check before the slot may be chosen, and the boot loader's record of which slot to start (`boot`). `cargo xtask sign` makes the files. |
| `hand-recorder` | `orpheus-rec` | FM source and its level control removed. Writes WAV (PCM or ADPCM) and FLAC, as before. |
| `hand-speech` | `orpheus-tts`, parts of `orpheus-synth` and `orpheus-dsp` | The dictionary is one piece instead of 16 KiB pages. The tool that builds it stays in Orpheus. Taken over later: "CHAPTER I." is chapter one (`d263c037`). |
| `hand-dsp` | `orpheus-dsp`, `rate` from `orpheus-audio` | The cycle estimates for the old processor are gone. `resample` is new: any rate to one that the converter can run at. |
| `hand-tags` | `orpheus-meta` | Reads the names in Ogg Vorbis and Opus files, and their length from the last page. A chunk of nearly 4 GB no longer overflows on a 32-bit processor, and a file that ends before the place where its tags should lie is no fault any more. |
| `hand-index` | `orpheus-index`, names from `orpheus-apps` | What a file is and how names sort now live here (`names`), so nothing depends on the applications. |
| `hand-usb` | `orpheus-usb`, of the branch `post-0.1` at `d238c410`: `src/msc`, and the idea of `host.rs` | Only the drive, for one card. Without the command `CB 21`, which restarts the player into its boot ROM, and without all for its chip. The control requests are answered here, as `embassy-usb` in the cache fits another version of the driver. A command that is no good stops both ways until the computer starts anew, as the standard wants. New: who ends a session and when (`watch`, in place of `liveness.rs`), the whole session (`session`), and a computer for tests that is none (`fake`). |
| `hand-library` | `orpheus-library` | No longer depends on the applications. Takes the names in Ogg files. |
| `hand-player` | `orpheus-player` | Uses `hand-index`'s checksum. A queue that is edited may have 4096 songs instead of 256, its file is read and written in pieces, and the order of a shuffle can be left to chance (`stir`). |

## Taken later

Fixes and tests of Orpheus after that revision, from its branch `post-0.1`. None was copied over ours: each was put into the code as it stood here, after its test had failed on it.

| Crate | From | What |
|---|---|---|
| `hand-player` | `63084b54`, `de4391c1` | A song of the queue knows its name, so that a new file in the place of a deleted one is not played for it; here the name needs no memory of its own, and the queue's file is named `YQU2`. Songs that open and then fail count as failures in a row. |
| `hand-music` | the idea of `aecfe52f` | The queue is written under another name first. What is done about a cut between the queue and the place in it is our own. |
| `hand-index`, `hand-library` | `b705acc9`, `7110f809` | A damaged or unreadable old library, one file that cannot be read, and wrong data in the files of the sort no longer end every scan. A song that was recorded and deleted four times is found again. Not taken: the limit for folders in a circle, as they are walked once here. |
| `hand-audio` | `8d2649e0`, `ec2ebbc5`, `73f8f1fe`, `d9279c29` | MP3: tags that count no frames, tags of files with checksums, APE tags inside, joined files, and the bits of joint stereo in other modes. The unused part of mbop3's frame search is gone. |
| | `6d2aa55c`, a part of `7c7cbdbb` | Ogg Vorbis: a missing page is a gap, not noise. |
| | `48ff4d1e`, the tests of `2ee1198b` | FLAC: seek tables that are wrong, jumps into damaged frames. Large frames are read whole here, as the ring has room; Orpheus reads them in pieces. |
| | `deb40b73` | FLAC decodes in 33 to 57 % of the time: an unrolled predictor, Rice codes in runs (`hand-stream`). |
| | `a558d94f` | WAV: a jump behind the end of a file that does not say its length. |
| `hand-tags` | `3f83b250`, `b3025828`, `73f8f1fe`, a part of `0e99b8bb` | UTF-8 in WAV and AIFF, the order of `TDOR` and `TDRC`, the lower of two tags, lengths of MP3 files, long lines of lyrics. |
| `hand-music` | the crate `orpheus-playlist`, its `edit` and `tree` | Putting a song into an M3U file: the way to a song's folder, and the lines. Written anew for a card that is read without waiting. Not taken: taking songs out. |
| | `lyrics` of `orpheus-library` and `orpheus-apps` | The words of a song: where they are, lines of any encoding, pages without a list of the lines. Here a page begins with the line that is sung, 28 KB of a text are read, and the words of one line in `SYLT` are put together. |
| `hand-dsp` | `stretch` of `orpheus-dsp`, post-0.1 (`5efb1473` to `9ad528b3`) | Playback speed with the pitch kept, and its tests. Without what goes with Orpheus's sound loop (`Tempo`, costs, `room`); `hand-music` has its own (`tempo.rs`). |
| | `f695d56e`, `982ef726` | The decimator with half the products and only their upper words. Not taken: the faster Vorbis (`f3e89300`), as the firmware has none. |
| `hand-recorder` | `d62059fc` | One pause of the card is one gap. |

## Work of others inside these crates

| Where | What | Licence |
|---|---|---|
| `hand-audio`, `src/opus` | port of libopus | BSD-3-Clause, `crates/hand-audio/licenses/opus-BSD-3-Clause.txt` |
| `hand-audio`, `src/mp3` | based on mbop3, itself a port of minimp3 | MIT OR Apache-2.0, `crates/hand-audio/licenses/mp3-mbop3-*.txt`; minimp3 is CC0 |
| `hand-audio`, `src/vorbis` | one table from lewton | MIT OR Apache-2.0 |
| `hand-speech`, `src/lexicon.bin`, `data/eval.tsv` | made from the CMU Pronouncing Dictionary | BSD-2-Clause, `crates/hand-speech/data/LICENSE-CMUDICT` |
| `site/install/loader.bin` | the second stage boot loader of ESP-IDF v5.5.1-838-gd66ebb86d2e, as espflash 4.3.0 brings it | Apache-2.0, `site/install/loader-LICENSE.txt` |
| `hand-web`, `card/` | a map from OpenStreetMap, two recordings, two books, three pictures for the page Try | each its own, all may be passed on: `crates/hand-web/card/CREDITS.txt` |

That file is what `espflash save-image --merge --chip esp32s3 -s 16mb -m dio -f 80mhz` writes at address 0, without the empty rest: 21,056 bytes, SHA-256 `684266af0f8991b925206f7a284105de8d041871295667cfb7bc0e2256f02623`. The page Install writes no other one, as `crates/hand-install/src/map.rs` names it. It was built without going back to the older firmware by itself; `hand-trial` does that. The protocol of the chip's loader in that crate is our own, after Espressif's documents and its library `esp-serial-flasher` (Apache-2.0); none of its code was taken, nor any of esptool, which is GPL.

The page Try also follows Orpheus: `site/try/try.js`, `xtask/src/web.rs` and `crates/hand-web/tests/page.mjs` say where. The recordings, books and pictures are from its demo card.

`cargo xtask coverage` (`xtask/src/coverage.rs`) has its approach from `xtask cover` of Orpheus, but no code: Orpheus also counts branches, with a nightly compiler, and keeps a list of accepted gaps.

The licence texts must also reach the user of a finished firmware. `cargo xtask licences` collects them into the crate `hand-about` for the About screen, from the packages that the firmware is really built from; work inside our own crates, as in the table above, is listed by hand in `xtask/src/licences.rs`. Run it when the firmware's dependencies change.

## Defects to fix in Orpheus

Found here and present in the copied revision. All are fixed in the HandOS crates, except where it says otherwise.

**`orpheus-settings`**

- After a failed write, the next one can lose its value although `set` returned `Ok`: the place is not checked to be still erased.
- A read error while the index is rebuilt after compaction loses keys.
- `get` does not check the record's checksum, so a damaged value is returned as good. The checksum also leaves out the key and the length.
- One damaged state byte in the header of the active sector makes the next start format the whole store.

**`orpheus-fs`**

- `rename` removes the old name before it writes the new one. A power cut in between leaves the file under no name.
- `grow_dir` can link a folder to a cluster that is not yet marked as used or not yet cleared. After a cut the folder shows old data or shares the cluster with a later file.
- On exFAT, an entry whose first two slots lie in two sectors can be torn by a cut.
- On exFAT, freeing the clusters of a file follows its links past its length. After a cut while a file grew, such a link can lead into a cluster that another file has got since: removing the first one frees it, and the next file is written over the other one.
- On exFAT, the end of a folder is looked for by its links and not by its length. After a cut while it grew, what is put there next lies behind an empty cluster and is not found again.
- On FAT16 and FAT32, a file that grew or became shorter during a cut can lead into free clusters. It can be read, but neither added to nor removed.
- A file with a long name that is made or removed during a cut can be there under its short name, as `AUFNAH~1.DAT`.
- These four were found by `cargo xtask cuts` in the revision that HandOS copied. Most of them go back to the order of the writes, which HandOS has from `post-0.1` since. That the size counts on exFAT, for what is freed and for the end of a folder, is our own; whether `post-0.1` needs it was not tried.

**`orpheus-audio`, `orpheus-meta`**

- The size of a chunk in a WAV or AIFF file is added to its place in 32 bits: a size near 2^32 stops the firmware, or, without overflow checks, leads back into the file.
- `orpheus-meta` reads beyond its window (and stops) when a file is shorter than its length says, near the end.
- Only on the branch `post-0.1`: a FLAC file with two seek tables that have more than 32 kept points together writes behind the list of points and stops the firmware.

**`orpheus-otp`**

- The vault erases its only sector before it writes the new contents. A cut in between loses all secrets. (HandOS did not take the vault.)

**`orpheus-games`**

- Salvo's view leaves the blast at once, before it can be seen.

**Tests**

- Those of the codecs, tags, pictures and file system pass without a word when `ffmpeg`, `fsck` or an input file is missing.
- Images of cards stay in `target/tmp` after each run, several GB in all; `RamDisk::save` writes the empty parts too.

**Structure, not faults**

- There are two implementations of inflate and several of CRC-32. (Here too, except that `hand-player` uses the one of `hand-index`.)
- `orpheus-index` and `orpheus-library` depend on `orpheus-apps`, the wrong way round.

## Not taken

Chip support, boot loader, pager, scheduler, Bluetooth, FM radio, tape, the 128×128 interface and its applications, the audio synthesiser and MIDI, Speex, the old update format, the full fuzz inputs, and the conformance suite of the codecs with its large files.
