//! Tags with wrong lengths, missing ends and unusual parts: what is whole
//! before and behind the damage is still read.

use std::vec;

use super::*;

/// What the file says in every way of reading it.
fn both(f: &[u8], format: Format) -> Tags {
    let t = read(f, format);
    assert_eq!(read_ring(f, format, 6000, 37), t);
    t
}

fn mpeg(f: Vec<u8>) -> Tags {
    both(&f, Format::Mpeg)
}

fn chunk(be: bool, id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let n = body.len() as u32;
    let mut v = id.to_vec();
    v.extend(if be { n.to_be_bytes() } else { n.to_le_bytes() });
    v.extend(body);
    v.extend(&[0][..body.len() & 1]);
    v
}

fn aiff(chunks: &[Vec<u8>]) -> Vec<u8> {
    [&b"FORM\0\0\0\0AIFF"[..], &chunks.concat()].concat()
}

fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
    [&b"RIFF\0\0\0\0WAVE"[..], &chunks.concat()].concat()
}

#[test]
fn aiff_chunks() {
    let id3 = tag(3, 0, &[frame(3, b"TIT2", 0, b"\0Tagged"), frame(3, b"TALB", 0, b"\0Album")], 3);
    // An odd length is padded; the ID3 tag goes over the text chunks.
    let f = aiff(&[
        chunk(true, b"COMM", &[0; 18]),
        chunk(true, b"NAME", b"Nam"),
        chunk(true, b"AUTH", b"Author"),
        chunk(true, b"ID3 ", &id3),
        chunk(true, b"AUTH", b"Second"),
    ]);
    let t = both(&f, Format::Aiff);
    assert_eq!((t.title.as_str(), t.artist.as_str(), t.album.as_str()), ("Tagged", "Author", "Album"));
    // An ID3 tag that says it is longer than its chunk: what follows counts.
    let mut long = id3.clone();
    long[8] = 1;
    let f = aiff(&[chunk(true, b"ID3 ", &long), chunk(true, b"AUTH", b"Behind"), vec![0; 200]]);
    let t = both(&f, Format::Aiff);
    assert_eq!((t.title.as_str(), t.artist.as_str()), ("Tagged", "Behind"));
    // Not an AIFF file; a name longer than the file.
    assert_eq!(both(&[b"FORX".as_slice(), &f[4..]].concat(), Format::Aiff), Tags::default());
    let mut f = aiff(&[chunk(true, b"AUTH", b"Author"), chunk(true, b"NAME", b"Name")]);
    let n = f.len();
    f[n - 5] = 200;
    let t = both(&f, Format::Aiff);
    assert_eq!((t.title.as_str(), t.artist.as_str()), ("", "Author"));
}

#[test]
fn riff_chunks() {
    let item = |id: &[u8; 4], v: &[u8]| chunk(false, id, v);
    let info = [
        b"INFO".to_vec(),
        item(b"IPRD", b"Album"),
        item(b"IGNR", b"Jazz"),
        item(b"ICRD", b"1999-01-01"),
        item(b"IXXX", b"what"),
        item(b"INAM", b"Name"),
    ]
    .concat();
    let id3 = tag(3, 0, &[frame(3, b"TPE1", 0, b"\0Artist")], 0);
    let f =
        riff(&[chunk(false, b"LIST", b"adtl1234567890"), chunk(false, b"LIST", &info), chunk(false, b"id3 ", &id3)]);
    let t = both(&f, Format::Wav);
    assert_eq!((t.title.as_str(), t.album.as_str(), t.artist.as_str()), ("Name", "Album", "Artist"));
    assert_eq!((t.genre.as_str(), t.year), ("Jazz", 1999));
    // An item longer than its list: cut at the list's end, the file goes on.
    let mut bad = [b"INFO".to_vec(), item(b"INAM", b"Name")].concat();
    bad[8] = 0xF0;
    let f = riff(&[chunk(false, b"LIST", &bad), chunk(false, b"id3 ", &id3), vec![0; 600]]);
    let t = both(&f, Format::Wav);
    assert_eq!((t.title.as_str(), t.artist.as_str()), ("Name", "Artist"));
    // One longer than the file.
    bad[10] = 0xF0;
    let f = riff(&[chunk(false, b"LIST", &bad), chunk(false, b"id3 ", &id3)]);
    assert_eq!(both(&f, Format::Wav).title.as_str(), "Name");
    assert_eq!(both(b"RIFF\0\0\0\0AVI LIST\0\0\0\0INFO", Format::Wav), Tags::default());
}

