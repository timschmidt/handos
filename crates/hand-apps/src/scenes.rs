//! The packet's screens as states of a running shell.
//!
//! Each scene is reached the way its owner would reach it, by keys and
//! touches, so drawing one also tests the way there. Used by the golden
//! tests, by `hand-sim --screen`, and to show screens on the panel. A
//! [`Stage`] drives real services in the same way.

use crate::fake::{Fake, exchange::FILE as IMPORT};
use crate::screen::Notice;
use crate::services::{
    Age, Agenda, AppAsk, AreaPlan, Back, BackupState, Bench, CalcState, CardFault, CardUse, Change, Changes,
    Collection, Console as _, Cycle, Delivery, Drawer, Errand, ExchangeState, FarFiles, FarNews, Field, Finding, Fresh,
    Health, HostForm, Incoming, Intake, KeyboardStep, KeyboardTrouble, Lent, Login, Look, Maps, Modem, Moment, Offer,
    Outgoing, Pairing, Post, Pref, Quest, Receiving, Record, Records, Repeat, Saving, Search, SentTime, Settings,
    Shows, Space, SyncNews, System, Tape, Test, Tested, Times, Trip, Trouble, Until, UpdateState, Verdict, VpnFile,
    VpnWay, Wants, Way,
};
use crate::{Id, Shell};
use hand_ui::{Key, Panel, Point, SCREEN, Str, Surface, Switch, Told, WORDS};

/// A shell, its system and a clock that the scene advances.
pub struct Stage<S = Fake> {
    pub shell: Shell,
    pub sys: S,
    pub now: u64,
    frame: [u32; WORDS],
}

/// The event of the packet's editing screens.
const LUNCH: u32 = 9;

type Scene = fn(&mut Stage);

/// The update of the pictures.
fn next() -> Offer {
    Offer { version: "0.2.0".into(), build: 12, kb: 4730, age: Age::Newer, shows: Shows::Both, apps_rest: false }
}

fn fresh() -> Fresh {
    Fresh { version: next().version, kb: next().kb }
}

/// A long message, the same as in `design/tools/story.py`.
const LETTER: &str = "\
We are back from the ridge, and it was worth every step.\n\n\
Start before eight. The first hour is in the shade, and the bridge is slippery until the sun is there. Take the left path at the cairn: the right one ends at the old quarry.\n\n\
The hut is open. The key hangs where it always did, there is gas for three days, and somebody has left a pack of candles. Water only from the upper spring.\n\n\
The repeater answers from the saddle on, and from the hut itself if you stand at the west window. I left my old whip there for you.\n\n\
The door sticks. Lift it by the handle and push low, and it opens without a sound.\n\n\
Two warnings. The cable at the second pylon hangs low, so keep to the wall side. And the dog at the last farm is loud, but it only wants to be talked to.\n\n\
If the wind turns to the west, do not wait for the evening: the ladder ices over within the hour, and the way round by the road takes three.\n\n\
Bring back the rope, the small stove and my blue cup, please. And write when you are down again, however late it is.";

