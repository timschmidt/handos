//! Pictures and scripts, from the outside.
use hand_apps::Id;
use hand_apps::scenes::Stage;
use hand_apps::services::{LOCK_PICTURE, Listing, PICTURE, Pictures};
use hand_fs::FsKind;
use hand_fs::host::blank;
use hand_sim::card::{Card, bitmap, put};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::{pixels, save_png, script};
use hand_ui::{Key, Point};

#[test]
fn a_saved_picture_holds_the_frame() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join("two.png");
    let mut s = Stage::new();
    let frame = *s.frame();
    save_png(&frame, 2, &path).unwrap();
    let mut d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut buf).unwrap();
    assert_eq!((i.width, i.height), (480, 640));
    let small: Vec<bool> = pixels(&frame).collect();
    for (i, p) in buf.iter().enumerate() {
        assert_eq!(*p == 255, small[i / 480 / 2 * 240 + i % 480 / 2]);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_script_reaches_the_same_screen_as_the_scene() {
    let mut a = Sim::fake();
    script::run(&mut a, "open wifi; tap 80 239; type cold-boots-7", 1).unwrap();
    let mut b = Stage::new();
    assert!(b.play("17-wifi"));
    assert!(a.stage.frame() == b.frame());
}

#[test]
fn mistakes_in_a_script_are_explained() {
    for (text, want) in [
        ("tap 1", "tap 1: a number is missing"),
        ("dance", "dance: no such command"),
        ("press sym q9", "q9: no such key cap"),
        ("scene 99", "99: no such scene"),
    ] {
        assert_eq!(script::run(&mut Sim::fake(), text, 1).unwrap_err(), want);
    }
}

/// Cells of 8 x 8 pixels, black or white without any order. Four times as high
/// as the screen's area, and as wide as high, so that one dot is one pixel when
/// it is four times nearer, whichever way up.
fn cells(x: i32, y: i32) -> i32 {
    let n = (x / 8 * 7919 + y / 8 * 104_729) as u32;
    let n = (n ^ n >> 7).wrapping_mul(0x9e37_79b9);
    if n >> 20 & 1 == 0 { 0 } else { 255 }
}
const LARGE: (i32, i32) = (4 * PICTURE.1, 4 * PICTURE.1);

fn boot(disk: &Disk) -> Sim<Real> {
    let mut card = Card::Memory(blank(FsKind::ExFat, 8, 64 << 11));
    put(&mut card, "/Pictures/b.bmp", &bitmap(LARGE.0, LARGE.1, cells)).unwrap();
    put(&mut card, "/Pictures/a.bmp", &bitmap(30, 20, |_, _| 0)).unwrap();
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

/// The large one is open.
fn look(disk: &Disk) -> Sim<Real> {
    let mut s = boot(disk);
    script::run(&mut s, "open pictures; wait 900", 1).unwrap();
    assert_eq!(s.stage.sys.picture_list(), Listing::Ready);
    let i = (0..2).find(|i| s.stage.sys.picture(*i).unwrap().name == "b.bmp").unwrap();
    s.stage.open(Id::Picture, i as u32);
    s.wait(300);
    s
}

/// Which place of [`cells`] lies in the corner of the area, turned `turn` times:
/// the only one around `near` where every dot is right.
fn corner(s: &mut Sim<Real>, turn: u8, near: (i32, i32)) -> (i32, i32) {
    let black: Vec<bool> = pixels(s.stage.frame()).map(|white| !white).collect();
    let fits = |(ox, oy): (i32, i32)| {
        (0..PICTURE.0 * PICTURE.1).all(|i| {
            let (x, y) = (i % PICTURE.0 + ox, i / PICTURE.0 + oy);
            let (x, y) = match turn {
                0 => (x, y),
                1 => (y, LARGE.1 - 1 - x),
                _ => unreachable!(),
            };
            black[((i / PICTURE.0 + 22) * 240 + i % PICTURE.0) as usize] == (cells(x, y) == 0)
        })
    };
    let around = (-3..=3).flat_map(|y| (-3..=3).map(move |x| (near.0 + x, near.1 + y)));
    around.into_iter().find(|o| fits(*o)).unwrap_or_else(|| panic!("nothing like it around {near:?}"))
}

#[test]
fn a_picture_comes_nearer_moves_and_turns_by_keys() {
    let mut s = look(&Disk::new());
    let whole = *s.stage.frame();
    s.stage.type_text("oooo");
    s.wait(200);
    let (x, y) = corner(&mut s, 0, (352, 354));
    // Further than what was read at first, and back.
    for n in 1..=3 {
        s.stage.keys(&[Key::Right]);
        s.wait(100);
        assert_eq!(corner(&mut s, 0, (x + 80 * n, y)), (x + 80 * n, y));
    }
    s.stage.keys(&[Key::Left, Key::Down]);
    s.wait(100);
    assert_eq!(corner(&mut s, 0, (x + 160, y + 80)), (x + 160, y + 80));
    // At the edges it stays.
    s.stage.keys(&[Key::Right; 9]);
    s.stage.keys(&[Key::Up; 9]);
    s.wait(100);
    assert_eq!(corner(&mut s, 0, (LARGE.0 - 240, 0)), (LARGE.0 - 240, 0));
    s.stage.keys(&[Key::Left; 20]);
    s.wait(100);
    assert_eq!(corner(&mut s, 0, (0, 0)), (0, 0));
    // The left upper corner goes to the right, and what was in the middle stays
    // there, though the area is wider than high.
    s.stage.type_text("r");
    s.wait(200);
    assert_eq!(corner(&mut s, 1, (LARGE.1 - 240, 2)), (LARGE.1 - 240, 2));
    // Three more, and out again.
    s.stage.type_text("rrriiii");
    s.wait(200);
    assert!(*s.stage.frame() == whole);
    // Enter goes there and back, and so do the other pictures.
    s.stage.keys(&[Key::Enter]);
    s.wait(200);
    assert!(*s.stage.frame() != whole);
    s.stage.keys(&[Key::Enter]);
    s.wait(200);
    assert!(*s.stage.frame() == whole);
}

#[test]
fn two_fingers_bring_a_picture_nearer_and_one_moves_it() {
    let mut s = look(&Disk::new());
    let whole = *s.stage.frame();
    let pinch = |s: &mut Sim<Real>, from: i32, to: i32| {
        for i in 0..=10 {
            let r = (from + (to - from) * i / 10) / 2;
            s.stage.now += 12;
            let at = [Point::new(120 - r, 140), Point::new(120 + r, 140)];
            s.stage.shell.touch(&mut s.stage.sys, &at, s.stage.now);
            s.stage.frame();
        }
        for left in [&[Point::new(120, 140)][..], &[]] {
            s.stage.now += 12;
            s.stage.shell.touch(&mut s.stage.sys, left, s.stage.now);
        }
        s.wait(300);
    };
    // Twice, and then twice again: the second begins where the first ended.
    pinch(&mut s, 50, 100);
    pinch(&mut s, 50, 100);
    let (x, y) = corner(&mut s, 0, (352, 354));
    s.stage.swipe(Point::new(200, 200), Point::new(100, 140));
    s.wait(300);
    assert_eq!(corner(&mut s, 0, (x + 100, y + 60)), (x + 100, y + 60));
    // No other picture came by that.
    assert_eq!(s.stage.shell.screen(), Id::Picture);
    pinch(&mut s, 200, 20);
    assert!(*s.stage.frame() == whole);
}

/// The middle of the lock page, as rows of black dots.
fn on_lock(s: &Sim<Real>) -> Option<Vec<[u32; 8]>> {
    s.stage.sys.has_lock_picture().then(|| (0..LOCK_PICTURE.1).map(|y| s.stage.sys.lock_picture_row(y)).collect())
}

#[test]
fn a_picture_for_the_lock_screen_outlives_the_card_and_goes_again() {
    let disk = Disk::new();
    let mut s = look(&disk);
    s.stage.keys(&[Key::Lock]);
    let plain = *s.stage.frame();
    s.stage.keys(&[Key::Char(' ')]);
    s.stage.type_text("oooo");
    s.wait(200);
    let (x, y) = corner(&mut s, 0, (352, 354));
    // It is said first who will see it, and the safe answer has the focus.
    s.stage.keys(&[Key::Command('L'), Key::Enter]);
    assert!(on_lock(&s).is_none());
    s.stage.keys(&[Key::Command('L'), Key::Right, Key::Enter]);
    let seen = on_lock(&s).expect("no picture on the lock screen");
    for (v, row) in seen.iter().enumerate() {
        for u in 0..240 {
            let want = cells(x + u, y + v as i32 + (PICTURE.1 - LOCK_PICTURE.1) / 2) == 0;
            assert_eq!(row[u as usize / 32] >> (31 - u % 32) & 1 == 1, want, "{u},{v}");
        }
    }
    // After a restart without that card it is still there, on the glass too.
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s.stage.keys(&[Key::Lock]);
    let black: Vec<bool> = pixels(s.stage.frame()).map(|white| !white).collect();
    for (v, row) in seen.iter().enumerate() {
        for u in 0..240 {
            assert_eq!(black[(22 + v) * 240 + u], row[u / 32] >> (31 - u % 32) & 1 == 1);
        }
    }
    // The settings take it away, and nothing of it stays in the flash.
    s.stage.keys(&[Key::Char(' ')]);
    s.stage.sys.drop_lock_picture();
    assert!(disk.wall.bytes().iter().all(|b| *b == 0xff));
    s.stage.keys(&[Key::Lock]);
    assert_eq!(s.stage.frame().iter().zip(&plain).filter(|(a, b)| a != b).count(), 0);
}

#[test]
fn a_power_cut_leaves_the_old_picture_or_the_new_one() {
    let keep = |s: &mut Sim<Real>| {
        s.stage.keys(&[Key::Command('L'), Key::Right, Key::Enter]);
        s.wait(100);
    };
    let disk = Disk::new();
    let mut s = look(&disk);
    keep(&mut s);
    let (old, before) = (on_lock(&s).unwrap(), disk.wall.bytes());
    s.stage.type_text("oooo");
    s.wait(200);
    let from = disk.wall.steps();
    keep(&mut s);
    let steps = disk.wall.steps() - from;
    let new = on_lock(&s).unwrap();
    assert!(old != new && steps > 100, "{steps}");
    let (mut olds, mut news) = (0, 0);
    for cut in (0..steps).step_by(7).chain(steps - 6..steps) {
        let disk = Disk::new();
        assert!(disk.wall.restore(0, &before));
        let mut s = look(&disk);
        s.stage.type_text("oooo");
        s.wait(200);
        disk.wall.cut_after(Some(cut));
        keep(&mut s);
        disk.wall.cut_after(None);
        let s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
        match on_lock(&s) {
            Some(p) if p == old => olds += 1,
            Some(p) if p == new => news += 1,
            _ => panic!("cut after {cut} of {steps} steps"),
        }
    }
    assert!(olds > 10 && news > 0, "{olds} {news}");
}
