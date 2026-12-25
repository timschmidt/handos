//! `cargo xtask <command>`: everything a developer runs.
mod gate;
mod maps;

const HELP: &str = "\
cargo xtask gate                      every check a change must pass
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
";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.split_first() {
        Some((&"gate", [])) => gate::run(),
        Some((&"maps", rest)) => maps::run(rest),
        None | Some((&"help", _)) => {
            print!("{HELP}");
            Ok(())
        }
        _ => anyhow::bail!("unknown command\n\n{HELP}"),
    }
}
