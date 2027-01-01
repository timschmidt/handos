//! What the owner does while the page changes. A page is always a little older
//! on the screen than in the program: here the changes are held up on their
//! way, so that the order is the same each time.

use hand_rune::Setup;
use hand_rune::pc::{Stage, run};
use hand_rune::sample::Hand;
use hand_rune_abi::msg::Act;
use hand_ui::Key;

fn app(source: &str, f: impl FnOnce(&mut Stage<'_>)) {
    run(Setup::default(), Hand::trusting(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()), "{:?}", s.hand.problems);
        rest(s);
        f(s);
        let wrong: Vec<_> = s.hand.problems.iter().map(|p| &p.text).collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    });
}

/// Rune does its work, and HandOS has not looked yet.
fn behind(s: &Stage<'_>) {
    // This also wakes Rune.
    s.pass(0);
    std::thread::sleep(std::time::Duration::from_millis(150));
}

/// Until nothing happens any more, also on a PC with much to do.
fn rest(s: &mut Stage<'_>) {
    s.wait(200);
    s.settle();
}

/// Two acts for the page that is on the screen now, the second after Rune has
/// sent another one.
fn both(s: &mut Stage<'_>, first: Act<'_>, second: Act<'_>) {
    s.session.event(first).unwrap();
    behind(s);
    s.session.event(second).unwrap();
    rest(s);
}

/// Types while each page comes one letter late.
fn type_fast(s: &mut Stage<'_>, text: &str) {
    for c in text.chars() {
        s.key(Key::Char(c));
        behind(s);
        // Every other letter is typed before the new page is there.
        if (c as u32).is_multiple_of(2) {
            s.work();
        }
    }
    rest(s);
}

