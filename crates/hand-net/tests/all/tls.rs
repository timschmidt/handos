//! Certificates: good ones are accepted, all others refused before a request
//! leaves the device.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hand_net::http::{Buffers, Client, Get};
use hand_net::tiles::Purpose::Keep;
use hand_net::tls::{Clock, Crypto, Entropy, Tls, roots};
use hand_net::{Certificate, Error};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, GeneralSubtree, IsCa,
    KeyPair, KeyUsagePurpose, NameConstraints, SignatureAlgorithm, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ProtocolVersion, ServerConfig, ServerConnection, StreamOwned, SupportedProtocolVersion};

use crate::net::{Net, Server, run};

pub struct Random;
impl Entropy for Random {
    fn fill(&self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), out).map_err(|_| hand_vault::NoRandom)
    }
}

/// 0 stands for a clock that nobody has set.
pub struct At(pub AtomicU64);
impl Clock for At {
    fn unix(&self) -> Option<u64> {
        Some(self.0.load(Relaxed)).filter(|t| *t > 0)
    }
}

pub fn at(t: u64) -> &'static At {
    Box::leak(Box::new(At(AtomicU64::new(t))))
}

pub static CRYPTO: Crypto = Crypto::new(&Random);

/// 2027-06-01.
pub const NOW: u64 = 1_811_808_000;

pub type Issuer = CertifiedIssuer<'static, KeyPair>;

pub fn issuer_params(name: &str) -> CertificateParams {
    let mut p = CertificateParams::new([]).unwrap();
    p.distinguished_name.push(DnType::CommonName, name);
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    (p.not_before, p.not_after) = (date_time_ymd(2026, 1, 1), date_time_ymd(2036, 1, 1));
    p
}

pub fn root() -> Issuer {
    CertifiedIssuer::self_signed(issuer_params("Test root"), KeyPair::generate().unwrap()).unwrap()
}

pub fn leaf_params(name: &str) -> CertificateParams {
    let mut p = CertificateParams::new([name.to_owned()]).unwrap();
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    (p.not_before, p.not_after) = (date_time_ymd(2027, 5, 1), date_time_ymd(2027, 8, 1));
    p
}

/// A server's chain with its key.
pub type Chain = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

pub fn leaf(p: CertificateParams, by: &Issuer, more: &[&Issuer]) -> Chain {
    with_key(p, by, more, KeyPair::generate().unwrap())
}

fn with_key(p: CertificateParams, by: &Issuer, more: &[&Issuer], key: KeyPair) -> Chain {
    let mut chain = vec![p.signed_by(&key, by).unwrap().der().clone()];
    chain.extend(more.iter().map(|c| c.der().clone()));
    (chain, PrivateKeyDer::Pkcs8(key.serialize_der().into()))
}

/// Deprecated because it has no key exchange against quantum computers, which
/// is no concern of the tests.
#[allow(deprecated)]
pub fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn server_config(chain: Chain, versions: &[&'static SupportedProtocolVersion]) -> ServerConfig {
    let provider = Arc::new(ring_provider());
    let c = ServerConfig::builder_with_provider(provider).with_protocol_versions(versions).unwrap();
    c.with_no_client_auth().with_single_cert(chain.0, chain.1).unwrap()
}

pub const BOTH: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13, &rustls::version::TLS12];

pub fn https_with(
    config: ServerConfig,
    answer: impl Fn(&crate::net::Request, &mut dyn Write) -> std::io::Result<bool> + Send + Sync + 'static,
) -> Server {
    let config = Arc::new(config);
    let wrap = move |s| -> Option<Box<dyn crate::net::Both>> {
        Some(Box::new(StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), s)))
    };
    Server::over(wrap, answer)
}

pub fn https(chain: Chain) -> Server {
    https_with(server_config(chain, BOTH), |_, out| {
        write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")?;
        Ok(true)
    })
}

