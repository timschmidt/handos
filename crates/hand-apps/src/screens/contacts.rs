//! `23-contacts`, `24-contact` and `24b-contact-edit`.

use super::Id;
use super::calendar::{ask_delete, title_of};
use super::parts::{choose, restore_list, save_list};
use super::phone::{self, dial, write_text};
use super::pick::each_year;
use super::pin::what;
use super::private;
use super::{categories, exchange};
use crate::screen::{Cx, Gone, Message, Nav, Question, Reply, Resume, Screen};
use crate::services::{Contact, DateTime, Feature, Field, Lock, Moment, Net, Record, day_number};
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{BAR_TOP, Button, CONTENT, Edit, Ink, Key, ListEvent, ListState, Menu, Rect, Str, Ui, icons, text};

const ROWS: i32 = 9;
/// Room for the star of a favourite, with what is before it.
const STAR: i32 = 15;
/// Where the answers begin for the category of the contact in focus.
const THEIRS: u16 = 32;

fn choose_category(cx: &mut Cx<'_>, id: u32, base: u16) {
    let on = cx.sys.category_of(Record::Contact, id);
    categories::choose(cx, Record::Contact, base, cx.s.none, on);
}

fn set_category(cx: &mut Cx<'_>, id: u32, base: u16, c: u16) -> Nav {
    match categories::chosen(Record::Contact, base, c) {
        Ok(i) => cx.sys.set_category(Record::Contact, id, i),
        Err(nav) => return nav,
    }
    Nav::Stay
}

/// Typing filters at once: the look-up line always has the focus.
#[derive(Default)]
pub struct Contacts {
    look_up: Str<32>,
    edit: Edit,
    list: ListState,
}

impl Contacts {
    fn add(cx: &mut Cx<'_>) -> Nav {
        let at = cx.sys.now().moment();
        Nav::Go(Id::ContactEdit, cx.sys.add(Record::Contact, at))
    }
}

