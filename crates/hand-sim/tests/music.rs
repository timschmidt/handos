//! The music on the simulator's card, through the screens and the real player.

use hand_apps::Id;
use hand_apps::services::{
    Collection, Device, Files, Level, MusicFault, Notes, Part, Player, PlayerKey, Record, Recorder, Records, Shelf,
};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::Key;

fn boot(disk: &Disk) -> Sim<Real> {
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.started();
    s
}

/// Waits until `done`.
fn until(s: &mut Sim<Real>, what: &str, done: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..300 {
        if done(s) {
            return;
        }
        s.wait(100);
    }
    panic!("{what}: {:?}", s.stage.sys.track());
}

fn title(s: &Sim<Real>) -> String {
    s.stage.sys.track().map_or(String::new(), |t| t.title.to_string())
}

#[test]
fn an_album_from_the_card() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    assert!(s.stage.sys.track().is_none(), "nothing plays, and nothing is invented");
    // Nobody looked at the music so far; then the card is gone over.
    until(&mut s, "albums", |s| s.stage.sys.shelf(Shelf::Albums) == Some(1));
    until(&mut s, "an album", |s| s.stage.sys.shelf_row(Shelf::Albums, 0).is_some());
    let a = s.stage.sys.shelf_row(Shelf::Albums, 0).unwrap();
    assert_eq!((a.title.as_str(), a.second.as_str(), a.count), ("Pier", "The Simulator", 2));

    s.stage.sys.play_shelf(Shelf::Albums, 0, false);
    until(&mut s, "the first song", |s| title(s) == "Fog Bell");
    s.helpers.jukebox.peak = 0;
    s.wait(2000);
    let t = s.stage.sys.track().unwrap();
    assert!(!t.paused && (1..=4).contains(&t.at), "{t:?}");
    assert_eq!((t.artist.as_str(), t.album.as_str(), t.place, t.of, t.length), ("The Simulator", "Pier", 1, 2, 11));
    let loud = s.helpers.jukebox.peak;
    assert!(loud > 50);

    // The volume of the device is the player's.
    s.stage.sys.set_level(Level::Volume, 0);
    s.wait(200);
    s.helpers.jukebox.peak = 0;
    s.wait(1000);
    assert_eq!(s.helpers.jukebox.peak, 0);
    s.stage.sys.set_level(Level::Volume, 100);

    until(&mut s, "the second song", |s| title(s) == "Low Tide");
    s.wait(1000);
    assert!(s.helpers.jukebox.peak > loud);
    s.stage.sys.player_key(PlayerKey::Toggle);
    s.wait(500);
    assert!(s.stage.sys.track().unwrap().paused);
    s.stage.open(Id::Music, 0);
    s.wait(200);

    // Off and on again: the same card, the same place.
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    s.wait(200);
    assert!(s.stage.sys.track().is_none());
    let mut s = boot(&disk);
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    until(&mut s, "the place", |s| title(s) == "Low Tide");
    assert!(s.stage.sys.track().unwrap().paused);

    // Another card is another music.
    s.helpers.insert(&mut s.stage.sys, Some(Card::empty())).unwrap();
    s.wait(500);
    assert!(s.stage.sys.track().is_none());
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// A song of the library goes into a new playlist, and the one that plays into
/// the same: by keys, and by touch.
#[test]
fn songs_go_into_a_playlist() {
    let mut s = boot(&Disk::new());
    until(&mut s, "the songs", |s| s.stage.sys.shelf(Shelf::Songs).is_some_and(|n| n > 1));
    play(&mut s, "open library; wait 300; key menu; wait 100");
    assert!(!s.stage.says("Add to a playlist"), "an album is no song");
    play(&mut s, "key back; tap 200 303; wait 200; key down; key down; key enter; wait 500; key down; wait 300");
    let second = s.stage.sys.shelf_row(Shelf::Songs, 1).unwrap().title;
    play(&mut s, "press sym p; wait 500");
    assert_eq!(s.stage.shell.screen(), Id::ToPlaylist);
    let lists = s.stage.sys.shelf(Shelf::Playlists).unwrap_or(0);
    play(&mut s, "key enter; wait 1000");
    assert_eq!(s.stage.shell.screen(), Id::Library);
    assert!(s.stage.says("Playlist 1: Song added"));

    s.stage.sys.play_shelf(Shelf::Songs, 0, false);
    until(&mut s, "a song", |s| s.stage.sys.track().is_some_and(|t| !t.artist.is_empty()));
    let first = s.stage.sys.track().unwrap().title;
    play(&mut s, "open music; wait 300; press sym p; wait 1000");
    assert_eq!(s.stage.sys.shelf(Shelf::Playlists), Some(lists + 1));
    let row = |s: &Sim<Real>, i| s.stage.sys.shelf_row(Shelf::Playlists, i).is_some_and(|r| &*r.title == "Playlist 1");
    let at = (0..=lists).find(|i| row(&s, *i)).unwrap();
    play(&mut s, &format!("tap 100 {}; wait 1000", 24 + 24 * (at + 1) + 12));
    assert_eq!(s.stage.shell.screen(), Id::Music);
    assert!(s.stage.says("Playlist 1: Song added"));

    s.stage.sys.play_shelf(Shelf::Playlists, at, false);
    until(&mut s, "the playlist", |s| title(s) == second.as_str());
    assert_eq!(s.stage.sys.track().unwrap().of, 2);
    until(&mut s, "its second song", |s| s.stage.sys.queued(1).is_some());
    assert_eq!(s.stage.sys.queued(1).unwrap().as_str(), first.as_str());
}

