//! The widgets, pixel for pixel, against the packet's component sheet
//! `design/sheets/components.png` (drawn at twice the size).
use hand_ui::*;
use std::fs::File;

/// A picture of any size, black where a bit is set.
struct Sheet {
    w: i32,
    h: i32,
    px: Vec<bool>,
}

impl Sheet {
    fn load(name: &str) -> Self {
        let path = format!("{}/../../design/{name}", env!("CARGO_MANIFEST_DIR"));
        let mut d = png::Decoder::new(std::io::BufReader::new(File::open(path).unwrap()));
        d.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = d.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let i = r.next_frame(&mut buf).unwrap();
        let (w, h, n) = (i.width as usize, i.height as usize, i.color_type.samples());
        let px = (0..w * h / 4).map(|k| buf[(k / (w / 2) * 2 * w + k % (w / 2) * 2) * n] < 128).collect();
        Self { w: w as i32 / 2, h: h as i32 / 2, px }
    }

    fn blank(w: i32, h: i32) -> Self {
        Self { w, h, px: vec![false; (w * h) as usize] }
    }

    fn at(&self, x: i32, y: i32) -> bool {
        self.px[(y * self.w + x) as usize]
    }

    /// The pixels of `r` that differ from `o`, for a readable failure.
    fn diff(&self, o: &Sheet, r: Rect) -> Vec<(i32, i32)> {
        let cells = (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| (x, y)));
        cells.filter(|&(x, y)| self.at(x, y) != o.at(x, y)).collect()
    }
}

impl Surface for Sheet {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }
    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        for i in (0..32).filter(|i| mask << i >> 31 != 0) {
            self.px[(y * self.w + x + i) as usize] = black << i >> 31 != 0;
        }
    }
    fn read(&self, x: i32, y: i32) -> u32 {
        (0..32).filter(|i| (0..self.w).contains(&(x + i))).fold(0, |v, i| v | u32::from(self.at(x + i, y)) << (31 - i))
    }
}

