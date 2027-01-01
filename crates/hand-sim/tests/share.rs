//! A contact for somebody else: as a QR code on the screen, and as a file on
//! the card.

use hand_apps::Id;
use hand_apps::services::*;
use hand_fs::FsKind;
use hand_fs::host::blank;
use hand_qr::{ROOM, WORK, encode};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::{Key, Switch};

fn boot(card: Option<Card>) -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, card).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn a_card() -> Option<Card> {
    Some(Card::Memory(blank(FsKind::Fat32, 1, 64 << 11)))
}

fn write(s: &mut Sim<Real>, f: Field, id: u32, text: &str) {
    let t = s.stage.sys.text(f, id).unwrap();
    let end = t.text().len();
    assert!(t.splice(0..end, text));
}

fn zoe(s: &mut Sim<Real>) -> u32 {
    let id = s.stage.sys.add(Record::Contact, Moment::default());
    for (f, text) in [
        (Field::Given, "Zoë"),
        (Field::Family, "Ek; Berg"),
        (Field::Mobile, "+44 555 0163"),
        (Field::Email, "zoe@example.org"),
        (Field::Mesh, "a41f09c277be"),
        (Field::ContactNotes, "Two cats.\nKnocks twice."),
    ] {
        write(s, f, id, text);
    }
    let c = s.stage.sys.contact(id).unwrap();
    s.stage.sys.set_contact(id, &Contact { birthday: Some((3, 9)), star: true, ..c });
    id
}

/// What a phone gets: no more than it can use.
const SHORT: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zoë Ek\\; Berg\r\nN:Ek\\; Berg;Zoë;;;\r\n\
                     BDAY;X-APPLE-OMIT-YEAR=1604:1604-03-09\r\nTEL;TYPE=cell:+44 555 0163\r\n\
                     EMAIL:zoe@example.org\r\n";

/// The code that stands on the screen, as its squares were drawn, and the white
/// around it.
fn on_screen(s: &mut Sim<Real>, text: &str) {
    let mut room = [0; ROOM];
    let want = encode(text.as_bytes(), &mut [0; WORK], &mut room).unwrap();
    let frame = *s.stage.frame();
    let bit = |i: usize| frame[i / 32] >> (8 * (i / 8 % 4) + 7 - i % 8) & 1;
    let black = |x: usize, y: usize| bit(y * 240 + x) == 0;
    let side = want.side();
    let dot = (212 / (side + 6)).max(2);
    let (left, top) = ((240 - dot * side) / 2, 24 + 3 * dot);
    for y in 0..side {
        for x in 0..side {
            for (dx, dy) in [(0, 0), (dot - 1, dot - 1)] {
                let at = black(left + x * dot + dx, top + y * dot + dy);
                assert_eq!(at, want.is_black(x, y), "{x} {y} of {side}");
            }
        }
    }
    for i in 0..dot * (side + 4) {
        for d in 1..=2 * dot {
            let (a, b) = (left - 2 * dot + i, top - 2 * dot + i);
            assert!(!black(a, top - d) && !black(a, top + dot * side + d - 1), "{side}");
            assert!(!black(left - d, b) && !black(left + dot * side + d - 1, b), "{side}");
        }
    }
}

