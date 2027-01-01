//! `70-music`, and the library with its lists: `70b-library` to
//! `70j-sorting`.

use super::Id;
use super::parts::{choose, restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{Again, Collection, Lyrics, PlayerKey, Shelf};
use crate::strings::span;
use hand_ui::font::{HEAD, SMALL, UI};
use hand_ui::tokens::layout::{ROW, ROW_COMPACT};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dir, Gesture, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_progress,
    draw_row, icons, text,
};

/// Menu items. The letters are the same in all screens here.
const SHUFFLE: u16 = 0;
const SONGS: u16 = 1;
const LOOK: u16 = 2;
const STOP: u16 = 3;
const TO_LIST: u16 = 4;
const LYRICS: u16 = 5;
const SPEED: u16 = 6;

/// What one can choose, in percent of the song's own speed.
const SPEEDS: [u16; 8] = [50, 75, 90, 100, 110, 125, 150, 200];

/// "1.25×"
fn times(percent: u16) -> Str<8> {
    let (whole, rest) = (percent / 100, percent % 100);
    match (rest, rest % 10) {
        (0, _) => text!("{whole}×"),
        (_, 0) => text!("{whole}.{}×", rest / 10),
        _ => text!("{whole}.{rest:02}×"),
    }
}

/// Says why something did not play, once.
pub fn say_trouble(cx: &mut Cx<'_>) {
    let Some((what, name)) = cx.sys.music_trouble() else { return };
    let why = cx.s.music_faults[what as usize];
    if name.is_empty() {
        cx.toast(why);
    } else {
        cx.toast(&text!("{name}: {why}") as &Str<96>);
    }
}

/// The button for what comes after the last song.
fn repeat(cx: &mut Cx<'_>) {
    cx.sys.player_key(PlayerKey::Repeat);
    if let Some(t) = cx.sys.track() {
        cx.toast(cx.s.songs_again[t.again as usize]);
    }
}

fn shuffle_item(cx: &Cx<'_>, m: &mut Menu) {
    if cx.sys.track().is_some() {
        m.item(if cx.sys.shuffled() { cx.s.in_order } else { cx.s.shuffle }, 'S', SHUFFLE);
    }
}

/// What the screens of the player do with messages.
fn answer(cx: &mut Cx<'_>, m: Message) {
    match m {
        Message::Command(SHUFFLE) => {
            let on = !cx.sys.shuffled();
            cx.sys.set_shuffle(on);
        }
        Message::Notice(_) => say_trouble(cx),
        _ => {}
    }
}

#[derive(Default)]
pub struct Music;

/// A record, for tracks without a picture.
fn cover(ui: &mut Ui<'_>) {
    ui.c.frame(Rect::new(60, 34, 120, 120), 2, Ink::Black);
    for i in (1..=8).rev() {
        let r = i * 7;
        let ink = if i % 2 == 0 { Ink::Black } else { Ink::White };
        ui.c.disc(Rect::new(120 - r, 94 - r, 2 * r + 1, 2 * r + 1), ink);
    }
}

