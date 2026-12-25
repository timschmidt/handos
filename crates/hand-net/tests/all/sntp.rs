use std::net::UdpSocket;
use std::time::Duration;

use embedded_nal_async::ConnectedUdp;
use hand_net::sntp::{Error, ask};
use hand_vault::{NoRandom, Random};

use crate::net::run;

struct Udp(tokio::net::UdpSocket);
impl ConnectedUdp for Udp {
    type Error = std::io::Error;
    async fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.0.send(data).await.map(|_| ())
    }
    async fn receive_into(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.0.recv(buffer).await
    }
}

struct Os;
impl Random for Os {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), out).map_err(|_| hand_vault::NoRandom)
    }
}

/// A server that sends what `answer` makes of a question, after a pause.
fn server(answer: impl Fn(&[u8]) -> Vec<Vec<u8>> + Send + 'static, pause: u64) -> u16 {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = s.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut b = [0; 100];
        let (n, from) = s.recv_from(&mut b).unwrap();
        std::thread::sleep(Duration::from_millis(pause));
        answer(&b[..n]).iter().for_each(|a| assert_eq!(s.send_to(a, from).unwrap(), a.len()));
    });
    port
}

fn fetch(port: u16) -> Result<hand_net::sntp::Time, Error> {
    run(async {
        let s = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        s.connect(("127.0.0.1", port)).await.unwrap();
        ask(&mut Udp(s), &mut Os).await
    })
}

/// 2027-06-01 12:00:00 in seconds since 1970, and as NTP counts.
const T: u64 = 1_811_851_200;

fn good(q: &[u8]) -> Vec<u8> {
    let mut a = vec![0; 48];
    (a[0], a[1]) = (0x24, 1);
    a[24..32].copy_from_slice(&q[40..48]);
    let t = (T + 2_208_988_800) << 32;
    a[32..40].copy_from_slice(&t.to_be_bytes());
    a[40..48].copy_from_slice(&t.to_be_bytes());
    a
}

#[test]
fn over_a_slow_way() {
    let port = server(
        |q| {
            // Nothing in the question but the version and a random number.
            assert!(q.len() == 48 && q[0] == 0x23 && q[1..40].iter().all(|b| *b == 0) && q[40..] != [0; 8]);
            let mut stranger = good(q);
            stranger[30] ^= 1;
            vec![stranger, b"rubbish".to_vec(), good(q)]
        },
        200,
    );
    let t = fetch(port).unwrap();
    // Nobody knows where the 0.2 s went, so the time lies in the middle.
    let off = t.unix_us - T * 1_000_000;
    assert!((100_000..400_000).contains(&off), "{off}");
    assert!((off..off + 1000).contains(&t.doubt_us), "{off} {}", t.doubt_us);
}

#[test]
fn no_or_bad_answers() {
    assert_eq!(fetch(server(|_| vec![], 0)), Err(Error::Timeout));
    let kiss = |q: &[u8]| {
        let mut a = good(q);
        a[1] = 0;
        a[12..16].copy_from_slice(b"RATE");
        vec![a]
    };
    assert_eq!(fetch(server(kiss, 0)), Err(Error::Refused));
    assert_eq!(fetch(server(|_| vec![vec![0xff; 48], vec![], vec![0; 90]], 0)), Err(Error::Timeout));
}
