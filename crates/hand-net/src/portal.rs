//! Whether a network leads to the internet, or to a sign-in page first.
//!
//! The device asks for a small known page without encryption. A network with a
//! sign-in page answers in its place. The address is the owner's choice; none
//! is built in, because every such request tells somebody where the device is.
//! Without one the first https request shows only that nothing works.

use embassy_time::with_timeout;
use embedded_nal_async::{Dns, TcpConnect};

use crate::Error;
use crate::http::{Answer, Client, Get};
use crate::tiles::Purpose;
use crate::url::{MAX, Text, Url, join};

/// Longest page to compare.
pub const MAX_PAGE: usize = 128;

/// A page that is always the same.
#[derive(Clone, Copy, Debug)]
pub struct Probe<'a> {
    /// `http://…`: in https nobody could answer in the server's place.
    pub url: &'a str,
    /// What it says; empty for one that answers 204.
    pub page: &'a [u8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::large_enum_variant, reason = "there is one at a time, and no heap")]
pub enum Verdict {
    Online,
    /// Somebody else answered. The page to show, if it is known; otherwise
    /// any address without encryption leads there.
    SignIn(Option<Text<MAX>>),
}

/// The judgement on an answer; `page` is its start, up to [`MAX_PAGE`] + 1
/// bytes.
pub fn judge(probe: &Probe<'_>, status: u16, location: Option<&str>, page: &[u8]) -> Verdict {
    match status {
        204 if probe.page.is_empty() => Verdict::Online,
        200 if !probe.page.is_empty() && page.trim_ascii() == probe.page.trim_ascii() => Verdict::Online,
        301 | 302 | 303 | 307 | 308 => {
            let Ok(from) = Url::parse(probe.url) else { return Verdict::SignIn(None) };
            let Some(to) = location.and_then(|l| join(&from, l).ok()) else { return Verdict::SignIn(None) };
            // The site itself may want https for this page.
            let own = Url::parse(to.as_str()).is_ok_and(|u| u.https && u.host.eq_ignore_ascii_case(from.host));
            if own { Verdict::Online } else { Verdict::SignIn(Some(to)) }
        }
        _ => Verdict::SignIn(None),
    }
}

/// Ask. An error means that nobody answered at all: no internet.
pub async fn check<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    probe: &Probe<'_>,
) -> Result<Verdict, Error> {
    let url = Url::parse(probe.url)?;
    if url.https {
        return Err(Error::Address);
    }
    // An open connection may be older than the network.
    client.close().await;
    let mut get = Get::new(probe.url, Purpose::Keep);
    get.open = true;
    let mut answer = Answer::default();
    let body = client.ask(&url, &get, &mut answer).await?;
    let limit = client.limits.answer;
    let mut page = [0; MAX_PAGE + 1];
    let mut n = 0;
    let mut reply = client.reply(answer, body, &get);
    let read = async {
        while let Some(free) = page.get_mut(n..).filter(|f| !f.is_empty()) {
            match reply.read(free).await {
                Ok(0) | Err(_) => break,
                Ok(more) => n += more,
            }
        }
    };
    let _ = with_timeout(limit, read).await;
    let to = reply.answer.location.as_ref().map(Text::as_str);
    let verdict = judge(probe, reply.answer.status, to, &page[..n]);
    client.close().await;
    Ok(verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judgement() {
        let empty = Probe { url: "http://probe.test/ok", page: b"" };
        let text = Probe { url: "http://probe.test/ok", page: b"fine\n" };
        let page = |u: &str| Verdict::SignIn(Text::of(u));
        assert_eq!(judge(&empty, 204, None, b""), Verdict::Online);
        assert_eq!(judge(&text, 200, None, b"fine"), Verdict::Online);
        // A page where none should be, and the other way round.
        assert_eq!(judge(&empty, 200, None, b"<html>Welcome"), Verdict::SignIn(None));
        assert_eq!(judge(&text, 200, None, b"<html>Welcome"), Verdict::SignIn(None));
        assert_eq!(judge(&text, 200, None, b"fine and more"), Verdict::SignIn(None));
        assert_eq!(judge(&text, 204, None, b""), Verdict::SignIn(None));
        assert_eq!(judge(&empty, 511, None, b""), Verdict::SignIn(None));
        let to = "https://wifi.hotel.test/login?mac=1";
        assert_eq!(judge(&empty, 302, Some(to), b""), page(to));
        assert_eq!(judge(&empty, 302, Some("/login"), b""), page("http://probe.test:80/login"));
        assert_eq!(judge(&empty, 302, Some("no page"), b""), Verdict::SignIn(None));
        assert_eq!(judge(&empty, 302, None, b""), Verdict::SignIn(None));
        // Only the way to https.
        assert_eq!(judge(&empty, 301, Some("https://probe.test/ok"), b""), Verdict::Online);
        // Nothing expected is also nothing that anybody could prove.
        assert_eq!(judge(&empty, 200, None, b""), Verdict::SignIn(None));
    }
}
