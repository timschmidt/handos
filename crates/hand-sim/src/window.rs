//! The window: the mouse is a finger, the PC's keyboard the device's.

use hand_apps::{Id, Notice};
use hand_sim::machine::{Machine, Outside as _, Sim};
use hand_sim::{pixels, save_png};
use hand_ui::tokens::screen::{HEIGHT, WIDTH};
use hand_ui::{Key, Point, Switch};
use minifb::{Key as Pc, MouseButton, MouseMode, Window, WindowOptions};
use std::path::PathBuf;
use std::time::Instant;

/// Paper and ink of the panel.
const PAPER: u32 = 0x00E6_E4DD;
const INK: u32 = 0x0022_2222;

/// The device's key cap for a key of the PC.
fn switch(k: Pc) -> Option<Switch> {
    let letter = k as u32;
    // The letters follow each other in minifb.
    if (Pc::A as u32..=Pc::Z as u32).contains(&letter) {
        return Some(Switch::Letter(b'a' + (letter - Pc::A as u32) as u8));
    }
    Some(match k {
        Pc::Space => Switch::Space,
        Pc::Enter => Switch::Enter,
        Pc::Backspace => Switch::Backspace,
        Pc::LeftShift | Pc::RightShift => Switch::Shift,
        Pc::LeftAlt | Pc::RightAlt => Switch::Alt,
        Pc::LeftCtrl | Pc::RightCtrl => Switch::Mic,
        Pc::Tab => Switch::Sym,
        Pc::Escape => Switch::Side,
        Pc::F4 => Switch::Dollar,
        _ => return None,
    })
}

/// Keys that the device reaches in two steps.
fn shortcut(k: Pc) -> Option<Key> {
    let digit = k as u32;
    if (Pc::Key0 as u32..=Pc::Key9 as u32).contains(&digit) {
        return char::from_digit(digit - Pc::Key0 as u32, 10).map(Key::Char);
    }
    Some(match k {
        Pc::Up => Key::Up,
        Pc::Down => Key::Down,
        Pc::Left => Key::Left,
        Pc::Right => Key::Right,
        Pc::PageUp => Key::PageUp,
        Pc::PageDown => Key::PageDown,
        _ => return None,
    })
}

/// The number of a key on a Bluetooth keyboard: where it lies on an American one.
fn usage(k: Pc) -> Option<u8> {
    let (key, first) = (k as u32, |from: Pc| from as u32);
    if (first(Pc::A)..=first(Pc::Z)).contains(&key) {
        return Some((key - first(Pc::A)) as u8 + 4);
    }
    if (first(Pc::Key1)..=first(Pc::Key9)).contains(&key) {
        return Some((key - first(Pc::Key1)) as u8 + 0x1e);
    }
    Some(match k {
        Pc::Key0 => 0x27,
        Pc::Enter => 0x28,
        Pc::Escape => 0x29,
        Pc::Backspace => 0x2a,
        Pc::Tab => 0x2b,
        Pc::Space => 0x2c,
        Pc::Minus => 0x2d,
        Pc::Equal => 0x2e,
        Pc::LeftBracket => 0x2f,
        Pc::RightBracket => 0x30,
        Pc::Backslash => 0x31,
        Pc::Semicolon => 0x33,
        Pc::Apostrophe => 0x34,
        Pc::Backquote => 0x35,
        Pc::Comma => 0x36,
        Pc::Period => 0x37,
        Pc::Slash => 0x38,
        Pc::Insert => 0x49,
        Pc::Home => 0x4a,
        Pc::PageUp => 0x4b,
        Pc::Delete => 0x4c,
        Pc::End => 0x4d,
        Pc::PageDown => 0x4e,
        Pc::Right => 0x4f,
        Pc::Left => 0x50,
        Pc::Down => 0x51,
        Pc::Up => 0x52,
        Pc::LeftCtrl => 0xe0,
        Pc::LeftShift => 0xe1,
        Pc::LeftAlt => 0xe2,
        Pc::RightCtrl => 0xe4,
        Pc::RightShift => 0xe5,
        Pc::RightAlt => 0xe6,
        _ => return None,
    })
}

fn notice(k: Pc) -> Option<Notice> {
    Some(match k {
        Pc::F6 => Notice::Message {
            from: "Ridge group".into(),
            text: "Sam: at the hut, 2 °C and clear".into(),
            chat: 0,
            stranger: false,
        },
        Pc::F7 => Notice::Alarm,
        _ => return None,
    })
}

