//! Keys that a quantum computer cannot find out from a recording: which
//! servers get them, what the others get, and what bad answers lead to.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use hand_net::Error;
use hand_net::http::{Buffers, Client, Get};
use hand_net::tiles::Purpose::Keep;
use hand_net::tls::Tls;
use hand_testkit::Scratch;
use ml_kem::kem::KeyExport;
use ml_kem::{B32, EncapsulationKey, MlKem768};
use rcgen::KeyPair;
use rustls::crypto::{ActiveKeyExchange, CompletedKeyExchange, SupportedKxGroup, ring};
use rustls::{AlertDescription, NamedGroup, ServerConfig, ServerConnection};

use crate::net::{Net, Server, run};
use crate::tls::{BOTH, CRYPTO, Issuer, NOW, at, https_with, leaf, leaf_params, ring_provider, root};

/// What came, and whether the connection was protected.
type Got = Result<(Vec<u8>, Option<bool>), Error>;

fn fetch(port: u16, name: &str, root: &Issuer) -> (Got, usize) {
    let tls = Tls::new(&CRYPTO, at(NOW), &[root.der()]).unwrap();
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::new(&net, &net, &tls, &mut buffers);
    assert_eq!(client.resists_quantum(), None);
    let url = format!("https://{name}:{port}/x");
    let got = run(async {
        let mut out = vec![0; 1 << 16];
        let n = client.get(&Get::new(&url, Keep)).await?.read_all(&mut out).await?.len();
        out.truncate(n);
        Ok((out, client.resists_quantum()))
    });
    (got, net.connects.load(Relaxed))
}

/// Passes everything on, and keeps what the device sends.
fn watch(to: u16) -> (Server, Arc<Mutex<Vec<u8>>>) {
    let seen: Arc<Mutex<Vec<u8>>> = Arc::default();
    let log = seen.clone();
    let server = Server::raw(move |client| {
        let server = TcpStream::connect(("127.0.0.1", to)).unwrap();
        let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        let log = log.clone();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = a.read(&mut buf) {
                log.lock().unwrap().extend_from_slice(&buf[..n]);
                if b.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = b.shutdown(Shutdown::Write);
        });
        let (mut from, mut to) = (server, client);
        let _ = std::io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Both);
    });
    (server, seen)
}

/// The first messages of the device in there, with the heads of their records.
fn hellos(sent: &[u8]) -> Vec<&[u8]> {
    let (mut all, mut rest) = (Vec::new(), sent);
    while let [kind, _, _, a, b, first, ..] = *rest {
        let (record, more) = rest.split_at(5 + usize::from(u16::from_be_bytes([a, b])));
        if (kind, first) == (22, 1) {
            all.push(record);
        }
        rest = more;
    }
    all
}

/// Groups and lengths of the shares in such a message, read by hand after RFC
/// 8446, 4.1.2 and 4.2.8.
fn shares(hello: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let two = |b: &[u8]| usize::from(u16::from_be_bytes([b[0], b[1]]));
    let b = &hello[5 + 4 + 2 + 32..];
    let b = &b[1 + usize::from(b[0])..];
    let b = &b[2 + two(b)..];
    let mut b = &b[1 + usize::from(b[0]) + 2..];
    while two(b) != 51 {
        b = &b[4 + two(&b[2..])..];
    }
    let mut b = &b[6..4 + two(&b[2..])];
    let mut all = Vec::new();
    while !b.is_empty() {
        let (one, more) = b[4..].split_at(two(&b[2..]));
        all.push((two(b) as u16, one.to_vec()));
        b = more;
    }
    all
}

// -- against OpenSSL ----------------------------------------------------------

struct Openssl(Child, u16);

impl Drop for Openssl {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// OpenSSL as the server, which answers with a page about the connection.
fn openssl(root: &Issuer, dir: &Scratch, more: &[&str]) -> Openssl {
    // In TLS 1.2 it takes only keys on a curve that we also agree keys with.
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let cert = leaf_params("maps.test").signed_by(&key, root).unwrap();
    std::fs::write(dir.join("cert"), cert.pem()).unwrap();
    std::fs::write(dir.join("key"), key.serialize_pem()).unwrap();
    let mut child = hand_testkit::tool("openssl")
        .args(["s_server", "-accept", "127.0.0.1:0", "-www", "-cert"])
        .arg(dir.join("cert"))
        .arg("-key")
        .arg(dir.join("key"))
        .args(more)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut said = String::new();
    let port = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0, "openssl 3.5 or later is needed: {said}");
        if let Some(to) = line.strip_prefix("ACCEPT ") {
            break to.trim().rsplit(':').next().unwrap().parse().unwrap();
        }
        said += &line;
    };
    // It would stop if nobody read what it says.
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    Openssl(child, port)
}

