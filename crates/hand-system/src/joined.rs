//! All services of the screens in one: the working ones of this crate, and a
//! system that has the rest.

use crate::Work;
use crate::map::Map;
use crate::organiser::Organiser;
use crate::remote::Remote;
use crate::talk::{Talk, parse_key};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::*;
use hand_ui::{Canvas, Key, Str, TextBuf};

/// Where the key for private notes comes from once the PIN was right: the
/// vault, in the end.
pub type NotesKey<R> = fn(&mut R) -> Option<[u8; 32]>;

/// See the [module's](self) description. `rest` answers whatever no other
/// part does.
pub struct Joined<'m, F, R> {
    pub organiser: Organiser<'m, F>,
    pub map: Map<'m>,
    pub console: Remote<'m>,
    pub talk: Talk<'m>,
    pub rest: R,
    pub notes_key: NotesKey<R>,
}

impl<F: NorFlash, R: System> Joined<'_, F, R> {
    /// One short piece of waiting work. Call it while nothing else happens,
    /// and again at once unless it is [`Work::Idle`].
    pub fn work(&mut self) -> Work {
        self.organiser.work()
    }
}

/// `method(arguments) -> result` of a trait, answered by a part of the whole.
macro_rules! forward {
    ($to:ident: $tr:ident { $($body:tt)* }) => {
        impl<F: NorFlash, R: System> $tr for Joined<'_, F, R> { forward!(@ $to $($body)*); }
    };
    (@ $to:ident) => {};
    (@ $to:ident &$f:ident($($a:ident: $t:ty),*) $(-> $r:ty)?; $($more:tt)*) => {
        fn $f(&self $(, $a: $t)*) $(-> $r)? { self.$to.$f($($a),*) }
        forward!(@ $to $($more)*);
    };
    (@ $to:ident $f:ident($($a:ident: $t:ty),*) $(-> $r:ty)?; $($more:tt)*) => {
        fn $f(&mut self $(, $a: $t)*) $(-> $r)? { self.$to.$f($($a),*) }
        forward!(@ $to $($more)*);
    };
    // Whatever is not forwarded as it is.
    (@ $to:ident = $($own:tt)*) => { $($own)* };
}

forward!(organiser: Records {
    add(what: Record, at: Moment) -> u32;
    trash(what: Record, id: u32);
    restore(what: Record, id: u32);
    text(f: Field, id: u32) -> Option<&mut dyn TextBuf>;
    &category(what: Record, i: usize) -> Option<Str<24>>;
    show_category(what: Record, i: Option<u8>);
    &shown_category(what: Record) -> Option<u8>;
});
forward!(organiser: Agenda {
    &event(day: Day, i: usize) -> Option<Event>;
    &parts(day: Day) -> u8;
    &next_busy(day: Day) -> Option<Day>;
    &last_busy(day: Day) -> Option<Day>;
    &times(id: u32) -> Option<Times>;
    set_times(id: u32, t: Times);
    &alarm() -> Option<Alarm>;
    snooze(minutes: u16);
    stop_alarm();
});
forward!(organiser: Contacts {
    look_up(what: &str);
    &contacts() -> usize;
    &contact_row(i: usize) -> Option<ContactRow>;
    set_contact(id: u32, c: &Contact);
    = fn contact(&self, id: u32) -> Option<Contact> {
        let mut c = self.organiser.contact(id)?;
        let mesh = self.organiser.mesh_of(id).and_then(|m| self.talk.whose_key(&parse_key(&m)?));
        if let Some((chat, heard)) = mesh {
            (c.chat, c.heard) = (Some(chat), heard);
        }
        Some(c)
    }
});
forward!(organiser: Tasks {
    &tasks() -> usize;
    &task_row(i: usize) -> Option<Task>;
    &task(id: u32) -> Option<Task>;
    set_task(id: u32, t: &Task);
    show_done(show: bool);
    &shows_done() -> bool;
});
forward!(organiser: Notes {
    &notes() -> usize;
    &note(i: usize) -> Option<NoteHead>;
    &note_head(id: u32) -> Option<NoteHead>;
    set_private(id: u32, on: bool) -> bool;
    set_note_category(id: u32, i: Option<u8>);
    note_text(id: u32) -> Option<&mut dyn TextBuf>;
    add_note() -> u32;
    copy_note(id: u32) -> Option<u32>;
    trash_note(id: u32);
    restore_note(id: u32);
});
forward!(organiser: Finder {
    = fn find(&self, what: &str, hit: &mut dyn FnMut(Hit)) {
        self.organiser.find(what, hit);
        self.map.find(what, hit);
    }
});

