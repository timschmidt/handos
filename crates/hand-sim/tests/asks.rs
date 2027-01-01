//! What an app asks of its owner on a sheet: files and folders of the card, a
//! recording, a message. With the real Rune, by keys and by fingers; without
//! the engine these tests say so and do nothing.

use hand_apps::Id;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_fs::FsKind;
use hand_fs::host::blank;
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::Asked;
use hand_rune_abi::page::Part as Piece;
use hand_sim::card::{Card, put};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::rune::built;
use hand_sim::script;
use hand_system::rune::Arrival;

struct Owner {
    s: Box<Sim<Real>>,
    disk: Disk,
    id: u32,
}

/// Files for every test that wants some.
fn card() -> Card {
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    let large = "x".repeat(33 << 10);
    let full = "y".repeat(32 << 10);
    let files: [(&str, &[u8]); 9] = [
        ("/a.txt", b"Ash,4"),
        ("/bom.txt", b"\xEF\xBB\xBFBirch"),
        ("/full.txt", full.as_bytes()),
        ("/large.txt", large.as_bytes()),
        ("/nul.txt", b"a\0b"),
        ("/wrong.txt", b"a\xFFb"),
        ("/Trees/ash.txt", b"Ash"),
        ("/Trees/oak.txt", b"Oak"),
        ("/Trees/Inner/fir.txt", b"Fir"),
    ];
    for (path, bytes) in files {
        put(&mut card, path, bytes).unwrap();
    }
    card
}

/// An app with one button, Go, that does `body`; what comes of it is on the
/// page.
fn app(body: &str) -> String {
    format!(
        "pub fn start() {{ #{{ out: \"ready\", n: 0 }} }}
pub fn view(s) {{
    ui::page(\"Asks\", [ui::text(s.out)]).button(\"Go\", go)
}}
async fn go(s) {{
    s.out = \"waits\";
    s.n += 1;
{body}
}}
"
    )
}

impl Owner {
    /// A device with a card and the open app. `None` without Rune.
    fn new(body: &str) -> Option<Self> {
        Self::with(body, Some(card()), true)
    }

    fn with(body: &str, card: Option<Card>, own: bool) -> Option<Self> {
        let disk = Disk::new();
        let engine = built().or_else(|| {
            eprintln!("skipped: target/rune/hand-rune is not built");
            None
        })?;
        let mut all = start(disk.clone(), Vec::new()).unwrap();
        all.1.insert(&mut all.0, card).unwrap();
        let mut s = Box::new(Sim::new(all));
        s.use_rune(&engine).unwrap();
        s.started();
        let source = app(body);
        let from = (!own).then_some(("Mia", "Mesh"));
        let new =
            Arrival { name: "Asks", source: &source, category: 3, uses: Permissions(u32::MAX), from, ..<_>::default() };
        let id = s.stage.sys.receive_program(&new).unwrap();
        s.stage.sys.keep_parcel(true);
        s.stage.sys.set_in_launcher(id, true);
        let mut o = Self { s, disk, id };
        o.open();
        Some(o)
    }

    fn open(&mut self) {
        self.play("key home; type asks; key enter");
        self.until("the app", |o| o.state() == RunState::Open && !o.text().is_empty());
    }

    fn state(&self) -> RunState {
        self.s.stage.sys.progress().1
    }

    #[track_caller]
    fn play(&mut self, text: &str) {
        for line in text.split(';') {
            script::run(&mut self.s, line, 1).unwrap();
            self.s.wait(100);
        }
    }

    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..200 {
            if done(self) {
                return;
            }
            self.s.wait(50);
        }
        let (text, sheet) = (self.text(), self.sheet());
        let r = self.s.stage.sys.report().unwrap();
        panic!("no {what}: {:?}, {:?}, {:?}, {sheet:?}\n{text}", self.state(), r.flaws(), r.failure);
    }

    #[track_caller]
    fn sees(&mut self, words: &str) {
        self.until(words, |o| o.text().contains(words));
    }

    /// The texts of the page, and a question for a permission.
    fn text(&mut self) -> String {
        let mut out = String::new();
        self.s.stage.sys.stage(&mut |session, _, _, _| {
            if let Some((page, _)) = session.page() {
                for p in page.parts {
                    if let Piece::Text { text, .. } = p {
                        out += text;
                    }
                }
            }
            if let Some(q) = session.question()
                && let Asked::Permit { permission, .. } = q.what
            {
                out += &format!("? {}", permission.name());
            }
        });
        out
    }

    /// Keeps the picture, for a look at it.
    fn picture(&mut self, name: &str) {
        let Some(dir) = std::env::var_os("HAND_SIM_PICTURES") else { return };
        self.s.wait(300);
        let path = std::path::PathBuf::from(dir).join(format!("asks-{name}.png"));
        hand_sim::save_png(self.s.stage.frame(), 1, &path).unwrap();
    }

    fn sheet(&self) -> Option<Id> {
        self.s.stage.shell.sheet()
    }

    /// Presses Go; the first time the owner allows it.
    #[track_caller]
    fn goes(&mut self, permission: &str) {
        self.play("key enter");
        if !permission.is_empty() {
            self.sees(&format!("? {permission}"));
            self.play("wait 300; key right; key right; key enter");
        }
        self.until("the sheet", |o| o.sheet() == Some(Id::AppAsks));
        // Until somebody may press something on it.
        self.s.wait(600);
    }

    /// Row `name` of the list, by keys.
    #[track_caller]
    fn picks(&mut self, name: &str) {
        self.until("the folder", |o| o.s.stage.sys.files() > 0);
        let sys = &self.s.stage.sys;
        let i = (0..sys.files()).position(|i| sys.file(i).unwrap().name == name).unwrap();
        // The first row has the focus.
        self.play("key up; key up; key up; key up; key up; key up; key up; key up");
        for _ in 0..i {
            self.play("key down");
        }
        self.play("key enter");
    }

    #[track_caller]
    fn is_back(&mut self, words: &str) {
        self.sees(words);
        assert_eq!((self.sheet(), self.s.stage.shell.screen()), (None, Id::RuneApp));
        assert_eq!(self.state(), RunState::Open);
    }

    /// Takes the card out, as it is.
    fn pull(&mut self) {
        self.s.helpers.insert(&mut self.s.stage.sys, None).unwrap();
        self.s.wait(200);
    }
}

