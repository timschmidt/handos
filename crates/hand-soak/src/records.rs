//! Files that people exchange, and what lies in the device's own flash: a record can be damaged there, and a unit that
//! was opened may hold anything.
use crate::Target;
use crate::damage::Dice;
use crate::samples::{files, unhex};
use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use hand_pim::ics::{self, Item};
use hand_pim::messages::{Chat, Message};
use hand_pim::phone::Digits;
use hand_pim::record::{Contact, Event, Kind, Note, Task};
use hand_pim::rule::Rule;
use hand_pim::store::{Arena, Class, Env, Error, MAX_CONTENT, Store, Work};
use hand_pim::time::Local;
use hand_pim::zone::{Zone, ZoneRule};
use hand_pim::{csv, notes, vcard};
use hand_rune_abi::calls::{Permission, Permissions};
use hand_rune_abi::msg::{Compiled, Event as Act, Problem, Run};
use hand_rune_abi::package;
use hand_rune_abi::page::{Page, Part};
use hand_rune_abi::value::is_value;
use hand_update::boot::{BootData, RECORD_LEN};
use hand_update::{Header, KEY_LEN, PublicKey, Secret};
use hand_vault::Block;
use hand_vault::csv::{Csv, Step};
use hand_vault::export::{HEADER, Import, MAX_PIECE};
use std::sync::LazyLock;

pub fn targets() -> Vec<Target> {
    const LINES: &[&[u8]] = &[
        b"\r\n",
        b"\r\n ",
        b"BEGIN:VEVENT\r\n",
        b"END:VEVENT\r\n",
        b"BEGIN:VCARD\r\n",
        b"END:VCARD\r\n",
        b"RRULE:FREQ=",
        b"FREQ=MONTHLY;BYDAY=-1MO",
        b"FREQ=YEARLY;BYSETPOS=-366;COUNT=4294967295",
        b"INTERVAL=0",
        b";TZID=",
        b"DTSTART:",
        b"99991231T235959Z",
        b"00000101",
        b"DURATION:-P99999W",
        b"EXDATE:",
        b"=\r\n",
        b";ENCODING=QUOTED-PRINTABLE:",
        b"\\n",
        b"\"",
        b"VALUE=DATE:",
        b"UNTIL=",
        b"\xc3",
    ];
    vec![
        Target {
            name: "pim-ics",
            samples: || files(&["hand-pim/tests/data/other.ics"]),
            most: 32 << 10,
            words: LINES,
            run: ics,
        },
        Target {
            name: "pim-vcard",
            samples: || files(&["hand-pim/tests/data/other.vcf"]),
            most: 32 << 10,
            words: LINES,
            run: vcard,
        },
        Target {
            name: "pim-lists",
            samples: lists,
            most: 8 << 10,
            words: &[b"\"", b",", b"\n", b"\"\"", b"---\n", b"# ", b"due", b"2026-12-24", b"\xe6\xbc\xa2"],
            run: list,
        },
        Target {
            name: "pim-records",
            samples: stored,
            most: 1 << 10,
            words: &[b"\x01", b"\x05\x04", b"\x0a", b"\xff\xff\xff\xff\x0f"],
            run: record,
        },
        Target {
            name: "pim-rules",
            samples: rules,
            most: 100,
            words: &[
                b";",
                b"BYDAY=",
                b"-5SU",
                b"BYMONTHDAY=-31",
                b"BYSETPOS=",
                b"COUNT=",
                b"INTERVAL=",
                b"BYMONTH=2",
                b"BYYEARDAY=366",
                b"UNTIL=20991231",
            ],
            run: rule,
        },
        Target { name: "pim-store", samples: wounds, most: 200, words: &[], run: store },
        Target {
            name: "vault-csv",
            samples: || files(&["hand-vault/tests/data/random.csv"]),
            most: 8 << 10,
            words: &[b"\"", b"\\\"", b",", b"\r", b"\n", b"name,url,username,password\n", b"otpauth://totp/x?secret=A"],
            run: passwords,
        },
        Target {
            name: "vault-export",
            samples: || {
                files(&["hand-vault/tests/data/export-by-python.bin", "hand-vault/tests/data/export-by-handos.bin"])
            },
            most: 8 << 10,
            words: &[],
            run: export,
        },
        Target {
            name: "rune-messages",
            samples: messages,
            most: 4 << 10,
            words: &[b"\xff\xff", b"\0\0"],
            run: message,
        },
        Target {
            name: "rune-package",
            samples: programs,
            most: 16 << 10,
            words: &[
                b"// name: ",
                b"// id: ",
                b"// icon: ",
                b"// needs: ",
                b"\n",
                b"pub fn main() {}",
                b"\xe2\x80\xae",
            ],
            run: program,
        },
        Target {
            name: "update",
            samples: images,
            most: 9 << 10,
            words: &[b"\xff\xff\xff\xff", b"\x02\0\0\0", b"\x03\0\0\0", b"\x04\0\0\0"],
            run: image,
        },
    ]
}