/// Every scene, by the name of its picture in `design/screens`.
pub static SCENES: [(&str, Scene); 311] = [
    ("01-boot", |_| {}),
    ("02-launcher", |s| {
        s.home();
        s.keys(&[Key::Right, Key::Right, Key::Right, Key::Down]);
    }),
    ("03-lock", |s| {
        s.home();
        s.keys(&[Key::Lock]);
    }),
    ("03b-lock-picture", |s| {
        s.sys.media.on_lock = Some((0, Look::WHOLE));
        s.home();
        s.keys(&[Key::Lock]);
    }),
    ("04-quick-panel", |s| {
        s.home();
        s.swipe(Point::new(100, 10), Point::new(100, 150));
    }),
    ("04b-quick-panel-keys", |s| {
        s.sys.screen_light = false;
        s.home();
        s.swipe(Point::new(100, 10), Point::new(100, 150));
    }),
    ("05-menu", |s| {
        s.open(Id::NoteEdit, 0);
        s.keys(&[Key::Menu, Key::Down, Key::Down, Key::Down, Key::Down]);
    }),
    ("06-dialog", |s| {
        s.open(Id::Notes, 0);
        s.keys(&[Key::Command('T')]);
    }),
    ("07-find", |s| {
        s.open(Id::Find, 0);
        s.type_text("ridge");
    }),
    ("08-symbols", |s| {
        s.terminal();
        s.switch(Switch::Sym);
        s.switch(Switch::Sym);
        s.keys(&[Key::Right; 9]);
    }),
    ("09-settings", |s| {
        s.open(Id::Settings, 0);
    }),
    ("10-radios", |s| {
        s.home();
        s.open(Id::Settings, 0);
        s.tap(100, 40);
    }),
    ("10h-mesh", |s| {
        s.open(Id::MeshRadio, 0);
    }),
    ("10i-mesh-no-region", |s| {
        crate::services::Settings::set_pref(&mut s.sys, Pref::MeshPreset, 0);
        s.touch_mode();
        s.open(Id::MeshRadio, 0);
    }),
    ("10b-bluetooth-off", |s| {
        s.open(Id::Bluetooth, 0);
    }),
    ("10c-bluetooth", |s| {
        s.sys.bluetooth = true;
        s.sys.outer.paired();
        s.open(Id::Bluetooth, 0);
    }),
    ("10d-bluetooth-looking", |s| {
        s.sys.bluetooth = true;
        s.open(Id::Bluetooth, 0);
        s.tap(60, 304);
    }),
    ("10e-keyboard-passkey", |s| {
        s.keyboard(KeyboardStep::Passkey(47_110));
    }),
    ("10f-keyboard-unchecked", |s| {
        s.keyboard(KeyboardStep::Unchecked);
    }),
    ("10g-keyboard-failed", |s| {
        s.keyboard(KeyboardStep::Failed(KeyboardTrouble::TooOld));
    }),
    ("11-setup", |s| {
        s.open(Id::Setup, 2);
        s.keys(&[Key::Enter]);
    }),
    ("11b-setup-name", |s| s.open(Id::Setup, 3)),
    ("12-battery", |s| {
        s.open(Id::Settings, 0);
        s.tap(100, 203);
    }),
    ("12b-use-by-app", |s| {
        let day = [
            (Id::Messages, 0, 95, 31),
            (Id::Maps, 0, 48, 62),
            (Id::Launcher, 0, 22, 24),
            (Id::Books, 0, 160, 14),
            (Id::RuneApp, 1, 6, 38),
            (Id::Calendar, 0, 17, 22),
            (Id::Lock, 0, 41 * 60, 2),
        ];
        s.home();
        for (id, arg, minutes, milliamps) in day {
            s.shell.go(&mut s.sys, id, arg, s.now);
            s.sys.battery.milliamps = -milliamps;
            s.now += minutes * 60_000;
        }
        s.keys(&[Key::Char(' ')]);
        s.type_text("270924");
        s.keys(&[Key::Enter]);
        s.shell.go(&mut s.sys, Id::PowerUse, 0, s.now);
        s.settle();
    }),
    ("12d-in-use", |s| {
        s.open(Id::Power, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    }),
    ("12c-battery-history", |s| {
        s.open(Id::Power, 0);
        s.tap(200, 300);
        s.tap(180, 38);
    }),
    ("13-usb", |s| {
        s.home();
        s.touch_mode();
        s.sys.battery.charging = true;
        s.shell.notify(&mut s.sys, Notice::UsbConnected, s.now);
    }),
    ("14-crash", |s| {
        s.home();
        s.sys.fail();
        s.shell.notify(&mut s.sys, Notice::Crashed, s.now);
    }),
    ("15-night", |s| {
        s.sys.flags[0] = true;
        s.open(Id::Settings, 0);
    }),
    ("16-notification", |s| {
        s.open(Id::Calendar, 0);
        let (from, text) = ("Ridge group".into(), "Sam: at the hut, 2 °C and clear".into());
        s.shell.notify(&mut s.sys, Notice::Message { from, text, chat: 0, stranger: false }, s.now);
    }),
    ("17-wifi", |s| {
        s.open(Id::Wifi, 0);
        s.tap(80, 239);
        s.type_text("cold-boots-7");
    }),
    ("17b-wifi-off", |s| {
        s.sys.wifi = false;
        s.open(Id::Wifi, 0);
    }),
    ("17c-wifi-looking", |s| {
        s.sys.around = (0, false);
        s.open(Id::Wifi, 0);
    }),
    ("17d-wifi-none", |s| {
        s.sys.around = (0, true);
        s.open(Id::Wifi, 0);
    }),
    ("17e-vpn", |s| {
        s.sys.comms.make_vpn(VpnWay::Up);
        s.open(Id::Vpn, 0);
    }),
    ("17f-vpn-down", |s| {
        s.sys.comms.make_vpn(VpnWay::Silent);
        s.open(Id::Vpn, 0);
    }),
    ("17g-vpn-none", |s| s.open(Id::Vpn, 0)),
    ("17h-vpn-form", |s| {
        s.sys.comms.make_vpn(VpnWay::Up);
        s.open(Id::VpnEdit, 0);
    }),
    ("17i-vpn-file", |s| {
        crate::services::Vpn::open_vpn_file(&mut s.sys, 0);
        s.open(Id::VpnOpened, 0);
    }),
    ("17j-vpn-taken", |s| {
        crate::services::Vpn::open_vpn_file(&mut s.sys, 0);
        s.open(Id::VpnOpened, 0);
        s.keys(&[Key::Enter]);
    }),
    ("17k-vpn-refused", |s| {
        s.sys.comms.vpn_file = VpnFile::Refused("Line 7 is not understood.".into());
        s.open(Id::VpnOpened, 0);
    }),
    ("17l-vpn-peer", |s| {
        s.sys.comms.make_vpn(VpnWay::Up);
        s.open(Id::VpnEdit, 0);
        s.tap(180, 36);
    }),
    ("17m-vpn-new", |s| s.open(Id::VpnEdit, 0)),
    ("17n-vpn-files", |s| s.open(Id::VpnFiles, 0)),
    ("17o-vpn-no-files", |s| {
        s.sys.comms.vpn_files = &[];
        s.open(Id::VpnFiles, 0);
    }),
    ("17p-wifi-sign-in", |s| {
        s.sys.portal = true;
        s.open(Id::Wifi, 0);
        s.tap(80, 104);
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    }),
    ("18-alarm", |s| {
        s.home();
        // Two days later.
        (s.sys.now, s.sys.battery.percent) = (s.sys.alarm, 45);
        s.shell.notify(&mut s.sys, Notice::Alarm, s.now);
    }),
    ("19-no-card", |s| {
        (s.sys.card, s.sys.gps) = (false, true);
        s.open(Id::Maps, 0);
    }),
    ("19b-no-maps", |s| {
        s.sys.nav.areas = [None; 4];
        s.open(Id::Maps, 0);
    }),
    ("19c-map-online", |s| {
        s.sys.nav.areas = [None; 4];
        s.open(Id::Maps, 0);
        s.keys(&[Key::Command('I')]);
    }),
    ("20-calendar-day", |s| {
        s.open(Id::Calendar, 0);
    }),
    ("20b-calendar-no-time", |s| {
        s.sys.knows_time = false;
        s.open(Id::Calendar, 0);
    }),
    ("20c-calendar-overlap", |s| {
        for (from, to, title) in [(720, 750, "Call Sam"), (735, 780, "Oven")] {
            let id = s.sys.add(Record::Event, Moment { day: s.sys.now.moment().day, minute: from });
            let t = s.sys.times(id).unwrap_or_default();
            s.sys.set_times(id, Times { from, to, ..t });
            if let Some(words) = s.sys.text(Field::EventTitle, id) {
                words.splice(0..words.text().len(), title);
            }
        }
        s.open(Id::Calendar, 0);
    }),
    ("21-calendar-month", |s| {
        s.open(Id::Calendar, 0);
        s.pick(2);
    }),
    ("21b-calendar-week", |s| {
        s.open(Id::Calendar, 0);
        s.pick(1);
    }),
    ("21c-month-list", |s| {
        s.open(Id::Calendar, 0);
        s.pick(2);
        s.keys(&[Key::Enter, Key::Down]);
    }),
    ("21d-repeating", |s| {
        s.open(Id::Calendar, 0);
        s.pick(1);
        s.keys(&[Key::Command('T')]);
    }),
    ("22-event-edit", |s| s.open(Id::EventEdit, LUNCH)),
    ("22b-pick-day", |s| {
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 76);
        s.keys(&[Key::Left, Key::Right]);
    }),
    ("22c-pick-time", |s| {
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 104);
        s.keys(&[Key::Right]);
    }),
    ("22e-repeat", |s| {
        let until = Until::Day(20_811 + 63);
        let c = Cycle { every: 2, days: 0b1001, until, ..Cycle::default() };
        s.sys.set_times(LUNCH, Times { repeat: Repeat::Own(c), ..s.sys.times(LUNCH).unwrap_or_default() });
        s.open(Id::EventRepeat, LUNCH);
    }),
    ("22d-next-day", |s| {
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 104);
        s.type_text("1500");
        s.keys(&[Key::Down]);
        s.type_text("1400");
    }),
    ("22f-days", |s| {
        let t = s.sys.times(LUNCH).unwrap_or_default();
        s.sys.set_times(LUNCH, Times { to: 1440 + 600, all_day: true, repeat: Repeat::Never, ..t });
        s.open(Id::EventEdit, LUNCH);
        s.tap(100, 104);
        s.keys(&[Key::Right]);
    }),
    ("23-contacts", |s| {
        s.open(Id::Contacts, 0);
        s.keys(&[Key::Down; 4]);
        // The caret has stopped blinking.
        s.now += 6000;
    }),
    ("24-contact", |s| s.open(Id::ContactCard, 4)),
    ("24d-share", |s| s.open(Id::ContactShare, 4)),
    ("24b-contact-edit", |s| s.open(Id::ContactEdit, 4)),
    ("24c-birthday", |s| {
        s.open(Id::ContactEdit, 4);
        s.tap(100, 266);
    }),
    ("25-tasks", |s| {
        s.open(Id::Tasks, 0);
        s.keys(&[Key::Down]);
    }),
    ("25b-task-edit", |s| {
        s.open(Id::Tasks, 0);
        s.keys(&[Key::Down, Key::Enter]);
    }),
    ("28-agenda", |s| {
        s.open(Id::Calendar, 0);
        s.pick(3);
    }),
    ("28b-nothing-planned", |s| {
        (0..20).for_each(|id| s.sys.trash(Record::Event, id));
        s.open(Id::Calendar, 0);
        s.pick(3);
    }),
    ("29-categories", |s| s.categories()),
    ("29b-category-name", |s| {
        s.categories();
        s.keys(&[Key::Command('E')]);
    }),
    ("26-notes", |s| {
        s.open(Id::Notes, 0);
    }),
    ("27-note-edit", |s| {
        s.open(Id::NoteEdit, 0);
    }),
    ("27b-find-in-note", |s| {
        s.open(Id::NoteEdit, 0);
        s.keys(&[Key::Command('F')]);
        s.type_text("mhz");
        s.keys(&[Key::Enter]);
        // The caret has stopped blinking.
        s.now += 6000;
    }),
    ("27c-voice-note", |s| {
        s.open(Id::Notes, 0);
        s.tap(20, 303);
        s.keys(&[Key::Command('R')]);
        s.type_text("Ask for the long bolts");
        s.keys(&[Key::Command('R'), Key::Up]);
        // The caret has stopped blinking.
        s.now += 6000;
    }),
    ("30-messages", |s| {
        s.sys.modem = true;
        s.open(Id::Messages, 0);
    }),
    ("31-conversation", |s| {
        let at = s.sys.now.moment();
        s.sys.comms.say(1, "Yes, the long one", at, Delivery::Relayed("Ridge Repeater".into()));
        s.open(Id::Conversation, 1);
        s.type_text("Back before dark?");
    }),
    ("31b-sent-earlier", |s| {
        let at = s.sys.now.moment();
        let sent = SentTime::Earlier(Moment { minute: 475, ..at });
        s.sys.comms.hear(1, "Left the car at the bridge", at, sent);
        s.open(Id::Conversation, 1);
    }),
    ("30b-only-heard", |s| {
        s.sys.modem = true;
        s.sys.comms.deceive();
        s.open(Id::Messages, 0);
    }),
    ("31c-only-heard", |s| {
        s.sys.comms.deceive();
        s.open(Id::Conversation, 2);
    }),
    ("31d-only-listens", |s| {
        s.sys.comms.listens = true;
        s.open(Id::Conversation, 2);
    }),
    ("31e-not-checked", |s| {
        s.sys.comms.doubt();
        s.open(Id::Conversation, 6);
    }),
    ("31f-long-message", |s| {
        let chat = s.friend();
        let at = s.sys.now.moment();
        s.sys.comms.write_long(chat, LETTER, Moment { minute: 612, ..at }, None);
        s.sys.comms.say(chat, "Tomorrow at seven, then", at, Delivery::Delivered);
        s.open(Id::Conversation, chat);
    }),
    ("31g-long-going", |s| {
        let chat = s.friend();
        let at = s.sys.now.moment();
        s.sys.comms.write_long(chat, LETTER, at, Some(Delivery::Going(40)));
        s.open(Id::Conversation, chat);
    }),
    ("31h-letter", |s| {
        s.play("31f-long-message");
        s.keys(&[Key::Command('O')]);
    }),
    ("31j-with-picture", |s| {
        let chat = s.friend();
        let at = s.sys.now.moment();
        s.sys.comms.show(chat, "The ridge, just now", Moment { minute: 612, ..at }, None);
        s.sys.comms.show(chat, "", at, Some(Delivery::Delivered));
        s.open(Id::Conversation, chat);
    }),
    ("31k-picture", |s| {
        s.play("31j-with-picture");
        s.keys(&[Key::Command('O')]);
    }),
    ("31i-not-arrived", |s| {
        let chat = s.friend();
        let at = s.sys.now.moment();
        s.sys.comms.note(chat, "Refused: a message of 52 kB. The most here is 4 kB.", Moment { minute: 612, ..at });
        s.sys.comms.say(chat, "That was too long. Can you say it in two?", at, Delivery::Unanswered);
        s.open(Id::Conversation, chat);
    }),
    ("32-nodes", |s| {
        s.open(Id::Nodes, 0);
        s.keys(&[Key::Down]);
    }),
    ("32b-channels", |s| {
        s.touch_mode();
        s.open(Id::Nodes, 2);
    }),
    ("35b-new-channel", |s| {
        s.open(Id::ChannelAdd, 0);
        s.type_text("Climbers");
    }),
    ("35c-join", |s| {
        s.open(Id::ChannelAdd, 1);
        s.type_text("#hikers");
    }),
    ("35d-invite", |s| {
        s.open(Id::MeshLink, 1);
    }),
    ("32e-node", |s| {
        s.sys.comms.way =
            Way { hops: Some(2), via: "Ridge Repeater, Mill Lane".into(), trace: Quest::Done, ..Way::default() };
        s.open(Id::MeshNode, 1);
    }),
    ("32f-room", |s| {
        s.sys.comms.way = Way { hops: Some(1), via: "Ridge Repeater".into(), login: Login::NoAnswer, ..Way::default() };
        s.open(Id::MeshNode, 3);
    }),
    ("32g-repeater", |s| {
        s.sys.comms.way = Way { hops: Some(0), login: Login::Admin, ..Way::default() };
        s.open(Id::MeshNode, 0);
        crate::services::MeshNet::ask_status(&mut s.sys, 0);
    }),
    ("32c-stranger", |s| {
        s.sys.comms.stranger = Some(4);
        s.open(Id::Nodes, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Down]);
    }),
    ("32d-nobody", |s| {
        s.sys.comms.nobody = true;
        s.open(Id::Nodes, 0);
    }),
    ("33-phone", |s| {
        s.sys.modem = true;
        s.open(Id::Phone, 0);
        s.type_text("+44 555 0163");
    }),
    ("33b-recent", |s| {
        s.sys.modem = true;
        s.touch_mode();
        s.open(Id::Phone, 1);
    }),
    ("34-call", |s| {
        s.sys.modem = true;
        s.sys.comms.talk();
        s.open(Id::InCall, 0);
    }),
    ("33f-cellular-ask", |s| {
        s.sys.modem = true;
        s.sys.comms.modem = Modem::Off;
        s.open(Id::Radios, 0);
        s.tap(214, 172);
    }),
    ("33c-sim-pin", |s| {
        s.sys.modem = true;
        s.sys.comms.modem = Modem::Pin(Some(3));
        s.open(Id::Phone, 0);
        s.tap(36, 303);
        s.type_text("12");
    }),
    ("33d-sim-puk", |s| {
        s.sys.modem = true;
        s.sys.comms.modem = Modem::Puk(Some(9));
        s.open(Id::Phone, 0);
        s.tap(36, 303);
    }),
    ("33e-no-network", |s| {
        s.sys.modem = true;
        s.sys.comms.modem = Modem::Searching;
        s.open(Id::Phone, 0);
    }),
    ("34b-incoming", |s| {
        s.sys.modem = true;
        s.sys.comms.ring();
        s.shell.notify(&mut s.sys, Notice::Call, s.now);
    }),
    ("35-channel", |s| s.open(Id::Channel, 1)),
    ("36-reticulum", |s| {
        s.sys.comms.join_post();
        s.open(Id::Post, 0);
    }),
    ("36b-no-address", |s| s.open(Id::Post, 0)),
    ("36c-write-to", |s| {
        s.open(Id::WriteTo, 0);
        s.type_text("9f3a21c4d00102030405");
    }),
    ("40-map", |s| {
        s.sys.gps = true;
        s.open(Id::Maps, 0);
    }),
    ("41-map-download", |s| {
        s.sys.set_map_place(s.sys.map_place().0, 10);
        s.touch_mode();
        s.open(Id::MapSave, 0);
    }),
    ("41b-map-server", |s| s.open(Id::MapServer, 0)),
    ("41c-map-large", |s| {
        s.sys.set_map_place(s.sys.map_place().0, 2);
        s.sys.nav.plan = AreaPlan { name: "Lake region".into(), rough: true, bytes: 96_000_000_000, ..s.sys.nav.plan };
        s.sys.card_space = Space { free: 126_000_000, all: 128_000_000 };
        s.touch_mode();
        s.open(Id::MapSave, 0);
    }),
    ("42-gps", |s| {
        s.sys.gps = true;
        s.open(Id::Gps, 0);
    }),
    ("43-track", |s| {
        s.sys.gps = true;
        s.sys.nav.trip = Some(Trip { paused: false, seconds: 3130, metres: 3420, climb: 148 });
        s.open(Id::Track, 0);
    }),
    ("44-map-areas", |s| s.open(Id::MapAreas, 0)),
    ("44b-map-places", |s| {
        s.sys.gps = true;
        s.open(Id::MapPlaces, 0);
    }),
    ("44c-map-tracks", |s| {
        s.sys.nav.saving = Saving::Writing;
        s.open(Id::MapPlaces, 1);
    }),
    ("44d-map-track", |s| s.open(Id::TrackShow, 0)),
    ("44e-map-file", |s| {
        s.open(Id::Files, 0);
        // "ridge walk.gpx"
        s.keys(&[Key::Down; 4]);
        s.keys(&[Key::Enter]);
    }),
    ("50-terminal", Stage::terminal),
    ("50b-terminal-menu", |s| {
        s.sys.connect(0);
        s.sys.open_host_files(1);
        s.sys.use_session(0);
        s.terminal();
        s.keys(&[Key::Menu]);
    }),
    ("50c-snippets", |s| {
        s.terminal();
        s.keys(&[Key::Command('P')]);
    }),
    ("51-terminal-wide", |s| {
        s.terminal();
        s.keys(&[Key::Command('W')]);
    }),
    ("52-ssh-hosts", |s| s.open(Id::Hosts, 0)),
    ("52b-host", |s| s.open(Id::HostEdit, 2)),
    ("52c-telnet", |s| {
        let form = HostForm { name: "switch".into(), address: "10.0.0.2".into(), port: 23, ..HostForm::default() };
        s.sys.set_host(1, &HostForm { telnet: true, ..form });
        s.open(Id::HostEdit, 2);
    }),
    ("53-host-key", |s| {
        s.open(Id::Hosts, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    }),
    ("53b-old-exchange", |s| {
        s.open(Id::Hosts, 0);
        s.keys(&[Key::Down, Key::Enter]);
    }),
    ("54-host-files", |s| {
        s.host_files();
        s.keys(&[Key::Down, Key::Down, Key::Down]);
    }),
    ("54b-host-download", |s| {
        s.host_files();
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
        s.sys.far.ferry.iter_mut().for_each(|f| f.done = 20_800_000);
        s.settle();
    }),
    ("54c-host-upload", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down, Key::Command('C')]);
        s.host_files();
    }),
    ("54d-host-replace", |s| {
        s.host_files();
        s.sys.far.news = Some(FarNews::Exists("notes.txt".into()));
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        s.settle();
    }),
    ("60-calculator", |s| {
        s.open(Id::Calculator, 0);
        s.type_text("299792458/868E3=ANS/4=ANS*0.97=");
    }),
    ("60b-calculator-hex", |s| {
        s.sys.set_calc(CalcState { page: 1, ..CalcState::START });
        s.open(Id::Calculator, 0);
        s.type_text("3f8c0000|1<<7");
    }),
    ("60c-calculator-units", |s| {
        s.sys.set_calc(CalcState { page: 2, unit: 1, ..CalcState::START });
        s.open(Id::Calculator, 0);
        s.type_text("42.195");
    }),
    ("61-clock", |s| {
        s.touch_mode();
        s.open(Id::Clock, 0);
    }),
    ("61b-alarms", |s| {
        s.touch_mode();
        s.open(Id::Clock, 1);
    }),
    ("61c-timer", |s| {
        s.touch_mode();
        s.open(Id::Clock, 2);
    }),
    ("61d-watch", |s| {
        s.touch_mode();
        s.open(Id::Clock, 3);
    }),
    ("61e-alarm-edit", |s| {
        s.open(Id::Clock, 1);
        s.keys(&[Key::Enter]);
    }),
    ("61f-alarm-days", |s| {
        s.open(Id::Clock, 1);
        s.keys(&[Key::Down, Key::Char(' '), Key::Enter]);
    }),
    ("61g-no-alarms", |s| {
        s.open(Id::Clock, 1);
        s.keys(&[Key::Command('T'); 3]);
        // The word about it has gone.
        s.now += 3000;
        s.touch_mode();
    }),
    ("61h-city-menu", |s| {
        s.open(Id::Clock, 0);
        s.keys(&[Key::Down, Key::Down, Key::Menu]);
    }),
    ("61i-city", |s| {
        s.open(Id::Clock, 0);
        s.keys(&[Key::Command('N')]);
        s.type_text("kolk");
    }),
    ("61j-timer-length", |s| {
        s.touch_mode();
        s.open(Id::Clock, 2);
        s.keys(&[Key::Command('O')]);
        s.type_text("45");
    }),
    ("62-files", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down]);
    }),
    ("62b-files-move", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down, Key::Command('X'), Key::Backspace]);
    }),
    ("62c-files-copying", |s| {
        s.sys.copy_slowly("north-coast.hmap", 24_000_000);
        s.open(Id::Files, 0);
        s.keys(&[Key::Backspace]);
    }),
    ("62d-files-rename", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down, Key::Command('E')]);
        s.type_text(" north");
    }),
    ("62e-files-full", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down]);
        // It was away for a moment, and is there again.
        s.sys.tools.fault = Some(CardFault::NoTrash("ferrow.hmap".into()));
        s.shell.notify(&mut s.sys, Notice::CardNotWritten { full: true }, s.now);
        s.settle();
    }),
    ("62f-files-open-with", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Down, Key::Command('W')]);
    }),
    ("62g-files-not-copied", |s| {
        s.open(Id::Files, 0);
        s.keys(&[Key::Down, Key::Down]);
        s.sys.tools.fault = Some(CardFault::NotDone(Errand::Copy, "north-coast.hmap".into(), Trouble::Full));
        s.shell.notify(&mut s.sys, Notice::CardNotWritten { full: true }, s.now);
        s.settle();
    }),
    ("62h-import", |s| {
        s.sys.exchange = ExchangeState::Found(Intake { name: "Work calendar.ics".into(), ..IMPORT });
        s.open(Id::TakeIn, 0);
    }),
    ("62i-imported", |s| {
        s.sys.exchange = ExchangeState::Stored(Intake { name: "Work calendar.ics".into(), ..IMPORT });
        s.open(Id::TakeIn, 0);
    }),
    ("62j-export", |s| s.open(Id::HandOut, 0)),
    ("62k-exported", |s| {
        s.open(Id::HandOut, 0);
        s.keys(&[Key::Enter]);
    }),
    ("63-vault", |s| s.vault(0)),
    ("63b-logins", |s| s.vault(1)),
    ("63c-keys", |s| s.vault(2)),
    ("63d-vault-export", |s| {
        s.vault(0);
        s.open(Id::VaultOut, 0);
        s.type_text("lamp orbit fern quiet sail tuba");
    }),
    ("63e-vault-import", |s| {
        s.vault(0);
        s.sys.exchange = ExchangeState::Sealed("Vault 2026-12-24.hve".into(), false);
        s.open(Id::TakeIn, 0);
    }),
    ("64-sync", |s| s.computer_asks(false, Some(&[(3, 1, 0), (0, 2, 0), (4, 0, 1), (1, 1, 0)]))),
    ("64b-computers", |s| {
        s.sys.vault.open = [true; 3];
        s.open(Id::Computers, 0);
    }),
    ("64c-pair", |s| s.pairs()),
    ("64d-code-used", |s| {
        s.pairs();
        s.sys.sync.page = Pairing::Used;
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    }),
    ("64e-connect", |s| s.computer_asks(false, None)),
    ("64f-restore", |s| s.computer_asks(true, None)),
    ("64g-warnings", |s| {
        s.computer_asks(true, Some(&[(12, 31, 4), (0, 7, 2), (3, 0, 9), (5, 18, 1), (1, 0, 0)]));
    }),
    ("64h-broke-off", |s| {
        s.computer_comes();
        s.sys.sync.news = Some(SyncNews::BrokeOff("workbench".into()));
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
    }),
    ("64i-files", |s| {
        let files = Incoming { files: 12, bytes: 48_000_000, folder: "Music".into(), replaces: 0 };
        s.computer_wants(Wants::ToSend(files));
    }),
    ("64j-receiving", Stage::files_come),
    ("64k-replace", |s| {
        let files = Incoming { files: 12, bytes: 48_000_000, folder: "Music".into(), replaces: 3 };
        s.computer_wants(Wants::ToSend(files));
    }),
    ("64l-recordings", |s| {
        let folder = "Recordings".into();
        s.computer_wants(Wants::ToFetch(Outgoing { files: 2, bytes: 3_400_000, folder, drawer: Drawer::Recordings }));
    }),
    ("65-sensors", |s| {
        s.touch_mode();
        s.open(Id::Sensors, 0);
    }),
    ("74-game", |s| s.open(Id::Game, 0)),
    ("74a-games", |s| {
        for i in 0..5 {
            s.game(i);
        }
        s.open(Id::Games, 0);
    }),
    ("74b-solitaire", |s| {
        s.game(1);
        s.open(Id::Game, 1);
        s.keys(&[Key::Right, Key::Right, Key::Right, Key::Up, Key::Up, Key::Enter]);
    }),
    ("74c-blocks", |s| {
        s.game(2);
        s.open(Id::Game, 2);
        s.type_text("p");
    }),
    ("74d-bricks", |s| {
        s.game(3);
        s.open(Id::Game, 3);
        s.type_text("p");
    }),
    ("74e-salvo", |s| {
        s.game(4);
        s.open(Id::Game, 4);
    }),
    ("74f-paused", |s| {
        s.game(2);
        s.open(Id::Game, 2);
    }),
    ("74g-game-over", |s| {
        s.game(5);
        s.open(Id::Game, 0);
    }),
    ("74h-game-settings", |s| {
        s.touch_mode();
        s.open(Id::GameRules, 1);
    }),
    ("74i-scores", |s| s.open(Id::GameScores, 1)),
    ("74j-game-help", |s| s.open(Id::GameHelp, 2)),
    ("74k-weapons", |s| {
        s.game(4);
        s.open(Id::Game, 4);
        s.switch(Switch::Letter(b'w'));
    }),
    ("70-music", |s| {
        s.touch_mode();
        s.sys.media.play();
        s.open(Id::Music, 0);
    }),
    ("70b-library", |s| s.open(Id::Library, 0)),
    ("70c-queue", |s| {
        s.sys.media.play();
        s.open(Id::Queue, 0);
    }),
    ("70d-library-views", |s| {
        s.touch_mode();
        s.library(0);
        s.tap(200, 303);
    }),
    ("70e-artists", |s| s.library(1)),
    ("70f-album", |s| {
        s.library(0);
        s.keys(&[Key::Command('O')]);
    }),
    ("70g-songs", |s| s.library(2)),
    ("70h-playlists", |s| s.library(3)),
    ("70k-to-playlist", |s| {
        s.library(2);
        s.keys(&[Key::Command('P')]);
    }),
    ("70l-lyrics", |s| {
        s.sys.media.play();
        s.open(Id::Music, 0);
        s.keys(&[Key::Command('L')]);
    }),
    ("70m-no-lyrics", |s| {
        s.touch_mode();
        s.sys.media.play();
        crate::services::Player::player_key(&mut s.sys, crate::services::PlayerKey::Next);
        s.open(Id::Lyrics, 0);
    }),
    ("70n-speed", |s| {
        s.sys.media.play();
        crate::services::Player::set_speed(&mut s.sys, 150);
        s.open(Id::Music, 0);
        s.keys(&[Key::Command('V')]);
    }),
    ("70i-looking", |s| {
        s.touch_mode();
        s.sys.media.collection = Collection::Looking(214);
        s.open(Id::Library, 0);
    }),
    ("70j-sorting", |s| {
        s.touch_mode();
        s.sys.media.collection = Collection::Sorting(64);
        s.open(Id::Library, 0);
    }),
    ("71-recorder", |s| {
        s.sys.media.record();
        s.open(Id::Recorder, 0);
    }),
    ("71b-recordings", |s| s.open(Id::Recorder, 0)),
    ("72-reader", |s| s.open(Id::Page, 0)),
    ("72c-find-in-book", |s| {
        s.open(Id::Page, 0);
        s.keys(&[Key::Command('F')]);
        s.type_text("the ferry");
        s.keys(&[Key::Enter]);
        s.now += 6000;
    }),
    ("72b-books", |s| s.open(Id::Books, 0)),
    ("73-pictures", |s| s.open(Id::Picture, 0)),
    ("73b-pictures", |s| s.open(Id::Pictures, 0)),
    ("73c-picture-near", |s| {
        s.open(Id::Picture, 0);
        s.keys(&[Key::Enter]);
    }),
    ("73d-send-picture", |s| {
        s.friend();
        s.open(Id::Picture, 0);
        s.keys(&[Key::Command('S')]);
    }),
    ("80-switcher", |s| {
        for (id, arg) in [
            (Id::Terminal, 0),
            (Id::Files, 0),
            (Id::Radios, 0),
            (Id::Page, 0),
            (Id::NoteEdit, 0),
            (Id::Conversation, 1),
            (Id::Calendar, 0),
        ] {
            s.open(id, arg);
        }
        s.hold(30, 10);
        s.keys(&[Key::Down, Key::Up]);
    }),
    ("81-pin", |s| {
        s.open(Id::Pin, 1);
        s.type_text("1111");
        s.keys(&[Key::Enter]);
        s.type_text("270");
    }),
    ("81b-pin-wait", |s| {
        s.open(Id::Pin, 1);
        for _ in 0..6 {
            s.type_text("1111");
            s.keys(&[Key::Enter]);
            let wait = s.sys.vault.tries.wait;
            s.sys.pass(if wait == 300 { 480 } else { wait * 10 });
        }
    }),
    ("82-power-menu", |s| {
        s.home();
        s.touch_mode();
        s.keys(&[Key::PowerMenu]);
    }),
    ("83-text-menu", |s| {
        s.open(Id::NoteEdit, 0);
        s.hold(44, 207);
    }),
    ("84-display", |s| s.settings(1)),
    ("85-sound", |s| s.settings(2)),
    ("86-keys", |s| s.settings(3)),
    ("87-security", |s| s.settings(5)),
    ("88-storage", |s| s.settings(6)),
    ("88b-trash", |s| s.open(Id::Trash, 0)),
    ("88f-deleting", |s| {
        crate::services::Trash::empty_trash(&mut s.sys);
        s.sys.tools.deleting = true;
        s.open(Id::Trash, 0);
    }),
    ("88c-ejected", |s| {
        (s.sys.card, s.sys.tools.card_use) = (false, CardUse::Out);
        s.settings(6);
    }),
    ("88d-unreadable", |s| {
        (s.sys.card, s.sys.tools.card_use) = (false, CardUse::Unreadable);
        s.settings(6);
    }),
    ("88e-format", |s| {
        s.settings(6);
        s.tap(100, 303);
        // Enter alone says no.
        s.keys(&[Key::Right, Key::Enter]);
    }),
    ("88f-backup", |s| s.open(Id::Backup, 0)),
    ("88g-backup-making", |s| {
        s.sys.copies.state = BackupState::Making(420);
        s.open(Id::Backup, 0);
    }),
    ("88h-backup-opened", |s| s.open(Id::BackupOpened, 0)),
    ("88i-backup-other", |s| s.open(Id::BackupOpened, 3)),
    ("88j-backup-ask", |s| {
        s.open(Id::BackupOpened, 0);
        s.keys(&[Key::Enter]);
        s.sys.copies.state = BackupState::Checked;
        s.keys(&[Key::Enter]);
    }),
    ("88k-backup-restarting", |s| {
        s.sys.copies.state = BackupState::Restarting;
        s.open(Id::BackupOpened, 0);
    }),
    ("88l-reader", |s| s.reader(Lent::Rest)),
    ("88m-reader-waits", |s| s.reader(Lent::Waiting)),
    ("88n-reader-used", |s| s.reader(Lent::Used { read: 7_300, written: 410_000, quiet: 0 })),
    ("88o-reader-over", |s| s.reader(Lent::Over(Back::Unplugged, Health::Unfinished))),
    ("89-time", |s| s.settings(7)),
    ("89b-zone", |s| {
        s.open(Id::Zone, 0);
        s.type_text("new");
    }),
    ("89c-zone-first", |s| {
        s.sys.gps = true;
        s.sys.tools.prefs[Pref::Zone as usize] = 0;
        s.home();
    }),
    ("90-language", |s| s.settings(8)),
    ("91-access", |s| s.settings(9)),
    ("92-updates", |s| s.settings(10)),
    ("92b-update-found", |s| s.update(UpdateState::Found(next()))),
    ("92c-update-installing", |s| s.update(UpdateState::Installing(next(), 420))),
    ("92d-update-restart", |s| s.update(UpdateState::Restart(next().version))),
    ("92e-update-older", |s| {
        let old = Offer { version: "0.0.9".into(), age: Age::Older, apps_rest: true, shows: Shows::System, ..next() };
        s.update(UpdateState::Found(old));
    }),
    ("92f-update-apps-wait", |s| s.update(UpdateState::AppsWait("0.1.0".into()))),
    ("92g-update-no-key", |s| s.update(UpdateState::NoKey)),
    ("92h-update-online", |s| s.update(UpdateState::Online(fresh()))),
    ("92i-update-loading", |s| s.update(UpdateState::Loading(fresh(), 420))),
    ("92j-update-go-back", |s| {
        s.settings(10);
        s.tap(100, 77 + 2 * 38 + 10);
    }),
    ("93-about", |s| s.settings(11)),
    ("93h-parts", |s| s.settings(crate::screens::settings::BOARD)),
    ("93b-licences", |s| {
        s.open(Id::Licences, 0);
    }),
    ("93c-licence", |s| {
        s.open(Id::Licence, 0);
    }),
    ("93d-hardware-test", |s| {
        let mut t = Tested { day: Some(s.sys.now.moment().day), ..Tested::default() };
        t.found[..10].fill(Verdict::Passed);
        t.found[Test::Microphone as usize] = Verdict::NotTried;
        t.found[Test::Gps as usize] = Verdict::Failed;
        s.sys.set_tested(t);
        s.open(Id::HardwareTest, 0);
    }),
    ("93e-hardware-keys", |s| {
        s.open(Id::HardwareStep, 0);
        for c in "handos".bytes() {
            s.switch(Switch::Letter(c));
        }
    }),
    ("93f-hardware-touch", |s| {
        s.open(Id::HardwareStep, 1);
        s.swipe(Point::new(24, 95), Point::new(216, 95));
        s.swipe(Point::new(24, 137), Point::new(120, 137));
    }),
    ("93g-hardware-card", |s| {
        s.sys.tools.finding = Finding { works: Some(true), seen: "128 kB written and read again".into() };
        s.open(Id::HardwareStep, Test::Card as u32);
        s.frame();
        s.now += 1000;
        s.shell.tick(&mut s.sys, s.now);
    }),
    ("93h-hardware-vibration", |s| {
        s.open(Id::HardwareStep, Test::Vibration as u32);
        s.tap(20, 303);
    }),
    ("l01-settings", |s| s.large("09-settings")),
    ("l02-menu", |s| s.large("05-menu")),
    ("l03-dialog", |s| s.large("06-dialog")),
    ("l04-notes", |s| s.large("26-notes")),
    ("l05-note-edit", |s| s.large("27-note-edit")),
    ("l06-conversation", |s| s.large("31-conversation")),
    ("l07-sound", |s| s.large("85-sound")),
    ("l08-reader", |s| s.large("72-reader")),
    ("l09-launcher", |s| s.large("02-launcher")),
    ("l10-calendar-month", |s| s.large("21-calendar-month")),
    ("l11-calculator", |s| s.large("60-calculator")),
    ("l12-terminal", |s| s.large("50-terminal")),
    // The programs of the fake, by their ids: 1 Habits, 2 Tip, 3 Weather,
    // 4 Places, 6 Week, 7 the app from someone else.
    ("r01-projects", |s| s.open(Id::Projects, 0)),
    ("r02-new-project", |s| s.open(Id::NewProject, 0)),
    ("r02b-samples", |s| {
        s.touch_mode();
        s.open(Id::Samples, 0);
    }),
    ("r03-editor", |s| {
        s.open(Id::Code, 1);
        s.caret(".menu(\"Delete\", delete", true);
    }),
    ("r04-editor-menu", |s| {
        s.open(Id::Code, 1);
        s.caret(".menu(\"Delete\", delete", true);
        s.keys(&[Key::Menu]);
    }),
    ("r05-editor-wide", |s| {
        s.sys.rune.receive();
        s.open(Id::Code, 7);
        s.caret("gps::here().await?;", true);
        s.keys(&[Key::Command('W')]);
    }),
    ("r06-complete", |s| {
        let tip = include_str!("../../../design/rune/tip.rn");
        let slider = tip.find("ui::slider").unwrap_or(0);
        let end = slider + tip[slider..].find('\n').unwrap_or(0) + 1;
        s.write("Tip", &[&tip[..end], "        ui::\n    ])\n}\n"]);
        s.caret("        ui::\n", false);
        s.keys(&[Key::LineEnd]);
        s.type_text("p");
        s.keys(&[Key::Down]);
    }),
    ("r07-signs", |s| {
        let habits = include_str!("../../../design/rune/habits.rn");
        let at = habits.find("    if h.last == day {").unwrap_or(0);
        let from = habits[..at].rmatch_indices('\n').nth(3).map_or(0, |m| m.0 + 1);
        s.write("Habits", &[&habits[from..at], "    if h.last "]);
        s.caret("if h.last ", true);
        s.switch(Switch::Mic);
        s.now += 300;
        s.shell.tick(&mut s.sys, s.now);
        s.settle();
    }),
    ("r08-error", |s| {
        s.open(Id::Code, 3);
        s.keys(&[Key::Command('R')]);
    }),
    ("r09-errors", |s| {
        s.open(Id::Code, 3);
        s.keys(&[Key::Command('R'), Key::Command('O')]);
    }),
    ("r10-output", |s| {
        s.open(Id::Projects, 0);
        s.keys(&[Key::Down, Key::Down, Key::Down, Key::Down, Key::Down, Key::Command('R'), Key::Down, Key::Down]);
    }),
    ("r11-console", |s| {
        s.open(Id::Console, 1);
        for line in [
            "s.habits.len()",
            "s.habits[0].name",
            "clock::date(clock::today() + 7)",
            "s.habits.iter().filter(|h| h.days > 5).count()",
            "2 * 1.5",
        ] {
            s.type_text(line);
            s.keys(&[Key::Enter]);
        }
        s.type_text("s.habits[1]");
    }),
    ("r12-reference", |s| s.open(Id::Reference, 0)),
    ("r13-reference-function", |s| s.page("ui::slider")),
    ("r14-reference-language", |s| s.page("Loops")),
    ("r15-add", |s| s.open(Id::AddApp, 1)),
    ("r16-icon-editor", |s| s.open(Id::IconEdit, 1)),
    ("r17-permission", |s| {
        s.sys.rune.forget_answers();
        s.open(Id::RuneApp, 4);
    }),
    ("r17b-app-asks", |s| {
        s.sys.rune.receive();
        crate::services::Programs::keep_parcel(&mut s.sys, true);
        s.open(Id::Code, 7);
        s.caret("// Tide clock", true);
        s.type_text(" ui::ask");
        s.keys(&[Key::Command('R')]);
    }),
    ("r18-no-answer", |s| {
        s.sys.rune.receive();
        s.open(Id::RuneApp, 7);
        s.keys(&[Key::Enter]);
    }),
    ("r19-stopped", |s| {
        s.open(Id::Code, 1);
        s.caret("let h = s.habits[i", true);
        s.type_text(" + 1");
        s.keys(&[Key::Command('R')]);
        s.tap(100, 150);
    }),
    ("r19b-its-data", |s| {
        s.open(Id::Code, 1);
        s.caret("    h.days", true);
        s.type_text(" + h.before");
        s.keys(&[Key::Command('R')]);
    }),
    ("r20-launcher", |s| {
        s.home();
        s.type_text("ha");
    }),
    ("r20b-theirs", |s| {
        s.sys.rune.receive();
        crate::services::Programs::keep_parcel(&mut s.sys, true);
        crate::services::Programs::set_in_launcher(&mut s.sys, 7, true);
        s.home();
        s.type_text("ti");
    }),
    ("r21-habits", |s| {
        s.open(Id::RuneApp, 1);
        s.keys(&[Key::Down, Key::Down]);
    }),
    ("r21b-long-toast", |s| {
        s.open(Id::RuneApp, 1);
        s.keys(&[Key::Down, Key::Down]);
        let words = "This habit is there already. Give it another name, or tick that one.";
        s.shell.notify(&mut s.sys, Notice::Refused(words), s.now);
    }),
    ("r22-habits-menu", |s| {
        s.open(Id::RuneApp, 1);
        s.keys(&[Key::Down, Key::Down, Key::Menu]);
    }),
    ("r23-app-page", |s| {
        s.touch_mode();
        s.open(Id::AppPage, 4);
    }),
    ("r24-received", |s| {
        s.sys.rune.receive();
        s.open(Id::Received, 0);
    }),
    ("r24b-update", |s| {
        s.sys.rune.receive();
        s.sys.rune.is_newer(3);
        s.open(Id::Received, 0);
        s.tap(105, 303);
    }),
    ("r24c-from-card", |s| {
        crate::services::Programs::open_app_file(&mut s.sys, 0);
        s.open(Id::Received, 0);
    }),
    ("r24d-not-taken", |s| {
        s.sys.rune.arriving = crate::services::Arriving::Refused(crate::strings::EN.bad_app[3]);
        s.open(Id::Received, 0);
    }),
    ("r27-app-file", |s| asks(s, AppAsk::File)),
    ("r27b-app-saves", |s| asks(s, AppAsk::Save("habits.csv".into()))),
    ("r28-app-records", |s| {
        s.sys.media.record();
        asks(s, AppAsk::Sound(600));
    }),
    ("r29-app-message", |s| {
        s.sys.rune.words = "I have walked 6 days in a row.".into();
        asks(s, AppAsk::Message("Sam Bright".into()));
    }),
];