impl Screen for Contacts {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_up("");
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.contacts);
        let area = Rect::new(0, CONTENT.y, CONTENT.w, ROWS * ROW_COMPACT);
        let field = Rect::new(62, area.bottom() + 12, 170, 24);
        if ui.autofocus().field(field, &mut self.edit, &mut self.look_up, "") {
            cx.sys.look_up(&self.look_up);
            self.list = ListState::new();
        }
        let count = cx.sys.contacts();
        // The field keeps the focus; arrows and Enter are for the list.
        let sel = self.list.sel();
        for (k, to) in [
            (Key::Down, sel + 1),
            (Key::Up, sel.saturating_sub(1)),
            (Key::PageDown, sel + ROWS as usize),
            (Key::PageUp, sel.saturating_sub(ROWS as usize)),
        ] {
            if ui.key(k) {
                self.list.select(to.min(count.saturating_sub(1)));
            }
        }
        let mut open = ui.key(Key::Enter).then_some(self.list.sel());
        let sel = self.list.sel();
        let event = ui.list(area, ROW_COMPACT, count, &mut self.list, |c, r, i, _| {
            let Some(mut p) = cx.sys.contact_row(i) else { return };
            if p.private && !cx.sys.is_open(Lock::Notes) {
                (p.name, p.reach) = (s.private.into(), s.unlock_to_read.into());
            }
            let on = i == sel;
            let ink = if on { Ink::White } else { Ink::Black };
            c.fill(r, if on { Ink::Black } else { Ink::White });
            let y = r.y + (r.h - ROW_COMPACT) / 2;
            let left = if p.reach.is_empty() {
                let x = c.label_right(222, y + 8, 34, s.by_mesh, &SMALL, ink);
                let x = 180.min(x - 14);
                c.image(x, y + 6, &icons::STATUS_MESH, ink);
                x
            } else {
                // The number is large only if the name stays as it can be.
                let name = c.face(&UI).width(&p.name) + if p.star { STAR } else { 0 };
                c.label_right(222, y + 8, 198 - name, &p.reach, &SMALL, ink)
            };
            let room = if c.is_large() { left - 16 } else { 130 };
            // The star keeps its place beside a name of any length.
            let room = room - STAR * (i32::from(p.star) + i32::from(p.private));
            let mut end = c.label(8, y + 8, room, &p.name, if on { &UI_BOLD } else { &UI }, ink);
            for (_, sign) in [(p.star, &icons::STATUS_STAR), (p.private, &icons::STATUS_LOCK)].iter().filter(|s| s.0) {
                c.image(end + 3, y + 6, sign, ink);
                end += STAR;
            }
            if !on {
                c.dots(8, r.bottom() - 1, 220, Ink::Black);
            }
        });
        if let Some(ListEvent::Open(i)) = event {
            open = Some(i);
        }
        if count == 0 {
            ui.empty(&icons::APP_CONTACTS, s.nobody, if self.look_up.is_empty() { "" } else { s.nobody_why }, None);
        }
        ui.c.hline(0, area.bottom(), CONTENT.w);
        ui.c.label(8, area.bottom() + 21, 52, s.look_up, &SMALL_BOLD, Ink::Black);
        let mut nav = Nav::Stay;
        if let Some(p) = open.and_then(|i| cx.sys.contact_row(i)) {
            nav = private::open(cx, Record::Contact, p.id, Id::ContactCard);
        }
        let shown = cx.sys.shown_category(Record::Contact);
        let mut bar = ui.bar();
        if bar.left(s.new) {
            nav = Self::add(cx);
        }
        if bar.pop(&categories::name(cx, Record::Contact, shown, s.all)) {
            categories::choose(cx, Record::Contact, 0, s.all, shown);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.new_contact, 'N', 0).item(s.delete_contact, 'T', 1);
        m.group().item(s.category, 'K', 2).item(s.show_category, 'L', 3);
        private::item(cx, m, Record::Contact, 4);
        exchange::menu(cx, m, 5);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let row = cx.sys.contact_row(self.list.sel());
        match m {
            Message::Command(0) => return Self::add(cx),
            Message::Command(2) => {
                if let Some(p) = row {
                    choose_category(cx, p.id, THEIRS);
                }
            }
            Message::Command(3) => {
                let shown = cx.sys.shown_category(Record::Contact);
                categories::choose(cx, Record::Contact, 0, cx.s.all, shown);
            }
            Message::Command(4) => return private::switch_in_list(cx, Record::Contact, row.map(|p| p.id)),
            Message::Command(5) => return exchange::hand_out(Record::Contact),
            Message::Command(_) => {
                if let Some(p) = row {
                    let shut = private::is_shut(cx, Record::Contact, p.id);
                    let name = if shut { cx.s.private } else { p.name.get(..40).unwrap_or(&p.name) };
                    ask_delete(cx, p.id, cx.s.delete_contact, name);
                }
            }
            Message::Confirmed(id) => {
                if let Some(nav) = private::answer(m) {
                    return nav;
                }
                cx.sys.trash(Record::Contact, id);
                cx.toast_undo(cx.s.contact_deleted, Gone::Record(Record::Contact, id));
            }
            Message::Chosen(c) if c >= THEIRS => {
                return row.map_or(Nav::Stay, |p| set_category(cx, p.id, THEIRS, c));
            }
            Message::Chosen(c) => match categories::chosen(Record::Contact, 0, c) {
                Ok(i) => {
                    cx.sys.show_category(Record::Contact, i);
                    self.list = ListState::new();
                }
                Err(nav) => return nav,
            },
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

/// The first letters of the first and the last word: "PD".
pub(super) fn initials(name: &str) -> Str<8> {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().next());
    let mut s = Str::new();
    for c in words.next().into_iter().chain(words.next_back()) {
        c.to_uppercase().for_each(|c| s.push(c));
    }
    s
}

/// Its fields, in the order of `Strings::contact_fields`.
const FIELDS: [Field; 7] =
    [Field::Given, Field::Family, Field::Company, Field::Mobile, Field::Email, Field::Mesh, Field::ContactNotes];

fn birthday(cx: &Cx<'_>, (month, day): (u8, u8)) -> Str<24> {
    let name = cx.s.months.get(usize::from(month).wrapping_sub(1)).copied().unwrap_or("");
    text!("{day} {name}")
}

/// Of the choice between two ways to write; the categories are below it.
const WAY: u16 = 1000;
const SHARE: u16 = 10;

/// One person and every way to reach them. Argument: the id.
#[derive(Default)]
pub struct ContactCard {
    id: u32,
}