/// Twice as fast by keys, and at its own speed again by touch.
#[test]
fn a_song_at_another_speed() {
    let mut s = boot(&Disk::new());
    until(&mut s, "the songs", |s| s.stage.sys.shelf(Shelf::Songs).is_some_and(|n| n > 1));
    s.stage.sys.play_shelf(Shelf::Songs, 0, false);
    until(&mut s, "a song", |s| s.stage.sys.track().is_some_and(|t| !t.paused && t.at > 0));
    play(&mut s, "open music; wait 300; press sym v; wait 200");
    assert!(s.stage.says("0.75×") && !s.stage.says("2.5×"));
    play(&mut s, "key down; key down; key down; key down; key enter; wait 1000");
    assert!(s.stage.says("2×") && !s.stage.says("1.5×"));
    let at = |s: &Sim<Real>| s.stage.sys.track().unwrap().at;
    let from = at(&s);
    s.wait(3000);
    assert!((5..=7).contains(&(at(&s) - from)), "{} s in 3", at(&s) - from);
    // The fourth of eight rows.
    play(&mut s, "key menu; wait 200; tap 60 110; wait 200; tap 120 176; wait 1000");
    assert_eq!(s.stage.sys.speed(), 100);
    assert!(!s.stage.says("2×") && !s.stage.says("1×"));
}

/// The words of a song stand beside it on the card. They are followed while it
/// plays, and turned by hand if they have no times.
#[test]
fn the_words_of_a_song() {
    let mut card = Card::sample();
    let times: String = (0..40).map(|i| format!("[00:{:02}.{}0]verse {i}a\n", i / 4, i % 4 * 2)).collect();
    hand_sim::card::put(&mut card, "/Music/Pier/01 Fog Bell.lrc", times.as_bytes()).unwrap();
    let plain: String = (0..40).map(|i| format!("plain {i}a\n")).collect();
    hand_sim::card::put(&mut card, "/Music/Pier/02 Low Tide.lrc", plain.as_bytes()).unwrap();
    let mut s = boot(&Disk::new());
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    until(&mut s, "the songs", |s| s.stage.sys.shelf(Shelf::Songs) == Some(2));
    s.stage.sys.play_shelf(Shelf::Albums, 0, false);
    until(&mut s, "the song", |s| title(s) == "Fog Bell");
    play(&mut s, "open music; wait 100; press sym l; wait 500");
    assert_eq!(s.stage.shell.screen(), Id::Lyrics);
    // The page begins with the line that is sung.
    let first = |s: &mut Sim<Real>| (0..40).find(|i| s.stage.says(&format!("verse {i}a"))).unwrap();
    let begun = first(&mut s);
    assert!(begun < 8 && s.stage.says(&format!("verse {}a", begun + 13)), "{begun}");
    // It turns by itself when its last line is sung, and not before.
    s.wait(1500);
    assert_eq!(first(&mut s), begun);
    s.wait(2000);
    assert_eq!(first(&mut s), begun + 13);
    // Back to the beginning of the song.
    s.stage.sys.player_key(PlayerKey::Seek(0));
    s.wait(500);
    assert!(first(&mut s) < 4);

    // Space is pause here too.
    play(&mut s, "press space; wait 300");
    assert!(s.stage.sys.track().unwrap().paused);
    s.stage.sys.player_key(PlayerKey::Next);
    until(&mut s, "the next song", |s| title(s) == "Low Tide");
    s.wait(500);
    assert!(s.stage.says("plain 0a") && s.stage.says("plain 13a") && !s.stage.says("plain 14a"));
    for (turn, first) in [("key down", 14), ("tap 200 150", 28), ("key right", 28), ("tap 30 150", 14), ("key up", 0)] {
        play(&mut s, &format!("{turn}; wait 300"));
        assert!(s.stage.says(&format!("plain {first}a")), "{turn}");
        assert!(first == 0 || !s.stage.says(&format!("plain {}a", first - 1)), "{turn}");
    }
}

