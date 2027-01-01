//! A small language, whole and damaged in every way.
use hand_words::*;
use std::io::Write;

words! {
    #[derive(Debug)]
    pub struct Few {
        pub home: &'static str,
        pub days: [&'static str; 3],
        pub pairs: [(&'static str, &'static str); 2],
        pub more: Item,
        pub last: &'static str,
    }
}
words! {
    #[derive(Debug)]
    pub struct Item {
        pub name: &'static str,
        pub options: [&'static str; 2],
    }
}

static EN: Few = Few {
    home: "Home",
    days: ["Mon", "Tue", "Wed"],
    pairs: [("a", "b"), ("c", "d")],
    more: Item { name: "Item", options: ["On", ""] },
    last: "{} left\nnow",
};
const ALL: [&str; 12] = ["Home", "Mon", "Tue", "Wed", "a", "b", "c", "d", "Item", "On", "", "{} left\nnow"];
const DE: [&str; 12] = ["Start", "Mo", "\x01", "Mi", "ä", "b", "c", "ß", "Ding", "An", "", "noch {}\njetzt"];

fn table(form: Form, texts: &[&str], piece: usize) -> Vec<u8> {
    let text: String = texts.iter().flat_map(|t| [*t, "\0"]).collect();
    let mut out = Form { len: text.len() as u32, ..form }.bytes().to_vec();
    let (mut ends, mut data) = (vec![], vec![]);
    for part in text.as_bytes().chunks(piece) {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(part).unwrap();
        data.extend(z.finish().unwrap());
        ends.extend((data.len() as u32).to_le_bytes());
    }
    out.extend(ends);
    out.extend(data);
    out
}

fn form() -> Form {
    Form { code: *b"de", count: 12, english: Hashes { all: english(ALL), least: 7 }, len: 0 }
}

fn open(bytes: &[u8]) -> Result<&'static Few, Refused> {
    let room = Table::open(bytes).map_or(0, |t| needs::<Few>(&t));
    load(bytes, &EN, vec![0xaa; room].leak(), &mut vec![0; 60_000])
}

#[test]
fn a_struct_is_one_list_of_texts() {
    assert_eq!(count::<Few>(), 12);
    assert_eq!(texts(&EN), ALL);
}

#[test]
fn a_language_takes_the_place_of_english() {
    let w = open(&table(form(), &DE, BLOCK)).unwrap();
    let mut wanted = DE;
    // What is not translated is English.
    wanted[2] = "Tue";
    assert_eq!(texts(w), wanted);
    assert_eq!((w.home, w.pairs[1].1, w.more.options[0]), ("Start", "ß", "An"));
}

#[test]
fn more_than_one_block() {
    let long: String = (0..30_000).map(|i| char::from(b'a' + (i * i % 23) as u8)).collect();
    let mut texts = DE;
    (texts[0], texts[3]) = (&long, &long);
    let w = open(&table(form(), &texts, BLOCK)).unwrap();
    assert!(w.home == long && w.days[2] == long && w.more.name == "Ding");
}

/// A program without some part has empty texts there.
#[test]
fn the_sum_without_what_may_be_left_out_counts_too() {
    let least = Form { english: Hashes { all: 1, least: english(ALL) }, ..form() };
    assert!(open(&table(least, &DE, BLOCK)).is_ok());
}

#[test]
fn a_table_for_other_words_is_refused() {
    let of = |f: Form, t: &[&str]| open(&table(f, t, BLOCK)).unwrap_err();
    assert_eq!(of(Form { english: Hashes { all: 1, least: 2 }, ..form() }, &DE), Refused::Stale);
    assert_eq!(of(Form { count: 11, ..form() }, &DE[..11]), Refused::Stale);
    // It says one thing and has another.
    assert_eq!(of(form(), &DE[..11]), Refused::Damaged);
    let many: Vec<_> = DE.into_iter().chain(["x"]).collect();
    assert_eq!(of(form(), &many), Refused::Damaged);
}

/// Nobody reads "{} left" without the number, or has a line too many.
#[test]
fn a_text_that_does_not_fit_stays_english() {
    for (at, bad) in [(11, "noch\njetzt"), (11, "{} {}"), (0, "Sta\nrt"), (0, "\x1b[1m"), (0, "\x07")] {
        let mut texts = DE;
        texts[at] = bad;
        assert_eq!(hand_words::texts(open(&table(form(), &texts, BLOCK)).unwrap())[at], ALL[at], "{bad:?}");
    }
}

#[test]
fn damaged_ones_give_an_error_or_whole_texts() {
    let good = table(form(), &DE, BLOCK);
    for n in 0..good.len() {
        assert!(open(&good[..n]).is_err(), "{n}");
    }
    for at in 0..good.len() {
        for bit in 0..8 {
            let mut bad = good.clone();
            bad[at] ^= 1 << bit;
            // A wrong length must not ask for a room that nobody has.
            if Table::open(&bad).is_some_and(|t| t.form.len > 1 << 20) {
                continue;
            }
            if let Ok(w) = open(&bad) {
                assert_eq!(texts(w).len(), 12);
            }
        }
    }
    let t = Table::open(&good).unwrap();
    let little: &'static mut [u8] = vec![0; needs::<Few>(&t) - 9].leak();
    assert_eq!(load(&good, &EN, little, &mut vec![0; 60_000]).unwrap_err(), Refused::Room);
    let room: &'static mut [u8] = vec![0; needs::<Few>(&t)].leak();
    assert_eq!(load(&good, &EN, room, &mut [0; 500]).unwrap_err(), Refused::Room);
}