forward!(console: Console {
    &host(i: usize) -> Option<Host>;
    connect(i: usize);
    &link() -> Link;
    trust_key();
    replace_key(typed: &str) -> bool;
    answer_host(answer: &str);
    disconnect();
    &name() -> Str<32>;
    set_wide(wide: bool);
    &console_size() -> (usize, usize);
    &draw_console(c: &mut Canvas<'_>, y: i32);
    type_key(k: Key);
    paste_console(text: &str) -> bool;
    scroll_console(rows: i32);
});
forward!(talk: Messages {
    &unread() -> u32;
    &unread_from() -> Str<48>;
    &chats() -> usize;
    &chat_row(i: usize) -> Option<Chat>;
    &chat(id: u32) -> Option<Chat>;
    &message(chat: u32, back: usize) -> Option<Line>;
    draft(chat: u32) -> Option<&mut dyn TextBuf>;
    &limit(chat: u32) -> usize;
    send(chat: u32);
    send_position(chat: u32);
    mark_read(chat: u32);
});
forward!(talk: MeshNet {
    &nodes() -> usize;
    &node(i: usize) -> Option<Node>;
    &channels() -> usize;
    &channel(i: usize) -> Option<Channel>;
    &channel_by_id(id: u32) -> Option<Channel>;
    set_channel(id: u32, notify: u8, share_position: bool);
    new_key(id: u32);
    leave(id: u32);
    trace(i: usize);
});

forward!(rest: Device {
    &now() -> DateTime;
    &version() -> &str;
    &started() -> u8;
    &has(p: Part) -> bool;
    &flag(f: Flag) -> bool;
    set_flag(f: Flag, on: bool);
    &level(l: Level) -> i32;
    set_level(l: Level, v: i32);
    &setting(page: usize) -> Str<32>;
    act(a: Action);
    set_usb(u: UsbUse);
    &on_usb() -> bool;
});
forward!(rest: Power {
    &battery() -> Battery;
    &history(out: &mut [u8]) -> usize;
});
forward!(rest: Radios {
    &radio(r: Radio) -> RadioState;
    set_radio(r: Radio, on: bool);
    &networks() -> usize;
    &network(i: usize) -> Option<Network>;
    join(i: usize, password: &str);
});
forward!(rest: Phone {
    &call() -> Option<Call>;
    dial(number: &str);
    hang_up();
    set_call(muted: bool, speaker: bool);
    tone(key: char);
    &past_calls() -> usize;
    &past_call(i: usize) -> Option<PastCall>;
    = fn whose(&self, number: &str) -> Str<48> {
        self.organiser.whose(number).map_or_else(|| self.rest.whose(number), |w| w.1)
    }
});
forward!(rest: Settings {
    &pref(p: Pref) -> i32;
    set_pref(p: Pref, v: i32);
    &info(i: Info) -> Str<48>;
    set_clock(t: DateTime);
    &mesh_name() -> Str<32>;
    &card_space() -> Option<Space>;
    &used(what: usize) -> u32;
    &part(i: usize) -> Option<PartRow>;
    request(r: Request);
    &crash() -> Option<Crash>;
    = fn set_mesh_name(&mut self, name: &str) {
        self.rest.set_mesh_name(name);
        self.talk.set_name(name);
    }
    fn inner_space(&self) -> Space {
        let (free, all) = self.organiser.space();
        Space { free, all }
    }
});
forward!(rest: Vault {
    &has_pin() -> bool;
    set_pin(pin: &str);
    &tries() -> Tries;
    &code(i: usize) -> Option<Code>;
    &login(i: usize) -> Option<Secret>;
    &key(i: usize) -> Option<Secret>;
    reveal(key: bool, i: usize) -> Str<256>;
    = fn is_open(&self, l: Lock) -> bool {
        self.rest.is_open(l) && (l != Lock::Notes || !self.organiser.is_locked())
    }
    fn close(&mut self, l: Lock) {
        if l == Lock::Notes {
            self.organiser.lock();
        }
        self.rest.close(l);
    }
    fn try_pin(&mut self, l: Lock, pin: &str) -> bool {
        // Private notes open with a key, so that the PIN alone is not enough.
        self.rest.try_pin(l, pin)
            && (l != Lock::Notes
                || (self.notes_key)(&mut self.rest).is_some_and(|k| self.organiser.unlock(&k).is_ok()))
    }
});
forward!(rest: Clocks {
    &city(i: usize) -> Option<City>;
    &wake(i: usize) -> Option<Wake>;
    set_wake(i: usize, w: &Wake);
    &timer() -> Timer;
    start_timer(seconds: u32);
    pause_timer(pause: bool);
    &stopwatch() -> Stopwatch;
    &lap(i: usize) -> (u32, u32);
    run_stopwatch(run: bool);
    add_lap();
    reset_stopwatch();
});
forward!(rest: Files {
    &folder() -> Str<96>;
    &on_card() -> bool;
    use_card(card: bool);
    &files() -> usize;
    &file(i: usize) -> Option<FileRow>;
    enter_folder(i: usize);
    leave_folder() -> bool;
    trash_file(i: usize);
    restore_file();
});
forward!(rest: Sensors {
    &reading(s: Sense) -> [Option<i32>; 3];
    &chart(s: Sense, k: usize, out: &mut [i8; CHART]) -> bool;
    hold_sensors(on: bool);
    &sensors_held() -> bool;
});
forward!(rest: Tape {
    &calc() -> CalcState;
    set_calc(c: CalcState);
    &tape(back: usize) -> Option<(Str<64>, f64)>;
    add_tape(what: &str, result: f64);
    clear_tape();
});
forward!(rest: Player {
    &track() -> Option<Track>;
    player_key(k: PlayerKey);
    &queued(i: usize) -> Option<Str<64>>;
    play_queued(i: usize);
    &albums() -> usize;
    &album(i: usize) -> Option<Album>;
    play_album(i: usize, shuffle: bool);
});
forward!(rest: Recorder {
    &recording() -> Option<Recording>;
    &mark(i: usize) -> Option<(u32, Str<48>)>;
    record();
    stop_recording();
    pause_recording(pause: bool);
    add_mark();
    &hours_left() -> u32;
    &takes() -> usize;
    &take(i: usize) -> Option<Take>;
    play_take(i: usize);
});
forward!(rest: Books {
    &books() -> usize;
    &book(i: usize) -> Option<Book>;
    open_book(i: usize);
    &book_place() -> BookPlace;
    &book_line(i: usize) -> Option<BookLine>;
    turn(by: i32) -> bool;
});
forward!(rest: Pictures {
    &pictures() -> usize;
    &picture(i: usize) -> Option<Picture>;
    &thumb_row(i: usize, y: i32) -> [u32; 3];
    &picture_row(i: usize, y: i32) -> [u32; 8];
    trash_picture(i: usize);
    restore_picture();
});
forward!(map: Maps {
    &draw_map(v: &MapView, put: &mut dyn FnMut(i32, i32, &[u32; MAP_WORDS]));
    &map_place() -> (World, u8);
    set_map_place(at: World, zoom: u8);
    &map_credit() -> Str<64>;
    &fix() -> Option<Fix>;
    &satellite(i: usize) -> Option<Satellite>;
    restart_gps();
    &pin(i: usize) -> Option<Pin>;
    &place(id: u32) -> Option<Pin>;
    &area(i: usize) -> Option<MapArea>;
    &area_place(i: usize) -> Option<(World, u8)>;
    update_area(i: usize);
    delete_area(i: usize);
    &map_source(i: usize) -> Option<MapSource>;
    &plan_area(w: &AreaWish) -> AreaPlan;
    fetch_area(w: &AreaWish);
    &trip() -> Option<Trip>;
    trip_key(k: TripKey);
    &trip_point(i: usize) -> Option<World>;
});
