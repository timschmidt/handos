//! Runs a Rune app on the PC, in a window or by a script, on an invented
//! device. Until the simulator of HandOS does it.

use hand_rune::pc::{Stage, is_white, pipe, run};
use hand_rune::sample::Hand;
use hand_rune::{Set, Setup};
use hand_rune_abi::host::{Origin, usual};
use hand_rune_abi::msg::{Purpose, SOURCE_MAX};
use hand_rune_abi::package;
use hand_ui::tokens::screen::{HEIGHT, WIDTH};
use hand_ui::{Gesture, Input, Key, Point, Request};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "\
hand-rune [options] APP

APP is a folder with app.txt and main.rn, an app in one file, or only a .rn
text. Without --script it opens a window; the mouse is a finger, Tab the menu.

  --script FILE   do what the file says, a line at a time:
                    key NAME | type TEXT | tap X Y | hold X Y | menu | back
                    pass SECONDS | wait MS | png FILE | text | allow | refuse
  --foreign       as an app from someone else
  --trust         every permission is given already
  --full          with all of Rune's modules
  --serve         without APP: runs Rune for HandOS in another process, over
                  stdin and stdout, see hand_rune::pc::pipe
  --pack FILE     write the app as one file and end
  --scale N       size of the window or the pictures; 2";

struct Options {
    app: PathBuf,
    script: Option<PathBuf>,
    pack: Option<PathBuf>,
    origin: Origin,
    trust: bool,
    set: Set,
    scale: u32,
}

fn options() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let (mut app, mut script, mut pack, mut origin) = (None, None, None, Origin::Own);
    let (mut trust, mut set, mut scale) = (false, Set::Hand, 2);
    while let Some(a) = args.next() {
        let mut next = || args.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--script" => script = Some(next()?.into()),
            "--pack" => pack = Some(next()?.into()),
            "--scale" => scale = next()?.parse().map_err(|_| "--scale needs a number")?,
            "--foreign" => origin = Origin::Foreign,
            "--trust" => trust = true,
            "--full" => set = Set::Full,
            a if a.starts_with('-') => return Err(HELP.into()),
            _ => app = Some(a.into()),
        }
    }
    Ok(Options { app: app.ok_or(HELP)?, script, pack, origin, trust, set, scale })
}

/// The app's name, what it may ask for, its text, and itself as one file.
fn load(path: &Path) -> Result<(package::Manifest, String, String), String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let (app, icon, source);
    let file;
    let p = if path.is_dir() {
        app = read(&path.join(package::FILES[0]))?;
        icon = std::fs::read(path.join(package::FILES[1])).ok();
        source = read(&path.join(package::FILES[2]))?;
        package::read_folder(&app, icon.as_deref(), &source).map_err(|e| e.to_string())?
    } else {
        file = read(path)?;
        if file.starts_with(package::FIRST_LINE.as_bytes()) {
            package::read(&file).map_err(|e| e.to_string())?
        } else {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("App");
            let source = std::str::from_utf8(&file).map_err(|e| e.to_string())?;
            if source.len() > SOURCE_MAX {
                return Err("The text is too long".into());
            }
            let manifest = package::Manifest {
                id: package::id_of(name),
                name: name.into(),
                category: "Tools".into(),
                version: 1,
                uses: Hand::all(),
            };
            package::Package { manifest, icon: None, source }
        }
    };
    let mut one = String::new();
    p.write(&mut one).map_err(|e| e.to_string())?;
    Ok((p.manifest, p.source.into(), one))
}

