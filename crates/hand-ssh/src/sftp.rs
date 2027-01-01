//! Files on a server: SFTP version 3, the one that every server speaks.
//!
//! [`Sftp`] takes over a logged-in [`Client`]. Files are read and written as streams, so their size
//! doesn't matter; the position tells the progress, and a transfer can start where an earlier one
//! stopped. Several requests are under way at once, so the speed depends on the size of the
//! client's window and not on the distance.
//!
//! The functions must run to their end. After one was dropped halfway, or a [`Get`], [`Put`] or
//! [`List`] without closing it, the next call fails with [`SftpError::Unfinished`].

use crate::{Client, Error, Event, Open, Stream, Time};
use core::fmt;
use embedded_io_async::{Read, Write};
use heapless::{Deque, String, Vec};

/// Bytes per request. Every server allows this much.
const CHUNK: u32 = 16 * 1024;
/// Most requests under way.
const DEPTH: usize = 16;
/// Largest message that OpenSSH sends or takes.
const MAX_MESSAGE: u32 = 256 * 1024;
/// Longest name of a file in a directory.
pub const MAX_NAME: usize = 255;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const FSTAT: u8 = 8;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;

const POSIX_RENAME: &[u8] = b"posix-rename@openssh.com";
const FSYNC: &[u8] = b"fsync@openssh.com";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SftpError {
    /// The connection failed, or the server has no SFTP.
    Connection(Error),
    NoSuchFile,
    /// The user may not do that.
    Denied,
    /// Any other reason, such as a full disk or a name that exists. [`Sftp::message`] may say more.
    Failed,
    /// The server can't do that.
    Unsupported,
    /// The server doesn't keep to the protocol.
    Protocol,
    /// An earlier call was not brought to its end.
    Unfinished,
}

impl From<Error> for SftpError {
    fn from(e: Error) -> Self {
        SftpError::Connection(e)
    }
}

type Result<V> = core::result::Result<V, SftpError>;

/// What the server says about a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Attributes {
    pub size: Option<u64>,
    /// Type and permissions, as `st_mode` in Unix.
    pub mode: Option<u32>,
    /// Last change, in seconds since 1970.
    pub modified: Option<u32>,
}

impl Attributes {
    fn kind(&self) -> u32 {
        self.mode.unwrap_or(0) & 0o170000
    }

    pub fn is_dir(&self) -> bool {
        self.kind() == 0o040000
    }

    pub fn is_file(&self) -> bool {
        self.kind() == 0o100000
    }

    pub fn is_link(&self) -> bool {
        self.kind() == 0o120000
    }
}

/// A file in a directory.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String<MAX_NAME>,
    /// The name can be used as it is. If not then it is only for showing: it isn't UTF-8, too
    /// long, or holds something that no name should, such as `/`.
    pub usable: bool,
    /// Of the file itself, also if it is a link to another.
    pub attributes: Attributes,
}

/// What to do when the file to be written exists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Existing {
    Refuse,
    Replace,
    /// Keep what is there and add to it. The rest of an upload that broke off.
    Continue,
}

type Handle = Vec<u8, 256>;

/// The file service of a server.
pub struct Sftp<'c, 'a, R, W, T> {
    client: &'c mut Client<'a, R, W, T>,
    /// Of the latest request.
    id: u32,
    /// Bytes of the message being read that are still to come.
    left: u32,
    /// Set while a call is under way.
    unfinished: bool,
    posix_rename: bool,
    fsync: bool,
    message: String<64>,
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |v, b| v << 8 | u64::from(*b))
}

impl<'c, 'a, R: Read, W: Write, T: Time> Sftp<'c, 'a, R, W, T> {
    /// Starts the service. The client must be logged in, with nothing open.
    pub async fn start(client: &'c mut Client<'a, R, W, T>) -> Result<Self> {
        client.open(Open::Subsystem("sftp")).await?;
        let mut s = Self {
            client,
            id: 0,
            left: 0,
            unfinished: false,
            posix_rename: false,
            fsync: false,
            message: String::new(),
        };
        s.client.write_blindly(&[0, 0, 0, 5, INIT, 0, 0, 0, 3]).await?;
        if s.message_type().await? != VERSION || s.u32().await? < 3 {
            return Err(SftpError::Protocol);
        }
        while s.left > 0 {
            let mut name = [0; 32];
            let n = s.string(&mut name).await?;
            s.posix_rename |= name[..n] == *POSIX_RENAME;
            s.fsync |= name[..n] == *FSYNC;
            s.string(&mut []).await?;
        }
        Ok(s)
    }

