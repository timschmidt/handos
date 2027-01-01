//! Maps as single pictures (`…/{z}/{x}/{y}.png`), and what may be fetched
//! from whom.
//!
//! `tile.openstreetmap.org` is run by volunteers for people who look at a map.
//! Its rules (operations.osmfoundation.org/policies/tiles, read 2026-12-25)
//! forbid fetching in bulk, ahead, or for use without a network, and ask for
//! an honest user agent, https and a cache of at least seven days. This is
//! fixed here and does not depend on any setting: [`check`] stands in front of
//! every request of [`Client`](crate::http::Client), also after a redirect.

use crate::Error;
use crate::url::{MAX, Text, Url};

/// Why something is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// To keep it: regions, updates, lists.
    Keep,
    /// One tile that is on the screen now. Only [`request`] makes this.
    Look(Look),
}

/// Proof that a tile is being looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look(());

const VOLUNTEERS: &str = "openstreetmap.org";

/// Whether the host serves OpenStreetMap's own tiles: `tile`, and the older
/// `a.tile` and so on, which lead to the same servers.
fn is_volunteers(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let Some(at) = host.len().checked_sub(VOLUNTEERS.len()) else { return false };
    let Some((front, end)) = host.split_at_checked(at) else { return false };
    end.eq_ignore_ascii_case(VOLUNTEERS)
        && front.strip_suffix('.').is_some_and(|f| f.rsplit('.').next().is_some_and(|l| l.eq_ignore_ascii_case("tile")))
}

/// Refuses what the provider forbids.
pub fn check(url: &Url<'_>, purpose: Purpose) -> Result<(), Error> {
    let fine = !is_volunteers(url.host) || (url.https && matches!(purpose, Purpose::Look(_)));
    if fine { Ok(()) } else { Err(Error::Forbidden) }
}

/// Whether tiles of this source may be kept for use without a network.
/// `allowed` is what the owner says about the provider's terms; for
/// OpenStreetMap's own server it does not count.
pub fn may_keep(template: &str, allowed: bool) -> bool {
    // What is not understood is not allowed: the name could be hidden in it.
    let Some((_, rest)) = template.split_once("://") else { return false };
    let place = rest.split(['/', '?', '#']).next().filter(|p| !p.contains(['@', '\\']));
    let Some(host) = place.and_then(|p| p.split(':').next()).filter(|h| !h.is_empty()) else { return false };
    // A place holder in the host, as in `{s}.tile.…`, is the end of a name.
    allowed && !is_volunteers(host)
}

/// The part of the map on the screen, in tiles of one zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub zoom: u8,
    /// First and last column and row.
    pub x: (u32, u32),
    pub y: (u32, u32),
}

/// A screen of 240 × 320 touches at most 2 × 3 tiles of 256 pixels; more is
/// not a view but a download.
const MOST: u32 = 4;

/// The address of one tile from a template with `{z}`, `{x}` and `{y}`, and
/// the purpose to fetch it with. Only for a tile of the view or right beside
/// it, where the map may be dragged to next.
pub fn request(template: &str, view: &View, x: u32, y: u32) -> Result<(Text<MAX>, Purpose), Error> {
    let near = |v: u32, (a, b): (u32, u32)| {
        b.checked_sub(a).is_some_and(|n| n < MOST) && v >= a.saturating_sub(1) && v <= b.saturating_add(1)
    };
    let side = 1u32.checked_shl(view.zoom.into()).filter(|_| view.zoom <= 24).ok_or(Error::Address)?;
    if x >= side || y >= side || !near(x, view.x) || !near(y, view.y) {
        return Err(Error::Forbidden);
    }
    let mut out = Text::new();
    let mut rest = template;
    let mut found = 0;
    while let Some(at) = rest.find('{') {
        use core::fmt::Write;
        let (before, hole) = rest.split_at(at);
        let (n, bit) = match hole.get(..3) {
            Some("{z}") => (view.zoom.into(), 1),
            Some("{x}") => (x, 2),
            Some("{y}") => (y, 4),
            _ => return Err(Error::Address),
        };
        found |= bit;
        write!(out, "{before}{n}").map_err(|_| Error::Address)?;
        rest = &hole[3..];
    }
    out.push(rest).filter(|()| found == 7).ok_or(Error::Address)?;
    Url::parse(out.as_str())?;
    Ok((out, Purpose::Look(Look(()))))
}

