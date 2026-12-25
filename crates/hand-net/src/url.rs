//! Addresses: `https://host:port/path?query`. No user names, no fragments.

use crate::Error;

/// Longest address, also of a redirect.
pub const MAX: usize = 1024;
/// Longest name in the DNS.
const MAX_HOST: usize = 253;

/// An address in parts, borrowed from its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Url<'a> {
    pub https: bool,
    /// A name, or an IP address, one of version 6 in brackets.
    pub host: &'a str,
    pub port: u16,
    /// Path and query, from the first `/` on; empty stands for `/`.
    pub path: &'a str,
}

impl<'a> Url<'a> {
    pub fn parse(text: &'a str) -> Result<Self, Error> {
        Self::read(text).ok_or(Error::Address)
    }

    fn read(text: &'a str) -> Option<Self> {
        // Anything else belongs percent-encoded, and a line break would let an
        // address write its own headers.
        if text.len() > MAX || !text.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let text = text.split('#').next()?;
        let (scheme, rest) = text.split_once("://")?;
        let https = if scheme.eq_ignore_ascii_case("https") {
            true
        } else if scheme.eq_ignore_ascii_case("http") {
            false
        } else {
            return None;
        };
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(end);
        // `https://known.org@evil.org/` looks like something it is not. And
        // `?` without a path is so rare that it is not worth a copy.
        if place.contains(['@', '\\']) || path.starts_with('?') {
            return None;
        }
        // The colons of a version 6 address stand in brackets.
        let (host, port) = match place.rfind(']') {
            Some(i) => (place.get(..=i)?, place.get(i + 1..)?),
            None => place.split_at(place.find(':').unwrap_or(place.len())),
        };
        let port = match port.strip_prefix(':') {
            Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok().filter(|p| *p != 0)?,
            Some(_) => return None,
            None if !port.is_empty() => return None,
            None if https => 443,
            None => 80,
        };
        let good = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
        let named = !host.is_empty() && host.len() <= MAX_HOST && host.bytes().all(good) && !host.starts_with('.');
        let six = |h: &str| h.parse::<core::net::Ipv6Addr>().is_ok();
        let numbered = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).is_some_and(six);
        (named || numbered).then_some(Self { https, host, port, path })
    }

    /// The host if it is an IP address.
    pub fn ip(&self) -> Option<core::net::IpAddr> {
        self.host.trim_start_matches('[').trim_end_matches(']').parse().ok()
    }

    /// Whether the port is the usual one, which is then left out.
    pub fn usual_port(&self) -> bool {
        self.port == if self.https { 443 } else { 80 }
    }

    /// Same place, so that a connection can be used again.
    pub fn same_server(&self, other: &Url<'_>) -> bool {
        self.https == other.https && self.port == other.port && self.host.eq_ignore_ascii_case(other.host)
    }
}

/// Text of a fixed size, for addresses that are put together.
#[derive(Clone, Copy)]
pub struct Text<const N: usize> {
    len: usize,
    b: [u8; N],
}

impl<const N: usize> Text<N> {
    pub const fn new() -> Self {
        Self { len: 0, b: [0; N] }
    }

    pub fn of(text: &str) -> Option<Self> {
        let mut t = Self::new();
        t.push(text)?;
        Some(t)
    }

    /// `None`, and nothing added, if it does not fit.
    pub fn push(&mut self, text: &str) -> Option<()> {
        let end = self.len.checked_add(text.len())?;
        self.b.get_mut(self.len..end)?.copy_from_slice(text.as_bytes());
        self.len = end;
        Some(())
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> core::fmt::Write for Text<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.push(s).ok_or(core::fmt::Error)
    }
}

impl<const N: usize> core::fmt::Debug for Text<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> PartialEq for Text<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl<const N: usize> Eq for Text<N> {}

/// Appends `text` as a part of a path: everything unusual percent-encoded.
pub fn push_segment<const N: usize>(out: &mut Text<N>, text: &str) -> Option<()> {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(core::str::from_utf8(&[b]).ok()?)?;
        } else {
            let digit = |d: u8| char::from_digit(u32::from(d), 16).map(|c| c.to_ascii_uppercase());
            let mut hex = [b'%', 0, 0];
            (hex[1], hex[2]) = (digit(b >> 4)? as u8, digit(b & 15)? as u8);
            out.push(core::str::from_utf8(&hex).ok()?)?;
        }
    }
    Some(())
}

