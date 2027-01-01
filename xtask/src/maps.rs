//! `cargo xtask maps`: OpenStreetMap extracts and PMTiles to `.hmap` files, a
//! viewer, and a server for the local network.
mod build;
mod cut;
mod font;
mod local;
mod nodes;
mod osm;
mod pm;
mod raster;
mod sea;
mod serve;
mod thin;
mod view;

use anyhow::{Context, bail};
use hand_map::format::LatLon;

/// Value of `--name` in `args`, if given.
fn option<'a>(args: &[&'a str], name: &str) -> anyhow::Result<Option<&'a str>> {
    match args.iter().position(|a| *a == name) {
        Some(i) => Ok(Some(args.get(i + 1).copied().with_context(|| format!("{name} needs a value"))?)),
        None => Ok(None),
    }
}

fn numbers<const N: usize>(text: &str) -> anyhow::Result<[f64; N]> {
    let v: Vec<f64> = text
        .split(',')
        .map(|n| n.trim().parse())
        .collect::<Result<_, _>>()
        .with_context(|| format!("not numbers: {text}"))?;
    v.try_into().ok().with_context(|| format!("expected {N} numbers: {text}"))
}

/// Longitude and latitude in degrees to Web Mercator, 0..1 from the
/// north-west corner of the world.
fn project(lon: f64, lat: f64) -> (f64, f64) {
    let s = lat.clamp(-85.0511, 85.0511).to_radians().sin();
    (lon / 360.0 + 0.5, 0.5 - ((1.0 + s) / (1.0 - s)).ln() / (4.0 * std::f64::consts::PI))
}

/// Longitude and latitude in degrees of a point that [`project`] gave.
fn unproject((x, y): (f64, f64)) -> (f64, f64) {
    ((x - 0.5) * 360.0, ((0.5 - y) * 2.0 * std::f64::consts::PI).sinh().atan().to_degrees())
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["build", input, output, rest @ ..] => {
            let bbox = option(rest, "--bbox")?.map(numbers::<4>).transpose()?;
            build::build(input, output.as_ref(), bbox, option(rest, "--title")?)
        }
        ["regions", rest @ ..] => local::print_regions(rest),
        ["get", rest @ ..] => local::get(rest),
        ["send", rest @ ..] => local::send(rest),
        ["serve", folder, rest @ ..] => {
            serve::serve(folder.as_ref(), option(rest, "--port")?.map_or(Ok(8042), str::parse).context("--port")?)
        }
        ["list", folder] => serve::print_list(folder.as_ref()),
        ["info", file] => view::info(file.as_ref(), false),
        ["info", file, "--detail"] => view::info(file.as_ref(), true),
        ["time", file, rest @ ..] => {
            view::time(file.as_ref(), option(rest, "--tiles")?.map_or(Ok(40), str::parse).context("--tiles")?)
        }
        ["find", file, text @ ..] if !text.is_empty() => view::find(file.as_ref(), &text.join(" ")),
        ["draw", file, output, rest @ ..] => {
            let [lat, lon] = numbers(option(rest, "--at")?.context("--at LAT,LON is needed")?)?;
            let zoom = option(rest, "--zoom")?.context("--zoom is needed")?.parse()?;
            let (w, h) = option(rest, "--size")?.unwrap_or("240x264").split_once('x').context("--size WxH")?;
            let e7 = |v: f64| (v * 1e7).round() as i32;
            let view = view::View {
                at: LatLon { lat: e7(lat), lon: e7(lon) },
                zoom,
                size: (w.parse()?, h.parse()?),
                labels: !rest.contains(&"--no-labels"),
                frame: !rest.contains(&"--no-frame"),
            };
            view::draw(file.as_ref(), output.as_ref(), &view)
        }
        _ => bail!("see cargo xtask help"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection() {
        assert_eq!(project(0.0, 0.0), (0.5, 0.5));
        let (x, y) = project(-180.0, 85.0511);
        assert!(x == 0.0 && y.abs() < 1e-6);
    }
}
