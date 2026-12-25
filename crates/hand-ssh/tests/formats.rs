//! Keys and known hosts, against files made by OpenSSH's `ssh-keygen`. The keys in `data` were made
//! for this test and open nothing.

use hand_ssh::key::{KeyError, PrivateKey};
use hand_ssh::known::{KnownHost, LineError, Verdict, check};
use hand_ssh::{PublicKey, Random};

const PLAIN: &str = include_str!("data/plain");
const CTR: &str = include_str!("data/ctr");
const CBC: &str = include_str!("data/cbc");
const PASS: Option<&str> = Some("pass phräse");
const KNOWN: &str = include_str!("data/known_hosts");
const HASHED: &str = include_str!("data/hashed_hosts");

struct Count(u8);

impl Random for Count {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        for b in buf {
            self.0 = self.0.wrapping_mul(5).wrapping_add(1);
            *b = self.0;
        }
        Ok(())
    }
}

struct Broken;

impl Random for Broken {
    fn fill(&mut self, _: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        Err(hand_ssh::random_failed())
    }
}

#[test]
fn reads_keys() {
    for (text, pass) in [(PLAIN, None), (CTR, PASS), (CBC, PASS), (PLAIN, PASS)] {
        let k = PrivateKey::from_openssh(text, pass).unwrap();
        let mut line = String::new();
        k.write_public(&mut line).unwrap();
        assert_eq!(line + "\n", include_str!("data/key.pub"));
        let print = include_str!("data/fingerprint").split(' ').nth(1).unwrap();
        assert_eq!(k.public().fingerprint().to_string(), print);
        assert_eq!(PublicKey::from_openssh(include_str!("data/key.pub")), Some(k.public()));
    }
    let windows = PLAIN.replace('\n', "\r\n");
    assert!(PrivateKey::from_openssh(&windows, None).is_ok());
    let error = |t, p| PrivateKey::from_openssh(t, p).unwrap_err();
    assert_eq!(error(CTR, None), KeyError::NeedsPassphrase);
    assert_eq!(error(CTR, Some("")), KeyError::NeedsPassphrase);
    assert_eq!(error(CTR, Some("pass")), KeyError::WrongPassphrase);
    assert_eq!(error(CBC, Some("pass")), KeyError::WrongPassphrase);
    assert_eq!(error(include_str!("data/ecdsa"), None), KeyError::OtherType);
    assert_eq!(error(include_str!("data/gcm"), Some("x")), KeyError::OtherCipher);
    assert_eq!(error("", None), KeyError::Malformed);
    assert_eq!(error(&PLAIN.replace("AAAA", &"A".repeat(2000)), None), KeyError::TooLong);
}

#[test]
fn writes_keys() {
    let k = PrivateKey::from_openssh(PLAIN, None).unwrap();
    let text = k.to_openssh(None, &mut Count(1)).unwrap();
    // The same but for the random check number, which is in one line of base64 text or in two
    let differ = text.lines().zip(PLAIN.lines()).filter(|(a, b)| a != b).count();
    assert!((1..=2).contains(&differ), "{differ}");
    assert_eq!((text.lines().count(), text.len()), (PLAIN.lines().count(), PLAIN.len()));
    for pass in [None, PASS] {
        // Every length of padding
        for n in [0, 1, 2, 3, 4, 5, 6, 7, 8, 15, 63, 64, 100] {
            let k = PrivateKey::generate(&mut Count(n as u8), &"c".repeat(n)).unwrap();
            if pass.is_some() && n > 3 {
                break; // slow
            }
            let text = k.to_openssh(pass, &mut Count(9)).unwrap();
            let back = PrivateKey::from_openssh(&text, pass).unwrap();
            assert_eq!((back.public(), back.comment()), (k.public(), &*"c".repeat(n.min(64))));
        }
    }
    assert_eq!(PrivateKey::generate(&mut Broken, "").unwrap_err(), KeyError::NoRandom);
    assert_eq!(k.to_openssh(None, &mut Broken).unwrap_err(), KeyError::NoRandom);
    assert_eq!(PrivateKey::from_seed(&[1; 32], "two\nlines").comment(), "twolines");
}

#[test]
fn damaged_keys() {
    let good = PrivateKey::from_openssh(PLAIN, None).unwrap();
    let test = |t: &[u8]| {
        if let Ok(k) = PrivateKey::from_openssh(&String::from_utf8_lossy(t), Some("pass")) {
            // Only the comment and the check number aren't protected by anything
            assert_eq!(k.public(), good.public());
        }
    };
    hand_testkit::adversarial::prefixes(PLAIN.as_bytes(), test);
    hand_testkit::adversarial::damaged(PLAIN.as_bytes(), |_, t| test(t));
    hand_testkit::adversarial::prefixes(CTR.as_bytes(), |t| {
        assert!(PrivateKey::from_openssh(&String::from_utf8_lossy(t), None).is_err())
    });
}

