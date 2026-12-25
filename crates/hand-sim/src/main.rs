//! `hand-sim`: HandOS in a window, or pictures of its screens.
#![forbid(unsafe_code)]

#[cfg(feature = "window")]
mod window;

use hand_apps::scenes::{SCENES, Stage};
use hand_sim::{save_png, script};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
hand-sim                              open a window
hand-sim --list                       the names of all scenes
hand-sim --screen NAME [--out FILE]   draw one packet screen to NAME.png
hand-sim --all DIR                    draw every scene
hand-sim --script 'tap 100 40; shot a.png'
                                      drive it without a window; the commands
                                      are listed in src/script.rs
Options: --night, --scale N (window 2, pictures 1)

In the window the mouse is the finger; the right button adds a second one
opposite the first, for pinching. Letters, space, Enter, Backspace and Shift
are themselves. The other keys of the device:
  Alt        alt               Tab        sym
  Ctrl       mic               Esc        side key
  F4         $                 F9         a picture, hand-sim-N.png
Shortcuts that the device does not have: arrows, Page Up, Page Down, digits.
Events: F5 USB, F6 message, F7 alarm.
";

struct Options {
    scale: Option<u32>,
    night: bool,
    screen: Option<String>,
    out: Option<PathBuf>,
    all: Option<PathBuf>,
    script: Option<String>,
    list: bool,
    help: bool,
}

fn parse() -> Result<Options, String> {
    let mut o = Options {
        scale: None,
        night: false,
        screen: None,
        out: None,
        all: None,
        script: None,
        list: false,
        help: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--scale" => o.scale = Some(value()?.parse().map_err(|_| "--scale needs a number".to_string())?),
            "--night" => o.night = true,
            "--screen" => o.screen = Some(value()?),
            "--out" => o.out = Some(value()?.into()),
            "--all" => o.all = Some(value()?.into()),
            "--script" => o.script = Some(value()?),
            "--list" => o.list = true,
            "--help" | "-h" => o.help = true,
            _ => return Err(format!("{a}: unknown option, see --help")),
        }
    }
    Ok(o)
}

fn run() -> Result<(), String> {
    let o = parse()?;
    let picture = |name: &str, path: PathBuf| {
        let mut s = Stage::new();
        if !s.play(name) {
            return Err(format!("{name}: no such scene, see --list"));
        }
        s.sys.flags[0] |= o.night;
        save_png(s.frame(), o.scale.unwrap_or(1), &path).map_err(|e| format!("{}: {e}", path.display()))
    };
    if o.help {
        print!("{HELP}");
    } else if o.list {
        SCENES.iter().for_each(|s| println!("{}", s.0));
    } else if let Some(dir) = &o.all {
        for (name, _) in &SCENES {
            picture(name, dir.join(format!("{name}.png")))?;
        }
    } else if let Some(name) = &o.screen {
        picture(name, o.out.clone().unwrap_or_else(|| format!("{name}.png").into()))?;
    } else if let Some(text) = &o.script {
        let mut s = Stage::new();
        s.sys.flags[0] = o.night;
        script::run(&mut s, text, o.scale.unwrap_or(1))?;
    } else {
        #[cfg(feature = "window")]
        window::run(o.scale.unwrap_or(2), o.night)?;
        #[cfg(not(feature = "window"))]
        return Err("built without a window, see --help".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hand-sim: {e}");
            ExitCode::FAILURE
        }
    }
}
