//! Files over sftp: what a copy that resumes needs of a server it cannot run a command
//! on. A file is opened without cutting it, cut where the copy goes on, and written from
//! there with many writes under way at once; it is renamed over its target once whole.
//!
//! Writes are answered in any order, so after a failure the file may have a hole before
//! its end: [`Client::write_from`] says up to where it is whole, and the caller cuts it
//! there. When the session itself ends, nobody knows, and the caller goes back by
//! [`Client::slack`] before it resumes.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::{
    ATTR_ACMODTIME, ATTR_EXTENDED, ATTR_PERMISSIONS, ATTR_SIZE, ATTR_UIDGID, FX_NO_SUCH_FILE,
    FXP_ATTRS, FXP_CLOSE, FXP_HANDLE, FXP_LSTAT, FXP_NAME, FXP_REMOVE, Fields, Packet, Session,
    status,
};
use crate::Failure;

const FXP_OPEN: u8 = 3;
const FXP_READ: u8 = 5;
const FXP_WRITE: u8 = 6;
const FXP_FSTAT: u8 = 8;
const FXP_SETSTAT: u8 = 9;
const FXP_FSETSTAT: u8 = 10;
const FXP_MKDIR: u8 = 14;
const FXP_REALPATH: u8 = 16;
const FXP_RENAME: u8 = 18;
const FXP_DATA: u8 = 103;
const FXP_EXTENDED: u8 = 200;

const FXF_READ: u32 = 1;
const FXF_WRITE: u32 = 2;
const FXF_CREAT: u32 = 8;
const FXF_EXCL: u32 = 0x20;

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFLNK: u32 = 0o120_000;

/// The extension of OpenSSH's server that renames over a file that is there.
const POSIX_RENAME: &[u8] = b"posix-rename@openssh.com";

/// How much one write carries: what every server takes.
pub const CHUNK: usize = 32 * 1024;
/// The most one write may carry: what OpenSSH's server takes.
const MAX_CHUNK: usize = 255 * 1024;
/// How much of a file each lane reads at a time ([`Client::lane`]).
pub const STRIPE: u64 = 1 << 20;
/// How long the writes under way may take to be answered once no more are sent.
const DRAIN_TIME: Duration = Duration::from_secs(30);

/// What a server says of a file. Each part is there when the server gave it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Attrs {
    pub size: Option<u64>,
    /// The permissions, with the bits that tell the file's kind.
    pub mode: Option<u32>,
    /// The modification time, in seconds since 1970.
    pub mtime: Option<u32>,
}

impl Attrs {
    pub fn is_regular(&self) -> bool {
        self.mode.is_some_and(|mode| mode & S_IFMT == S_IFREG)
    }

    pub fn is_link(&self) -> bool {
        self.mode.is_some_and(|mode| mode & S_IFMT == S_IFLNK)
    }

    pub fn is_dir(&self) -> bool {
        self.mode.is_some_and(|mode| mode & S_IFMT == super::S_IFDIR)
    }

    fn read(fields: &mut Fields<'_>) -> Option<Self> {
        let flags = fields.u32()?;
        let mut attrs = Self::default();
        if flags & ATTR_SIZE != 0 {
            attrs.size = Some(u64::from_be_bytes(fields.take(8)?.try_into().ok()?));
        }
        if flags & ATTR_UIDGID != 0 {
            fields.take(8)?;
        }
        if flags & ATTR_PERMISSIONS != 0 {
            attrs.mode = Some(fields.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            fields.u32()?;
            attrs.mtime = Some(fields.u32()?);
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..fields.u32()? {
                fields.string()?;
                fields.string()?;
            }
        }
        Some(attrs)
    }
}

/// A file open on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle(Vec<u8>);

/// How a write that did not finish left the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteEnd {
    pub failure: Failure,
    /// Up to where the file is whole, when the server still answered: cut it there.
    /// `None` when the session ended, and nobody knows.
    pub whole_to: Option<u64>,
    /// The source could not be read: the file and the session are as good as before.
    pub source: bool,
}