impl ContactCard {
    /// The buttons for the ways to reach them.
    fn reach(&self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, p: &Contact) -> Nav {
        let (s, mut nav) = (cx.s, Nav::Stay);
        let place = |i: i32| Rect::new(8 + i * 76, 94, 72, 28);
        let message = Button::new(s.message);
        // An address of the other network does before anybody was heard.
        let address: Option<Str<80>> = cx.sys.text(Field::Mesh, self.id).map(|t| t.text().into());
        let new = address.filter(|a| p.chat.is_none() && a.chars().filter(char::is_ascii_hexdigit).count() == 32);
        let number: Str<24> = match phone::is_there(cx.sys) {
            true => cx.sys.text(Field::Mobile, self.id).map_or(Str::new(), |t| t.text().into()),
            false => Str::new(),
        };
        let message = match p.chat {
            _ if !number.is_empty() => message.enter(),
            Some(c) if !cx.sys.can_write(c) => message.disabled(s.mesh_listens),
            None if new.is_none() => message.disabled(s.not_on_mesh),
            _ => message.enter(),
        };
        if ui.autofocus().button(place(0), message) {
            if !number.is_empty() {
                let mesh = p.chat.filter(|c| cx.sys.can_write(*c)).and_then(|c| cx.sys.chat(c));
                match mesh.filter(|c| c.net != Net::Sms) {
                    Some(c) => choose(cx, WAY, [s.nets[c.net as usize], s.sms], None),
                    None => nav = write_text(cx, &number),
                }
                return nav;
            }
            let chat = p.chat.or_else(|| cx.sys.write_to(new.as_deref()?, &p.name));
            match chat {
                Some(c) => nav = Nav::Go(Id::Conversation, c),
                None => cx.toast(s.post_bad_address),
            }
        }
        // Only who tells us where they are can be found.
        let at = p.chat.and_then(|chat| cx.sys.whereabouts(chat));
        let find = Button::new(s.find_them);
        if ui.button(place(1), if at.is_some() { find } else { find.disabled(s.no_position_told) })
            && let Some(at) = at
        {
            cx.sys.set_map_place(at, 15);
            nav = Nav::Go(Id::Maps, 0);
        }
        if !number.is_empty() {
            if ui.button(place(2), s.call) {
                nav = dial(cx, &number);
            }
        } else if ui.button(place(2), s.share) {
            nav = Nav::Go(Id::ContactShare, self.id);
        }
        nav
    }
}

impl Screen for ContactCard {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.id = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Contact, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(&private::title(cx, Record::Contact, self.id, s.contact));
        let Some(p) = cx.sys.contact(self.id) else { return Nav::Stay };
        ui.c.round_frame(Rect::new(8, 32, 52, 52), 6, 2, Ink::Black);
        ui.c.text_centre(34, 48, &initials(&p.name), &HEAD, Ink::Black);
        ui.c.text_fit(70, 36, 164, &p.name, &HEAD, Ink::Black);
        let company = title_of(cx, Field::Company, self.id, "");
        ui.c.label(70, 58, 164, &company, &SMALL, Ink::Black);
        if let Some((minutes, hops)) = p.heard {
            let line: Str<64> = text!("{}: {} {} {}, {}", s.mesh, s.heard, s.age(minutes), s.ago, hops_text(s, hops));
            ui.c.label(70, 73, 164, &line, &SMALL, Ink::Black);
        }
        let mut nav = Nav::Stay;
        let mut y = 94;
        // Both need the mesh, or text messages.
        if cx.sys.built(Feature::App(Id::Messages)) {
            nav = self.reach(ui, cx, &p);
            y = 130;
        }
        let mut line = |ui: &mut Ui<'_>, label: &str, value: &str| {
            if value.is_empty() || y + 28 > BAR_TOP {
                return false;
            }
            ui.c.dots(8, y, 224, Ink::Black);
            ui.c.label(8, y + 10, 58, label, &SMALL_BOLD, Ink::Black);
            ui.c.label(70, y + 10, 162, value, &UI, Ink::Black);
            y += 28;
            // A tap copies it: the shortest way into another app.
            ui.touched(Rect::new(0, y - 28, 240, 28)).clicked
        };
        for (i, field) in FIELDS.into_iter().enumerate().skip(3) {
            if i == 6
                && let Some(b) = p.birthday
            {
                line(ui, s.birthday, &birthday(cx, b));
            }
            let value: Str<128> = cx.sys.text(field, self.id).map_or(Str::new(), |t| t.text().into());
            if line(ui, s.contact_fields[i], &value) {
                ui.copy(&value);
            }
        }
        let mut bar = ui.bar();
        if bar.left(s.edit) {
            nav = Nav::Go(Id::ContactEdit, self.id);
        }
        category_and_star(&mut bar, cx, self.id, &p);
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.edit_contact, 'E', 0).item(cx.s.share_dots, 'S', SHARE).item(cx.s.delete_contact, 'T', 1);
        m.group().item(cx.s.category, 'K', 2).item(cx.s.private, 'P', 3);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) if !private::is_shut(cx, Record::Contact, self.id) => Nav::Go(Id::ContactEdit, self.id),
            Message::Command(SHARE) if !private::is_shut(cx, Record::Contact, self.id) => {
                Nav::Go(Id::ContactShare, self.id)
            }
            Message::Chosen(WAY) => {
                cx.sys.contact(self.id).and_then(|p| p.chat).map_or(Nav::Stay, |c| Nav::Go(Id::Conversation, c))
            }
            Message::Chosen(i) if i == WAY + 1 => {
                let number: Str<24> = cx.sys.text(Field::Mobile, self.id).map_or(Str::new(), |t| t.text().into());
                write_text(cx, &number)
            }
            m => change(cx, self.id, m),
        }
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        if cx.sys.is_private(Record::Contact, self.id) == Some(true) {
            return Str::new();
        }
        cx.sys.contact(self.id).map_or(Str::new(), |c| c.name.as_str().into())
    }
}