/// Draws one part of the sheet with `f` and compares the area `r`.
fn check(name: &str, r: Rect, f: impl Fn(&mut Ui<'_>)) {
    let want = Sheet::load("sheets/components.png");
    let mut got = Sheet::blank(want.w, want.h);
    let (mut st, status) = (UiState::default(), Status::default());
    // The second pass knows who has the focus.
    for _ in 0..2 {
        let mut ui = Ui::draw(&mut st, &status, &mut got, 10_000);
        f(&mut ui);
        ui.finish();
    }
    let d = got.diff(&want, r);
    assert!(d.is_empty(), "{name}: {} pixels differ, first {:?}", d.len(), &d[..d.len().min(12)]);
}

// Positions are those of `component_sheet` in design/tools/sheets.py.
const Y: i32 = 86;

#[test]
fn buttons() {
    check("plain", Rect::new(10, Y - 4, 80, 34), |ui| _ = ui.button(Rect::new(14, Y, 70, 26), "Button"));
    check("default", Rect::new(94, Y - 4, 80, 34), |ui| {
        ui.button(Rect::new(98, Y, 70, 26), Button::new("Default").enter());
    });
    check("pressed", Rect::new(178, Y - 4, 80, 34), |ui| {
        ui.button(Rect::new(182, Y, 70, 26), Button::new("Pressed").on(true));
    });
    check("disabled", Rect::new(296, Y - 4, 80, 34), |ui| {
        ui.button(Rect::new(300, Y, 70, 26), Button::new("Disabled").disabled("why"));
    });
    check("icon", Rect::new(380, Y - 4, 80, 34), |ui| {
        ui.button(Rect::new(384, Y, 70, 26), Button::new("Icon").icon(&icons::ADD));
    });
    check("only an icon", Rect::new(464, Y - 4, 40, 34), |ui| {
        ui.button(Rect::new(468, Y, 32, 26), Button::only(&icons::FIND, "Find"));
    });
}

#[test]
fn fields() {
    let y = Y + 60;
    check("focus", Rect::new(12, y - 2, 160, 28), |ui| {
        let mut s = Str::<32>::from("Field with focus");
        ui.autofocus().field(Rect::new(14, y, 154, 24), &mut Edit::at_end(&s.clone()), &mut s, "");
    });
    check("no focus", Rect::new(180, y - 2, 110, 28), |ui| {
        ui.field(Rect::new(182, y, 104, 24), &mut Edit::default(), &mut Str::<32>::from("Field"), "");
    });
    check("hint", Rect::new(298, y - 2, 110, 28), |ui| {
        ui.field(Rect::new(300, y, 104, 24), &mut Edit::default(), &mut Str::<32>::new(), "Hint");
    });
    check("pop-up", Rect::new(412, y - 2, 140, 28), |ui| _ = ui.popup(420, y + 8, "Pop-up trigger"));
}

#[test]
fn small_controls() {
    let y = Y + 102;
    check("row of controls", Rect::new(10, y - 4, 500, 24), |ui| {
        let c = &mut ui.c;
        draw_check(c, 14, y, false, Ink::Black);
        draw_check(c, 34, y, true, Ink::Black);
        draw_radio(c, 64, y, false, Ink::Black);
        draw_radio(c, 84, y, true, Ink::Black);
        draw_switch(c, 116, y, false, Ink::Black);
        draw_switch(c, 152, y, true, Ink::Black);
        ui.slider(200, y - 1, 120, &mut 40, 100);
        draw_progress(&mut ui.c, Rect::new(340, y + 2, 120, 8), 6, 10);
        draw_keycap(&mut ui.c, 480, y, "S", Ink::Black);
    });
}

#[test]
fn rows() {
    let y = Y + 132;
    let row = Row::new("Row, 33 px").second("Second line").icon(&icons::FILE).chevron();
    let focus = Row::new("Row in focus").second("Second line").icon(&icons::FILE).chevron();
    check("rows", Rect::new(12, y, 536, 66), |ui| {
        draw_row(&mut ui.c, Rect::new(12, y, 250, 33), &row, false);
        draw_row(&mut ui.c, Rect::new(12, y + 33, 250, 33), &focus, true);
        draw_row(&mut ui.c, Rect::new(300, y, 248, 24), &Row::new("Compact row, 24 px").value("value"), false);
        draw_row(&mut ui.c, Rect::new(300, y + 24, 248, 24), &Row::new("Compact with switch").toggle(true), false);
    });
}

/// The sheet shows this title 300 pixels further right.
#[test]
fn title_with_everything_on() {
    let want = Sheet::load("sheets/components.png");
    let mut got = Sheet::blank(240, 24);
    let status = Status {
        clock: "10:41".into(),
        percent: 72,
        charging: true,
        icons: [
            Some(signal_bars(3)),
            Some(&icons::STATUS_GPS),
            Some(&icons::STATUS_WIFI),
            None,
            None,
            None,
            None,
            None,
        ],
        sign: None,
        ..Status::default()
    };
    let mut st = UiState::default();
    let mut ui = Ui::draw(&mut st, &status, &mut got, 0);
    ui.title_back("With back");
    ui.finish();
    for y in 0..22 {
        for x in 0..240 {
            assert_eq!(got.at(x, y), want.at(300 + x, 46 + y), "{x} {y}");
        }
    }
}

/// A program may ask for any number as the end of a slider.
#[test]
fn a_slider_can_be_as_long_as_a_number() {
    let (mut st, status) = (UiState::default(), Status::default());
    let mut sheet = Sheet::blank(240, 320);
    for v in [i32::MAX - 5, 5] {
        let mut value = v;
        let mut ui = Ui::draw(&mut st, &status, &mut sheet, 0);
        ui.autofocus().slider(20, 20, 120, &mut value, i32::MAX);
        ui.finish();
    }
    let mut value = i32::MAX - 5;
    let mut press = |key: Key, value: &mut i32| {
        let mut ui = Ui::event(&mut st, &status, Input::Key(key.into()), 0);
        ui.autofocus().slider(20, 20, 120, value, i32::MAX);
        ui.finish();
    };
    press(Key::Right, &mut value);
    assert_eq!(value, i32::MAX);
    (0..12).for_each(|_| press(Key::Left, &mut value));
    assert_eq!(value, 0);
}

/// Held or pressed quickly, Backspace empties a field and stays there. After a
/// moment it leads back.
#[test]
fn one_backspace_too_many_does_not_lead_back() {
    let (mut st, status) = (UiState::default(), Status::default());
    let mut press = |edit: &mut Edit, text: &mut Str<16>, now: u64, repeat: bool| {
        let p = Press { repeat, ..Key::Backspace.into() };
        let mut ui = Ui::event(&mut st, &status, Input::Key(p), now);
        let changed = ui.autofocus().field(Rect::new(10, 40, 100, 26), edit, text, "");
        (changed, ui.finish().unused.is_none())
    };
    let mut text: Str<16> = "ab".into();
    let mut edit = Edit::at_end(&text);
    let mut now = 1000;
    let mut all = Vec::new();
    for (wait, repeat) in [(0, false), (150, false), (150, false), (700, true), (150, false), (900, false)] {
        now += wait;
        all.push(press(&mut edit, &mut text, now, repeat));
    }
    // A held key counts as used in any case.
    assert_eq!(all, [(true, true), (true, true), (false, true), (true, true), (false, true), (false, false)]);
    // Nothing was ever there.
    assert_eq!(press(&mut edit, &mut text, now + 100, false), (false, false));
}

/// Delete takes what stands behind the caret. At the end of the text there is
/// nothing, and it leads nowhere.
#[test]
fn delete_in_a_field() {
    let (mut st, status) = (UiState::default(), Status::default());
    let mut text: Str<16> = "abc".into();
    let mut edit = Edit::at(1);
    let mut all = Vec::new();
    for now in [1000, 1100, 1200] {
        let mut ui = Ui::event(&mut st, &status, Input::Key(Key::Delete.into()), now);
        let changed = ui.autofocus().field(Rect::new(10, 40, 100, 26), &mut edit, &mut text, "");
        all.push((changed, ui.finish().unused.is_none(), text.to_string()));
    }
    assert_eq!(all, [(true, true, "ac".into()), (true, true, "a".into()), (true, true, "a".into())]);
}

/// `alt` and the space bar go through the accents of the letter before the
/// caret, and type a space where there are none.
#[test]
fn accents_in_a_field() {
    let (mut st, status) = (UiState::default(), Status::default());
    let mut go = |text: &str, edit: &mut Edit, times: usize| {
        let mut text: Str<16> = text.into();
        for i in 0..times {
            let mut ui = Ui::event(&mut st, &status, Input::Key(Key::Accent.into()), 1000 + i as u64);
            assert!(ui.autofocus().field(Rect::new(10, 40, 100, 26), edit, &mut text, ""), "{text}");
            ui.finish();
        }
        (text.to_string(), edit.caret())
    };
    for (from, times, to) in [
        ("fu", 1, "fü"),
        ("fu", 2, "fù"),
        ("FU", 1, "FÜ"),
        ("o", 8, "o"),
        ("gros", 1, "groß"),
        ("S", 1, "Ś"),
        ("é", 1, "è"),
        ("b", 1, "b "),
        ("a ", 1, "a  "),
        ("", 1, " "),
    ] {
        assert_eq!(go(from, &mut Edit::at_end(from), times), (to.into(), to.len()), "{from} {times}");
    }
    // In the middle of a word, and only there.
    assert_eq!(go("uber", &mut Edit::at(1), 1), ("über".into(), 2));
}