/// Gives a reader its file in pieces and `$f` what it finds. The readers are alike but have no trait in common.
macro_rules! feed {
    ($reader:expr, $file:expr, $f:expr) => {{
        let (mut n, mut idle) = (0, 0);
        for mut part in $file.chunks(1 + $file.len() % 199) {
            loop {
                let took = $reader.push(part);
                idle = if took > 0 { 0 } else { idle + 1 };
                part = &part[took..];
                match $reader.item() {
                    Some(i) => {
                        n += 1;
                        $f(i);
                    }
                    None if part.is_empty() => break,
                    // Something was skipped, or it does not get on.
                    None => assert!(idle < 10, "takes nothing"),
                }
            }
        }
        $reader.end();
        while let Some(i) = $reader.item() {
            n += 1;
            $f(i);
        }
        assert!(n <= $file.len() + 1);
    }};
}

fn here() -> ZoneRule {
    Zone::by_name("Europe/Berlin").expect("a zone").rule(&ZoneRule::UTC)
}

/// Hardly any room, little, and as on the device.
const ROOM: [usize; 3] = [40, 300, 9000];

/// Looks at an event the way the calendar does.
fn days(e: &Event) {
    let last = e.start.day.saturating_add(400);
    for d in e.days(e.start.day, last, &here()).take(50) {
        _ = e.span(d, &here());
    }
}

fn ics(data: &[u8]) {
    let mut out = vec![0; 20_000];
    for size in ROOM {
        let (mut a, mut b) = (vec![0; size], vec![0; size]);
        let mut r = ics::Reader::new(&mut a, &mut b, here());
        feed!(r, data, |i| match i {
            Item::Event(e) => days(&Event::decode(e.event.encode(&mut out).expect("it fits")).expect("our own record")),
            Item::Task(t) => assert!(t.task.encode(&mut out).is_ok()),
        });
    }
}

fn vcard(data: &[u8]) {
    let mut out = vec![0; 20_000];
    for size in ROOM {
        let (mut a, mut b) = (vec![0; size], vec![0; size]);
        let mut r = vcard::Reader::new(&mut a, &mut b);
        feed!(r, data, |c: vcard::ReadContact| {
            let b = c.contact.encode(&mut out).expect("it fits");
            let again = Contact::decode(b).expect("our own record");
            again.reach.iter().for_each(|r| _ = Digits::new(r.value).compare(&Digits::new("+44 555 0163")));
        });
    }
}

fn lists() -> Vec<Vec<u8>> {
    let long = format!("{}\n\n# Next\n{}", "word ".repeat(100), "漢".repeat(300));
    let notes = "---\nuid: a\nmodified: 2026-12-24T10:41:00Z\n---\n# Title\nText\n";
    let tasks = "title,done,due,priority,notes\n\"a\"\"b\",x,2026-12-24,1,\"two\nlines\"\nplain,,,,\n";
    [notes, tasks, &long].map(|s| s.as_bytes().to_vec()).into()
}

