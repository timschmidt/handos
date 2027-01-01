//! Projects of the editor on a memory card: what was saved, its versions, and what was typed since.
use crate::card::{Card, Vol, put};
use crate::{Dice, Sum, Truth};
use hand_edit::project::{Error, Files, Name, Project};
use hand_edit::{Editor, Line, Memory};
use hand_fs::host::{HostError, blank};
use hand_fs::{DirEntry, Error as Fault, FsKind, OpenMode};

const FOLDER: &str = "/Programs";
const NAME: &str = "main.rn";

struct Folder<'v, 'c>(&'v mut Vol<'c>);

fn path(name: &str) -> String {
    format!("{FOLDER}/{name}")
}

impl Files for Folder<'_, '_> {
    type Error = Fault<HostError>;

    async fn read(&mut self, name: &str, at: u32, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        let mut f = match self.0.open(&path(name), OpenMode::Read).await {
            Err(Fault::NotFound) => return Ok(None),
            f => f?,
        };
        f.set_position(at.into());
        self.0.read_exact_or_eof(&mut f, buf).await.map(Some)
    }

    async fn write(&mut self, name: &str, at: u32, data: &[u8]) -> Result<(), Self::Error> {
        if at == 0 {
            return put(self.0, &path(name), data).await;
        }
        let mut f = self.0.open(&path(name), OpenMode::ReadWrite).await?;
        f.set_position(at.into());
        self.0.write(&mut f, data).await?;
        self.0.close(f).await
    }

    async fn sync(&mut self, _: &str) -> Result<(), Self::Error> {
        self.0.flush().await
    }

    async fn rename(&mut self, from: &str, to: &str) -> Result<(), Self::Error> {
        self.0.rename(&path(from), &path(to)).await
    }

    async fn remove(&mut self, name: &str) -> Result<(), Self::Error> {
        match self.0.remove(&path(name)).await {
            Err(Fault::NotFound) => Ok(()),
            r => r,
        }
    }

    async fn list(&mut self, index: usize, name: &mut Name) -> Result<bool, Self::Error> {
        let (mut at, mut e) = (self.0.open_dir(FOLDER).await?, DirEntry::new());
        for _ in 0..=index {
            if !self.0.read_dir(&mut at, &mut e).await? {
                return Ok(false);
            }
        }
        *name = Name::new(e.name());
        Ok(true)
    }
}

/// The text, also what was not saved, and the older versions.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    text: String,
    saved: String,
    versions: Vec<(u32, Sum)>,
}

pub struct Drafts;

fn text(ed: &Editor<'_>) -> String {
    ed.text().parts(0..ed.text().len()).concat()
}

type Fail = Error<Fault<HostError>>;

/// Opens the file as after a start, and gives what `f` makes of it.
fn open<T>(m: &Card, f: impl AsyncFnOnce(&mut Project<Folder<'_, '_>>, &mut Editor<'_>) -> T) -> Result<T, Fail> {
    let (mut text, mut lines) = (vec![0; 8192], vec![Line::NEW; 4096]);
    // So little for the log that it has to be written anew now and then.
    let (mut undo, mut log) = (vec![0; 4096], vec![0; 256]);
    let memory = Memory { text: &mut text, lines: &mut lines, undo: &mut undo, log: &mut log };
    let mut ed = Editor::new(memory).expect("room for an editor");
    m.mounted(async |vol| {
        let mut p = Project::new(Folder(vol));
        p.keep = 3;
        p.open(NAME, &mut ed).await?;
        Ok(f(&mut p, &mut ed).await)
    })
    .map_err(Error::Files)?
}

impl crate::Store for Drafts {
    type Medium = Card;
    type State = Work;

    fn begin(dice: &mut Dice) -> (Self, Card, Work) {
        let (card, mut s) = (Card::new(blank(FsKind::Fat16, 2, 8 << 11)), Self);
        let first = "// the first line\n".to_owned();
        card.mounted(async |vol| {
            vol.create_dir(FOLDER).await.expect("an empty card");
            Project::new(Folder(vol)).create(NAME, &first).await.expect("a new file");
        })
        .expect("a new card");
        let mut truth = Truth::new(Work { text: first.clone(), saved: first, versions: Vec::new() });
        for _ in 0..8 {
            s.work(&card, dice, &mut truth);
        }
        (s, card, truth.sure)
    }

    fn work(&mut self, m: &Card, dice: &mut Dice, truth: &mut Truth<Work>) {
        _ = open(m, async |p, ed| {
            for _ in 0..4 {
                for _ in 0..1 + dice.below(5) {
                    ed.go_to(dice.below(ed.text().len() + 1), false);
                    match dice.below(5) {
                        0 => ed.delete_word_left(),
                        _ if ed.text().len() > 3000 => {
                            ed.select_all();
                            ed.insert("// all new\n").expect("room");
                        }
                        _ => {
                            let n = 1 + dice.below(60);
                            let s: String = (0..n).map(|_| ['a', 'ä', ' ', '\n', '7'][dice.below(5)]).collect();
                            ed.insert(&s).expect("room");
                        }
                    }
                }
                let mut next = truth.sure.clone();
                next.text = text(ed);
                let done = if dice.below(3) > 0 {
                    p.flush(ed).await
                } else {
                    if next.text != next.saved {
                        let n = next.versions.first().map_or(1, |v| v.0 + 1);
                        next.versions.insert(0, (n, Sum::of(&next.saved)));
                        next.saved.clone_from(&next.text);
                        // It is saved before the oldest version goes.
                        truth.begins(next.clone());
                        next.versions.truncate(p.keep);
                    }
                    p.save(ed).await
                };
                if truth.one(next, done).is_none() {
                    return;
                }
            }
        });
    }

    fn read(&mut self, m: &Card) -> Result<Work, String> {
        open(m, async |p, ed| {
            let (now, mut numbers) = (text(ed), [0; 8]);
            let n = p.versions(&mut numbers).await.map_err(Error::Files)?;
            let (mut saved, mut versions) = (String::new(), Vec::new());
            for (i, name) in
                [NAME.to_owned()].into_iter().chain(numbers[..n].iter().map(|n| format!("{NAME}~{n}"))).enumerate()
            {
                let mut b = vec![0; 8192];
                let len = p.files().read(&name, 0, &mut b).await.map_err(Error::Files)?.ok_or(Error::Missing)?;
                match i.checked_sub(1) {
                    Some(i) => versions.push((numbers[i], Sum::of(&b[..len]))),
                    None => saved = String::from_utf8_lossy(&b[..len]).into_owned(),
                }
            }
            Ok::<_, Fail>(Work { text: now, saved, versions })
        })
        .and_then(|r| r)
        .map_err(|e| format!("{e:?}"))
    }
}
