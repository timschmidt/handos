//! `hand-sim`: HandOS in a window, or pictures of its screens.
#![forbid(unsafe_code)]

#[cfg(feature = "window")]
mod window;

use hand_apps::scenes::{SCENES, Stage};
use hand_apps::services::Flag;
use hand_sim::card::{self, Card};
use hand_sim::machine::{
    Disk, Helpers, Machine, Outside, Real, Sim, audio_model, start, start_unit, start_with_sync, with_bluetooth,
};
use hand_sim::{rune, save_png, script, village};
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
  --store FILE     the real organiser, on this file; it is made if it is not
                   there, and so are FILE-lock, FILE-settings, FILE-hosts,
                   FILE-games, FILE-keyboards, FILE-networks, FILE-past and
                   FILE-wall.
                   Without it, everything is invented and forgotten.
  --map FILE       with --store: this map instead of the made-up village; may
                   be given several times
  --card FILE      with --store: the image of a card; a new one of 1 GB is made
                   if it is not there. Without it, there is a card with a few
                   samples, whose changes are forgotten.
  --put FILE=PATH  with --store: first copies this file to the card, such as
                   book.epub=/Books/book.epub; may be given several times
  --sound          with --store: the music on the card is heard, through the
                   program aplay. Without it, it plays without a sound.
  --shell          with --store: the terminal has a host, This PC, with your
                   own shell. What is typed there, also by a script, happens.
  --ssh            with --store: the terminal connects to the hosts in its list
                   over the network of this PC
  --net            with --store: maps can be downloaded from the server that is
                   set in Maps, and programs can use http, over the network of
                   this PC. The downloads go to the card.
  --sync PORT      with --store: the real handsync can pair and sync with it, at
                   127.0.0.1:PORT; 0 takes any free port and names it. Open
                   Settings, Computers, Pair and run
                   handsync pair 127.0.0.1:PORT FOLDER
  --root CERT      with --net: also trust servers with a certificate signed by
                   this one (PEM or DER), such as a server of your own for
                   trying an app; may be given several times
  --rune           programs run in the real Rune, target/rune/hand-rune, which
                   cargo build --profile rune in crates/hand-rune makes.
                   Without it, only the packet's own programs seem to run.
  --app PATH       with --rune: an app of your own, as a folder, a file or a
                   program; may be given several times
  --app-from PATH  the same from someone else
  --unit           with --store: nothing is invented. The clock, the radios and
                   the settings are those of a device; no network is around.
  --card-reader    with --unit: the firmware has the feature card-reader. The
                   computer at the port is none: see src/usb.rs
  --bluetooth      with --unit: the firmware has the feature bluetooth. Three
                   keyboards are around, which are none: see src/boards.rs
  --pc-clock       the PC's time instead of 24 December 2026, 10:41

In the window the mouse is the finger; the right button adds a second one
opposite the first, for pinching. Letters, space, Enter, Backspace and Shift
are themselves. The other keys of the device:
  Alt        alt               Tab        sym
  Ctrl       mic               Esc        side key
  F4         $                 F9         a picture, hand-sim-N.png
Shortcuts that the device does not have: arrows, Page Up, Page Down, digits.
Events: F5 a computer by USB and away, F6 message, F7 alarm.
F8: the PC's keyboard is the Bluetooth keyboard, if one is paired, and back.
";

struct Options {
    scale: Option<u32>,
    night: bool,
    screen: Option<String>,
    out: Option<PathBuf>,
    all: Option<PathBuf>,
    script: Option<String>,
    store: Option<PathBuf>,
    maps: Vec<PathBuf>,
    card: Option<PathBuf>,
    put: Vec<String>,
    sound: bool,
    shell: bool,
    ssh: bool,
    net: bool,
    sync: Option<u16>,
    roots: Vec<PathBuf>,
    rune: bool,
    /// With whether it is from someone else.
    apps: Vec<(PathBuf, bool)>,
    pc_clock: bool,
    unit: bool,
    bluetooth: bool,
    card_reader: bool,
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
        store: None,
        maps: Vec::new(),
        card: None,
        put: Vec::new(),
        sound: false,
        shell: false,
        ssh: false,
        net: false,
        sync: None,
        roots: Vec::new(),
        rune: false,
        apps: Vec::new(),
        pc_clock: false,
        unit: false,
        bluetooth: false,
        card_reader: false,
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
            "--store" => o.store = Some(value()?.into()),
            "--map" => o.maps.push(value()?.into()),
            "--card" => o.card = Some(value()?.into()),
            "--put" => o.put.push(value()?),
            "--sound" => o.sound = true,
            "--shell" => o.shell = true,
            "--ssh" => o.ssh = true,
            "--net" => o.net = true,
            "--sync" => o.sync = Some(value()?.parse().map_err(|_| "--sync needs the number of a port".to_string())?),
            "--root" => o.roots.push(value()?.into()),
            "--rune" => o.rune = true,
            "--app" => o.apps.push((value()?.into(), false)),
            "--app-from" => o.apps.push((value()?.into(), true)),
            "--pc-clock" => o.pc_clock = true,
            "--unit" => o.unit = true,
            "--bluetooth" => o.bluetooth = true,
            "--card-reader" => o.card_reader = true,
            "--list" => o.list = true,
            "--help" | "-h" => o.help = true,
            _ => return Err(format!("{a}: unknown option, see --help")),
        }
    }
    Ok(o)
}

