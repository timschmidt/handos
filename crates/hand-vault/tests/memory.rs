//! A memory dump of this process after locking holds no secret.
//!
//! The dump is every writable page: heap, stacks, statics. What to look for
//! is worked out only after it was taken, so the search does not find itself.
//! This shows what a PC can show. On the device registers, the cache in front
//! of PSRAM and other stacks differ, so a dump there is still to be made.
//! It only finds copies that this build happens to leave; how deep the stack
//! must be wiped is measured in `src/depth_tests.rs`.
#![cfg(target_os = "linux")]

use hand_vault::entry::{Entry, Field, Head, HeadBuffer, Kind, List, Role, Row, open_head};
use hand_vault::export::{Export, Import, MAX_PIECE};
use hand_vault::generate::{Recipe, passphrase};
use hand_vault::kdf::Cost;
use hand_vault::keys::{Keys, Purpose, State};
use hand_vault::lock::{Lock, NewCode, RecoveryCode, Style};
use hand_vault::secret::Secret;
use hand_vault::{Block, Error, NoRandom, Random};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroize;

use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};

struct Flash(Vec<u8>);

impl ErrorType for Flash {
    type Error = NorFlashErrorKind;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        b.copy_from_slice(&self.0[at as usize..at as usize + b.len()]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = 4096;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        self.0[from as usize..to as usize].fill(0xff);
        Ok(())
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), NorFlashErrorKind> {
        self.0[at as usize..at as usize + b.len()].copy_from_slice(b);
        Ok(())
    }
}

fn run<T>(f: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Waker};
    match std::pin::pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => panic!(),
    }
}

/// Keeps what it gave out, with every bit turned over.
struct Watched {
    x: u64,
    given: Vec<Vec<u8>>,
}

impl Random for Watched {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        let mut kept = Vec::with_capacity(out.len());
        for b in out {
            self.x ^= self.x << 13;
            self.x ^= self.x >> 7;
            self.x ^= self.x << 17;
            *b = (self.x >> 32) as u8;
            kept.push(!*b);
        }
        self.given.push(kept);
        Ok(())
    }
}

/// So that what was read does not count when it is found in a later dump.
fn hide(b: u8) -> u8 {
    b.wrapping_add(0x35)
}

/// A file with all writable memory of this process; removed when dropped.
/// Kept in memory, the next dump would hold it too.
struct Dump(PathBuf);