/// Habits wants something of its owner.
fn asks(s: &mut Stage, what: AppAsk) {
    s.open(Id::RuneApp, 1);
    s.keys(&[Key::Down, Key::Down]);
    s.sys.rune.ask = Some(what);
    s.settle();
}

impl Stage {
    #[must_use]
    pub fn new() -> Self {
        Self::with(Fake::new())
    }

    /// Plays the scene `name`; false if there is none.
    pub fn play(&mut self, name: &str) -> bool {
        let Some((_, scene)) = SCENES.iter().find(|s| s.0 == name) else { return false };
        scene(self);
        self.settle();
        true
    }

    /// Another scene with large text.
    fn large(&mut self, name: &str) {
        self.play(name);
        self.sys.set_pref(Pref::RowSize, 1);
    }

    /// Somebody whom the owner writes to by Reticulum.
    fn friend(&mut self) -> u32 {
        self.sys.write_to("", "Nora Finch").unwrap_or(0)
    }

    fn pairs(&mut self) {
        self.sys.vault.open = [true; 3];
        self.open(Id::Pair, 0);
    }

    fn computer_wants(&mut self, wants: Wants) {
        self.computer_comes();
        self.sys.sync.ask(wants);
        self.shell.notify(&mut self.sys, Notice::Changed, self.now);
    }

