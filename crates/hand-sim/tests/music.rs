//! The music on the simulator's card, through the screens and the real player.

use hand_apps::Id;
use hand_apps::services::{Device, Level, Player, PlayerKey};
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};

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
    until(&mut s, "albums", |s| s.stage.sys.albums() == 1);
    until(&mut s, "an album", |s| s.stage.sys.album(0).is_some());
    let a = s.stage.sys.album(0).unwrap();
    assert_eq!((a.title.as_str(), a.artist.as_str(), a.tracks), ("Pier", "The Simulator", 2));

    s.stage.sys.play_album(0, false);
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