/// `24d-share`. Argument: the contact.
#[derive(Default)]
pub struct ContactShare {
    id: u32,
}

impl ContactShare {
    fn save(&self, cx: &mut Cx<'_>) {
        if !cx.sys.save_contact(self.id) {
            cx.toast(cx.s.no_card);
        }
    }

    /// The file is open to all, which must not happen by one key.
    fn save_or_ask(&self, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        match cx.sys.is_private(Record::Contact, self.id) {
            _ if private::is_shut(cx, Record::Contact, self.id) => return Nav::Go(Id::Pin, what::NOTES),
            Some(true) => cx.ask(Question {
                id: self.id,
                head: s.share_private_head,
                body: s.share_private_why.into(),
                icon: Some(&icons::STATUS_LOCK),
                yes: s.save,
            }),
            _ => self.save(cx),
        }
        Nav::Stay
    }
}

impl Screen for ContactShare {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.id = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Contact, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(s.share);
        let name = cx.sys.contact(self.id).unwrap_or_default().name;
        let mut y = 40;
        let mut words = s.share_too_long;
        if let Some(c) = cx.sys.contact_code(self.id) {
            y = draw_code(ui, &c.code);
            words = if c.with_note == Some(false) { s.share_no_note } else { s.share_how };
        }
        if UI_BOLD.width(&name) > 224 {
            ui.c.text_fit(8, y, 224, &name, &UI_BOLD, Ink::Black);
        } else {
            ui.c.text_centre(120, y, &name, &UI_BOLD, Ink::Black);
        }
        ui.c.paragraph(8, y + 16, 224, 13, words, &SMALL, Ink::Black);
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.right(s.save_to_card) { self.save_or_ask(cx) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.save_to_card, 'S', SHARE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(_) => return self.save_or_ask(cx),
            Message::Confirmed(id) if id == self.id => self.save(cx),
            _ => {}
        }
        Nav::Stay
    }
}

/// As large as it goes, with the white margin that readers want. Gives the height below it.
pub(super) fn draw_code(ui: &mut Ui<'_>, code: &hand_qr::Code<'_>) -> i32 {
    let side = code.side() as i32;
    let dot = (212 / (side + 6)).max(2);
    let (left, top) = ((240 - dot * side) / 2, 24 + 3 * dot);
    for j in 0..side {
        for i in 0..side {
            if code.is_black(i as usize, j as usize) {
                ui.c.fill(Rect::new(left + i * dot, top + j * dot, dot, dot), Ink::Black);
            }
        }
    }
    top + dot * (side + 3)
}

pub(super) fn hops_text(s: &crate::strings::Strings, hops: u8) -> Str<16> {
    match hops {
        0 => s.hops[0].into(),
        1 => s.hops[1].into(),
        n => text!("{n} {}", s.hops[2]),
    }
}