    /// Ends the service. The client can then open something else.
    pub fn end(self) -> core::result::Result<(), Error> {
        self.client.hang_up()
    }

    /// The server's explanation of the latest error.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether [`Self::rename`] can replace a file in one step.
    pub fn can_replace(&self) -> bool {
        self.posix_rename
    }

    /// Keeps the connection alive while nothing is asked of the server. Returns when it has ended,
    /// and may be dropped at any time.
    pub async fn idle(&mut self) -> Error {
        loop {
            match self.client.next().await {
                Ok(Event::Finished | Event::Eof) => return Error::Closed,
                Ok(_) => (),
                Err(e) => return e,
            }
        }
    }

    // ---- Messages ----

    fn begin(&mut self) -> Result<()> {
        if self.unfinished || self.left > 0 {
            return Err(SftpError::Unfinished);
        }
        self.unfinished = true;
        Ok(())
    }

    /// Sends a request, whose body is given in parts.
    ///
    /// Without reading: at most [`DEPTH`] requests are unanswered. If they are for reading they are
    /// small and fit into the server's window, and otherwise the answers are, and fit into ours.
    async fn send(&mut self, kind: u8, parts: &[&[u8]]) -> Result<u32> {
        self.id = self.id.wrapping_add(1);
        let len = 5 + parts.iter().map(|p| p.len()).sum::<usize>();
        // Small ones in one piece
        let mut buf = Vec::<u8, 256>::new();
        let mut head = [0; 9];
        head[..4].copy_from_slice(&(len as u32).to_be_bytes());
        head[4] = kind;
        head[5..].copy_from_slice(&self.id.to_be_bytes());
        for p in core::iter::once(&&head[..]).chain(parts) {
            if buf.extend_from_slice(p).is_err() {
                self.client.write_blindly(&buf).await?;
                buf.clear();
                if buf.extend_from_slice(p).is_err() {
                    self.client.write_blindly(p).await?;
                }
            }
        }
        self.client.write_blindly(&buf).await?;
        Ok(self.id)
    }