#[test]
fn id3_headers() {
    let title = || frame(3, b"TIT2", 0, b"\0Title");
    let with = |ver: u8, flags: u8, front: &[u8], f: Vec<u8>| tag(ver, flags, &[front.to_vec(), f], 20);
    let of = |f: Vec<u8>| mpeg(f).title;
    // Extended headers: 2.3 counts without its length field, 2.4 with it.
    assert_eq!(of(with(3, 0x40, &[0, 0, 0, 6, 0, 0, 0, 0, 0, 0], title())).as_str(), "Title");
    assert_eq!(of(with(4, 0x40, &[0, 0, 0, 6, 1, 0], frame(4, b"TIT2", 0, b"\0Title"))).as_str(), "Title");
    assert_eq!(of(with(3, 0xC0, &[0, 0, 0, 6, 0, 0, 0, 0, 0, 0], title())).as_str(), "Title");
    // Longer than the tag, or no such number: no frames, the next tag counts.
    for (ver, ext) in [(3, [0xFF; 4]), (3, [0, 0, 1, 0]), (4, [0xFF; 4]), (4, [0, 0, 1, 0])] {
        let mut f = with(ver, 0x40, &ext, title());
        assert!(of(f.clone()).is_empty());
        f.extend(tag(3, 0, &[frame(3, b"TIT2", 0, b"\0Next")], 0));
        assert_eq!(of(f).as_str(), "Next");
    }
    // 2.2 "compression" has no meaning: the tag is skipped.
    let mut f = tag(2, 0x40, &[b"TT2\0\0\x03\0ab".to_vec()], 0);
    f.extend(tag(3, 0, &[title()], 0));
    assert_eq!(of(f).as_str(), "Title");
    // A 2.4 tag with a footer: the tag behind it is found.
    let mut f = tag(4, 0x10, &[frame(4, b"TPE1", 0, b"\0Artist")], 0);
    f.extend(b"3DI\x04\0\x10\0\0\0\x15");
    f.extend(tag(3, 0, &[title()], 0));
    let t = mpeg(f);
    assert_eq!((t.title.as_str(), t.artist.as_str()), ("Title", "Artist"));
    // Not a tag: a version that does not exist, a size that is none.
    for (at, v) in [(3, 9), (4, 0xFF), (6, 0x80)] {
        let mut f = tag(3, 0, &[title()], 0);
        f[at] = v;
        assert!(of(f).is_empty(), "{at}");
    }
}

