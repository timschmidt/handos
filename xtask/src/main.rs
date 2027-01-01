//! `cargo xtask <command>`: everything a developer runs.
mod coverage;
mod cuts;
mod flash;
mod gate;
mod install_page;
mod licences;
mod maps;
mod reference;
mod release;
mod samples;
mod sign;
mod site;
mod soak;
mod web;
mod words;
mod zones;

const HELP: &str = "\
cargo xtask gate [STEP...] [--jobs N] every check a change must pass, or only these steps
cargo xtask gate list                 the names of the steps
cargo xtask soak [MINUTES] [TARGET...] [--seed N] [--jobs N]
                                      random input for all that reads outside data
cargo xtask soak --go-on [--jobs N]   goes on with the last one after a stop
cargo xtask cuts [COUNT] [STORE...] [--seed N] [--jobs N]
                                      at least COUNT power cuts (10,000) in everything that
                                      is stored; `cuts list` names the stores
cargo xtask coverage [CRATE...] [--jobs N]
                                      what no test on the PC has run
cargo xtask flash compare BEFORE.bin AFTER.bin
                                      whether two copies of a whole flash hold the same
cargo xtask maps get REGION... [--new] [--in FOLDER]
                                      download regions such as michigan from Geofabrik into
                                      the folder maps, which git ignores, and make map
                                      files of them
cargo xtask maps regions [TEXT]       the names of all regions, or of some
cargo xtask maps send REGION... [--card FOLDER] [--in FOLDER] [--port PORT] [--state DIR]
                                      copy their map files onto a card that is mounted
                                      here, or by USB onto the card in a paired device
cargo xtask maps build IN OUT.hmap [--bbox W,S,E,N] [--title TEXT]
                                      make a map file from an OpenStreetMap extract
                                      (.osm.pbf), or from a .pmtiles file or address
                                      with the Protomaps basemap
cargo xtask maps info FILE.hmap [--detail]
                                      what a map file holds
cargo xtask maps find FILE.hmap TEXT  search its names
cargo xtask maps draw FILE.hmap OUT.png --at LAT,LON --zoom Z [--size WxH]
                       [--no-labels] [--no-frame]
                                      draw it as the device does
cargo xtask maps time FILE.hmap [--tiles N]
                                      time the drawing of its N largest tiles
cargo xtask maps serve FOLDER [--port N]
                                      offer its .hmap and .pmtiles files to devices on
                                      the local network
cargo xtask maps list FOLDER          print the list of its files, for any other web server
cargo xtask licences [--check]        list the firmware's parts and their licences for the
                                      About screen (needs the device's compiler)
cargo xtask reference [--check]       make the reference for the device from docs/rune
cargo xtask reference examples [PAGE] run its examples with the real Rune (needs Rust 1.100)
cargo xtask reference rune            take the documentation of the standard functions
                                      out of Rune again (needs Rust 1.100)
cargo xtask samples [--check]         pack the apps in apps/ for the firmware
cargo xtask words                     bring the files of languages/ to the words of the source,
                                      and list what is not translated yet
cargo xtask words --check             only list it
cargo xtask words --tables FOLDER     the languages as the device reads them
cargo xtask install-page [--release FILE.hup]
                                      build the program of the page Install into target/site,
                                      with a release that is signed by the key in HANDOS_KEY
cargo xtask install-page --published DIR
                                      the same with the releases that site/release.json names,
                                      downloaded to DIR/TAG
cargo xtask install-page --test       try that page in Chromium against a simulated chip
cargo xtask release --key FILE --build N [--early] [--next-key PUBLIC]
                                      make the files of a release from a clean commit, signed,
                                      with its checksums and notes; publish nothing
cargo xtask release --draft           the same of any commit, with a key that is thrown away
cargo xtask release --tags            the releases that the website offers
cargo xtask site [--check [--whole]]  build the website into target/site; look for dead links
                                      and other mistakes, and for the programs of Try and Install
cargo xtask web [--without-rune]      HandOS for the browser, into target/site/try/pkg
                                      (Rune needs Rust 1.100)
cargo xtask web test [chromium|firefox] [--update]
                                      go through the page in a browser without a window, and
                                      compare it with crates/hand-web/golden (needs Node 22)
cargo xtask zones [--check]           make the list of places for the time zone page from
                                      this computer's tz database
cargo xtask sign new-key FILE         make the private key that signs updates, outside
                                      every git repository, and show the public one
cargo xtask sign public-key FILE      show the public key again
cargo xtask sign update OUT.hup [--firmware FW.bin] [--rune RUNE.bin]
                        --key FILE --build N --version TEXT
                                      make an update file from a firmware image, the file
                                      of tools/rune_image.py, or both
cargo xtask sign show FILE.hup KEY    check an update file with a public key
cargo xtask sign rune-place FILE.hup KEY OUT.bin
                                      its Rune image with the record of its signature, for
                                      tools/install.py --rune: a release starts no other
";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.split_first() {
        Some((&"cuts", rest)) => cuts::run(rest),
        Some((&"flash", rest)) => flash::run(rest),
        Some((&"gate", rest)) => gate::run(rest),
        Some((&"install-page", rest)) => install_page::run(rest),
        Some((&"site", rest)) => site::run(rest),
        Some((&"soak", rest)) => soak::run(rest),
        Some((&"coverage", rest)) => coverage::run(rest),
        Some((&"maps", rest)) => maps::run(rest),
        Some((&"licences", rest)) => licences::run(rest),
        Some((&"reference", rest)) => reference::run(rest),
        Some((&"samples", rest)) => samples::run(rest),
        Some((&"words", rest)) => words::run(rest),
        Some((&"release", rest)) => release::run(rest),
        Some((&"sign", rest)) => sign::run(rest),
        Some((&"web", rest)) => web::run_command(rest),
        Some((&"zones", rest)) => zones::run(rest),
        None | Some((&"help", _)) => {
            print!("{HELP}");
            Ok(())
        }
        _ => anyhow::bail!("unknown command\n\n{HELP}"),
    }
}
