//! Every word the screens show. A language is one [`Strings`] value, so a
//! missing translation does not compile.

use crate::services::{DateTime, Day, Moment, weekday};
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

/// The words of a settings row. `options` are the values of a choice; a row
/// without any is a switch, a slider or a page of its own.
pub struct Item {
    pub name: &'static str,
    pub note: &'static str,
    pub options: &'static [&'static str],
}

const fn item(name: &'static str, note: &'static str, options: &'static [&'static str]) -> Item {
    Item { name, note, options }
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

    // Texts; the order is that of `shell::TEXT_LETTERS`.
    text_menu: [&'static str; 5] = ["Copy", "Cut", "Paste", "Select all", "Undo"],
    copied: &'static str = "Copied",
    nothing_selected: &'static str = "Nothing selected",
    nothing_to_undo: &'static str = "Nothing to undo",
    text_full: &'static str = "No room for more text",
    store_full: &'static str = "Not saved: the store is full",
    store_bad: &'static str = "Not saved: the store fails",
    too_long: &'static str = "Too long at once",

    // Launcher; the order is that of `launcher::APPS`.
    apps: [&'static str; 19] = [
        "Calendar", "Contacts", "Tasks", "Notes", "Messages", "Phone", "Pictures", "Maps", "Terminal", "Files",
        "Music", "Recorder", "Reader", "Calculator", "Clock", "Vault", "Settings", "Sensors", "Games",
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
    no_card_why: &'static str = "Saved areas live on the card.\nThe world overview still works.",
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
    now_private: &'static str = "Private from now on",
    no_longer_private: &'static str = "No longer private",
    private: &'static str = "Private",
    delete_note_head: &'static str = "Delete note",
    delete_note_ask: [&'static str; 2] = ["Delete “", "”? It stays in Trash for 30 days."],
    note_deleted: &'static str = "Note deleted",

    // App switcher, PIN, power menu
    enter_pin: &'static str = "Enter PIN",
    new_pin: &'static str = "New PIN",
    tries_left: [&'static str; 2] = ["1 try left", "tries left"],
    wrong_pin: &'static str = "Wrong PIN",
    try_again_in: &'static str = "Try again in",
    enter_when_done: &'static str = "Enter when done",
    pin_too_short: &'static str = "At least 4 digits",
    pin_again: &'static str = "The same again",
    pin_differs: &'static str = "The two were not the same",
    pin_stored: &'static str = "PIN stored",
    power_choices: [(&'static str, &'static str); 3] = [
        ("Lock and sleep", "Alarms and mesh go on"),
        ("Restart", "About 5 seconds"),
        ("Switch off", "No alarms, no messages"),
    ],

    // Setup
    back: &'static str = "Back",
    next: &'static str = "Next",
    skip: &'static str = "Skip",
    step: [&'static str; 2] = ["Step", "of 5"],
    setup: [(&'static str, &'static str); 5] = [
        ("Clock and units", "How times, distances and temperatures are written. Settings has each of them on its own."),
        ("Time zone", "GPS and the network set the clock. The zone turns it into your time; summer time comes by itself."),
        ("Radio region", "LoRa rules differ by country. HandOS will not transmit until you choose."),
        ("Name on the mesh", "Others see this name beside your messages. It is sent in the open, so a nickname will do."),
        ("PIN", "It opens the device, the vault and private notes. Four to eight digits. Nobody can look it up for you."),
    ],
    setup_units: [(&'static str, &'static str); 4] = [
        ("24 hours, km, °C", "Week starts on Monday"),
        ("24 hours, miles, °C", "Week starts on Monday"),
        ("12 hours, miles, °F", "Week starts on Sunday"),
        ("12 hours, km, °C", "Week starts on Sunday"),
    ],
    setup_zones: [(&'static str, &'static str); 4] = [
        ("London", "UTC, summer UTC+1"),
        ("Central Europe", "UTC+1, summer UTC+2"),
        ("New York", "UTC−5, summer UTC−4"),
        ("Los Angeles", "UTC−8, summer UTC−7"),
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
    for_report: &'static str = "For a bug report",
    report_note: &'static str = "The report holds no messages, contacts or positions.",
    reopen: &'static str = "Reopen",
    home_word: &'static str = "Home",
    save_to_card: &'static str = "Save to card",
    saved: &'static str = "Saved",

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
    sound: [Item; 6] = [
        item("Volume", "", &[]),
        item("Silent", "Alarms still sound", &[]),
        item("Vibrate", "Holds, messages, alarms", &[]),
        item("Message sound", "", &["Drop", "Knock", "Chirp", "None"]),
        item("Alarm sound", "", &["Bell", "Birds", "Beeps"]),
        item("Recordings", "", &["Smallest", "Speech", "Music", "Plain"]),
    ],
    // The size of an hour, one microphone, for each choice of "Recordings".
    record_sizes: [&'static str; 4] = [
        "ADPCM 16 kHz, 31 MB an hour",
        "FLAC 16 kHz, about 70 MB an hour",
        "FLAC 48 kHz, about 210 MB an hour",
        "WAV 48 kHz, 346 MB an hour",
    ],
    try_it: &'static str = "Try",
    keys: [Item; 4] = [
        item("Hold time", "Until a press counts as a hold", &["0.3 s", "0.5 s", "0.8 s", "1.2 s"]),
        item("Repeat after", "Arrows and delete", &["0.3 s", "0.4 s", "0.7 s", "Never"]),
        item("Enter sends", "And shift-Enter makes a new line", &[]),
        item("Keyboard light", "", &["Never", "In the dark", "Always"]),
    ],
    security: [Item; 5] = [
        item("PIN", "Six digits", &[]),
        item("Lock after", "Without touch or key", &["1 min", "5 min", "15 min", "Never"]),
        item("News on lock screen", "Names only, never text", &[]),
        item("Erase after 10 wrong", "The vault and private notes", &[]),
        item("Lock vault", "Also when the screen locks", &["1 min", "5 min", "15 min"]),
    ],
    card: &'static str = "Card",
    inside: &'static str = "Inside",
    free_of: [&'static str; 2] = ["free of", "No card"],
    stores: [&'static str; 5] = ["Music", "Pictures", "Recordings", "Maps", "Everything else"],
    storage_page_note: &'static str = "The clock, organiser and vault live inside. They work without the card.",
    eject: &'static str = "Eject",
    format: &'static str = "Format…",
    format_head: &'static str = "Format card",
    format_ask: &'static str = "Everything on the card is lost: music, maps, pictures and recordings.",
    format_yes: &'static str = "Format",
    time: [Item; 6] = [
        item("Set by", "", &["GPS", "Network", "Hand"]),
        item("Date", "", &[]),
        item("Time", "", &[]),
        item("Time zone", "Summer time by itself", &["London", "Central Europe", "New York", "Los Angeles", "Tokyo", "Auckland"]),
        item("24 hours", "", &[]),
        item("Week starts", "", &["Monday", "Sunday"]),
    ],
    language_title: &'static str = "Language",
    language: [Item; 4] = [
        item("Language", "", &["English"]),
        item("Units", "", &["km, °C", "miles, °C", "miles, °F"]),
        item("Decimal sign", "", &["1.5", "1,5"]),
        item("Radio region", "Sets the LoRa rules", &["Europe 868", "N. America 915", "Australia 915", "Receive only"]),
    ],
    access: [Item; 5] = [
        item("Large text", "Six rows instead of eight", &[]),
        item("Less movement", "No slides, whole pages, 15 fps", &[]),
        item("Speak the screen", "The focused item, then the rest", &[]),
        item("Speech rate", "", &[]),
        item("Hold time", "", &["0.3 s", "0.5 s", "0.8 s", "1.2 s"]),
    ],
    updates: [Item; 3] = [
        item("Look by itself", "Once a day, on Wi-Fi", &[]),
        item("Early versions", "Newer, less tested", &[]),
        item("Go back to", "Keeps your data", &[]),
    ],
    look_now: &'static str = "Look now",
    parts: [&'static str; 7] = ["Display", "Keyboard, touch", "LoRa", "GPS", "Sound", "Motion", "Cellular"],
    licences: &'static str = "Licences",
    hardware_test: &'static str = "Hardware test",
    region_ask: &'static str = "Choose the country you are in. Other rules may be against the law there.",
    region_head: &'static str = "Radio region",
    region_yes: &'static str = "Change",

    // Organiser
    views: [&'static str; 3] = ["Day", "Month", "Agenda"],
    agenda: &'static str = "Agenda",
    event: &'static str = "Event",
    new_event: &'static str = "New event",
    event_rows: [&'static str; 6] = ["When", "Time", "Repeat", "Alarm", "Place", "Notes"],
    repeats: [&'static str; 8] =
        ["Never", "Every day", "Weekdays", "Every week", "Every 2 weeks", "Every month", "Every year", "By a rule"],
    alarms: [(u16, &'static str); 7] = [
        (0, "When it starts"),
        (5, "5 min before"),
        (15, "15 min before"),
        (30, "30 min before"),
        (60, "1 h before"),
        (1440, "1 day before"),
        (10080, "1 week before"),
    ],
    starts_at: &'static str = "Starts at",
    no_alarm: &'static str = "None",
    before: &'static str = "before",
    all_day: &'static str = "All day",
    all_day_short: &'static str = "All d.",
    send: &'static str = "Send",
    event_deleted: &'static str = "Event deleted",
    delete_event: &'static str = "Delete event",
    duplicate_word: &'static str = "Duplicate",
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
    heard: &'static str = "heard",
    ago: &'static str = "ago",
    hops: [&'static str; 3] = ["direct", "1 hop", "hops"],
    new_contact: &'static str = "New contact",
    contact_deleted: &'static str = "Contact deleted",
    delete_contact: &'static str = "Delete contact",
    not_on_mesh: &'static str = "Not on the mesh",
    nobody: &'static str = "Nobody",
    nobody_why: &'static str = "No name starts like this.",
    tasks: &'static str = "Tasks",
    task: &'static str = "Task",
    new_task: &'static str = "New task",
    task_rows: [&'static str; 5] = ["Due", "Priority", "Repeat", "Remind", "Notes"],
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
    no_position: &'static str = "no position",
    compass: [&'static str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"],
    nets: [&'static str; 3] = ["MeshCore", "Reticulum", "SMS"],
    trace: &'static str = "Trace",
    trace_sent: &'static str = "Trace sent",
    everyone_reads: &'static str = "Everyone can read this",
    private_channel: &'static str = "Private",
    people: [&'static str; 2] = ["1 person", "people"],
    join_channel: &'static str = "Join…",
    position: &'static str = "Position",
    quick: &'static str = "Quick…",
    quick_texts: [&'static str; 6] = ["On my way", "Yes", "No", "Arrived", "Call me", "Where are you?"],
    left: &'static str = "left",
    message_hint: &'static str = "Message",
    deliveries: [&'static str; 5] = ["Waiting", "Sent", "Passed on", "Delivered", "Not delivered"],
    heard_by: &'static str = "Heard by",
    position_ask: &'static str = "Your position goes to everyone who can read this conversation.",
    position_head: &'static str = "Send position",
    no_messages: &'static str = "No messages",
    no_messages_why: &'static str = "Say something.",
    channel_word: &'static str = "Channel details",
    private_kind: &'static str = "private channel",
    public_kind: &'static str = "public channel",
    who_reads: &'static str = "Who can read this",
    reads_private: [&'static str; 2] =
        ["Anyone who has the channel key: ", " you added. Repeaters pass it on but cannot read it."],
    reads_public: &'static str = "Everyone near the mesh: the key of this channel is known to all.",
    channel_rows: [&'static str; 4] = ["Key", "Heard", "Notify", "Position"],
    key_made: [&'static str; 2] = ["-bit, made here", "-bit, known to all"],
    notify: [&'static str; 4] = ["Sound", "Vibrate", "Show only", "Nothing"],
    not_shared: &'static str = "Not shared",
    shared: &'static str = "Shared",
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
    ringing: &'static str = "Ringing",
    mute: &'static str = "Mute",
    speaker: &'static str = "Speaker",
    keypad: &'static str = "Keypad",
    call_ended: &'static str = "The call has ended",
    end_call: &'static str = "End call",
    note_word: &'static str = "Note",

    no_position_yet: &'static str = "No position yet",

    // Maps
    no_maps: &'static str = "No maps",
    no_maps_why: &'static str = "Copy a map file to the\nfolder Maps on the card.",
    gps_searches: &'static str = "Looking for satellites",
    gps_off: &'static str = "GPS is off",
    track: &'static str = "Track",
    finish: &'static str = "Finish",
    marked: &'static str = "Place marked",
    not_marked: &'static str = "Nothing is recorded now",
    track_saved: &'static str = "Track saved",
    finish_ask: &'static str = "The track is kept on the card.",
    finish_head: &'static str = "Finish the track?",
    trip: [&'static str; 4] = ["Distance", "Time", "Speed", "Climb"],
    speeds: [&'static str; 2] = ["km/h", "mph"],
    save_area: &'static str = "Save area",
    saved_areas: &'static str = "Saved areas",
    areas: &'static str = "Areas",
    detail: &'static str = "Detail",
    map_details: [&'static str; 5] = ["towns only", "main roads", "all roads", "with paths", "with buildings"],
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
    restart_gps: &'static str = "The receiver starts afresh",

    // Terminal
    hosts: &'static str = "Hosts",
    connect: &'static str = "Connect",
    host_keys: &'static str = "Keys",
    no_hosts: &'static str = "No hosts",
    no_hosts_why: &'static str = "Computers that you reach\nby SSH are listed here.",
    connecting: &'static str = "Connecting",
    link_closed: &'static str = "Connection closed",
    disconnect: &'static str = "Disconnect",
    on_its_side: &'static str = "On its side",
    upright: &'static str = "Upright",
    paste: &'static str = "Paste",
    trust: &'static str = "Trust",
    new_host: &'static str = "New host",
    new_host_ask: [&'static str; 2] = ["First time connecting to ", ". Compare its key:"],
    changed_host: &'static str = "Stopped: other key",
    changed_host_why: &'static str = " has not the key it had. Somebody may be in between. It shows now:",
    type_key_end: &'static str = "To accept it, type its last 6 characters",
    other_key: &'static str = "These are others",
    replace: &'static str = "Replace",
    password_for: &'static str = "Password for",
    host_asks: &'static str = "asks",
    host_words: &'static str = "The host’s own words:",
    answer: &'static str = "Answer",
    answer_shown: &'static str = "The host lets the answer be shown",
    answer_hidden: &'static str = "The host wants this kept secret",

    // Tools
    files: &'static str = "Files",
    items: [&'static str; 2] = ["1 item", "items"],
    empty_folder: &'static str = "Empty folder",
    system_file: &'static str = "HandOS needs this file",
    file_deleted: &'static str = "File deleted",
    no_app_for_it: &'static str = "No app opens this file",
    copy: &'static str = "Copy",
    tape: &'static str = "Clear tape",
    degrees: &'static str = "Degrees",
    radians: &'static str = "Radians",
    clear_memory: &'static str = "Clear memory",
    calculator: &'static str = "Calculator",
    calc_error: [&'static str; 3] = ["Not understood", "Not a number", "Too large"],
    places: [&'static str; 4] = ["All digits", "2 places", "4 places", "Engineer"],
    tape_cleared: &'static str = "Tape cleared",
    clock: &'static str = "Clock",
    clock_tabs: [&'static str; 4] = ["World", "Alarm", "Timer", "Watch"],
    from_clock: [&'static str; 3] = ["from GPS", "from the network", "set by hand"],
    add: &'static str = "Add",
    mon_to_fri: &'static str = "Mon to Fri",
    every_day: &'static str = "Every day",
    alarm_word: &'static str = "Alarm",
    of: &'static str = "of",
    rings: &'static str = "rings",
    pause: &'static str = "Pause",
    go_on: &'static str = "Go on",
    reset: &'static str = "Reset",
    start: &'static str = "Start",
    lap: &'static str = "Lap",
    tenths: &'static str = "tenths",
    hour_forms: [&'static str; 2] = ["12 h", "24 h"],
    vault: &'static str = "Vault",
    vault_tabs: [&'static str; 3] = ["Codes", "Logins", "Keys"],
    copied_minute: &'static str = "Copied for one minute",
    vault_closed: &'static str = "The vault is locked",
    vault_closed_why: &'static str = "The PIN opens it.",
    unlock_word: &'static str = "Unlock",
    sensors: &'static str = "Sensors",
    sensor_tabs: [&'static str; 4] = ["Motion", "Steps", "Light", "Radio"],
    sensor_lines: [[&'static str; 3]; 4] =
        [["X", "Y", "Z"], ["Today", "", ""], ["Light", "Near", ""], ["Signal", "Noise", ""]],
    sensor_notes: [&'static str; 4] = ["in g", "steps since midnight", "as the sensor counts", "dBm, the last packet heard"],
    tilted: [&'static str; 3] = ["tilted", "° to the left", "° to the right"],
    chart_from: [&'static str; 4] = ["30 s ago", "Midnight", "30 s ago", "30 min ago"],
    hold: &'static str = "Hold",
    level: &'static str = "Level",
    test: &'static str = "Test…",

    // Media
    music: &'static str = "Music",
    library: &'static str = "Library",
    queue: &'static str = "Queue",
    albums: &'static str = "Albums",
    play: &'static str = "Play",
    shuffle: &'static str = "Shuffle",
    nothing_plays: &'static str = "Nothing plays",
    nothing_plays_why: &'static str = "Choose an album in the library.",
    recorder: &'static str = "Recorder",
    left_on_card: &'static str = "Left on card:",
    record: &'static str = "Record",
    mark: &'static str = "Mark",
    marks: [&'static str; 2] = ["1 mark", "marks"],
    in_note: &'static str = "in the note",
    reader: &'static str = "Reader",
    read: &'static str = "Read",
    new_book: &'static str = "New",
    last_read: &'static str = "Last read",
    page: &'static str = "Page",
    left_in_chapter: &'static str = "min left in chapter",
    first_page: &'static str = "This is the first page",
    last_page: &'static str = "This is the last page",
    pictures: &'static str = "Pictures",
    no_pictures: &'static str = "No pictures",
    no_pictures_why: &'static str = "Pictures on the card show up here.",
    picture_deleted: &'static str = "Picture deleted",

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

    /// "Thu 24 Dec"
    #[must_use]
    pub fn day(&self, d: Day) -> Str<24> {
        self.short_date(&DateTime::at(Moment { day: d, minute: 0 }))
    }

    /// "12 Dec"
    #[must_use]
    pub fn day_month(&self, d: Day) -> Str<16> {
        let t = DateTime::at(Moment { day: d, minute: 0 });
        hand_ui::text!("{} {}", t.day, pick(&self.months_short, t.month.wrapping_sub(1)))
    }

    /// "December 2026"
    #[must_use]
    pub fn month(&self, t: &DateTime) -> Str<24> {
        hand_ui::text!("{} {}", pick(&self.months, t.month.wrapping_sub(1)), t.year)
    }

    /// When something was: the time today, the weekday within a week, else
    /// the date.
    #[must_use]
    pub fn when(&self, now: Day, m: Moment, long: bool) -> Str<16> {
        match now.saturating_sub(m.day) {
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
            _ => hand_ui::text!("{} {}", minutes / 1440, self.days_word),
        }
    }

    /// "Never" or how often.
    #[must_use]
    pub fn repeat(&self, r: crate::services::Repeat) -> &'static str {
        self.repeats.get(r as usize).copied().unwrap_or("")
    }

    /// "15 min before"
    #[must_use]
    pub fn alarm_text(&self, a: Option<u16>) -> Str<24> {
        let Some(m) = a else { return self.no_alarm.into() };
        match self.alarms.iter().find(|x| x.0 == m) {
            Some((_, s)) => (*s).into(),
            None => hand_ui::text!("{} {}", self.duration(m.into()), self.before),
        }
    }

    /// "1 try left", "5 people": the first form for one, else with a number.
    #[must_use]
    pub fn count(&self, n: usize, forms: [&'static str; 2]) -> Str<24> {
        if n == 1 { forms[0].into() } else { hand_ui::text!("{n} {}", forms[1]) }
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
        let tenths = (n + 50) / 100;
        if tenths < 100 && next != "kB" {
            return hand_ui::text!("{}.{} {next}", tenths / 10, tenths % 10);
        }
        (n, unit) = ((n + 500) / 1000, next);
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