/// What a client with this root gets from `name`, with a limit for each wait.
fn fetch_in(ms: u64, server: &Server, name: &str, root: &Issuer) -> Result<Vec<u8>, Error> {
    let tls = Tls::new(&CRYPTO, at(NOW), &[root.der()]).unwrap();
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::new(&net, &net, &tls, &mut buffers);
    let ms = embassy_time::Duration::from_millis(ms);
    (client.limits.connect, client.limits.answer, client.limits.silence) = (ms, ms, ms);
    let url = format!("https://{name}:{}/x", server.port);
    run(async {
        let mut reply = client.get(&Get::new(&url, Keep)).await?;
        let mut out = vec![0; 1 << 20];
        let n = reply.read_all(&mut out).await?.len();
        out.truncate(n);
        Ok(out)
    })
}

fn fetch(server: &Server, name: &str, root: &Issuer) -> Result<Vec<u8>, Error> {
    fetch_in(5000, server, name, root)
}

/// The refusal, and that the server never saw a request.
fn refused(chain: Chain, name: &str, root: &Issuer) -> Certificate {
    let server = https(chain);
    let e = fetch(&server, name, root).unwrap_err();
    assert!(server.requests().is_empty(), "asked before the certificate was checked");
    match e {
        Error::Certificate(c) => c,
        other => panic!("{other:?}"),
    }
}

fn hello() -> Result<Vec<u8>, Error> {
    Ok(b"hello".to_vec())
}

#[test]
fn good_certificates() {
    let root = root();
    assert_eq!(fetch(&https(leaf(leaf_params("maps.test"), &root, &[])), "maps.test", &root), hello());
    let mut p = issuer_params("Test intermediate");
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    let middle = CertifiedIssuer::signed_by(p, KeyPair::generate().unwrap(), &root).unwrap();
    let server = https(leaf(leaf_params("*.maps.test"), &middle, &[&middle]));
    assert_eq!(fetch(&server, "a.maps.test", &root), hello());
    // An address instead of a name.
    assert_eq!(fetch(&https(leaf(leaf_params("127.0.0.1"), &root, &[])), "127.0.0.1", &root), hello());
}

/// The same key each time.
pub fn rsa_key(bits: usize) -> Vec<u8> {
    let mut seed = 7u64;
    struct Weak<'a>(&'a mut u64);
    impl rsa::rand_core::TryRng for Weak<'_> {
        type Error = std::convert::Infallible;
        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            self.try_next_u64().map(|n| n as u32)
        }
        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            // splitmix64: only for a key that nobody ever uses.
            *self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (*self.0 ^ (*self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            Ok(z ^ (z >> 31))
        }
        fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
            for c in out.chunks_mut(8) {
                c.copy_from_slice(&self.try_next_u64()?.to_le_bytes()[..c.len()]);
            }
            Ok(())
        }
    }
    impl rsa::rand_core::TryCryptoRng for Weak<'_> {}
    use rsa::pkcs8::EncodePrivateKey;
    rsa::PrivateKey::new(&mut Weak(&mut seed), bits).unwrap().to_pkcs8_der().unwrap().as_bytes().to_vec()
}

