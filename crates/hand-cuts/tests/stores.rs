//! Some power cuts in every store, in about a minute for all of them together. `cargo xtask cuts` makes many more.
use hand_cuts::ALL;

macro_rules! stores {
    ($($test:ident: $name:literal, $least:literal;)*) => {
        $(
            #[test]
            fn $test() {
                let e = ALL.iter().find(|e| e.name == $name).expect("a store of this name");
                let c = (e.run)(e.name, 1, $least);
                assert!(c.cuts >= $least, "{c:?}");
                println!("{}: {c:?}", $name);
            }
        )*

        #[test]
        fn none_is_forgotten() {
            let all: Vec<&str> = ALL.iter().map(|e| e.name).collect();
            assert_eq!(all, [$($name),*]);
        }
    };
}

stores! {
    records: "records", 4000;
    messages: "messages", 4000;
    settings: "settings", 4000;
    settings_of_games: "settings of games", 4000;
    settings_of_the_device: "settings of the device", 1500;
    hosts: "hosts", 1500;
    networks: "networks", 1500;
    tunnel: "tunnel", 1500;
    keyboards: "keyboards", 1500;
    apps_in_rune: "apps in Rune", 1500;
    lock: "lock", 1500;
    games: "games", 4000;
    computers: "computers", 300;
    updates: "updates", 10_000;
    last_words: "last words", 10_000;
    card_fat12: "card FAT12", 10_000;
    card_fat16: "card FAT16", 10_000;
    card_fat32: "card FAT32", 10_000;
    card_exfat: "card exFAT", 10_000;
    drafts: "drafts", 4000;
    places_and_tracks: "places and tracks", 1500;
}