pub fn run<S: Machine>(sim: &mut Sim<S>, scale: u32) -> Result<(), String> {
    let scale = scale.clamp(1, 8) as usize;
    let (w, h) = (WIDTH as usize * scale, HEIGHT as usize * scale);
    let mut win = Window::new("HandOS", w, h, WindowOptions::default()).map_err(|e| e.to_string())?;
    win.set_target_fps(60);

    let start = Instant::now();
    let first = sim.stage.now;
    let mut screen = vec![PAPER; w * h];
    // Where the finger went down, for the mirrored second one.
    let mut origin: Option<Point> = None;
    let mut fingers: Vec<Point> = Vec::new();
    let mut pictures = 0;
    let mut outer = false;

    while win.is_open() {
        let now = first + start.elapsed().as_millis() as u64;
        sim.stage.now = now;
        let s = &mut sim.stage;
        if s.shell.screen() == Id::Boot {
            let since = now - first;
            s.sys.outside().set_started((since / 15).min(100) as u8);
            s.shell.notify(&mut s.sys, if since > 1500 { Notice::Started } else { Notice::Changed }, now);
        }
        if win.is_key_pressed(Pc::F8, minifb::KeyRepeat::No) {
            outer = !outer;
            if outer { sim.boards.come() } else { sim.boards.go() }
        }
        if outer {
            for k in win.get_keys_released().into_iter().filter_map(usage) {
                sim.boards.key(k, false);
            }
            for k in win.get_keys_pressed(minifb::KeyRepeat::No).into_iter().filter_map(usage) {
                sim.boards.key(k, true);
            }
        }
        for k in win.get_keys_released().into_iter().filter(|_| !outer) {
            if let Some(cap) = switch(k) {
                s.shell.switch(&mut s.sys, cap, false, now);
            }
        }
        for k in win.get_keys_pressed(minifb::KeyRepeat::No).into_iter().filter(|_| !outer) {
            if let Some(cap) = switch(k) {
                s.shell.switch(&mut s.sys, cap, true, now);
            } else if k == Pc::F5 {
                let n = if s.sys.on_usb() { Notice::UsbGone } else { Notice::UsbConnected };
                s.sys.outside().plug(n == Notice::UsbConnected);
                s.shell.notify(&mut s.sys, n, now);
            } else if let Some(n) = notice(k) {
                s.shell.notify(&mut s.sys, n, now);
            } else if k == Pc::F9 {
                pictures += 1;
                let path = PathBuf::from(format!("hand-sim-{pictures}.png"));
                save_png(s.frame(), 1, &path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        for k in win.get_keys_pressed(minifb::KeyRepeat::Yes).into_iter().filter(|_| !outer) {
            if let Some(k) = shortcut(k) {
                s.shell.press(&mut s.sys, k.into(), now);
            }
        }

        let mut touch = Vec::new();
        if win.get_mouse_down(MouseButton::Left)
            && let Some((x, y)) = win.get_unscaled_mouse_pos(MouseMode::Clamp)
        {
            let at = Point::new(x as i32 / scale as i32, y as i32 / scale as i32);
            let from = *origin.get_or_insert(at);
            touch.push(at);
            if win.get_mouse_down(MouseButton::Right) {
                touch.push(Point::new(2 * from.x - at.x + 20, 2 * from.y - at.y));
            }
        } else {
            origin = None;
        }
        if touch != fingers {
            s.shell.touch(&mut s.sys, &touch, now);
            fingers = touch;
        }

        if s.shell.due().is_some_and(|t| now >= t) {
            s.shell.tick(&mut s.sys, now);
        }
        sim.beat();
        while let Some(o) = sim.stage.sys.order() {
            println!("the board: {o:?}");
        }
        if sim.stage.shell.take_dirty() {
            let frame = *sim.stage.frame();
            let white: Vec<bool> = pixels(&frame).collect();
            for (i, p) in screen.iter_mut().enumerate() {
                let at = i / w / scale * WIDTH as usize + i % w / scale;
                *p = if white[at] { PAPER } else { INK };
            }
        }
        win.update_with_buffer(&screen, w, h).map_err(|e| e.to_string())?;
    }
    Ok(())
}