/// A frame that cannot be used takes nothing with it.
#[test]
fn id3_frames() {
    let probe = |ver: u8, tflags: u8, id: &[u8; 4], flags: u16, body: &[u8]| {
        let t = mpeg(tag(ver, tflags, &[frame(ver, id, flags, body), frame(ver, b"TALB", 0, b"\0Album")], 9));
        assert_eq!(t.album.as_str(), "Album", "{id:?} {flags:x} {body:?}");
        t
    };
    // Compressed, encrypted; grouped (one byte ahead of the text).
    for (ver, z, e, g) in [(3, 0x80, 0x40, 0x20), (4, 0x08, 0x04, 0x40)] {
        assert!(probe(ver, 0, b"TIT2", z, b"\0No").title.is_empty());
        assert!(probe(ver, 0, b"TIT2", e, b"\0No").title.is_empty());
        assert_eq!(probe(ver, 0, b"TIT2", g, b"\x07\0Yes").title.as_str(), "Yes");
        assert!(probe(ver, 0, b"TIT2", g, b"").title.is_empty());
    }
    // A data length without room for it, or of more than the frame has.
    assert!(probe(4, 0, b"TIT2", 1, b"\0\0").title.is_empty());
    let l = probe(4, 0, b"USLT", 3, b"\x7F\x7F\x7F\x7F\0eng\0Words").lyrics.unwrap();
    assert_eq!((l.at.skip, l.at.len, l.at.unsync), (9, 5, true));
    // All frames of a 2.4 tag without synchronisation.
    let t = probe(4, 0x80, b"TIT2", 0, b"\0a\xFF\0\xE0");
    assert_eq!(t.title.as_str(), "a\u{FF}\u{E0}");
    // A 2.4 size as 2.3 writes it.
    let mut f = frame(4, b"TIT2", 0, &[b"\0".as_slice(), &[b'x'; 199]].concat());
    f[4..8].copy_from_slice(&200u32.to_be_bytes());
    let t = mpeg(tag(4, 0, &[f, frame(4, b"TALB", 0, b"\0Album")], 0));
    assert_eq!((t.title.as_str().len(), t.album.as_str()), (127, "Album"));
    // Empty, an unknown encoding, and content that ends too early.
    for id in [b"TIT2", b"COMM", b"APIC", b"USLT", b"TXXX", b"SYLT"] {
        for body in [&b""[..], b"\x04abc\0def"] {
            let t = probe(3, 0, id, 0, body);
            assert_eq!(t, Tags { album: t.album, ..Tags::default() });
        }
    }
    let nothing = |id: &[u8; 4], bodies: &[&[u8]]| {
        for b in bodies {
            let t = probe(3, 0, id, 0, b);
            assert_eq!(t, Tags { album: t.album, ..Tags::default() }, "{b:?}");
        }
    };
    nothing(b"TXXX", &[b"\0no end"]);
    nothing(b"COMM", &[b"\0en", b"\0engno end", b"\0engother\0 0 1 2"]);
    nothing(b"USLT", &[b"\0en", b"\0engno end"]);
    nothing(b"APIC", &[b"\0image/png", b"\0image/png\0", b"\0image/png\0\x03no end"]);
    // The front cover goes over other pictures, the first over the rest.
    let pic = |kind: u8| frame(3, b"APIC", 0, &[b"\0image/png\0", &[kind, 0][..], b"\x89PNG"].concat());
    let kind = |k: &[u8]| {
        let f: Vec<_> = k.iter().map(|&k| pic(k)).collect();
        let f = tag(3, 0, &f, 0);
        let p = mpeg(f.clone()).picture.unwrap();
        (p.kind, p.at.offset as usize == f.windows(4).rposition(|w| w == b"\x89PNG").unwrap())
    };
    assert_eq!(
        [kind(&[4, 3]), kind(&[3, 4]), kind(&[3, 3]), kind(&[4, 5])],
        [(3, true), (3, false), (3, false), (4, false)]
    );
    // Lyrics with times are read from the whole frame, the first of them.
    let s = |c: &str| frame(3, b"SYLT", 0, &[b"\x03eng\x02\x01\0", c.as_bytes(), b"\0\0\0\0\x07"].concat());
    let f = tag(3, 0, &[s("one"), s("two")], 0);
    let l = mpeg(f.clone()).synced_lyrics.unwrap();
    assert_eq!(l.kind, LyricsKind::Synced);
    let body = at(&f, &l.at);
    let mut r = sylt::SyltReader::new(l.at.len, CodePage::Latin1);
    let sylt::SyltStep::Entry(e) = r.next(&mut SliceSource::new(&body)) else { panic!() };
    assert_eq!((e.time, e.text.as_str()), (7, "one"));
}

/// More frames than one call looks at: it lets others run in between.
#[test]
fn many_tags_in_a_row() {
    let mut f = Vec::new();
    for _ in 0..300 {
        f.extend(tag(3, 0, &[frame(3, b"TPE1", 0, b"\0Artist")], 0));
    }
    f.extend(tag(3, 0, &[frame(3, b"TIT2", 0, b"\0Last")], 0));
    let mut r = TagReader::new(Format::Mpeg, Opts::default());
    let mut t = Tags::default();
    assert_eq!(r.step(&mut SliceSource::new(&f), &mut t), Ok(MetaStep::Continue));
    assert_eq!(mpeg(f).title.as_str(), "Last");
}

/// Whole-tag unsynchronisation over a picture larger than the buffer, and
/// one the file ends in.
#[test]
fn unsync_tag_beyond_the_buffer() {
    let pic = [b"\0image/png\0\x03\0".as_slice(), &[0xAA; 9000]].concat();
    let frames = [frame(3, b"APIC", 0, &pic), frame(3, b"TIT2", 0, b"\0Title")];
    let f = tag(3, 0x80, &frames, 0);
    assert_eq!(both(&f, Format::Mpeg).title.as_str(), "Title");
    let t = both(&f[..5000], Format::Mpeg);
    assert!(t.title.is_empty() && t.picture.is_some());
}

