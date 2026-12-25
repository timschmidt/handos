//! `cargo xtask maps`: OpenStreetMap extracts to `.hmap` files, and a viewer.
mod build;
mod osm;
mod view;

use anyhow::{Context, bail};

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

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["build", input, output, rest @ ..] => {
            let bbox = option(rest, "--bbox")?.map(numbers::<4>).transpose()?;
            build::build(input.as_ref(), output.as_ref(), bbox, option(rest, "--title")?)
        }
        ["info", file] => view::info(file.as_ref()),
        ["find", file, text @ ..] if !text.is_empty() => view::find(file.as_ref(), &text.join(" ")),
        ["draw", file, output, rest @ ..] => {
            let [lat, lon] = numbers(option(rest, "--at")?.context("--at LAT,LON is needed")?)?;
            let zoom = option(rest, "--zoom")?.context("--zoom is needed")?.parse()?;
            let (w, h) = option(rest, "--size")?.unwrap_or("240x264").split_once('x').context("--size WxH")?;
            view::draw(file.as_ref(), output.as_ref(), (lat, lon), zoom, (w.parse()?, h.parse()?))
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