/// For how long a tile is taken from the cache: as the server says, but never
/// less than a week. Its own days are often hours, and nobody here minds a new
/// bench that comes some days later.
pub fn keep_for(max_age: Option<u32>) -> u32 {
    max_age.unwrap_or(0).max(7 * 24 * 3600)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OSM: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
    const VIEW: View = View { zoom: 12, x: (2200, 2201), y: (1400, 1402) };

    #[test]
    fn openstreetmap_is_only_for_looking() {
        let (url, look) = request(OSM, &VIEW, 2200, 1401).unwrap();
        assert_eq!(url.as_str(), "https://tile.openstreetmap.org/12/2200/1401.png");
        let url = Url::parse(url.as_str()).unwrap();
        assert_eq!(check(&url, look), Ok(()));
        assert_eq!(check(&url, Purpose::Keep), Err(Error::Forbidden));
        for host in ["a.tile.openstreetmap.org", "TILE.OpenStreetMap.org", "tile.openstreetmap.org."] {
            let text = std::format!("https://{host}:8443/list");
            assert_eq!(check(&Url::parse(&text).unwrap(), Purpose::Keep), Err(Error::Forbidden), "{host}");
        }
        // Without encryption not even that.
        let plain = Url::parse("http://tile.openstreetmap.org/1/1/1.png").unwrap();
        assert_eq!(check(&plain, look), Err(Error::Forbidden));
        for host in ["maps.example.org", "tile.example.org", "www.openstreetmap.org", "nottile.openstreetmap.org"] {
            let text = std::format!("https://{host}/list");
            assert_eq!(check(&Url::parse(&text).unwrap(), Purpose::Keep), Ok(()), "{host}");
        }
        assert!(!may_keep(OSM, true) && !may_keep("https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png", true));
        assert!(may_keep("https://maps.example.org/{z}/{x}/{y}.png", true));
        assert!(!may_keep("https://maps.example.org/{z}/{x}/{y}.png", false));
        // Not understood is not allowed.
        for hidden in ["tile.openstreetmap.org/{z}/{x}/{y}.png", "https:///{z}/{x}/{y}.png", ""] {
            assert!(!may_keep(hidden, true), "{hidden}");
        }
        for hidden in ["https://me@tile.openstreetmap.org/{z}", "https://tile.openstreetmap.org\\@x.org/{z}"] {
            assert!(!may_keep(hidden, true), "{hidden}");
        }
    }

    #[test]
    fn only_what_is_on_the_screen() {
        // One beside the view is fine, two are not.
        assert!(request(OSM, &VIEW, 2199, 1403).is_ok());
        for (x, y) in [(2198, 1400), (2203, 1400), (2200, 1398), (2200, 1404), (4096, 1400)] {
            assert_eq!(request(OSM, &VIEW, x, y).unwrap_err(), Error::Forbidden);
        }
        // Nobody sees a whole town at once.
        let wide = View { x: (2000, 2400), ..VIEW };
        assert_eq!(request(OSM, &wide, 2200, 1401).unwrap_err(), Error::Forbidden);
        for bad in ["https://a/{z}/{x}.png", "https://a/{z}/{x}/{y}/{key}", "https://a/{z}/{x}/{", "x{z}{x}{y}"] {
            assert_eq!(request(bad, &VIEW, 2200, 1401).unwrap_err(), Error::Address, "{bad}");
        }
        for (says, want) in [(None, 604_800), (Some(19_502), 604_800), (Some(1_000_000), 1_000_000)] {
            assert_eq!(keep_for(says), want);
        }
    }
}
