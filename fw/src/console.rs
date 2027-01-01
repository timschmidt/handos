//! Commands from the USB serial port, for the bench: see [`run`]. They come
//! through [`crate::port`].
#[cfg(not(feature = "lora-trial"))]
use crate::lora;
use crate::{
    card, hardware, input, last, light, memory, motion, net, panel, parts, port, post, put,
    restart::{self, How},
    sound, ssh, trial, tunnel, ui,
};
use embassy_time::Timer;
use uc8253::Frame;

fn number(word: Option<&str>) -> u32 {
    word.and_then(|w| w.parse().ok()).unwrap_or(0)
}

/// The interface stores what it has first. If it does not answer, or if there
/// is none, it goes without.
async fn again(how: How) {
    println!("hand_ok");
    if parts::has(parts::SERVICES) {
        input::offer(input::What::Restart(how));
        Timer::after_secs(4).await;
    }
    println!("hand_error {}", restart::go(how).await);
}

/// `key NAME...`, `down NAME`, `up NAME`, `tap X Y [MS]`, `drag X Y X Y [MS]`
/// do what a person would; `later MS COMMAND; MS COMMAND...` does it after so
/// long, also while a computer syncs. `state` names the open screen, `shot` prints its
/// pixels, `stats` tells what was measured since the last `stats`, `memory`
/// how full it is, `motion N` sets how the panel takes boosted black back while
/// something moves (8 at the start, 0: in long refreshes, as it was), `buzz`
/// tries the motor once, `probe` lists the chips. `sound` tells what the sound
/// output counted since the last `sound`, `sound tone HERTZ MS PERCENT` plays a
/// sine of so much of full scale, `sound erase` one of 10 % while a spare sector
/// is erased, `sound off` ends all that sounds.
/// `stride N [STAY]` drives moving pictures with N = 4, 8, 12, 16 or 20 pulses
/// at once, each picture for STAY refreshes; `stride 0` in short refreshes
/// only, `stride` alone as after the start. `shake [N]` evens out white without a
/// flash, `clean` does it with the factory's waveform, `even` with all black
/// after that.
/// `card [SECTORS]` looks at the card and reads so much, `card try` writes a
/// file of 256 KB, compares and removes it; `put PATH SIZE` takes a file from
/// `tools/bench.py put`; `scan [N]` looks for
/// networks, `bluetooth` says if its controller runs, if it is built in, `ssh`
/// and `post` say how they go,
/// `join NAME|PASSWORD` joins one, `leave` leaves and forgets it, `radio off`
/// ends all that.
///
/// `light SCREEN KEYS` lights both with so many percent, `light` alone gives
/// them back to the settings. `sensor` tells what the motion sensor feels: g
/// times 4096, which edge is up, and its count of steps. `battery PERCENT`
/// plays a battery that is so full and not on USB, `battery` alone ends that
/// and prints what the gauge says, and how it was told the size of the cell.
/// `battery again` tells it once more after it has refused.
///
/// `lora look` gives the LoRa chip its supply, asks it who it is and takes the
/// supply away again, without listening. `lora` tells what it does and what it
/// has heard; it listens only while the owner has it on. `lora floor [KHZ...]`
/// tells how loud it is on some frequencies: least, middle and most in dBm.
/// `lora compare [KHZ...]` does it in the mesh's narrow channel, once without
/// breaks and once in turns. `lora steady` listens without breaks, `lora turns`
/// sleeps in between, `lora auto` does what the firmware thinks best, as after
/// the start. Nothing here can send, see [`crate::lora`].
///
/// `boot` tells how this start came about and how far the last one came.
/// `start [PART...]` restarts with those parts only, see [`crate::parts`];
/// `start all` with everything. `install` restarts into the chip's own loader.
/// `off SECONDS`, only with the feature `off-timer`, switches the device off for so long: it
/// leaves USB meanwhile, and the side key wakes it too.
/// `doze SECONDS [motion]`, only with the feature `doze-trial`, plays that USB is unplugged, so that the device
/// sleeps, `doze stuck` has the watchdog end a sleep, `doze compare` measures the slow oscillator, and `doze` tells how the
/// last trial went: see `nap.rs`.
/// `update FILE [BUILD]` installs a signed file from the card, with BUILD also
/// if it is not newer; `start all` runs it.
pub async fn run() {
    let shot = memory::psram().write(Frame::white());
    loop {
        let line = port::LINES.receive().await;
        let mut words = line.text().split_whitespace();
        let Some(command) = words.next() else { continue };
        if input::act(command, words.clone()).await {
            continue;
        }
        match command {
            "state" => println!("hand_state {:?}", ui::open()),
            // Its answers are not heard if a computer has the port by then.
            "later" => {
                println!("hand_ok");
                for part in line.text().split_once("later").map_or("", |l| l.1).split(';') {
                    let mut words = part.split_whitespace();
                    Timer::after_millis(number(words.next()).min(60_000).into()).await;
                    if let Some(command) = words.next() {
                        input::act(command, words).await;
                    }
                }
            }
            "stats" => {
                let ui = ui::take_stats();
                let rate = ui.rate();
                // Sum and maximum of each part, in microseconds.
                println!("hand_parts rounds={}{:?}", ui.rounds, ui.spent);
                port::report();
                println!("hand_stats pictures_per_s={}.{} {:?} {ui:?}", rate / 10, rate % 10, panel::take_stats());
            }
            "memory" => memory::report(),
            "boot" => {
                last::story();
                let [first, usable] = ui::seen();
                let whole = panel::ON_GLASS.load(core::sync::atomic::Ordering::Relaxed);
                println!(
                    "hand_boot first_picture_ms={first} usable_ms={usable} on_glass_ms={whole} glass={}",
                    panel::way()
                );
                println!("hand_boot on_trial={} parts={:#08b}", trial::is_on(), parts::on());
                println!("hand_ok");
            }
            "start" if parts::ask(&mut words) => again(How::Again).await,
            "start" => println!("hand_error no such part"),
            "install" => again(How::Install).await,
            #[cfg(feature = "off-timer")]
            "off" => match number(words.next()) {
                secs @ 5..=3600 => {
                    println!("hand_ok");
                    input::send(input::What::Off(crate::off::Wake::Secs(secs))).await;
                }
                _ => println!("hand_error off SECONDS, 5 to 3600"),
            },
            #[cfg(feature = "doze-trial")]
            "doze" => crate::nap::command(words),
            "put" => {
                if !put::ask(&line.text().trim_start()[command.len()..]) {
                    println!("hand_error put PATH SIZE");
                }
            }
            "update" => {
                let Some(path) = words.next().and_then(|w| w.parse().ok()) else {
                    println!("hand_error update FILE [BUILD]");
                    continue;
                };
                card::UPDATE.signal((path, words.next().and_then(|n| n.parse().ok())));
                println!("hand_ok");
            }
            "motion" => {
                panel::ORDERS.send(panel::Order::Motion(number(words.next()).min(255) as u8)).await;
                println!("hand_ok");
            }
            "stride" => {
                let Some(pulses) = words.next() else {
                    panel::ORDERS.send(panel::Order::Stride(panel::Strides::Auto)).await;
                    println!("hand_ok");
                    continue;
                };
                let pulses = number(Some(pulses));
                let stay = number(words.next()).clamp(1, 9) as u8;
                if pulses > 20 || !pulses.is_multiple_of(4) {
                    println!("hand_error 0, 4, 8, 12, 16 or 20");
                    continue;
                }
                let fixed = panel::Strides::Fixed((pulses > 0).then_some(pulses as u8), stay);
                panel::ORDERS.send(panel::Order::Stride(fixed)).await;
                println!("hand_ok");
            }
            "shake" => {
                let n = number(words.next()).min(32) as u8;
                panel::ORDERS.send(panel::Order::Shake(if n == 0 { 8 } else { n })).await;
            }
            "even" => panel::ORDERS.send(panel::Order::Even).await,
            "clean" => panel::ORDERS.send(panel::Order::Clean).await,
            "shot" => {
                panel::copy(shot);
                // Short lines, so that a frame is never held up for long.
                for row in shot.words().chunks(15) {
                    let mut text = heapless::String::<128>::new();
                    for w in row {
                        use core::fmt::Write;
                        _ = write!(text, "{:08x}", w.swap_bytes());
                    }
                    println!("hand_shot {text}");
                }
                println!("hand_shot_end");
            }
            "sound" => sound::command(words).await,
            "light" => {
                let fixed = words.next().map(|w| [number(Some(w)).min(100) as u8, number(words.next()).min(100) as u8]);
                light::fix(fixed);
                println!("hand_ok");
            }
            "battery" => {
                match words.next() {
                    Some("again") => crate::live::teach_again(),
                    word => crate::live::play_battery(word.and_then(|w| w.parse().ok())),
                }
                println!("hand_ok");
            }
            "sensor" => motion::show().await,
            #[cfg(feature = "lora-trial")]
            "lora" => {
                if words.next() == Some("send-the-test-packets") {
                    println!("hand_ok");
                    crate::lora_trial::NOW.signal(());
                } else {
                    println!("hand_error lora send-the-test-packets");
                }
            }
            #[cfg(not(feature = "lora-trial"))]
            "lora" => {
                let ask = match words.next() {
                    None => lora::Ask::Tell,
                    Some("look") => lora::Ask::Look,
                    Some("steady") => lora::Ask::How(Some(true)),
                    Some("turns") => lora::Ask::How(Some(false)),
                    Some("auto") => lora::Ask::How(None),
                    Some(what @ ("floor" | "compare")) => {
                        let all: lora::Places = words.by_ref().take(16).map(|w| number(Some(w))).collect();
                        let or = |known: &[u32]| if all.is_empty() { known.iter().copied().collect() } else { all };
                        if what == "floor" {
                            lora::Ask::Floor(or(&lora::PLACES))
                        } else {
                            lora::Ask::Compare(or(&lora::FEW))
                        }
                    }
                    Some(_) => {
                        println!("hand_error lora [look | floor [KHZ...] | compare [KHZ...] | steady | turns | auto]");
                        continue;
                    }
                };
                println!("hand_ok");
                lora::ASK.send(ask).await;
            }
            "buzz" => hardware::ASK.send(hardware::Ask::Buzz).await,
            "card" => match words.next() {
                Some("try") => card::TRY.signal(card::Try::Speed),
                n => card::LOOK.signal(card::Want::Look(number(n))),
            },
            #[cfg(feature = "card-reader")]
            "reader" => crate::reader::command(words),
            "scan" => net::ASK.send(net::Ask::Scan(number(words.next()).max(1))).await,
            #[cfg(feature = "bluetooth")]
            "bluetooth" => crate::bluetooth::report(),
            "ssh" => ssh::report(),
            "vpn" => tunnel::report(),
            "post" => post::report(),
            "join" => {
                let all = line.text().split_once(' ').map_or("", |l| l.1.trim_start());
                let (name, password) = all.split_once('|').unwrap_or((all, ""));
                match (heapless::String::try_from(name), password.try_into()) {
                    (Ok(name), Ok(password)) if !name.is_empty() => {
                        println!("hand_ok");
                        net::ASK.send(net::Ask::Join(net::Network { name, password })).await;
                    }
                    _ => println!("hand_error no name, or too long"),
                }
            }
            "leave" => net::ASK.send(net::Ask::Leave).await,
            "radio" => net::ASK.send(net::Ask::Off).await,
            "probe" => hardware::ASK.send(hardware::Ask::Probe).await,
            #[cfg(feature = "lab")]
            "rune" | "work" => {
                println!("hand_ok");
                crate::rune_lab::ASK.send(line).await;
            }
            "panic" => crate::wanted::command(words.next()).await,
            // Core 0 stands still: the watchdog has to notice.
            #[cfg(feature = "lab")]
            "hang" => {
                println!("hand_ok");
                loop {
                    core::hint::spin_loop();
                }
            }
            #[cfg(feature = "lab")]
            "flash" => crate::flash_lab::run().await,
            #[cfg(feature = "measure")]
            "measure" => {
                memory::repaint_large();
                memory::with_large_stack(move || {
                    crate::measure::run(line.text().split_ascii_whitespace().nth(1).unwrap_or(""))
                });
                println!("hand_done");
            }
            #[cfg(feature = "glass")]
            "pages" => println!("hand_count {}", crate::lab::NAMES.len()),
            #[cfg(feature = "glass")]
            _ => panel::ORDERS.send(panel::Order::Lab(line)).await,
            #[cfg(not(feature = "glass"))]
            _ => println!("hand_error unknown command"),
        }
    }
}