#[test]
fn letters_stay_when_a_part_comes_below() {
    let source = r#"
pub fn start() { #{ name: "" } }
pub fn view(s) {
    let parts = [ui::field("Name", "name")];
    if s.name != "" { parts.push(ui::text(`Hello ${s.name}`)); }
    ui::page("Hello", parts)
}
"#;
    app(source, |s| {
        type_fast(s, "abcdef");
        assert_eq!(s.text(), "= Hello\nName: abcdef\nHello abcdef\n");
        // And when it goes again.
        for _ in 0..6 {
            s.key(Key::Backspace);
            behind(s);
        }
        rest(s);
        assert_eq!(s.text(), "= Hello\nName: \n");
        type_fast(s, "xy");
        assert!(s.text().contains("Hello xy"), "{}", s.text());
    });
}

#[test]
fn letters_and_the_caret_stay_when_parts_come_above() {
    // A text, and another field that takes the focus as well.
    let source = r#"
pub fn start() { #{ city: "", name: "Ash", n: 0 } }
pub fn view(s) {
    let parts = [ui::field("Name", "name"), ui::number("Count", "n")];
    if s.name.len() > 3 { parts.insert(0, ui::field("City", "city")); }
    if s.name.len() > 4 { parts.insert(0, ui::text("Long")); }
    ui::page("Who", parts)
}
"#;
    app(source, |s| {
        // Behind the first letter.
        s.key(Key::Left);
        s.key(Key::Left);
        type_fast(s, "bcdef");
        assert_eq!(s.text(), "= Who\nLong\nCity: \nName: Abcdefsh\nCount: 0\n");
        // The next field is still the next one.
        s.key(Key::Down);
        rest(s);
        type_fast(s, "12");
        assert!(s.text().contains("Name: Abcdefsh\nCount: 012"), "{}", s.text());
    });
}

#[test]
fn a_field_that_is_another_one_now_gets_no_letters() {
    // The same name and the same place on the page, but another record.
    let source = r#"
pub fn start() { #{ all: [#{ name: "a" }, #{ name: "b" }], at: 0 } }
pub fn view(s) {
    ui::page("Edit", [ui::field("Name", `all.${s.at}.name`)]).button("Next", next)
}
fn next(s) { s.at = 1; }
"#;
    app(source, |s| {
        both(s, Act::Button(0), Act::Text(0, "ax"));
        assert_eq!(s.text(), "= Edit\nName: b\n[Next]\n");
        s.key(Key::Char('c'));
        rest(s);
        assert!(s.text().contains("Name: bc"), "{}", s.text());
    });
}

/// What is typed there names the same place, but no longer the same thing.
#[test]
fn letters_do_not_go_to_the_next_record() {
    let source = r#"
pub fn start() { #{ all: [#{ name: "Ash" }, #{ name: "Birch" }], draft: "" } }
pub fn view(s) {
    let parts = [ui::field("Name", "all.0.name"), ui::field("Draft", "draft")];
    if s.all.len() == 1 { parts.push(ui::text("one")); }
    ui::page("Edit", parts).button("Delete", delete).button("Send", send)
}
fn delete(s) { s.all.remove(0); }
fn send(s) { s.draft = ""; }
"#;
    app(source, |s| {
        s.session.event(Act::Text(0, "Ashe"));
        rest(s);
        both(s, Act::Button(0), Act::Text(0, "Ashes"));
        assert!(s.text().contains("Name: Birch\n"), "{}", s.text());
        // Nor does a text come back that was sent.
        s.session.event(Act::Text(1, "Hello"));
        rest(s);
        both(s, Act::Button(1), Act::Text(1, "Hello "));
        assert!(s.text().contains("Draft: \n"), "{}", s.text());
    });
}

const FORM: &str = r#"
pub fn start() { #{ name: "", on: false, much: 5, size: "S", sizes: ["S", "M", "L"], said: "", tab: 0, round: "a" } }
pub fn view(s) {
    let parts = [ui::field("Name", "name"), ui::switch("On", "on"), ui::slider("Much", "much", 0, 10),
        ui::pick("Size", "size", s.sizes)];
    if s.name != "" { parts.insert(0, ui::text("above")); }
    if s.said != "" { parts.push(ui::text(s.said)); }
    ui::page("Form", parts).button("Save", save).choice("round", s.sizes)
        .tabs("tab", if s.name == "" { ["One", "Two"] } else { ["Zero", "Two", "One"] })
}
fn save(s) { s.said += "saved."; }
"#;

/// Switches, sliders and choices name a place in the state: they reach it also
/// when the part has moved.
#[test]
fn values_reach_their_place() {
    for (act, want) in [
        (Act::Switch(1, true), "On: true"),
        (Act::Slider(2, 9), "Much: 9"),
        (Act::Pick(3, 2), "Size: L"),
        (Act::Button(0), "saved.\n"),
        // "Two" is still the second one, "One" is the third now.
        (Act::Tab(1), "tabs 1 "),
    ] {
        app(FORM, |s| {
            both(s, Act::Text(0, "x"), act);
            assert!(s.text().contains(want) && s.text().contains("above"), "{act:?} {}", s.text());
        });
    }
    app(FORM, |s| {
        s.session.event(Act::Tab(1));
        rest(s);
        both(s, Act::Text(0, "x"), Act::Tab(0));
        assert!(s.text().contains("tabs 2 "), "{}", s.text());
    });
}

/// The second of two presses was for the page before: it must not do to the
/// next record what was meant for this one.
#[test]
fn a_button_is_not_pressed_twice() {
    let source = r#"
pub fn start() { #{ all: ["a", "b", "c", "d"] } }
pub fn view(s) {
    let parts = [ui::text(s.all[0])];
    if s.all.len() % 2 == 0 { parts.push(ui::line()); }
    ui::page("First", parts).button("Delete", delete).menu("Delete", delete)
}
fn delete(s) { s.all.remove(0); }
"#;
    for act in [Act::Button(0), Act::Menu(0)] {
        app(source, |s| {
            both(s, act, act);
            assert!(s.text().contains("\nb\n"), "{}", s.text());
            // And when both wait for Rune at the same time.
            s.session.event(act);
            s.session.event(act);
            rest(s);
            assert!(s.text().contains("\nc\n"), "{}", s.text());
        });
    }
}

/// But where the page stays the same, each press counts.
#[test]
fn a_button_can_be_pressed_quickly() {
    let source = r#"
pub fn start() { #{ n: 0 } }
pub fn view(s) { ui::page("N", [ui::text(s.n)]).button("More", more) }
fn more(s) { s.n += 1; }
"#;
    app(source, |s| {
        both(s, Act::Button(0), Act::Button(0));
        for _ in 0..5 {
            s.session.event(Act::Button(0));
        }
        rest(s);
        assert!(s.text().contains("\n7\n"), "{}", s.text());
    });
}

/// What a choice says counts, not its number.
#[test]
fn a_choice_is_what_the_owner_saw() {
    let source = r#"
pub fn start() { #{ all: ["Ash", "Birch"], one: "", two: "", n: 0 } }
pub fn view(s) {
    ui::page("Trees", [ui::number("N", "n"), ui::pick("One", "one", s.all),
        ui::list([ui::row("x")]).menu(if s.all.len() == 2 { "Keep" } else { "Delete" }, keep).menu("Other", other)])
        .choice("two", s.all).button("More", more)
}
fn more(s) { s.all.insert(0, "Alder"); }
fn keep(s, i) { s.n += 100; }
fn other(s, i) { s.n += 1; }
"#;
    app(source, |s| {
        both(s, Act::Button(0), Act::Pick(1, 1));
        assert!(s.text().contains("One: Birch"), "{}", s.text());
    });
    app(source, |s| {
        both(s, Act::Button(0), Act::Choice(0));
        assert_eq!(s.session.page().unwrap().0.shown, "Ash");
    });
    app(source, |s| {
        both(s, Act::Button(0), Act::RowMenu(2, 0, 0));
        assert!(s.text().contains("N: 0"), "{}", s.text());
        s.session.event(Act::RowMenu(2, 0, 1));
        rest(s);
        assert!(s.text().contains("N: 1"), "{}", s.text());
    });
}

#[test]
fn ticks_keys_and_strokes_go_on() {
    let source = r#"
pub fn start() { #{ all: [false, false, false], keys: "", way: 0, tab: 0 } }
pub fn view(s) {
    if s.tab == 1 {
        let page = ui::page("Draw", [ui::canvas(draw).drag(add)]).key(key);
        return if s.way > 0 { page.button("Undo", undo).menu(`Way ${s.way}`, undo) } else { page };
    }
    let parts = [];
    let done = s.all.iter().filter(|a| a).count();
    if done > 0 { parts.push(ui::text(`${done} done`)); }
    if s.keys != "" { parts.push(ui::text(s.keys)); }
    let rows = s.all.iter().enumerate().map(|(i, a)| ui::row(`Row ${i}`).ticked(a)).collect::<Vec>();
    parts.push(ui::list(rows).tick(flip));
    ui::page("Do", parts).key(key).menu("Draw", other)
}
fn flip(s, i) { s.all[i] = !s.all[i]; }
fn key(s, k) { s.keys += k; }
fn other(s) { s.tab = 1; }
fn draw(s, c) { c.text(0, 0, s.way); }
fn add(s, x, y) { s.way += x; }
fn undo(s) { s.way = 0; }
"#;
    app(source, |s| {
        both(s, Act::Tick(0, 0), Act::Tick(0, 1));
        assert!(s.text().contains("2 done\n[x] Row 0\n[x] Row 1\n[ ] Row 2"), "{}", s.text());
    });
    app(source, |s| {
        both(s, Act::Key("a"), Act::Key("b"));
        assert!(s.text().contains("\nab\n"), "{}", s.text());
    });
    app(source, |s| {
        s.session.event(Act::Menu(0));
        rest(s);
        both(s, Act::Drag(0, 3, 0), Act::Drag(0, 4, 0));
        assert_eq!(s.session.page().unwrap().0.menu.get(0), Some("Way 7"));
    });
}

/// The menu of a row that is held, while the list moves under it.
#[test]
fn the_menu_of_a_row_closes_when_the_row_is_gone() {
    let source = r#"
pub fn start() { #{ all: ["Tea", "Milk"] } }
pub fn view(s) {
    let rows = s.all.iter().map(|a| ui::row(a)).collect::<Vec>();
    ui::page("Rows", [ui::list(rows).menu("Delete", delete)]).key(more)
}
fn more(s, k) { s.all.insert(0, "Bread"); }
fn delete(s, i) { s.all.remove(i); }
"#;
    app(source, |s| {
        s.hold(60, 40);
        s.work();
        s.session.event(Act::Key("x"));
        rest(s);
        // "Bread" lies there now. Enter would take the first line of the menu.
        s.key(Key::Enter);
        rest(s);
        assert!(s.text().contains("Bread\nTea\nMilk"), "{}", s.text());
    });
}

/// A choice that is open stays open for its own part.
#[test]
fn an_open_choice_moves_with_its_part() {
    let source = r#"
pub fn start() { #{ one: "a", two: "x", more: false } }
pub fn view(s) {
    let parts = [ui::pick("Two", "two", ["x", "y"])];
    if s.more { parts.insert(0, ui::pick("One", "one", ["a", "b"])); }
    ui::page("Pick", parts).menu("More", more)
}
fn more(s) { s.more = true; }
"#;
    app(source, |s| {
        s.key(Key::Enter);
        s.session.event(Act::Menu(0));
        rest(s);
        s.key(Key::Down);
        s.key(Key::Enter);
        rest(s);
        assert_eq!(s.text(), "= Pick\nOne: a\nTwo: y\n");
    });
}

/// The value that holds now has a tick, as in the menus of HandOS.
#[test]
fn the_present_value_is_ticked() {
    let source = |now: &str| {
        format!(
            r#"
pub fn start() {{ #{{ size: "{now}", round: "{now}" }} }}
pub fn view(s) {{
    ui::page("Pick", [ui::pick("Size", "size", ["S", "M", "L"])]).choice("round", ["S", "M", "L"])
}}
"#
        )
    };
    // The rows of the open list in which something black stands at the right.
    let ticks = |s: &Stage<'_>| -> Vec<bool> {
        let bottom = hand_ui::BAR_TOP - 6;
        let row = hand_ui::tokens::layout::ROW_COMPACT;
        let dark = |x: i32, y: i32| !hand_rune::pc::is_white(&s.frame, x, y);
        // The row in focus is black itself, so its edge says what is paper.
        let has = |top: i32| (208..224).any(|x| (top + 4..top + row - 4).any(|y| dark(x, y) != dark(206, top + 2)));
        (0..3).map(|n| has(bottom - (3 - n) * row)).collect()
    };
    for (n, now) in ["S", "M", "L"].into_iter().enumerate() {
        for pick in [true, false] {
            app(&source(now), |s| {
                if pick {
                    s.key(Key::Enter);
                } else {
                    s.tap(220, hand_ui::BAR_TOP + 18);
                }
                s.wait(100);
                let want: Vec<bool> = (0..3).map(|i| i == n).collect();
                assert_eq!(ticks(s), want, "{now} {pick}");
                // It says what holds, not what has the focus.
                s.key(if n == 2 { Key::Up } else { Key::Down });
                s.wait(100);
                assert_eq!(ticks(s), want, "{now} {pick}");
            });
        }
    }
}

/// Its page is never quiet. On a PC with nothing else to do, which misses none of these 20 ms, the test of the
/// examples in the reference waited for hours for such a one to come to rest.
#[test]
fn a_page_that_moves_by_itself_does_not_hold_up_the_tests() {
    let source = r#"
pub fn start() { #{ n: 0 } }
pub fn view(s) { ui::page("A", [ui::text(`${s.n}`)]).every(20, step) }
fn step(s) { s.n += 1; }
"#;
    app(source, |s| {
        let begun = s.now();
        s.settle();
        assert!(s.now() - begun < 60_000);
    });
}
