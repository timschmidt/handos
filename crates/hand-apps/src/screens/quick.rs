//! `04-quick-panel`: radios, light and volume, one gesture from anywhere.

use super::parts::{light_name, set_level};
use crate::screen::{Cx, Nav, Screen};
use crate::services::{Action, Feature, Flag, Level, Part, Radio};
use hand_ui::font::{SMALL, UI};
use hand_ui::{BAR_TOP, Button, CONTENT, Dir, Image, Ink, Key, Rect, SCREEN, Str, Ui, icons};

/// Height of the sheet with both sliders.
const FULL: i32 = 216;

#[derive(Clone, Copy)]
enum Tile {
    Radio(Radio),
    Flag(Flag),
}

#[derive(Default)]
pub struct QuickPanel;

fn tile(ui: &mut Ui<'_>, r: Rect, im: &Image, name: &str, state: &str, on: bool) -> bool {
    let hit = ui.target_in(r, r);
    if hit.focused && ui.focus_shown() {
        ui.c.round_frame(r.inset(-2), 7, 2, Ink::Black);
    }
    let (ink, paper) = if on { (Ink::White, Ink::Black) } else { (Ink::Black, Ink::White) };
    ui.c.card(r, 5, 1, Ink::Black, paper);
    ui.c.image(r.x + 8, r.y + 7, im, ink);
    ui.c.label(r.x + 8, r.y + 24, 64, name, &UI, ink);
    let low = i32::from(ui.c.is_large());
    ui.c.label(r.x + 8, r.y + 38 + low, 64, state, &SMALL, ink);
    hit.clicked || (hit.focused && ui.key(Key::Char(' ')))
}

fn level(ui: &mut Ui<'_>, cx: &mut Cx<'_>, y: &mut i32, name: &str, l: Level) {
    ui.c.label(8, *y, 90, name, &UI, Ink::Black);
    let mut v = cx.sys.level(l);
    if ui.slider(100, *y - 3, 130, &mut v, 100) {
        set_level(cx, l, v);
    }
    *y += 26;
}

fn works(cx: &Cx<'_>, r: Radio) -> bool {
    cx.sys.radio(r).on.is_some()
}

/// The height of a row of tiles that is not there: with less than two radios
/// all of them are in one.
fn missing_row(cx: &Cx<'_>) -> i32 {
    let radios = [Radio::Wifi, Radio::Bluetooth, Radio::Mesh, Radio::Gps].iter().filter(|r| works(cx, **r)).count();
    if radios < 2 { 58 } else { 0 }
}

impl QuickPanel {
    fn sheet(ui: &mut Ui<'_>, cx: &mut Cx<'_>, h: i32) -> Nav {
        let s = cx.s;
        ui.c.fill(Rect::new(0, CONTENT.y, SCREEN.w, h), Ink::White);
        // One that nothing works has no tile. The telephone has none anywhere:
        // switching it on is a question of its own.
        let radio = [
            (Radio::Wifi, &icons::STATUS_WIFI, s.wifi),
            (Radio::Bluetooth, &icons::STATUS_BLUETOOTH, s.bluetooth),
            (Radio::Mesh, &icons::STATUS_MESH, s.mesh),
            (Radio::Gps, &icons::STATUS_GPS, s.gps),
        ];
        let flag = [(Flag::Night, &icons::STATUS_NIGHT, s.night), (Flag::Silent, &icons::STATUS_MUTE, s.silent)];
        let there = radio.map(|r| works(cx, r.0));
        let radio = radio.into_iter().zip(there).filter(|r| r.1).map(|r| r.0);
        let tiles = radio.map(|(r, i, n)| (Tile::Radio(r), i, n));
        let tiles = tiles.chain(flag.map(|(f, i, n)| (Tile::Flag(f), i, n)));
        for (i, (what, im, name)) in tiles.enumerate() {
            let i = i as i32;
            let r = Rect::new(6 + i % 3 * 77, CONTENT.y + 8 + i / 3 * 58, 74, 52);
            let (on, state): (bool, Str<16>) = match what {
                Tile::Radio(r) => {
                    let st = cx.sys.radio(r);
                    (st.on == Some(true), st.short)
                }
                Tile::Flag(f) => {
                    let on = cx.sys.flag(f);
                    (on, if on { s.on } else { s.off }.into())
                }
            };
            if tile(ui, r, im, name, &state, on) {
                match what {
                    Tile::Radio(r) => super::radios::set_radio(cx, r, !on),
                    Tile::Flag(f) => cx.sys.set_flag(f, !on),
                }
            }
        }
        let mut y = CONTENT.y + 130 - missing_row(cx);
        // A control whose hardware is missing is left out.
        if let Some(name) = light_name(cx) {
            level(ui, cx, &mut y, name, Level::ScreenLight);
        }
        if cx.sys.has(Part::Audio) {
            level(ui, cx, &mut y, s.volume, Level::Volume);
        }
        y -= 6;
        ui.c.hline(0, y, SCREEN.w);
        let mut nav = Nav::Stay;
        if ui.button(Rect::new(6, y + 7, 72, 26), Button::new(s.lock).icon(&icons::LOCK)) {
            cx.lock();
        }
        if ui.button(Rect::new(83, y + 7, 74, 26), s.clean) {
            cx.sys.act(Action::Clean);
            nav = Nav::Back;
        }
        if cx.sys.built(Feature::Act(Action::Sleep)) && ui.button(Rect::new(162, y + 7, 72, 26), s.sleep) {
            cx.sys.act(Action::Sleep);
            cx.lock();
        }
        ui.c.fill(Rect::new(0, CONTENT.y + h - 1, SCREEN.w, 2), Ink::Black);
        nav
    }
}

impl Screen for QuickPanel {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let missing = i32::from(light_name(cx).is_none()) + i32::from(!cx.sys.has(Part::Audio));
        let h = FULL - 26 * missing - missing_row(cx);
        ui.c.fade(Rect::new(0, CONTENT.y, SCREEN.w, SCREEN.h - CONTENT.y));
        let lag = cx.slide(ui, h);
        let there = Rect::new(0, CONTENT.y, SCREEN.w, h + 1 - lag);
        let nav = ui.clipped(there, |ui| Self::sheet(ui, cx, h));
        // Outside the sheet a tap closes it, and so does a movement up.
        let below = Rect::new(0, CONTENT.y + h, SCREEN.w, BAR_TOP);
        let title = Rect::new(0, 0, SCREEN.w, CONTENT.y);
        let up = ui.swipe(SCREEN) == Some(Dir::Up);
        if up || ui.touched(below).clicked || ui.touched(title).clicked { Nav::Back } else { nav }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