fn hosts(text: &str) -> Vec<KnownHost> {
    text.lines().filter_map(|l| KnownHost::from_line(l).ok()).collect()
}

#[test]
fn known_hosts() {
    let key = PublicKey::from_openssh(include_str!("data/key.pub")).unwrap();
    let other = PublicKey([7; 32]);
    let was = key.fingerprint();
    let all = hosts(KNOWN);
    assert_eq!(all.len(), 8);
    assert_eq!(hosts(HASHED).len(), 6);
    let new = Verdict::New { other_type: false };
    // The same as `ssh-keygen -F` finds; whether names are hashed makes no difference
    for (host, port, mine, theirs) in [
        ("plain.example", 22, Verdict::Known, Verdict::Changed { was }),
        ("PLAIN.example", 22, Verdict::Known, Verdict::Changed { was }),
        ("192.0.2.7", 22, Verdict::Known, Verdict::Changed { was }),
        ("plain.example", 2222, new, new),
        ("port.example", 2222, Verdict::Known, Verdict::Changed { was }),
        ("port.example", 22, new, new),
        ("hashed.example", 22, Verdict::Known, Verdict::Changed { was }),
        ("hashed.example", 2222, Verdict::Known, Verdict::Changed { was }),
        ("hashed.example", 2223, new, new),
        ("ec.example", 22, Verdict::New { other_type: true }, Verdict::New { other_type: true }),
    ] {
        for list in [&all, &hosts(HASHED)] {
            assert_eq!(check(host, port, &key, list), mine, "{host}");
            assert_eq!(check(host, port, &other, list), theirs, "{host}");
        }
    }
    for (host, verdict) in [
        ("a.wild.example", Verdict::Known),
        ("wild.example", new),
        ("not.wild.example", new),
        ("bad.example", Verdict::Revoked),
        ("x.ca.example", new),
        ("a,b", new),
        ("*", new),
    ] {
        assert_eq!(check(host, 22, &key, &all), verdict, "{host}");
    }
    // Revoked wins over known, in any order
    let mut both = hosts(KNOWN);
    both.push(KnownHost::new("bad.example", 22, key).unwrap());
    assert_eq!(check("bad.example", 22, &key, &both), Verdict::Revoked);
    both.reverse();
    assert_eq!(check("bad.example", 22, &key, &both), Verdict::Revoked);
}

#[test]
fn host_lines() {
    let key = PublicKey::from_openssh(include_str!("data/key.pub")).unwrap();
    for l in KNOWN.lines().chain(HASHED.lines()) {
        let mut out = String::new();
        match KnownHost::from_line(l) {
            Ok(k) if k.key().is_some() => {
                k.write_line(&mut out).unwrap();
                assert_eq!(out, l.trim_end_matches(" with a comment"));
            }
            Ok(k) => assert!(k.write_line(&mut out).is_err()),
            Err(e) => assert_eq!(e, LineError::Empty),
        }
    }
    let mut out = String::new();
    KnownHost::hashed("A.example", 2200, key, [3; 20]).unwrap().write_line(&mut out).unwrap();
    assert!(!out.contains("example"));
    assert_eq!(check("a.example", 2200, &key, hosts(&out)), Verdict::Known);
    for bad in ["x", "x ssh-ed25519", "x ssh-ed25519 AAAA", "|1|AAAA|AAAA ssh-ed25519 x", "|2|x ssh-rsa x", "@x y z w"]
    {
        assert_eq!(KnownHost::from_line(bad), Err(LineError::Malformed), "{bad}");
    }
    assert_eq!(KnownHost::from_line(&"x".repeat(300)), Err(LineError::TooLong));
    for bad in ["", "a b", "a,b", "a\n", "[a]", "|1|a", "#a", "@a", &"x".repeat(300)] {
        assert_eq!(KnownHost::new(bad, 22, key), None, "{bad}");
    }
}

#[test]
fn damaged_lines() {
    for l in KNOWN.lines().chain(HASHED.lines()) {
        let good = KnownHost::from_line(l);
        let test = |t: &[u8]| {
            if let Ok(k) = KnownHost::from_line(&String::from_utf8_lossy(t)) {
                k.is_for("plain.example", 22);
                let _ = k.write_line(&mut String::new());
            }
        };
        hand_testkit::adversarial::prefixes(l.as_bytes(), test);
        hand_testkit::adversarial::damaged(l.as_bytes(), |_, t| test(t));
        assert_eq!(KnownHost::from_line(l), good);
    }
}