#[test]
fn a_phone_reads_it_from_the_screen() {
    let mut s = boot(None);
    let id = zoe(&mut s);
    s.stage.open(Id::ContactCard, id);
    s.stage.keys(&[Key::Command('S')]);
    assert_eq!(s.stage.shell.screen(), Id::ContactShare);
    assert!(s.stage.says("Point the camera of a phone at it."));
    on_screen(&mut s, &format!("{SHORT}NOTE:Two cats.\\nKnocks twice.\r\nEND:VCARD\r\n"));
    // With a longer note there is a larger code, and a smaller one without it
    // when it does not fit any more.
    write(&mut s, Field::ContactNotes, id, &"many words ".repeat(55));
    s.stage.settle();
    on_screen(&mut s, &format!("{SHORT}NOTE:{}\r\nEND:VCARD\r\n", "many words ".repeat(55)));
    assert!(s.stage.says("Point the camera"));
    write(&mut s, Field::ContactNotes, id, &"many words ".repeat(99));
    s.stage.settle();
    on_screen(&mut s, &format!("{SHORT}END:VCARD\r\n"));
    assert!(s.stage.says("The note is too long for it and stays here."));
    // Nothing that fits at all.
    write(&mut s, Field::Company, id, &"Society of ".repeat(99));
    s.stage.settle();
    assert!(s.stage.says("Too much for a QR code."));
    // Somebody else needed the memory in which the last code lies.
    write(&mut s, Field::Company, id, "");
    write(&mut s, Field::ContactNotes, id, "");
    s.stage.settle();
    let plain = format!("{SHORT}END:VCARD\r\n");
    on_screen(&mut s, &plain);
    let now = s.stage.sys.now().moment();
    let other = s.stage.sys.add(Record::Event, now);
    s.stage.sys.trash(Record::Event, other);
    s.stage.keys(&[Key::Char('x')]);
    s.stage.settle();
    on_screen(&mut s, &plain);
    // No card: it says so.
    s.stage.tap(190, 303);
    assert!(s.stage.says("No card"));
}

#[test]
fn a_file_for_other_programs() {
    let mut s = boot(a_card());
    let id = zoe(&mut s);
    s.stage.open(Id::ContactShare, id);
    for (name, by_touch) in [("Zoë Ek; Berg.vcf", false), ("Zoë Ek; Berg 2.vcf", true)] {
        if by_touch {
            s.stage.tap(190, 303);
        } else {
            s.stage.keys(&[Key::Command('S')]);
        }
        s.wait(600);
        assert!(s.stage.says("Saved in the folder Contacts"));
        assert!(s.helpers.names("/Contacts").contains(&name.to_owned()), "{:?}", s.helpers.names("/Contacts"));
    }
    let file = s.helpers.contents("/Contacts/Zoë Ek; Berg.vcf").unwrap();
    // All of it, also what only HandOS knows, and it comes back the same.
    let (mut lines, mut texts) = (vec![0; 40_000], vec![0; 40_000]);
    let mut r = hand_pim::vcard::Reader::new(&mut lines, &mut texts);
    r.push(&file);
    r.end();
    let got = r.item().unwrap();
    let c = got.contact;
    assert_eq!((c.given, c.family, c.notes), ("Zoë", "Ek; Berg", "Two cats.\nKnocks twice."));
    assert_eq!((c.star, c.reach.iter().count(), got.private), (true, 3, false));
}

/// A private one is asked about first, as a file is open to all, and shows
/// nothing once it is locked.
#[test]
fn a_private_one_goes_out_only_on_a_second_word() {
    let mut s = boot(a_card());
    let id = zoe(&mut s);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(300);
    assert!(s.stage.sys.set_private(Record::Contact, id, true));
    s.stage.open(Id::ContactShare, id);
    s.stage.keys(&[Key::Command('S')]);
    assert!(s.stage.says("On the card it is not encrypted."));
    s.stage.keys(&[Key::Enter]);
    s.wait(600);
    assert!(s.helpers.names("/Contacts").is_empty(), "No was the first choice");
    s.stage.keys(&[Key::Command('S'), Key::Right, Key::Enter]);
    s.wait(600);
    assert_eq!(s.helpers.names("/Contacts"), ["Zoë Ek; Berg.vcf"]);
    let file = s.helpers.contents("/Contacts/Zoë Ek; Berg.vcf").unwrap();
    assert!(!String::from_utf8(file).unwrap().contains("PRIVATE"));
    // The page stays open while the PIN is wanted again.
    s.stage.sys.close(Lock::Notes);
    s.stage.settle();
    assert!(s.stage.says("Unlock to read") && !s.stage.says("Zoë"));
    assert!(s.stage.sys.contact_code(id).is_none(), "nothing is left of the last one");
    s.stage.keys(&[Key::Command('S')]);
    assert_eq!(s.stage.shell.screen(), Id::Pin);
    // Asked for and locked before the card had its turn.
    s.stage.type_text("2468");
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    assert!(s.stage.sys.save_contact(id));
    s.stage.switch(Switch::Side);
    s.wait(600);
    assert_eq!(s.helpers.names("/Contacts").len(), 1);
}
