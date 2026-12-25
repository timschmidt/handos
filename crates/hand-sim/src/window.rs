//! The window: the mouse is a finger, the PC's keyboard the device's.

use hand_apps::fake::Fake;
use hand_apps::{Notice, Shell};
use hand_sim::{pixels, save_png};
use hand_ui::tokens::screen::{HEIGHT, WIDTH};
use hand_ui::{Key, Panel, Point, Switch, WORDS};
use minifb::{Key as Pc, MouseButton, MouseMode, Window, WindowOptions};
use std::path::PathBuf;
use std::time::{Duration, Instant};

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

fn notice(k: Pc) -> Option<Notice> {
    Some(match k {
        Pc::F5 => Notice::UsbConnected,
        Pc::F6 => {
            Notice::Message { from: "Ridge group".into(), text: "Sam: at the hut, 2 °C and clear".into(), chat: 0 }
        }
        Pc::F7 => Notice::Alarm,
        _ => return None,
    })
}

pub fn run(scale: u32, night: bool) -> Result<(), String> {
    let scale = scale.clamp(1, 8) as usize;
    let (w, h) = (WIDTH as usize * scale, HEIGHT as usize * scale);
    let mut win = Window::new("HandOS", w, h, WindowOptions::default()).map_err(|e| e.to_string())?;
    win.set_target_fps(60);

    let start = Instant::now();
    let mut tenth = 0;
    let mut sys = Fake::new();
    sys.flags[0] = night;
    let mut shell = Shell::new(&mut sys, 0);
    let mut frame = [0u32; WORDS];
    let mut screen = vec![PAPER; w * h];
    // Where the finger went down, for the mirrored second one.
    let mut origin: Option<Point> = None;
    let mut fingers: Vec<Point> = Vec::new();
    let mut minute = Duration::from_secs(60);
    let mut pictures = 0;

    while win.is_open() {
        let now = start.elapsed().as_millis() as u64;
        if shell.screen() == hand_apps::Id::Boot {
            sys.started = (now / 15).min(100) as u8;
            shell.notify(&mut sys, if now > 1500 { Notice::Started } else { Notice::Changed }, now);
        }
        for k in win.get_keys_released() {
            if let Some(s) = switch(k) {
                shell.switch(&mut sys, s, false, now);
            }
        }
        for k in win.get_keys_pressed(minifb::KeyRepeat::No) {
            if let Some(s) = switch(k) {
                shell.switch(&mut sys, s, true, now);
            } else if let Some(n) = notice(k) {
                shell.notify(&mut sys, n, now);
            } else if k == Pc::F9 {
                pictures += 1;
                let path = PathBuf::from(format!("hand-sim-{pictures}.png"));
                save_png(&frame, 1, &path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        for k in win.get_keys_pressed(minifb::KeyRepeat::Yes) {
            if let Some(k) = shortcut(k) {
                shell.press(&mut sys, k.into(), now);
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
            shell.touch(&mut sys, &touch, now);
            fingers = touch;
        }

        sys.pass((now / 100 - tenth) as u32);
        tenth = now / 100;
        if start.elapsed() >= minute {
            minute += Duration::from_secs(60);
            sys.now.minute = (sys.now.minute + 1) % 60;
            sys.now.hour = (sys.now.hour + u8::from(sys.now.minute == 0)) % 24;
            shell.notify(&mut sys, Notice::Minute, now);
        }
        if shell.due().is_some_and(|t| now >= t) {
            shell.tick(&mut sys, now);
        }
        if shell.take_dirty() {
            shell.draw(&mut sys, &mut Panel(&mut frame), now);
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