#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs the program openssl, 3.5 or later")]
fn with_openssl() {
    let root = root();
    for (options, group, protected, rounds) in [
        // As it comes.
        (&[][..], "X25519MLKEM768", true, 1),
        (&["-groups", "X25519MLKEM768"], "X25519MLKEM768", true, 1),
        // One that knows both and prefers the old one.
        (&["-groups", "X25519:X25519MLKEM768", "-serverpref"], "x25519", false, 1),
        (&["-groups", "X25519"], "x25519", false, 1),
        // Only this one costs a second round, as before.
        (&["-groups", "P-256"], "secp256r1", false, 2),
        (&["-tls1_2"], "", false, 1),
    ] {
        let dir = Scratch::new("openssl");
        let server = openssl(&root, &dir, options);
        let (proxy, seen) = watch(server.1);
        let (got, connects) = fetch(proxy.port, "maps.test", &root);
        let (page, resists) = got.unwrap_or_else(|e| panic!("{options:?}: {e:?}"));
        let page = String::from_utf8_lossy(&page).to_lowercase();
        assert!(page.contains(&group.to_lowercase()), "{options:?}: {page}");
        assert_eq!((resists, connects), (Some(protected), 1), "{options:?}");
        assert_eq!(hellos(&seen.lock().unwrap()).len(), rounds, "{options:?}");
    }
}

// -- against a server of our own ----------------------------------------------

type Spoil = fn(&mut Vec<u8>, &mut Vec<u8>);

/// The server's half of a group; `spoil` changes its share and its secret.
#[derive(Debug)]
struct Half(NamedGroup, Spoil);

impl SupportedKxGroup for Half {
    fn name(&self) -> NamedGroup {
        self.0
    }
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        unreachable!("only for clients")
    }
    fn start_and_complete(&self, theirs: &[u8]) -> Result<CompletedKeyExchange, rustls::Error> {
        let (mut share, mut secret) = (Vec::new(), Vec::new());
        let mut theirs = theirs;
        if self.0 == NamedGroup::X25519MLKEM768 {
            assert_eq!(theirs.len(), 1184 + 32);
            let (key, x25519) = theirs.split_at(1184);
            let key = EncapsulationKey::<MlKem768>::new(key.try_into().unwrap()).unwrap();
            assert_eq!(key.to_bytes()[..], theirs[..1184]);
            let mut m = B32::default();
            ::ring::rand::SecureRandom::fill(&::ring::rand::SystemRandom::new(), &mut m).unwrap();
            let (cipher, both) = key.encapsulate_deterministic(&m);
            share.extend_from_slice(&cipher);
            secret.extend_from_slice(&both);
            theirs = x25519;
        }
        let x25519 = ring::kx_group::X25519.start_and_complete(theirs)?;
        share.extend_from_slice(&x25519.pub_key);
        secret.extend_from_slice(x25519.secret.secret_bytes());
        (self.1)(&mut share, &mut secret);
        Ok(CompletedKeyExchange { group: self.0, pub_key: share, secret: secret.into() })
    }
}

fn config(root: &Issuer, groups: Vec<&'static dyn SupportedKxGroup>) -> ServerConfig {
    let mut provider = ring_provider();
    provider.kx_groups = groups;
    let chain = leaf(leaf_params("maps.test"), root, &[]);
    let c = ServerConfig::builder_with_provider(Arc::new(provider)).with_protocol_versions(BOTH).unwrap();
    c.with_no_client_auth().with_single_cert(chain.0, chain.1).unwrap()
}

fn half(group: NamedGroup, spoil: Spoil) -> &'static dyn SupportedKxGroup {
    Box::leak(Box::new(Half(group, spoil)))
}