    async fn fill(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let n = self.some(buf).await?;
            buf = &mut buf[n..];
        }
        Ok(())
    }

    /// Reads at least one byte of the message.
    async fn some(&mut self, buf: &mut [u8]) -> Result<usize> {
        let max = buf.len().min(self.left as usize);
        if max == 0 {
            return Err(SftpError::Protocol);
        }
        loop {
            match self.client.read(&mut buf[..max]).await? {
                (0, _) => return Err(SftpError::Connection(Error::Closed)),
                (n, Stream::Out) => {
                    self.left -= n as u32;
                    return Ok(n);
                }
                // Complaints of the server's shell
                _ => (),
            }
        }
    }

    async fn message_type(&mut self) -> Result<u8> {
        self.left = 4;
        let len = self.u32().await?;
        if !(1..=MAX_MESSAGE).contains(&len) {
            // Often a start-up file of the shell that prints something
            return Err(SftpError::Protocol);
        }
        self.left = len;
        let mut b = [0];
        self.fill(&mut b).await?;
        Ok(b[0])
    }

    async fn u32(&mut self) -> Result<u32> {
        let mut b = [0; 4];
        self.fill(&mut b).await?;
        Ok(u32::from_be_bytes(b))
    }

    async fn skip(&mut self, mut n: u32) -> Result<()> {
        if n > self.left {
            return Err(SftpError::Protocol);
        }
        let mut b = [0; 128];
        while n > 0 {
            let l = b.len().min(n as usize);
            n -= self.some(&mut b[..l]).await? as u32;
        }
        Ok(())
    }

    /// Reads a string, as much as fits into `buf`, and skips the rest. Returns the length kept.
    async fn string(&mut self, buf: &mut [u8]) -> Result<usize> {
        let len = self.u32().await?;
        if len > self.left {
            return Err(SftpError::Protocol);
        }
        let n = buf.len().min(len as usize);
        self.fill(&mut buf[..n]).await?;
        self.skip(len - n as u32).await?;
        Ok(n)
    }

    /// The type of the answer to request `id`.
    async fn answer(&mut self, id: u32) -> Result<u8> {
        let kind = self.message_type().await?;
        if self.u32().await? != id {
            return Err(SftpError::Protocol);
        }
        Ok(kind)
    }

    /// Reads the rest of a status message. `Ok(true)` is success, `Ok(false)` the end of a file.
    async fn status(&mut self) -> Result<bool> {
        let code = self.u32().await?;
        let mut text = [0; 64];
        let mut n = 0;
        if self.left > 0 {
            n = self.string(&mut text).await?;
        }
        self.skip(self.left).await?;
        if code > 1 {
            self.message.clear();
            // Also cuts a character that didn't fit
            for c in text[..n].utf8_chunks().flat_map(|c| c.valid().chars()).filter(|c| !c.is_control()) {
                let _ = self.message.push(c);
            }
        }
        match code {
            0 => Ok(true),
            1 => Ok(false),
            2 => Err(SftpError::NoSuchFile),
            3 => Err(SftpError::Denied),
            8 => Err(SftpError::Unsupported),
            _ => Err(SftpError::Failed),
        }
    }

    /// The outcome of a call. Errors that the server reports leave everything in order.
    fn finish<V>(&mut self, r: Result<V>) -> Result<V> {
        self.unfinished = matches!(r, Err(SftpError::Connection(_) | SftpError::Protocol | SftpError::Unfinished));
        r
    }

    async fn expect_ok(&mut self, id: u32) -> Result<()> {
        if self.answer(id).await? != STATUS {
            return Err(SftpError::Protocol);
        }
        if self.status().await? { Ok(()) } else { Err(SftpError::Failed) }
    }

    async fn expect_handle(&mut self, id: u32) -> Result<Handle> {
        match self.answer(id).await? {
            HANDLE => {
                let mut b = [0; 256];
                let n = self.string(&mut b).await?;
                // A longer one was cut, and doesn't exist by the protocol
                if self.left > 0 { Err(SftpError::Protocol) } else { Ok(b[..n].iter().copied().collect()) }
            }
            STATUS => match self.status().await? {
                true => Err(SftpError::Protocol),
                false => Err(SftpError::Failed),
            },
            _ => Err(SftpError::Protocol),
        }
    }

    async fn attributes(&mut self) -> Result<Attributes> {
        let flags = self.u32().await?;
        let mut a = Attributes::default();
        if flags & 1 != 0 {
            let mut b = [0; 8];
            self.fill(&mut b).await?;
            a.size = Some(be(&b));
        }
        if flags & 2 != 0 {
            self.skip(8).await?; // owner and group
        }
        if flags & 4 != 0 {
            a.mode = Some(self.u32().await?);
        }
        if flags & 8 != 0 {
            self.skip(4).await?; // last use
            a.modified = Some(self.u32().await?);
        }
        if flags & 1 << 31 != 0 {
            for _ in 0..self.u32().await? {
                self.string(&mut []).await?;
                self.string(&mut []).await?;
            }
        }
        Ok(a)
    }

    async fn expect_attributes(&mut self, id: u32) -> Result<Attributes> {
        match self.answer(id).await? {
            ATTRS => {
                let a = self.attributes().await?;
                self.skip(self.left).await?;
                Ok(a)
            }
            STATUS => match self.status().await? {
                true => Err(SftpError::Protocol),
                false => Err(SftpError::Failed),
            },
            _ => Err(SftpError::Protocol),
        }
    }

    // ---- Single operations ----

    /// A request that only succeeds or fails.
    async fn simple(&mut self, kind: u8, parts: &[&[u8]]) -> Result<()> {
        self.begin()?;
        let r = async {
            let id = self.send(kind, parts).await?;
            self.expect_ok(id).await
        }
        .await;
        self.finish(r)
    }

    /// What a file is. Links are followed.
    pub async fn stat(&mut self, path: &str) -> Result<Attributes> {
        self.begin()?;
        let r = async {
            let id = self.send(STAT, &[&len(path), path.as_bytes()]).await?;
            self.expect_attributes(id).await
        }
        .await;
        self.finish(r)
    }

    /// The full path. That of `.` is the user's home directory.
    pub async fn real_path<const N: usize>(&mut self, path: &str) -> Result<String<N>> {
        self.begin()?;
        let r = async {
            let id = self.send(REALPATH, &[&len(path), path.as_bytes()]).await?;
            match self.answer(id).await? {
                NAME if self.u32().await? == 1 => {
                    let mut b = [0; N];
                    let long = self.left;
                    let n = self.string(&mut b).await?;
                    let cut = long - self.left - 4 > n as u32;
                    self.skip(self.left).await?;
                    let s = core::str::from_utf8(&b[..n]).ok().filter(|_| !cut);
                    s.and_then(|s| s.try_into().ok()).ok_or(SftpError::Unsupported)
                }
                STATUS => match self.status().await? {
                    true => Err(SftpError::Protocol),
                    false => Err(SftpError::Failed),
                },
                _ => Err(SftpError::Protocol),
            }
        }
        .await;
        self.finish(r)
    }

    /// Deletes a file.
    pub async fn remove(&mut self, path: &str) -> Result<()> {
        self.simple(REMOVE, &[&len(path), path.as_bytes()]).await
    }

    /// Deletes an empty directory.
    pub async fn remove_dir(&mut self, path: &str) -> Result<()> {
        self.simple(RMDIR, &[&len(path), path.as_bytes()]).await
    }

    pub async fn make_dir(&mut self, path: &str) -> Result<()> {
        self.simple(MKDIR, &[&len(path), path.as_bytes(), &[0; 4]]).await
    }

    /// Renames or moves a file. If `to` exists it is replaced in one step when `replace` is set and
    /// the server knows how; otherwise the call fails.
    pub async fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        let paths: [&[u8]; 4] = [&len(from), from.as_bytes(), &len(to), to.as_bytes()];
        if replace && self.posix_rename {
            let name = (POSIX_RENAME.len() as u32).to_be_bytes();
            self.simple(EXTENDED, &[&name, POSIX_RENAME, paths[0], paths[1], paths[2], paths[3]]).await
        } else {
            self.simple(RENAME, &paths).await
        }
    }

    // ---- Streams ----

    /// Starts to read a directory.
    pub async fn list(&mut self, path: &str) -> Result<List<'_, 'c, 'a, R, W, T>> {
        self.begin()?;
        let r = async {
            let id = self.send(OPENDIR, &[&len(path), path.as_bytes()]).await?;
            self.expect_handle(id).await
        }
        .await;
        let handle = self.finish(r)?;
        self.unfinished = true;
        Ok(List { sftp: self, handle, names: 0, end: false })
    }

    /// Starts to read a file from byte `offset` on.
    pub async fn get(&mut self, path: &str, offset: u64) -> Result<Get<'_, 'c, 'a, R, W, T>> {
        self.begin()?;
        let r = self.open(path, 1).await;
        let (handle, attributes) = self.finish(r)?;
        self.unfinished = true;
        let depth = self.depth();
        Ok(Get {
            sftp: self,
            handle,
            attributes,
            pos: offset,
            next: offset,
            asked: Deque::new(),
            body: 0,
            short: false,
            end: false,
            depth,
        })
    }

    /// Starts to write a file.
    ///
    /// To be sure that a file is never seen half written, write to another name and
    /// [`rename`](Self::rename) at the end.
    pub async fn put(&mut self, path: &str, existing: Existing) -> Result<Put<'_, 'c, 'a, R, W, T>> {
        self.begin()?;
        const WRITE_CREATE: u32 = 2 | 8;
        let flags = match existing {
            Existing::Refuse => WRITE_CREATE | 0x20,
            Existing::Replace => WRITE_CREATE | 0x10,
            Existing::Continue => WRITE_CREATE,
        };
        let r = self.open(path, flags).await;
        let (handle, attributes) = self.finish(r)?;
        self.unfinished = true;
        let pos = match (existing, attributes.size) {
            (Existing::Continue, Some(s)) => s,
            (Existing::Continue, None) => {
                // Can't know where to go on
                self.close_handle(&handle).await?;
                return Err(SftpError::Unsupported);
            }
            _ => 0,
        };
        Ok(Put { sftp: self, handle, pos, confirmed: pos, asked: Deque::new() })
    }

    /// Whether the part of a file that ends at byte `end` is equal to `tail`. For a look before a
    /// broken transfer is continued: the file may have become another one.
    pub async fn same_tail(&mut self, path: &str, end: u64, tail: &[u8]) -> Result<bool> {
        let Some(start) = end.checked_sub(tail.len() as u64) else { return Ok(false) };
        let mut f = self.get(path, start).await?;
        let mut same = true;
        let mut at = 0;
        let mut buf = [0; 128];
        while at < tail.len() {
            let n = (tail.len() - at).min(buf.len());
            let n = f.read(&mut buf[..n]).await?;
            same &= n > 0 && buf[..n] == tail[at..at + n];
            if !same {
                break;
            }
            at += n;
        }
        f.close().await?;
        Ok(same)
    }

    async fn open(&mut self, path: &str, flags: u32) -> Result<(Handle, Attributes)> {
        let id = self.send(OPEN, &[&len(path), path.as_bytes(), &flags.to_be_bytes(), &[0; 4]]).await?;
        let handle = self.expect_handle(id).await?;
        let id = self.send(FSTAT, &[&(handle.len() as u32).to_be_bytes(), &handle]).await?;
        match self.expect_attributes(id).await {
            Ok(a) => Ok((handle, a)),
            Err(e @ (SftpError::Connection(_) | SftpError::Protocol)) => Err(e),
            // Not needed for reading
            Err(_) => Ok((handle, Attributes::default())),
        }
    }

    /// Enough requests to fill the window, and one that waits at the server.
    fn depth(&self) -> usize {
        (self.client.window() / CHUNK as usize + 2).min(DEPTH)
    }

    async fn close_handle(&mut self, handle: &Handle) -> Result<()> {
        let r = async {
            let id = self.send(CLOSE, &[&(handle.len() as u32).to_be_bytes(), handle]).await?;
            self.expect_ok(id).await
        }
        .await;
        self.finish(r)
    }
}

