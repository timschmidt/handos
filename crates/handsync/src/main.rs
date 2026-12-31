use embassy_futures::block_on;
use hand_sync::{Client, Fetch, Files, Memory, Name, New, RANDOM, Reason, pair};
use handsync::backup;
use handsync::get;
use handsync::plan::{Line, What};
use handsync::port::Port;
use handsync::put;
use handsync::state::{Backup, Pairing};
use handsync::sync::{Options, Place, Report, sync};
use handsync::trouble::Trouble;
use handsync::work::Tell;
use lexopt::prelude::*;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const HELP: &str = "\
Keeps the calendar, contacts, tasks and notes of a HandOS device in step with a
folder of ordinary files: Calendar.ics, Tasks.ics, Contacts.vcf, Notes/*.md.

  handsync pair [PORT] FOLDER   Pair with the device; it shows a code
  handsync [sync]               Sync; both sides may have changed
      --dry-run                 Only show what would be done
      --delete                  Go on even if much would be deleted
  handsync backups              List the backups; each sync makes one first
      --remove-private          Delete those with private entries in them
  handsync restore BACKUP       Put back what the device lacks or has changed
      --dry-run                 Only show what would be put back
  handsync export BACKUP FOLDER Write a backup as ordinary files
  handsync put FILE...          Copy files onto the card of the device
      --to FOLDER               Into this folder of the card, such as /Music
      --replace                 Files of the same name go to the trash there
  handsync get --list [FOLDER]  Show what is in a folder of the card
  handsync get FILE... --to DIR Copy files of the card, such as /Music/Song.mp3,
                                into a folder here
      --replace                 Write over files of the same name here
  handsync unpair               The device forgets this computer

Everywhere:
  --port PORT    /dev/tty... or HOST:PORT, if it is another one today. Without
                 a port the only device on USB is taken
  --state DIR    Where the key, notes and backups are; one for each device.
                 Usually ~/.local/share/handsync

Nothing is sent before you agree on the device. If an entry was changed on both
sides, both versions are kept. What a sync replaces or deletes on the device
goes to its trash.

Files for the card are copied only after you agree on the device. With --replace
the question there says how many files would be replaced. They come also while it
is locked. You can stop them there in Settings, Computers.

Files from the card: the device asks once for each folder, so recordings and
tracks always have a question of their own. Locking the device ends it. A file
that did not come whole is not kept. Only you can read the new files here.

Private entries come along only if you allow it there. They are then readable in
the folder, in the backups for some weeks, and in the state. At the next sync
without them they are taken out of the state; the folder and the backups keep
them until you delete them there. What stays in the state is how many there
are, of which kind, and check sums of their names and texts: nobody can read
these, but whoever has the state can try out a guess. A deleted file can
sometimes be brought back from a disk; use an encrypted one.

An entry is private until its file says CLASS:PUBLIC (a note: private: false);
a missing line is put back. If a private entry is gone from the folder or cannot
be read any more, new ones are private too unless they say otherwise: one of
them may be it. The same goes for new notes if a private note was changed, but
not for a part of a note that you make into a task or an event: say there that
it is private. This is noticed only in the sync in which it goes: an entry that
comes back in a later one, or after the state was lost, is private only if its
file says so. If a repeating event becomes private in its file, its changed days
do too, unless they say CLASS:PUBLIC.

An old version in the device's trash can be brought back there. It then stands
beside the present one. That of a repeating event has gaps on the days that were
changed by themselves: these belong to the present one. If the device is full, a
long one cannot be brought back until there is room; it stays in the trash.
";

#[derive(Default)]
struct Args {
    words: Vec<String>,
    port: Option<String>,
    state: Option<PathBuf>,
    dry: bool,
    delete: bool,
    remove_private: bool,
    to: Option<String>,
    replace: bool,
    list: bool,
}

fn args() -> Result<Args, lexopt::Error> {
    let mut a = Args::default();
    let mut p = lexopt::Parser::from_env();
    while let Some(arg) = p.next()? {
        match arg {
            Short('h') | Long("help") => {
                print!("{HELP}");
                std::process::exit(0);
            }
            Long("port") => a.port = Some(p.value()?.string()?),
            Long("state") => a.state = Some(p.value()?.into()),
            Long("dry-run") => a.dry = true,
            Long("delete") => a.delete = true,
            Long("replace") => a.replace = true,
            Long("list") => a.list = true,
            Long("to") => a.to = Some(p.value()?.string()?),
            Long("remove-private") => a.remove_private = true,
            Value(v) => a.words.push(v.string()?),
            _ => return Err(arg.unexpected()),
        }
    }
    Ok(a)
}

fn other(what: impl Into<String>) -> Trouble {
    Trouble::Other(what.into())
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, Trouble> {
    let mut b = Zeroizing::new([0; N]);
    getrandom::fill(&mut *b).map_err(|e| other(format!("No random numbers from the system: {e}")))?;
    Ok(b)
}

fn main() {
    let args = args().unwrap_or_else(|e| {
        eprintln!("{e}. See handsync --help.");
        std::process::exit(2);
    });
    match run(&args) {
        Ok(true) => {}
        Ok(false) => std::process::exit(3),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

fn state_dir(args: &Args) -> Result<PathBuf, Trouble> {
    if let Some(s) = &args.state {
        return Ok(s.clone());
    }
    let dir = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = dir("XDG_DATA_HOME").or_else(|| Some(dir("HOME")?.join(".local/share")));
    data.map(|d| d.join("handsync")).ok_or_else(|| other("Say with --state where to keep things."))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// An empty name means: the only device there is.
fn connect(name: &str) -> Result<Port, Trouble> {
    let found = match name {
        "" => handsync::port::only_one().map_err(|e| other(e.to_string()))?,
        name => name.to_owned(),
    };
    let name = &*found;
    let waiting = || {
        // Perhaps in the middle of a line that changes.
        let clear = if is_seen() { CLEAR } else { "" };
        eprintln!("{clear}Look at the device: it may be asking you something.");
    };
    Port::open(name, waiting).map_err(|e| Trouble::File(name.into(), e.to_string()))
}

/// Back to the beginning of a line that changes, and it is empty.
const CLEAR: &str = "\r\x1b[K";

fn is_seen() -> bool {
    std::io::stderr().is_terminal()
}

/// One line that changes, for work that can take long.
fn tell() -> Option<Tell> {
    is_seen().then_some(|what, done, all| match (what, all) {
        ("", _) => eprint!("{CLEAR}"),
        (what, 0) => eprint!("{CLEAR}{what}: {done}"),
        (what, all) => eprint!("{CLEAR}{what}: {done} of {all}"),
    })
}

/// Returns whether all is done.
fn run(args: &Args) -> Result<bool, Trouble> {
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    let state = state_dir(args)?;
    let mut place = Place { folder: PathBuf::new(), state };
    handsync::disk::make_dir(&place.state).map_err(|e| Trouble::file(&place.state, &e))?;
    // Two at a time would undo each other's notes.
    let lock = place.state.join("lock");
    let lock = std::fs::File::create(&lock).map_err(|e| Trouble::file(&lock, &e))?;
    lock.try_lock().map_err(|_| other("Another handsync is running."))?;

    if let ["pair", port, folder] = words[..] {
        return pair_with(&place, port, Path::new(folder)).map(|()| true);
    }
    if let ["pair", folder] = words[..] {
        let port = args.port.as_deref().unwrap_or("");
        return pair_with(&place, port, Path::new(folder)).map(|()| true);
    }
    if args.remove_private && words != ["backups"] {
        return Err(other("--remove-private goes with: handsync backups"));
    }
    if args.remove_private {
        let n = backup::remove_private(&place)?;
        println!("{n} backups with private entries deleted.");
        return Ok(true);
    }
    if let ["backups"] = words[..] {
        for b in backup::list(&place).map_err(|e| Trouble::file(&place.backups(), &e))? {
            println!("{}", place.backups().join(b).display());
        }
        return Ok(true);
    }
    if let ["export", from, to] = words[..] {
        let n = backup::export(&open_backup(&place, from)?, Path::new(to), tell())?;
        println!("{n} entries written.");
        return Ok(true);
    }
    let command = words.first().copied().unwrap_or("");
    if (args.to.is_some() || args.replace) && !matches!(command, "put" | "get") {
        return Err(other("--to and --replace go with: handsync put, or handsync get"));
    }
    if args.list && (command != "get" || words.len() > 2 || args.to.is_some() || args.replace) {
        return Err(other("That is: handsync get --list [FOLDER]"));
    }
    // What is wrong here is said before the device is asked.
    let wanted = match (&words[..], &args.to) {
        (["get", ..], _) if args.list => Some(Vec::new()),
        (["get", files @ ..], Some(to)) if !files.is_empty() => Some(get::plan(files, Path::new(to), args.replace)?),
        (["get", ..], _) => return Err(other("Say which files, and where to: handsync get /Music/Song.mp3 --to DIR")),
        _ => None,
    };
    let files = match &words[..] {
        ["put"] => return Err(other("Say which files: handsync put FILE...")),
        ["put", files @ ..] => Some(read_files(files)?),
        _ => None,
    };
    let backup = match words[..] {
        _ if files.is_some() || wanted.is_some() => None,
        [] | ["sync"] | ["unpair"] => None,
        ["restore", from] => Some(open_backup(&place, from)?),
        _ => return Err(other("That is no command. See handsync --help.")),
    };
    let none = || other("No device yet. Open Settings, Computers, Pair on it, and run: handsync pair FOLDER");
    let paired = Pairing::load(&place.pairing_file())?.ok_or_else(none)?;
    if paired.is_old {
        if words == ["unpair"] {
            // The device has lost it by itself.
            let file = place.pairing_file();
            handsync::disk::remove(&file).map_err(|e| Trouble::file(&file, &e))?;
            println!("Unpaired. The folder and the backups stay.");
            return Ok(true);
        }
        return Err(other(format!(
            "This pairing is from an older version and is not used any more: the new one also holds against a quantum \
             computer. Pair once more: open Settings, Computers, Pair on the device, and run: handsync pair {}\nNo \
             entry is lost by that.",
            paired.folder
        )));
    }
    place.folder = paired.folder.clone().into();
    let names = files.as_ref().map(put::Ready::count).or(wanted.as_ref().map(Vec::len)).unwrap_or(0);
    let port = connect(args.port.as_ref().unwrap_or(&paired.port))?.for_names(names);
    let me = New { computer: paired.computer, name: Name::new(&paired.name), replica: paired.replica };
    let mut memory = Box::new(Memory::NEW);
    let secret = random::<RANDOM>()?;
    if let Some(files) = files {
        let to = args.to.as_deref().unwrap_or("/");
        let folder = if to.starts_with('/') { to.into() } else { format!("/{to}") };
        let sent = block_on(async {
            let device = Files::open(port, &paired.key, &me, &secret, &mut memory).await?;
            put::put(device, &files, &folder, args.replace, |n, d, a, e| say_file(n, d, a, e, "on the card")).await
        });
        return Ok(sent.map_err(too_old)? == files.count());
    }
    if let Some(wanted) = wanted {
        let came = block_on(async {
            let device = Fetch::open(port, &paired.key, &me, &secret, &mut memory).await?;
            if args.list {
                show_list(&get::list(device, words.get(1).unwrap_or(&"/")).await?);
                return Ok(0);
            }
            get::get(device, &wanted, args.replace, |n, d, a, e| say_file(n, d, a, e, "copied"), tell()).await
        });
        return Ok(came.map_err(too_old)? == wanted.len());
    }
    if words == ["unpair"] {
        let sure = match block_on(Client::unpair(port, &paired.key, &me, &secret, &mut memory)) {
            Ok(()) => true,
            // This word is not encrypted: anybody on the line can say it.
            Err(hand_sync::Error::Ended(Reason::Unknown)) => false,
            Err(e) => return Err(e.into()),
        };
        let file = place.pairing_file();
        handsync::disk::remove(&file).map_err(|e| Trouble::file(&file, &e))?;
        if sure {
            println!("The device has forgotten this computer. The folder and the backups stay.");
        } else {
            println!(
                "The key is deleted here. The device says that it does not know this computer, but there is no proof \
                 that it was the device. Look there under Settings, Computers, and remove this one if it is still \
                 listed. The folder and the backups stay."
            );
        }
        return Ok(sure);
    }
    let options = Options { dry: args.dry, delete: args.delete, tell: tell() };
    let report = block_on(async {
        let (device, started) = Client::open(port, &paired.key, &me, backup.is_some(), &secret, &mut memory).await?;
        match &backup {
            Some(b) => backup::restore(device, started, &place, b, options, now()).await,
            None => sync(device, started, &place, options, now()).await,
        }
    })?;
    show(&report, args.dry);
    Ok(!report.again)
}

fn too_old(e: Trouble) -> Trouble {
    match e {
        Trouble::Device(hand_sync::Error::Ended(Reason::Other)) => {
            other("This device cannot do that with files. HandOS on it may be older than this tool.")
        }
        e => e,
    }
}

fn read_files(files: &[&str]) -> Result<put::Ready, Trouble> {
    let shows = is_seen();
    let ready = put::read(&files.iter().map(Path::new).collect::<Vec<_>>(), |name, done, all| {
        if shows {
            eprint!("{CLEAR}Reading {name}: {} of {}", size(done), size(all));
        }
    });
    if shows {
        eprint!("{CLEAR}");
    }
    ready
}

fn show_list(all: &[get::Row]) {
    for r in all {
        let (size, end) = if r.folder { (String::new(), "/") } else { (size(r.size), "") };
        println!("{size:>10}  {}{end}", r.name);
    }
    if all.is_empty() {
        println!("Nothing is in there.");
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{} kB", bytes / 1000),
        _ => format!("{}.{} MB", bytes / 1_000_000, bytes / 100_000 % 10),
    }
}

/// How far a file is, or what has become of it.
fn say_file(name: &str, done: u64, all: u64, end: Option<Result<(), Reason>>, there: &str) {
    let shows = is_seen();
    match end {
        None if shows => eprint!("{CLEAR}{name}: {} of {}", size(done), size(all)),
        None => {}
        Some(end) => {
            if shows {
                eprint!("{CLEAR}");
            }
            match end {
                Ok(()) => println!("{name}: {} {there}", size(all)),
                Err(why) => println!("{name}: left out. {}", Trouble::Device(hand_sync::Error::Ended(why))),
            }
        }
    }
}

fn open_backup(place: &Place, name: &str) -> Result<Backup, Trouble> {
    let mut path = PathBuf::from(name);
    if !path.exists() {
        path = place.backups().join(name);
    }
    if path.is_dir() {
        path = path.join(backup::DEVICE);
    }
    let none = || Trouble::File(path.display().to_string(), "no such backup".into());
    Backup::load(&path)?.ok_or_else(none)
}

fn pair_with(place: &Place, port: &str, folder: &Path) -> Result<(), Trouble> {
    let made = handsync::disk::make_dir(folder).and_then(|()| std::fs::canonicalize(folder));
    let folder = made.map_err(|e| Trouble::file(folder, &e))?;
    let path = folder.to_str().ok_or_else(|| other("The folder's name is no text."))?;
    let old = Pairing::load(&place.pairing_file())?;
    if let Some(old) = &old
        && old.folder != path
    {
        let what = "This computer syncs with another folder already. Unpair first, or use another --state.";
        return Err(other(what));
    }
    print!("Code on the device (Settings, Computers, Pair): ");
    std::io::stdout().flush().map_err(|e| other(e.to_string()))?;
    let mut code = String::new();
    std::io::stdin().lock().read_line(&mut code).map_err(|e| other(e.to_string()))?;
    code.retain(|c| c.is_ascii_digit());
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let computer = old.as_ref().map_or_else(|| random().map(|r| *r), |o| Ok(o.computer))?;
    let replica = old.as_ref().map_or(0, |o| o.replica);
    let me = New { computer, name: Name::new(&name), replica };
    let mut memory = Box::new(Memory::NEW);
    let paired = block_on(pair(connect(port)?, &code, &me, &*random()?, &mut memory))?;
    let mut state = handsync::state::State::load(&place.state_file())?;
    state.paired_anew();
    state.save(&place.state_file())?;
    let new = Pairing {
        computer,
        key: paired.key,
        replica: paired.replica,
        name: me.name.as_str().into(),
        port: port.into(),
        folder: path.into(),
        is_old: false,
    };
    new.save(&place.pairing_file())?;
    println!("Paired. Now run: handsync --dry-run, and then: handsync");
    Ok(())
}

fn kind(k: hand_pim::record::Kind) -> &'static str {
    ["category", "event", "contact", "task", "note"].get(usize::from(k.0)).unwrap_or(&"entry")
}

fn show(r: &Report, dry: bool) {
    const MOST: usize = 20;
    let sorts = |l: &Line| match l.what {
        What::NewThere => "New on the device",
        What::NewPrivate => "New on the device, and private there; the file did not say so, and does now",
        What::ChangedThere => "Changed on the device",
        What::ClosedThere => "Private on the device now, like the repeating event that it is a day of",
        What::OpenThere => "Changed on the device, AND NOT PRIVATE THERE ANY MORE",
        What::DeletedThere => "Deleted on the device (in its trash)",
        What::NewHere => "New in the folder",
        What::ChangedHere => "Changed in the folder",
        What::DeletedHere => "Deleted in the folder",
        What::Merged => "Changed on both sides, put together",
        What::Both => "Changed on both sides: BOTH VERSIONS KEPT, please look",
        What::Back => "Deleted on one side but changed on the other: kept",
        What::StaysPrivate => "Still private; the file did not say so any more, and does again",
        What::Shortened => {
            "MORE THAN THE DEVICE CAN HOLD: it has only a part of these (texts too long, or rules, alarms and \
             time zones that it does not know). If one changes there, the file gets that part too; \
             backups have it whole"
        }
        What::Held(why) => why,
    };
    if dry {
        println!("Nothing was changed. This would happen:");
    }
    for same in r.lines.chunk_by(|a, b| sorts(a) == sorts(b)) {
        let held = if matches!(same[0].what, What::Held(_)) { "Left alone: " } else { "" };
        println!("{held}{} ({}):", sorts(&same[0]), same.len());
        for l in same.iter().take(MOST) {
            println!("  {} {}", kind(l.kind), l.title);
        }
        if same.len() > MOST {
            println!("  and {} more", same.len() - MOST);
        }
    }
    if r.lines.is_empty() {
        println!("No changes.");
    }
    if r.left_out {
        println!("The device has kept something back: private or damaged entries.");
    }
    for k in &r.refused {
        println!("Not agreed to on the device: {}s.", kind(*k));
    }
    for f in &r.closed {
        println!("{} holds private entries now; from here on only you can read it.", f.display());
    }
    if r.private_backups > 0 {
        println!(
            "{} backups still hold private entries. To delete these backups: handsync backups --remove-private",
            r.private_backups
        );
    }
    if let Some(b) = &r.backup {
        println!("Backup from before: {}", b.display());
    }
    if r.again {
        println!("Something changed meanwhile and was left alone. Run handsync again.");
    }
}