/// An sftp session of our own, for the files of one server.
pub struct Client {
    session: Session,
    stop: Arc<AtomicBool>,
    /// Whether `stop` ends what the client waits for ([`Self::heed`]).
    heeds: bool,
    /// How much one write carries, and how many are under way at once.
    chunk: usize,
    window: usize,
    /// An answer was lost: what the server says next may answer something else.
    broken: bool,
}

fn unasked() -> Failure {
    Failure::Said("the server answered what was not asked".to_owned())
}

/// The attributes `answer` gives of `named`; `None` when nothing is there.
fn attrs_in(answer: &Packet, named: &[u8]) -> Result<Option<Attrs>, Failure> {
    if answer.kind == FXP_ATTRS {
        return Attrs::read(&mut Fields(&answer.body)).map(Some).ok_or_else(unasked);
    }
    match status(answer, named, true) {
        Ok(code) if code == FX_NO_SUCH_FILE => Ok(None),
        Ok(_) => Err(unasked()),
        Err(e) => Err(e),
    }
}

impl Client {
    /// Starts `command`, which speaks sftp on its standard input and output
    /// ([`super::subsystem`]). Setting `stop` ends whatever the client waits for.
    pub fn open(command: &[String], stop: Arc<AtomicBool>) -> Result<Self, Failure> {
        let session = Session::open(command, &stop)?;
        Ok(Self { session, stop, heeds: true, chunk: CHUNK, window: super::WINDOW, broken: false })
    }

    /// Writes carry `chunk` bytes, `window` of them under way at once.
    #[must_use]
    pub fn writing(mut self, chunk: usize, window: usize) -> Self {
        self.chunk = chunk.clamp(1024, MAX_CHUNK);
        self.window = window.clamp(1, 1024);
        self
    }

    /// Whether setting `stop` ends what the client waits for. Without, the server gets
    /// [`DRAIN_TIME`] for each answer: for what must still be done once stopped.
    pub fn heed(&mut self, stop: bool) {
        self.heeds = stop;
    }

    /// Whether the session can no longer be used.
    pub fn broken(&self) -> bool {
        self.broken
    }

    /// How far before its end a file may have a hole after the session ended while it
    /// was written.
    pub fn slack(&self) -> u64 {
        (self.chunk * self.window) as u64
    }

    fn wait(&mut self) -> Result<Packet, Failure> {
        let answer = if self.heeds {
            self.session.answer(&self.stop, None)
        } else {
            self.session.answer(&AtomicBool::new(false), Some(Instant::now() + DRAIN_TIME))
        };
        self.broken |= answer.is_err();
        answer
    }

    /// Sends one request, and tells the id its answer will have.
    fn send(&mut self, kind: u8, head: &[u8], strings: &[&[u8]]) -> Result<u32, Failure> {
        let id = self.session.next_id;
        self.session.next_id = id.wrapping_add(1);
        let mut with_id = id.to_be_bytes().to_vec();
        with_id.extend_from_slice(head);
        if let Err(e) = self.session.write(kind, &with_id, strings) {
            self.broken = true;
            return Err(e);
        }
        Ok(id)
    }

    /// Waits for the answers to `ids`, which were sent one after another, and gives them
    /// in that order: together they take one round trip.
    fn answers(&mut self, ids: &[u32]) -> Result<Vec<Packet>, Failure> {
        let mut answers: Vec<Option<Packet>> = ids.iter().map(|_| None).collect();
        for _ in ids {
            let packet = self.wait()?;
            match ids.iter().position(|id| *id == packet.id) {
                Some(at) if answers[at].is_none() => answers[at] = Some(packet),
                _ => {
                    self.broken = true;
                    return Err(unasked());
                }
            }
        }
        Ok(answers.into_iter().flatten().collect())
    }

    /// Sends one request and waits for its answer.
    fn call(&mut self, kind: u8, head: &[u8], strings: &[&[u8]]) -> Result<Packet, Failure> {
        let id = self.send(kind, head, strings)?;
        self.answers(&[id])?.pop().ok_or_else(unasked)
    }