/// What no decoder is there for is not among the music. Opened from Files it
/// says so, and no other song of the folder plays in its place.
#[test]
fn a_song_of_an_unknown_kind_says_so() {
    let mut card = Card::sample();
    hand_sim::card::put(&mut card, "/Music/Pier/Old Phone.m4a", b"\0\0\0\x20ftypM4A \0\0\0\0").unwrap();
    let mut s = boot(&Disk::new());
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    until(&mut s, "the songs", |s| s.stage.sys.shelf(Shelf::Songs).is_some());
    s.wait(1000);
    for i in 0..s.stage.sys.shelf(Shelf::Songs).unwrap() {
        until(&mut s, "a song", |s| s.stage.sys.shelf_row(Shelf::Songs, i).is_some());
        assert_ne!(s.stage.sys.shelf_row(Shelf::Songs, i).unwrap().title.as_str(), "Old Phone");
    }
    play(&mut s, "open files; wait 300");
    for name in ["Music", "Pier", "Old Phone"] {
        let names: Vec<_> = (0..).map_while(|i| s.stage.sys.file(i)).map(|f| f.name.to_string()).collect();
        let i = names.iter().position(|n| n.contains(name)).unwrap();
        if name == "Old Phone" {
            (0..i).for_each(|_| play(&mut s, "key down"));
            play(&mut s, "key enter; wait 300");
        } else {
            s.stage.sys.enter_folder(i);
            s.wait(300);
        }
    }
    assert_eq!(s.stage.shell.screen(), Id::Music);
    s.wait(1000);
    let t = s.stage.sys.track().unwrap();
    assert!(t.title.as_str() == "Old Phone" && t.paused, "{t:?}");
    assert!(s.stage.says("This kind of file cannot be played"));
}

/// Files and recordings play from their own screens, by keys alone.
#[test]
fn files_and_recordings_play_from_their_screens() {
    let mut s = boot(&Disk::new());
    play(&mut s, "open files; wait 300");
    let row = |s: &Sim<Real>, name: &str| {
        let names: Vec<_> = (0..).map_while(|i| s.stage.sys.file(i)).map(|f| f.name.to_string()).collect();
        names.iter().position(|n| n.contains(name)).unwrap_or_else(|| panic!("no {name}: {names:?}"))
    };
    for name in ["Music", "Pier"] {
        let i = row(&s, name);
        s.stage.sys.enter_folder(i);
        s.wait(300);
    }
    // The second of the folder, to which the first belongs.
    assert_eq!(row(&s, "Low Tide"), 1);
    play(&mut s, "key down; key enter");
    assert_eq!(s.stage.shell.screen(), Id::Music);
    until(&mut s, "the file", |s| title(s) == "Low Tide");
    let t = s.stage.sys.track().unwrap();
    assert_eq!((t.place, t.of, t.paused), (2, 2, false));

    // A recording plays alone, and is not taken for music.
    s.stage.sys.record();
    s.wait(3000);
    // The music waits meanwhile, and whoever wants it hears why.
    assert!(title(&s) == "Low Tide" && s.stage.sys.track().unwrap().paused);
    s.stage.sys.player_key(PlayerKey::Toggle);
    assert_eq!(s.stage.sys.music_trouble().map(|t| t.0), Some(MusicFault::Records));
    s.stage.sys.stop_recording();
    s.wait(300);
    s.stage.sys.player_key(PlayerKey::Toggle);
    let at = s.stage.sys.track().unwrap().at;
    until(&mut s, "the same song to go on", |s| s.stage.sys.track().is_some_and(|t| t.at > at));
    assert_eq!(title(&s), "Low Tide");
    s.wait(300);
    play(&mut s, "open recorder; wait 300; key enter");
    assert_eq!(s.stage.shell.screen(), Id::Music);
    until(&mut s, "the recording", |s| s.stage.sys.track().is_some_and(|t| t.of == 1));
    let t = s.stage.sys.track().unwrap();
    assert!(!t.paused && (2..=4).contains(&t.length), "{t:?}");

    // What is inside the device is not music.
    s.stage.sys.use_card(false);
    assert!(!s.stage.sys.play_file(0));
}