impl Screen for Music {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        say_trouble(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.music);
        let Some(t) = cx.sys.track() else {
            if cx.sys.collection() == Collection::NoCard {
                ui.empty(&icons::CARD_64, s.no_card, s.no_music_card, None);
                return Nav::Stay;
            }
            let go = ui.empty(&icons::APP_MUSIC, s.nothing_plays, s.nothing_plays_why, Some(s.library));
            return if go { Nav::Go(Id::Library, 0) } else { Nav::Stay };
        };
        cover(ui);
        ui.c.text_centre(120, 166, HEAD.fit(&t.title, 224).0, &HEAD, Ink::Black);
        ui.c.label_centre(120, 188, 232, UI.fit(&t.artist, 224).0, &UI, Ink::Black);
        let line: Str<128> = text!("{} · {} {} {} · {}", t.album, t.place, s.of, t.of, t.format);
        ui.c.label_centre(120, 205, 232, SMALL.fit(&line, 224).0, &SMALL, Ink::Black);
        let line = Rect::new(8, 224, 224, 8);
        draw_progress(&mut ui.c, line, t.at as i32, t.length as i32);
        ui.c.label(8, 237, 224, &span(t.at), &SMALL, Ink::Black);
        ui.c.label_right(
            232,
            237,
            224,
            &text!("−{}", span(t.length.saturating_sub(t.at))) as &Str<20>,
            &SMALL,
            Ink::Black,
        );
        let speed = cx.sys.speed();
        if speed != 100 {
            ui.c.label_centre(120, 237, 60, &times(speed), &SMALL, Ink::Black);
        }
        if !t.paused {
            ui.wake_at(ui.now + 1000);
        }
        if let Some(Gesture::Tap(p) | Gesture::Drag { at: p, .. }) = ui.gesture(Rect::new(0, 214, 240, 34)) {
            ui.take();
            let to = i64::from(t.length) * i64::from((p.x - 8).clamp(0, 224)) / 224;
            cx.sys.player_key(PlayerKey::Seek(to as u32));
        }
        let play = if t.paused { (&icons::PLAY, cx.s.play) } else { (&icons::PAUSE, cx.s.pause) };
        let keys = [PlayerKey::Previous, PlayerKey::Toggle, PlayerKey::Next];
        let looks = [(&icons::PREV, cx.s.previous), play, (&icons::NEXT, cx.s.next)];
        for (i, (k, (im, name))) in keys.into_iter().zip(looks).enumerate() {
            let r = Rect::new(38 + i as i32 * 56, 250, 52, 30);
            if i == 1 {
                ui.autofocus();
            }
            if ui.button(r, Button::only(im, name).on(i == 1)) || (i == 1 && ui.key(Key::Char(' '))) {
                cx.sys.player_key(k);
            }
        }
        let mut bar = ui.bar();
        if bar.left(s.library) {
            return Nav::Go(Id::Library, 0);
        }
        if bar.left(s.queue) {
            return Nav::Go(Id::Queue, 0);
        }
        if bar.right(Button::only(&icons::REPEAT, cx.s.songs_again[t.again as usize]).on(t.again != Again::Off)) {
            repeat(cx);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        shuffle_item(cx, m);
        if cx.sys.track().is_some() {
            m.item(cx.s.add_to_playlist, 'P', TO_LIST).item(cx.s.lyrics, 'L', LYRICS);
            m.item(cx.s.play_speed, 'V', SPEED);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(TO_LIST) {
            return to_playlist(cx, None);
        }
        if m == Message::Command(LYRICS) {
            return Nav::Go(Id::Lyrics, 0);
        }
        if m == Message::Command(SPEED) {
            let now = cx.sys.speed();
            choose(cx, 0, SPEEDS.map(times), SPEEDS.iter().position(|s| *s == now));
        }
        if let Message::Chosen(i) = m
            && let Some(speed) = SPEEDS.get(usize::from(i))
        {
            cx.sys.set_speed(*speed);
        }
        answer(cx, m);
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.track().map_or(Str::new(), |t| t.title.as_str().into())
    }
}

/// One line of a list that has only names, two of the others.
fn height(shelf: Shelf) -> i32 {
    if matches!(shelf, Shelf::SongsOf(_) | Shelf::Playlists) { ROW_COMPACT } else { ROW }
}

/// The rows of a list; true if one was opened.
fn rows(ui: &mut Ui<'_>, cx: &Cx<'_>, shelf: Shelf, count: usize, list: &mut ListState) -> bool {
    let s = cx.s;
    let event = ui.autofocus().list(CONTENT, height(shelf), count, list, |c, r, i, on| {
        let Some(l) = cx.sys.shelf_row(shelf, i) else { return };
        let row = Row::new(&l.title);
        match shelf {
            Shelf::Playlists => draw_row(c, r, &row, on),
            Shelf::Artists => {
                draw_row(c, r, &row.second(&s.count(l.count as usize, s.songs)).chevron().bold(), on);
            }
            Shelf::Albums | Shelf::AlbumsOf(_) => {
                draw_row(c, r, &row.second(&l.second).value(&text!("{}", l.count) as &Str<8>).bold(), on);
            }
            Shelf::Songs => draw_row(c, r, &row.second(&l.second).value(&span(l.count)).bold(), on),
            Shelf::SongsOf(_) => draw_row(c, r, &row.value(&span(l.count)), on),
        }
    });
    matches!(event, Some(ListEvent::Open(_)))
}

/// Why there are no rows. True if its button was used.
fn no_rows(ui: &mut Ui<'_>, cx: &Cx<'_>, shelf: Shelf, state: Collection, is_known: bool) -> bool {
    let s = cx.s;
    let music = &icons::APP_MUSIC;
    match state {
        Collection::NoCard => ui.empty(&icons::CARD_64, s.no_card, s.no_music_card, None),
        _ if is_known && shelf == Shelf::Playlists => ui.empty(music, s.no_playlists, s.no_playlists_why, None),
        Collection::Looking(n) => {
            // The button stands where it does while the lists are sorted.
            ui.empty(music, s.looking_for_music, &s.count(n as usize, s.songs_found), None);
            stop_button(ui, s.stop)
        }
        Collection::Sorting(percent) => {
            ui.empty(music, s.sorting_music, &text!("{percent} %") as &Str<8>, None);
            draw_progress(&mut ui.c, Rect::new(40, 190, 160, 9), percent.into(), 100);
            stop_button(ui, s.stop)
        }
        Collection::Stopped => ui.empty(music, s.look_stopped, s.look_stopped_why, Some(s.look_go_on)),
        Collection::Failed => ui.empty(&icons::ALERT, s.library_failed, s.library_failed_why, Some(s.music_again)),
        Collection::Ready if is_known => ui.empty(music, s.no_music, s.no_music_why, Some(s.music_again)),
        // It comes in a moment.
        Collection::Ready => false,
    }
}

fn stop_button(ui: &mut Ui<'_>, name: &str) -> bool {
    let w = (UI.width(name) + 34).max(90);
    ui.button(Rect::new(120 - w / 2, 212, w, 30), Button::new(name).enter())
}

/// A list of the library with what can be done with it. The argument `views`
/// is the place of the present one of them, if there is a choice.
fn view_shelf(ui: &mut Ui<'_>, cx: &mut Cx<'_>, shelf: Shelf, list: &mut ListState, views: Option<usize>) -> Nav {
    let s = cx.s;
    let known = cx.sys.shelf(shelf);
    let count = known.unwrap_or(0);
    let state = cx.sys.collection();
    let mut open = false;
    if count > 0 {
        open = rows(ui, cx, shelf, count, list);
    } else if no_rows(ui, cx, shelf, state, known.is_some()) {
        cx.sys.find_music(!matches!(state, Collection::Looking(_) | Collection::Sorting(_)));
    }
    let able = |b: Button<'static>| if count > 0 { b } else { b.disabled(s.music_faults[7]) };
    let mut bar = ui.bar();
    let mut play = bar.left(able(Button::new(s.play).icon(&icons::PLAY)));
    let shuffle = shelf != Shelf::Playlists && bar.left(able(Button::new(s.shuffle)));
    if let Some(on) = views
        && bar.pop(s.shelves[on])
    {
        choose(cx, 0, s.shelves, views);
    }
    if open {
        match cx.sys.shelf_row(shelf, list.sel()).and_then(|r| r.opens) {
            Some(to @ Shelf::AlbumsOf(_)) => return Nav::Go(Id::Shelf, pack(to)),
            _ => play = true,
        }
    }
    if (play || shuffle) && count > 0 {
        cx.sys.play_shelf(shelf, list.sel(), shuffle);
        return if views.is_some() { Nav::Back } else { Nav::Replace(Id::Music, 0) };
    }
    Nav::Stay
}

fn shelf_menu(cx: &Cx<'_>, m: &mut Menu, shelf: Shelf) {
    let s = cx.s;
    if matches!(shelf, Shelf::Albums | Shelf::AlbumsOf(_)) && cx.sys.shelf(shelf).is_some_and(|n| n > 0) {
        m.item(s.shelves[2], 'O', SONGS).group();
    }
    if matches!(shelf, Shelf::Songs | Shelf::SongsOf(_)) && cx.sys.shelf(shelf).is_some_and(|n| n > 0) {
        m.item(s.add_to_playlist, 'P', TO_LIST).group();
    }
    match cx.sys.collection() {
        Collection::NoCard => {}
        Collection::Looking(_) | Collection::Sorting(_) => {
            m.item(s.stop_looking, 'R', STOP);
        }
        _ => {
            m.item(s.music_again, 'R', LOOK);
        }
    }
}

fn shelf_message(cx: &mut Cx<'_>, m: Message, shelf: Shelf, list: &ListState) -> Nav {
    match m {
        Message::Command(SONGS) => {
            if let Some(to) = cx.sys.shelf_row(shelf, list.sel()).and_then(|r| r.opens) {
                return Nav::Go(Id::Shelf, pack(to));
            }
        }
        Message::Command(TO_LIST) => return to_playlist(cx, Some((shelf, list.sel()))),
        Message::Command(c @ (LOOK | STOP)) => {
            cx.sys.find_music(c == LOOK);
            if c == LOOK {
                cx.toast(cx.s.looking_for_music);
            }
        }
        Message::Notice(_) => say_trouble(cx),
        _ => {}
    }
    Nav::Stay
}

const VIEWS: [Shelf; 4] = [Shelf::Albums, Shelf::Artists, Shelf::Songs, Shelf::Playlists];

#[derive(Default)]
pub struct Library {
    /// One of [`VIEWS`].
    view: usize,
    list: ListState,
}

impl Library {
    fn shelf(&self) -> Shelf {
        VIEWS.get(self.view).copied().unwrap_or_default()
    }
}

impl Screen for Library {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title_back(cx.s.library);
        view_shelf(ui, cx, self.shelf(), &mut self.list, Some(self.view))
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        shelf_menu(cx, m, self.shelf());
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            (self.view, self.list) = (usize::from(i).min(VIEWS.len() - 1), ListState::new());
        }
        shelf_message(cx, m, self.shelf(), &self.list)
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.view as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.view) = (restore_list(r), (r.0[2] as usize).min(VIEWS.len() - 1));
    }
}