fn main() -> ExitCode {
    match work() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn work() -> Result<bool, String> {
    if std::env::args().nth(1).as_deref() == Some("--serve") {
        let set = if std::env::args().any(|a| a == "--full") { Set::Full } else { Set::Hand };
        let setup = Setup { set, ..Setup::default() };
        pipe(setup, std::io::stdin(), std::io::stdout()).map_err(|e| e.to_string())?;
        // Not waiting for a program that still runs.
        std::process::exit(0);
    }
    let o = options()?;
    let (manifest, source, one) = load(&o.app)?;
    if let Some(p) = &o.pack {
        std::fs::write(p, one).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    let script = o.script.as_ref().map(std::fs::read_to_string).transpose().map_err(|e| e.to_string())?;
    let hand = if o.trust { Hand::trusting() } else { Hand::default() };
    run(Setup { set: o.set, ..Setup::default() }, hand, |stage| {
        stage.name = manifest.name.as_str().into();
        let limits = usual(Purpose::Open);
        stage.start_as(&limits, &source, manifest.uses, o.origin).map_err(|e| format!("{e:?}"))?;
        match script {
            Some(s) => {
                stage.settle();
                for (n, line) in s.lines().enumerate() {
                    follow(stage, line, o.scale).map_err(|e| format!("line {}: {e}", n + 1))?;
                    stage.settle();
                }
            }
            None => window(stage, o.scale)?,
        }
        report(stage);
        Ok(stage.hand.problems.iter().all(|p| p.trouble == hand_rune_abi::msg::Trouble::Warning))
    })
}

fn report(s: &Stage<'_>) {
    print!("{}", s.hand.printed);
    for p in &s.hand.problems {
        eprintln!("{:?} at line {}, column {}: {}\n{}", p.trouble, p.line, p.column, p.text, p.trace);
    }
}

fn key(name: &str) -> Result<Key, String> {
    Ok(match name {
        "enter" => Key::Enter,
        "space" => Key::Char(' '),
        "backspace" => Key::Backspace,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "page-up" => Key::PageUp,
        "page-down" => Key::PageDown,
        _ => {
            let mut c = name.chars();
            match (c.next(), c.next()) {
                (Some(c), None) => Key::Char(c),
                _ => return Err(format!("there is no key {name}")),
            }
        }
    })
}

fn follow(s: &mut Stage<'_>, line: &str, scale: u32) -> Result<(), String> {
    let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    let at = || -> Option<(i32, i32)> {
        let (x, y) = rest.split_once(' ')?;
        Some((x.parse().ok()?, y.parse().ok()?))
    };
    let number = || rest.parse::<u32>().map_err(|_| format!("{word} needs a number"));
    match word {
        "" | "#" => {}
        "key" => _ = s.key(key(rest)?),
        "type" => s.keys(rest),
        "tap" | "hold" => {
            let (x, y) = at().ok_or(format!("{word} needs a point"))?;
            _ = if word == "tap" { s.tap(x, y) } else { s.hold(x, y) };
        }
        "menu" => _ = s.key(Key::Menu),
        "back" => _ = s.key(Key::Backspace),
        "pass" => s.pass(number()?.into()),
        "wait" => s.wait(number()?.into()),
        "allow" | "refuse" => s.session.agree(&mut s.hand, word == "allow"),
        "text" => print!("{}{}", s.text(), s.over()),
        "png" => {
            s.work();
            s.save_png(scale, Path::new(rest)).map_err(|e| e.to_string())?;
        }
        _ => return Err(format!("nothing is called {word}")),
    }
    Ok(())
}

fn window(s: &mut Stage<'_>, scale: u32) -> Result<(), String> {
    use minifb::{Key as Pc, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
    let scale = scale.clamp(1, 8) as usize;
    let (w, h) = (WIDTH as usize * scale, HEIGHT as usize * scale);
    let mut win = Window::new(&s.name, w, h, WindowOptions::default()).map_err(|e| e.to_string())?;
    win.set_target_fps(60);
    let mut picture = vec![0u32; w * h];
    let (mut from, mut last): (Option<Point>, Option<Point>) = (None, None);
    let mut moved = false;
    while win.is_open() && !s.is_over() {
        let shift = win.is_key_down(Pc::LeftShift) || win.is_key_down(Pc::RightShift);
        for k in win.get_keys_pressed(KeyRepeat::Yes) {
            let n = k as u32;
            let key = if (Pc::A as u32..=Pc::Z as u32).contains(&n) {
                let c = char::from(b'a' + (n - Pc::A as u32) as u8);
                Key::Char(if shift { c.to_ascii_uppercase() } else { c })
            } else if (Pc::Key0 as u32..=Pc::Key9 as u32).contains(&n) {
                Key::Char(char::from(b'0' + (n - Pc::Key0 as u32) as u8))
            } else {
                match k {
                    Pc::Space => Key::Char(' '),
                    Pc::Period => Key::Char('.'),
                    Pc::Comma => Key::Char(','),
                    Pc::Minus => Key::Char('-'),
                    Pc::Enter => Key::Enter,
                    Pc::Backspace => Key::Backspace,
                    Pc::Tab => Key::Menu,
                    Pc::Up => Key::Up,
                    Pc::Down => Key::Down,
                    Pc::Left => Key::Left,
                    Pc::Right => Key::Right,
                    Pc::PageUp => Key::PageUp,
                    Pc::PageDown => Key::PageDown,
                    _ => continue,
                }
            };
            if s.key(key).request == Some(Request::Back) {
                let now = s.now();
                s.session.close(now);
            }
        }
        let mouse = win.get_mouse_pos(MouseMode::Clamp).filter(|_| win.get_mouse_down(MouseButton::Left));
        let at = mouse.map(|(x, y)| Point { x: x as i32 / scale as i32, y: y as i32 / scale as i32 });
        match (last, at) {
            (None, Some(p)) => {
                (from, moved) = (Some(p), false);
                s.input(Input::Touch(Gesture::Down(p)));
            }
            (Some(old), Some(p)) if old != p => {
                let from = from.unwrap_or(p);
                moved |= (p.x - from.x).abs() + (p.y - from.y).abs() > 8;
                if moved {
                    let (dx, dy) = (p.x - old.x, p.y - old.y);
                    s.input(Input::Touch(Gesture::Drag { from, at: p, dx, dy, held: false }));
                }
            }
            (Some(old), None) => {
                let from = from.take().unwrap_or(old);
                s.input(Input::Touch(if moved {
                    Gesture::Drop { from, at: old, swipe: None }
                } else {
                    Gesture::Tap(old)
                }));
            }
            _ => {}
        }
        last = at;
        // The program's clock goes on with the real one.
        s.work();
        for (i, p) in picture.iter_mut().enumerate() {
            let (x, y) = (i % w / scale, i / w / scale);
            *p = if is_white(&s.frame, x as i32, y as i32) { 0x00E6_E4DD } else { 0x0022_2222 };
        }
        win.update_with_buffer(&picture, w, h).map_err(|e| e.to_string())?;
    }
    let now = s.now();
    s.session.close(now);
    s.until_within(Duration::from_secs(2).as_millis() as u64, |s| s.is_over());
    Ok(())
}
