//! What outlasts a restart: the queue, and the place in it.
//!
//! Two files, as `hand-player` lays them out: `queue.bin` is written when the
//! queue changes, and `player.bin` when the song does, at a pause and once a
//! minute. Both have checksums. The queue is written under another name, which
//! it gives up when it is complete, and the second file holds two places in
//! turn, so that a power cut costs a minute at most.

use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_fs::{BlockDevice, Error, File, OpenMode, Volume};
use hand_player::image::{IMAGE_LEN, QueueReader, QueueWriter, StoreImage};
use hand_player::queue::Item;
use hand_player::{Actions, Command, Config, Event, Player};

use crate::Complaint;
use crate::reader::{Failure, Reader};

const FOLDER: &str = "/.handos";
const PLACE: &str = "/.handos/player.bin";
const QUEUE: &str = "/.handos/queue.bin";
const NEW_QUEUE: &str = "/.handos/queue.new";
/// Of the queue's file, written or read in a step.
const PIECE: usize = 4096;

/// What is still to be read from a card that was just put in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Load {
    Player,
    Queue,
    Library,
    Resume,
    Done,
}

pub(crate) struct Keep {
    pub image: StoreImage,
    pub load: Load,
    reading: Option<(File, QueueReader)>,
    writing: Option<(File, QueueWriter)>,
    /// It is written, and has to get its name.
    written: bool,
    /// The queue in memory is not the one in the file.
    changed: bool,
    /// The card takes no writes: do not try again until the next one.
    failed: bool,
}

impl Keep {
    pub fn new(load: Load) -> Self {
        Self {
            image: StoreImage::new(),
            load,
            reading: None,
            writing: None,
            written: false,
            changed: false,
            failed: false,
        }
    }

    pub fn queue_changed(&mut self) {
        self.changed = true;
    }
}

impl<M: RawMutex> Reader<'_, M> {
    /// One step of finding out where the music was.
    pub(crate) async fn load<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        self.keep.load = match self.keep.load {
            Load::Player => {
                self.serial = card.serial();
                let mut n = 0;
                if let Ok(mut f) = card.open(PLACE, OpenMode::Read).await {
                    n = card.read_exact_or_eof(&mut f, &mut self.shelf.chunk[..IMAGE_LEN]).await.unwrap_or(0);
                }
                self.player = Player::new(Config::default(), &mut self.keep.image.load(&self.shelf.chunk[..n]));
                if let Ok(f) = card.open(QUEUE, OpenMode::Read).await {
                    self.keep.reading = Some((f, QueueReader::default()));
                }
                Load::Queue
            }
            Load::Queue => {
                if self.load_queue(card).await {
                    Load::Queue
                } else {
                    Load::Library
                }
            }
            Load::Library => {
                self.open_library(card).await;
                Load::Resume
            }
            Load::Resume => {
                self.resume(card).await;
                Load::Done
            }
            Load::Done => Load::Done,
        };
    }

    /// True while there is more of it.
    async fn load_queue<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        let Some((mut f, mut r)) = self.keep.reading.take() else { return false };
        let n = card.read_exact_or_eof(&mut f, &mut self.shelf.chunk[..PIECE]).await.unwrap_or(0);
        let (chunk, queue) = (&self.shelf.chunk[..n], &mut self.shelf.queues[self.side]);
        match r.piece(chunk, queue) {
            Ok(Some(h)) if h.serial == self.serial => (self.len, self.queue) = (h.len as usize, h.id),
            Ok(None) if n == PIECE => {
                self.keep.reading = Some((f, r));
                return true;
            }
            // Damaged or of another card: the song alone, then.
            _ => {}
        }
        false
    }

    async fn resume<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) {
        let mut out = Actions::default();
        let record = self.player.saved();
        let saved = record.and_then(|r| r.track);
        let (id, len) = (self.queue, self.len as u32);
        // The power may have gone after the queue was written and before the
        // place was: the song is in the new queue then, too.
        let item = record.filter(|r| (r.queue_id, r.queue_len) != (id, len)).and(saved).and_then(|t| {
            let same = |i: &Item| i.locator() == t.locator() && i.fits(t.name_hash);
            self.queue().iter().position(same)
        });
        let begun = match item {
            Some(i) => self.player.resume_at(id, len, i as u32, false, &mut out),
            None => saved.is_some() && self.player.resume(id, len, false, &mut out),
        };
        if begun {
            let failed = self.act(card, &out).await.is_some();
            // The card may have been changed elsewhere since then, and places
            // on it mean other files now.
            if failed || self.now.as_ref().map(|s| s.track) != saved {
                let nothing = Command::PlayQueue { id: 0, len: 0, start: 0 };
                self.tell(card, Event::Command(nothing)).await;
                (self.now, self.len, self.queue) = (None, 0, 0);
                self.deck.with(|f| f.trouble = None);
            }
        }
        self.keep.image.clear_dirty();
        self.show();
    }

    /// Writes a piece of what has changed. True if there was something.
    pub(crate) async fn save<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> bool {
        if card.is_read_only() || self.keep.failed {
            return false;
        }
        let r = self.save_piece(card).await;
        r.unwrap_or_else(|_| {
            (self.keep.failed, self.keep.writing) = (true, None);
            self.complain(Complaint::NotWritten, "");
            true
        })
    }

    async fn save_piece<D: BlockDevice>(&mut self, card: &mut Volume<'_, D>) -> Result<bool, Failure<D>> {
        let keep = &mut self.keep;
        if let Some((mut f, mut w)) = keep.writing.take() {
            // If the queue changed again, this file is closed as it is, and
            // then written anew.
            keep.written = !keep.changed;
            if keep.written {
                let shelf = &mut *self.shelf;
                let queue = &shelf.queues[self.side][..self.len];
                let n = w.piece(self.serial, self.queue, queue, &mut shelf.chunk[..PIECE]);
                if n > 0 {
                    card.write(&mut f, &shelf.chunk[..n]).await?;
                    keep.writing = Some((f, w));
                    return Ok(true);
                }
            }
            card.close(f).await?;
            return Ok(true);
        }
        if core::mem::take(&mut keep.written) && !keep.changed {
            card.rename(NEW_QUEUE, QUEUE).await?;
            return Ok(true);
        }
        if keep.changed {
            make_folder(card).await?;
            let f = card.open(NEW_QUEUE, OpenMode::Create).await?;
            (keep.writing, keep.changed) = (Some((f, QueueWriter::default())), false);
            return Ok(true);
        }
        if !keep.image.is_dirty() {
            return Ok(false);
        }
        let mut b = [0; IMAGE_LEN];
        keep.image.image(self.player.bookmarks(), self.player.auto_marks(), &mut b);
        keep.image.clear_dirty();
        match card.open(PLACE, OpenMode::ReadWrite).await {
            Ok(mut f) => {
                let there = f.size() == IMAGE_LEN as u64 && card.rewrite(&mut f, &b).await?;
                card.close(f).await?;
                if there {
                    return Ok(true);
                }
            }
            Err(Error::NotFound) => make_folder(card).await?,
            Err(e) => return Err(e),
        }
        let mut f = card.open(PLACE, OpenMode::Create).await?;
        card.write(&mut f, &b).await?;
        card.close(f).await?;
        Ok(true)
    }
}

async fn make_folder<D: BlockDevice>(card: &mut Volume<'_, D>) -> Result<(), Failure<D>> {
    match card.create_dir(FOLDER).await {
        Ok(()) | Err(Error::AlreadyExists) => Ok(()),
        Err(e) => Err(e),
    }
}