    /// Files from the first computer: some of them are there.
    fn files_come(&mut self) {
        self.sys.vault.open = [true; 3];
        let name = "workbench".into();
        self.sys.sync.receiving = Some(Receiving { name, done: 24_000_000, all: 48_000_000, out: false });
        self.open(Id::Computers, 0);
    }

    fn computer_comes(&mut self) {
        self.home();
        self.touch_mode();
        self.sys.battery.charging = true;
        self.sys.vault.open = [true; 3];
    }

    /// Something from the first computer: new, changed and deleted entries of
    /// each kind, or the question before that.
    fn computer_asks(&mut self, restore: bool, kinds: Option<&[(u32, u32, u32)]>) {
        self.computer_comes();
        let changes = kinds.map(|k| {
            let mut c = Changes { keeps_old: !restore, sent: if restore { 0 } else { 9 }, ..Changes::default() };
            for (to, &(new, changed, deleted)) in c.kinds.iter_mut().zip(k) {
                *to = Change { new, changed, deleted, made_public: 0 };
            }
            if restore {
                (c.kinds[0].made_public, c.kinds[3].made_public) = (1, 2);
            }
            c
        });
        self.sys.sync.ask(match (restore, changes) {
            (_, Some(changes)) => Wants::ToChange { restore, changes },
            (true, None) => Wants::ToRestore,
            (false, None) => Wants::ToSync,
        });
        self.shell.notify(&mut self.sys, Notice::Changed, self.now);
    }