fn ape_raw(body: &[u8], size: u32, count: u32) -> Vec<u8> {
    let mut f = vec![0x55; 200];
    f.extend(body);
    f.extend(b"APETAGEX\xD0\x07\0\0");
    f.extend(size.to_le_bytes());
    f.extend(count.to_le_bytes());
    f.extend([0; 12]);
    f
}

fn ape_item(key: &[u8], value: &[u8], says: u32, flags: u32) -> Vec<u8> {
    [&says.to_le_bytes()[..], &flags.to_le_bytes(), key, b"\0", value].concat()
}

#[test]
fn ape_items_that_do_not_fit() {
    let title = ape_item(b"Title", b"Title", 5, 0);
    let bodies = [
        // The value past the tag's end; no end of the key; a short rest.
        ape_item(b"Album", b"Album", 600, 0),
        ape_item(b"Album", b"Album", u32::MAX, 0),
        [&[0u8; 8][..], &[b'k'; 40]].concat(),
        vec![1, 2, 3],
    ];
    for b in &bodies {
        let body = [title.clone(), b.clone()].concat();
        let mut f = ape_raw(&body, body.len() as u32 + 32, 9);
        f.extend(id3v1("V1", 3, 255));
        let t = both(&f, Format::Mpeg);
        assert_eq!((t.title.as_str(), t.album.as_str(), t.artist.as_str()), ("Title", "", "V1art"));
        assert!(t.genre.is_empty());
    }
    // A size below the footer's own, or beyond the file: no items.
    for size in [0, 31, 5000, u32::MAX] {
        assert_eq!(both(&ape_raw(&title, size, 1), Format::Mpeg), Tags::default(), "{size}");
    }
    // The count ends the list; pictures without a name have no data.
    let body = [title.clone(), ape_item(b"Album", b"Album", 5, 0)].concat();
    let t = both(&ape_raw(&body, body.len() as u32 + 32, 1), Format::Mpeg);
    assert_eq!((t.title.as_str(), t.album.as_str()), ("Title", ""));
    let body = [
        ape_item(b"Cover Art (Front)", b"nameless", 8, 2),
        ape_item(b"Cover Art (Back)", b"b.jpg\0back", 10, 2),
        ape_item(b"Cover Art (Front)", b"noext\0one", 9, 2),
        ape_item(b"Cover Art (Front)", b"b.png\0two", 9, 2),
        ape_item(b"Lyrics", b"first", 5, 0),
        ape_item(b"Lyrics", b"second", 6, 0),
    ]
    .concat();
    let f = ape_raw(&body, body.len() as u32 + 32, 6);
    let t = both(&f, Format::Mpeg);
    let p = t.picture.unwrap();
    assert_eq!((p.mime, at(&f, &p.at)), (Mime::Other, b"one".to_vec()));
    assert_eq!(at(&f, &t.lyrics.unwrap().at), b"first");
    // Shorter than a footer, than an ID3v1 tag, than both.
    for n in [0, 31, 127, 130] {
        assert_eq!(both(&vec![b'T'; n], Format::Mpeg), Tags::default());
    }
}

#[test]
fn id3v1_fills_what_is_empty() {
    let frames = [frame(3, b"TRCK", 0, b"\x009"), frame(3, b"TYER", 0, b"\x001980"), frame(3, b"TCON", 0, b"\0Mine")];
    let f = [tag(3, 0, &frames, 0), id3v1("V1", 3, 8)].concat();
    let t = both(&f, Format::Mpeg);
    assert_eq!((t.track, t.year, t.genre.as_str(), t.title.as_str()), (9, 1980, "Mine", "V1"));
    // ID3v1.0: the comment reaches over the track number.
    let mut f = id3v1("V1", 3, 8);
    f[125] = b'x';
    assert_eq!(both(&f, Format::Mpeg).track, 0);
}

fn flac(blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut f = b"fLaC".to_vec();
    for (i, (k, b)) in blocks.iter().enumerate() {
        f.push(k | if i + 1 == blocks.len() { 0x80 } else { 0 });
        f.extend(&(b.len() as u32).to_be_bytes()[1..]);
        f.extend(b);
    }
    f.extend([0xFF, 0xF8, 0, 0]);
    f
}