    /// A request about `path` that is answered by a status alone.
    fn done(&mut self, kind: u8, path: &[u8], tail: &[u8]) -> Result<(), Failure> {
        let mut packet = Vec::new();
        packet.extend_from_slice(&u32::try_from(path.len()).unwrap_or(u32::MAX).to_be_bytes());
        packet.extend_from_slice(path);
        packet.extend_from_slice(tail);
        let answer = self.call(kind, &packet, &[])?;
        status(&answer, path, false).map(|_| ())
    }

    /// What `path` is, following no link; `None` when nothing is there.
    pub fn lstat(&mut self, path: &[u8]) -> Result<Option<Attrs>, Failure> {
        attrs_in(&self.call(FXP_LSTAT, &[], &[path])?, path)
    }

    /// [`Client::lstat`] of each of `paths`, in one round trip.
    pub fn lstats(
        &mut self,
        paths: &[&[u8]],
    ) -> Result<Vec<Result<Option<Attrs>, Failure>>, Failure> {
        let ids: Result<Vec<_>, _> =
            paths.iter().map(|path| self.send(FXP_LSTAT, &[], &[path])).collect();
        let answers = self.answers(&ids?)?;
        Ok(answers.iter().zip(paths).map(|(answer, path)| attrs_in(answer, path)).collect())
    }

    /// What the open file is.
    pub fn fstat(&mut self, file: &Handle) -> Result<Attrs, Failure> {
        let answer = self.call(FXP_FSTAT, &[], &[&file.0])?;
        attrs_in(&answer, b"the open file")?.ok_or_else(unasked)
    }

    /// What the open file is, which is then closed and removed from `path`, in one round
    /// trip.
    #[allow(clippy::needless_pass_by_value)]
    pub fn fstat_and_remove(&mut self, file: Handle, path: &[u8]) -> Result<Attrs, Failure> {
        let ids = [
            self.send(FXP_FSTAT, &[], &[&file.0])?,
            self.send(FXP_CLOSE, &[], &[&file.0])?,
            self.send(FXP_REMOVE, &[], &[path])?,
        ];
        let answers = self.answers(&ids)?;
        attrs_in(answers.first().ok_or_else(unasked)?, path)?.ok_or_else(unasked)
    }

    /// `path` as the server names it from its root: a relative one starts in the login
    /// directory.
    pub fn realpath(&mut self, path: &[u8]) -> Result<Vec<u8>, Failure> {
        let answer = self.call(FXP_REALPATH, &[], &[path])?;
        if answer.kind != FXP_NAME {
            status(&answer, path, false)?;
            return Err(unasked());
        }
        let mut fields = Fields(&answer.body);
        match (fields.u32(), fields.string()) {
            (Some(1), Some(name)) => Ok(name.to_vec()),
            _ => Err(unasked()),
        }
    }

    /// Makes the directory `path`, whose parent is there.
    pub fn mkdir(&mut self, path: &[u8]) -> Result<(), Failure> {
        self.done(FXP_MKDIR, path, &0u32.to_be_bytes())
    }

    /// Removes the file `path`; one that is not there is no error.
    pub fn remove(&mut self, path: &[u8]) -> Result<(), Failure> {
        let answer = self.call(FXP_REMOVE, &[], &[path])?;
        status(&answer, path, true).map(|_| ())
    }