impl Drop for Dump {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn dump(name: &str) -> Dump {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vault-{}-{name}", std::process::id()));
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let mut mem = std::fs::File::open("/proc/self/mem").unwrap();
    let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    let mut b = vec![0; 4096];
    let mut total = 0;
    for line in maps.lines() {
        let mut parts = line.split_whitespace();
        let (range, rights) = (parts.next().unwrap(), parts.next().unwrap());
        if !rights.starts_with("rw") || line.contains("[vvar") {
            continue;
        }
        let (from, to) = range.split_once('-').unwrap();
        let (from, to) = (u64::from_str_radix(from, 16).unwrap(), u64::from_str_radix(to, 16).unwrap());
        // Page by page, because guard pages inside a stack cannot be read.
        for at in (from..to).step_by(b.len()) {
            mem.seek(SeekFrom::Start(at)).unwrap();
            if mem.read_exact(&mut b).is_ok() {
                b.iter_mut().for_each(|b| *b = hide(*b));
                file.write_all(&b).unwrap();
                total += b.len();
            }
        }
    }
    assert!(total > 100_000);
    file.flush().unwrap();
    Dump(path)
}

/// Which of the secrets are in the dump. Eight bytes in a row are enough, and
/// keys are looked for in the forms that HMAC and SHA-256 bring them into too.
fn find(dump: &Dump, secrets: &[(&'static str, Vec<u8>)]) -> Vec<&'static str> {
    let mut needles: HashMap<[u8; 8], &'static str> = HashMap::new();
    for (name, secret) in secrets {
        for mask in [0, 0x36, 0x5c] {
            let masked: Vec<u8> = secret.iter().map(|b| hide(b ^ mask)).collect();
            let turned: Vec<u8> = masked.as_chunks::<4>().0.iter().flat_map(|w| w.iter().rev().copied()).collect();
            for form in [masked, turned] {
                form.windows(8).step_by(4).for_each(|w| {
                    needles.insert(w.try_into().unwrap(), name);
                });
            }
        }
    }
    let mut found = vec![];
    let mut first = vec![false; 1 << 16];
    needles.keys().for_each(|n| first[usize::from(n[0]) << 8 | usize::from(n[1])] = true);
    for w in std::fs::read(&dump.0).unwrap().windows(8) {
        if first[usize::from(w[0]) << 8 | usize::from(w[1])]
            && let Some(name) = needles.get(w)
            && !found.contains(name)
        {
            found.push(name);
        }
    }
    found.sort_unstable();
    found
}

const CODE: &[u8] = b"walrus-teapot-gondola";
const WRONG: &[u8] = b"walnut-trapeze-gondolier";
const PASSWORD: &str = "zebra crossing 7319";
const TITLE: &str = "Kryptonite deposit";
const NOTE: &str = "beneath the third flagstone";
const OTP: &str = "otpauth://totp/a?secret=ONSWG4TFOQQHG2DBOJSWIIDGN5ZCA5DFON2A";
const FILE_CODE: &[u8] = b"marzipan-lighthouse-ferret";
/// For the file that stays open while the memory is searched; not looked for.
const FILE_CODE_2: &[u8] = b"harbour-tulip-mandolin";

/// Runs `f` with its stack far below the caller's, where a dump that is taken
/// afterwards does not write over what it left.
#[inline(never)]
fn deep<T>(f: impl FnOnce() -> T) -> T {
    let gap = [0u8; 100_000];
    std::hint::black_box(&gap);
    f()
}

/// Moves the stack of `f` by a little, so that copies fall on other places.
#[inline(never)]
fn moved<const N: usize>(f: &mut dyn FnMut()) {
    let gap = [0u8; N];
    std::hint::black_box(&gap);
    f();
    std::hint::black_box(&gap);
}

type Moved = fn(&mut dyn FnMut());

/// Stack positions, each with the length of the note in the entry. The lengths
/// lie around the block sizes of the ciphers, 64 bytes and 256.
const LAYOUTS: [(Moved, usize); 10] = [
    (moved::<0>, 0),
    (moved::<16>, 9),
    (moved::<32>, 31),
    (moved::<48>, 40),
    (moved::<64>, 63),
    (moved::<336>, 64),
    (moved::<1008>, 200),
    (moved::<2064>, 256),
    (moved::<4128>, 1000),
    (moved::<9072>, 3500),
];

/// [`NOTE`] again and again. In the program itself, so never in a dump.
static LONG_NOTE: [u8; 3500] = {
    let mut b = [0; 3500];
    let mut i = 0;
    while i < b.len() {
        b[i] = NOTE.as_bytes()[i % NOTE.len()];
        i += 1;
    }
    b
};

#[test]
fn nothing_left_after_lock() {
    let cost = Cost { kib: 256, passes: 2 };
    let mut random = Watched { x: 0x1234_5678_9abc_def1, given: vec![] };
    let mut memory = vec![Block::new(); 256];
    let mut keys = Box::new(Keys::new());
    let mut dumps: Vec<(&str, Dump)> = vec![];

    let mut lock = deep(|| {
        let mut code = NewCode::new(Style::Passphrase, cost, &mut random).unwrap();
        code.derive(CODE, b"", &mut memory).unwrap();
        run(Lock::create(Flash(vec![0xff; 16384]), &mut code, &mut random, 0, &mut keys)).unwrap()
    });
    dumps.push(("set-up", dump("set-up")));
    // The generator was asked for the salt, twice for the master key, then for a nonce.
    let (salt_at, master_at) = (0, 2);

    deep(|| {
        let mut a = run(lock.begin(0)).unwrap();
        a.derive(WRONG, b"", &mut memory).unwrap();
        assert!(matches!(run(lock.unlock(&mut a, 0, &mut keys)), Err(Error::Wrong(0))));
    });
    dumps.push(("a wrong try", dump("a wrong try")));
    deep(|| {
        let mut a = run(lock.begin(0)).unwrap();
        a.derive(CODE, b"", &mut memory).unwrap();
        run(lock.unlock(&mut a, 0, &mut keys)).unwrap();
    });
    dumps.push(("unlocking", dump("unlocking")));
    deep(|| {
        let mut a = run(lock.begin(0)).unwrap();
        a.derive(CODE, b"", &mut memory).unwrap();
        let mut code = RecoveryCode::new();
        run(lock.add_recovery(&mut a, &mut code, &mut random, 0)).unwrap();
        let mut paper = [0; 34];
        assert_eq!(code.write(&mut paper).len(), 34);
        RecoveryCode::new().read(std::str::from_utf8(&paper).unwrap()).unwrap();
        paper.zeroize();
    });
    dumps.push(("a recovery code", dump("a recovery code")));
    let recovery_at = random.given.iter().rposition(|g| g.len() == 16).unwrap();

    let (mut buf, mut out, mut work) = (vec![0; MAX_PIECE], vec![0; MAX_PIECE], vec![0; MAX_PIECE]);
    let sealed = deep(|| {
        let mut e = Entry::new(&mut buf, &Head::new(Kind::LOGIN, TITLE, "")).unwrap();
        e.push(&Field::new(Role::PASSWORD, PASSWORD)).unwrap();
        e.push(&Field::new(Role::NOTES, NOTE)).unwrap();
        e.push_otp(OTP).unwrap();
        e.seal(&keys, &mut out, &mut random).unwrap().to_vec()
    });
    dumps.push(("making an entry", dump("making an entry")));

    let (header, piece) = deep(|| {
        let mut export = Export::new(cost, &mut random).unwrap();
        export.derive(FILE_CODE, &mut memory).unwrap();
        let e = Entry::open(&keys, &sealed, &mut buf).unwrap();
        let piece = export.entry(&e, &mut out, &mut random).unwrap().to_vec();
        (*export.header(), piece)
    });
    dumps.push(("writing a file", dump("writing a file")));
    deep(|| {
        let mut import = Import::new(&header).unwrap();
        import.derive(FILE_CODE, &mut memory).unwrap();
        let p = import.piece(*piece.first_chunk().unwrap()).unwrap();
        work[..p.size()].copy_from_slice(&piece[4..]);
        assert!(import.open(p, &mut work).unwrap().is_some());
    });
    dumps.push(("reading a file", dump("reading a file")));

    let mut rows: Vec<Row> = (0..20).map(|_| Row::EMPTY).collect();
    deep(|| {
        let mut list = List::new(&mut rows);
        let mut head = HeadBuffer::new();
        list.put(1, &open_head(&keys, &sealed, &mut head).unwrap()).unwrap();
        list.sort();
        assert_eq!(list.find(&hand_pim::text::Query::new("krypt")).count(), 1);
        let open = Entry::open(&keys, &sealed, &mut buf).unwrap();
        assert!(open.code(1).is_some());
    });
    dumps.push(("looking at a list", dump("looking at a list")));

    let (password, phrase) = deep(|| {
        let kept = |s: &str| s.bytes().map(|b| !b).collect::<Vec<u8>>();
        let (mut a, mut b) = (Secret::new(), Secret::new());
        let password = kept(Recipe::default().generate(&mut a, &mut random).unwrap());
        (password, kept(passphrase(6, '-', &mut b, &mut random).unwrap()))
    });
    dumps.push(("new passwords", dump("new passwords")));

    // The same in other places on the stack and with other lengths, locked
    // after each step: then copies of the keys count as well.
    let mut locked_dumps = vec![];
    let (mut buf_2, mut sealed_2, mut piece) = (vec![0; MAX_PIECE], vec![], vec![]);
    let mut export = Export::new(cost, &mut random).unwrap();
    export.derive(FILE_CODE_2, &mut memory).unwrap();
    let mut import = Import::new(export.header()).unwrap();
    import.derive(FILE_CODE_2, &mut memory).unwrap();
    for (moved, size) in LAYOUTS {
        for step in ["making", "exporting", "importing", "looking"] {
            moved(&mut || {
                deep(|| {
                    let mut a = run(lock.begin(0)).unwrap();
                    a.derive(CODE, b"", &mut memory).unwrap();
                    run(lock.unlock(&mut a, 0, &mut keys)).unwrap();
                    match step {
                        "making" => {
                            let mut e = Entry::new(&mut buf, &Head::new(Kind::LOGIN, TITLE, "")).unwrap();
                            e.push(&Field::new(Role::PASSWORD, PASSWORD)).unwrap();
                            let note = std::str::from_utf8(&LONG_NOTE[..size]).unwrap();
                            e.push(&Field::new(Role::NOTES, note)).unwrap();
                            e.push_otp(OTP).unwrap();
                            sealed_2 = e.seal(&keys, &mut out, &mut random).unwrap().to_vec();
                        }
                        "exporting" => {
                            let e = Entry::open(&keys, &sealed_2, &mut buf_2).unwrap();
                            piece = export.entry(&e, &mut out, &mut random).unwrap().to_vec();
                        }
                        "importing" => {
                            let p = import.piece(*piece.first_chunk().unwrap()).unwrap();
                            work[..p.size()].copy_from_slice(&piece[4..]);
                            assert!(import.open(p, &mut work).unwrap().is_some());
                        }
                        _ => {
                            let mut head = HeadBuffer::new();
                            assert_eq!(open_head(&keys, &sealed_2, &mut head).unwrap().title, TITLE);
                            assert!(Entry::open(&keys, &sealed_2, &mut buf_2).unwrap().code(1).is_some());
                        }
                    }
                    assert!(keys.tick(60_000, 60_000));
                });
            });
            locked_dumps.push((step, size, dump(&format!("{step} {size}"))));
        }
    }
    drop((export, import));
    deep(|| {
        let mut a = run(lock.begin(0)).unwrap();
        a.derive(CODE, b"", &mut memory).unwrap();
        run(lock.unlock(&mut a, 0, &mut keys)).unwrap();
    });

    let open = Entry::open(&keys, &sealed, &mut buf).unwrap();
    std::hint::black_box(&open);
    let while_open = dump("open");
    deep(|| drop(open));
    assert!(keys.tick(60_000, 60_000));
    assert_eq!(keys.state(), State::Locked);
    let locked = dump("locked");
    keys.forget();
    let forgotten = dump("forgotten");

    // Only now the secrets are put together.
    let clear = |i: usize| random.given[i].iter().map(|b| !b).collect::<Vec<u8>>();
    let master = clear(master_at);
    assert_eq!(master.len(), 32);
    let expand = |info: &[u8]| {
        let mut k = vec![0; 64];
        hkdf::Hkdf::<sha2::Sha256>::from_prk(&master).unwrap().expand(info, &mut k).unwrap();
        k
    };
    let params = argon2::Params::new(256, 2, 1, Some(64)).unwrap();
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut derive = |code, salt: &[u8]| {
        let mut key = vec![0; 64];
        argon.hash_password_into_with_memory(code, salt, &mut key, &mut memory).unwrap();
        key
    };
    let by_code = derive(CODE, &clear(salt_at));
    let of_file = derive(FILE_CODE, &header[24..]);
    let keys_of_owner = [
        ("a private records key", expand(b"HandOS 1 private records")),
        ("a vault key", expand(b"HandOS 1 vault")),
        ("an SSH key", expand(b"HandOS 1 SSH")),
    ];
    let contents = [
        ("note", NOTE.into()),
        ("password", PASSWORD.into()),
        ("secret of a one-time code", b"secret shared for test"[..].into()),
        ("title", TITLE.into()),
    ];
    let gone = [
        ("master key", master.clone()),
        ("key from the passphrase", by_code),
        ("recovery code", clear(recovery_at)),
        ("passphrase", CODE.into()),
        ("wrong passphrase", WRONG.into()),
        ("passphrase of the file", FILE_CODE.into()),
        ("key of the file", of_file),
        ("generated password", password.iter().map(|b| !b).collect()),
        ("generated passphrase", phrase.iter().map(|b| !b).collect()),
    ];
    let running = [
        ("mesh key", expand(b"HandOS 1 mesh")),
        ("Wi-Fi key", expand(b"HandOS 1 Wi-Fi")),
        ("messages key", expand(b"HandOS 1 messages")),
    ];
    let all: Vec<_> = keys_of_owner.iter().chain(&contents).chain(&gone).chain(&running).cloned().collect();
    let names = |parts: &[&[(&'static str, Vec<u8>)]]| {
        let mut n: Vec<_> = parts.concat().iter().map(|s| s.0).collect();
        n.sort_unstable();
        n
    };

    // While the vault is open the keys are there, and nothing else once a step is over.
    let left: Vec<_> = dumps.iter().map(|(step, d)| (*step, find(d, &all))).collect();
    let keys_only = names(&[&keys_of_owner, &running]);
    let wanted: Vec<_> = dumps.iter().map(|(step, _)| (*step, keys_only.clone())).collect();
    assert_eq!(left, wanted);
    let left: Vec<_> = locked_dumps.iter().map(|(step, size, d)| (*step, *size, find(d, &all))).collect();
    let wanted: Vec<_> = locked_dumps.iter().map(|(step, size, _)| (*step, *size, names(&[&running]))).collect();
    assert_eq!(left, wanted);
    let everything = names(&[&keys_of_owner, &contents, &running]);
    assert_eq!(find(&while_open, &all), everything, "the search sees what is there");
    assert_eq!(find(&locked, &all), names(&[&running]));
    assert_eq!(find(&forgotten, &all), [""; 0]);
    assert!(keys.sealer(Purpose::Mesh).is_err());
}