fn len(path: &str) -> [u8; 4] {
    (path.len() as u32).to_be_bytes()
}

/// A directory being read.
pub struct List<'s, 'c, 'a, R, W, T> {
    sftp: &'s mut Sftp<'c, 'a, R, W, T>,
    handle: Handle,
    /// Entries still to come in the message being read.
    names: u32,
    end: bool,
}

impl<R: Read, W: Write, T: Time> List<'_, '_, '_, R, W, T> {
    /// The next file, in no particular order. `.` and `..` are left out.
    pub async fn next(&mut self) -> Result<Option<Entry>> {
        let s = &mut *self.sftp;
        loop {
            if self.end {
                return Ok(None);
            }
            if self.names == 0 {
                s.skip(s.left).await?;
                let id = s.send(READDIR, &[&(self.handle.len() as u32).to_be_bytes(), &self.handle]).await?;
                match s.answer(id).await? {
                    NAME => {
                        self.names = s.u32().await?;
                        if self.names == 0 {
                            return Err(SftpError::Protocol); // could go on forever
                        }
                    }
                    STATUS => {
                        self.end = true;
                        if s.status().await? {
                            return Err(SftpError::Protocol);
                        }
                    }
                    _ => return Err(SftpError::Protocol),
                }
                continue;
            }
            self.names -= 1;
            let mut raw = [0; MAX_NAME + 1];
            let n = s.string(&mut raw).await?;
            s.string(&mut []).await?; // a line like those of `ls -l`
            let attributes = s.attributes().await?;
            let raw = &raw[..n];
            if raw == b"." || raw == b".." {
                continue;
            }
            let (name, usable) = file_name(raw);
            return Ok(Some(Entry { name, usable, attributes }));
        }
    }

    pub async fn close(self) -> Result<()> {
        self.sftp.skip(self.sftp.left).await?;
        self.sftp.close_handle(&self.handle).await
    }
}