#[test]
fn every_suite_group_and_key() {
    use rustls::crypto::ring as r;
    let root = root();
    let rsa_key = rsa_key(2048);
    let rsa = |alg: &'static SignatureAlgorithm| {
        KeyPair::from_pkcs8_der_and_sign_algo(&rsa_key.as_slice().into(), alg).unwrap()
    };
    let keys = || {
        [
            ("P-256", KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap()),
            ("P-384", KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap()),
            ("Ed25519", KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap()),
            ("RSA", rsa(&rcgen::PKCS_RSA_SHA256)),
        ]
    };
    let mut worked = 0;
    for suite in r::ALL_CIPHER_SUITES {
        for group in [r::kx_group::X25519, r::kx_group::SECP256R1] {
            for (kind, key) in keys() {
                let old = suite.version().version == rustls::ProtocolVersion::TLSv1_2;
                let name = format!("{:?}", suite.suite());
                if old && name.contains("RSA") != (kind == "RSA") {
                    continue;
                }
                let chain = with_key(leaf_params("maps.test"), &root, &[], key);
                let mut provider = ring_provider();
                (provider.cipher_suites, provider.kx_groups) = (vec![*suite], vec![group]);
                let c = ServerConfig::builder_with_provider(Arc::new(provider)).with_protocol_versions(BOTH).unwrap();
                let c = c.with_no_client_auth().with_single_cert(chain.0, chain.1).unwrap();
                // Longer than one record, and more than one round of keys.
                let long: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
                let file = long.clone();
                let server = https_with(c, move |r, out| crate::net::send_file(r, out, &file, "\"1\""));
                let got = fetch(&server, "maps.test", &root);
                assert!(got == Ok(long), "{name} {group:?} {kind}: {:?}", got.map(|g| g.len()));
                worked += 1;
            }
        }
    }
    assert_eq!(worked, 2 * (3 * 4 + 3 * 3 + 3));
    // Issuers with other keys than P-256, with each hash.
    for (alg, key) in [
        (&rcgen::PKCS_RSA_SHA256, rsa(&rcgen::PKCS_RSA_SHA256)),
        (&rcgen::PKCS_RSA_SHA384, rsa(&rcgen::PKCS_RSA_SHA384)),
        (&rcgen::PKCS_RSA_SHA512, rsa(&rcgen::PKCS_RSA_SHA512)),
        (&rcgen::PKCS_ECDSA_P384_SHA384, KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap()),
        (&rcgen::PKCS_ED25519, KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap()),
    ] {
        let by = CertifiedIssuer::self_signed(issuer_params("Other root"), key).unwrap();
        let server = https(leaf(leaf_params("maps.test"), &by, &[]));
        assert_eq!(fetch(&server, "maps.test", &by), hello(), "{alg:?}");
        // The same names signed by another key.
        assert_eq!(fetch(&server, "maps.test", &root), Err(Error::Certificate(Certificate::UnknownRoot)));
    }
}