    /// Gives `from` the name `to`, in place of a file that is there.
    pub fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), Failure> {
        if self.session.extensions.iter().any(|name| name == POSIX_RENAME) {
            let answer = self.call(FXP_EXTENDED, &[], &[POSIX_RENAME, from, to])?;
            return status(&answer, to, false).map(|_| ());
        }
        // The plain rename refuses a name that is taken.
        self.remove(to)?;
        let answer = self.call(FXP_RENAME, &[], &[from, to])?;
        status(&answer, to, false).map(|_| ())
    }

    /// Gives `path` the permissions `mode`.
    pub fn chmod(&mut self, path: &[u8], mode: u32) -> Result<(), Failure> {
        let mut attrs = ATTR_PERMISSIONS.to_be_bytes().to_vec();
        attrs.extend_from_slice(&(mode & 0o7777).to_be_bytes());
        self.done(FXP_SETSTAT, path, &attrs)
    }

    /// Gives `path` the modification time `mtime`, and the same access time.
    pub fn set_mtime(&mut self, path: &[u8], mtime: u32) -> Result<(), Failure> {
        let mut attrs = ATTR_ACMODTIME.to_be_bytes().to_vec();
        attrs.extend_from_slice(&mtime.to_be_bytes());
        attrs.extend_from_slice(&mtime.to_be_bytes());
        self.done(FXP_SETSTAT, path, &attrs)
    }

    fn open_with(&mut self, path: &[u8], flags: u32) -> Result<Handle, Failure> {
        let mut tail = flags.to_be_bytes().to_vec();
        tail.extend_from_slice(&0u32.to_be_bytes());
        let mut packet = Vec::new();
        packet.extend_from_slice(&u32::try_from(path.len()).unwrap_or(u32::MAX).to_be_bytes());
        packet.extend_from_slice(path);
        packet.extend_from_slice(&tail);
        let answer = self.call(FXP_OPEN, &packet, &[])?;
        if answer.kind == FXP_HANDLE {
            return Fields(&answer.body).string().map(|h| Handle(h.to_vec())).ok_or_else(unasked);
        }
        status(&answer, path, false)?;
        Err(unasked())
    }

    /// Opens `path` for writing, making it when it is not there, and cutting nothing.
    /// With `new`, a file that is there is an error.
    pub fn open_write(&mut self, path: &[u8], new: bool) -> Result<Handle, Failure> {
        self.open_with(path, FXF_WRITE | FXF_CREAT | if new { FXF_EXCL } else { 0 })
    }

    /// Cuts the open file to `size` bytes.
    pub fn truncate(&mut self, file: &Handle, size: u64) -> Result<(), Failure> {
        let mut attrs = ATTR_SIZE.to_be_bytes().to_vec();
        attrs.extend_from_slice(&size.to_be_bytes());
        self.done(FXP_FSETSTAT, &file.0, &attrs)
    }

    /// Gives the open file the permissions `mode`.
    pub fn fchmod(&mut self, file: &Handle, mode: u32) -> Result<(), Failure> {
        let mut attrs = ATTR_PERMISSIONS.to_be_bytes().to_vec();
        attrs.extend_from_slice(&(mode & 0o7777).to_be_bytes());
        self.done(FXP_FSETSTAT, &file.0, &attrs)
    }

    /// Closes the file; `file` names nothing after it.
    #[allow(clippy::needless_pass_by_value)]
    pub fn close(&mut self, file: Handle) -> Result<(), Failure> {
        let answer = self.call(FXP_CLOSE, &[], &[&file.0])?;
        status(&answer, b"the open file", false).map(|_| ())
    }

    /// Reads `len` bytes of `path` from `offset`; fewer when the file ends before.
    pub fn read(&mut self, path: &[u8], offset: u64, len: usize) -> Result<Vec<u8>, Failure> {
        let mut reader = self.reader(path, offset, len as u64)?;
        let mut data = Vec::with_capacity(len);
        while let Some(part) = reader.next_part()? {
            data.extend_from_slice(&part);
        }
        Ok(data)
    }

    /// Opens `path` to read `len` bytes of it from `offset`, in order, many reads under
    /// way at once.
    pub fn reader(&mut self, path: &[u8], offset: u64, len: u64) -> Result<Reader<'_>, Failure> {
        self.lane(path, offset, len, Lane::ONLY)
    }

    /// As [`Client::reader`], giving only the stripes of `lane`, one after another. ssh
    /// holds each session to 2 MiB under way, so that a server far away sends a large
    /// file faster over several.
    pub fn lane(
        &mut self,
        path: &[u8],
        offset: u64,
        len: u64,
        lane: Lane,
    ) -> Result<Reader<'_>, Failure> {
        let file = self.open_with(path, FXF_READ)?;
        Ok(Reader {
            client: self,
            file,
            path: path.to_vec(),
            asked: VecDeque::new(),
            start: offset,
            lane,
            next: offset.saturating_add(lane.number * STRIPE),
            end: offset.saturating_add(len),
            part: Vec::new(),
            taken: 0,
        })
    }

    /// Writes what `from` gives to the open file from `offset` on, many writes under
    /// way at once, counting the bytes the server has taken in `written`. Returns how
    /// many bytes were written; an error says up to where the file is whole.
    pub fn write_from(
        &mut self,
        file: &Handle,
        offset: u64,
        from: &mut dyn Read,
        written: &AtomicU64,
    ) -> Result<u64, WriteEnd> {
        // The writes under way: where each starts and how long it is.
        let mut asked: HashMap<u32, (u64, usize)> = HashMap::new();
        let mut at = offset;
        let mut failure: Option<Failure> = None;
        // The lowest place a write failed at: the file is whole up to there at most.
        let mut hole: Option<u64> = None;
        let mut buffer = vec![0u8; self.chunk];
        let mut ended = false;
        let mut source = false;
        loop {
            while failure.is_none() && !ended && asked.len() < self.window {
                if self.heeds && self.stop.load(Ordering::Relaxed) {
                    failure = Some(Failure::Stopped);
                    break;
                }
                let n = match read_full(from, &mut buffer) {
                    Ok(n) => n,
                    Err(e) => {
                        failure = Some(Failure::Said(format!("reading the source: {e}")));
                        source = true;
                        break;
                    }
                };
                if n == 0 {
                    ended = true;
                    break;
                }
                let id = self.session.next_id;
                self.session.next_id = id.wrapping_add(1);
                let mut head = id.to_be_bytes().to_vec();
                head.extend_from_slice(
                    &u32::try_from(file.0.len()).unwrap_or(u32::MAX).to_be_bytes(),
                );
                head.extend_from_slice(&file.0);
                head.extend_from_slice(&at.to_be_bytes());
                if let Err(e) = self.session.write(FXP_WRITE, &head, &[&buffer[..n]]) {
                    self.broken = true;
                    return Err(WriteEnd { failure: e, whole_to: None, source: false });
                }
                asked.insert(id, (at, n));
                at += n as u64;
                ended = n < buffer.len();
            }
            if asked.is_empty() {
                break;
            }
            // Once no more is sent, the writes under way are waited for all the same,
            // stopped or not: the file then ends where they did.
            let never = AtomicBool::new(false);
            let answer = if failure.is_some() {
                self.session.answer(&never, Some(Instant::now() + DRAIN_TIME))
            } else {
                self.session.answer(&never, None)
            };
            let lost = |failure| WriteEnd { failure, whole_to: None, source: false };
            let packet = match answer {
                Ok(packet) => packet,
                Err(e) => {
                    self.broken = true;
                    return Err(lost(failure.unwrap_or(e)));
                }
            };
            let Some((start, len)) = asked.remove(&packet.id) else {
                self.broken = true;
                return Err(lost(unasked()));
            };
            match status(&packet, b"the file being written", false) {
                Ok(_) => {
                    written.fetch_add(len as u64, Ordering::Relaxed);
                }
                Err(e) => {
                    hole = Some(hole.map_or(start, |h| h.min(start)));
                    failure.get_or_insert(e);
                }
            }
        }
        match failure {
            None => Ok(at - offset),
            Some(failure) => Err(WriteEnd { failure, whole_to: Some(hole.unwrap_or(at)), source }),
        }
    }
}