/// In the argument of [`Id::Shelf`]: songs, not albums.
const OF_ALBUM: u32 = 1 << 31;

fn pack(s: Shelf) -> u32 {
    match s {
        Shelf::SongsOf(i) => i | OF_ALBUM,
        Shelf::AlbumsOf(i) => i,
        _ => 0,
    }
}

/// The albums of an artist, or the songs of an album.
#[derive(Default)]
pub struct Shelves {
    shelf: Shelf,
    list: ListState,
}

impl Screen for Shelves {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        let i = arg & !OF_ALBUM;
        self.shelf = if arg == i { Shelf::AlbumsOf(i) } else { Shelf::SongsOf(i) };
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let name = cx.sys.shelf_name(self.shelf);
        ui.title_back(if name.is_empty() { cx.s.library } else { &name });
        view_shelf(ui, cx, self.shelf, &mut self.list, None)
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        shelf_menu(cx, m, self.shelf);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        shelf_message(cx, m, self.shelf, &self.list)
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.shelf_name(self.shelf).as_str().into()
    }
}

#[derive(Default)]
pub struct Queue {
    list: ListState,
}

impl Screen for Queue {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.list = ListState::at(cx.sys.track().map_or(0, |t| usize::from(t.place.max(1)) - 1));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.queue);
        let track = cx.sys.track().unwrap_or_default();
        let count = usize::from(track.of);
        let event = ui.autofocus().list(CONTENT, ROW_COMPACT, count, &mut self.list, |c, r, i, on| {
            let Some(name) = cx.sys.queued(i) else { return };
            let n: Str<8> = text!("{}", i + 1);
            draw_row(c, r, &Row::new(&name).value(&n), on);
        });
        if let Some(ListEvent::Open(i)) = event {
            cx.sys.play_queued(i);
            return Nav::Back;
        }
        let mut bar = ui.bar();
        if bar.left(s.library) {
            return Nav::Replace(Id::Library, 0);
        }
        if bar.right(Button::only(&icons::REPEAT, cx.s.songs_again[track.again as usize]).on(track.again != Again::Off))
        {
            repeat(cx);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        shuffle_item(cx, m);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        answer(cx, m);
        Nav::Stay
    }
}