    /// Takes entry `i` of the choice at the right of the command bar, which
    /// stands on its first one.
    fn pick(&mut self, i: usize) {
        self.tap(205, 303);
        self.keys(&[Key::Down; 3][..i]);
        self.keys(&[Key::Enter]);
        self.settle();
    }

    /// The page for those of notes, with two more, the first of them chosen.
    fn categories(&mut self) {
        self.open(Id::Notes, 0);
        self.tap(205, 303);
        self.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
        self.settle();
        for name in ["Ideas", "Hut"] {
            self.keys(&[Key::Command('N')]);
            self.type_text(name);
            self.keys(&[Key::Enter]);
        }
        self.keys(&[Key::Down, Key::Down]);
    }

    fn vault(&mut self, tab: u32) {
        self.sys.vault.open = [true; 3];
        if tab == 0 {
            self.touch_mode();
        }
        self.open(Id::Vault, tab);
    }

    /// The library's view `i`, chosen from its list.
    fn library(&mut self, i: usize) {
        self.open(Id::Library, 0);
        if i > 0 {
            self.tap(200, 303);
            self.tap(160, 196 + 24 * i as i32);
            self.settle();
            self.keys(&[Key::Down, Key::Up]);
        }
    }

    /// Puts a game of the packet on the shelf; 5 is 4096 at its end.
    fn game(&mut self, i: usize) {
        self.sys.games.put(crate::fake::games::packet(i));
        self.sys.games.keep();
    }