/// Where `location` leads from the page `from`: a full address, `//host/…`,
/// `/path`, `?query` or a path beside the present one.
pub fn join(from: &Url<'_>, location: &str) -> Result<Text<MAX>, Error> {
    use core::fmt::Write;
    let location = location.split('#').next().unwrap_or_default();
    let mut out = Text::new();
    let scheme = if from.https { "https" } else { "http" };
    let full = location.split_once("://").is_some_and(|(s, _)| s.bytes().all(|b| b.is_ascii_alphabetic()));
    let path = from.path.split('?').next().unwrap_or_default();
    let done = if full {
        out.push(location)
    } else if location.starts_with("//") {
        out.push(scheme).and_then(|()| out.push(":")).and_then(|()| out.push(location))
    } else {
        let folder = &path[..path.rfind('/').map_or(0, |i| i + 1)];
        let (keep, slash) = match location.as_bytes().first() {
            Some(b'/') => ("", ""),
            Some(b'?') => (path, if path.is_empty() { "/" } else { "" }),
            _ => (folder, if folder.is_empty() { "/" } else { "" }),
        };
        write!(out, "{scheme}://{}:{}{keep}{slash}{location}", from.host, from.port).ok()
    };
    done.ok_or(Error::Address)?;
    Url::parse(out.as_str())?;
    Ok(out)
}

/// Whether an address belongs to a network nearby: only there is http
/// without encryption accepted.
pub fn is_nearby(ip: core::net::IpAddr) -> bool {
    use core::net::IpAddr;
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts() {
        let p = |t| Url::parse(t).map(|u| (u.https, u.host, u.port, u.path));
        assert_eq!(p("https://example.org"), Ok((true, "example.org", 443, "")));
        assert_eq!(p("HTTP://10.0.0.2:8042/a%20b.hmap?x=1#top"), Ok((false, "10.0.0.2", 8042, "/a%20b.hmap?x=1")));
        assert_eq!(p("https://[fd00::1]:8443/"), Ok((true, "[fd00::1]", 8443, "/")));
        assert_eq!(p("http://[::1]/x"), Ok((false, "[::1]", 80, "/x")));
        for bad in [
            "",
            "example.org",
            "ftp://example.org/",
            "https://",
            "https:///x",
            "https://a b/",
            "https://a/\r\nX: y",
            "https://user@example.org/",
            "https://known.org\\@evil.org/",
            "https://a:0/",
            "https://a:65536/",
            "https://a:+1/",
            "https://a:/",
            "https://[::1/",
            "https://[zz]/",
            "https://::1/",
            "https://[::1]x/",
            "https://exämple.org/",
            "https://.a/",
            "https://a?x",
        ] {
            assert_eq!(Url::parse(bad), Err(Error::Address), "{bad}");
        }
        let long = std::format!("https://a/{}", "x".repeat(MAX));
        assert_eq!(Url::parse(&long), Err(Error::Address));
    }

    #[test]
    fn redirects() {
        let from = Url::parse("https://a.org/maps/list.txt?x=1").unwrap();
        for (to, full) in [
            ("https://b.org/y", "https://b.org/y"),
            ("//b.org/y", "https://b.org/y"),
            ("/y#z", "https://a.org:443/y"),
            ("y.hmap", "https://a.org:443/maps/y.hmap"),
            ("?z=2", "https://a.org:443/maps/list.txt?z=2"),
            ("y?u=http://c.org/", "https://a.org:443/maps/y?u=http://c.org/"),
        ] {
            assert_eq!(join(&from, to).unwrap().as_str(), full);
        }
        assert_eq!(join(&Url::parse("http://a").unwrap(), "y").unwrap().as_str(), "http://a:80/y");
        for bad in ["javascript://x", "/a b", "//", "/\r\nHost: b"] {
            assert!(join(&from, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn segments() {
        let mut t = Text::<40>::new();
        push_segment(&mut t, "a map/ü?.hmap").unwrap();
        assert_eq!(t.as_str(), "a%20map%2F%C3%BC%3F.hmap");
        assert!(push_segment(&mut t, "more than there is room for").is_none());
    }

    #[test]
    fn nearby() {
        for ip in ["127.0.0.1", "10.1.2.3", "192.168.1.9", "172.20.0.1", "::1", "fe80::1", "fd00::5", "::ffff:10.0.0.1"]
        {
            assert!(is_nearby(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "2001:db8::1", "::ffff:8.8.8.8", "0.0.0.0"] {
            assert!(!is_nearby(ip.parse().unwrap()), "{ip}");
        }
    }
}