fn comments(vendor: u32, count: u32, items: &[(u32, &[u8])]) -> Vec<u8> {
    let mut v = [&vendor.to_le_bytes()[..], b"vend", &count.to_le_bytes()].concat();
    for (n, b) in items {
        v.extend(n.to_le_bytes());
        v.extend(*b);
    }
    v
}

fn picture(kind: u32, mime: u32, desc: u32, data: u32) -> Vec<u8> {
    let mut v = [&kind.to_be_bytes()[..], &mime.to_be_bytes(), b"image/png", &desc.to_be_bytes(), b"desc"].concat();
    v.extend([0; 16]);
    v.extend(data.to_be_bytes());
    v.extend(b"\x89PNG");
    v
}

#[test]
fn flac_blocks_that_do_not_fit() {
    let good = comments(4, 1, &[(7, b"TITLE=t")]);
    let title = |f: &[(u8, Vec<u8>)]| both(&flac(f), Format::Flac).title;
    // The vendor's text or an item past the block's end: the next counts.
    for bad in [
        comments(5000, 1, &[(7, b"TITLE=x")]),
        comments(u32::MAX, 1, &[(7, b"TITLE=x")]),
        comments(4, 9, &[(8, b"TITLE=x")]),
        comments(4, 9, &[(u32::MAX, b"TITLE=x")]),
        comments(4, 0, &[(7, b"TITLE=x")]),
    ] {
        assert_eq!(title(&[(4, bad), (4, good.clone())]).as_str(), "t");
    }
    // More items than there are; one without "=".
    let t = both(&flac(&[(4, comments(4, 99, &[(4, b"what"), (7, b"TITLE=t")]))]), Format::Flac);
    assert_eq!(t.title.as_str(), "t");
    let words: [(u32, &[u8]); 2] = [(19, b"UNSYNCEDLYRICS=wort"), (10, b"LYRICS=two")];
    let f = flac(&[(4, comments(4, 2, &words))]);
    assert_eq!(at(&f, &both(&f, Format::Flac).lyrics.unwrap().at), b"wort");
    // Type 127 ends the metadata; so does a wrong start of the file.
    assert!(title(&[(127, vec![]), (4, good.clone())]).is_empty());
    assert_eq!(both(b"fLaX\x84\0\0\0", Format::Flac), Tags::default());
    // A block that reaches past the end of the file.
    let mut f = flac(&[(1, vec![0; 4]), (4, good.clone())]);
    f[5] = 0xFF;
    assert!(both(&f, Format::Flac).title.is_empty());
    // Pictures: lengths that cannot be are passed over, the front cover wins.
    let kind = |p: &[Vec<u8>]| {
        let mut b: Vec<_> = p.iter().map(|p| (6, p.clone())).collect();
        b.push((4, good.clone()));
        let t = both(&flac(&b), Format::Flac);
        assert_eq!(t.title.as_str(), "t");
        t.picture.map(|p| p.kind)
    };
    for bad in [picture(3, 257, 4, 4), picture(3, 9, 5000, 4), picture(3, 9, 4, 5), picture(3, 9, 4, u32::MAX)] {
        assert_eq!(kind(core::slice::from_ref(&bad)), None);
        assert_eq!(kind(&[bad, picture(4, 9, 4, 4)]), Some(4));
    }
    assert_eq!(kind(&[picture(4, 9, 4, 4), picture(3, 9, 4, 4), picture(5, 9, 4, 4)]), Some(3));
}

