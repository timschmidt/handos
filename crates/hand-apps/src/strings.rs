//! Every word the screens show. A language is one [`Strings`] value, so a
//! missing translation does not compile.

use crate::services::DateTime;
use core::fmt::Write;
use hand_ui::Str;

macro_rules! strings {
    ($($name:ident: $ty:ty = $en:expr,)*) => {
        /// The words of one language.
        #[allow(missing_docs)]
        pub struct Strings { $(pub $name: $ty,)* }

        /// English, the packet's language.
        pub static EN: Strings = Strings { $($name: $en,)* };
    };
}

strings! {
    home: &'static str = "HandOS",
    find: &'static str = "Find",
    open: &'static str = "Open",
    new: &'static str = "New",
    done: &'static str = "Done",
    cancel: &'static str = "Cancel",
    delete: &'static str = "Delete",
    all: &'static str = "All",
    off: &'static str = "Off",
    now: &'static str = "now",
    now_word: &'static str = "Now",
    today: &'static str = "Today",
    day: &'static str = "Day",
    not_yet: &'static str = "Not built yet",
    undo: &'static str = "Undo",
    silent_on: &'static str = "Silent",
    silent_off: &'static str = "Sound on",
    menu_find: &'static str = "Find…",

    // Launcher; the order is that of `launcher::APPS`.
    apps: [&'static str; 17] = [
        "Calendar", "Contacts", "Tasks", "Notes", "Messages", "Phone", "Pictures", "Maps", "Terminal", "Files",
        "Music", "Recorder", "Reader", "Calculator", "Clock", "Vault", "Settings",
    ],
    categories: [&'static str; 5] = ["All", "Organiser", "Communication", "Tools", "Media"],

    // Lock screen
    unlock: &'static str = "Press space to unlock",
    new_message: &'static str = "new message",
    new_messages: &'static str = "new messages",
    within: &'static str = "in",
    minutes: &'static str = "min",
    hours: &'static str = "h",
    days_word: &'static str = "days",

    // Quick panel
    wifi: &'static str = "Wi-Fi",
    bluetooth: &'static str = "Bluetooth",
    mesh: &'static str = "Mesh",
    cellular: &'static str = "Cellular",
    gps: &'static str = "GPS",
    night: &'static str = "Night",
    silent: &'static str = "Silent",
    on: &'static str = "On",
    screen_light: &'static str = "Screen light",
    volume: &'static str = "Volume",
    lock: &'static str = "Lock",
    clean: &'static str = "Clean",
    sleep: &'static str = "Sleep",

    // Find
    all_apps: &'static str = "All apps",
    find_hint: &'static str = "Name, word or place",
    nothing_found: &'static str = "Nothing found",
    contacts: &'static str = "Contacts",
    messages: &'static str = "Messages",
    calendar: &'static str = "Calendar",
    maps: &'static str = "Maps",

    // Settings
    settings: &'static str = "Settings",
    pages: [&'static str; 12] = [
        "Radios", "Display", "Sound & haptics", "Keys & touch", "Power", "Security", "Storage", "Date & time",
        "Language & region", "Access", "Updates", "About",
    ],
    device: &'static str = "Device",

    // Radios
    radios: &'static str = "Radios",
    aeroplane: &'static str = "Aeroplane mode",
    lora_mesh: &'static str = "LoRa mesh",
    lora: &'static str = "LoRa",
    not_fitted: &'static str = "Not fitted",
    radio_power: &'static str = "Power used by radios today",
    region: &'static str = "Region…",
    details: &'static str = "Details",

    // Wi-Fi
    join: &'static str = "Join",
    password: &'static str = "Password",

    // Power
    power: &'static str = "Power",
    at_todays_use: &'static str = "at today's use",
    last_48_hours: &'static str = "Last 48 hours",
    saver: &'static str = "Battery saver",
    saver_note: &'static str = "At 15 %: radios off, 15 fps",
    storage_mode: &'static str = "Storage mode…",
    storage_note: &'static str = "Cuts the battery; USB wakes it",
    storage_ask: &'static str = "HandOS switches off completely. Alarms will not ring. Connect USB to start again.",
    storage_yes: &'static str = "Switch off",
    use_by_app: &'static str = "Use by app",

    // USB
    usb: &'static str = "USB connected",
    usb_uses: [(&'static str, &'static str); 3] = [
        ("Charge only", "Computer sees nothing"),
        ("Sync and developer", "Backup, install, console"),
        ("Card reader", "The computer owns the SD card"),
    ],
    use_it: &'static str = "Use",

    // Alarm
    snooze: &'static str = "Snooze 9 min",
    stop: &'static str = "Stop",

    // Maps without a card
    no_card: &'static str = "No card",
    no_card_why: &'static str = "Saved areas live on the microSD card.\nThe world overview still works.",
    show_overview: &'static str = "Show overview",
    storage: &'static str = "Storage…",

    // Notes
    notes: &'static str = "Notes",
    private_note: &'static str = "Private",
    unlock_to_read: &'static str = "Unlock to read",
    empty_note: &'static str = "New note",
    no_notes: &'static str = "No notes",
    no_notes_why: &'static str = "Notes you write are kept here.",
    new_note: &'static str = "New note",
    duplicate: &'static str = "Duplicate",
    delete_note: &'static str = "Delete note…",
    find_in_note: &'static str = "Find in note",
    send_by_mesh: &'static str = "Send by mesh…",
    copy_all: &'static str = "Copy all",
    category: &'static str = "Category…",
    private: &'static str = "Private",
    delete_note_head: &'static str = "Delete note",
    delete_note_ask: [&'static str; 2] = ["Delete “", "”? It stays in Trash for 30 days."],
    note_deleted: &'static str = "Note deleted",
    note_copied: &'static str = "Copied",

    weekdays: [&'static str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    weekdays_short: [&'static str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    weekday_letters: [&'static str; 7] = ["M", "T", "W", "T", "F", "S", "S"],
    months: [&'static str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ],
    months_short: [&'static str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
}

fn pick(list: &[&'static str], i: u8) -> &'static str {
    list.get(usize::from(i)).copied().unwrap_or("")
}

impl Strings {
    /// "Thursday 24 December"
    #[must_use]
    pub fn long_date(&self, t: &DateTime) -> Str<40> {
        let month = pick(&self.months, t.month.wrapping_sub(1));
        hand_ui::text!("{} {} {month}", pick(&self.weekdays, t.weekday), t.day)
    }

    /// "Thu 24 Dec"
    #[must_use]
    pub fn short_date(&self, t: &DateTime) -> Str<24> {
        let month = pick(&self.months_short, t.month.wrapping_sub(1));
        hand_ui::text!("{} {} {month}", self.weekday(t.weekday), t.day)
    }

    /// "Thu"
    #[must_use]
    pub fn weekday(&self, day: u8) -> &'static str {
        pick(&self.weekdays_short, day)
    }

    /// "49 min", "5 h", "5 days 4 h"
    #[must_use]
    pub fn duration(&self, minutes: u32) -> Str<24> {
        let mut s = Str::new();
        let (d, h, m) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
        _ = match (d, h) {
            (0, 0) => write!(s, "{m} {}", self.minutes),
            (0, _) if m == 0 => write!(s, "{h} {}", self.hours),
            (0, _) => write!(s, "{h} {} {m} {}", self.hours, self.minutes),
            _ => write!(s, "{d} {} {h} {}", self.days_word, self.hours),
        };
        s
    }
}

/// "07:00"
#[must_use]
pub fn clock(minutes: u16) -> Str<8> {
    hand_ui::text!("{:02}:{:02}", minutes / 60, minutes % 60)
}