const OPEN: &str = "    s.out = match files::open().await {
        Some(f) => `${f.name}: ${f.text.len()} ${f.text.chars().next()?}`,
        None => `nothing ${s.n}`,
    };";

#[test]
fn a_file_is_chosen_by_keys_and_by_fingers() {
    let Some(mut o) = Owner::new(OPEN) else { return };
    o.goes("files");
    o.picture("file");
    assert!(o.s.stage.says("wants a file"));
    o.picks("a.txt");
    o.is_back("a.txt: 5 A");

    // What some programs put in front of a text is not a part of it.
    o.goes("");
    o.picks("bom.txt");
    o.is_back("bom.txt: 5 B");

    // What is no text stays here, and the owner can choose another one.
    o.goes("");
    for (name, why) in [("nul.txt", EN.no_text_file), ("wrong.txt", EN.no_text_file), ("large.txt", EN.large_text)] {
        o.picks(name);
        o.s.wait(200);
        assert!(o.s.stage.says(why), "{name}");
        assert_eq!(o.sheet(), Some(Id::AppAsks));
    }
    // The longest that there may be, out of a folder and back.
    o.picks("Trees");
    o.until("the folder", |o| o.s.stage.sys.folder() == "Trees");
    o.play("key back; wait 200");
    o.picks("full.txt");
    o.is_back("full.txt: 32768 y");

    // Cancel: by key, from the top folder, and by finger.
    o.goes("");
    o.play("key back");
    o.is_back("nothing 4");
    o.goes("");
    o.play("tap 118 267");
    o.is_back("nothing 5");
}