#[test]
fn keys() {
    let t = |pairs: &[(&str, &str)]| {
        let mut t = Tags::default();
        for (k, v) in pairs {
            apply_key(&mut t, k.as_bytes(), v, false);
        }
        t
    };
    let a = t(&[
        ("a key of more than twenty-four letters", "x"),
        ("Album Artist", "Various"),
        ("genre", "(17)"),
        ("Year", "12345"),
        ("DISC", "2"),
        ("TOTALDISCS", "3"),
        ("TRACK", "4/9"),
        ("TOTALTRACKS", ""),
        ("REPLAYGAIN_ALBUM_PEAK", "-1"),
        ("R128_ALBUM_GAIN", "256"),
        ("HANDOS_PARTIAL", " 1 "),
        ("iTunSMPB", " 0 840 xyz"),
    ]);
    assert_eq!((a.album_artist.as_str(), a.genre.as_str(), a.year), ("Various", "Rock", 9999));
    assert_eq!((a.disc, a.discs, a.track, a.tracks), (2, 3, 4, 9));
    assert_eq!((a.gains.album_peak, a.gains.r128_album), (None, Some(100)));
    assert!(a.partial && a.gapless.is_none());
    // Nonsense does not go over a value there is.
    let a = t(&[("DATE", "1999"), ("DATE", "soon"), ("REPLAYGAIN_TRACK_GAIN", "1"), ("REPLAYGAIN_TRACK_GAIN", "-")]);
    assert_eq!((a.year, a.gains.track_gain), (1999, Some(100)));
    for m in ["image/jpg", "jpeg", "JPG", "IMAGE/JPEG"] {
        assert_eq!(Mime::from_bytes(m.as_bytes()), Mime::Jpeg);
    }
}

/// A source that only runs forward: `len` as a pipe or a file knows it.
struct Forward<'a>(SliceSource<'a>, bool);

impl ByteSource for Forward<'_> {
    fn peek(&self, n: usize) -> Option<(&[u8], &[u8])> {
        self.0.peek(n)
    }
    fn available(&self) -> usize {
        self.0.available()
    }
    fn consume(&mut self, n: usize) {
        self.0.consume(n);
    }
    fn position(&self) -> u64 {
        self.0.position()
    }
    fn len(&self) -> Option<u64> {
        self.0.len().filter(|_| self.1)
    }
    fn at_end(&self) -> bool {
        self.0.at_end()
    }
}

impl SeekSource for Forward<'_> {
    fn seek(&mut self, _pos: u64) -> Result<(), hand_audio::SourceError> {
        Err(hand_audio::SourceError::NotSeekable)
    }
}

/// Without seeking: what stands in front is read, the rest is given up.
#[test]
fn sources_that_cannot_seek() {
    let pic = [b"\0image/png\0\x03\0".as_slice(), &[0xAA; 9000]].concat();
    let lead = tag(3, 0, &[frame(3, b"TPE1", 0, b"\0Artist"), frame(3, b"APIC", 0, &pic)], 0);
    let body = ape_item(b"Title", b"Title", 5, 0);
    let end = [ape_raw(&body, body.len() as u32 + 32, 1), id3v1("V1", 1, 1)].concat();
    let good = comments(4, 2, &[(7, b"TITLE=t"), (3000, &[b'x'; 3000])]);
    let info = [b"INFO".to_vec(), chunk(false, b"INAM", b"Name"), chunk(false, b"IART", &[b'x'; 3000])].concat();
    let files = [
        (Format::Mpeg, [lead.clone(), end.clone()].concat()),
        (Format::Mpeg, end),
        (Format::Flac, flac(&[(4, good), (6, picture(3, 9, 4, 4))])),
        (Format::Wav, riff(&[chunk(false, b"LIST", &info), chunk(false, b"id3 ", &lead)])),
        (Format::Aiff, aiff(&[chunk(true, b"NAME", b"Name"), chunk(true, b"SSND", &[0; 5000])])),
    ];
    for (format, f) in &files {
        for (cap, len) in [(700, true), (700, false), (1 << 16, true), (1 << 16, false)] {
            let mut src = Forward(SliceSource::ring(f, cap), len);
            let mut r = TagReader::new(*format, Opts::default());
            let mut t = Tags::default();
            let mut left = 1000;
            loop {
                match r.step(&mut src, &mut t).unwrap() {
                    MetaStep::Done => break,
                    MetaStep::Continue => {}
                    MetaStep::NeedData(n) => {
                        assert!(n > src.available() && !src.at_end(), "{format:?} {cap} {len}: {n}");
                        src.0.refill();
                    }
                }
                left -= 1;
                assert!(left > 0, "{format:?} {cap} {len}: no end");
            }
            let first = match format {
                Format::Mpeg if f.starts_with(b"ID3") => t.artist.as_str() == "Artist",
                Format::Mpeg => true,
                Format::Flac => t.title.as_str() == "t",
                _ => t.title.as_str() == "Name",
            };
            assert!(first, "{format:?} {cap} {len}: {t:?}");
        }
    }
}