/// One of several sessions that read a file together, each a stripe of [`STRIPE`] bytes
/// in turn: the `number`th, from 0, of `count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lane {
    pub number: u64,
    pub count: u64,
}

impl Lane {
    /// One session that reads all of the file.
    pub const ONLY: Self = Self { number: 0, count: 1 };
}

/// A part of a file asked for, and what came of it.
struct Asked {
    id: u32,
    at: u64,
    len: usize,
    data: Option<Vec<u8>>,
}

/// A file of the server being read ([`Client::reader`]). Dropping it closes the file,
/// without waiting for the server.
pub struct Reader<'a> {
    client: &'a mut Client,
    file: Handle,
    path: Vec<u8>,
    /// The parts asked for and not yet given, in their order in the file.
    asked: VecDeque<Asked>,
    /// Where the first stripe starts, and which stripes are given.
    start: u64,
    lane: Lane,
    /// Where the part to ask for next starts, and where the last one ends.
    next: u64,
    end: u64,
    /// The part being given, and how much of it was.
    part: Vec<u8>,
    taken: usize,
}

impl Reader<'_> {
    fn ask(&mut self, at: u64, len: usize) -> Result<Asked, Failure> {
        let session = &mut self.client.session;
        let id = session.next_id;
        session.next_id = id.wrapping_add(1);
        let mut packet = id.to_be_bytes().to_vec();
        let file = &self.file.0;
        packet.extend_from_slice(&u32::try_from(file.len()).unwrap_or(u32::MAX).to_be_bytes());
        packet.extend_from_slice(file);
        packet.extend_from_slice(&at.to_be_bytes());
        packet.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_be_bytes());
        if let Err(e) = session.write(FXP_READ, &packet, &[]) {
            self.client.broken = true;
            return Err(e);
        }
        Ok(Asked { id, at, len, data: None })
    }

    /// What comes next in the file, some of it; `None` at its end.
    fn next_part(&mut self) -> Result<Option<Vec<u8>>, Failure> {
        loop {
            while self.next < self.end && self.asked.len() < self.client.window {
                let in_stripe = STRIPE - (self.next - self.start) % STRIPE;
                let left = (self.end - self.next).min(in_stripe);
                let len = usize::try_from(left).unwrap_or(usize::MAX).min(self.client.chunk);
                let asked = self.ask(self.next, len)?;
                self.next += len as u64;
                if len as u64 == in_stripe {
                    // The next ones are the other lanes'.
                    self.next = self.next.saturating_add(STRIPE * (self.lane.count - 1));
                }
                self.asked.push_back(asked);
            }
            let Some(front) = self.asked.pop_front() else { return Ok(None) };
            let Asked { at, len, data: Some(data), .. } = front else {
                self.asked.push_front(front);
                self.take_answer()?;
                continue;
            };
            if data.is_empty() {
                // The file ends here; what was asked for after it is of no use.
                self.end = self.next;
                self.forget();
                return Ok(None);
            }
            if data.len() < len {
                // A server may give less than it was asked for.
                let rest = self.ask(at + data.len() as u64, len - data.len())?;
                self.asked.push_front(rest);
            }
            return Ok(Some(data));
        }
    }

    /// Waits for one answer, of whichever part.
    fn take_answer(&mut self) -> Result<(), Failure> {
        let packet = self.client.wait()?;
        let Some(asked) = self.asked.iter_mut().find(|asked| asked.id == packet.id) else {
            self.client.broken = true;
            return Err(unasked());
        };
        asked.data = Some(if packet.kind == FXP_DATA {
            let data = Fields(&packet.body).string().ok_or_else(unasked)?;
            if data.len() > asked.len {
                return Err(unasked());
            }
            data.to_vec()
        } else {
            // The end of the file, or an error.
            status(&packet, &self.path, false)?;
            Vec::new()
        });
        Ok(())
    }

    /// Waits for none of the parts asked for.
    fn forget(&mut self) {
        let left = self.asked.drain(..).filter(|asked| asked.data.is_none()).map(|asked| asked.id);
        self.client.session.unheeded.extend(left);
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.taken == self.part.len() {
            let part = self.next_part().map_err(|e| std::io::Error::other(e.to_string()))?;
            (self.part, self.taken) = (part.unwrap_or_default(), 0);
        }
        let n = buf.len().min(self.part.len() - self.taken);
        buf[..n].copy_from_slice(&self.part[self.taken..self.taken + n]);
        self.taken += n;
        Ok(n)
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        self.forget();
        let session = &mut self.client.session;
        let id = session.next_id;
        session.next_id = id.wrapping_add(1);
        session.unheeded.insert(id);
        if session.write(FXP_CLOSE, &id.to_be_bytes(), &[&self.file.0]).is_err() {
            self.client.broken = true;
        }
    }
}