/// A name from a server, which may try to lead the caller to other places.
fn file_name(raw: &[u8]) -> (String<MAX_NAME>, bool) {
    let mut name = String::new();
    let mut usable = !raw.is_empty();
    for c in raw.utf8_chunks() {
        for ch in c.valid().chars() {
            let bad = ch.is_control() || ch == '/' || ch == '\\';
            usable &= !bad && name.push(ch).is_ok();
            if bad {
                let _ = name.push('\u{fffd}');
            }
        }
        if !c.invalid().is_empty() {
            usable = false;
            let _ = name.push('\u{fffd}');
        }
    }
    (name, usable)
}

/// A file being read.
pub struct Get<'s, 'c, 'a, R, W, T> {
    sftp: &'s mut Sftp<'c, 'a, R, W, T>,
    handle: Handle,
    attributes: Attributes,
    /// Next byte to hand out.
    pos: u64,
    /// Next byte to ask for.
    next: u64,
    /// Requests under way: number, offset, length.
    asked: Deque<(u32, u64, u32), DEPTH>,
    /// Bytes of file data that come next in the message being read.
    body: u32,
    /// That is less than was asked for: ask again for what is missing.
    short: bool,
    end: bool,
    depth: usize,
}

impl<R: Read, W: Write, T: Time> Get<'_, '_, '_, R, W, T> {
    /// The file's size and time when it was opened.
    pub fn attributes(&self) -> Attributes {
        self.attributes
    }

    /// Offset in the file of the next byte. After a break, start again from here.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Reads some bytes. 0 at the end of the file.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let s = &mut *self.sftp;
        loop {
            if self.body > 0 {
                let max = buf.len().min(self.body as usize);
                let n = s.some(&mut buf[..max]).await?;
                self.body -= n as u32;
                self.pos += n as u64;
                if self.body == 0 {
                    s.skip(s.left).await?;
                    if self.short {
                        self.next = self.pos;
                    }
                }
                return Ok(n);
            }
            if self.end {
                return Ok(0);
            }
            // Beyond the known size only one request at a time, it tells whether the file has grown
            while self.asked.is_empty()
                || (self.asked.len() < self.depth && self.attributes.size.is_some_and(|l| self.next < l))
            {
                let id = s
                    .send(
                        READ,
                        &[
                            &(self.handle.len() as u32).to_be_bytes(),
                            &self.handle,
                            &self.next.to_be_bytes(),
                            &CHUNK.to_be_bytes(),
                        ],
                    )
                    .await?;
                let _ = self.asked.push_back((id, self.next, CHUNK));
                // The place to begin with may be a length that the server has made up.
                self.next = self.next.saturating_add(CHUNK.into());
            }
            let Some((id, offset, asked)) = self.asked.pop_front() else { continue };
            match s.answer(id).await? {
                DATA => {
                    let n = s.u32().await?;
                    if n > asked || n > s.left || self.pos.checked_add(n.into()).is_none() {
                        return Err(SftpError::Protocol);
                    }
                    if offset != self.pos {
                        // Follows a short answer, was asked for again
                        s.skip(s.left).await?;
                    } else if n == 0 {
                        s.skip(s.left).await?;
                        self.end = true;
                    } else {
                        self.body = n;
                        self.short = n < asked;
                    }
                }
                STATUS => match s.status().await {
                    Ok(true) => return Err(SftpError::Protocol),
                    Ok(false) => self.end |= offset == self.pos,
                    Err(e) if offset == self.pos => return Err(e),
                    Err(e @ (SftpError::Connection(_) | SftpError::Protocol)) => return Err(e),
                    Err(_) => (),
                },
                _ => return Err(SftpError::Protocol),
            }
        }
    }

    /// Ends the transfer, at the end of the file or anywhere before.
    pub async fn close(mut self) -> Result<()> {
        let s = &mut *self.sftp;
        s.skip(s.left).await?;
        while let Some((id, ..)) = self.asked.pop_front() {
            s.answer(id).await?;
            s.skip(s.left).await?;
        }
        s.close_handle(&self.handle).await
    }
}