fn list(data: &[u8]) {
    let mut out = vec![0; 20_000];
    for size in ROOM {
        let (mut a, mut b) = (vec![0; size], vec![0; size]);
        let mut r = csv::Reader::new(&mut a, &mut b);
        feed!(r, data, |t: ics::ReadTask| assert!(t.task.encode(&mut out).is_ok()));
        let mut b = vec![0; 2 * size];
        let mut r = notes::Reader::new(&mut b, size);
        feed!(r, data, |n: notes::ReadNote| assert!(n.text.len() <= size));
    }
    let mut b = [0; 100];
    let name = notes::file_name(&String::from_utf8_lossy(data), &mut b);
    assert!(!name.is_empty() && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']), "{name}");
}

fn stored() -> Vec<Vec<u8>> {
    let all = files(&[
        "hand-pim/tests/data/stored-v1.txt",
        "hand-pim/tests/data/chat-v1.txt",
        "hand-pim/tests/data/message-v1.txt",
    ])
    .concat();
    String::from_utf8(all).expect("text").lines().filter(|l| l.len() > 4).map(unhex).collect()
}

fn record(data: &[u8]) {
    let mut out = vec![0; 4000];
    if let Ok(e) = Event::decode(data) {
        days(&e);
        _ = e.encode(&mut out).is_ok();
    }
    if let Ok(c) = Contact::decode(data) {
        _ = (c.reach.iter().count(), c.encode(&mut out).is_ok());
    }
    if let Ok(t) = Task::decode(data) {
        _ = t.encode(&mut out).is_ok();
    }
    _ = (Note::decode(data).is_ok(), Message::decode(data).is_ok(), Chat::decode(data).is_ok());
}

fn rules() -> Vec<Vec<u8>> {
    let t = [
        "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=10",
        "FREQ=MONTHLY;BYDAY=2TU,-1FR;UNTIL=20271231T235959Z",
        "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
        "FREQ=DAILY;BYSETPOS=-1",
    ];
    t.map(|t| t.as_bytes().to_vec()).into()
}

fn rule(data: &[u8]) {
    if let Some(r) = Rule::parse(&String::from_utf8_lossy(data)) {
        for day in [0, 20_811, 40_000] {
            r.days(Local { day, secs: 0 }, ZoneRule::UTC).until(day + 400).for_each(drop);
            _ = r.next_after(day, day + 100);
        }
    }
}

// -- The store

const SECTORS: usize = 20;

#[derive(Clone)]
struct Flash(Vec<u8>);

impl ErrorType for Flash {
    type Error = NorFlashErrorKind;
}

impl Flash {
    fn range(&self, at: u32, len: usize) -> Result<core::ops::Range<usize>, NorFlashErrorKind> {
        let at = at as usize;
        if !at.is_multiple_of(4) || !len.is_multiple_of(4) {
            return Err(NorFlashErrorKind::NotAligned);
        }
        at.checked_add(len).filter(|e| *e <= self.0.len()).map(|e| at..e).ok_or(NorFlashErrorKind::OutOfBounds)
    }
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 4;

    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        let r = self.range(at, out.len())?;
        out.copy_from_slice(&self.0[r]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        let r = self.range(from, (to - from) as usize)?;
        self.0[r].fill(0xff);
        Ok(())
    }
    async fn write(&mut self, at: u32, data: &[u8]) -> Result<(), NorFlashErrorKind> {
        let r = self.range(at, data.len())?;
        self.0[r].iter_mut().zip(data).for_each(|(old, new)| *old &= new);
        Ok(())
    }
}

struct Around(u32, Dice);

impl Env for Around {
    fn now(&mut self) -> u32 {
        self.0 += 1;
        self.0
    }
    fn random(&mut self, out: &mut [u8]) {
        self.1.fill(out);
    }
}

fn arena() -> Box<Arena<1200, 2048, 64, 20_000>> {
    Box::new(Arena::new())
}

const KEY: [u8; 32] = [7; 32];

/// A store that has seen some use, and what was ever in it.
static USED: LazyLock<(Flash, Vec<Vec<u8>>)> = LazyLock::new(|| {
    let (mut flash, mut arena) = (Flash(vec![0xff; SECTORS * 4096]), arena());
    let (mut env, mut dice, mut ever) = (Around(1_798_000_000, Dice::new(17)), Dice::new(3), Vec::new());
    block_on(async {
        Store::<&mut Flash>::format(&mut &mut flash, &mut Box::new(Work::NEW)).await.expect("a sound flash");
        let (mut s, _) = Store::mount(&mut flash, arena.memory(), 1).await.expect("a new store");
        s.unlock(&KEY, &mut env).await.expect("a new key");
        let mut ids = Vec::new();
        for i in 0..300 {
            let mut b = vec![1; 1 + dice.below([30, 300, 3000][i % 3])];
            dice.fill(&mut b[1..]);
            let class = Class { private: i % 5 == 0, ..Class::new(Kind::NOTE) };
            let done = match i % 4 {
                0 if i > 20 => s.put(ids[dice.below(ids.len())], class, &b, &mut env).await,
                1 if i > 20 => {
                    let id = ids.swap_remove(dice.below(ids.len()));
                    if i % 8 == 1 { s.delete(id, &mut env).await } else { s.trash(id, &[], &mut env).await }
                }
                _ => s.add(class, &b, &mut env).await.map(|id| ids.push(id)),
            };
            // Full is no fault here.
            if done.is_ok() {
                ever.push(b);
            }
            _ = s.tidy().await;
        }
    });
    (flash, ever)
});

fn wounds() -> Vec<Vec<u8>> {
    // Place, length and filling of each wound.
    vec![vec![], vec![0, 0, 0, 1, 0], vec![0, 16, 0, 40, 1, 9, 40, 1, 200, 2], vec![0; 60], vec![0xff; 100]]
}

/// Whatever happens to the bytes: no panic, and no contents that nobody wrote.
fn store(data: &[u8]) {
    let (flash, ever) = &*USED;
    let mut f = flash.clone();
    let mut dice = Dice::new(data.len() as u64);
    for w in data.as_chunks::<5>().0 {
        let at = (usize::from(w[0]) << 16 | usize::from(w[1]) << 8 | usize::from(w[2])) % f.0.len();
        let n = 1 + usize::from(w[3]);
        for b in f.0.iter_mut().skip(at).take(n) {
            *b = [0, 0xff, *b ^ 1 << (w[4] >> 5), dice.next() as u8][usize::from(w[4] & 3)];
        }
    }
    let (mut arena, mut env) = (arena(), Around(1_798_100_000, Dice::new(4)));
    block_on(async {
        let Ok((mut s, _)) = Store::mount(&mut f, arena.memory(), 1).await else { return };
        let mut b = vec![0; MAX_CONTENT];
        let locked = s.unlock(&KEY, &mut env).await.is_err();
        for e in (0..).map_while(|n| s.nth(n)).filter(|e| e.record && !e.deleted).collect::<Vec<_>>() {
            match s.read(e.id, &mut b).await {
                Ok((_, v)) => assert!(ever.iter().any(|w| w == v), "contents that nobody wrote"),
                Err(Error::Damaged) => {}
                Err(e) => assert!(locked, "{e:?}"),
            }
        }
        if let Ok(id) = s.add(Class::new(Kind::NOTE), b"\x01abc", &mut env).await {
            assert_eq!(s.read(id, &mut b).await.map(|r| r.1), Ok(&b"\x01abc"[..]));
        }
        for _ in 0..20 {
            _ = s.tidy().await;
        }
    });
}

// -- The vault

fn passwords(data: &[u8]) {
    for size in [60, 200, 9000] {
        let (mut row, mut buf) = (vec![0; size], vec![0; 40_000]);
        let mut c = Csv::new(&mut row);
        let look = |c: &Csv, buf: &mut [u8]| {
            if let Ok(Some(e)) = c.entry(buf) {
                _ = (e.head().is_ok(), e.fields().map(|f| f.value.len()).sum::<usize>(), e.code(1_800_000_000));
            }
        };
        let read = |c: &mut Csv, buf: &mut [u8]| -> Result<(), hand_vault::Error> {
            for mut part in data.chunks(1 + data.len() % 199) {
                while !part.is_empty() {
                    let (n, step) = c.feed(part)?;
                    assert!(n > 0, "takes nothing");
                    part = &part[n..];
                    if step == Step::Row {
                        look(c, buf);
                    }
                }
            }
            if c.finish()? == Step::Row {
                look(c, buf);
            }
            Ok(())
        };
        _ = read(&mut c, &mut buf);
    }
}

fn export(data: &[u8]) {
    let Some((header, mut rest)) = data.split_first_chunk::<HEADER>() else { return };
    let Ok(mut i) = Import::new(header) else { return };
    assert!(i.cost().is_sane());
    // The key takes far longer than all the rest; one large enough for the samples shows what is behind it.
    let mut memory = [const { Block::new() }; 256];
    if i.cost().kib > 256 || i.cost().passes > 4 || i.derive(b"correct horse battery", &mut memory).is_err() {
        return;
    }
    let mut buf = vec![0; MAX_PIECE];
    while let Some((front, after)) = rest.split_first_chunk()
        && let Ok(piece) = i.piece(*front)
        && let Some((b, after)) = after.split_at_checked(piece.size())
    {
        buf[..b.len()].copy_from_slice(b);
        rest = after;
        match i.open(piece, &mut buf) {
            Ok(Some(e)) => _ = (e.head().is_ok(), e.fields().count()),
            _ => return,
        }
    }
}

// -- Rune, and updates

fn messages() -> Vec<Vec<u8>> {
    use hand_rune_abi::bytes::Writer;
    use hand_rune_abi::page::{self, Head, Row, Stroke, Style};
    let written = |f: &dyn Fn(&mut Writer<'_>)| {
        let mut b = vec![0; 4096];
        let mut w = Writer::new(&mut b);
        f(&mut w);
        let n = w.done().expect("it fits").len();
        b.truncate(n);
        b
    };
    let page = written(&|w| {
        Head { run: 3, shape: 9, place: 4, seen: 2, flags: page::HAS_BACK, title: "Habits" }.write(w);
        w.u8(2).u8(1).text("Today").text("All");
        w.u16(2).text("New").text("All").text("New");
        w.u8(1).text("Add");
        w.u8(1).text("Start again");
        w.u16(4);
        w.sized(|w| Part::Text { style: Style::Big, text: "12" }.write(w));
        w.sized(|w| Part::Slider { label: "Tip", from: 0, to: 30, value: 10 }.write(w));
        w.sized(|w| {
            page::write_list(w, (true, false), (1, |w: &mut Writer<'_>| _ = w.text("Delete")), "None", |w| {
                Row { text: "Walk", sub: "3 days", ticked: Some(true), icon: 4, ..Row::default() }.write(w);
                1
            });
        });
        w.sized(|w| {
            page::write_canvas(w, (true, false), |w| {
                Stroke::Fill([1, 2, 3, 4], 3).write(w);
                Stroke::Text([5, -6], "hi").write(w);
            });
        });
    });
    let run = Run { run: 1, state: &[0], file: "main.rn", source: "pub fn main() {}", ..Run::default() };
    let problem = Problem { run: 1, text: "wrong", trace: "line 3", ..Problem::default() };
    vec![page, written(&|w| run.write(w)), written(&|w| problem.write(w))]
}

fn message(data: &[u8]) {
    if let Some(p) = Page::read(data) {
        let mut n = p.tabs.count() + p.choice.count() + p.buttons.count() + p.menu.count();
        for part in p.parts {
            n += 1 + match part {
                Part::List(l) => l.rows.count() + l.menu.count(),
                Part::Map(m) => m.pins().count() + m.track().count(),
                Part::Canvas { strokes, .. } => strokes.count(),
                Part::Pick { values, .. } => values.count(),
                _ => 0,
            };
        }
        assert!(n <= data.len());
    }
    _ = (Run::read(data), Act::read(data), Problem::read(data), Compiled::read(data), is_value(data));
}

fn programs() -> Vec<Vec<u8>> {
    let own = package::Package {
        manifest: package::Manifest {
            id: "habits".into(),
            name: "Habits".into(),
            category: "Tools".into(),
            version: 3,
            uses: Permissions::default().with(Permission::Gps).with(Permission::Http),
        },
        icon: Some([7; package::ICON_BYTES]),
        source: "pub fn main() {}\n",
    };
    let mut file = String::new();
    own.write(&mut file).expect("a string takes all");
    assert!(package::read(file.as_bytes()).is_ok());
    vec![file.into()]
}

fn program(data: &[u8]) {
    if let Ok(p) = package::read(data) {
        let name = p.manifest.name.as_str();
        assert!(package::is_id(p.manifest.id.as_str()) && !name.is_empty() && !name.chars().any(char::is_control));
        let mut again = String::new();
        p.write(&mut again).expect("a string takes all");
        assert_eq!(package::read(again.as_bytes()).map(|q| q.manifest), Ok(p.manifest));
    }
    let (app, source) = data.split_at(data.len() / 2);
    _ = package::read_folder(app, data.get(..package::ICON_BYTES), source).is_ok();
}

/// The start of an update file as its maker signs it, and the maker's public key.
static SIGNED: LazyLock<(Vec<u8>, PublicKey)> = LazyLock::new(|| {
    let header = Header::new(3, 7, "0.1.0", 1000, [5; 32]).expect("a short version");
    let key = Secret::from_seed(&[6; Secret::SEED]);
    (key.seal(&header.to_signed_bytes()).into(), key.public())
});

fn images() -> Vec<Vec<u8>> {
    // The records of the boot loader: a number, a label, a state and a sum over the number.
    let record = |seq: u32, state: u32| {
        let mut b = vec![0xff; RECORD_LEN];
        b[..4].copy_from_slice(&seq.to_le_bytes());
        b[24..28].copy_from_slice(&state.to_le_bytes());
        let sum = seq.to_le_bytes().iter().fold(0, |c: u32, b| {
            (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
        });
        b[28..32].copy_from_slice(&(!sum).to_le_bytes());
        b
    };
    vec![SIGNED.0.clone(), [record(1, 2), record(2, 0)].concat(), [record(u32::MAX - 1, 2), record(5, 3)].concat()]
}

fn image(data: &[u8]) {
    // Nobody can sign without the key: only what the maker has signed opens, whatever comes after it.
    let (good, key) = &*SIGNED;
    let opened = Header::open(data, &[[9; KEY_LEN], [0; KEY_LEN], *key], 3).is_ok();
    assert_eq!(opened, data.starts_with(good));
    let (a, b) = data.split_at(data.len().min(RECORD_LEN));
    if let (Some(a), Some(b)) = (a.first_chunk(), b.first_chunk()) {
        let d = BootData::parse(a, b);
        assert!(d.next_slot() < 2);
        _ = (d.failed_slot(), format!("{:?}", d.start(0)), d.confirm(1), d.reject(0).is_ok());
    }
}

#[cfg(test)]
mod tests {
    /// A piece that ends with one of them leaves nothing to take but its end.
    #[test]
    fn many_empty_cards_are_no_standstill() {
        (1..200).for_each(|n| super::vcard("BEGIN:VCARD\nEND:VCARD\n".repeat(n).as_bytes()));
    }
}
