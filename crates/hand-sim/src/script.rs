//! Scripts that drive the simulator: commands separated by `;` or new lines.
//!
//! ```text
//! scene 02-launcher      the state of a packet screen, not with a store
//! open settings          any screen by its name; a number after it is its
//!                        argument: open settingspage 1
//! tap 100 40             hold 100 40        swipe 200 160 40 160
//! key down               a logical key: up down left right enter back home menu
//!                        symbols panel lock power pageup pagedown
//! press sym n            key caps, one after the other: a letter, or space
//!                        enter backspace dollar shift alt sym mic side
//! type hello world       letters as typed
//! board ctrl+c up 5      keys on a Bluetooth keyboard, see `boards`; those with
//!                        a + are held together
//! board gone             it is out of reach
//! board back             it is used again, and connects if it is paired
//! notice usb             usb usbgone alarm message minute
//! night on               wait 500
//! forward 90             the clock goes on by 90 minutes
//! shot out.png           writes the picture
//! ```

use crate::boards::usage;
use crate::machine::{Machine, Outside as _, Sim};
use hand_apps::scenes::Stage;
use hand_apps::services::Flag;
use hand_apps::{Id, Notice};
use hand_ui::{Key, Point, Switch};
use std::path::Path;

/// Shorter names than those of [`Id`].
const SHORT: [(&str, Id); 9] = [
    ("panel", Id::QuickPanel),
    ("join", Id::WifiJoin),
    ("note", Id::NoteEdit),
    ("event", Id::EventEdit),
    ("chat", Id::Conversation),
    ("page", Id::SettingsPage),
    ("reader", Id::Page),
    ("contact", Id::ContactCard),
    ("task", Id::TaskEdit),
];

/// A screen by its short name, or by its [`Id`] in small letters.
fn screen(name: &str) -> Option<Id> {
    let same = |id: &&Id| format!("{id:?}").eq_ignore_ascii_case(name);
    SHORT.iter().find(|s| s.0 == name).map(|s| s.1).or_else(|| Id::ALL.iter().find(same).copied())
}

/// A key cap by name.
#[must_use]
pub fn switch(name: &str) -> Option<Switch> {
    Some(match name {
        "space" => Switch::Space,
        "enter" => Switch::Enter,
        "backspace" => Switch::Backspace,
        "dollar" => Switch::Dollar,
        "shift" => Switch::Shift,
        "alt" => Switch::Alt,
        "sym" => Switch::Sym,
        "mic" => Switch::Mic,
        "side" => Switch::Side,
        _ => match name.as_bytes() {
            [c @ b'a'..=b'z'] => Switch::Letter(*c),
            _ => return None,
        },
    })
}

fn key(name: &str) -> Option<Key> {
    Some(match name {
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "enter" => Key::Enter,
        "back" => Key::Backspace,
        "home" => Key::Home,
        "menu" => Key::Menu,
        "symbols" => Key::Symbols,
        "panel" => Key::QuickPanel,
        "lock" => Key::Lock,
        "power" => Key::PowerMenu,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => return None,
    })
}

/// Runs one command. `scale` is for `shot`.
fn step<S: Machine>(sim: &mut Sim<S>, line: &str, scale: u32) -> Result<(), String> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    let number = |i: usize| -> Result<i32, String> {
        let n = rest.split_whitespace().nth(i).ok_or_else(|| format!("{line}: a number is missing"))?;
        n.parse().map_err(|_| format!("{line}: {n} is not a number"))
    };
    match word {
        "scene" => sim.stage = S::scene(rest).ok_or_else(|| format!("{rest}: no such scene"))?,
        "wait" => sim.wait(number(0)?.unsigned_abs().into()),
        "forward" => sim.forward(number(0)?.unsigned_abs()),
        "board" => return board(sim, line, rest),
        "shot" => crate::save_png(sim.stage.frame(), scale, Path::new(rest)).map_err(|e| format!("{rest}: {e}"))?,
        _ => return input(&mut sim.stage, line, word, rest),
    }
    Ok(())
}

fn board<S: Machine>(sim: &mut Sim<S>, line: &str, rest: &str) -> Result<(), String> {
    match rest {
        "gone" => sim.boards.go(),
        "back" => sim.boards.come(),
        _ => {
            for chord in rest.split_whitespace() {
                let keys = chord.split('+').map(|k| usage(k).ok_or_else(|| format!("{line}: no key {k}")));
                let keys = keys.collect::<Result<Vec<_>, _>>()?;
                let all = keys.iter().map(|k| (*k, true)).chain(keys.iter().rev().map(|k| (*k, false)));
                for (k, down) in all {
                    if !sim.boards.key(k, down) && down {
                        return Err(format!("{line}: no Bluetooth keyboard is connected"));
                    }
                    sim.stage.now += 20;
                    sim.beat();
                }
            }
        }
    }
    Ok(())
}

/// What a finger, a key or the outside does.
fn input<S: Machine>(s: &mut Stage<S>, line: &str, word: &str, rest: &str) -> Result<(), String> {
    let number = |i: usize| -> Result<i32, String> {
        let n = rest.split_whitespace().nth(i).ok_or_else(|| format!("{line}: a number is missing"))?;
        n.parse().map_err(|_| format!("{line}: {n} is not a number"))
    };
    let point = |i: usize| Ok::<_, String>(Point::new(number(i)?, number(i + 1)?));
    match word {
        "open" => {
            let (name, arg) = rest.split_once(' ').unwrap_or((rest, "0"));
            let id = screen(name).ok_or_else(|| format!("{name}: no such screen"))?;
            s.open(id, arg.parse().map_err(|_| format!("{arg}: not a number"))?);
        }
        "tap" => s.tap(number(0)?, number(1)?),
        "hold" => {
            let p = point(0)?;
            s.shell.touch(&mut s.sys, &[p], s.now);
            for _ in 0..15 {
                s.now += 40;
                s.shell.tick(&mut s.sys, s.now);
                s.frame();
            }
            s.shell.touch(&mut s.sys, &[], s.now);
            s.settle();
        }
        "swipe" => s.swipe(point(0)?, point(2)?),
        "key" => s.keys(&[key(rest).ok_or_else(|| format!("{rest}: no such key"))?]),
        "press" => {
            for name in rest.split_whitespace() {
                s.switch(switch(name).ok_or_else(|| format!("{name}: no such key cap"))?);
            }
        }
        "type" => s.type_text(rest),
        "night" => s.sys.set_flag(Flag::Night, rest != "off"),
        "notice" => {
            let n = match rest {
                "usb" => Notice::UsbConnected,
                "usbgone" => Notice::UsbGone,
                "alarm" => Notice::Alarm,
                "minute" => Notice::Minute,
                "message" => Notice::Message {
                    from: "Ridge group".into(),
                    text: "Sam: at the hut".into(),
                    chat: 0,
                    stranger: false,
                },
                _ => return Err(format!("{rest}: no such notice")),
            };
            if matches!(n, Notice::UsbConnected | Notice::UsbGone) {
                s.sys.outside().plug(n == Notice::UsbConnected);
            }
            s.shell.notify(&mut s.sys, n, s.now);
            s.settle();
        }
        _ => return Err(format!("{word}: no such command")),
    }
    Ok(())
}

/// Runs a script. It starts at the launcher.
///
/// # Errors
/// A sentence about the first command that cannot be done.
pub fn run<S: Machine>(s: &mut Sim<S>, script: &str, scale: u32) -> Result<(), String> {
    s.stage.home();
    for line in script.split([';', '\n']).map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        step(s, line, scale)?;
        s.beat();
    }
    Ok(())
}