/// Asks for the playlist that this song goes into.
fn to_playlist(cx: &mut Cx<'_>, song: Option<(Shelf, usize)>) -> Nav {
    cx.sys.pick_song(song);
    Nav::Go(Id::ToPlaylist, 0)
}

/// The playlists of the card, and above them a new one. More of them may be
/// found while it is open; they come in at the end.
#[derive(Default)]
pub struct ToPlaylist {
    list: ListState,
}

impl Screen for ToPlaylist {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.add_song);
        let count = 1 + cx.sys.shelf(Shelf::Playlists).unwrap_or(0);
        let event = ui.autofocus().list(CONTENT, ROW_COMPACT, count, &mut self.list, |c, r, i, on| {
            let Some(i) = i.checked_sub(1) else {
                return draw_row(c, r, &Row::new(s.new_playlist).icon(&icons::ADD), on);
            };
            if let Some(l) = cx.sys.shelf_row(Shelf::Playlists, i) {
                draw_row(c, r, &Row::new(&l.title).icon(&icons::FILE), on);
            }
        });
        if let Some(ListEvent::Open(i)) = event {
            cx.sys.add_to_playlist(i.checked_sub(1));
            return Nav::Back;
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

/// The glass needs a moment: so many milliseconds before its time a line is
/// marked.
const AHEAD: u32 = 300;

/// The words of the song that plays. They stand still while they are sung, only
/// the mark goes from line to line; the page turns at its last line.
#[derive(Default)]
pub struct Words {
    /// The first lines of the pages that were turned, as each has as many lines
    /// as have room; so many of them.
    pages: [u16; 24],
    turned: usize,
}

impl Words {
    /// Draws what has room, and says how many lines that are.
    fn page(ui: &mut Ui<'_>, cx: &Cx<'_>, lines: usize, sung: Option<usize>) -> usize {
        let font = ui.c.face(&UI);
        let step = font.cap + 9;
        let mut y = CONTENT.y + 8;
        for i in 0..lines {
            let Some((_, text)) = cx.sys.lyric(i) else { return i };
            let high = font.lines(&text, 222).count().max(1) as i32 * step;
            // One that is longer than the page is cut, or it would never come.
            if y + high > BAR_TOP && i > 0 {
                return i;
            }
            if sung == Some(i) && !text.is_empty() {
                ui.c.fill(Rect::new(2, y - 3, 4, high - 2), Ink::Black);
            }
            for (k, l) in font.lines(&text, 222).enumerate() {
                let y = y + k as i32 * step;
                if y + font.cap < BAR_TOP {
                    ui.c.text(10, y, l, font, Ink::Black);
                }
            }
            y += high;
        }
        lines
    }

    fn timed(ui: &mut Ui<'_>, cx: &mut Cx<'_>, (at, lines, next, before): (u32, usize, Option<u32>, bool)) {
        let at = at + AHEAD;
        let begins = |cx: &Cx<'_>, i| cx.sys.lyric(i).map(|l| l.0);
        let sung = (0..lines).take_while(|i| begins(cx, *i).is_some_and(|t| t <= at)).count().checked_sub(1);
        let shown = Self::page(ui, cx, lines, sung);
        let end = sung.filter(|i| *i > 0 && i + 1 >= shown && (i + 1 < lines || next.is_some()));
        if let Some(t) = end.and_then(|i| begins(cx, i)) {
            cx.sys.turn_lyrics(t);
        } else if next.is_some_and(|t| t <= at) || (sung.is_none() && before) {
            cx.sys.turn_lyrics(at);
        }
        let soon = begins(cx, sung.map_or(0, |i| i + 1)).or(next);
        if let Some(t) = soon.filter(|_| cx.sys.track().is_some_and(|t| !t.paused)) {
            ui.wake_at(ui.now + u64::from(t.saturating_sub(at)).max(50));
        }
    }

    /// Without times the owner turns the pages, as in a book.
    fn plain(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, (first, lines, of): (u32, usize, u32)) {
        let shown = Self::page(ui, cx, lines, None).max(1) as u32;
        let mut by = match ui.press().map(|p| p.key) {
            Some(Key::Right | Key::Down | Key::PageDown) => 1,
            Some(Key::Left | Key::Up | Key::PageUp) => -1,
            _ => 0,
        };
        match ui.gesture(CONTENT) {
            Some(Gesture::Tap(p)) => by = if p.x < 80 { -1 } else { 1 },
            Some(Gesture::Drop { swipe: Some(Dir::Left | Dir::Up), .. }) => by = 1,
            Some(Gesture::Drop { swipe: Some(Dir::Right | Dir::Down), .. }) => by = -1,
            _ => {}
        }
        if by != 0 {
            ui.take();
        }
        if first == 0 {
            self.turned = 0;
        }
        if by > 0 && first + shown < of {
            if let Some(p) = self.pages.get_mut(self.turned) {
                (*p, self.turned) = (first as u16, self.turned + 1);
            }
            cx.sys.turn_lyrics(first + shown);
        } else if by < 0 && first > 0 {
            self.turned = self.turned.saturating_sub(1);
            let to = self.pages.get(self.turned).map(|p| u32::from(*p)).filter(|p| *p < first);
            cx.sys.turn_lyrics(to.unwrap_or(first.saturating_sub(shown)));
        }
    }
}

impl Screen for Words {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(t) = cx.sys.track() else {
            ui.title_back(s.lyrics);
            ui.empty(&icons::APP_MUSIC, s.nothing_plays, s.nothing_plays_why, None);
            return Nav::Stay;
        };
        ui.title_back(&t.title);
        match cx.sys.lyrics() {
            // They come in a moment.
            Lyrics::Looking => {}
            Lyrics::None => {
                ui.empty(&icons::APP_MUSIC, s.no_lyrics, s.no_lyrics_why, None);
            }
            Lyrics::Timed { at, lines, next, before } => Self::timed(ui, cx, (at, lines, next, before)),
            Lyrics::Plain { first, lines, of } => self.plain(ui, cx, (first, lines, of)),
        }
        let (icon, name) = if t.paused { (&icons::PLAY, s.play) } else { (&icons::PAUSE, s.pause) };
        if ui.bar().left(Button::new(name).icon(icon)) || ui.key(Key::Char(' ')) {
            cx.sys.player_key(PlayerKey::Toggle);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        answer(cx, m);
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.track().map_or(Str::new(), |t| t.title.as_str().into())
    }
}