/// The text of the note that is open.
fn note(s: &mut Sim<Real>) -> String {
    let id = s.stage.sys.note(0).unwrap().id;
    s.stage.sys.note_text(id).unwrap().text().to_string()
}

/// A recording is begun, ended and heard from the note that it belongs to, by
/// keys and by touch, and is there after a restart.
#[test]
fn a_recording_belongs_to_a_note() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    play(&mut s, "open notes; tap 20 303; wait 100; press sym r; wait 200");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    let file = s.stage.sys.recording().unwrap().file;
    assert_eq!(note(&mut s), format!("Voice note 24 Dec 10:41\n[{file}]\n"));
    // One writes on meanwhile, and goes elsewhere and back.
    play(&mut s, "type by the pier; wait 2500; open calendar; wait 500; open notes; key enter; wait 100");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    assert!(s.stage.sys.recording().is_some());
    play(&mut s, "tap 215 303; wait 300");
    assert_eq!(s.stage.sys.recording(), None);
    assert_eq!(note(&mut s), format!("Voice note 24 Dec 10:41\n[{file}]\nby the pier"));

    // The second one comes below the line of the caret, and breaks none.
    play(&mut s, "key left; key left; press sym r; wait 1500; press sym r; wait 300");
    assert_eq!(s.stage.sys.recording(), None);
    let text = note(&mut s);
    let second = text.lines().nth(3).unwrap().trim_matches(['[', ']']).to_string();
    assert_eq!(text, format!("Voice note 24 Dec 10:41\n[{file}]\nby the pier\n[{second}]\n"));
    assert!(second != file.as_str() && second.ends_with(".flac"), "{second}");

    // One taps on a line and then on Play.
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    s.wait(3000);
    let mut s = boot(&disk);
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    play(&mut s, "open notes; wait 300; key enter; tap 60 62; wait 100; tap 215 303");
    assert_eq!(s.stage.shell.screen(), Id::Music);
    until(&mut s, "the recording", |s| file.starts_with(&title(s)) && !title(s).is_empty());
    let t = s.stage.sys.track().unwrap();
    assert!(!t.paused && t.of == 1 && (2..=5).contains(&t.length), "{t:?}");
    // Or goes there by keys.
    play(&mut s, "key back; key down; key down; press sym l; wait 500");
    until(&mut s, "the second", |s| second.starts_with(&title(s)));
    assert_eq!(note(&mut s), text);

    // One that was deleted plays no other.
    while s.stage.sys.takes() == 0 {
        s.stage.sys.look_for_takes();
        s.wait(200);
    }
    while s.stage.sys.takes() > 0 {
        s.stage.sys.trash_take(0);
        s.wait(200);
    }
    play(&mut s, "key back; press sym l; wait 500");
    assert!(s.stage.says("The file is no longer on the card"));
}