#[test]
fn both_versions_and_none_below() {
    let root = root();
    for v in BOTH {
        let c = server_config(leaf(leaf_params("maps.test"), &root, &[]), &[v]);
        let server = https_with(c, |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
        assert_eq!(fetch(&server, "maps.test", &root), hello());
    }
}

#[test]
fn wrong_name() {
    let root = root();
    let c = |n: &str| leaf(leaf_params(n), &root, &[]);
    assert_eq!(refused(c("other.test"), "maps.test", &root), Certificate::WrongName);
    // A star is one part of a name.
    assert_eq!(refused(c("*.maps.test"), "a.b.maps.test", &root), Certificate::WrongName);
    assert_eq!(refused(c("*.maps.test"), "maps.test", &root), Certificate::WrongName);
    assert_eq!(refused(c("maps.test"), "127.0.0.1", &root), Certificate::WrongName);
    // The common name does not count, as in browsers.
    let mut p = leaf_params("other.test");
    p.distinguished_name.push(DnType::CommonName, "maps.test");
    assert_eq!(refused(leaf(p, &root, &[]), "maps.test", &root), Certificate::WrongName);
}

#[test]
fn dates() {
    let root = root();
    let mut old = leaf_params("maps.test");
    old.not_after = date_time_ymd(2027, 5, 31);
    assert_eq!(refused(leaf(old, &root, &[]), "maps.test", &root), Certificate::Expired);
    let mut young = leaf_params("maps.test");
    young.not_before = date_time_ymd(2027, 6, 2);
    assert_eq!(refused(leaf(young, &root, &[]), "maps.test", &root), Certificate::NotYetValid);
    // An issuer on the way counts too.
    let mut p = issuer_params("Old intermediate");
    p.not_after = date_time_ymd(2027, 1, 1);
    let middle = CertifiedIssuer::signed_by(p, KeyPair::generate().unwrap(), &root).unwrap();
    let chain = leaf(leaf_params("maps.test"), &middle, &[&middle]);
    assert_eq!(refused(chain, "maps.test", &root), Certificate::Expired);
}

#[test]
fn without_a_clock_nothing_connects() {
    let root = root();
    let server = https(leaf(leaf_params("maps.test"), &root, &[]));
    for clock in [0, 1, roots::DATE - 1] {
        let net = Net::new();
        let tls = Tls::new(&CRYPTO, at(clock), &[root.der()]).unwrap();
        let mut buffers = Box::new(Buffers::new());
        let mut client = Client::new(&net, &net, &tls, &mut buffers);
        let url = format!("https://maps.test:{}/", server.port);
        let e = run(client.get(&Get::new(&url, Keep))).map(|_| ()).unwrap_err();
        assert_eq!(e, Error::ClockNotSet);
        assert_eq!((net.connects.load(Relaxed), net.asked.lock().unwrap().len()), (0, 0));
    }
}

#[test]
fn unknown_and_broken_chains() {
    let root = root();
    let stranger = CertifiedIssuer::self_signed(issuer_params("Test root"), KeyPair::generate().unwrap()).unwrap();
    // The same name as ours, another key, and sent along by the server.
    let chain = leaf(leaf_params("maps.test"), &stranger, &[&stranger]);
    assert!(matches!(refused(chain, "maps.test", &root), Certificate::UnknownRoot | Certificate::Damaged));
    let other = CertifiedIssuer::self_signed(issuer_params("Other root"), KeyPair::generate().unwrap()).unwrap();
    assert_eq!(refused(leaf(leaf_params("maps.test"), &other, &[]), "maps.test", &root), Certificate::UnknownRoot);

    let middle = |p| CertifiedIssuer::signed_by(p, KeyPair::generate().unwrap(), &root).unwrap();
    // The intermediate is missing.
    let m = middle(issuer_params("Test intermediate"));
    assert_eq!(refused(leaf(leaf_params("maps.test"), &m, &[]), "maps.test", &root), Certificate::UnknownRoot);
    // A server's certificate that issues others.
    let mut p = leaf_params("evil.test");
    p.distinguished_name.push(DnType::CommonName, "evil.test");
    let m = middle(p);
    assert_eq!(refused(leaf(leaf_params("maps.test"), &m, &[&m]), "maps.test", &root), Certificate::Damaged);
    // An issuer for other names.
    let mut p = issuer_params("Limited intermediate");
    let allowed = vec![GeneralSubtree::DnsName("other.test".into())];
    p.name_constraints = Some(NameConstraints { permitted_subtrees: allowed, excluded_subtrees: vec![] });
    let m = middle(p);
    assert_eq!(refused(leaf(leaf_params("maps.test"), &m, &[&m]), "maps.test", &root), Certificate::Damaged);
    // Not for servers.
    let mut p = leaf_params("maps.test");
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    assert_eq!(refused(leaf(p, &root, &[]), "maps.test", &root), Certificate::Damaged);
    // Damaged signature of the issuer.
    let mut chain = leaf(leaf_params("maps.test"), &root, &[]);
    let mut der = chain.0[0].to_vec();
    *der.last_mut().unwrap() ^= 1;
    chain.0[0] = der.into();
    let seen = refused(chain, "maps.test", &root);
    assert_eq!(seen, Certificate::Damaged);
}

/// The server has a good certificate but not its key.
#[test]
fn stolen_certificate() {
    let root = root();
    let mut chain = leaf(leaf_params("maps.test"), &root, &[]);
    chain.1 = PrivateKeyDer::Pkcs8(KeyPair::generate().unwrap().serialize_der().into());
    #[derive(Debug)]
    struct Always(Arc<rustls::sign::CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Always {
        fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }
    let key = rustls::crypto::ring::sign::any_supported_type(&chain.1).unwrap();
    for v in BOTH {
        let key = Arc::new(rustls::sign::CertifiedKey::new(chain.0.clone(), key.clone()));
        let provider = Arc::new(ring_provider());
        let c = ServerConfig::builder_with_provider(provider).with_protocol_versions(&[v]).unwrap();
        let c = c.with_no_client_auth().with_cert_resolver(Arc::new(Always(key)));
        let server = https_with(c, |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
        assert_eq!(fetch(&server, "maps.test", &root), Err(Error::Certificate(Certificate::Damaged)));
        assert!(server.requests().is_empty());
    }
}

/// Passes bytes between the client and a server, and spoils some.
fn between(server: &Server, spoil: impl Fn(usize, &mut Vec<u8>) -> bool + Send + Sync + 'static) -> Server {
    let to = server.port;
    let spoil = Arc::new(spoil);
    Server::raw(move |client| {
        let server = std::net::TcpStream::connect(("127.0.0.1", to)).unwrap();
        let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut a, &mut b);
            let _ = b.shutdown(std::net::Shutdown::Write);
        });
        let (mut from, mut to) = (server, client);
        let mut at = 0;
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            let mut data = buf[..n].to_vec();
            let go_on = spoil(at, &mut data);
            at += n;
            if to.write_all(&data).is_err() || !go_on {
                break;
            }
        }
        let _ = to.shutdown(std::net::Shutdown::Both);
    })
}