/// Fills `buffer` from `from`, short only at its end.
fn read_full(from: &mut dyn Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buffer.len() {
        match from.read(&mut buffer[n..]) {
            Ok(0) => break,
            Ok(read) => n += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::*;

    fn client() -> Option<Client> {
        let found = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/libexec/sftp-server",
        ]
        .into_iter()
        .find(|s| Path::new(s).exists());
        if found.is_none() {
            eprintln!("skipped: no sftp-server");
        }
        let command = vec![found?.to_owned()];
        Some(Client::open(&command, Arc::new(AtomicBool::new(false))).unwrap())
    }

    fn bytes(path: &Path) -> &[u8] {
        path.to_str().unwrap().as_bytes()
    }

    /// Bytes that differ from place to place, so that a part written at the wrong place shows.
    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| u8::try_from((i * 31 + i / 251) % 251).unwrap()).collect()
    }

    #[test]
    fn a_file_is_written_from_where_it_was_cut_and_renamed_over_its_target() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let (part, target) = (tmp.path().join("f.part"), tmp.path().join("f"));
        // More than a window of writes, and not a whole number of them.
        let source = pattern(CHUNK * 150 + 7);
        let kept = CHUNK * 3 + 100;
        // What is there goes on past where the copy resumes: that is cut off.
        let mut there = source[..kept].to_vec();
        there.extend_from_slice(b"an end no write finished");
        fs::write(&part, &there).unwrap();
        fs::write(&target, "the file it replaces").unwrap();

        assert_eq!(client.lstat(bytes(&part)).unwrap().unwrap().size, Some(there.len() as u64));
        assert_eq!(
            client.read(bytes(&part), kept as u64 - 10, 10).unwrap(),
            &source[kept - 10..kept]
        );
        let file = client.open_write(bytes(&part), false).unwrap();
        client.truncate(&file, kept as u64).unwrap();
        client.fchmod(&file, 0o640).unwrap();
        let written = AtomicU64::new(0);
        let n = client.write_from(&file, kept as u64, &mut &source[kept..], &written).unwrap();
        assert_eq!((n, written.load(Ordering::Relaxed)), ((source.len() - kept) as u64, n));
        assert!(client.fstat(&file).unwrap().is_regular());
        client.close(file).unwrap();
        client.set_mtime(bytes(&part), 1_700_000_000).unwrap();
        client.rename(bytes(&part), bytes(&target)).unwrap();

        assert_eq!(fs::read(&target).unwrap(), source);
        assert!(!part.exists());
        let meta = fs::metadata(&target).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o640);
        let mtime = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(mtime.as_secs(), 1_700_000_000);
        assert_eq!(client.lstat(bytes(&target)).unwrap().unwrap().mtime, Some(1_700_000_000));
    }

    #[test]
    fn what_is_not_there_and_what_is_in_the_way() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing");
        assert_eq!(client.lstat(bytes(&missing)).unwrap(), None);
        client.remove(bytes(&missing)).unwrap();
        // A link is told as a link, whatever it leads to.
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path(), &link).unwrap();
        let attrs = client.lstat(bytes(&link)).unwrap().unwrap();
        assert!(attrs.is_link() && !attrs.is_dir() && !attrs.is_regular());
        // A new file is one that was not there.
        let new = tmp.path().join("new");
        let file = client.open_write(bytes(&new), true).unwrap();
        client.close(file).unwrap();
        assert!(client.open_write(bytes(&new), true).is_err());
        client.mkdir(bytes(&tmp.path().join("dir"))).unwrap();
        assert!(client.lstat(bytes(&tmp.path().join("dir"))).unwrap().unwrap().is_dir());
        client.chmod(bytes(&new), 0o600).unwrap();
        assert_eq!(fs::metadata(&new).unwrap().permissions().mode() & 0o777, 0o600);
        // The directory of temporary files may itself be reached through a link (macOS).
        let resolved = fs::canonicalize(&new).unwrap();
        let dotted = tmp.path().join("dir/../new");
        assert_eq!(client.realpath(bytes(&dotted)).unwrap(), bytes(&resolved));
    }

    #[test]
    fn a_file_is_read_in_order_and_may_be_left_halfway() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f");
        // More than a window of reads, and not a whole number of them.
        let content = pattern(CHUNK * 150 + 7);
        fs::write(&path, &content).unwrap();
        let size = content.len() as u64;
        for (offset, len) in [(0, size), (100, size - 100), (5, 10), (size, 0), (0, 2 * size)] {
            let mut got = Vec::new();
            client.reader(bytes(&path), offset, len).unwrap().read_to_end(&mut got).unwrap();
            let from = usize::try_from(offset).unwrap();
            let to = content.len().min(from + usize::try_from(len).unwrap());
            assert!(got == content[from..to], "{len} from {offset}");
        }
        // The answers still to come are not taken for those of what is asked next.
        for _ in 0..3 {
            let mut some = [0u8; 10];
            client.reader(bytes(&path), 0, size).unwrap().read_exact(&mut some).unwrap();
            assert_eq!(some, content[..10]);
            assert_eq!(client.lstat(bytes(&path)).unwrap().unwrap().size, Some(size));
        }
        assert!(client.reader(bytes(&tmp.path().join("missing")), 0, 1).is_err());
        assert!(!client.broken());
    }

    #[test]
    fn lanes_give_a_file_between_them() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f");
        let stripe = usize::try_from(STRIPE).unwrap();
        let content = pattern(stripe * 5 + 1234);
        fs::write(&path, &content).unwrap();
        for (offset, count) in [(0, 1), (0, 3), (777, 4), (stripe * 4 + 1, 4)] {
            let mut whole = vec![0; content.len() - offset];
            for number in 0..count {
                let lane = Lane { number: number as u64, count: count as u64 };
                let mut got = Vec::new();
                let len = whole.len() as u64;
                let mut reader = client.lane(bytes(&path), offset as u64, len, lane).unwrap();
                reader.read_to_end(&mut got).unwrap();
                let mut got = &got[..];
                for part in whole.chunks_mut(stripe).skip(number).step_by(count) {
                    let (this, rest) = got.split_at(part.len());
                    part.copy_from_slice(this);
                    got = rest;
                }
                assert_eq!(got, b"");
            }
            assert!(whole == content[offset..], "{count} from {offset}");
        }
    }

    /// A source that gives `good` bytes and then fails.
    struct Failing(usize);

    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0 == 0 {
                return Err(std::io::Error::other("the source broke"));
            }
            let n = buf.len().min(self.0);
            buf[..n].fill(7);
            self.0 -= n;
            Ok(n)
        }
    }

    #[test]
    fn a_source_that_fails_leaves_the_file_whole_up_to_what_it_gave() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("f.part");
        let file = client.open_write(bytes(&part), false).unwrap();
        let written = AtomicU64::new(0);
        let good = CHUNK * 5;
        let end = client.write_from(&file, 0, &mut Failing(good), &written).unwrap_err();
        assert!(end.failure.to_string().contains("the source broke"), "{:?}", end.failure);
        assert_eq!(end.whole_to, Some(good as u64));
        assert_eq!(written.load(Ordering::Relaxed), good as u64);
        client.close(file).unwrap();
        assert_eq!(fs::read(&part).unwrap(), vec![7u8; good]);
    }

    #[test]
    fn a_stopped_write_sends_no_more_and_says_where_the_file_ends() {
        let Some(mut client) = client() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("f.part");
        let file = client.open_write(bytes(&part), false).unwrap();
        client.stop.store(true, Ordering::Relaxed);
        let end = client.write_from(&file, 0, &mut &pattern(CHUNK * 4)[..], &AtomicU64::new(0));
        let stopped = WriteEnd { failure: Failure::Stopped, whole_to: Some(0), source: false };
        assert_eq!(end, Err(stopped));
        // What must still be done is done all the same.
        assert!(client.fstat(&file).is_err() && client.broken());
    }
}