/// A lecture that the recorder records already gets its line too, in a full
/// note nothing is recorded, and a private one asks before.
#[test]
fn a_note_takes_a_recording_in_and_asks_if_it_is_private() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    s.stage.sys.record();
    play(&mut s, "wait 300; open notes; tap 20 303; type Lecture; press sym r; wait 200");
    let file = s.stage.sys.recording().unwrap().file;
    assert_eq!(note(&mut s), format!("Lecture\n[{file}]\n"));
    play(&mut s, "press sym r; wait 300");
    assert_eq!(s.stage.sys.recording(), None);

    // As much as can be typed can also be stored.
    let id = s.stage.sys.add_note();
    let t = s.stage.sys.note_text(id).unwrap();
    while t.splice(0..0, "full ") {}
    while t.splice(0..0, "x") {}
    let full = t.text().len();
    assert!(full > 32 << 10, "{full}");
    s.stage.open(Id::NoteEdit, id);
    play(&mut s, "press sym r; wait 300");
    assert_eq!(s.stage.sys.recording(), None);
    assert!(s.stage.says("No room for more text"));
    s.wait(5000);
    let mut s = boot(&disk);
    assert_eq!(s.stage.sys.note_text(id).unwrap().text().len(), full);

    let id = s.stage.sys.add_note();
    s.stage.sys.note_text(id).unwrap().splice(0..0, "Diary");
    assert!(s.stage.sys.set_private(Record::Note, id, true));
    s.stage.open(Id::NoteEdit, id);
    play(&mut s, "press sym r; wait 300");
    assert_eq!(s.stage.sys.recording(), None);
    assert!(s.stage.says("Whoever has the card can"));
    play(&mut s, "key right; key enter; wait 300");
    let file = s.stage.sys.recording().unwrap().file;
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), format!("Diary\n[{file}]\n"));
}

#[test]
fn the_library_is_there_from_the_first_look_on() {
    let mut s = boot(&Disk::new());
    assert!(s.stage.sys.has(Part::Music));
    play(&mut s, "open library");
    until(&mut s, "the library", |s| s.stage.sys.shelf(Shelf::Albums) == Some(1));
    // The rows are there while the old files are still being tidied up.
    until(&mut s, "the end", |s| s.stage.sys.collection() == Collection::Ready);
    // To the album's songs by its menu, and from the second on.
    s.wait(300);
    s.stage.keys(&[Key::Command('O')]);
    s.wait(300);
    assert_eq!(s.stage.shell.screen(), Id::Shelf);
    let songs = s.stage.sys.shelf_row(Shelf::Albums, 0);
    assert_eq!(songs, None, "the other list is looked at now");
    s.stage.open(Id::Library, 0);
    until(&mut s, "the row", |s| s.stage.sys.shelf_row(Shelf::Albums, 0).is_some());
    let songs = s.stage.sys.shelf_row(Shelf::Albums, 0).unwrap().opens.unwrap();
    s.stage.keys(&[Key::Command('O')]);
    until(&mut s, "the songs", |s| s.stage.sys.shelf_row(songs, 1).is_some());
    assert_eq!(s.stage.sys.shelf_name(songs).as_str(), "Pier");
    s.stage.keys(&[Key::Down, Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::Music);
    until(&mut s, "the second song", |s| title(s) == "Low Tide");

    // Without a card there is nothing to look for.
    s.helpers.eject(&mut s.stage.sys);
    s.wait(200);
    assert_eq!(s.stage.sys.collection(), Collection::NoCard);
}

/// The settings are there before the player: it must hear of the volume too.
#[test]
fn the_volume_is_there_after_a_restart() {
    let disk = Disk::new();
    let mut s = boot(&disk);
    s.stage.sys.set_level(Level::Volume, 0);
    s.stage.sys.keep();
    let mut s = boot(&disk);
    assert_eq!(s.stage.sys.level(Level::Volume), 0);
    play(&mut s, "open files");
    s.stage.sys.find_music(true);
    until(&mut s, "albums", |s| s.stage.sys.shelf(Shelf::Albums) == Some(1));
    s.stage.sys.play_shelf(Shelf::Albums, 0, false);
    until(&mut s, "a song", |s| s.stage.sys.track().is_some_and(|t| t.at > 0));
    assert_eq!(s.helpers.jukebox.peak, 0);
    s.stage.sys.set_level(Level::Volume, 60);
    s.wait(1000);
    assert!(s.helpers.jukebox.peak > 0);
}