#[test]
fn the_first_message() {
    let root = root();
    for (groups, protected, rounds) in [
        (vec![half(NamedGroup::X25519MLKEM768, |_, _| {})], true, 1),
        (vec![ring::kx_group::X25519], false, 1),
        (vec![ring::kx_group::SECP256R1], false, 2),
        // This server goes by our order.
        (vec![ring::kx_group::X25519, half(NamedGroup::X25519MLKEM768, |_, _| {})], true, 1),
    ] {
        let server = https_with(config(&root, groups), |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
        let (proxy, seen) = watch(server.port);
        assert_eq!(fetch(proxy.port, "maps.test", &root).0, Ok((b"hello".to_vec(), Some(protected))));
        let sent = seen.lock().unwrap();
        let all = hellos(&sent);
        assert_eq!(all.len(), rounds);
        let [(0x11ec, both), (0x001d, old)] = &shares(all[0])[..] else { panic!("other shares") };
        assert_eq!((both.len(), old.len()), (1184 + 32, 32));
        assert_eq!(both[1184..], old[..]);
        // Two segments of TCP with any name.
        assert_eq!(all[0].len(), 1458 + "maps.test".len());
        if let Some(again) = all.get(1) {
            assert!(matches!(&shares(again)[..], [(0x0017, p)] if p.len() == 65));
        }
    }
}

/// The longest name that there is still fits our buffer for what goes out.
#[test]
fn a_very_long_name() {
    let root = root();
    let name = [&"a".repeat(63)[..], &"b".repeat(63), &"c".repeat(63), &"d".repeat(56), "test"].join(".");
    assert_eq!(name.len(), 253);
    let mut provider = ring_provider();
    provider.kx_groups = vec![half(HYBRID, |_, _| {})];
    let chain = leaf(leaf_params(&name), &root, &[]);
    let c = ServerConfig::builder_with_provider(Arc::new(provider)).with_protocol_versions(BOTH).unwrap();
    let c = c.with_no_client_auth().with_single_cert(chain.0, chain.1).unwrap();
    let server = https_with(c, |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
    assert_eq!(fetch(server.port, &name, &root).0, Ok((b"hello".to_vec(), Some(true))));
}

/// What the server says about the end of a handshake that must not succeed.
fn refused(group: NamedGroup, spoil: Spoil) -> (Error, Option<rustls::Error>) {
    let root = root();
    let config = Arc::new(config(&root, vec![half(group, spoil)]));
    let said: Arc<Mutex<Option<rustls::Error>>> = Arc::default();
    let log = said.clone();
    let server = Server::raw(move |mut s| {
        let mut tls = ServerConnection::new(config.clone()).unwrap();
        while tls.is_handshaking() {
            if let Err(e) = tls.complete_io(&mut s) {
                *log.lock().unwrap() = e.into_inner().and_then(|e| e.downcast::<rustls::Error>().ok()).map(|e| *e);
                return;
            }
        }
        panic!("the handshake came to its end");
    });
    let (got, connects) = fetch(server.port, "maps.test", &root);
    assert_eq!(connects, 1);
    let e = got.unwrap_err();
    // Its thread may need a moment more.
    for _ in 0..200 {
        if said.lock().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let said = said.lock().unwrap().clone();
    (e, said)
}

const HYBRID: NamedGroup = NamedGroup::X25519MLKEM768;

#[test]
fn shares_that_are_wrong() {
    let bad: [(&str, NamedGroup, Spoil); 9] = [
        ("one byte less", HYBRID, |s, _| _ = s.pop()),
        ("one byte more", HYBRID, |s, _| s.push(0)),
        ("only ML-KEM", HYBRID, |s, _| s.truncate(1088)),
        ("only X25519", HYBRID, |s, _| _ = s.drain(..1088)),
        ("as long as ours", HYBRID, |s, _| s.resize(1216, 0)),
        ("short, alone", NamedGroup::X25519, |s, _| _ = s.pop()),
        // The secret is then zero, whatever our key is. The server knows it,
        // so only our check is in the way.
        ("zero", HYBRID, |s, k| {
            s[1088..].fill(0);
            k[32..].fill(0);
        }),
        ("one", HYBRID, |s, k| {
            s[1088..].fill(0);
            s[1088] = 1;
            k[32..].fill(0);
        }),
        ("zero, alone", NamedGroup::X25519, |s, k| {
            s.fill(0);
            k.fill(0);
        }),
    ];
    for (what, group, spoil) in bad {
        let alert = rustls::Error::AlertReceived(AlertDescription::IllegalParameter);
        assert_eq!(refused(group, spoil), (Error::Tls, Some(alert)), "{what}");
    }
}

/// The other points of small order, as they are published with Curve25519.
#[test]
fn worthless_points() {
    const EIGHT: [u8; 32] = [
        0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f, 0xc4, 0x6a, 0xda, 0x09,
        0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16, 0x5f, 0x49, 0xb8, 0x00,
    ];
    let bad: [Spoil; 2] = [
        |s, k| {
            s[1088..].copy_from_slice(&EIGHT);
            k[32..].fill(0);
        },
        // The prime itself, which is another way to write zero.
        |s, k| {
            s[1088..].fill(0xff);
            (s[1088], s[1088 + 31]) = (0xed, 0x7f);
            k[32..].fill(0);
        },
    ];
    for spoil in bad {
        let alert = rustls::Error::AlertReceived(AlertDescription::IllegalParameter);
        assert_eq!(refused(HYBRID, spoil), (Error::Tls, Some(alert)));
    }
}

/// Both halves count: with either one wrong the two sides have other keys.
#[test]
fn both_halves_count() {
    let bad: [Spoil; 5] = [
        // An altered cipher is no error of ML-KEM itself.
        |s, _| s[0] ^= 1,
        |s, _| s[1087] ^= 1,
        |_, k| k[31] ^= 1,
        |_, k| k[32] ^= 1,
        // X25519 first, as the name suggests.
        |_, k| k.rotate_left(32),
    ];
    for (i, spoil) in bad.into_iter().enumerate() {
        let (e, said) = refused(HYBRID, spoil);
        assert_eq!(e, Error::Tls, "{i}");
        assert!(matches!(said, Some(rustls::Error::AlertReceived(_) | rustls::Error::DecryptError)), "{i}: {said:?}");
    }
}

/// Somebody on the way who takes the new group out of the first message gets
/// no connection with less protection, but none: both sides compare what was
/// said at the beginning.
#[test]
fn taking_the_group_out_on_the_way() {
    let root = root();
    let groups = || vec![half(HYBRID, |_, _| {}), ring::kx_group::X25519];
    let server = https_with(config(&root, groups()), |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
    let to = server.port;
    let proxy = Server::raw(move |mut client| {
        let mut hello = vec![0; 5];
        client.read_exact(&mut hello).unwrap();
        let len = usize::from(u16::from_be_bytes([hello[3], hello[4]]));
        hello.resize(5 + len, 0);
        client.read_exact(&mut hello[5..]).unwrap();
        // The list of groups, and the head of the share.
        let mut found = 0;
        for at in 0..hello.len() - 4 {
            if hello[at..at + 4] == [0x11, 0xec, 0, 0x1d] || hello[at..at + 4] == [0x11, 0xec, 0x04, 0xc0] {
                hello[at..at + 2].copy_from_slice(&[0x7a, 0x7a]);
                found += 1;
            }
        }
        assert_eq!(found, 2);
        let mut server = TcpStream::connect(("127.0.0.1", to)).unwrap();
        server.write_all(&hello).unwrap();
        let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut a, &mut b));
        let _ = std::io::copy(&mut server, &mut client);
    });
    assert_eq!(fetch(server.port, "maps.test", &root).0, Ok((b"hello".to_vec(), Some(true))));
    assert_eq!(fetch(proxy.port, "maps.test", &root), (Err(Error::Tls), 1));
    assert_eq!(server.requests().len(), 1);
}

/// Some old servers read once and take what came for the whole message. One
/// that breaks off gets no second try with less protection: it could as well
/// be somebody on the way who wants just that.
#[test]
fn nothing_is_tried_again_without_the_protection() {
    let root = root();
    let sent: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let log = sent.clone();
    let server = Server::raw(move |mut s| {
        let mut buf = [0; 4096];
        let n = s.read(&mut buf).unwrap_or(0);
        log.lock().unwrap().push(buf[..n].to_vec());
    });
    let (got, connects) = fetch(server.port, "maps.test", &root);
    assert_eq!((got, connects), (Err(Error::Cut), 1));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(sent.lock().unwrap().len(), 1);
}
