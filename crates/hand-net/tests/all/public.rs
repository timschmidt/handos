//! Asks real servers, so it never runs by itself:
//! `cargo test -p hand-net --test all public -- --ignored`.

use hand_net::Error;
use hand_net::http::{Buffers, Client, Get};
use hand_net::tiles::Purpose::Keep;
use hand_net::tls::Tls;

use crate::net::run;
use crate::tls::{CRYPTO, at};

struct Real;

impl embedded_nal_async::TcpConnect for Real {
    type Error = std::io::Error;
    type Connection<'a> = embedded_io_adapters::tokio_1::FromTokio<tokio::net::TcpStream>;
    async fn connect<'a>(&'a self, to: std::net::SocketAddr) -> std::io::Result<Self::Connection<'a>> {
        tokio::net::TcpStream::connect(to).await.map(embedded_io_adapters::tokio_1::FromTokio::new)
    }
}

impl embedded_nal_async::Dns for Real {
    type Error = std::io::Error;
    async fn get_host_by_name(&self, host: &str, _: embedded_nal_async::AddrType) -> std::io::Result<std::net::IpAddr> {
        let mut all = tokio::net::lookup_host((host, 443)).await?;
        all.find(|a| a.is_ipv4()).map(|a| a.ip()).ok_or(std::io::ErrorKind::NotFound.into())
    }
    async fn get_host_by_address(&self, _: std::net::IpAddr, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[test]
#[ignore = "asks public servers"]
fn real_certificates() {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let tls = Tls::new(&CRYPTO, at(now), &[]).unwrap();
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::new(&Real, &Real, &tls, &mut buffers);
    for url in [
        "https://letsencrypt.org/robots.txt",
        "https://www.google.com/robots.txt",
        "https://www.rust-lang.org/robots.txt",
        "https://github.com/robots.txt",
    ] {
        let status = run(async { client.get(&Get::new(url, Keep)).await.map(|r| r.answer.status) });
        println!("{url}: {status:?}");
        assert!(matches!(status, Ok(200) | Err(Error::Status(_))), "{url}: {status:?}");
        run(client.close());
    }
}