#[test]
fn cut_at_every_place() {
    let root = root();
    for v in BOTH {
        let c = server_config(leaf(leaf_params("maps.test"), &root, &[]), &[v]);
        let server = https_with(c, |_, out| {
            // Without a length only the farewell marks the end.
            write!(out, "HTTP/1.1 200 OK\r\n\r\nhello")?;
            Ok(false)
        });
        let mut end = 40usize;
        let mut cut = 0;
        while end < 2000 {
            let stop = end;
            let proxy = between(&server, move |at, data| {
                data.truncate(stop.saturating_sub(at));
                at + data.len() < stop
            });
            match fetch(&proxy, "maps.test", &root) {
                Err(Error::Cut) => cut += 1,
                // Never an answer that looks complete.
                other => panic!("cut after {end} bytes: {other:?}"),
            }
            end += 83;
        }
        assert!(cut > 20);
    }
}

/// Whether byte `place` of what a server has sent is one of the two for the
/// version in the head of a record: kind, version, length, and then the rest.
fn is_version(sent: &[u8], place: usize) -> bool {
    let mut at = 0;
    while let Some([_, _, _, a, b]) = sent.get(at..at + 5)
        && at + 5 <= place
    {
        let end = at + 5 + usize::from(u16::from_be_bytes([*a, *b]));
        if place < end {
            return false;
        }
        at = end;
    }
    at + 1 == place || at + 2 == place
}

#[test]
fn damaged_on_the_way() {
    let root = root();
    for v in BOTH {
        let c = server_config(leaf(leaf_params("maps.test"), &root, &[]), &[v]);
        let server = https_with(c, |r, out| crate::net::send_file(r, out, b"hello", "\"1\""));
        let whole = Arc::new(AtomicU64::new(0));
        let count = whole.clone();
        let proxy = between(&server, move |at, data| {
            count.fetch_max((at + data.len()) as u64, Relaxed);
            true
        });
        assert_eq!(fetch(&proxy, "maps.test", &root), hello());
        for place in (0..whole.load(Relaxed) as usize).step_by(29) {
            // Signatures differ in length, so the last bytes may not come.
            let done = Arc::new(AtomicU64::new(0));
            let mark = done.clone();
            let sent = Mutex::new(Vec::new());
            let proxy = between(&server, move |at, data| {
                let mut sent = sent.lock().unwrap();
                sent.truncate(at);
                sent.extend_from_slice(data);
                if let Some(b) = place.checked_sub(at).and_then(|i| data.get_mut(i)) {
                    *b ^= 0x41;
                    mark.store(if is_version(&sent, place) { 2 } else { 1 }, Relaxed);
                }
                true
            });
            let failed = fetch_in(250, &proxy, "maps.test", &root).is_err();
            // TLS 1.3 wants the version in front of a record ignored (RFC 8446,
            // 5.1). It says nothing, and what is in the record is protected.
            let ignored = done.load(Relaxed) == 2 && v.version == ProtocolVersion::TLSv1_3;
            assert!(failed || done.load(Relaxed) == 0 || ignored, "byte {place} of {v:?}");
        }
    }
}

