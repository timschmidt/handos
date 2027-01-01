//! Every word the screens show, in English. One line in the list below is all
//! that a new one needs. Other languages are in `languages/`, and what is not
//! translated there yet stays English: `cargo xtask words` tells.

use crate::services::{DateTime, Day, Moment, Radio, Repeat, Spot, Unit, Until, place_in_month, weekday};
use core::fmt::Write;
use hand_ui::Str;

macro_rules! strings {
    ($($name:ident: $ty:ty = $en:expr,)*) => {
        hand_words::words! {
            /// The words of one language.
            #[derive(Debug)]
            #[allow(missing_docs)]
            pub struct Strings { $(pub $name: $ty,)* }
        }

        /// English, the packet's language.
        pub static EN: Strings = Strings { $($name: $en,)* };
    };
}

hand_words::words! {
    /// The words of a settings row.
    #[derive(Debug)]
    pub struct Item {
        pub name: &'static str,
        pub note: &'static str,
        pub values: [&'static str; OPTIONS],
    }
}

/// The most that a row lets choose from. The tool that reads this file,
/// `hand-languages`, knows the number too.
const OPTIONS: usize = 6;

const fn item(name: &'static str, note: &'static str, options: &[&'static str]) -> Item {
    let mut values = [""; OPTIONS];
    let (some, _) = values.split_at_mut(options.len());
    some.copy_from_slice(options);
    Item { name, note, values }
}

impl Item {
    /// The values of a choice; a row without any is a switch, a slider or a
    /// page of its own.
    #[must_use]
    pub fn options(&'static self) -> &'static [&'static str] {
        let n = self.values.iter().position(|v| v.is_empty()).unwrap_or(OPTIONS);
        self.values.get(..n).unwrap_or(&[])
    }
}

/// There is one of each language, so nobody has to read them.
impl PartialEq for Strings {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self, other)
    }
}

/// Words about the card reader, which a firmware without it leaves out.
const fn usb(words: &'static str) -> &'static str {
    if cfg!(feature = "card-reader") { words } else { "" }
}

hand_words::words! {
    /// A game's page of help.
    #[derive(Debug)]
    pub struct Guide {
        pub rules: &'static str,
        /// Key caps and what they do: "S F: Left, right". Empty ones at the end.
        pub keys: [&'static str; 6],
        pub touch: &'static str,
    }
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
    no_time: &'static str = "--:--",
    no_time_why: &'static str = "The time is not known yet",
    not_set: &'static str = "Not set",
    today: &'static str = "Today",
    // Of a part that is missing, or that nothing works yet.
    not_there: &'static str = "Not available",
    not_measured: &'static str = "Not measured yet",
    undo: &'static str = "Undo",
    silent_on: &'static str = "Silent",
    silent_off: &'static str = "Sound on",
    menu_find: &'static str = "Find…",

    // Texts; the order is that of `shell::TEXT_LETTERS`.
    text_menu: [&'static str; 5] = ["Copy", "Cut", "Paste", "Select all", "Undo"],
    copied: &'static str = "Copied",
    nothing_selected: &'static str = "Nothing selected",
    nothing_to_undo: &'static str = "Nothing to undo",
    nothing_to_redo: &'static str = "Nothing to redo",
    text_full: &'static str = "No room for more text",
    store_full: &'static str = "Not saved: the store is full",
    store_bad: &'static str = "Not saved: the store fails",
    no_room_for_code: &'static str = "No memory to compare a code",
    too_long: &'static str = "Too long at once",

    // Launcher; the order is that of `launcher::APPS`.
    apps: [&'static str; 20] = [
        "Calendar", "Contacts", "Tasks", "Notes", "Messages", "Phone", "Pictures", "Maps", "Terminal", "Files",
        "Music", "Recorder", "Reader", "Calculator", "Clock", "Vault", "Settings", "Sensors", "Games",
        "Rune",
    ],
    categories: [&'static str; 5] = ["All", "Organiser", "Communication", "Tools", "Media"],

    // Lock screen
    unlock: &'static str = "Press space to unlock",

    // Said by the screen reader
    hidden: &'static str = "hidden",
    space_word: &'static str = "space",
    capital: &'static str = "capital",
    empty_line: &'static str = "empty line",
    at_top: &'static str = "top",
    at_end: &'static str = "end",
    // Of buttons that show only a picture
    previous: &'static str = "Previous",
    zoom_in: &'static str = "Zoom in",
    zoom_out: &'static str = "Zoom out",
    menu_word: &'static str = "Menu",
    erase: &'static str = "Erase",
    another: &'static str = "Another one",
    starred: [&'static str; 2] = ["Add to favourites", "Remove from favourites"],
    new_message: &'static str = "new message",
    new_messages: &'static str = "new messages",
    within: &'static str = "in",
    minutes: &'static str = "min",
    hours: &'static str = "h",
    day_word: &'static str = "day",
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
    key_light: &'static str = "Keyboard light",
    volume: &'static str = "Volume",
    lock: &'static str = "Lock",
    clean: &'static str = "Clean",
    sleep: &'static str = "Sleep",

    // Find
    all_apps: &'static str = "All apps",
    apps_word: &'static str = "Apps",
    find_hint: &'static str = "Name, word or place",
    nothing_found: &'static str = "Nothing found",
    more_hits: &'static str = "There are more: type more letters",
    contacts: &'static str = "Contacts",
    messages: &'static str = "Messages",
    calendar: &'static str = "Calendar",
    maps: &'static str = "Maps",

    // Settings
    settings: &'static str = "Settings",
    pages: [&'static str; 15] = [
        "Radios", "Display", "Sound & haptics", "Keys & touch", "Power", "Security", "Storage", "Date & time",
        "Language & region", "Access", "Updates", "About", "Computers", "VPN", "Backup",
    ],
    device: &'static str = "Device",

    // Radios
    radios: &'static str = "Radios",
    aeroplane: &'static str = "Aeroplane mode",
    lora_mesh: &'static str = "LoRa mesh",
    air_rows: [&'static str; 3] = ["Region", "Network", "Name"],
    air_most: &'static str = "MHz, up to",
    air_free: &'static str = "No limit on the time",
    air_share: [&'static str; 2] = ["Sends at most", "min in an hour"],
    air_note: &'static str = "All radios of a network need the same one. Announce tells the others your name.",
    no_region_short: &'static str = "No region chosen",
    no_region: &'static str = "Nothing is sent before you choose a region.",
    my_code: &'static str = "My code",
    my_code_note: &'static str = "Others scan it to write to you.",
    not_fitted: &'static str = "Not fitted",
    region: &'static str = "Region…",

    // Wi-Fi
    join: &'static str = "Join",
    password: &'static str = "Password",
    // In the order of `hand_system::nets`; at most 16 letters.
    wifi_says: [&'static str; 21] = [
        "Connected, test?", "Joining…", "Saved", "Open", "WPA2", "Needs WPA3", "Not safe: old", "Needs a login",
        "Wrong password", "Not found", "No address", "Failed", "Forget it first", "Looking…", "No network",
        "Connected, WPA2", "Uses WPA2", "Testing…", "Internet works", "Wants a sign-in",
        "No Internet",
    ],
    test_network: &'static str = "Test network",
    sign_in_head: &'static str = "It wants a sign-in",
    // Behind it stands the address of the device, and a full stop.
    sign_in_ask: &'static str = "This network leads to a web page first, and HandOS has no browser. Use the hotspot of your phone, or ask whoever runs the network to let in ",
    sign_in_device: &'static str = "this device",
    test_again: &'static str = "Test again",
    password_short: &'static str = "8 characters or more",
    wifi_off: &'static str = "Wi-Fi is off",
    wifi_off_why: &'static str = "Switched on, it only listens\nuntil a network is joined.",
    wifi_off_plane: &'static str = "Aeroplane mode keeps it off.",
    off_saver_why: &'static str = "The battery saver keeps it off,\nuntil you switch it on here.",
    looking_for_networks: &'static str = "Looking for networks…",
    no_networks: &'static str = "No networks found",
    no_networks_why: &'static str = "It goes on looking\nwhile this page is open.",
    network_gone: &'static str = "The list has changed. Try again.",
    forget: &'static str = "Forget",
    forget_network: &'static str = "Forget network",
    forget_ask: [&'static str; 2] = ["Forget “", "”? Its password is deleted here."],

    // The tunnel
    vpn: &'static str = "VPN",
    // In the order of `VpnWay`.
    vpn_ways: [&'static str; 8] = [
        "Off", "Unlock the device first", "Waits for Wi-Fi", "Server’s name not found", "Connecting…", "Connected",
        "The server does not answer", "Its keys are lost",
    ],
    vpn_waits: &'static str = "Waits for the VPN",
    vpn_down: &'static str = "The VPN is down, and nothing may go beside it",
    vpn_beside: &'static str = "no VPN",
    vpn_none: &'static str = "No VPN yet",
    vpn_none_how: &'static str = "It works with WireGuard.\nEnter it by hand, or take the\n.conf file from the card.",
    vpn_by_hand: &'static str = "By hand…",
    vpn_from_card: &'static str = "From card…",
    vpn_files: &'static str = "VPN files",
    vpn_looking: &'static str = "Looking for .conf files",
    vpn_no_files: &'static str = "No .conf file",
    vpn_no_files_how: [&'static str; 2] = [
        "Copy it to the card: into no\nfolder, or into one that lies in\nnone.",
        "Without one a VPN can be\nentered by hand.",
    ],
    vpn_files_why: &'static str = "Nothing changes until you say so on the next page.",
    vpn_more_files: &'static str = "There are more. Files shows them all.",
    vpn_all: (&'static str, &'static str) = ("Nothing beside it", "While it is down, nothing is sent"),
    vpn_every: &'static str = "It leads to every address",
    // From here on the words of OpenWrt, whose page for a WireGuard server many
    // have beside them when they enter this.
    vpn_tabs: [&'static str; 2] = ["Interface", "Peer"],
    vpn_address: &'static str = "IP addresses",
    vpn_agreed: &'static str = "Latest handshake",
    vpn_never: &'static str = "never",
    vpn_bytes: [&'static str; 2] = ["Data received", "Data transmitted"],
    vpn_shared: [&'static str; 2] = ["none, not quantum-safe", "yes, quantum-safe"],
    vpn_key: &'static str = "Public key of this device",
    vpn_silent: &'static str = "It is tried again. Does the server know this device’s public key? Was the clock wrong here? Then set it.",
    vpn_shut: &'static str = "Until it is connected, nothing of this device goes over the Wi-Fi.",
    vpn_broken: &'static str = "The lock was made anew since. Open the .conf file again, or forget this VPN.",
    vpn_change: &'static str = "Change…",
    vpn_copy: &'static str = "Copy public key",
    vpn_forget: &'static str = "Forget VPN",
    vpn_forget_ask: &'static str = "Its keys are deleted here. From then on everything goes by the Wi-Fi alone.",
    vpn_endpoint: &'static str = "Endpoint",
    vpn_host: &'static str = "Endpoint host",
    vpn_port: &'static str = "Endpoint port",
    vpn_peer: &'static str = "Public key",
    vpn_shared_key: &'static str = "Preshared key",
    vpn_own: &'static str = "Private key",
    vpn_own_why: &'static str = "Without a private key this device makes its own. When you have saved, the page VPN shows its public key. The server needs it, as that of a peer.",
    vpn_optional: &'static str = "optional",
    vpn_stays: &'static str = "stays as it is",
    vpn_dns: &'static str = "DNS servers",
    vpn_nets: &'static str = "Allowed IPs",
    vpn_leads: [&'static str; 2] = ["some networks", "everything"],
    vpn_keep: &'static str = "Persistent keep alive",
    vpn_mtu: &'static str = "MTU",
    // In the order of `VpnFault`.
    vpn_faults: [&'static str; 10] = [
        "Unlock the device first", "Endpoint: a host and a port", "Public key: 44 characters",
        "Preshared key: 44 characters", "IP addresses: as 10.0.0.2/24", "DNS servers: one or two",
        "Allowed IPs: as 10.0.0.0/24, …", "It could not be stored", "Private key: 44 characters",
        "MTU: 576 to 1420",
    ],
    vpn_new: &'static str = "New VPN",
    vpn_take: &'static str = "Use it",
    vpn_take_why: [&'static str; 2] = [
        "It is stored on this device and switched on.",
        "It is stored on this device and switched on, in place of the VPN that is there now.",
    ],
    vpn_taken: &'static str = "The VPN is set up",
    vpn_delete_why: &'static str = "The file on the card still has its\nkeys. Whoever takes the card can\nread them.",
    vpn_delete: &'static str = "Delete file",
    vpn_deleted: &'static str = "File deleted for good",
    vpn_refused_head: &'static str = "Not a VPN",
    vpn_line: &'static str = "Line",
    // The first four after the number of a line.
    vpn_refused: [&'static str; 9] = [
        "is not understood.", "begins a second server.", "has an IPv6 server. Only IPv4 works.",
        "has too many entries.", "The PrivateKey is missing.", "The PublicKey of the server is missing.",
        "An IPv4 Address is missing.", "The Endpoint is missing.", "The AllowedIPs are missing.",
    ],
    vpn_too_long: &'static str = "The file is too large.",

    // Bluetooth
    // In the order of `hand_system::keyboards`.
    keyboard_says: [&'static str; 12] = [
        "Connected", "Connected, not checked", "Paired", "Not paired", "Keyboard without a name", "Starting…",
        "Waits for a keyboard", "No keyboard paired", "Looking…", "Waits: others need its memory",
        "Stopped to save battery", "Does not start",
    ],
    // For its row, and for the page about it.
    keyboard_troubles: [[&'static str; 2]; 7] = [
        ["Did not answer", "It does not answer. Is it still in pairing mode, and near?"],
        ["Too old", "It cannot pair in the safe way (LE Secure Connections). HandOS does not use an older one."],
        ["Wrong number", "The number was wrong, or came too late. Each try has a new one."],
        ["Pair it again", "It does not know this device any more. Put it into pairing mode, and choose it here once more."],
        ["Not a keyboard", "It has no keys that HandOS understands."],
        ["Refused", "It did not go through with it. Try again."],
        ["No room", "Four keyboards are paired. Forget one of them first."],
    ],
    bluetooth_off: &'static str = "Bluetooth is off",
    bluetooth_off_why: &'static str = "Switched on, it connects\nkeyboards with Bluetooth LE.",
    look_for_keyboards: &'static str = "Look for keyboards",
    looking_for_keyboards: &'static str = "Looking for keyboards…",
    looking_why: &'static str = "Put yours into pairing mode.\nThis takes one minute at most.",
    no_keyboards: &'static str = "No keyboards found",
    no_keyboards_why: &'static str = "Is it in pairing mode, and near?\nOlder Bluetooth is not heard.",
    no_paired: &'static str = "No keyboard yet",
    no_paired_why: &'static str = "Put yours into pairing mode,\nand look for it here.",
    bluetooth_note: &'static str =
        "The device does not sleep while Bluetooth runs. On battery it stops after 5 minutes without a key or a touch.",
    pair_keyboard: &'static str = "Pair keyboard",
    pair_it: &'static str = "Pair",
    calls_keyboard: [&'static str; 2] = ["Connecting to “", "”…"],
    type_there: [&'static str; 2] = ["Type this on “", "”, then Enter:"],
    not_checked: &'static str = "Not checked",
    not_checked_ask: [&'static str; 2] = [
        "“", "” cannot type a number. So nobody can tell if somebody stands in between and reads or types along. \
        Pair only if you are sure who is near.",
    ],
    now_connected: [&'static str; 2] = ["“", "” is paired and connected."],
    keyboard_rests: &'static str = "The keyboard waits: others need its memory.",
    forget_keyboard: &'static str = "Forget keyboard",
    forget_keyboard_ask: [&'static str; 2] = ["Forget “", "”? To use it again it has to be paired."],
    key_layouts: [&'static str; 3] = ["US", "UK", "German"],

    // Power
    power: &'static str = "Power",
    // Under how long it lasts: so many hours were measured for it. And under "Not measured yet".
    as_in_the_last: &'static str = "by the last",
    not_measured_why: &'static str = "1 % must go first",
    charging: &'static str = "Charging",
    on_usb: &'static str = "On USB",
    not_charging: &'static str = "not charging",
    last_48_hours: &'static str = "Last 48 hours",
    history: &'static str = "History",
    // What is on, and who needs it.
    in_use: &'static str = "In use",
    in_use_note: &'static str = "What is on, and for whom",
    loads: [&'static str; 8] =
        ["Processor", "Wi-Fi", "Bluetooth", "LoRa", "Cellular", "GPS", "Sound", "Card"],
    // What keeps the processor awake, in the order of `hand_system::doze::Why`.
    awake_for: [&'static str; 14] = [
        "USB cable", "Charger", "Wi-Fi or Bluetooth", "Sound", "Microphone", "Update", "Formatting", "Game", "Light",
        "GPS", "Sync", "Screen", "Cellular", "A task stands still",
    ],
    sleeps_after: &'static str = "Sleeps 3 s after a key or touch",
    for_nobody: &'static str = "On by its switch alone",
    at_rest: &'static str = "At rest",
    for_terminal: &'static str = "Terminal",
    for_messages: &'static str = "Messages",
    for_download: &'static str = "Map download",
    // In the order of `eject_held`.
    card_for: [&'static str; 5] = ["Recorder", "Track", "Copying", "Sync", "Update"],
    history_tabs: [&'static str; 2] = ["2 days", "Week"],
    was_on: [&'static str; 8] = ["Used", "Wi-Fi", "Bluetooth", "LoRa", "Cellular", "GPS", "Sound", "USB"],
    history_note: [&'static str; 2] =
        ["The gauge counts nothing below 5 mA.", "Sleep may take more than you see here."],
    no_history: &'static str = "No history yet",
    no_history_why: &'static str = "It is kept hour by hour,\nfor a week.",
    battery_low: [[&'static str; 2]; 2] = [
        ["Battery low", "Radios are off. Tap to change."],
        ["Charge it now", "Everything is stored."],
    ],
    off_to_save: &'static str = "Off to save battery",
    off_in_plane: &'static str = "Off in aeroplane mode",
    // On a tile of the quick panel.
    plane_short: &'static str = "Aeroplane",
    saver_short: &'static str = "Saver",
    only_listens: &'static str = "Only listens",
    saver: &'static str = "Battery saver",
    saver_note: &'static str = "Radios off. By itself at 15 %",
    storage_mode: &'static str = "Storage mode…",
    storage_note: &'static str = "Cuts the battery; USB wakes it",
    // In place of the row's own note, where nothing else shakes the motor.
    vibrate_note: &'static str = "Alarms and Rune apps",
    // With the motor off an alarm is only heard in headphones, if the model
    // has a socket for them, and else only seen. Below the switch of an alarm,
    // when any is set, and when the motor is switched off.
    missed: &'static str = "Vibrate is off: easily missed",
    missed_set: &'static str = "Vibrate is off: without headphones you only see this alarm",
    alarm_over: &'static str = "That time is over: this does not ring",
    missed_all: &'static str = "Without headphones you only see alarms now",
    storage_ask: &'static str = "HandOS switches off completely. Alarms will not ring. Connect USB to start again.",
    storage_yes: &'static str = "Switch off",
    use_by_app: &'static str = "Use by app",
    without_usb: &'static str = "without USB",
    others: &'static str = "Others",
    locked_word: &'static str = "Locked",
    use_note: &'static str = "Radios and music count with the app in front.",
    no_use: &'static str = "Nothing counted yet",
    no_use_why: &'static str = "Counting begins\nwithout USB.",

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
    no_card_why: &'static str = "All maps are on the card.\nYour position needs none.",
    my_position: &'static str = "My position",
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
    // Begins the line of a recording in a note that was empty.
    voice_note: &'static str = "Voice note",
    record_voice: &'static str = "Record voice",
    add_recording: &'static str = "Add the recording",
    stop_recording: &'static str = "Stop recording",
    play_recording: &'static str = "Play recording",
    voice_private_head: &'static str = "Record for a private note?",
    voice_private_why: &'static str = "The recording goes to the card and is not encrypted. Whoever has the card can hear it.",
    find_in_book: &'static str = "Find in this book",
    send_by_mesh: &'static str = "Send by mesh…",
    copy_all: &'static str = "Copy all",
    category: &'static str = "Category…",
    show_category: &'static str = "Show category…",
    // The last line of each list of categories, and the page it leads to.
    categories_dots: &'static str = "Categories…",
    categories_head: &'static str = "Categories",
    new_category: &'static str = "New category",
    delete_category: &'static str = "Delete",
    category_deleted: &'static str = "Category deleted",
    many_categories: &'static str = "Fifteen categories are the most",
    no_categories: &'static str = "No categories",
    no_categories_why: &'static str = "They sort what you keep: home, work, a club.",
    name_taken: &'static str = "That name is there already",
    no_name: &'static str = "It needs a name",
    not_stored: &'static str = "It could not be stored",
    now_private: &'static str = "Private from now on",
    no_longer_private: &'static str = "No longer private",
    private: &'static str = "Private",
    unlock_private: &'static str = "Unlock private ones",
    delete_note_head: &'static str = "Delete note",
    delete_note_ask: [&'static str; 2] = ["Delete “", "”? It stays in Trash for 30 days."],
    note_deleted: &'static str = "Note deleted",

    // PIN and passphrase
    one_moment: &'static str = "One moment…",
    enter_phrase: &'static str = "Enter passphrase",
    wrong_phrase: &'static str = "Wrong passphrase",
    lock_off: &'static str = "Not locked",
    used_by: &'static str = " · used by ",
    recovery_word: &'static str = "Recovery code",
    present_pin: &'static str = "Present PIN",
    present_phrase: &'static str = "Present passphrase",
    new_phrase: &'static str = "New passphrase",
    phrase_too_short: &'static str = "At least 10 characters",
    wrong_old: &'static str = "That is not the present one",
    lock_stored: &'static str = "Stored",
    lock_title: &'static str = "Lock",
    // The numbers are those of hand-vault's THREATS.md.
    lock_kinds: [(&'static str, &'static str); 3] = [
        ("PIN", "Stops whoever finds the device: 24 tries a day. Does not stop whoever copies its memory with a cable: \
                 6 digits last an hour there, 8 digits days."),
        ("Passphrase", "Six words, made here. They also withstand whoever has a copy. More to type each time."),
        ("Nothing", "The vault, what is private and keys lie open."),
    ],
    never_sealed: &'static str = "Never sealed, whatever you choose: calendar, contacts, tasks, other notes, settings, \
                                  maps, and all files on the card.",
    pin_worth: [&'static str; 5] = [
        "digits: a copy opens in 40 seconds",
        "digits: a copy opens in 7 minutes",
        "digits: a copy opens in an hour",
        "digits: a copy opens in 11 hours",
        "digits: a copy opens in days",
    ],
    phrase_made: &'static str = "Write these words on paper, then type them.",
    phrase_own: &'static str = "One of your own is worth far less than its length suggests.",
    other_words: &'static str = "Others",
    my_own: &'static str = "My own",
    words_made_here: &'static str = "Made here",
    recovery_why: &'static str = "If you forget it, everything that is locked is lost for good. A recovery code on \
                                  paper opens it then, at once. It does the same for whoever finds the paper and the device.",
    make_one: &'static str = "Make one",
    without_it: &'static str = "Without",
    recovery_write: &'static str = "Write this on paper and keep it away from the device. It is not shown again.",
    recovery_proof: &'static str = "Then type its last four letters",
    no_recovery: &'static str = "No new code was made",
    recovery_dropped: &'static str = "The new recovery code does not count",
    recovery_type: &'static str = "Type the 28 letters from the paper.",
    recovery_long: &'static str = "It has 28 letters",
    wrong_recovery: &'static str = "That is not the recovery code",

    // What too many wrong codes have erased
    erased_head: &'static str = "Erased",
    erased_why: &'static str = "There were 10 wrong codes. This was erased: ",
    erased_secrets: [&'static str; 2] = ["1 entry of the vault", "entries of the vault"],
    erased_private: [&'static str; 2] = ["1 private entry", "private entries"],
    erased_pairing: &'static str = "the pairing with computers",
    erased_no_time: &'static str = "The clock was not set then.",

    // Where a lock is still missing, and one that was not finished
    no_lock_head: &'static str = "No PIN is set",
    no_lock_why: &'static str = "Private hides nothing while the device has no lock. Set a PIN, then choose Private again.",
    set_a_lock: &'static str = "Set a PIN",
    recovery_key: &'static str = "Recovery code · sym R",
    lock_as_before: &'static str = "The lock is as it was",

    // App switcher, PIN, power menu
    enter_pin: &'static str = "Enter PIN",
    new_pin: &'static str = "New PIN",
    tries_left: [&'static str; 2] = ["1 try left", "tries left"],
    wrong_pin: &'static str = "Wrong PIN",
    try_again_in: &'static str = "Try again in",
    pin_too_short: &'static str = "At least 4 digits",
    pin_again: &'static str = "The same again",
    pin_differs: &'static str = "The two were not the same",
    power_choices: [(&'static str, &'static str); 4] = [
        ("Lock and sleep", "Alarms and mesh go on"),
        ("Restart", "About 5 seconds"),
        ("Switch off", "No alarms, no messages"),
        ("Restart for installing", "Waits for the computer"),
    ],
    unplug_first: &'static str = "Unplug USB first",
    ask_off: &'static str = "Switch off?",
    // Once charging is allowed this must say too that it does not charge
    // while it is off.
    off_note: &'static str = "Alarms do not ring until you switch it on again with the side key.",
    switch_off: &'static str = "Switch off",
    is_off: &'static str = "Switched off",
    how_on: &'static str = "The side key switches it on",
    only_lock: (&'static str, &'static str) = ("Lock", "Alarms and mesh go on"),

    // Setup
    back: &'static str = "Back",
    next: &'static str = "Next",
    skip: &'static str = "Skip",
    step: &'static str = "Step",
    setup: [(&'static str, &'static str); 6] = [
        ("Clock and units", "How times, distances and temperatures are written. Settings has each of them on its own."),
        ("Time zone", "GPS and the network set the clock. The zone turns it into your time; summer time comes by itself."),
        ("Radio region", "LoRa rules differ by country. HandOS will not transmit until you choose."),
        ("Name on the mesh", "Others see this name beside your messages. It is sent in the open, so a nickname will do."),
        ("Model", "The two models share pins, and HandOS cannot tell them apart. It stays silent until it knows."),
        ("PIN", "It opens the device, the vault and what is private. Four to eight digits. Nobody can look it up for you."),
    ],
    setup_units: [(&'static str, &'static str); 4] = [
        ("24 hours, km, °C", "Week starts on Monday"),
        ("24 hours, miles, °C", "Week starts on Monday"),
        ("12 hours, miles, °F", "Week starts on Sunday"),
        ("12 hours, km, °C", "Week starts on Sunday"),
    ],
    setup_models: [(&'static str, &'static str); 3] = [
        ("Audio", "A socket for headphones, no SIM card"),
        ("4G", "A place for a SIM card"),
        ("I am not sure", "Settings asks again under Sound"),
    ],
    setup_regions: [(&'static str, &'static str); 4] = [
        ("Europe 868", "869.4–869.65 MHz, 10 % duty"),
        ("North America 915", "902–928 MHz"),
        ("Australia, NZ 915", "915–928 MHz"),
        ("Receive only", "Never transmits"),
    ],

    // Crash
    stopped: &'static str = "stopped",
    crashed: [&'static str; 2] = ["", " hit an error and was closed."],
    restarted: [&'static str; 2] = ["", " hit an error, and HandOS started again. What was saved is still there."],
    no_store: &'static str = "Store error",
    no_store_why: &'static str = "HandOS cannot read its store. What you enter now is lost when it restarts.",
    for_report: &'static str = "For a bug report",
    report_note: &'static str = "The report holds no messages, contacts or positions.",
    reopen: &'static str = "Reopen",
    home_word: &'static str = "Home",
    save_to_card: &'static str = "Save to card",
    report_saved: &'static str = "Saved in the folder HandOS",
    too_many_reports: &'static str = "The folder HandOS is full of reports",

    // Computers that sync
    computers: &'static str = "Computers",
    paired_on: &'static str = "Paired",
    last_sync: &'static str = "Last sync:",
    no_sync_yet: &'static str = "No sync yet",
    syncing_now: &'static str = "Syncing now",
    sync_begins: &'static str =
        "A sync begins at the computer, with handsync. This device then asks here each time.",
    pair_dots: &'static str = "Pair…",
    four_computers: &'static str = "Four at most: remove one first",
    no_computers: &'static str = "No computers",
    no_computers_why: &'static str = "Pair one to keep events, contacts, tasks and notes there too.",
    computers_locked: &'static str = "Locked",
    computers_locked_why: &'static str = "Computers can be seen, and can sync, while private entries are open.",
    remove_it: &'static str = "Remove",
    remove_computer: &'static str = "Remove computer",
    remove_computer_ask: [&'static str; 2] = ["Remove “", "”? It cannot sync until you pair it again."],
    computer_removed: &'static str = "Computer removed",
    pair: &'static str = "Pair",
    pair_steps: [&'static str; 2] = ["Run this at the computer:", "and type this code there:"],
    pair_command: &'static str = "handsync pair FOLDER",
    pair_note: &'static str =
        "It holds for one try, and only while this page is open. Do not tell it to anybody else.",
    pair_trying: &'static str = "A computer tries the code…",
    code_used: &'static str = "The code did not fit",
    code_used_why: &'static str =
        "Somebody has tried it, or the line was cut. The code is used up. If that was you, take a new one. If not, close this page.",
    close: &'static str = "Close",
    new_code: &'static str = "New code",
    no: &'static str = "No",
    allow_it: &'static str = "Allow",
    sync: &'static str = "Sync",
    asks_paired: [&'static str; 2] = [", paired ", ","],
    sync_reads: &'static str = " wants to read events, contacts, tasks and notes.",
    restore_backup: &'static str = "Restore a backup",
    restore_reads: &'static str =
        " wants to put back a backup. What was written here since may be replaced or deleted.",
    private_too: &'static str = "Private entries too",
    private_too_note: &'static str = "If off, they stay here",
    change_entries: &'static str = "Change entries?",
    sync_changes: &'static str = " wants to change:",
    sync_changes_nothing: &'static str = " changes nothing on this device.",
    change_it: &'static str = "Change",
    restore_it: &'static str = "Restore",
    change_heads: [&'static str; 3] = ["New", "Changed", "Deleted"],
    change_kinds: [&'static str; 5] = ["Events", "Contacts", "Tasks", "Notes", "Categories"],
    change_counts: [[&'static str; 2]; 5] = [
        ["1 event", "events"],
        ["1 contact", "contacts"],
        ["1 task", "tasks"],
        ["1 note", "notes"],
        ["1 category", "categories"],
    ],
    made_public: &'static str = "Private no longer",
    old_lost: &'static str = "Old versions not kept",
    old_lost_why: &'static str = "The trash has no room for them",
    goes_there: [&'static str; 2] = ["1 goes to the computer", "go to the computer"],
    nothing_goes: &'static str = "Nothing goes to the computer",
    now_paired: [&'static str; 2] = ["“", "” is paired"],
    now_unpaired: [&'static str; 2] = ["“", "” is not paired any more"],
    synced_with: [&'static str; 2] = ["Synced with “", "”"],
    entries_changed: [&'static str; 2] = ["1 change", "changes"],
    entries_deleted: [&'static str; 2] = ["1 deleted", "deleted"],
    broke_off_head: &'static str = "Sync not finished",
    broke_off: [&'static str; 2] = [
        "“",
        "” had changed some entries when it broke off. Sync again: it goes on from there. What was replaced is in the trash.",
    ],
    send_files: &'static str = "Files for the card",
    file_count: [&'static str; 2] = ["1 file", "files"],
    send_wants: [&'static str; 3] = [" wants to put ", " into “", "” on the card."],
    send_to_root: &'static str = " onto the card.",
    replaces: [&'static str; 2] = ["Replaces 1 file", "Replaces"],
    replaces_why: &'static str = "What is there goes to the trash",
    fetch_files: &'static str = "Files from the card",
    list_files: &'static str = "Names on the card",
    fetch_wants: [&'static str; 3] = [" wants to read ", " in “", "” on the card."],
    fetch_from_root: &'static str = " on the card.",
    list_wants: [&'static str; 2] = [" wants to see what is in “", "” on the card."],
    list_root: &'static str = " wants to see what is on the card.",
    own_recordings: &'static str = "Your recordings",
    own_recordings_why: &'static str = "Anybody there can hear them",
    own_recordings_names: &'static str = "Their names tell the time",
    own_tracks: &'static str = "Your tracks",
    own_tracks_why: &'static str = "They show where you were",
    own_tracks_names: &'static str = "Their names tell the time",
    files_begin: &'static str = "You can stop it in Settings, Computers",
    receiving: [&'static str; 2] = ["Files from “", "”"],
    giving: [&'static str; 2] = ["Files to “", "”"],
    of_word: &'static str = "of",
    files_came: [&'static str; 2] = [" from “", "”"],
    files_went: [&'static str; 2] = [" to “", "”"],
    kept_both: &'static str = "A computer changed this too. Its version is in the trash.",
    ok: &'static str = "OK",

    // Settings pages
    display: [Item; 7] = [
        item("Screen light", "", &[]),
        item("Light stays on", "", &["5 s", "15 s", "30 s", "1 min", "5 min"]),
        item("Night", "White on black", &[]),
        item("Movement", "30 fps costs most while dragging", &["30 fps", "15 fps", "Off"]),
        item("Rows", "", &["Normal", "Large"]),
        item("Clean the screen", "Removes shadows, 0.6 s", &[]),
        item("", "", &[]),
    ],
    sound_title: &'static str = "Sound",
    sound: [Item; 7] = [
        item("Volume", "", &[]),
        item("Silent", "Alarms still sound", &[]),
        item("Vibrate", "Holds, messages, alarms", &[]),
        item("Message sound", "", &["Drop", "Knock", "Chirp", "None"]),
        item("Alarm sound", "", &["Bell", "Birds", "Beeps"]),
        item("Recordings", "", &["Smallest", "Speech", "Music", "Plain"]),
        item("Model", "Only Audio has sound", &["Not known", "Audio", "4G"]),
    ],
    // The size of an hour, one microphone, for each choice of "Recordings"; that
    // of FLAC is about so much. Whole beside the longest choice.
    record_sizes: [&'static str; 4] = [
        "ADPCM 16 kHz, 31 MB an hour",
        "FLAC 16 kHz, 70 MB an hour",
        "FLAC 48 kHz, 210 MB an hour",
        "WAV 48 kHz, 346 MB an hour",
    ],
    try_it: &'static str = "Try",
    keys: [Item; 6] = [
        item("Hold time", "Until a press counts as a hold", &["0.3 s", "0.5 s", "0.8 s", "1.2 s"]),
        item("Repeat after", "Arrows and delete", &["0.3 s", "0.4 s", "0.7 s", "Never"]),
        item("Enter sends", "And shift-Enter makes a new line", &[]),
        item("Keyboard light", "", &["Never", "With screen", "Always"]),
        item("Light on pick-up", "Uses a little battery", &[]),
        item("External keyboard", "What is printed on it", &["US", "UK", "German"]),
    ],
    security: [Item; 6] = [
        item("PIN", "Six digits", &[]),
        item("Lock after", "Without touch or key", &["1 min", "5 min", "15 min", "Never"]),
        item("News on lock screen", "Names only, never text", &[]),
        item("Erase after 10 wrong", "Vault, private entries; rest stays", &[]),
        item("Lock vault", "Also when the screen locks", &["1 min", "5 min", "15 min"]),
        item("Lock screen picture", "Everybody can see it", &[]),
    ],
    card: &'static str = "Card",
    inside: &'static str = "Inside",
    free_of: [&'static str; 2] = ["free of", "No card"],
    stores: [&'static str; 5] = ["Music", "Pictures", "Recordings", "Maps", "Everything else"],
    trash: &'static str = "Trash",
    trash_kinds: [&'static str; 10] =
        ["Event", "Contact", "Task", "Note", "Program", "File", "Folder", "Picture", "Recording", "Music"],
    thrown_on: &'static str = "deleted",
    trash_empty: &'static str = "Nothing here",
    trash_empty_why: &'static str =
        "Deleted records and programs, and files of the card, stay here for 30 days.",
    trash_on_card: &'static str = "on the card",
    // While a long file goes for good.
    deleting: &'static str = "Deleting…",
    trash_note: &'static str = "After 30 days each goes for good.",
    // The last day in the trash.
    goes_today: &'static str = "today",
    trash_restore: &'static str = "Restore",
    trash_restore_ask: [&'static str; 2] = ["Bring “", "” back to where it was?"],
    brought_back: [&'static str; 10] = [
        "Event restored",
        "Contact restored",
        "Task restored",
        "Note restored",
        "Program restored",
        "File restored",
        "Folder restored",
        "Picture restored",
        "Recording restored",
        "Music restored",
    ],
    no_menu: &'static str = "This page has no menu",
    stays_in_trash: &'static str = "It could not be stored. It is still in the trash.",
    book_closed: &'static str = "Its book is not open any more",
    too_many_programs: &'static str = "No room for more programs",
    for_good: &'static str = "Delete for good",
    for_good_ask: [&'static str; 2] = ["“", "” cannot be brought back after this."],
    empty_trash: &'static str = "Empty trash",
    empty_it: &'static str = "Empty",
    empty_dots: &'static str = "Empty…",
    // The number stands before the second form.
    empty_ask: [&'static str; 2] = ["1 thing cannot be brought back after this.", "things cannot be brought back after this."],
    storage_page_note: &'static str = "The clock, organiser and vault live inside. They work without the card.",
    eject: &'static str = "Eject",
    eject_head: &'static str = "Eject the card?",
    eject_ask: &'static str = "The music stops, and an open book is closed. Your places are kept.",
    // Why not: see `hand_system::care`.
    eject_held: [&'static str; 9] = [
        "A recording is running. Stop it first.",
        "A track is being recorded. End it first.",
        "A file is being copied. Wait until it is there.",
        "A computer is sending a file. Wait until it is there.",
        "An update is being installed. Wait until it is there.",
        "A computer has pressed the keys. Only you can do this, by hand: try again in a minute.",
        "A backup is being written or read. Wait until it is done.",
        "Records are being exported. Wait until the file is there.",
        "A file is on its way from or to a host. Wait, or stop it.",
    ],
    eject_busy: &'static str = "The card is busy. Try again in a moment.",
    eject_failed: &'static str = "Not everything could be written. The card is still in use.",
    eject_done: &'static str = "You can take the card out",
    ejected: &'static str = "Ejected",
    ejected_note: &'static str = "You can take the card out now. When you put a card in, HandOS uses it by itself.",
    use_card: &'static str = "Use it again",
    format: &'static str = "Format…",
    format_head: &'static str = "Format card",
    format_ask: &'static str = "Everything on the card is lost: music, books, maps, pictures, recordings, tracks and all other files.",
    format_yes: &'static str = "Format",
    format_sure: &'static str = "Erase everything?",
    format_sure_yes: &'static str = "Erase",
    // Behind how much is on the card.
    format_used: &'static str = "are on this card. They cannot be brought back, not from the trash either.",
    format_unknown: &'static str = "Nobody knows what is on this card. It cannot be brought back.",
    unreadable: &'static str = "Cannot be read",
    formatting: &'static str = "Formatting…",
    format_note: &'static str = "HandOS does not know how to read this card. A computer may. If nothing on it is needed, format it.",
    format_done: &'static str = "The card is empty now",
    // In the order of `hand_system::care::NotFormatted`.
    format_failed: [&'static str; 3] = [
        "This card is divided in a way that HandOS does not know. Format it with a computer.",
        "The card is locked against writing.",
        "The card could not be formatted. Put it in again and try once more, or take another one.",
    ],
    // The card as a USB drive.
    card_reader: &'static str = "Card reader",
    lend_why: [&'static str; 2] = [
        usb("The computer gets the whole card as a USB drive, to read and to write. HandOS does without it meanwhile."),
        usb("Nothing else goes through the cable until it is over."),
    ],
    lend_start: &'static str = usb("Start"),
    lend_cable: &'static str = usb("Connect the computer first"),
    // What is going on, and what there is to do: in the order of `Lent`.
    lend_states: [(&'static str, &'static str); 4] = [
        (usb("One moment…"), usb("Everything is being written and closed.")),
        (usb("Waiting for the computer"), usb("It finds a drive with the name HandOS card. If no computer comes, this ends after a minute.")),
        (usb("The computer has the card"), usb("When you are done, eject the drive on the computer. Then it is over here too. Do not just pull the cable.")),
        (usb("One moment…"), usb("HandOS takes the card back and looks at it.")),
    ],
    lend_moved: [&'static str; 2] = [usb("Read"), usb("Written")],
    lend_end: &'static str = usb("End"),
    lend_end_head: &'static str = usb("End it here?"),
    lend_end_ask: &'static str = usb("The computer may still hold back files that it shows as copied. Eject the drive there, and nothing is lost."),
    lend_end_yes: &'static str = usb("End"),
    // In the order of `Back`.
    lend_over: [&'static str; 8] = [
        usb("The computer has ejected it"),
        usb("You have ended it"),
        usb("The lock has ended it"),
        usb("No computer has come"),
        usb("The computer fell silent"),
        usb("The cable was pulled"),
        usb("The time was up"),
        usb("The port or the card did not work"),
    ],
    // In the order of `Health`.
    lend_health: [&'static str; 5] = [
        usb("HandOS has the card again. Nothing on it was changed."),
        usb("HandOS has the card again, and it is in order."),
        usb("HandOS has the card again. The computer had not finished with it: look whether the last files are whole."),
        usb("HandOS has the card again, but there are faults on it. Let a computer repair it."),
        usb("HandOS cannot read the card now. Put it in again, or let a computer repair it."),
    ],
    lend_back: &'static str = usb("HandOS has the card again"),
    lend_first: &'static str = usb("The computer has the card. End that first."),
    card_lent: &'static str = usb("With the computer"),

    // Import and export
    import_title: &'static str = "Import",
    import_it: &'static str = "Import",
    import_done: &'static str = "Everything is stored",
    import_looking: &'static str = "The file is read first. Nothing is stored yet.",
    import_storing: &'static str = "Going back stops it. What is stored by then stays, and nothing comes twice if you begin again.",
    import_rows: [&'static str; 6] = [
        "New",
        "Newer in the file",
        "Here already",
        "Newer here, stays so",
        "Left out",
        "Private, now locked",
    ],
    import_why: &'static str = "Nothing of yours is deleted.",
    import_nothing: &'static str = "The file brings nothing new.",
    import_cut: &'static str = "Of some of them a part is left out, as it is too long or unknown here.",
    import_ended: &'static str = "This has ended. Open the file again.",
    export: &'static str = "Export…",
    export_title: &'static str = "Export",
    export_it: &'static str = "Export",
    export_none: &'static str = "There is nothing to export",
    export_done: &'static str = "It is on the card",
    export_writing: &'static str = "Leave the card in.",
    // In the order of `Record`. They are the names of the files too.
    export_names: [&'static str; 4] = ["Calendar", "Contacts", "Tasks", "Notes"],
    export_why: [&'static str; 4] = [
        "One .ics file in the folder HandOS/Export of the card. The calendars of phones and computers open it.",
        "One .vcf file in the folder HandOS/Export of the card. Phones and computers open it.",
        "One .ics file in the folder HandOS/Export of the card. Some calendars of phones and computers open it.",
        "A text file for each, in a folder below HandOS/Export on the card.",
    ],
    export_table: &'static str = "One .csv file in the folder HandOS/Export of the card, for a spreadsheet.",
    export_open: &'static str = "Whoever has the card can read it.",
    export_left: [&'static str; 2] = ["1 cannot be read and is not in it.", " cannot be read and are not in it."],
    export_private: [&'static str; 2] = ["1 private one is not in it.", " private ones are not in it."],
    entry_counts: [&'static str; 2] = ["1 entry", "entries"],
    vault_out: &'static str = "One sealed .hve file in the folder HandOS/Export of the card. Only this password opens it.",
    vault_out_why: &'static str = "Write it down: nobody can find it out again. You need it on another device too.",
    vault_making: &'static str = "The password is made into a key first, which takes some seconds. Leave the card in.",
    vault_password: &'static str = "Password",
    vault_short: &'static str = "At least 10 letters",
    vault_suggest: &'static str = "Suggest",
    vault_in: &'static str = "A vault, sealed with a password of its own.",
    vault_wrong: &'static str = "This is not its password, or the file is damaged.",
    vault_open: &'static str = "Open",
    // In the order of `hand_system::exchange::Failed`.
    exchange_failed: [&'static str; 11] = [
        "There is no card, or it is another one now.",
        "The card cannot be read or written.",
        "There is not enough room on the card.",
        "The file is not there any more.",
        "This is no text that HandOS can read.",
        "There is nothing in this file that HandOS knows.",
        "There is not enough room inside for all of it. Nothing more was stored.",
        "The memory of the device did not take it.",
        "A computer is changing the records, or too much else. Try again in a moment.",
        "This file is damaged or not whole. Nothing more was stored.",
        "This file wants more memory than the device has.",
    ],

    // Backup
    backup: &'static str = "Backup",
    backup_night: Item = item("Every night", "On a charger, or with 30 % left", &[]),
    back_up_now: &'static str = "Back up now",
    backup_none: &'static str = "No backup on this card",
    backup_none_why: &'static str = "HandOS makes one each night, from 3:00 on, while nobody uses it. Or make one now.",
    backup_no_card: &'static str = "No card",
    backup_no_card_why: &'static str = "Backups go onto the microSD card.",
    // In the order of `BackupKind` and `BackupFit`.
    backup_kinds: [&'static str; 3] = ["At night", "By hand", "Before a restore"],
    backup_fits: [&'static str; 3] = ["", "Damaged", "Too new"],
    backup_private: &'static str = "What is private is in it, but not counted.",
    backup_other: &'static str = "Another lock",
    backup_no_date: &'static str = "No date",
    backup_sealed: &'static str = "Vault, private notes, messages and passwords stay sealed in it. Whoever has the card can read the rest.",
    backup_no_code: &'static str = "You have no recovery code: if this device is lost, nobody can open what is sealed. Security has one.",
    backup_has_code: &'static str = "On another device your recovery code opens what is sealed.",
    backup_making: &'static str = "Everything inside is being copied to the card. Leave it in.",
    backup_checking: &'static str = "The whole backup is read first. Nothing is changed by that.",
    backup_preparing: &'static str = "What is here now goes to the card, then the backup is laid ready. Leave the card in.",
    backup_restarting: &'static str = "The device starts again now and puts everything in place. This can take two minutes. If the power goes, it goes on by itself at the next start.",
    backup_done: &'static str = "The backup is on the card",
    // Whose lock it is, and what that means.
    backup_own: &'static str = "It was made under the lock of this device. Everything in it opens as before, with the PIN that you have now.",
    backup_by_code: &'static str = "It was made under another lock. With the recovery code of that one everything opens here. Without it the vault, private notes, messages and passwords stay out.",
    backup_closed: &'static str = "It was made under another lock, without a recovery code. Its vault, private notes, messages and passwords stay out: nobody can open them here.",
    backup_unsure: &'static str = "This device cannot read its own store, so it cannot tell whose lock this is. If it is its own, everything opens as before.",
    backup_damaged: &'static str = "This file is damaged or not whole. Take another one.",
    backup_newer: &'static str = "A newer HandOS has made it. Install that one first.",
    backup_with_code: &'static str = "Recovery code…",
    backup_type_code: &'static str = "Type the 28 letters that belong to this backup.",
    backup_restore: &'static str = "Restore…",
    backup_ask_head: &'static str = "Go back to this backup?",
    // The day stands between them.
    backup_ask: [&'static str; 2] = ["Everything inside becomes as it was on ", ". What is there now goes to the card first. Then the device starts again."],
    backup_ask_spare: &'static str = ". What is there now cannot be read and is lost. Then the device starts again.",
    restored: &'static str = "The backup is in place. Computers have to be paired again.",
    // In the order of `hand_system::backup::Failed`.
    backup_failed: [&'static str; 9] = [
        "There is no card, or it is another one now.",
        "The card does not take it, or may only be read. Nothing was lost: older backups are still there.",
        "There is not enough room on the card. Nothing was deleted: older backups are still there.",
        "This file is damaged or not whole. Take another one. Nothing was changed.",
        "A newer HandOS has made it. Install that one first. Nothing was changed.",
        "The memory of the device did not take it. Nothing was changed.",
        "Too much was being written meanwhile. Try again in a moment.",
        "An update is on trial or just installed. Wait a minute and try again.",
        "Unlock the device once with your PIN, then try again.",
    ],
    time: [Item; 6] = [
        // Network and GPS; one of them; or neither.
        item("Set by", "", &["Automatic", "Network", "Hand", "GPS"]),
        item("Date", "", &[]),
        item("Time", "", &[]),
        item("Time zone", "Summer time by itself", &[]),
        item("24 hours", "", &[]),
        item("Week starts", "", &["Monday", "Sunday"]),
    ],
    zone: &'static str = "Time zone",
    zone_none: &'static str = "Not chosen: the clock shows UTC",
    which_time: &'static str = "Which time is right?",
    which_time_ask: [&'static str; 3] = ["The network says ", ". The clock says ", ". Look at another clock."],
    take_time: &'static str = "Network's",
    zone_ask: &'static str = "The clock is set. Which place has the same time as you? Summer time comes by itself.",
    zone_search: &'static str = "City or country",
    zone_world: &'static str = "The same all over the world",
    zone_tip: &'static str = "Try the country, or a large city near you.",
    zone_use: &'static str = "Use",
    // "UTC+1, summer +2"
    summer: &'static str = "summer",
    later: &'static str = "Later",
    language_title: &'static str = "Language",
    language: [Item; 4] = [
        // Each calls itself so, in all languages. The order of `LANGUAGES`
        item("Language", "", &["English", "Deutsch", "Français"]),
        item("Units", "", &["km, °C", "miles, °C", "miles, °F"]),
        item("Decimal sign", "", &["1.5", "1,5"]),
        item("Radio region", "Sets the LoRa rules", &["Europe 868", "N. America 915", "Australia 915", "Receive only"]),
    ],
    language_speaks: &'static str = "English while it speaks",
    language_later: &'static str = "From the next start on",
    // Said in English
    language_missing: &'static str = "Its words are not there. Install the last update again",
    access: [Item; 6] = [
        item("Large text", "Six rows instead of eight", &[]),
        item("Less movement", "No slides, whole pages, 15 fps", &[]),
        item("Speak the screen", "The focused item first. In English", &[]),
        item("Speech volume", "Also while silent", &[]),
        item("Speech rate", "", &[]),
        item("Hold time", "", &["0.3 s", "0.5 s", "0.8 s", "1.2 s"]),
    ],
    updates: [Item; 3] = [
        item("Look by itself", "Once a day, on Wi-Fi", &[]),
        item("Early versions", "Newer, less tested", &[]),
        item("Go back to", "Keeps your data", &[]),
    ],
    // Above `update_where`, where it can ask the network too.
    online: &'static str = "Online…",
    // To switch it on, and off.
    // What the map becomes: for walks, and back.
    map_looks: [&'static str; 2] = ["Map for walks", "Map for streets"],
    coordinates: &'static str = "Coordinates…",
    // In the order of the setting.
    coordinate_kinds: [&'static str; 3] = ["Degrees", "UTM", "MGRS"],
    // What maps have near here without a name. The first are the words that
    // somebody may type for it, with a space between, the second what it is.
    near_kinds: [[&'static str; 2]; 8] = [
        ["drinking water fountain tap", "Drinking water"],
        ["toilets restroom", "Toilet"],
        ["hospital pharmacy doctor clinic health", "Health"],
        ["hotel hostel camping lodging hut", "Lodging"],
        ["food restaurant cafe pub bar", "Food"],
        ["shop store", "Shop"],
        ["station train", "Station"],
        ["peak summit", "Peak"],
    ],
    online_map: [&'static str; 2] = ["Map from Internet…", "No map from Internet"],
    online_map_head: &'static str = "Map from the Internet?",
    online_map_ask: &'static str = "Where no map is on the card, openstreetmap.org sends one while you look. It sees your internet address and which places you look at.",
    online_map_yes: &'static str = "Use it",
    online_map_off: &'static str = "Switched off. What had come is deleted.",
    update_asks: &'static str = "Look now asks the card and the website of HandOS, which sees your internet address and nothing else of you.",
    look_now: &'static str = "Look now",
    // Beside the name of the version, in the order of `UpdateState`.
    update_states: [&'static str; 14] = [
        "Cannot install updates",
        "Nobody has looked yet",
        "Looking…",
        "No update on the card",
        "There is an update on the card",
        "Installing…",
        "Nothing was installed",
        "Restart to use the new version",
        "Up to date",
        "The part for apps is missing",
        "This is the newest version",
        "The website cannot be asked",
        "There is a newer version",
        "Loading onto the card…",
    ],
    load_update: &'static str = "Load",
    update_loads: &'static str = "You can leave this page. If Wi-Fi goes, it goes on later. Nothing is installed before you are asked.",
    update_is_new: &'static str = "There is a new version of HandOS: see Settings, Updates",
    go_back: &'static str = "Go back",
    go_back_ask: &'static str = "Go back to this version?",
    update_no_key: &'static str = "This build knows no key for updates. It could not tell a real one from a forged one, so it installs none.",
    update_by_usb: &'static str = "A new version comes from a computer, by USB.",
    update_where: &'static str = "Put the file of the update into the folder Updates of the card. Its name ends in .hup.",
    update_ages: [&'static str; 3] = ["Newer than this one", "The same as this one", "Older than this one"],
    // In the order of `Shows`.
    update_shows: [&'static str; 3] = [
        "It takes some two minutes and a restart. If the new version does not start well, this one comes back.",
        "It takes some two minutes and a restart. If the new version does not start well, this one comes back. \
         The part for your own apps follows from the same file, so leave it on the card.",
        "HandOS itself has this version already. This is its part for your own apps. It needs no restart.",
    ],
    update_older: &'static str = "What was mended since then will be broken again.",
    update_apps_rest: &'static str = "Your own apps will not run with it until their part is there too.",
    install_update: &'static str = "Install",
    update_ask: &'static str = "Install this version?",
    update_ask_older: &'static str = "Install an older version?",
    update_going: [&'static str; 2] = [
        "Leave the card in and the device on. If the power goes, this version stays.",
        "Leave the card in and the device on. If the power goes, your own apps wait until you install this again.",
    ],
    update_restart: &'static str = "It is in place, and starts with the next restart. It is on trial for a minute then: leave the device on. If it does not start well, this version comes back.",
    update_done: &'static str = "Your own apps can run again.",
    update_waits: &'static str = "HandOS itself is new and works, and nothing of yours is lost. Your own apps may not run until their part is there: put the file of this version on the card and look again.",
    update_reminds: &'static str = "The update has a second part: look in Settings, Updates",
    // Why not: see `hand_system::updates`.
    update_failed: [&'static str; 11] = [
        "The file cannot be read. Is the card still in?",
        "The battery needs 20 % for this.",
        "An app is at work. Close it first.",
        "The file is damaged or not whole. Copy it again.",
        "The file is not signed for HandOS. Do not trust where it came from.",
        "The file is for another device.",
        "The file is too large for this device.",
        "HandOS and your own apps would not fit together.",
        "There is nothing in it that this device needs.",
        "The memory of the device did not take it.",
        "This version is on trial itself. Wait a minute and try again.",
    ],
    parts: [&'static str; 7] = ["Display", "Keyboard, touch", "LoRa", "GPS", "Sound", "Motion", "Cellular"],
    licences: &'static str = "Licences",
    // On the page About.
    build: &'static str = "Build",
    no_release: &'static str = "Not a release",
    own_apps: &'static str = "Apps of your own",
    running_for: &'static str = "Running for",
    board_parts: &'static str = "Parts",
    parts_found: [&'static str; 2] = ["of", "found"],
    guide_at: [&'static str; 2] = ["The guide, to read on a computer or phone:", "timschmidt.github.io/handos"],
    // What else one may type to find a page, in the order of `pages`.
    page_words: [&'static str; 15] = [
        "wireless flight airplane bluetooth gps lora mesh",
        "brightness backlight dark invert font animation refresh ghosting",
        "ringtone mute loud beep buzz audio speaker",
        "keyboard touch press layout",
        "battery charge saver",
        "password passcode code unlock privacy",
        "memory space sd card eject format disk",
        "clock hour summer",
        "country metric temperature frequency",
        "accessibility voice reader big",
        "upgrade firmware new",
        "version licence licences hardware parts guide help",
        "sync pair pc laptop desktop",
        "wireguard tailscale tunnel",
        "save restore copy archive recovery",
    ],
    hardware_test: &'static str = "Hardware test",

    // Hardware test; the order is that of `Test`.
    tests: [&'static str; 15] = [
        "Keys", "Touch", "Display", "Lights", "Sound", "Microphone", "Card", "Wi-Fi", "GPS", "Mesh radio", "Motion",
        "Battery", "Vibration", "USB", "Bluetooth",
    ],
    test_texts: [&'static str; 15] = [
        "Press every key once. It turns black. If touch fails too, hold ⌫ to leave.",
        "Wipe over all fields. They turn black.",
        "Four pictures follow. Look for missing dots and lines. A tap or a key shows the next one.",
        "All lights are fully on now. Do you see them?",
        "Play a tone, and listen. It is as loud as your alarm.",
        "Say something.",
        "Writes a small file, reads it again and deletes it. Your files stay as they are.",
        "Looks for networks. Nothing is sent.",
        "Looks for satellites. Under the open sky that takes a minute, in a house it may fail though the part is good.",
        "Whether its chip answered at the last start. Nothing is sent.",
        "Turn the device over, and back.",
        "What the gauge of the battery says.",
        "The motor shakes three times. Hold the device in your hand.",
        "Plug a cable in, or pull it out. Any charger will do.",
        "Looks for a keyboard that waits for pairing, and asks it for its name.",
    ],
    // As printed on the keys.
    key_names: [&'static str; 4] = ["alt", "shift", "mic", "sym"],
    test_seen: &'static str = "Were they clean?",
    test_felt: &'static str = "Did you feel it?",
    cable_in: &'static str = "A cable is in",
    cable_out: &'static str = "There is no cable in",
    no_keyboard_yet: &'static str = "No keyboard yet",
    keyboards_heard: &'static str = "keyboards heard",
    test_heard: &'static str = "Did you hear it?",
    verdicts: [&'static str; 3] = ["Not tried", "Passed", "Failed"],
    never_tested: &'static str = "Nothing was tested yet",
    last_tested: &'static str = "Last tested on",
    test_all: &'static str = "Test all",
    test_fails: &'static str = "It fails",
    switched_off: &'static str = "Switched off. The radios are in Settings.",
    satellites_heard: &'static str = "satellites heard",
    no_satellites: &'static str = "No satellites yet",
    networks_found: &'static str = "networks found",
    no_networks_yet: &'static str = "No networks yet",
    chip_silent: &'static str = "The chip does not answer",
    chip_answers: &'static str = "answered",
    card_proved: &'static str = "kB written and read again",
    region_ask: &'static str = "Choose the country you are in. Other rules may be against the law there.",
    region_head: &'static str = "Radio region",
    region_yes: &'static str = "Change",

    // Organiser
    views: [&'static str; 4] = ["Day", "Week", "Month", "Agenda"],
    agenda: &'static str = "Agenda",
    event: &'static str = "Event",
    new_event: &'static str = "New event",
    event_rows: [&'static str; 6] = ["When", "Time", "Repeat", "Alarm", "Place", "Notes"],
    repeats: [&'static str; 9] = [
        "Never",
        "Every day",
        "Weekdays",
        "Every week",
        "Every 2 weeks",
        "Every month",
        "Every year",
        "Another rule…",
        "By a rule",
    ],
    // The page for a rule of one's own
    repeat_head: &'static str = "Repeat",
    repeat_rows: [&'static str; 4] = ["Every", "On", "Ends", "Times"],
    repeat_units: [[&'static str; 2]; 4] = [["day", "days"], ["week", "weeks"], ["month", "months"], ["year", "years"]],
    repeat_ends: [&'static str; 3] = ["Never", "On a day…", "After so many times"],
    repeat_ends_short: [&'static str; 3] = ["Never", "On a day", "After so many times"],
    // Of 2 days, weeks, months, years
    repeat_every: [&'static str; 4] = ["Every", "Every", "Every", "Every"],
    repeat_on: &'static str = "on",
    repeat_on_the: &'static str = "on the",
    repeat_of: &'static str = "of",
    repeat_until: &'static str = "until",
    repeat_times: [&'static str; 2] = ["once", "times"],
    repeat_places: [&'static str; 5] = ["1st", "2nd", "3rd", "4th", "last"],
    repeat_day: &'static str = "Day",
    repeat_begins: &'static str = "It begins on",
    repeat_short: &'static str = "Not every month has this day. Those without it are left out.",
    ends_too_early: &'static str = "It begins after that day",
    // As `ALARMS`
    alarms: [&'static str; 7] = [
        "When it starts",
        "5 min before",
        "15 min before",
        "30 min before",
        "1 h before",
        "1 day before",
        "1 week before",
    ],
    starts_at: &'static str = "Starts at",
    // What to open of an event that repeats. A day follows, but for the first.
    series: &'static str = "Open all of them",
    only_this: &'static str = "Only",
    from_then: [&'static str; 2] = ["From", "on"],
    leave_out: &'static str = "Leave out",
    left_out: &'static str = "Left out",
    alarms_word: &'static str = "alarms",
    at_start: &'static str = "start",
    many_alarms: &'static str = "Four alarms are the most",
    no_alarm: &'static str = "None",
    before: &'static str = "before",
    all_day: &'static str = "All day",
    // Before the last day of one that has several: "All day, to Wed 6 Jan".
    till_day: &'static str = "to",
    // On how many days it is, at most 45.
    day_count: &'static str = "Days",
    bad_days: &'static str = "From 1 to 45 days",
    all_day_short: &'static str = "All d.",
    send: &'static str = "Send",
    event_deleted: &'static str = "Event deleted",
    delete_event: &'static str = "Delete event",
    delete_event_dots: &'static str = "Delete event…",
    delete_series: &'static str = "Delete all of them",
    no_event_here: &'static str = "No event here",
    no_events: &'static str = "Nothing planned",
    no_events_why: &'static str = "What lies ahead is listed here, day by day.",
    on_next_day: &'static str = "next day",
    choose_day: &'static str = "Choose a day",
    use_day: &'static str = "Use",
    time_word: &'static str = "Time",
    from: &'static str = "From",
    to: &'static str = "To",
    bad_time: &'static str = "That is not a time",
    contact: &'static str = "Contact",
    edit_contact: &'static str = "Edit contact",
    edit: &'static str = "Edit",
    look_up: &'static str = "Look up",
    by_mesh: &'static str = "mesh",
    contact_fields: [&'static str; 7] = ["Given", "Family", "Company", "Mobile", "Email", "Mesh", "Note"],
    birthday: &'static str = "Birthday",
    message: &'static str = "Message",
    find_them: &'static str = "Find",
    share: &'static str = "Share",
    share_dots: &'static str = "Share…",
    share_how: &'static str = "Point the camera of a phone at it. It offers to keep the contact.",
    share_no_note: &'static str = "The note is too long for it and stays here.",
    share_too_long: &'static str = "Too much for a QR code. A file on the card takes all of it.",
    share_private_head: &'static str = "Save a private contact?",
    share_private_why: &'static str = "On the card it is not encrypted. Whoever has the card can read it.",
    contact_saved: &'static str = "Saved in the folder Contacts",
    heard: &'static str = "heard",
    ago: &'static str = "{} ago",
    // With a number before it, in `ago`
    days_ago: [&'static str; 2] = ["day", "days"],
    hops: [&'static str; 3] = ["direct", "1 hop", "hops"],
    new_contact: &'static str = "New contact",
    contact_deleted: &'static str = "Contact deleted",
    delete_contact: &'static str = "Delete contact",
    no_position_told: &'static str = "No position from them",
    not_on_mesh: &'static str = "Not on the mesh",
    nobody: &'static str = "Nobody",
    nobody_why: &'static str = "No name starts like this.",
    tasks: &'static str = "Tasks",
    task: &'static str = "Task",
    new_task: &'static str = "New task",
    task_rows: [&'static str; 5] = ["Due", "Priority", "Repeat", "Remind", "Notes"],
    // Of a task that repeats, and was ticked.
    next_time: &'static str = "Next:",
    no_next_time: &'static str = "Not ticked: it repeats, and the date is not known yet",
    remind_ways: [&'static str; 2] = ["No reminder", "Another time"],
    task_deleted: &'static str = "Task deleted",
    delete_task: &'static str = "Delete task",
    late: &'static str = "Late,",
    tomorrow: &'static str = "Tomorrow",
    show: &'static str = "Show…",
    show_done: &'static str = "Show done",
    hide_done: &'static str = "Hide done",
    no_tasks: &'static str = "Nothing to do",
    no_tasks_why: &'static str = "Tasks you add are listed here.",
    priorities: [&'static str; 4] = ["None", "1", "2", "3"],
    dues: [&'static str; 4] = ["No day", "Today", "Tomorrow", "Choose…"],
    none: &'static str = "None",

    // Messages and mesh
    you: &'static str = "You",
    nodes: &'static str = "Nodes",
    mesh_nodes: &'static str = "Mesh nodes",
    node_tabs: [&'static str; 3] = ["Heard", "Map", "Channels"],
    node_kinds: [&'static str; 5] = ["Companion", "Repeater", "Room server", "Sensor", "Unknown"],
    unknown_distance: &'static str = "distance not known",
    no_position: &'static str = "no position",
    compass: [&'static str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"],
    nets: [&'static str; 3] = ["MeshCore", "Reticulum", "SMS"],
    trace: &'static str = "Trace",
    trace_sent: &'static str = "Trace sent",
    trace_too_far: &'static str = "It is too far away for a trace",
    not_now_sent: &'static str = "It cannot be sent now",
    stranger: &'static str = "only heard",
    stranger_note: &'static str = "Only heard, never written to",
    namesake_note: &'static str = "Somebody else has this name",
    mesh_listens: &'static str = "The radio only listens.",
    mesh_listens_why: &'static str = "Nothing can be sent to the mesh.",
    needs_clock: &'static str = "Set the clock first",
    nobody_to_send: &'static str = "There is no conversation to send it to",
    nobody_heard: &'static str = "Nobody heard",
    since_start: &'static str = "since the last start",
    mesh_is_off: &'static str = "LoRa mesh is off. Its switch is in Radios.",
    mesh_since: &'static str = "The radio has listened for",
    no_channels: &'static str = "No channels",
    unproven: &'static str = "sender not checked",
    post_connect: &'static str = "Connect over Wi-Fi",
    post_ways: [&'static str; 5] = ["Off", "Waits for Wi-Fi", "Connecting…", "The server does not answer", "Connected"],
    post_needs: [&'static str; 3] = ["Enter a server first", "Make an address first", "Connect over Wi-Fi is off"],
    post_server: &'static str = "Server",
    post_server_hint: &'static str = "Host name",
    post_name: &'static str = "Name",
    post_name_hint: &'static str = "others see it",
    post_address: &'static str = "Your address",
    post_no_address: &'static str = "Others need it to write to you. Its key stays on this device.",
    make_address: &'static str = "Make one",
    post_said: [&'static str; 3] = ["not announced", "being announced…", "announced"],
    post_by_itself: (&'static str, &'static str) = ("Announce by itself", "At each connection"),
    post_strangers: (&'static str, &'static str) = ("Messages of strangers", "Of people you never wrote to"),
    post_announce: &'static str = "Announce",
    post_write: &'static str = "Write to…",
    post_copy: &'static str = "Copy address",
    post_forget: &'static str = "Delete address",
    post_forget_ask: &'static str = "Nobody can reach you by it again. What waits is not sent. Conversations stay.",
    post_their_address: &'static str = "Their address",
    post_their_name: &'static str = "Their name",
    post_write_note: &'static str = "The name is for you. They are not told of it.",
    post_begin: &'static str = "Write",
    post_bad_address: &'static str = "It has 32 digits, 0 to 9 and a to f",
    keep_node: &'static str = "Keep",
    node_kept: &'static str = "stays in the list",
    delete_node: &'static str = "Delete node",
    node_deleted: &'static str = "Node and messages deleted",
    everyone_reads: &'static str = "Everyone can read this",
    private_channel: &'static str = "Private",
    people: [&'static str; 2] = ["1 person", "people"],
    join_channel: &'static str = "Join…",
    join_title: &'static str = "Join a channel",
    new_channel: &'static str = "New channel",
    new_channel_note: &'static str = "It gets a key of its own. Only who has the key can read it: invite them from its page.",
    make_it: &'static str = "Make",
    needs_name: &'static str = "It needs a name",
    link_or_key: &'static str = "Link or key",
    name_from_link: &'static str = "a link has one",
    join_note: &'static str = "A link from a code, or a key of 32 digits. A name like #hikers is open to all who know it.",
    bad_link: &'static str = "This is no link and no key",
    invite_note: &'static str = "Whoever scans it can read and write here.",
    copy_link: &'static str = "Copy link",
    node_word: &'static str = "Node",
    login: &'static str = "Login",
    log_in: &'static str = "Log in",
    logins: [&'static str; 5] = ["Not yet", "Asking…", "No answer. Password?", "Logged in", "Logged in as admin"],
    way_word: &'static str = "Way",
    way_unknown: &'static str = "Not known. Messages go to all.",
    way_runs: &'static str = "Looking for it…",
    find_way: &'static str = "Find a way",
    forget_way: &'static str = "Forget the way",
    mesh_silent: &'static str = "No answer",
    trace_done: &'static str = "There and back:",
    trace_home: &'static str = "Back here",
    status: &'static str = "Status",
    up_for: &'static str = "on for",
    heard_packets: &'static str = "heard",
    sent_packets: &'static str = "sent",
    position: &'static str = "Position",
    quick: &'static str = "Quick…",
    quick_texts: [&'static str; 6] = ["On my way", "Yes", "No", "Arrived", "Call me", "Where are you?"],
    left: &'static str = "left",
    message_hint: &'static str = "Message",
    deliveries: [&'static str; 10] = [
        "Waiting", "Sent", "Passed on", "Delivered", "Not delivered", "Being sent", "Perhaps sent", "Not accepted there",
        "They ask for too much work", "No answer for a day",
    ],
    read_all: &'static str = "Read all",
    too_large: [&'static str; 2] = ["Refused: a message of", "The most here is"],
    send_again: &'static str = "Send again",
    heard_by: &'static str = "Heard by",
    sent_earlier: &'static str = "Sent earlier, or a copy:",
    sent_ahead: &'static str = "Their clock is ahead:",
    sent_at: &'static str = "Sent",
    position_ask: &'static str = "Your position goes to everyone who can read this conversation.",
    position_head: &'static str = "Send position",
    delete_chat: &'static str = "Delete conversation",
    chat_deleted: &'static str = "Conversation deleted",
    delete_all_messages: &'static str = "Delete all messages",
    messages_deleted: &'static str = "Messages deleted",
    no_messages: &'static str = "No messages",
    no_messages_why: &'static str = "Say something.",
    channel_word: &'static str = "Channel details",
    private_kind: &'static str = "private channel",
    public_kind: &'static str = "public channel",
    who_reads: &'static str = "Who can read this",
    reads_private: [&'static str; 2] =
        ["Anyone who has the channel key: ", " you added. Repeaters pass it on but cannot read it."],
    reads_all: &'static str = "Anyone who has the channel key. Repeaters pass it on but cannot read it.",
    reads_public: &'static str = "Everyone near the mesh: the key of this channel is known to all.",
    channel_rows: [&'static str; 3] = ["Key", "Heard", "Notify"],
    key_made: [&'static str; 2] = ["-bit, made here", "-bit, known to all"],
    muted: &'static str = "quiet",
    notify: [&'static str; 4] = ["Sound", "Vibrate", "Show only", "Nothing"],
    invite: &'static str = "Invite",
    new_key: &'static str = "New key…",
    new_key_head: &'static str = "New key",
    new_key_ask: &'static str = "Everyone you added needs the new key before they can read or write here again.",
    new_key_yes: &'static str = "Make key",
    leave: &'static str = "Leave",
    leave_ask: &'static str = "The key is forgotten. To come back you need an invitation.",
    phone: &'static str = "Phone",
    phone_tabs: [&'static str; 3] = ["Keypad", "Recent", "Contacts"],
    call: &'static str = "Call",
    sms: &'static str = "SMS",
    call_kinds: [&'static str; 3] = ["Out", "In", "Missed"],
    no_calls: &'static str = "No calls",
    ringing: &'static str = "Ringing",
    calls_you: &'static str = "Calls you",
    no_number: &'static str = "No number",
    decline: &'static str = "Decline",
    missed_call: &'static str = "Missed call",
    missed_calls: &'static str = "missed calls",
    no_emergency: &'static str = "Do not count on it for emergency calls",
    modem_says: [&'static str; 9] = [
        "Cellular is off", "The modem starts", "No SIM card", "The SIM card wants its PIN",
        "The SIM card wants its PUK", "The SIM card does not work", "Looking for a network",
        "The network refuses this SIM", "The modem does not answer",
    ],
    roaming: &'static str = "roaming",
    text_data: &'static str = "(Data for a program, not a text)",
    sim_pin: &'static str = "SIM PIN",
    sim_puk: &'static str = "PUK, 8 digits",
    sim_new_pin: &'static str = "New PIN, 4 to 8 digits",
    sim_tries: &'static str = "Nobody knows how many tries are left",
    cellular_ask: &'static str = "The modem looks for a network and says which SIM card it has. Calls and texts can cost money.",
    mute: &'static str = "Mute",
    speaker: &'static str = "Speaker",
    keypad: &'static str = "Keypad",
    call_ended: &'static str = "The call has ended",
    end_call: &'static str = "End call",
    note_word: &'static str = "Note",

    no_position_yet: &'static str = "No position from GPS yet",

    // Maps
    no_maps: &'static str = "No maps",
    no_maps_why: &'static str = "Copy a map file to the\nfolder Maps on the card.",
    gps_searches: &'static str = "Looking for satellites",
    gps_off: &'static str = "GPS is off",
    track: &'static str = "Track",
    finish: &'static str = "Finish",
    marked: &'static str = "Place marked",
    not_marked: &'static str = "Nothing is recorded now",
    finish_ask: &'static str = "It is written to the card, into the folder Tracks.",
    finish_no_card: &'static str = "There is no card. The track waits for one until HandOS is switched off.",
    reading: &'static str = "Reading…",
    my_places: &'static str = "Places",
    // After a distance and a direction: "1.2 km NE of the map's middle".
    from_middle: &'static str = "of the map's middle",
    place_tabs: [&'static str; 2] = ["Places", "Tracks"],
    save_place: &'static str = "Save place…",
    new_place: &'static str = "New place",
    place_deleted: &'static str = "Place deleted",
    places_full: &'static str = "There is room for 100 places",
    places_foreign: &'static str = "Places.gpx has more in it than HandOS can keep",
    no_places: &'static str = "No places yet",
    no_places_why: &'static str = "Hold a finger on the map, or\nchoose Save place in its menu.",
    no_tracks: &'static str = "No tracks yet",
    no_tracks_why: &'static str = "Track on the map\nrecords where you go.",
    no_card_walks: &'static str = "Places and tracks\nare on the card.",
    track_writing: &'static str = "The track is being written…",
    track_waits: &'static str = "A track waits for a card",
    track_failed: &'static str = "Not written yet. It is tried again.",
    track_deleted: &'static str = "Track deleted",
    // Before the number, and behind it: "16 of 120 places".
    track_places: [&'static str; 2] = [" places", " of "],
    track_unreadable: &'static str = "This track cannot be read",
    average: &'static str = "Average",
    finish_head: &'static str = "Finish the track?",
    trip: [&'static str; 4] = ["Distance", "Time", "Speed", "Climb"],
    speeds: [&'static str; 2] = ["km/h", "mph"],
    save_area: &'static str = "Save area",
    saved_areas: &'static str = "Saved areas",
    areas: &'static str = "Areas",
    detail: &'static str = "Detail",
    map_details: [&'static str; 5] = ["cities only", "towns, main roads", "country roads", "with paths", "with buildings"],
    map_about: &'static str = "about",
    map_too_large: &'static str = "Too large for one map",
    map_whole: &'static str = "The whole map",
    map_server: &'static str = "Map server",
    map_server_row: &'static str = "Map server…",
    map_server_hint: &'static str = "maps.example.org/",
    map_server_note: &'static str = "The address of a list of map files on a server of your own. On a computer in this network, “cargo xtask maps serve” offers a folder. HandOS has no server of its own.",
    map_server_osm: &'static str = "tile.openstreetmap.org does not allow offline copies, so it cannot be used here.",
    map_server_files: [&'static str; 2] = ["map file", "map files"],
    map_server_quantum: [&'static str; 2] = ["Encrypted, not against quantum computers", "Encrypted, also against quantum computers"],
    map_not_there: &'static str = "Not on the map server",
    asking: &'static str = "Asking…",
    no_network: &'static str = "Waits for a network",
    // What can be wrong with something on the network. hand-system knows
    // which is which.
    net_troubles: [&'static str; 15] = [
        "Not an address",
        "Server not found",
        "No answer",
        "Not encrypted",
        "The clock is not set",
        "Not the right certificate",
        "Not on the server",
        "The server refuses",
        "Not allowed by its owner",
        "Too large for one map",
        "The card is full",
        "The card failed",
        "Damaged on the way",
        "Not a map",
        "Too little memory now",
    ],
    card_free: [&'static str; 2] = ["card:", "free"],
    offline_ok: &'static str = "Offline copies allowed",
    offline_no: &'static str = "No offline copies from here",
    no_source: &'static str = "None set up",
    credit_odbl: &'static str = "Data © OpenStreetMap contributors, ODbL",
    credit_long: [&'static str; 2] =
        ["Map data © OpenStreetMap contributors,", "available under the Open Database Licence"],
    save: &'static str = "Save",
    update: &'static str = "Update",
    new_area: &'static str = "New area",
    downloading: &'static str = "Downloading,",
    built_in: &'static str = "Built in · zoom",
    up_to: &'static str = "to",
    no_date: &'static str = "no date",
    delete_area: &'static str = "Delete area",
    delete_area_ask: &'static str = "The map of this area leaves the card.",
    card_word: &'static str = "Card",
    card_use: [&'static str; 3] = ["Maps", "other", "free"],
    gps_rows: [&'static str; 5] = ["Fix", "Accuracy", "Height", "Speed", "Course"],
    gps_used: &'static str = "used",
    no_fix: &'static str = "None yet",
    signal_unit: &'static str = "Signal, dB-Hz",
    from_sky: &'static str = "from sky,",
    restart: &'static str = "Restart",
    switch_on: &'static str = "Switch on",
    restart_gps: &'static str = "The receiver starts afresh",

    // Terminal
    hosts: &'static str = "Hosts",
    connect: &'static str = "Connect",
    host_keys: &'static str = "Keys",
    no_hosts: &'static str = "No hosts",
    no_hosts_why: &'static str = "Computers that you reach\nby SSH are listed here.",
    connecting: &'static str = "Connecting",
    ssh_no_way: &'static str = "No way to this address",
    ssh_bad_host: &'static str = "The address or user is not usable",
    // At most 48 bytes each.
    ssh_offline: &'static str = "No network. Join a Wi-Fi in Settings",
    ssh_locked: &'static str = "The vault was locked before the login",
    ssh_typing_lost: &'static str = "It broke. The last typing may be lost",
    ssh_says: &'static str = "Host:",
    // In the order of `hand_system::ssh::why`.
    ssh_errors: [&'static str; 10] = [
        "The connection broke",
        "The host does not answer",
        "The connection is dead",
        "The host refused the login",
        "The host key is wrong",
        "The host speaks another SSH",
        "The host refuses a shell",
        "No random numbers",
        "Damaged data",
        "Agreeing on keys went wrong",
    ],
    connect_again: &'static str = "Connect again",
    enter_again: &'static str = "Closed · Enter connects again",
    new_host_word: &'static str = "New host",
    edit_host: &'static str = "Edit host",
    delete_host: &'static str = "Delete host",
    host_deleted: &'static str = "Host deleted",
    delete_host_head: &'static str = "Delete this host?",
    delete_host_ask: [&'static str; 2] = ["“", "” goes, and with it the known key. Undo is there for a moment only. A key in the vault stays."],
    no_address: &'static str = "It has no address yet",
    too_many_hosts: &'static str = "No room for more hosts",
    host_fields: [&'static str; 6] = ["Name", "Address", "Port", "User", "Log in by", "Command"],
    address_hint: &'static str = "Name or number",
    command_hint: &'static str = "The usual shell",
    by_key: &'static str = " · key",
    by_password: &'static str = " · password",
    key_word: &'static str = "Key",
    // In front of the name of the jump host, in the list and on its page.
    by_jump: &'static str = " · via ",
    via: &'static str = "Via",
    no_via: &'static str = "Via: none",
    via_gone: &'static str = "Via: deleted",
    more_hosts: &'static str = "More hosts",
    no_jump: &'static str = "Its jump host is not there",
    jump_refuses: &'static str = "The jump host does not lead there",
    login_note: &'static str = "The password is asked for each time, also if the host does not take the key.",
    telnet: &'static str = "Telnet, unprotected",
    by_telnet: &'static str = " · Telnet",
    telnet_note: &'static str = "Everybody on the way can read and change all of it, passwords too. Only for old equipment close by.",
    // The first line in the terminal.
    telnet_opens: &'static str = "Telnet: others on the way can read this.",
    link_closed: &'static str = "Connection closed",
    disconnect: &'static str = "Disconnect",
    // In front of the host's name.
    to_session: &'static str = "To",
    to_files_of: &'static str = "To files of",
    new_session: &'static str = "One more shell",
    sessions_taken: &'static str = "Two connections are open. Disconnect one first.",
    files_taken: &'static str = "The files of a host are open. Disconnect there first.",
    on_its_side: &'static str = "On its side",
    upright: &'static str = "Upright",
    columns: &'static str = "Columns…",
    // As `COLUMNS`.
    columns_of: [&'static str; 3] = ["40 columns", "30, large", "48, small"],
    inside_name: &'static str = "This device",
    inside_detail: &'static str = "HandOS shell",
    inside_hello: &'static str = "The shell of this device. It reads and\nchanges nothing. Type \x1b[1mhelp\x1b[0m.\n\n",
    inside_help: &'static str = "ls [FOLDER]     what is on the card\n\
         cd FOLDER       go there\n\
         pwd             where we are\n\
         cat FILE        show a text\n\
         status          how the device is\n\
         radio           what the radios do\n\
         log             what has failed\n\
         dns NAME        its address\n\
         tcp HOST PORT   does it answer?\n\
         http ADDRESS    ask a web server\n\
         clear, exit\n\
         Ctrl-C stops what runs.\n",
    inside_what: &'static str = "No such command. See help.",
    inside_what_address: &'static str = "Not like this. See help.",
    inside_no_card: &'static str = "There is no card",
    inside_no_folder: &'static str = "No such folder",
    inside_no_file: &'static str = "No such file",
    inside_no_text: &'static str = "This is not a text",
    inside_card_silent: &'static str = "The card does not answer",
    inside_no_name: &'static str = "Nobody knows this name",
    inside_no_fault: &'static str = "Nothing has failed since the last start.",
    // In front of the time that it took.
    inside_open: &'static str = "Open after ",
    // In front of what the device says about each: battery, card, free on it,
    // Wi-Fi, time, and how long it runs.
    inside_status: [&'static str; 6] = ["Battery  ", "Card     ", ", free ", "Wi-Fi    ", "Time     ", "Running  "],
    snippets: &'static str = "Snippets",
    new_snippet: &'static str = "New snippet",
    edit_snippet: &'static str = "Edit snippet",
    delete_snippet: &'static str = "Delete snippet",
    snippet_deleted: &'static str = "Snippet deleted",
    no_snippets: &'static str = "No snippets yet",
    no_snippets_why: &'static str = "Lines that you type often, one tap away.",
    snippets_full: &'static str = "No room for more snippets",
    snippet_how: &'static str = "It is typed, and Enter is up to you.",
    insert: &'static str = "Insert",
    paste: &'static str = "Paste",
    trust: &'static str = "Trust",
    new_host: &'static str = "New host",
    new_host_ask: [&'static str; 2] = ["First time connecting to ", ". Compare its key:"],
    changed_host: &'static str = "Stopped: other key",
    changed_host_why: &'static str = " has not the key it had. Somebody may be in between. It shows now:",
    type_key_end: &'static str = "To accept it, type its last 6 characters",
    other_key: &'static str = "These are others",
    replace: &'static str = "Replace",
    old_exchange: &'static str = "Not quantum-safe",
    old_exchange_why: &'static str = " needs an update. Who records this connection today may read it one day, with a \
         quantum computer.",
    old_exchange_fine: &'static str = "Do not warn for this host",
    warn_of_old: &'static str = "Warn if not quantum-safe",
    // In front of the name of the exchange.
    last_exchange: [&'static str; 2] = ["Last: not safe · ", "Last: safe · "],
    no_exchange: &'static str = "No connection yet",
    password_wrong: &'static str = "The host did not take it. ",
    password_for: &'static str = "Password for",
    host_asks: &'static str = "asks",
    host_words: &'static str = "The host’s own words:",
    answer: &'static str = "Answer",
    answer_shown: &'static str = "The host lets the answer be shown",
    answer_hidden: &'static str = "The host wants this kept secret",

    // Files of a host
    far_none: &'static str = "The host gives out no files",
    download: &'static str = "Download",
    far_getting: &'static str = "Downloading",
    far_sending: &'static str = "Uploading",
    far_got: &'static str = "In Downloads:",
    far_sent: &'static str = "On the host:",
    // In the order of `hand_system::far::Why`.
    far_troubles: [&'static str; 7] = [
        "It is not on the host any more.",
        "The host does not allow that.",
        "The host could not do that.",
        "The host does not know how to do that.",
        "The file has changed meanwhile. Begin again.",
        "Only files can be copied.",
        "Stopped. Choose it again to go on.",
    ],
    far_not_empty: &'static str = "The host deletes a folder only if it is empty.",
    far_busy: &'static str = "Something else is on its way. Wait, or stop it.",
    far_bad_name: &'static str = "A name here has no / and no \\",
    upload: &'static str = "Upload a file",
    upload_how: &'static str = "Choose Copy for a file here. Then go back and put it there.",
    delete_far_head: &'static str = "Delete on the host?",
    delete_far_ask: [&'static str; 2] = ["“", "” goes for good. It cannot be brought back."],
    replace_far_head: &'static str = "Replace the file?",
    replace_far_ask: [&'static str; 2] = ["The host has “", "” already. The old one goes for good."],

    // Tools
    files: &'static str = "Files",
    items: [&'static str; 2] = ["1 item", "items"],
    empty_list: &'static str = "There is nothing in this list",
    empty_folder: &'static str = "Empty folder",
    system_file: &'static str = "HandOS needs this file",
    file_deleted: &'static str = "File deleted",
    folder_deleted: &'static str = "Folder deleted",
    card_busy: &'static str = "The card is busy. Try again.",
    reading_folder: &'static str = "Reading…",
    card_missing: &'static str = "Files on a card show up here\nonce there is one.",
    card_bad: &'static str = "The card cannot be read",
    card_bad_why: &'static str = "Take it out and put it in again.\nIf that does not help, copy its\nfiles with a computer.",
    more_items: &'static str = "The first",
    move_it: &'static str = "Move",
    put_here: &'static str = "Put here",
    copying: &'static str = "Copying",
    to_copy: &'static str = "To copy:",
    to_move: &'static str = "To move:",
    stop_copy: &'static str = "Stop copying",
    into_itself: &'static str = "A folder does not go into itself",
    new_folder: &'static str = "New folder",
    bad_name: &'static str = "A file name has none of \\ / : * ? \" < > |, and no dot at either end",
    open_with: &'static str = "Open with…",
    as_text: &'static str = "Books, as text",
    as_note: &'static str = "Notes, as a note",
    copy: &'static str = "Copy",
    tape: &'static str = "Clear tape",
    degrees: &'static str = "Degrees",
    radians: &'static str = "Radians",
    clear_memory: &'static str = "Clear memory",
    places_menu: &'static str = "Digits…",
    calculator: &'static str = "Calculator",
    calc_error: [&'static str; 3] = ["Not understood", "Not a number", "Too large"],
    calc_pages: [&'static str; 3] = ["Standard", "Hex", "Units"],
    bases: [&'static str; 4] = ["HEX", "DEC", "OCT", "BIN"],
    widths: [&'static str; 4] = ["8 bits", "16 bits", "32 bits", "64 bits"],
    signed: &'static str = "Signed",
    unsigned: &'static str = "Unsigned",
    quantities: [&'static str; 12] = [
        "Length",
        "Mass",
        "Temperature",
        "Area",
        "Volume",
        "Speed",
        "Pressure",
        "Energy",
        "Power",
        "Time",
        "Angle",
        "Data",
    ],
    places: [&'static str; 4] = ["All digits", "2 places", "4 places", "Engineer"],
    tape_cleared: &'static str = "Tape cleared",
    clock: &'static str = "Clock",
    clock_tabs: [&'static str; 4] = ["World", "Alarm", "Timer", "Watch"],
    from_clock: [&'static str; 3] = ["set by hand", "from the network", "from GPS"],
    gps_for_time: &'static str = "Looks for the time",
    gps_looks: &'static str = "GPS is looking for the time",
    gps_vain: &'static str = "No GPS reception",
    add: &'static str = "Add",
    mon_to_fri: &'static str = "Mon to Fri",
    every_day: &'static str = "Every day",
    alarm_word: &'static str = "Alarm",
    timer_over: &'static str = "The time is over",
    of: &'static str = "of",
    rings: &'static str = "rings",
    pause: &'static str = "Pause",
    go_on: &'static str = "Go on",
    reset: &'static str = "Reset",
    start: &'static str = "Start",
    yes: &'static str = "Yes",
    lap: &'static str = "Lap",
    tenths: &'static str = "tenths",
    hour_forms: [&'static str; 2] = ["12 h", "24 h"],
    no_cities: &'static str = "Add shows the time in other cities.",
    add_city: &'static str = "Add a city",
    delete_city: &'static str = "Delete city",
    city_deleted: &'static str = "City deleted",
    city_there: &'static str = "It is in the list already",
    too_many_cities: &'static str = "Eight cities are the most",
    move_up: &'static str = "Move up",
    move_down: &'static str = "Move down",
    is_first: &'static str = "It is the first already",
    is_last: &'static str = "It is the last already",
    yesterday: &'static str = "yesterday",
    next_day: &'static str = "tomorrow",
    no_alarms: &'static str = "No alarms",
    no_alarms_why: &'static str = "They ring in standby too, but not\nwhile the device is switched off.",
    new_alarm: &'static str = "New alarm",
    delete_alarm: &'static str = "Delete alarm",
    alarm_deleted: &'static str = "Alarm deleted",
    alarm_name: &'static str = "Name",
    alarm_gone: &'static str = "This alarm is deleted",
    too_many_alarms: &'static str = "Eight alarms are the most",
    alarm_rows: [&'static str; 4] = ["Time", "Day", "Next", "Repeat"],
    some_days: &'static str = "Some days",
    weekend: &'static str = "Sat and Sun",
    rings_in: &'static str = "Rings in",
    again_at: &'static str = "Again at",
    day_is_over: &'static str = "That is over already",
    other_length: &'static str = "Other…",
    timer_word: &'static str = "Timer",
    minutes_word: &'static str = "Minutes",
    length_note: &'static str = "1:30 is one hour and a half.",
    bad_length: &'static str = "From 1 minute to 24 hours",
    choose_length: &'static str = "Choose a length",
    again: &'static str = "Again",
    many_laps: &'static str = "No room for more laps",
    vault: &'static str = "Vault",
    vault_tabs: [&'static str; 3] = ["Codes", "Logins", "Keys"],
    copied_minute: &'static str = "Copied for one minute",
    vault_closed: &'static str = "The vault is locked",
    vault_closed_why: &'static str = "The PIN opens it.",
    unlock_word: &'static str = "Unlock",
    no_secrets: [&'static str; 3] = ["No codes", "No logins", "No keys"],
    nothing_to_copy: &'static str = "Nothing to copy",
    no_secrets_why: &'static str = "“New” adds the first one.",
    new_secrets: [&'static str; 5] = ["New code", "New login", "New key", "New note", "New card"],
    new_secret_note: &'static str = "New secret note",
    // In the order of `Piece`.
    secret_fields: [&'static str; 7] = ["Title", "User", "Password", "Address", "Code", "Notes", "Key"],
    otp_hint: &'static str = "Its secret, or otpauth:…",
    bad_otp: &'static str = "That is not the secret of a code",
    bad_letter: [&'static str; 2] = ["“", "” cannot be in the secret of a code"],
    bad_letter_said: &'static str = "One of its letters cannot be in the secret of a code",
    short_otp: &'static str = "The secret of a code has at least 16 letters",
    not_a_code: &'static str = "not valid",
    needs_title: &'static str = "It needs a title",
    no_title: &'static str = "Without a title",
    for_server: &'static str = "Goes into ~/.ssh/authorized_keys",
    key_made_here: &'static str = "The key is made in the device and stays in the vault. Only its public half goes to a server.",
    show_word: &'static str = "Show",
    hide_word: &'static str = "Hide",
    delete_secret: &'static str = "Delete entry",
    // For the ear, without the name.
    delete_secret_said: &'static str = "Undo is possible for a moment only.",
    delete_secret_ask: [&'static str; 2] = ["Delete “", "”? Undo is possible for a moment only."],
    secret_deleted: &'static str = "Entry deleted",
    new_password: &'static str = "New password",
    words_word: &'static str = "Words",
    length_word: &'static str = "Length",
    classes: [&'static str; 3] = ["A–Z", "0–9", "!#%"],
    bits_word: &'static str = "bits",
    strengths: [&'static str; 4] = [
        "For things that do not matter",
        "Enough where tries are slow",
        "Good for a login",
        "Beyond anybody’s reach",
    ],
    sensors: &'static str = "Sensors",
    sensor_tabs: [&'static str; 4] = ["Motion", "Steps", "Light", "Radio"],
    sensor_lines: [[&'static str; 3]; 4] =
        [["X", "Y", "Z"], ["Today", "", ""], ["Light", "Near", ""], ["Signal", "Noise", ""]],
    sensor_notes: [&'static str; 4] = ["in g", "steps since midnight", "as the sensor counts", "dBm, the last packet heard"],
    tilted: [&'static str; 3] = ["tilted", "° to the left", "° to the right"],
    chart_from: [&'static str; 4] = ["30 s ago", "Midnight", "30 s ago", "30 min ago"],
    no_motion: [&'static str; 2] = ["The motion sensor has no program.", "It comes with an update."],
    hold: &'static str = "Hold",
    level: &'static str = "Level",
    test: &'static str = "Test…",

    // Media
    music: &'static str = "Music",
    library: &'static str = "Library",
    queue: &'static str = "Queue",
    shelves: [&'static str; 4] = ["Albums", "Artists", "Songs", "Playlists"],
    songs: [&'static str; 2] = ["1 song", "songs"],
    play: &'static str = "Play",
    shuffle: &'static str = "Shuffle",
    nothing_plays: &'static str = "Nothing plays",
    nothing_plays_why: &'static str = "Choose an album in the library.",
    in_order: &'static str = "In order",
    songs_again: [&'static str; 3] = ["No repeat", "Repeats all", "Repeats this song"],
    looking_for_music: &'static str = "Looking for music",
    songs_found: [&'static str; 2] = ["1 song found", "songs found"],
    sorting_music: &'static str = "Sorting the library",
    look_stopped: &'static str = "The library is not complete",
    look_stopped_why: &'static str = "Looking for music was stopped.",
    look_go_on: &'static str = "Go on",
    library_failed: &'static str = "The library was not made",
    library_failed_why: &'static str = "The card may be full or protected.\nFiles still plays single songs.",
    no_music: &'static str = "No music",
    no_music_why: &'static str = "Put it anywhere on the card:\nMP3, FLAC, WAV, Ogg or Opus.",
    no_music_card: &'static str = "The music is on the card.",
    no_playlists: &'static str = "No playlists",
    lyrics: &'static str = "Lyrics",
    play_speed: &'static str = "Speed",
    no_lyrics: &'static str = "No lyrics",
    no_lyrics_why: &'static str = "Put a file with the name of the\nsong and the ending .lrc beside it.",
    add_to_playlist: &'static str = "Add to a playlist",
    // The title of that page; there is less room.
    add_song: &'static str = "Add song",
    new_playlist: &'static str = "New playlist",
    no_playlists_why: &'static str = "Put M3U files into the folder\nPlaylists of the card.",
    music_again: &'static str = "Look for music again",
    stop_looking: &'static str = "Stop looking",
    no_player: &'static str = "Nothing plays music here yet",
    no_sound: &'static str = "This device has no sound",
    book_from_inside: &'static str = "Books open from the card only",
    into_inside: &'static str = "The store inside is for HandOS alone",
    not_from_inside: &'static str = "Music plays from the card only",
    // In the order of `MusicFault`.
    music_faults: [&'static str; 12] = [
        "This file is damaged",
        "This kind of file cannot be played",
        "Only mono and stereo can be played",
        "This sample rate cannot be played",
        "The file is no longer on the card",
        "The card cannot be read",
        "Nothing can be saved on the card",
        "There is nothing to play here",
        "Too many folders: not all were searched",
        "Stop the recording first",
        "Song added",
        "Plays at its own speed only",
    ],
    recorder: &'static str = "Recorder",
    left_on_card: &'static str = "Left on card:",
    record: &'static str = "Record",
    music_paused: &'static str = "The music is paused",
    recording: &'static str = "Recording",
    no_takes: &'static str = "No recordings",
    no_takes_card: &'static str = "Recordings go to the card.",
    take_deleted: &'static str = "Recording deleted",
    card_full: &'static str = "The card is full",
    errands: [&'static str; 4] = ["Not copied", "Not moved", "Not renamed", "No folder made"],
    card_troubles: [&'static str; 8] = [
        "The card is full.",
        "It is not there any more.",
        "Its path would be too long, or too many folders lie inside each other.",
        "A file on this card can have 4 GB at most.",
        "Something else has that name.",
        "The card is protected against writing.",
        "The card is damaged. A computer can check it.",
        "The card did not answer. It may sit loose.",
    ],
    no_trash_ask: [&'static str; 2] =
        ["“", "” does not fit into the trash. Delete it for good? It cannot be brought back."],
    card_unwritten: &'static str = "The card cannot be written",
    // By `Slot`.
    card_news: [&'static str; 5] = [
        "Card removed",
        "Card ready",
        "Card ready, read only",
        "The card cannot be read",
        "The card is stuck. Take it out and put it in again.",
    ],
    mark: &'static str = "Mark",
    marks: [&'static str; 2] = ["1 mark", "marks"],
    in_note: &'static str = "in the note",
    reader: &'static str = "Reader",
    read: &'static str = "Read",
    new_book: &'static str = "New",
    last_read: &'static str = "Last read",
    by_title: &'static str = "By title",
    no_books: &'static str = "No books",
    no_books_why: &'static str = "Put them into the folder Books\nof the card: EPUB, FB2, text\nand Markdown.",
    no_books_card: &'static str = "The books are on the card.",
    looking_for_books: &'static str = "Looking for books",
    books_found: [&'static str; 2] = ["1 book found", "books found"],
    books_again: &'static str = "Look for books again",
    books_whole_card: &'static str = "Look on the whole card",
    opening_book: &'static str = "Getting the book ready",
    opening_book_why: &'static str = "This happens once.",
    bad_book: &'static str = "This book cannot be read",
    bad_book_why: &'static str = "It may be damaged or protected.",
    contents: &'static str = "Contents",
    bookmarks: &'static str = "Bookmarks",
    add_bookmark: &'static str = "Bookmark this page",
    bookmarked: &'static str = "Bookmark set",
    many_bookmarks: &'static str = "Twelve bookmarks are the most",
    bookmark_gone: &'static str = "Bookmark deleted",
    no_contents: &'static str = "No chapters",
    no_bookmarks: &'static str = "No bookmarks",
    no_bookmarks_why: &'static str = "The menu of the page sets one.",
    page: &'static str = "Page",
    left_in_chapter: &'static str = "min left in chapter",
    first_page: &'static str = "This is the first page",
    last_page: &'static str = "This is the last page",
    pictures: &'static str = "Pictures",
    no_pictures: &'static str = "No pictures",
    no_pictures_why: &'static str = "Those in the folders Pictures and\nDCIM on the card show up here.",
    no_pictures_card: &'static str = "The pictures are on the card.",
    looking_for_pictures: &'static str = "Looking for pictures",
    pictures_found: [&'static str; 2] = ["1 picture found", "pictures found"],
    opening_picture: &'static str = "Opening the picture",
    bad_picture: &'static str = "This picture cannot be shown",
    a_picture: &'static str = "Picture",
    send_picture: &'static str = "Send picture",
    picture_goes: &'static str = "It goes small and in black and white, as you see it.",
    picture_deleted: &'static str = "Picture deleted",
    // A menu has room for some 20 letters beside the key.
    nearer: &'static str = "Nearer",
    farther: &'static str = "Farther",
    turn_picture: &'static str = "Turn",
    to_lock_screen: &'static str = "On lock screen…",
    lock_picture_head: &'static str = "On the lock screen?",
    lock_picture_ask: &'static str = "Everybody who sees the device sees this picture, without a PIN. The clock, news and the next event stand below it.",
    lock_picture_yes: &'static str = "Use it",
    lock_picture_set: &'static str = "It is on the lock screen now",
    lock_picture_failed: &'static str = "The picture could not be kept",
    lock_picture_gone: &'static str = "Gone from the lock screen",

    // With weekday, day and month: "Thursday 24 December", "Thu 24 Dec", "24 Dec"
    date_forms: [&'static str; 3] = ["{w} {d} {m}", "{w} {d} {m}", "{d} {m}"],
    // The day on the 1st of a month: French says "1er"
    first_of_month: &'static str = "1",
    // "one" in a language that says "0 day" and not "0 days"
    none_is: &'static str = "many",
    // "large" in a language that writes all nouns with a capital letter
    nouns_are: &'static str = "small",
    weekdays: [&'static str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    weekdays_short: [&'static str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    weekday_letters: [&'static str; 7] = ["M", "T", "W", "T", "F", "S", "S"],
    months: [&'static str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ],
    months_short: [&'static str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],

    // Rune: projects
    rune: &'static str = "Rune",
    no_programs: &'static str = "No programs yet",
    no_programs_why: &'static str = "New starts one from a template.",
    lines: [&'static str; 2] = ["1 line", "lines"],
    error_in_line: &'static str = "Error in line",
    changed_since: &'static str = "Changed since its last run",
    not_run_yet: &'static str = "From a template, not run yet",
    // Of a program from someone else, behind `made_elsewhere`.
    theirs: [&'static str; 3] = ["not run yet", "changed", "error in line"],
    script_prints: &'static str = "Script · prints only",
    in_the_launcher: &'static str = "In the launcher",
    runs: &'static str = "Runs",
    run: &'static str = "Run",
    reference: &'static str = "Reference",
    rename: &'static str = "Rename…",
    rename_head: &'static str = "Rename",
    versions: &'static str = "Versions",
    add_to_launcher: &'static str = "Add to launcher…",
    console: &'static str = "Console",
    program_deleted: &'static str = "Program deleted",
    new_project: &'static str = "New project",
    name: &'static str = "Name",
    // In the order of `screens::rune::TEMPLATES`.
    templates: [(&'static str, &'static str); 6] = [
        ("List", "Rows to add, tick and delete"),
        ("Form", "Fields, and a result below them"),
        ("Canvas", "Your own drawing, tap and keys"),
        ("Timer", "Counts, and rings in standby"),
        ("Map", "Places on a map, from GPS"),
        ("Empty", "One page with one line of text"),
    ],
    create: &'static str = "Create",
    samples: &'static str = "Samples",
    // In the order of `hand_samples::SAMPLES`.
    sample_about: [&'static str; 6] = [
        "Divides a bill",
        "Ticks for every day, and for how long",
        "From a server that you choose",
        "CSV files of the card, row by row",
        "How far, how long and how fast",
        "A game: find the fields without one",
    ],
    sample_add: &'static str = "Add",
    sample_yours: &'static str = "Yours",
    samples_note: &'static str =
        "Each becomes an app of your own, in Home. Here in Rune you can read and change it.",
    sample_added: [&'static str; 2] = ["“", "” is in Home now"],
    sample_not_now: &'static str = "No room for one more, or a book is being opened",
    read_it: &'static str = "Read it",
    no_versions: &'static str = "No versions yet",
    no_versions_why: &'static str = "Each run without an error saves one.",
    bring_back: &'static str = "Bring back",
    version_is_back: &'static str = "This version is back",
    cannot_run: &'static str = "Rune cannot start now",

    // Rune: editor
    no_desk: &'static str = "The editor is not ready",
    working: &'static str = "Working…",
    line: &'static str = "Line",
    line_small: &'static str = "line",
    takes_it: &'static str = "takes it",
    read_more: &'static str = "sym L: read more",
    turns_back: &'static str = "sym W turns it back",
    find_what: &'static str = "Find",
    replace_with: &'static str = "Replace with",
    output: &'static str = "Output",
    next_error: &'static str = "Next error",
    find_replace: &'static str = "Find, replace…",
    go_to_function: &'static str = "Go to function…",
    go_to: &'static str = "Go to",
    replaced: &'static str = "replaced",
    go_to_number: &'static str = "A number leads to that line",
    look_up_word: &'static str = "Look up word",
    tidy: &'static str = "Tidy",
    sideways: &'static str = "Sideways",
    make_it_mine: &'static str = "Make it mine",
    is_mine_now: &'static str = "This program is yours now",
    mine_head: &'static str = "Make it yours?",
    mine_why: &'static str = "HandOS then treats it as one that you wrote: its title warns no more, and it stays open \
        behind other pages. Take it only if you have read all of it.",
    mine_yes: &'static str = "It is mine",
    no_errors: &'static str = "No errors",
    no_errors_why: &'static str = "Run looks for them.",
    no_page_for_it: &'static str = "No page about this word",
    no_functions: &'static str = "No functions yet",
    errors: &'static str = "Errors",
    nothing_ran: &'static str =
        "Nothing ran. Rune reads the whole file first, so these are all it could find.",
    go_to_line: &'static str = "Go to line",
    nothing_printed: &'static str = "Nothing printed",
    clear: &'static str = "Clear",

    // Rune: reference
    reference_parts: [&'static str; 3] = ["HandOS", "Language", "Standard"],
    // Why no app of one's own can start
    no_rune: [&'static str; 7] = [
        "Rune is not installed",
        "Rune is damaged. Install it again",
        "Install Rune again: its signature is not right",
        "Rune was left out of this start",
        "Rune is being updated. Try again soon",
        "Rune and HandOS are not of the same version",
        "Rune does not fit into the memory",
    ],
    no_reference: &'static str =
        "The reference comes with Rune, and there is none for this version. An update brings it.",
    search_pages: &'static str = "Search all pages",
    examples: &'static str = "Examples",
    // What Examples looks for.
    example_word: &'static str = "example",
    about_module: &'static str = "About",
    attempt: &'static str = "Try",
    prints: &'static str = "Prints",
    see: &'static str = "See",
    no_example: &'static str = "No example on this page",

    // Rune: apps in the system
    add_app: &'static str = "Add app",
    icon: &'static str = "Icon",
    category_word: &'static str = "Category",
    choose: &'static str = "Choose…",
    draw: &'static str = "Draw…",
    asks_for: &'static str = "Asks for",
    asks_nothing: &'static str = "Nothing",
    asks_nothing_why: &'static str = "It keeps its own data and sees nothing else of yours.",
    is_in_launcher: &'static str = "It is in the launcher",
    choose_icon: &'static str = "Choose an icon",
    more: &'static str = "More",
    moves: &'static str = "move",
    space_key: &'static str = "space",
    turns_pixel: &'static str = "turns the pixel",
    start_from: &'static str = "Start from…",
    made_here: &'static str = "Made here",
    made_elsewhere: &'static str = "From someone else",
    // On the page of an app that came from elsewhere, below from whom and when.
    not_changed: &'static str = "Not changed here",
    changed_here: &'static str = "Changed here",
    yours_now: &'static str = "Yours now",
    is_elsewhere: &'static str = "from someone else",
    // In the title bar there is a picture; a screen reader says this.
    app_of_others: &'static str = "App from someone else:",
    // Beside the name of an app, where a person's could stand.
    an_app: &'static str = "an app",
    it_may: &'static str = "It may",
    it_uses: &'static str = "It uses",
    permissions: &'static str = "Permissions",
    memory: &'static str = "Memory",
    saved_data: &'static str = "Saved",
    nothing_word: &'static str = "nothing",
    the_last_from: &'static str = "the last from",
    remove: &'static str = "Remove…",
    send_to: &'static str = "Send…",
    // By `Permission`: what the app may do, and how far that goes.
    may: [(&'static str, &'static str); 16] = [
        ("Read your calendar", "Not private events"),
        ("Change your calendar", "Add, change and delete events"),
        ("Read your contacts", "Not private ones"),
        ("Change your contacts", "Add, change and delete them"),
        ("Read your tasks", "Not private ones"),
        ("Change your tasks", "Add, change and delete them"),
        ("Read your notes", "Not private ones"),
        ("Change your notes", "Add, change and delete them"),
        ("See private records", "While they are open"),
        ("Know where you are", "GPS, while it is open"),
        ("Use the network", "Only"),
        ("Listen", "Microphone, while it is open"),
        ("Read the clipboard", "What you copied last"),
        ("Run by itself", "At a time that it sets"),
        ("Ask for files", "It gets only what you choose"),
        ("Write messages", "Only you can send them"),
    ],
    // What it could pass on, if it may use the network as well.
    may_tell: [&'static str; 16] = [
        "your calendar", "", "your contacts", "", "your tasks", "", "your notes", "", "private records",
        "where you are", "", "what it hears", "what you copied",
        "", "the files you choose", "",
    ],
    // What it asks on a sheet, behind the app's name: for a file, for a folder,
    // to save, while it records, with a message.
    app_asks: [&'static str; 5] = ["wants a file", "wants a folder", "saves a file", "records", "writes a message"],
    use_word: &'static str = "Use",
    use_folder: &'static str = "Use this folder",
    save_here: &'static str = "Save here",
    no_text_file: &'static str = "This is not a text",
    large_text: &'static str = "It is larger than 32 KB",
    records_why: &'static str = "It ends when you leave the app. Afterwards it is in Recorder too.",
    to_whom: &'static str = "To",
    own_draft: &'static str = "You have begun a message there. Send or delete it first.",
    used: &'static str = "used",
    not_asked_yet: &'static str = "not asked yet",
    each_host_asks: &'static str = "You are asked for each host",
    new_app: &'static str = "New app",
    from_word: &'static str = "From",
    it_can_ask: &'static str = "It can ask to",
    same_name: &'static str = "You have an app of this name",
    more_things: &'static str = "more",
    together: &'static str = "Together: it could tell",
    // The same if it may write messages.
    goes_by_you: &'static str = "It cannot use the network. A message that it writes goes only if you send it.",
    stays_here: &'static str = "It cannot use the network: what it learns stays here.",
    talks_only_to: &'static str = "It can talk to nobody but",
    talks_to: &'static str = "It can talk to",
    any_host: &'static str = "hosts on the network",
    name_is_ours: &'static str = "The app was not taken: its name looks like one of HandOS",
    name_is_strange: &'static str = "The app was not taken: its name has signs that can deceive",
    nobody_checked: [&'static str; 2] = [
        "Nobody has checked this app. It is",
        "long. While it is open, your vault and what is private stay locked. You are asked again when it first \
         wants something.",
    ],
    keep: &'static str = "Keep",
    // An app from a file. After "From", as the way it came.
    the_card: &'static str = "the card",
    not_taken: &'static str = "Not taken",
    // Of a file that was opened as an app: not one, for a later HandOS, too
    // large, damaged, a wrong head, hidden characters.
    bad_app: [&'static str; 6] = [
        "This is not an app of HandOS. In Files, “Open with…” shows it as text.",
        "It needs a newer HandOS.",
        "It is larger than an app can be.",
        "The file is damaged. A part of it is missing, or was changed.",
        "What stands at its beginning is missing or makes no sense.",
        "Its text has characters that cannot be seen. They could hide what it does.",
    ],
    app_from_inside: &'static str = "Apps open from the card only",
    keep_it_first: &'static str = "Keep it first",
    app_saved: &'static str = "Saved in the folder Apps, without its data",
    run_it_first: &'static str = "Run it first: its file says what it asks for",
    kept_in_rune: &'static str = "It is with your programs",
    edit_this_app: &'static str = "Edit this app",
    about_access: &'static str = "About, access…",
    no_answer: &'static str = "does not answer",
    it: &'static str = "It",
    is_busy: [&'static str; 2] = ["The function in line", "has been busy for"],
    seconds: &'static str = "seconds.",
    saved_is_kept: &'static str = "What it had saved is kept.",
    maybe_its_data: &'static str = "If its data is the cause: menu, Clear data",
    clear_data: &'static str = "Clear data…",
    clear_data_head: &'static str = "Clear the data of this app?",
    clear_data_why: [&'static str; 2] = [
        "All that it has saved is lost for good:",
        "The app starts as if it were new. Its text and permissions stay.",
    ],
    clear_word: &'static str = "Clear",
    data_cleared: &'static str = "Its data is gone",
    update_head: &'static str = "Replace the older one?",
    // After the name of the older one.
    goes_for_it: &'static str = "goes, and this one gets its data.",
    update_known: &'static str = "It is from the same author. You are asked for new permissions only.",
    update_unknown: &'static str = "Nothing proves that it is from the same author. It is allowed nothing until you are \
        asked again.",
    updated: &'static str = "The app is up to date",
    no_room_for_it: &'static str = "There is no room for it",
    wait: &'static str = "Wait",
    // Errors, memory, instructions, depth, stopped, a mistake of Rune's, and
    // no Rune at all.
    why_stopped: [&'static str; 7] = [
        "asked for something that is not there.", "filled the memory that an app may use.",
        "went on for too long.", "called functions too deeply.", "was stopped.", "brought Rune down.",
        "could not be started.",
    ],
    // Above what HandOS says, where Rune cannot say anything.
    the_reason: &'static str = "The reason",
    rune_says: &'static str = "Rune says",

    // Games. Those in the order of `hand_games::shelf::Game::ALL`.
    games: [&'static str; 5] = ["4096", "Solitaire", "Blocks", "Bricks", "Salvo"],
    game_saved: &'static str = "Saved:",
    game_none: &'static str = "No saved game",
    game_best: &'static str = "Best:",
    game_no_best: &'static str = "Not played to the end yet",
    game_points: [&'static str; 2] = ["1 point", "points"],
    game_cards: &'static str = "of 52 cards",
    game_round: &'static str = "round",
    game_scores: &'static str = "Scores",
    game_settings: &'static str = "Settings",
    game_help: &'static str = "Help",
    game_new: &'static str = "New game",
    game_new_why: &'static str = "The game that is open ends here. It counts as played.",
    game_score: &'static str = "Score",
    game_best_word: &'static str = "Best",
    game_pause: &'static str = "Pause",
    game_go_on: &'static str = "Go on",
    game_paused: &'static str = "Paused",
    game_paused_why: &'static str = "Tap or press P to go on",
    game_ready: &'static str = "Ready",
    game_ready_why: &'static str = "Tap or press Enter to begin",
    game_over: &'static str = "Game over",
    game_new_best: &'static str = "Your best result",
    game_from_next: &'static str = "A change counts from the next game",
    game_played: &'static str = "Played",
    game_won: &'static str = "Won",
    game_won_small: &'static str = "won",
    game_played_small: &'static str = "played",
    game_share: &'static str = "Share",
    game_results: &'static str = "Best results",
    game_no_results: &'static str = "No results yet",
    game_no_results_why: &'static str = "They come with the first game\nthat is played to its end.",
    game_clear: &'static str = "Clear…",
    game_clear_yes: &'static str = "Clear",
    game_clear_ask: &'static str = "Clear the scores",
    game_clear_why: &'static str = "All results of this game are lost. A saved game stays.",
    game_keys: &'static str = "Keys",
    game_touch: &'static str = "Touch",
    game_undo_none: &'static str = "Nothing to take back",
    // 4096.
    tiles_done: &'static str = "Goal reached",
    tiles_done_why: &'static str = "Go on for more points",
    // Solitaire.
    solitaire_collect: &'static str = "Collect",
    solitaire_no_place: &'static str = "It fits nowhere now",
    solitaire_none_up: &'static str = "No card can go up now",
    solitaire_won: &'static str = "Solved",
    solitaire_stuck: &'static str = "No moves left",
    solitaire_stuck_why: &'static str = "Take some back, or start anew",
    // Blocks.
    blocks_lines: &'static str = "Lines",
    blocks_level: &'static str = "Level",
    blocks_time: &'static str = "Time",
    blocks_next: &'static str = "Next",
    blocks_hold: &'static str = "Hold",
    blocks_drop: &'static str = "Drop",
    blocks_done: [&'static str; 2] = ["40 lines done", "Time is up"],
    // Bricks.
    bricks_serve: &'static str = "Tap to launch",
    bricks_serve_why: [&'static str; 2] = ["Slide to move the paddle", "Keys: S, F and Enter"],
    bricks_cleared: &'static str = "cleared",
    // The first letters of the extras, in the order of `bricks::Power`.
    bricks_signs: [&'static str; 5] = ["W", "S", "3", "C", "+"],
    // Salvo.
    salvo_you: &'static str = "You",
    salvo_player: &'static str = "Player",
    salvo_computer: &'static str = "Computer",
    salvo_fire: &'static str = "Fire",
    salvo_ready: &'static str = "Ready",
    salvo_fast: &'static str = "Fast",
    salvo_pass: &'static str = "Pass to",
    salvo_pass_why: &'static str = "Tap when you are ready",
    salvo_wins: [&'static str; 4] = ["You win", "You win the round", "wins", "wins the round"],
    salvo_nobody: &'static str = "Nobody wins",
    salvo_points: &'static str = "Points:",
    salvo_round: &'static str = "Round",
    salvo_to: &'static str = "to",
    salvo_choose: &'static str = "Choose a weapon",
    salvo_none_left: &'static str = "None left",
    salvo_shop: &'static str = "Shop:",
    salvo_credits: &'static str = "credits",
    salvo_have: &'static str = "You have",
    salvo_dear: &'static str = "Not enough credits",
    // In the order of `salvo::Weapon`.
    salvo_weapons: [(&'static str, &'static str); 7] = [
        ("Shell", "Never runs out"),
        ("Heavy shell", "A bigger blast"),
        ("Cluster", "Splits into three at the top"),
        ("Roller", "Rolls downhill, then goes off"),
        ("Digger", "Cuts a trench first"),
        ("Dirt bomb", "Buries, does not hurt"),
        ("Smoke", "Shows the wind"),
    ],
    // The rows of `hand_games::shelf::Rules` for each game.
    game_rules: [[Item; 5]; 5] = [
        [
            item("Board", "", &["4 × 4", "5 × 5", "6 × 6"]),
            item("Goal", "The tile to reach", &["2048", "4096", "8192", "No goal"]),
            item("Taking back", "The last moves, one by one", &["No undo", "1 undo", "2 undos", "3 undos"]),
            item("", "", &[]),
            item("", "", &[]),
        ],
        [
            item("Cards at a time", "", &["One", "Three"]),
            item("Through the stock", "", &["No limit", "3 times", "Once"]),
            item("Counted", "", &["Points", "Time"]),
            item("Deals", "Checked: a way to win was found", &["Checked", "Any"]),
            item("Safe cards", "Go to their piles by themselves", &["On", "Off"]),
        ],
        [
            item("Goal", "", &["Endless", "40 lines", "2 minutes"]),
            item("First level", "How fast they fall", &["1", "3", "5", "8", "11"]),
            item("One aside", "Keep a piece for later", &["Hold", "No hold"]),
            item("", "", &[]),
            item("", "", &[]),
        ],
        [
            item("Ball", "", &["Slow", "Normal", "Fast"]),
            item("Paddle", "", &["Wide", "Medium", "Narrow"]),
            item("Lives", "", &["3 lives", "5 lives", "7 lives"]),
            item("What falls", "Some bricks drop a help", &["Extras", "No extras"]),
            item("Keys", "How fast they move the paddle", &["Slow", "Normal", "Fast"]),
        ],
        [
            item("Against", "", &["Novice", "Easy", "Hard", "Expert", "A person"]),
            item("Length", "", &["1 round", "3 rounds", "5 rounds"]),
            item("Wind", "", &["No wind", "Light wind", "Strong wind"]),
            item("Land", "", &["Hills", "Mountains", "Canyon", "Islands", "Plateaus", "Mixed"]),
            item("Weapons", "", &["All weapons", "Shells only"]),
        ],
    ],
    game_guides: [Guide; 5] = [
        Guide {
            rules: "Slide all tiles at once. Two of the same number become one of twice as much. The game ends when \
                    nothing can move.",
            keys: ["S F: Left, right", "E D: Up, down", "U: Take back a move", "", "", ""],
            touch: "Slide a finger the way the tiles should go.",
        },
        Guide {
            rules: "Build the four piles from ace to king. Columns go down in turns of black and red; red is \
                    outlined.",
            keys: ["S F E D: Choose a card", "Enter: Pick up, put down", "Space: Turn the stock", "C: Collect all that can go up", "U: Take back a move", ""],
            touch: "Tap a card to send it where it fits, or drag it from pile to pile.",
        },
        Guide {
            rules: "Fill whole rows with the falling pieces; they go. The game ends when the pile reaches the top.",
            keys: ["S F: Left, right", "E: Turn", "D: Faster while held", "Space: Drop at once", "W: Hold for later", "P: Pause"],
            touch: "Slide to move, tap to turn, flick down to drop and up to hold.",
        },
        Guide {
            rules: "Keep the ball in play and break all bricks. Dark ones take more hits, hatched ones never break. \
                    Catch what falls: Wide, Slow, 3 balls, Catch, + a life.",
            keys: ["S F: Move the paddle", "Enter: Launch the ball", "P: Pause", "", "", ""],
            touch: "The paddle follows the finger, wherever it is. Tap to launch.",
        },
        Guide {
            rules: "Hit the other tank. The wind carries the shell; the arrow shows where to and how much. Between \
                    rounds a shop sells weapons.",
            keys: ["E D: Turn the barrel", "S F: Less, more power", "Enter: Fire", "W: Choose a weapon", "", ""],
            touch: "The barrel points at the finger. Further away is stronger.",
        },
    ],
}

fn pick(list: &[&'static str], i: u8) -> &'static str {
    list.get(usize::from(i)).copied().unwrap_or("")
}

/// What `Strings::alarms` can be chosen for, in minutes before an event.
pub const ALARMS: [u16; 7] = [0, 5, 15, 30, 60, 1440, 10080];

/// The letters of a text for looking something up: without case and accents,
/// so that "uber" and "ÜBER" find "Über". Signs become spaces.
pub fn plain(text: &str) -> impl Iterator<Item = char> {
    text.chars().flat_map(|c| {
        // No letter becomes more than two.
        let (mut all, mut n) = ([None; 3], 0);
        hand_map::names::fold(c, |c| {
            if let Some(to) = all.get_mut(n) {
                *to = Some(c);
                n += 1;
            }
        });
        all.into_iter().flatten()
    })
}

/// Whether a name begins with what somebody has typed, see [`plain`].
#[must_use]
pub fn starts_with(name: &str, typed: &str) -> bool {
    let mut n = plain(name);
    plain(typed).all(|c| n.next() == Some(c))
}

impl Strings {
    /// The settings of a game, by its number.
    #[must_use]
    pub fn rules(&'static self, game: usize) -> &'static [Item] {
        let all = self.game_rules.get(game).map_or(&[][..], |g| g);
        all.get(..all.iter().position(|i| i.name.is_empty()).unwrap_or(all.len())).unwrap_or(all)
    }

    /// A form of `date_forms` with its parts.
    fn date<const N: usize>(&self, form: usize, t: &DateTime, weekdays: &[&str; 7], months: &[&str; 12]) -> Str<N> {
        let mut s = Str::new();
        let mut parts = pick(&self.date_forms, form as u8).split('{');
        s.push_str(parts.next().unwrap_or(""));
        for p in parts {
            let (what, after) = p.split_once('}').unwrap_or((p, ""));
            _ = match what {
                "w" => write!(s, "{}", weekdays.get(usize::from(t.weekday)).unwrap_or(&"")),
                "m" => write!(s, "{}", months.get(usize::from(t.month).wrapping_sub(1)).unwrap_or(&"")),
                _ if t.day == 1 => write!(s, "{}", self.first_of_month),
                _ => write!(s, "{}", t.day),
            };
            s.push_str(after);
        }
        s
    }

    #[must_use]
    pub fn radio(&self, r: Radio) -> &'static str {
        match r {
            Radio::Wifi => self.wifi,
            Radio::Bluetooth => self.bluetooth,
            Radio::Mesh => self.lora_mesh,
            Radio::Cellular => self.cellular,
            Radio::Gps => self.gps,
        }
    }

    /// "Thursday 24 December"
    #[must_use]
    pub fn long_date(&self, t: &DateTime) -> Str<40> {
        self.date(0, t, &self.weekdays, &self.months)
    }

    /// "Thu 24 Dec"
    #[must_use]
    pub fn short_date(&self, t: &DateTime) -> Str<24> {
        self.date(1, t, &self.weekdays_short, &self.months_short)
    }

    /// "Thu"
    #[must_use]
    pub fn weekday(&self, day: u8) -> &'static str {
        pick(&self.weekdays_short, day)
    }

    /// "Thu 24 Dec"
    #[must_use]
    pub fn day(&self, d: Day) -> Str<24> {
        self.short_date(&DateTime::at(Moment { day: d, minute: 0 }))
    }

    /// "12 Dec"
    #[must_use]
    pub fn day_month(&self, d: Day) -> Str<16> {
        self.date(2, &DateTime::at(Moment { day: d, minute: 0 }), &self.weekdays_short, &self.months_short)
    }

    /// "December 2026"
    #[must_use]
    pub fn month(&self, t: &DateTime) -> Str<24> {
        hand_ui::text!("{} {}", pick(&self.months, t.month.wrapping_sub(1)), t.year)
    }

    /// When something was: the time today, the weekday within a week, else
    /// the date. Nothing if nobody knew the time then.
    #[must_use]
    pub fn when(&self, now: Day, m: Moment, long: bool) -> Str<16> {
        match now.saturating_sub(m.day) {
            _ if !m.is_known() => Str::new(),
            0 => time(m.minute, long).as_str().into(),
            1..=6 => self.weekday(weekday(m.day)).into(),
            _ => self.day_month(m.day),
        }
    }

    /// "1 min", "14 min", "2 h", "3 days": how long ago, in one unit.
    #[must_use]
    pub fn age(&self, minutes: u32) -> Str<16> {
        match minutes {
            0..60 => hand_ui::text!("{minutes} {}", self.minutes),
            60..1440 => hand_ui::text!("{} {}", minutes / 60, self.hours),
            d => self.days(d / 1440).as_str().into(),
        }
    }

    /// "14 min ago", "3 days ago"
    #[must_use]
    pub fn ago(&self, minutes: u32) -> Str<32> {
        let days = minutes / 1440;
        let age: Str<24> = match days {
            0 => self.age(minutes).as_str().into(),
            _ => hand_ui::text!("{days} {}", self.days_ago[usize::from(days != 1)]),
        };
        let (before, after) = self.ago.split_once("{}").unwrap_or_default();
        hand_ui::text!("{before}{age}{after}")
    }

    /// "Never" or how often something comes back that begins on `first`:
    /// "Every 2 weeks on Mon, Thu, until 28 Feb 2027".
    #[must_use]
    pub fn repeat(&self, r: Repeat, first: Day) -> Str<96> {
        let Repeat::Own(c) = r else { return self.repeats.get(r.line()).copied().unwrap_or("").into() };
        let unit = c.unit as usize;
        let mut s: Str<96> = match c.every {
            // "Every day", "Every week", "Every month", "Every year"
            0 | 1 => self.repeats[[1, 3, 5, 6][unit]].into(),
            n => hand_ui::text!("{} {n} {}", self.repeat_every[unit], self.repeat_units[unit][1]),
        };
        if c.days != 0 {
            let mut sep = self.repeat_on;
            for d in (0..7).filter(|d| c.days >> d & 1 != 0) {
                _ = write!(s, "{}{sep} {}", if sep == "," { "" } else { " " }, self.weekday(d));
                sep = ",";
            }
        }
        if c.spot != Spot::Date {
            _ = write!(s, " {} {}", self.repeat_on_the, self.spot(c.unit, c.spot, first));
        }
        _ = match c.until {
            Until::Never => Ok(()),
            Until::Day(d) => write!(s, ", {} {}", self.repeat_until, self.day_year(d)),
            Until::Times(n) => write!(s, ", {}", self.count(n.into(), self.repeat_times)),
        };
        s
    }

    /// "4th Thu", "last Thu of Dec"; for a date "Day 24", "24 Dec".
    #[must_use]
    pub fn spot(&self, unit: Unit, spot: Spot, first: Day) -> Str<32> {
        let t = DateTime::at(Moment { day: first, minute: 0 });
        let n = match spot {
            Spot::Date if unit == Unit::Year => return self.day_month(first).as_str().into(),
            Spot::Date => return hand_ui::text!("{} {}", self.repeat_day, t.day),
            Spot::Nth => place_in_month(first).0 - 1,
            Spot::Last => 4,
        };
        let mut s: Str<32> = hand_ui::text!("{} {}", pick(&self.repeat_places, n), self.weekday(t.weekday));
        if unit == Unit::Year {
            _ = write!(s, " {} {}", self.repeat_of, pick(&self.months_short, t.month.wrapping_sub(1)));
        }
        s
    }

    /// "28 Feb 2027"
    #[must_use]
    pub fn day_year(&self, d: Day) -> Str<24> {
        hand_ui::text!("{} {}", self.day_month(d), DateTime::at(Moment { day: d, minute: 0 }).year)
    }

    /// "15 min before", "15 min, 1 day before"
    #[must_use]
    pub fn alarm_text(&self, all: &[u16]) -> Str<64> {
        if all.is_empty() {
            return self.no_alarm.into();
        }
        if let [m] = all
            && let Some((_, s)) = ALARMS.iter().zip(self.alarms).find(|x| x.0 == m)
        {
            return s.into();
        }
        let mut s = Str::new();
        for (i, m) in all.iter().enumerate() {
            let sep = if i > 0 { ", " } else { "" };
            _ = match m {
                0 => write!(s, "{sep}{}", self.at_start),
                m => write!(s, "{sep}{}", self.duration(u32::from(*m))),
            };
        }
        _ = write!(s, " {}", self.before);
        s
    }

    /// "1 try left", "5 people": the first form for one, else with a number.
    /// Some languages say "0 day".
    #[must_use]
    pub fn count(&self, n: usize, forms: [&'static str; 2]) -> Str<24> {
        match n {
            1 => forms[0].into(),
            0 if self.none_is == "one" => match forms[0].split_once('1') {
                Some((before, after)) => hand_ui::text!("{before}0{after}"),
                None => hand_ui::text!("0 {}", forms[1]),
            },
            _ => hand_ui::text!("{n} {}", forms[1]),
        }
    }

    /// "1 day", "12 days"
    #[must_use]
    pub fn days(&self, n: u32) -> Str<16> {
        let one = n == 1 || (n == 0 && self.none_is == "one");
        hand_ui::text!("{n} {}", if one { self.day_word } else { self.days_word })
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
            _ if h == 0 => write!(s, "{}", self.days(d)),
            _ => write!(s, "{} {h} {}", self.days(d), self.hours),
        };
        s
    }
}

/// "4:12", "1:02:09"
#[must_use]
pub fn span(seconds: u32) -> Str<16> {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { hand_ui::text!("{h}:{m:02}:{s:02}") } else { hand_ui::text!("{m}:{s:02}") }
}

/// "4 kB", "8.4 MB", "61 MB": two figures are enough to judge a size.
#[must_use]
pub fn size(bytes: u64) -> Str<12> {
    let (mut n, mut unit) = (bytes, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        if n < 1000 {
            break;
        }
        // Tenths while they matter.
        let tenths = n.saturating_add(50) / 100;
        if tenths < 100 && next != "kB" {
            return hand_ui::text!("{}.{} {next}", tenths / 10, tenths % 10);
        }
        (n, unit) = (n.saturating_add(500) / 1000, next);
    }
    hand_ui::text!("{n} {unit}")
}

/// "13:05" when `long`, else "1:05p".
#[must_use]
pub fn time(minutes: u16, long: bool) -> Str<8> {
    if long {
        return clock(minutes);
    }
    let half = if minutes / 60 % 24 < 12 { "a" } else { "p" };
    hand_ui::text!("{}{half}", figures(minutes, long))
}

/// The same for large figures, which have no letters: "13:05" or "1:05".
#[must_use]
pub fn figures(minutes: u16, long: bool) -> Str<8> {
    if long { clock(minutes) } else { hand_ui::text!("{}:{:02}", (minutes / 60 + 11) % 12 + 1, minutes % 60) }
}

/// "07:00"
#[must_use]
pub fn clock(minutes: u16) -> Str<8> {
    hand_ui::text!("{:02}:{:02}", minutes / 60, minutes % 60)
}
