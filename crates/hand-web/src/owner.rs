//! Who the device belongs to on a first visit: the people, plans and notes of
//! the simulator's story, all of them invented. The story is of December 2026;
//! here its Christmas Eve is today.

use hand_apps::fake::Fake;
use hand_apps::services::{
    Agenda as _, Contacts as _, Device as _, Field, Moment, Notes as _, Record, Records as _, Tasks as _,
};
use hand_sim::machine::Unit;
use std::collections::BTreeSet;

/// Days of the story before and after its today.
const BEFORE: i32 = 23;
const AFTER: i32 = 8;

/// Copies one text of a record.
fn copy(from: &mut Fake, to: &mut Unit, f: Field, old: u32, new: u32) {
    let words = from.text(f, old).map(|t| t.text().to_owned()).unwrap_or_default();
    if let Some(t) = to.text(f, new).filter(|_| !words.is_empty()) {
        t.splice(0..0, &words);
    }
}

/// Fills the empty organiser.
pub fn move_in(to: &mut Unit) {
    let mut from = Fake::new();
    let (then, today) = (from.now().moment().day, to.now().moment().day);
    let shift = today - then;

    let days = then - BEFORE..then + AFTER;
    let events: BTreeSet<u32> =
        days.flat_map(|d| (0..).map_while(|i| from.event(d, i)).map(|e| e.id).collect::<Vec<_>>()).collect();
    for old in events {
        let Some(mut t) = from.times(old) else { continue };
        t.day += shift;
        let new = to.add(Record::Event, Moment { day: t.day, minute: t.from });
        to.set_times(new, t);
        for f in [Field::EventTitle, Field::EventPlace, Field::EventNotes] {
            copy(&mut from, to, f, old, new);
        }
    }

    let people: Vec<u32> = (0..from.contacts()).filter_map(|i| from.contact_row(i)).map(|c| c.id).collect();
    for old in people {
        let Some(c) = from.contact(old) else { continue };
        let new = to.add(Record::Contact, Moment::default());
        for f in [Field::Given, Field::Family, Field::Company, Field::Mobile, Field::Email, Field::ContactNotes] {
            copy(&mut from, to, f, old, new);
        }
        if let Some(mine) = to.contact(new) {
            to.set_contact(new, &hand_apps::services::Contact { birthday: c.birthday, star: c.star, ..mine });
        }
    }

    from.show_done(true);
    let tasks: Vec<u32> = (0..from.tasks()).filter_map(|i| from.task_row(i)).map(|t| t.id).collect();
    for old in tasks {
        let Some(t) = from.task(old) else { continue };
        let new = to.add(Record::Task, Moment { day: today, minute: 0 });
        for f in [Field::TaskTitle, Field::TaskNotes] {
            copy(&mut from, to, f, old, new);
        }
        if let Some(mine) = to.task(new) {
            let due = t.due.map(|d| d + shift);
            let t = hand_apps::services::Task { id: new, due, category: None, title: mine.title, ..t };
            to.set_task(new, &t);
        }
    }

    // The newest is made last. Private ones would need a PIN first.
    let notes: Vec<u32> = (0..from.notes()).filter_map(|i| from.note(i)).filter(|n| !n.private).map(|n| n.id).collect();
    for old in notes.into_iter().rev() {
        let Some(words) = from.note_text(old).map(|t| t.text().to_owned()) else { continue };
        let new = to.add_note();
        if let Some(t) = to.note_text(new) {
            t.splice(0..0, &words);
        }
    }
}