#[test]
fn a_folder_opens_its_files_and_nothing_else() {
    let body = "    let f = files::folder().await;
    let Some(f) = f else { s.out = \"no folder\"; return };
    let all = f.files;
    all.sort();
    s.out = `${f.name} ${all.len()}:`;
    for name in all {
        s.out += files::read(name).await?;
    }
    for name in [\"../a.txt\", \"Inner\", \"Inner/fir.txt\", \"\", \"none\"] {
        if let Err(e) = files::read(name).await { s.out += \"-\"; }
    }";
    let Some(mut o) = Owner::new(body) else { return };
    o.goes("files");
    o.picture("folder");
    o.picks("Trees");
    o.until("the folder", |o| o.s.stage.sys.folder() == "Trees" && o.s.stage.sys.files() > 0);
    o.play("key down; key down; key down; key down; key right; key enter");
    o.is_back("Trees 2:AshOak-----");
    // The whole card is a folder too.
    o.goes("");
    o.play("key back; wait 200; key down; key down; key down; key down; key down; key down; key down; key down");
    o.play("key right; key enter");
    o.sees("Card 6:");
}

#[test]
fn a_file_is_saved_and_never_over_another_one() {
    let body = "    let done = files::save(\"a/../trees.csv\", \"Ash,4\\n\").await;
    s.out = `saved ${done} ${s.n}`;";
    let Some(mut o) = Owner::new(body) else { return };
    o.goes("files");
    o.picture("save");
    // The name as it stands there.
    o.play("key enter");
    o.is_back("saved true 1");
    assert_eq!(o.s.helpers.contents("/a-..-trees.csv").unwrap(), b"Ash,4\n");
    o.goes("");
    o.play("key enter");
    o.is_back("saved true 2");
    assert_eq!(o.s.helpers.contents("/a-..-trees 2.csv").unwrap(), b"Ash,4\n");
    // With another name.
    o.goes("");
    o.play("press sym a; type a.txt; key enter");
    o.is_back("saved true 3");
    assert_eq!(o.s.helpers.contents("/a.txt").unwrap(), b"Ash,4");
    assert_eq!(o.s.helpers.contents("/a 2.txt").unwrap(), b"Ash,4\n");
    o.goes("");
    o.play("tap 92 259");
    o.is_back("saved false 4");
    // What the app has kept in between is there after a restart: its buffer
    // was lent for the text.
    o.s.wait(1500);
    o.s.switch_off().unwrap();
    let mut s = Box::new(Sim::new(start(o.disk.clone(), Vec::new()).unwrap()));
    s.use_rune(&built().unwrap()).unwrap();
    s.started();
    o.s = s;
    o.open();
    o.sees("saved false 4");
}

#[test]
fn without_a_card_there_is_only_cancel() {
    let Some(mut o) = Owner::with(OPEN, None, true) else { return };
    o.goes("files");
    o.picture("no-card");
    assert!(o.s.stage.says(EN.no_card));
    o.play("key enter");
    o.until("the end", |o| o.sheet().is_none());
    o.is_back("nothing 1");

    // It is pulled while the sheet is there.
    let Some(mut o) = Owner::new(OPEN) else { return };
    o.goes("files");
    o.until("the folder", |o| o.s.stage.sys.files() > 0);
    o.pull();
    assert_eq!(o.sheet(), Some(Id::AppAsks));
    assert!(o.s.stage.says(EN.no_card));
    o.play("key back");
    o.is_back("nothing 1");
}

const SPEAK: &str = "    s.out = match mic::record(3).await {
        Ok(name) => {
            sound::play(name);
            `has ${name} ${store::names().len()}`
        }
        Err(e) => `no: ${e}`,
    };";

#[test]
fn a_recording_is_seen_and_ends_when_it_should() {
    let Some(mut o) = Owner::new(SPEAK) else { return };
    o.goes("mic");
    assert!(o.s.stage.sys.recording().is_some());
    o.s.wait(1000);
    o.picture("record");
    assert!(o.s.stage.says("records"));
    // It ends by itself.
    o.is_back("has REC-");
    assert!(o.s.stage.sys.recording().is_none());
    let names = |o: &mut Owner| o.s.helpers.names("/Recordings");
    assert_eq!(names(&mut o).len(), 1);
    let track = o.s.stage.sys.track().unwrap();
    assert!((2..=4).contains(&track.length), "{track:?}");

    // By Stop, by finger.
    o.goes("");
    assert!(o.s.stage.sys.track().is_none_or(|t| t.paused));
    o.s.wait(1200);
    o.play("tap 120 210");
    o.sees(" 2");
    assert_eq!(names(&mut o).len(), 2);

    // The lock ends it, and so does Home.
    for (n, go) in [(3, "key lock"), (4, "key home")] {
        o.goes("");
        o.s.wait(1200);
        o.play(go);
        o.until("the end", |o| o.s.stage.sys.recording().is_none());
        assert_eq!(names(&mut o).len(), n);
        o.play("key lock; wait 300; press space; wait 300");
        o.open();
        o.sees(&format!(" {n}"));
    }
}

/// An alarm takes the page away, and a call does it in the same way.
#[test]
fn an_alarm_ends_a_recording_and_a_choice() {
    let Some(mut o) = Owner::new(SPEAK) else { return };
    o.goes("mic");
    o.s.wait(1200);
    o.play("notice alarm");
    o.until("the end", |o| o.s.stage.sys.recording().is_none());
    assert_ne!(o.sheet(), Some(Id::AppAsks));
    assert_eq!(o.s.helpers.names("/Recordings").len(), 1);
    o.until("the answer", |o| o.text().contains("has REC-"));

    let Some(mut o) = Owner::new(OPEN) else { return };
    o.goes("files");
    o.play("notice alarm");
    o.sees("nothing 1");
}

/// On the page of the app in Settings, while it is open.
#[test]
fn what_was_allowed_is_taken_back_while_the_app_runs() {
    for (permission, body, refused) in
        [("files", OPEN, "nothing 2"), ("messages", WRITE, "sent false 2"), ("mic", SPEAK, "no: ")]
    {
        let Some(mut o) = Owner::new(body) else { return };
        o.s.wait(300);
        o.play("key enter");
        o.sees(&format!("? {permission}"));
        o.play("wait 300; key right; key right; key enter; wait 600");
        // In the text of a message, Back deletes.
        o.play(if permission == "messages" { "tap 118 250" } else { "key back" });
        o.until("the page", |o| o.sheet().is_none() && !o.text().contains("waits"));
        let sys = &mut o.s.stage.sys;
        let i = (0..).position(|i| sys.access(o.id, i).unwrap().what.name() == permission).unwrap();
        assert_eq!(sys.access(o.id, i).unwrap().allowed, Some(true));
        sys.set_access(o.id, i, false);
        o.play("key enter; wait 600");
        assert_eq!(o.sheet(), None, "{permission}");
        o.sees(refused);
        assert!(o.s.stage.sys.recording().is_none());
    }
}

/// What runs while nobody looks gets no page: nothing records, and nobody is
/// asked. The app reads why.
#[test]
fn an_app_that_wakes_up_asks_for_nothing() {
    let body = "    clock::wake(clock::now() + 60)?;
    s.out = \"set\";
}
pub async fn wake(s) {
    s.out = match mic::record(5).await { Ok(_) => \"recorded\", Err(why) => `no: ${why}` };";
    let Some(mut o) = Owner::new(body) else { return };
    o.play("key enter");
    o.sees("? wake");
    o.play("wait 300; key right; key right; key enter");
    o.sees("set");
    o.play("key home");
    o.s.stage.sys.close_program();
    o.s.wait(1000);
    o.s.forward(3);
    for _ in 0..60 {
        o.s.wait(100);
        assert!(o.s.stage.sys.recording().is_none() && o.sheet().is_none());
    }
    o.open();
    o.sees(&format!("no: {}", hand_rune_abi::host::CANNOT));
}

/// What is too large, too long or too much is an error that the app can name.
#[test]
fn limits_are_told_and_nothing_breaks() {
    for (permission, call) in
        [("files", "files::save(\"a.txt\", text)"), ("messages", "messages::write(\"Sam\", text)")]
    {
        let long = format!(
            "    let text = String::new();\n    for i in 0..3300 {{ text += \"0123456789\"; }}\n    s.out = `got ${{{call}.await}}`;"
        );
        let Some(mut o) = Owner::new(&long) else { return };
        o.play("key enter");
        o.sees(&format!("? {permission}"));
        o.play("wait 300; key right; key right; key enter");
        o.is_back("got false");
        assert!(o.s.stage.says("can have"), "the owner reads why");
    }

    // A recording has 10 minutes at most, whatever the app wants.
    let Some(mut o) = Owner::new("    s.out = `${mic::record(100000).await.is_ok()}`;") else { return };
    o.goes("mic");
    assert!(matches!(o.s.stage.sys.app_ask(), Some((_, AppAsk::Sound(600)))));

    // Two at once: one gets an error, the other goes on.
    let two = "    let (a, b) = std::future::join((files::open(), files::open())).await;
    s.out = `one: ${a.is_some() != b.is_some()}`;";
    let Some(mut o) = Owner::new(two) else { return };
    o.goes("files");
    o.picks("a.txt");
    o.is_back("one: true");
}

#[test]
fn no_recording_goes_on_without_its_app() {
    let Some(mut o) = Owner::new(SPEAK) else { return };
    o.goes("mic");
    o.s.wait(1200);
    o.s.stage.sys.close_program();
    o.until("the end", |o| o.s.stage.sys.recording().is_none() && o.sheet().is_none());
    // What there is stays with the app.
    assert_eq!(o.s.helpers.names("/Recordings").len(), 1);
    assert!(o.s.stage.sys.needs(o.id).saved >= 5);

    // The card goes: an error that the app can handle.
    o.open();
    o.goes("");
    o.s.wait(1200);
    o.pull();
    o.is_back("no: Nothing was recorded");
    o.play("key enter");
    o.is_back("no: There is no card");
}

#[test]
fn the_owners_own_recording_is_left_alone() {
    let Some(mut o) = Owner::new(SPEAK) else { return };
    o.s.stage.sys.record();
    o.s.wait(1000);
    o.play("key enter");
    o.sees("? mic");
    o.play("wait 300; key right; key right; key enter");
    o.is_back("no: Something is being recorded already");
    assert!(o.s.stage.sys.recording().is_some());
    o.s.stage.sys.close_program();
    o.s.wait(300);
    assert!(o.s.stage.sys.recording().is_some());
}

fn texts(o: &Owner, name: &str) -> Vec<String> {
    let sys = &o.s.stage.sys;
    let chat = (0..sys.chats()).filter_map(|i| sys.chat_row(i)).find(|c| c.name == name).unwrap().id;
    (0..).map_while(|i| sys.message(chat, i)).map(|l| l.text.to_string()).collect()
}

const WRITE: &str = "    let sent = messages::write(\"sam bright\", `Line ${s.n}`).await;
    s.out = `sent ${sent} ${s.n}`;";

#[test]
fn only_the_owner_sends_a_message() {
    let Some(mut o) = Owner::new(WRITE) else { return };
    o.s.wait(8000);
    let sam = (0..).map_while(|i| o.s.stage.sys.node(i)).find(|n| n.name == "Sam Bright").unwrap().chat.unwrap();
    // There is a conversation already.
    o.s.stage.sys.draft(sam).unwrap().splice(0..0, "Hello");
    o.s.stage.sys.send(sam);
    o.s.wait(300);
    o.goes("messages");
    o.picture("message");
    assert!(o.s.stage.says("Sam Bright"));
    // Enter is a new line there, and nothing goes out.
    o.play("key enter; type and more");
    assert_eq!(texts(&o, "Sam Bright"), ["Hello"]);
    o.play("press shift enter");
    o.is_back("sent true 1");
    assert_eq!(texts(&o, "Sam Bright")[0], "Line 1\nand more");

    // Cancel sends nothing, by finger; Send does.
    o.goes("");
    o.play("tap 118 250");
    o.is_back("sent false 2");
    o.goes("");
    o.play("tap 188 250");
    o.is_back("sent true 3");
    assert!(!texts(&o, "Sam Bright").iter().any(|t| t == "Line 2"));

    // What the owner has begun there is theirs.
    assert!(o.s.stage.sys.draft(sam).unwrap().splice(0..0, "My own"));
    o.goes("");
    o.play("tap 188 250");
    assert_eq!((o.sheet(), o.s.stage.sys.draft(sam).unwrap().text()), (Some(Id::AppAsks), "My own"));
    assert!(o.s.stage.says(EN.own_draft));
    // The lock takes the question away.
    o.play("key lock; wait 300; key lock; wait 300; press space; wait 300");
    o.open();
    o.sees("sent false 4");
}

#[test]
fn an_app_of_somebody_else_asks_in_the_same_way() {
    let Some(mut o) = Owner::with(OPEN, Some(card()), false) else { return };
    assert!(o.s.stage.sys.program_by(o.id).unwrap().foreign);
    o.goes("files");
    o.picks("a.txt");
    o.is_back("a.txt: 5 A");
    // The owner takes it back on its page while the app runs.
    let rows: Vec<_> = (0..).map_while(|i| o.s.stage.sys.access(o.id, i)).collect();
    let i = rows.iter().position(|a| a.what == Permission::Files).unwrap();
    o.s.stage.sys.set_access(o.id, i, false);
    o.play("key enter; wait 500");
    o.is_back("nothing 2");
}