    fn settings(&mut self, page: u32) {
        self.sys.vault.open = [true; 3];
        self.touch_mode();
        self.open(Id::SettingsPage, page);
    }

    fn reader(&mut self, lent: Lent) {
        (self.sys.plugged, self.sys.tools.lent) = (true, lent);
        self.sys.mesh = false;
        self.touch_mode();
        self.open(Id::CardReader, 0);
    }

    fn update(&mut self, state: UpdateState) {
        self.sys.tools.update = state;
        self.settings(10);
    }

    /// A touch that does nothing but show that touch is in use.
    fn touch_mode(&mut self) {
        self.swipe(Point::new(100, 200), Point::new(106, 209));
    }

    /// Those of the first host.
    fn host_files(&mut self) {
        self.sys.open_host_files(0);
        self.open(Id::HostFiles, 0);
    }

    fn terminal(&mut self) {
        self.open(Id::Terminal, 0);
    }

    /// Pairing with the first keyboard that was found has come so far.
    fn keyboard(&mut self, step: KeyboardStep) {
        self.sys.bluetooth = true;
        self.sys.outer.found();
        self.sys.outer.search = Search::Done;
        self.open(Id::Bluetooth, 0);
        self.tap(80, 70);
        self.sys.outer.step.iter_mut().for_each(|s| s.1 = step);
        self.shell.notify(&mut self.sys, Notice::Changed, self.now);
    }
}

