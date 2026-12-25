use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::portal::{Probe, Verdict, check};

use crate::net::{Net, Server, path, run};

fn ask(ms: u64, net: &Net, probe: &Probe<'_>) -> Result<Verdict, Error> {
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::plain(net, net, &mut buffers);
    client.limits.answer = embassy_time::Duration::from_millis(ms);
    run(check(&mut client, probe))
}

#[test]
fn verdicts() {
    let server = Server::http(|r, out| {
        match path(r) {
            "/ok" => write!(out, "HTTP/1.1 204 No Content\r\n\r\n")?,
            "/text" => write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfine\n")?,
            "/login" => write!(out, "HTTP/1.0 200 OK\r\n\r\n{}", "<html>Pay here</html>".repeat(5000))?,
            "/half" => {
                write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nfine")?;
                out.flush()?;
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
            _ => write!(out, "HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/hello\r\nContent-Length: 0\r\n\r\n")?,
        }
        Ok(false)
    });
    let net = Net::new();
    let within = |ms, path: &str, page: &[u8]| ask(ms, &net, &Probe { url: &server.url(path), page }).unwrap();
    let on = |path, page| within(10_000, path, page);
    assert_eq!(on("/ok", b""), Verdict::Online);
    assert_eq!(on("/text", b"fine"), Verdict::Online);
    assert_eq!(on("/login", b"fine"), Verdict::SignIn(None));
    assert_eq!(within(500, "/half", b"fine and more"), Verdict::SignIn(None));
    let Verdict::SignIn(Some(to)) = on("/", b"") else { panic!("no address") };
    // It is only reported, never opened.
    assert_eq!(to.as_str(), "http://10.0.0.1/hello");
    assert_eq!(server.requests().len(), 5);
}

#[test]
fn nobody_there() {
    let probe = |url| Probe { url, page: b"" };
    assert_eq!(ask(10_000, &Net::new(), &probe("http://probe.invalid/")), Err(Error::Name));
    assert_eq!(ask(10_000, &Net::new(), &probe("http://127.0.0.1:1/")), Err(Error::Connect));
    assert_eq!(ask(10_000, &Net::new(), &probe("https://probe.test/")), Err(Error::Address));
}