/// A file being written.
pub struct Put<'s, 'c, 'a, R, W, T> {
    sftp: &'s mut Sftp<'c, 'a, R, W, T>,
    handle: Handle,
    /// Offset of the next byte.
    pos: u64,
    /// The server has written everything before this.
    confirmed: u64,
    /// Requests under way: number and length.
    asked: Deque<(u32, u32), DEPTH>,
}

impl<R: Read, W: Write, T: Time> Put<'_, '_, '_, R, W, T> {
    /// Offset in the file where the next [`Self::write`] goes. After opening with
    /// [`Existing::Continue`] this is how much is there already.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// How much the server has confirmed.
    pub fn confirmed(&self) -> u64 {
        self.confirmed
    }

    /// Sends some of `data`, returns how much. Pieces of 1 kB or more are best. An error may
    /// belong to an earlier write.
    pub async fn write(&mut self, data: &[u8]) -> Result<usize> {
        let data = &data[..data.len().min(CHUNK as usize)];
        if data.is_empty() {
            return Ok(0);
        }
        if self.asked.is_full() {
            self.one_answer().await?;
        }
        let n = data.len() as u32;
        // To go on behind the end of such a length is not possible.
        let end = self.pos.checked_add(n.into()).ok_or(SftpError::Protocol)?;
        let handle_len = (self.handle.len() as u32).to_be_bytes();
        let parts: [&[u8]; 5] = [&handle_len, &self.handle, &self.pos.to_be_bytes(), &n.to_be_bytes(), data];
        let id = self.sftp.send(WRITE, &parts).await?;
        let _ = self.asked.push_back((id, n));
        self.pos = end;
        Ok(data.len())
    }

    pub async fn write_all(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let n = self.write(data).await?;
            data = &data[n..];
        }
        Ok(())
    }

    async fn one_answer(&mut self) -> Result<()> {
        if let Some((id, n)) = self.asked.pop_front() {
            self.sftp.expect_ok(id).await?;
            self.confirmed += u64::from(n);
        }
        Ok(())
    }

    /// Waits until everything is written, on disk if the server can tell, and closes the file.
    /// Only if this succeeds is the file complete.
    pub async fn finish(mut self) -> Result<()> {
        let mut result = Ok(());
        while !self.asked.is_empty() {
            match self.one_answer().await {
                Err(e @ (SftpError::Connection(_) | SftpError::Protocol)) => return Err(e),
                r => result = result.and(r),
            }
        }
        if self.sftp.fsync && result.is_ok() {
            let name = (FSYNC.len() as u32).to_be_bytes();
            let handle_len = (self.handle.len() as u32).to_be_bytes();
            let id = self.sftp.send(EXTENDED, &[&name, FSYNC, &handle_len, &self.handle]).await?;
            match self.sftp.expect_ok(id).await {
                // Some file systems can't
                Err(SftpError::Unsupported) => (),
                r => result = r,
            }
        }
        let closed = self.sftp.close_handle(&self.handle).await;
        result.and(closed)
    }
}

impl fmt::Display for Attributes {
    /// Type and permissions as `ls -l` shows them.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        let m = self.mode.unwrap_or(0);
        f.write_char(match self.kind() {
            0o040000 => 'd',
            0o120000 => 'l',
            0o100000 => '-',
            _ => '?',
        })?;
        for i in (0..9).rev() {
            f.write_char(if m >> i & 1 != 0 { ['x', 'w', 'r'][i % 3] } else { '-' })?;
        }
        Ok(())
    }
}