/// Collects the texts of a picture, one after the other.
struct Texts(Str<8192>);

impl Surface for Texts {
    fn size(&self) -> (i32, i32) {
        (SCREEN.w, SCREEN.h)
    }

    fn write(&mut self, _: i32, _: i32, _: u32, _: u32) {}

    fn read(&self, _: i32, _: i32) -> u32 {
        0
    }

    fn tell(&mut self, what: Told<'_>) {
        if let Told::Text { text, .. } = what {
            self.0.push_str(" ");
            self.0.push_str(text);
        }
    }
}

impl<S: System> Stage<S> {
    #[must_use]
    pub fn with(mut sys: S) -> Self {
        let shell = Shell::new(&mut sys, 0);
        let mut s = Self { shell, sys, now: 0, frame: [0; WORDS] };
        s.settle();
        s
    }

    /// Draws the present state.
    pub fn frame(&mut self) -> &[u32; WORDS] {
        self.shell.draw(&mut self.sys, &mut Panel(&mut self.frame), self.now);
        &self.frame
    }

    /// Whether these words are on the screen, over one line or more.
    pub fn says(&mut self, words: &str) -> bool {
        let mut all = Texts(Str::new());
        self.shell.draw(&mut self.sys, &mut all, self.now);
        let (mut said, mut wanted) = (all.0.split_whitespace(), words.split_whitespace());
        let Some(first) = wanted.next() else { return true };
        while said.any(|w| w == first) {
            if said.clone().zip(wanted.clone()).filter(|(a, b)| a == b).count() == wanted.clone().count() {
                return true;
            }
        }
        false
    }

