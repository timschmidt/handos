//! Projects on a disk that loses power at any moment.

mod common;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use common::*;
use hand_edit::project::*;
use hand_edit::*;

fn run<T>(f: impl Future<Output = T>) -> T {
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
    }
}

#[derive(Debug, PartialEq)]
struct Dead;

/// What a file holds, and what of it survives a power cut for certain.
#[derive(Clone, Default, Debug)]
struct Data {
    now: Vec<u8>,
    synced: Vec<u8>,
}

#[derive(Clone, Default)]
struct Disk {
    files: BTreeMap<String, Data>,
    /// Changes until the power goes.
    left: Option<usize>,
    used: usize,
}

impl Disk {
    /// Counts a change to the disk.
    fn change(&mut self) -> Result<(), Dead> {
        self.used += 1;
        match &mut self.left {
            Some(0) => Err(Dead),
            Some(n) => {
                *n -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// The power comes back. What was not synced is there in part, or as rubbish.
    fn restart(mut self, r: &mut Rng) -> Disk {
        for d in self.files.values_mut() {
            if d.now != d.synced {
                let same = d.now.iter().zip(&d.synced).take_while(|(a, b)| a == b).count();
                let keep = same + r.below(d.now.len() - same + 1);
                d.now.truncate(keep);
                if r.below(3) == 0 && keep > same {
                    let at = same + r.below(keep - same);
                    d.now[at] ^= 1 << r.below(8);
                }
                d.synced = d.now.clone();
            }
        }
        self.left = None;
        self
    }

    fn put(&mut self, name: &str, text: &[u8]) {
        self.files.insert(name.into(), Data { now: text.into(), synced: text.into() });
    }

    fn names(&self) -> Vec<&str> {
        self.files.keys().map(|s| s.as_str()).collect()
    }
}

impl Files for Disk {
    type Error = Dead;

    async fn read(&mut self, name: &str, at: u32, buf: &mut [u8]) -> Result<Option<usize>, Dead> {
        Ok(self.files.get(name).map(|d| {
            let rest = d.now.get(at as usize..).unwrap_or(&[]);
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            n
        }))
    }

    async fn write(&mut self, name: &str, at: u32, data: &[u8]) -> Result<(), Dead> {
        self.change()?;
        let d = self.files.entry(name.into()).or_default();
        let at = at as usize;
        assert!(at <= d.now.len(), "{name}: a hole at {at}");
        if at == 0 {
            d.now.clear();
            d.synced.clear();
        }
        d.now.truncate(d.now.len().max(at + data.len()));
        let over = (d.now.len() - at).min(data.len());
        d.now[at..at + over].copy_from_slice(&data[..over]);
        d.now.extend(&data[over..]);
        Ok(())
    }

    async fn sync(&mut self, name: &str) -> Result<(), Dead> {
        self.change()?;
        let d = self.files.get_mut(name).unwrap();
        d.synced = d.now.clone();
        Ok(())
    }

    async fn rename(&mut self, from: &str, to: &str) -> Result<(), Dead> {
        self.change()?;
        assert!(!self.files.contains_key(to), "{to} is there");
        let d = self.files.remove(from).unwrap();
        self.files.insert(to.into(), d);
        Ok(())
    }

    async fn remove(&mut self, name: &str) -> Result<(), Dead> {
        self.change()?;
        self.files.remove(name);
        Ok(())
    }

    async fn list(&mut self, index: usize, name: &mut Name) -> Result<bool, Dead> {
        let n = self.files.keys().nth(index);
        *name = n.map_or(Name::default(), |n| Name::new(n));
        Ok(n.is_some())
    }
}

#[test]
fn saving_keeps_the_versions_before() {
    let mut store = Store::new();
    let mut e = store.editor();
    let mut p = Project::new(Disk::default());
    p.keep = 3;
    run(async {
        p.create("a.rn", "0").await.unwrap();
        assert_eq!(p.create("a.rn", "").await, Err(Error::Exists));
        assert_eq!(p.open("a.rn", &mut e).await, Ok(Opened::Saved));
        for i in 1..=5 {
            e.select_all();
            e.insert(&i.to_string()).unwrap();
            p.save(&mut e).await.unwrap();
            assert!(!e.is_modified());
        }
        // Nothing new, no version.
        p.save(&mut e).await.unwrap();
        let mut v = [0; 8];
        assert_eq!(p.versions(&mut v).await, Ok(3));
        assert_eq!(v[..3], [5, 4, 3]);
        assert_eq!(p.versions(&mut v[..2]).await, Ok(2));
        assert_eq!(v[..2], [5, 4]);
        p.restore(3, &mut e).await.unwrap();
        assert_eq!((text(&e).as_str(), e.is_modified()), ("2", true));
        assert_eq!(p.restore(99, &mut e).await, Err(Error::Missing));
        e.undo();
        assert_eq!((text(&e).as_str(), e.is_modified()), ("5", false));

        p.rename("a.rn", "b.rn").await.unwrap();
        assert_eq!(p.name(), "b.rn");
        assert_eq!(p.versions(&mut v).await, Ok(3));
        assert_eq!(p.files().names(), ["b.rn", "b.rn~3", "b.rn~4", "b.rn~5"]);
        p.remove("b.rn").await.unwrap();
        assert_eq!(p.files().names(), [""; 0]);
        assert_eq!(p.save(&mut e).await, Err(Error::Closed));
        assert_eq!(p.open("b.rn", &mut e).await, Err(Error::Missing));
    });
}

#[test]
fn bad_files_and_names_are_refused() {
    let mut store = Store::sized(1000, 50, 1000, 100);
    let mut e = store.editor();
    let mut d = Disk::default();
    d.put("binary.rn", b"a\xff");
    d.put("cut.rn", "abc\u{20ac}".as_bytes().split_last().unwrap().1);
    d.put("large.rn", &[b'a'; 1001]);
    d.put("lines.rn", &[b'\n'; 50]);
    d.put("dos.rn", b"a\r\nb\r\n");
    // A character that lies across two reads.
    d.put("long.rn", format!("{}{}", "a".repeat(511), "\u{20ac}".repeat(100)).as_bytes());
    let mut p = Project::new(d);
    run(async {
        for n in [
            "",
            ".rn",
            "a",
            "a/b.rn",
            "a~1.rn",
            "../a.rn",
            " a.rn",
            "a\n.rn",
            "a:b.rn",
            &format!("{}.rn", "a".repeat(46)),
        ] {
            assert_eq!(p.create(n, "").await, Err(Error::BadName), "{n}");
            assert_eq!(p.open(n, &mut e).await, Err(Error::BadName), "{n}");
        }
        assert_eq!(p.open("binary.rn", &mut e).await, Err(Error::NotText));
        assert_eq!(p.open("cut.rn", &mut e).await, Err(Error::NotText));
        assert_eq!(p.open("large.rn", &mut e).await, Err(Error::TooLarge));
        assert_eq!(p.open("lines.rn", &mut e).await, Err(Error::TooLarge));
        assert_eq!((e.text().len(), p.name()), (0, ""));
        p.open("dos.rn", &mut e).await.unwrap();
        assert_eq!(text(&e), "a\nb\n");
        p.open("long.rn", &mut e).await.unwrap();
        assert_eq!(e.text().len(), 811);
        // A failure leaves the files alone.
        assert_eq!(p.files().files["binary.rn"].now, b"a\xff");
    });
}

/// Random work with a power cut after each single change to the disk: what was
/// flushed or saved is always there, and nothing that never was.
#[test]
fn a_power_cut_at_any_moment_loses_nothing_flushed() {
    let mut r = Rng(11);
    let rounds = std::env::var("ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    for round in 0..rounds {
        // Small logs, so that whole texts are written as well.
        let log = r.pick(&[30, 200, 2000]);
        let seed = r.next() | 1;
        let mut total = usize::MAX;
        let mut cut = 0;
        while cut <= total {
            // The same work each time, cut one change later.
            let mut r = Rng(seed);
            let mut store = Store::sized(20_000, 3000, 20_000, log);
            let mut e = store.editor();
            let mut disk = Disk::default();
            disk.put("m.rn", b"start");
            disk.left = Some(cut);
            let mut p = Project::new(disk);
            p.keep = 2;
            // What may be there, the newest last; before `sure` it is too old.
            let mut texts = vec!["start".to_string()];
            let mut sure = 0;
            let done = run(async {
                p.open("m.rn", &mut e).await?;
                for _ in 0..12 {
                    let n = 1 + r.below(12);
                    let s = source(&mut r, n);
                    let at = r.below(e.text().len() + 1);
                    e.go_to(at, false);
                    match r.below(4) {
                        0 => _ = e.undo(),
                        1 => e.go(Move::BlockDown, true),
                        _ => {}
                    }
                    _ = e.insert(&s);
                    texts.push(text(&e));
                    match r.below(5) {
                        0 => p.save(&mut e).await?,
                        1 => continue,
                        2 => {
                            p.flush(&mut e).await?;
                            sure = texts.len() - 1;
                            p.open("m.rn", &mut e).await?;
                            assert_eq!(text(&e), texts[sure]);
                        }
                        _ => p.flush(&mut e).await?,
                    }
                    sure = texts.len() - 1;
                }
                Ok::<_, Error<Dead>>(())
            });
            let mut disk = p.into_files();
            if done.is_ok() {
                total = disk.used;
            } else {
                assert_eq!(done, Err(Error::Files(Dead)));
            }
            disk = disk.restart(&mut r);
            // The next start may be cut off too.
            if r.below(3) == 0 {
                disk.left = Some(r.below(5));
                let mut p = Project::new(disk);
                _ = run(p.open("m.rn", &mut e));
                disk = p.into_files().restart(&mut r);
            }
            let mut p = Project::new(disk);
            run(p.open("m.rn", &mut e)).unwrap();
            let got = text(&e);
            assert!(texts[sure..].contains(&got), "round {round}, cut {cut}: {got:?} is not in {:?}", &texts[sure..]);
            // And work goes on.
            e.insert("more").unwrap();
            let want = text(&e);
            run(p.flush(&mut e)).unwrap();
            run(p.open("m.rn", &mut e)).unwrap();
            assert_eq!(text(&e), want);
            run(p.save(&mut e)).unwrap();
            assert_eq!(run(p.open("m.rn", &mut e)), Ok(Opened::Saved));
            assert_eq!(text(&e), want);
            assert!(p.files().names().iter().all(|n| !n.ends_with("~new") && !n.ends_with("~tmp")));
            cut += 1;
        }
    }
}

#[test]
fn a_power_cut_while_renaming_keeps_the_draft() {
    let mut r = Rng(12);
    for cut in 0..8 {
        let mut store = Store::new();
        let mut e = store.editor();
        let mut p = Project::new(Disk::default());
        run(async {
            p.create("a.rn", "1").await.unwrap();
            p.open("a.rn", &mut e).await.unwrap();
            e.insert("2").unwrap();
            p.save(&mut e).await.unwrap();
            e.insert("3").unwrap();
            p.flush(&mut e).await.unwrap();
        });
        let mut disk = p.into_files();
        disk.left = Some(cut);
        let mut p = Project::new(disk);
        let done = run(p.rename("a.rn", "b.rn")).is_ok();
        let mut p = Project::new(p.into_files().restart(&mut r));
        let name = if p.files().names().contains(&"b.rn") { "b.rn" } else { "a.rn" };
        assert!(!done || name == "b.rn");
        assert_eq!(run(p.open(name, &mut e)), Ok(Opened::Recovered), "cut {cut}: {:?}", p.files().names());
        assert_eq!(text(&e), "231");
        assert!(e.undo());
        assert_eq!((text(&e).as_str(), e.is_modified()), ("21", false));
    }
}

#[test]
fn a_damaged_log_is_no_danger() {
    let mut r = Rng(13);
    let mut store = Store::sized(5000, 500, 5000, 500);
    let mut e = store.editor();
    let mut p = Project::new(Disk::default());
    run(async {
        p.create("a.rn", "\nfn a() {}\n").await.unwrap();
        p.open("a.rn", &mut e).await.unwrap();
        for _ in 0..6 {
            press(&mut e, "let x 1\n");
            p.flush(&mut e).await.unwrap();
        }
    });
    let disk = p.into_files();
    let good = disk.files["a.rn~log"].now.clone();
    for _ in 0..3000 {
        let mut bad = good.clone();
        for _ in 0..1 + r.below(3) {
            let at = r.below(bad.len());
            match r.below(3) {
                0 => bad[at] = r.next() as u8,
                1 => bad.truncate(at.max(1)),
                _ => bad.insert(at, r.next() as u8),
            }
        }
        let mut d = disk.clone();
        d.put("a.rn~log", &bad);
        let mut p = Project::new(d);
        run(p.open("a.rn", &mut e)).unwrap();
        // A part of the work from its start, never anything else.
        let t = text(&e);
        assert!(t.ends_with("\nfn a() {}\n") && t.matches("let x = 1\n").count() * 10 + 11 == t.len(), "{t:?}");
    }
}
