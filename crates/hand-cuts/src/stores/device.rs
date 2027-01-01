//! What the screens change, through the system as the firmware puts it together: settings, hosts of the terminal,
//! networks of Wi-Fi, the tunnel, Bluetooth keyboards.
use crate::chip::Chip;
use crate::unit::{self, System, settle};
use crate::{Dice, Medium, Store, Sum, Truth};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use hand_apps::services::*;
use hand_apps::zones;
use hand_blue::line::{FOUND as BOARDS, Found, News as BlueNews, Order as BlueOrder};
use hand_blue::{Address, Bond};
use hand_net::wifi::Offers;
use hand_system::hosts::Place;
use hand_system::nets::{Do, FOUND, Line, News, Order, Report, Seen, Ssid};
use hand_system::{keyboards, vpn};
use hand_ui::Str;
use std::collections::HashMap;
use std::fmt::Debug;

/// One kind of it.
pub trait Part {
    type State: Clone + Debug + PartialEq + Default;
    /// [`System::not_kept`] says so if something cannot be written.
    const TELLS: bool = true;
    /// Started as the owner would have it.
    fn start(_: &mut System<'_>) {}
    /// The owner does one thing. What may be seen on the way to it goes to `seen`. False: they are told that it was
    /// not kept.
    fn act(sys: &mut System<'_>, dice: &mut Dice, now: &Self::State, seen: &mut Vec<Self::State>) -> bool;
    /// All of it, as the screens or the radio get it. Changes nothing in the flash.
    ///
    /// # Errors
    /// What is broken.
    fn look(sys: &mut System<'_>) -> Result<Self::State, String>;
}

/// A device on which `P` is used.
pub struct On<P: Part> {
    /// What came of each thing that was done with the power on, by the dice before it: what is seen on the way, and
    /// then. Without power nobody can look.
    plan: HashMap<u64, Vec<P::State>>,
}

impl<P: Part> Store for On<P> {
    type Medium = Chip;
    type State = P::State;

    fn begin(dice: &mut Dice) -> (Self, Chip, P::State) {
        let (chip, mut s) = (unit::chip(), Self { plan: HashMap::new() });
        // The first start makes the lock and the stores.
        unit::with(&chip, |sys| settle(sys, 10_000));
        let mut truth = Truth::new(s.read(&chip).expect("a new device"));
        for _ in 0..12 {
            s.work(&chip, dice, &mut truth);
        }
        (s, chip, truth.sure)
    }

    fn work(&mut self, m: &Chip, dice: &mut Dice, truth: &mut Truth<P::State>) {
        unit::with(m, |sys| {
            P::start(sys);
            for i in 1..=3 {
                if m.is_off() {
                    return;
                }
                let (before, mut steps) = (dice.0, Vec::new());
                let well = P::act(sys, dice, &truth.sure, &mut steps);
                settle(sys, 10_000 * i);
                let failed = sys.not_kept() || !well || !P::TELLS && m.is_off();
                if m.is_off() {
                    steps.clone_from(&self.plan[&before]);
                } else {
                    steps.push(P::look(sys).expect("it was just made"));
                    self.plan.insert(before, steps.clone());
                }
                truth.maybe.extend(steps);
                if failed {
                    truth.error = Some("not kept".into());
                    return;
                }
                truth.done();
            }
        });
    }

    fn read(&mut self, m: &Chip) -> Result<P::State, String> {
        unit::with(m, |sys| {
            P::start(sys);
            P::look(sys)
        })
        .unwrap_or_else(|| Err("no power".into()))
    }
}

pub fn word<const N: usize>(dice: &mut Dice) -> Str<N> {
    let n = 1 + dice.below(N.min(40) - 1);
    (0..n).map(|_| char::from(b'a' + dice.below(26) as u8)).collect::<String>().as_str().into()
}

/// Settings, alarms and cities.
pub struct Choices;

const PREFS: [Pref; 6] =
    [Pref::LightTime, Pref::Movement, Pref::Vibrate, Pref::MessageSound, Pref::EnterSends, Pref::LockAfter];

impl Part for Choices {
    type State = Vec<String>;

    fn act(sys: &mut System<'_>, dice: &mut Dice, _: &Self::State, _: &mut Vec<Self::State>) -> bool {
        match dice.below(8) {
            0 | 1 => sys.set_pref(PREFS[dice.below(PREFS.len())], dice.below(3) as i32),
            2 => sys.set_mesh_name(&word::<16>(dice)),
            3 => sys.trash_wake(dice.below(4)),
            4 => sys.trash_city(dice.below(4)),
            5 => {
                _ = {
                    let zones: Vec<i32> = (1000..1600).filter(|z| zones::Place::chosen(*z).is_some()).collect();
                    sys.add_city(zones[dice.below(zones.len())])
                }
            }
            _ => {
                let days = dice.below(128) as u8;
                let w = Wake { minute: dice.below(1440) as u16, name: word(dice), days, on: true, ..Wake::default() };
                let i = dice.below(6);
                if sys.wake(i).is_some() {
                    sys.set_wake(i, &w);
                } else {
                    sys.add_wake(&w);
                }
            }
        }
        true
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let mut all: Vec<String> = PREFS.iter().map(|p| sys.pref(*p).to_string()).collect();
        all.push(sys.mesh_name().to_string());
        // Their order is that of their times, and equal ones may change places.
        let wakes = (0..).map_while(|i| sys.wake(i)).map(|w| format!("{} {} {}", w.minute, w.days, &*w.name));
        let mut wakes: Vec<String> = wakes.collect();
        wakes.sort();
        all.extend(wakes);
        all.extend((0..).map_while(|i| sys.city(i)).map(|c| format!("zone {}", c.zone)));
        Ok(all)
    }
}

/// The hosts of the terminal, with the keys that they have shown.
pub struct Hosts;

impl Part for Hosts {
    type State = Vec<(Sum, Option<u8>)>;

    fn act(sys: &mut System<'_>, dice: &mut Dice, now: &Self::State, seen: &mut Vec<Self::State>) -> bool {
        let n = now.len();
        match dice.below(6) {
            0 if n > 4 => sys.trash_host(dice.below(n)),
            1 => sys.restore_host(),
            2 if n > 0 => {
                let HostForm { address, port, via, .. } = sys.host_form(dice.below(n)).expect("it is in the list");
                sys.console.hosts.learn(&Place { address, port, via }, [dice.next() as u8; 32]);
            }
            _ => {
                let (port, key) = (1 + dice.below(60_000) as u16, Some(1 + dice.below(99) as u32));
                let (name, address) = (word(dice), word(dice));
                let (user, command, old_is_fine) = (word(dice), word(dice), false);
                let via = if dice.below(2) == 0 { sys.console.hosts.id(dice.below(n.max(1))) } else { None };
                let telnet = dice.below(4) == 0;
                let f = HostForm { name, address, port, user, key, command, old_is_fine, via, telnet };
                // With all places taken this changes the last one.
                let at = dice.below(n + 1).min(9);
                let before = Self::look(sys).expect("it can be read");
                sys.set_host(at, &f);
                // Those that went by a deleted host let go of it first, one by one.
                let mut way = Self::look(sys).expect("it can be read");
                if way.len() > before.len() {
                    way.pop();
                }
                if way.len() == before.len() {
                    let apart: Vec<usize> = (0..way.len()).filter(|i| *i != at && way[*i] != before[*i]).collect();
                    let mut one = before;
                    for i in apart {
                        one[i] = way[i].clone();
                        seen.push(one.clone());
                    }
                }
            }
        }
        true
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let hosts = &sys.console.hosts;
        Ok((0..hosts.len())
            .filter_map(|i| hosts.get(i))
            .map(|h| (Sum::of(format!("{:?}", h.form)), h.known.map(|k| k[0])))
            .collect())
    }
}

/// The networks of Wi-Fi with their passwords.
pub struct Nets;

const NETS: [&str; 5] = ["home", "office", "the cafe at the corner", "ship", "phone"];

/// The radio of Wi-Fi, which answers at once.
fn air(sys: &mut System<'_>, line: &Line<NoopRawMutex>) -> Option<Order> {
    sys.exchange_nets(line, true);
    line.orders.try_receive().ok()
}

fn around(sys: &mut System<'_>, line: &Line<NoopRawMutex>) {
    let mut ms = 500_000;
    loop {
        ms += 20_000;
        unit::time(sys, ms);
        let Some(o) = air(sys, line) else { continue };
        let news = match o.what {
            Do::Look => {
                let mut all = [None; FOUND];
                for (to, name) in all.iter_mut().zip(NETS) {
                    let ssid = Ssid::new(name.as_bytes()).expect("a short name");
                    *to = Some(Seen { ssid, offers: Offers::Wpa2, signal: -50 });
                }
                News::Seen(all)
            }
            _ => News::Done,
        };
        let seen = matches!(news, News::Seen(_));
        assert!(line.reports.try_send(Report { id: o.id, news }).is_ok());
        if seen {
            while air(sys, line).is_some() {}
            return;
        }
    }
}

/// What the radio is told to join, if the owner taps this one.
fn taps(sys: &mut System<'_>, line: &Line<NoopRawMutex>, name: &str, password: &str) -> Option<(u8, String)> {
    let row = (0..sys.networks()).find(|i| sys.network(*i).is_some_and(|n| &*n.name == name))?;
    sys.join(row, password);
    let mut last = None;
    while let Some(o) = air(sys, line) {
        if let Do::Join(w) = o.what {
            last = Some((o.id, w.password.map_or(String::new(), |p| p.as_str().to_owned())));
        }
    }
    last
}

impl Part for Nets {
    type State = Vec<(String, String)>;

    fn start(sys: &mut System<'_>) {
        sys.rest.radios[Radio::Wifi as usize] = Some(true);
    }

    fn act(sys: &mut System<'_>, dice: &mut Dice, _: &Self::State, _: &mut Vec<Self::State>) -> bool {
        let (line, name) = (Line::new(), NETS[dice.below(NETS.len())]);
        around(sys, &line);
        if dice.below(4) == 0 {
            let row = (0..sys.networks()).find(|i| sys.network(*i).is_some_and(|n| &*n.name == name && n.saved));
            if let Some(row) = row {
                sys.forget(row);
            }
            return true;
        }
        let password = format!("password {}", dice.below(1000));
        let (id, _) = taps(sys, &line, name, &password).expect("it can be joined");
        assert!(line.reports.try_send(Report { id, news: News::Joined }).is_ok());
        air(sys, &line);
        true
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let line = Line::new();
        around(sys, &line);
        let mut all = Vec::new();
        for name in NETS {
            let saved = (0..sys.networks()).filter_map(|i| sys.network(i)).any(|n| &*n.name == name && n.saved);
            if saved {
                let password = taps(sys, &line, name, "").ok_or_else(|| format!("{name} has lost its password"))?.1;
                all.push((name.to_owned(), password));
            }
        }
        Ok(all)
    }
}

/// The tunnel: where it leads, whether it is on, and whether all goes through it.
pub struct Tunnel;

impl Part for Tunnel {
    type State = Option<(String, bool, bool)>;

    fn act(sys: &mut System<'_>, dice: &mut Dice, now: &Self::State, seen: &mut Vec<Self::State>) -> bool {
        let mut well = true;
        match (dice.below(5), now) {
            (0, Some(_)) => sys.forget_vpn(),
            (1 | 2, Some(_)) => sys.set_vpn(dice.below(2) == 0, dice.below(2) == 0),
            _ => {
                let key = "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI=";
                let host = format!("{}.example.org", &*word::<8>(dice));
                let f = VpnForm {
                    host: host.as_str().into(),
                    peer: key.into(),
                    own: key.into(),
                    address: "10.0.0.2/32".into(),
                    ..VpnForm::default()
                };
                well = sys.save_vpn(&f).is_ok();
                if now.is_none() {
                    // It is there before it is switched on.
                    seen.push(Some((host, false, false)));
                }
            }
        }
        sys.exchange_vpn(&vpn::line::Line::<NoopRawMutex>::new());
        well
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let Some(v) = sys.vpn() else { return Ok(None) };
        let f = sys.vpn_form();
        if f.host.is_empty() {
            return Err("a tunnel that leads nowhere".into());
        }
        Ok(Some((f.host.to_string(), v.on, v.all)))
    }
}

/// Bluetooth keyboards, and the address that they know us by.
pub struct Keyboards;

/// Until the radio has nothing to do; says what it was told when it was switched on.
fn blue(sys: &mut System<'_>, line: &keyboards::Line<NoopRawMutex>) -> Option<BlueOrder> {
    let mut on = None;
    for _ in 0..4 {
        let now = keyboards::Now { ms: 1000, watched: true, used: 1000, plugged: true };
        sys.exchange_keyboards(line, now);
        while let Ok(o) = line.orders.try_receive() {
            match o {
                BlueOrder::On { .. } => {
                    assert!(line.news.try_send(BlueNews::On).is_ok());
                    on = Some(o);
                }
                BlueOrder::Off => assert!(line.news.try_send(BlueNews::Off(true)).is_ok()),
                _ => {}
            }
        }
    }
    on
}

fn off(sys: &mut System<'_>, line: &keyboards::Line<NoopRawMutex>) {
    sys.rest.radios[Radio::Bluetooth as usize] = Some(false);
    blue(sys, line);
    sys.rest.radios[Radio::Bluetooth as usize] = Some(true);
}

impl Part for Keyboards {
    type State = Option<(Address, Vec<(String, Address, [u8; 16])>)>;

    fn start(sys: &mut System<'_>) {
        sys.rest.radios[Radio::Bluetooth as usize] = Some(true);
    }

    fn act(sys: &mut System<'_>, dice: &mut Dice, now: &Self::State, _: &mut Vec<Self::State>) -> bool {
        let line = keyboards::Line::new();
        off(sys, &line);
        blue(sys, &line);
        let n = now.as_ref().map_or(0, |n| n.1.len());
        if n == 4 || n > 0 && dice.below(2) == 0 {
            let which = sys.keyboard(dice.below(n)).filter(|k| k.paired).expect("the paired ones come first");
            sys.forget_keyboard(which.id);
        } else {
            let bytes = std::array::from_fn(|i| if i == 5 { 0xc0 } else { dice.next() as u8 });
            let (address, name) = (Address { bytes, random: true }, format!("Board {}", dice.below(1000)));
            let mut all = [None; BOARDS];
            all[0] = Some(Found { address, name: name.as_str().into(), signal: -50 });
            assert!(line.news.try_send(BlueNews::Seen(all)).is_ok());
            blue(sys, &line);
            let row = (0..sys.keyboards()).filter_map(|i| sys.keyboard(i)).find(|k| !k.paired && *k.name == *name);
            sys.pair_keyboard(row.expect("it was found").id);
            blue(sys, &line);
            assert!(line.news.try_send(BlueNews::Passkey(1234)).is_ok());
            blue(sys, &line);
            let key = std::array::from_fn(|_| dice.next() as u8);
            let bond = Bond { name: name.as_str().into(), address, identity: None, key, checked: true };
            assert!(line.news.try_send(BlueNews::Paired(bond)).is_ok());
        }
        blue(sys, &line);
        true
    }

    fn look(sys: &mut System<'_>) -> Result<Self::State, String> {
        let line = keyboards::Line::new();
        off(sys, &line);
        let Some(BlueOrder::On { own, bonds }) = blue(sys, &line) else { return Err("the radio stays off".into()) };
        let all = bonds.iter().flatten().map(|b| (b.name.to_string(), b.address, b.key));
        // Who we are matters only to whom we are known.
        Ok(Some((own, all.collect::<Vec<_>>())).filter(|s| !s.1.is_empty()))
    }
}
