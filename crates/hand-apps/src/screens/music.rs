//! `70-music`, `70b-library` and `70c-queue`.

use super::Id;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Nav, Resume, Screen};
use crate::services::PlayerKey;
use crate::strings::span;
use hand_ui::font::{HEAD, SMALL, UI};
use hand_ui::tokens::layout::{ROW, ROW_COMPACT};
use hand_ui::{
    Button, CONTENT, Gesture, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_progress, draw_row, icons, text,
};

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
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.music);
        let Some(t) = cx.sys.track() else {
            let go = ui.empty(&icons::APP_MUSIC, s.nothing_plays, s.nothing_plays_why, Some(s.library));
            return if go { Nav::Go(Id::Library, 0) } else { Nav::Stay };
        };
        cover(ui);
        ui.c.text_centre(120, 166, HEAD.fit(&t.title, 224).0, &HEAD, Ink::Black);
        ui.c.text_centre(120, 188, UI.fit(&t.artist, 224).0, &UI, Ink::Black);
        let line: Str<128> = text!("{} · {} {} {} · {}", t.album, t.place, s.of, t.of, t.format);
        ui.c.text_centre(120, 205, SMALL.fit(&line, 224).0, &SMALL, Ink::Black);
        let line = Rect::new(8, 224, 224, 8);
        draw_progress(&mut ui.c, line, t.at as i32, t.length as i32);
        ui.c.text(8, 237, &span(t.at), &SMALL, Ink::Black);
        ui.c.text_right(232, 237, &text!("−{}", span(t.length.saturating_sub(t.at))) as &Str<20>, &SMALL, Ink::Black);
        if !t.paused {
            ui.wake_at(ui.now + 1000);
        }
        if let Some(Gesture::Tap(p) | Gesture::Drag { at: p, .. }) = ui.gesture(Rect::new(0, 214, 240, 34)) {
            ui.take();
            let to = i64::from(t.length) * i64::from((p.x - 8).clamp(0, 224)) / 224;
            cx.sys.player_key(PlayerKey::Seek(to as u32));
        }
        let play = if t.paused { &icons::PLAY } else { &icons::PAUSE };
        let keys = [PlayerKey::Previous, PlayerKey::Toggle, PlayerKey::Next];
        for (i, (k, im)) in keys.into_iter().zip([&icons::PREV, play, &icons::NEXT]).enumerate() {
            let r = Rect::new(38 + i as i32 * 56, 250, 52, 30);
            if i == 1 {
                ui.autofocus();
            }
            if ui.button(r, Button::only(im).on(i == 1)) || (i == 1 && ui.key(Key::Char(' '))) {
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
        if bar.right(Button::only(&icons::REPEAT).on(t.repeat)) {
            cx.sys.player_key(PlayerKey::Repeat);
        }
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.track().map_or(Str::new(), |t| t.title.as_str().into())
    }
}

#[derive(Default)]
pub struct Library {
    list: ListState,
}

impl Screen for Library {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.library);
        let count = cx.sys.albums();
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(a) = cx.sys.album(i) else { return };
            let n: Str<8> = text!("{}", a.tracks);
            draw_row(c, r, &Row::new(&a.title).second(&a.artist).value(&n).bold(), on);
        });
        let mut bar = ui.bar();
        let play = bar.left(Button::new(s.play).icon(&icons::PLAY)) || matches!(event, Some(ListEvent::Open(_)));
        let shuffle = bar.left(s.shuffle);
        if bar.pop(s.albums) {
            cx.toast(s.not_yet);
        }
        if (play || shuffle) && count > 0 {
            cx.sys.play_album(self.list.sel(), shuffle);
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
        if bar.right(Button::only(&icons::REPEAT).on(track.repeat)) {
            cx.sys.player_key(PlayerKey::Repeat);
        }
        Nav::Stay
    }
}