#[test]
fn rubbish_and_silence() {
    let root = root();
    let mut state = 99u32;
    let mut next = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    let mut answers: Vec<Vec<u8>> = vec![
        b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec(),
        vec![0; 20_000],
        vec![0xff; 40_000],
        // Records of the right look: empty, too long, unknown.
        [0x16, 3, 3, 0, 0].repeat(5000),
        [&[0x16, 3, 3, 0xff, 0xff][..], &[1; 70_000]].concat(),
        [0x17, 3, 3, 0, 1, 0].repeat(4000),
        // A message that says it has 16 MB.
        [&[0x16, 3, 3, 0x40, 0, 2, 0xff, 0xff, 0xff][..], &[0; 16_380]].concat().repeat(3),
        vec![0x15, 3, 3, 0, 2, 2, 40],
    ];
    answers.extend((0..40).map(|_| (0..3000).map(|_| next()).collect()));
    for a in answers {
        let start: Vec<u8> = a[..5].to_vec();
        let server = Server::raw(move |mut s| {
            let _ = s.write_all(&a);
            std::thread::sleep(Duration::from_millis(50));
        });
        let e = fetch(&server, "maps.test", &root).unwrap_err();
        assert!(matches!(e, Error::Tls | Error::Cut), "{start:?}: {e:?}");
    }
    let server = Server::raw(|_s| std::thread::sleep(Duration::from_secs(5)));
    let begin = Instant::now();
    assert_eq!(fetch_in(500, &server, "maps.test", &root), Err(Error::Timeout));
    assert!(begin.elapsed() < Duration::from_secs(3));
}

#[test]
fn slow_but_steady() {
    let root = root();
    let server = https(leaf(leaf_params("maps.test"), &root, &[]));
    let port = server.port;
    // Byte by byte, so that each boundary is met.
    let proxy = Server::raw(move |client| {
        client.set_nodelay(true).unwrap();
        let server = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut a, &mut b));
        let (mut from, mut to) = (server, client);
        let mut byte = [0];
        while let Ok(1) = from.read(&mut byte) {
            if to.write_all(&byte).is_err() {
                break;
            }
        }
    });
    assert_eq!(fetch(&proxy, "maps.test", &root), hello());
}

/// Whoever waits may give up in the middle of a handshake. What is half open
/// then is not used for the next request.
#[test]
fn given_up_in_the_handshake() {
    let root = root();
    let good = https(leaf(leaf_params("maps.test"), &root, &[]));
    let to = good.port;
    let first = std::sync::atomic::AtomicBool::new(true);
    let server = Server::raw(move |mut client| {
        if first.swap(false, Relaxed) {
            std::thread::sleep(Duration::from_secs(5));
            return;
        }
        let mut server = std::net::TcpStream::connect(("127.0.0.1", to)).unwrap();
        let (mut a, mut b) = (client.try_clone().unwrap(), server.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut a, &mut b));
        let _ = std::io::copy(&mut server, &mut client);
    });
    let tls = Tls::new(&CRYPTO, at(NOW), &[root.der()]).unwrap();
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::new(&net, &net, &tls, &mut buffers);
    let url = format!("https://maps.test:{}/x", server.port);
    run(async {
        let limit = Duration::from_millis(300);
        assert!(tokio::time::timeout(limit, client.get(&Get::new(&url, Keep))).await.is_err());
        let mut out = [0; 64];
        let mut reply = client.get(&Get::new(&url, Keep)).await.unwrap();
        assert_eq!(reply.read_all(&mut out).await.unwrap(), b"hello");
    });
    assert_eq!(net.connects.load(Relaxed), 2);
}

#[test]
fn no_random_numbers_no_connection() {
    struct Off;
    impl Entropy for Off {
        fn fill(&self, _: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
            Err(hand_vault::NoRandom)
        }
    }
    static BROKEN: OnceLock<Crypto> = OnceLock::new();
    let tls = Tls::new(BROKEN.get_or_init(|| Crypto::new(&Off)), at(NOW), &[]).unwrap();
    let server = Server::raw(|_| {});
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::new(&net, &net, &tls, &mut buffers);
    let url = format!("https://maps.test:{}/", server.port);
    assert_eq!(run(client.get(&Get::new(&url, Keep))).map(|_| ()).unwrap_err(), Error::NoRandom);
}

#[test]
fn own_roots() {
    let e = Tls::new(&CRYPTO, at(NOW), &[b"not a certificate"]).map(|_| ()).unwrap_err();
    assert_eq!(e, Error::Certificate(Certificate::Damaged));
}

mod choose {
    include!("../../src/tls/choose.rs");

    #[test]
    fn the_list_is_up_to_date() {
        let file = include_str!("../../src/tls/roots.rs");
        assert!(file.ends_with(&list()), "run `cargo run -p hand-net --example roots`");
        assert_eq!(super::roots::ROOTS.len(), OURS.len());
    }
}