fn read(p: &PathBuf) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn run() -> Result<(), String> {
    let o = parse()?;
    if !o.roots.is_empty() && !(o.net && o.store.is_some()) {
        return Err("--root needs --net and --store".into());
    }
    if o.unit && (o.store.is_none() || o.sync.is_some()) {
        return Err("--unit needs --store, and goes without --sync".into());
    }
    if o.bluetooth && !o.unit {
        return Err("--bluetooth needs --unit; without that it is always there".into());
    }
    if o.card_reader && !o.unit {
        return Err("--card-reader needs --unit; without that it is always there".into());
    }
    if o.sync.is_some() && o.store.is_none() {
        return Err("--sync needs --store".into());
    }
    let picture = |name: &str, path: PathBuf| {
        let mut s = Stage::new();
        s.sys.rune.desk = rune::invented();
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
    } else if let Some(path) = &o.store {
        let disk = Disk::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut maps = o.maps.iter().map(read).collect::<Result<Vec<_>, _>>()?;
        if maps.is_empty() {
            maps.push(village::build());
        }
        match o.sync {
            None if o.unit => {
                let ready = |b: &mut hand_system::bare::Bare| {
                    if o.bluetooth {
                        with_bluetooth(b)
                    } else {
                        audio_model(b)
                    };
                    b.card_reader = o.card_reader;
                };
                equip(start_unit(disk, maps, ready)?, &o)?
            }
            None => equip(start(disk, maps)?, &o)?,
            Some(port) => equip(start_with_sync(disk, maps, port)?, &o)?,
        }
    } else {
        play(Sim::fake(), &o)?;
    }
    Ok(())
}

/// Gives the services over a store what else is wanted, and runs them.
fn equip<R: Outside>(mut all: (Real<R>, Helpers), o: &Options) -> Result<(), String> {
    if let Some(d) = &all.1.dock {
        eprintln!("hand-sim: handsync finds the device at {}", d.address());
    }
    if o.card.is_some() || !o.put.is_empty() {
        let mut c = o.card.as_ref().map_or_else(|| Ok(Card::sample()), |p| Card::open(p))?;
        for p in &o.put {
            let (from, to) = p.split_once('=').ok_or("--put needs FILE=PATH")?;
            let bytes = std::fs::read(from).map_err(|e| format!("{from}: {e}"))?;
            card::put(&mut c, to, &bytes).map_err(|e| format!("{to}: {e:?}"))?;
        }
        all.1.insert(&mut all.0, Some(c)).map_err(|e| format!("the card cannot be used: {e:?}"))?;
    }
    if o.sound {
        all.1.jukebox.listen();
    }
    if o.shell {
        let program = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
        all.1.allow_shell(&mut all.0, program);
    }
    if o.ssh {
        all.1.allow_ssh().map_err(|e| format!("no network: {e}"))?;
    }
    if o.net {
        let mut roots = Vec::new();
        for p in &o.roots {
            let file = read(p)?;
            roots.extend(hand_sim::net::certificates(&file).map_err(|e| format!("{}: {e}", p.display()))?);
        }
        all.1.allow_net(&roots.iter().map(Vec::as_slice).collect::<Vec<_>>())?;
    }
    play(Sim::new(all), o)
}

/// A script or a window.
fn play<S: Machine>(mut sim: Sim<S>, o: &Options) -> Result<(), String> {
    sim.stage.sys.set_flag(Flag::Night, o.night);
    if o.rune {
        let engine = rune::built().ok_or("no engine: run cargo build --profile rune in crates/hand-rune")?;
        sim.use_rune(&engine)?;
    }
    for (path, foreign) in &o.apps {
        rune::install(&mut sim.stage.sys, path, *foreign)?;
    }
    if o.pc_clock {
        sim.use_pc_clock();
    }
    if let Some(text) = &o.script {
        script::run(&mut sim, text, o.scale.unwrap_or(1))?;
        return sim.switch_off();
    }
    #[cfg(feature = "window")]
    return window::run(&mut sim, o.scale.unwrap_or(2)).and_then(|()| sim.switch_off());
    #[cfg(not(feature = "window"))]
    Err("built without a window, see --help".into())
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