fn category_and_star(bar: &mut hand_ui::Bar<'_, '_>, cx: &mut Cx<'_>, id: u32, p: &Contact) {
    if bar.pop(&categories::name(cx, Record::Contact, p.category, cx.s.none)) {
        choose_category(cx, id, 0);
    }
    if bar.right(Button::only(&icons::STAR, cx.s.starred[usize::from(p.star)]).on(p.star)) {
        cx.sys.set_contact(id, &Contact { star: !p.star, ..*p });
    }
}

/// What the card and its editor have in common.
fn change(cx: &mut Cx<'_>, id: u32, m: Message) -> Nav {
    if private::is_shut(cx, Record::Contact, id) && matches!(m, Message::Command(_)) {
        return Nav::Go(Id::Pin, what::NOTES);
    }
    match m {
        Message::Command(2) => choose_category(cx, id, 0),
        Message::Command(3) => return private::switch(cx, Record::Contact, id),
        Message::Command(_) => {
            let name = cx.sys.contact(id).unwrap_or_default().name;
            ask_delete(cx, id, cx.s.delete_contact, name.get(..40).unwrap_or(&name));
        }
        Message::Confirmed(q) if q == id => {
            cx.sys.trash(Record::Contact, id);
            cx.toast_undo(cx.s.contact_deleted, Gone::Record(Record::Contact, id));
            return Nav::Back;
        }
        Message::Chosen(c) => return set_category(cx, id, 0, c),
        Message::Reply(Reply::Day(day)) => {
            let t = DateTime::at(Moment { day, minute: 0 });
            if let Some(p) = cx.sys.contact(id) {
                cx.sys.set_contact(id, &Contact { birthday: Some((t.month, t.day)), ..p });
            }
        }
        Message::Reply(Reply::NoDay) => {
            if let Some(p) = cx.sys.contact(id) {
                cx.sys.set_contact(id, &Contact { birthday: None, ..p });
            }
        }
        m => return private::answer(m).unwrap_or(Nav::Stay),
    }
    Nav::Stay
}

#[derive(Default)]
pub struct ContactEdit {
    id: u32,
    edits: [Edit; FIELDS.len()],
}

impl Screen for ContactEdit {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.id = arg;
        for (e, f) in self.edits.iter_mut().zip(FIELDS) {
            *e = cx.sys.text(f, arg).map_or(Edit::default(), |t| Edit::at_end(t.text()));
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if private::is_shut(cx, Record::Contact, self.id) {
            return private::shut_page(ui, cx);
        }
        ui.title_back(&private::title(cx, Record::Contact, self.id, s.edit_contact));
        let Some(p) = cx.sys.contact(self.id) else { return Nav::Stay };
        for (i, (f, e)) in FIELDS.iter().zip(&mut self.edits).enumerate() {
            let y = CONTENT.y + 6 + i as i32 * 32;
            ui.c.label(8, y + 9, 58, s.contact_fields[i], &SMALL_BOLD, Ink::Black);
            if i == 0 {
                ui.autofocus();
            }
            if let Some(buf) = cx.sys.text(*f, self.id) {
                ui.field(Rect::new(70, y, 162, 26), e, buf, "");
            }
        }
        let y = CONTENT.y + 6 + FIELDS.len() as i32 * 32;
        ui.c.label(8, y + 9, 58, s.birthday, &SMALL_BOLD, Ink::Black);
        let shown = p.birthday.map_or(s.none.into(), |b| birthday(cx, b));
        let mut nav = Nav::Stay;
        if ui.wide_popup(74, y + 9, 158, &shown) {
            let day = p.birthday.map_or(cx.first_day(), |(m, d)| day_number(2024, m, d));
            nav = Nav::Go(Id::PickDay, each_year(day));
        }
        let mut bar = ui.bar();
        if bar.left(s.done) {
            return Nav::Back;
        }
        if bar.left(Button::only(&icons::TRASH, s.delete)) {
            return change(cx, self.id, Message::Command(1));
        }
        category_and_star(&mut bar, cx, self.id, &p);
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.delete_contact, 'T', 1).group().item(cx.s.category, 'K', 2).item(cx.s.private, 'P', 3);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        change(cx, self.id, m)
    }
}