    /// Lets every movement end.
    pub fn settle(&mut self) {
        for _ in 0..6 {
            self.now += 40;
            self.shell.tick(&mut self.sys, self.now);
            self.frame();
        }
    }

    pub fn home(&mut self) {
        self.shell.notify(&mut self.sys, Notice::Started, self.now);
        self.settle();
    }

    /// Opens a screen as if from the launcher.
    pub fn open(&mut self, id: Id, arg: u32) {
        self.home();
        if !self.shell.is_alone() {
            // It takes no time, as games are dealt by the clock.
            self.shell.press(&mut self.sys, Key::Home.into(), self.now);
        }
        self.shell.go(&mut self.sys, id, arg, self.now);
        self.settle();
    }

    /// Presses keys, after the keyboard's own rules.
    pub fn keys(&mut self, keys: &[Key]) {
        for k in keys {
            self.now += 50;
            self.shell.press(&mut self.sys, (*k).into(), self.now);
            self.frame();
        }
    }

    pub fn type_text(&mut self, s: &str) {
        for c in s.chars() {
            self.keys(&[Key::Char(c)]);
        }
    }

    /// Taps a key switch.
    pub fn switch(&mut self, k: Switch) {
        for down in [true, false] {
            self.now += 40;
            self.shell.switch(&mut self.sys, k, down, self.now);
            self.frame();
        }
    }

    /// Moves a finger from `a` to `b` in a tenth of a second.
    pub fn swipe(&mut self, a: Point, b: Point) {
        for i in 0..=8 {
            let at = Point::new(a.x + (b.x - a.x) * i / 8, a.y + (b.y - a.y) * i / 8);
            self.now += 12;
            self.shell.touch(&mut self.sys, &[at], self.now);
            self.frame();
        }
        self.now += 12;
        self.shell.touch(&mut self.sys, &[], self.now);
        self.settle();
    }

    pub fn tap(&mut self, x: i32, y: i32) {
        for fingers in [&[Point::new(x, y)][..], &[]] {
            self.now += 40;
            self.shell.touch(&mut self.sys, fingers, self.now);
            self.frame();
        }
        self.settle();
    }

    /// Holds a finger still, then lifts it.
    pub fn hold(&mut self, x: i32, y: i32) {
        for _ in 0..20 {
            self.now += 40;
            self.shell.touch(&mut self.sys, &[Point::new(x, y)], self.now);
            self.shell.tick(&mut self.sys, self.now);
            self.frame();
        }
        self.now += 40;
        self.shell.touch(&mut self.sys, &[], self.now);
        self.settle();
    }
}

impl Stage {
    /// Opens a new program made of `parts` in the editor.
    fn write(&mut self, name: &str, parts: &[&str]) {
        let id = crate::services::Programs::create_program(&mut self.sys, name, "").unwrap_or(0);
        self.open(Id::Code, id);
        for p in parts {
            crate::services::Programs::workshop(&mut self.sys, &mut |w| _ = w.ed.insert(p));
        }
        self.settle();
    }

    /// Puts the caret before `what` in the program, or behind it.
    fn caret(&mut self, what: &str, behind: bool) {
        crate::services::Programs::workshop(&mut self.sys, &mut |w| {
            let text = w.ed.text();
            let at = (0..text.len()).find(|i| text.is_at(*i, what));
            let at = at.unwrap_or(0) + if behind { what.len() } else { 0 };
            w.ed.select(at..at);
        });
        self.settle();
    }

    /// A page of the reference.
    fn page(&mut self, name: &str) {
        let id = crate::workshop::shipped().named(name).map_or(0, |e| e.id.0);
        self.open(Id::RefPage, id.into());
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}
