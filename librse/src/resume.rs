//! Copies that resume: a file is written to its name plus a suffix, next to its target,
//! and renamed once complete and checked, as rsync `--partial` does. What an interrupted
//! copy left is resumed by the next one of the same file.
//!
//! That needs a target that can be appended to, a [`Target`]: this machine's disk
//! ([`Local`]), and a server reached over sftp ([`Sftp`]), in a session of our own.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::Failure;
use crate::sftp;

#[cfg(feature = "rclone-api")]
mod apart;
#[cfg(feature = "rclone-api")]
pub mod copy;
#[cfg(feature = "rclone-api")]
mod lanes;
#[cfg(feature = "rclone-api")]
pub mod spec;
#[cfg(feature = "rclone-api")]
mod sums;

/// A number no other copy of this program has, nor one of another likely.
#[cfg(feature = "rclone-api")]
fn unique() -> u64 {
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::from(d.subsec_nanos()) ^ d.as_secs().rotate_left(32));
    now ^ (u64::from(std::process::id()) << 20) ^ COPIES.fetch_add(1, Ordering::Relaxed)
}

/// The nine read, write and execute bits: the permissions a copy gives.
pub const PERM_BITS: u32 = 0o777;
/// The bits a partial file keeps for its owner until it is complete.
pub const OWNER_RW: u32 = 0o600;

/// What kind of thing a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Link,
    Other,
}

/// What a target says of a path, following no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub size: u64,
    /// The nine permission bits.
    pub mode: u32,
    /// The modification time, since 1970.
    pub mtime: Duration,
}

/// Why a write did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteFailed {
    pub failure: Failure,
    /// Trying again may go on where this stopped: the source or the connection failed,
    /// not what the target said of the file.
    pub retry: bool,
}

impl From<Failure> for WriteFailed {
    fn from(failure: Failure) -> Self {
        Self { failure, retry: false }
    }
}

/// Where partial files are written: something that can be appended to. Paths are whole,
/// as the target names them ([`Target::resolve`]).
pub trait Target: Send {
    /// `path` as the target names it from its root; a relative one starts where the
    /// target does (a server's login directory).
    fn resolve(&mut self, path: &str) -> Result<String, Failure>;
    /// What `path` is, following no link; `None` when nothing is there.
    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Failure>;
    /// Opens the file `path` to read `len` bytes of it from `offset`, in order.
    fn open<'a>(
        &'a mut self,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure>;
    /// As [`Target::open`], giving only the stripes of `lane`, where several sessions
    /// can read a file together ([`sftp::Client::lane`]).
    fn open_lane<'a>(
        &'a mut self,
        path: &str,
        offset: u64,
        len: u64,
        lane: sftp::Lane,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure> {
        match lane {
            sftp::Lane::ONLY => self.open(path, offset, len),
            _ => Err(Failure::Internal),
        }
    }
    /// `len` bytes of the file `path` from `offset`; fewer when it ends before.
    fn read(&mut self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>, Failure> {
        let mut data = Vec::with_capacity(len);
        let read = self.open(path, offset, len as u64)?.read_to_end(&mut data);
        read.map_err(|e| said("reading", path, &e)).map(|_| data)
    }
    /// Makes the file `path`, which is not there (`offset` `None`; one that is there is
    /// an error), or cuts it at `offset`, making it when it is not there, and writes what
    /// `from` gives after it, counting in `written`. With `mode`, the file gets those
    /// permissions before anything is written. A file that is not a regular one is
    /// refused. After a failure the file ends where it is whole.
    fn write(
        &mut self,
        path: &str,
        offset: Option<u64>,
        from: &mut dyn Read,
        mode: Option<u32>,
        written: &AtomicU64,
    ) -> Result<u64, WriteFailed>;
    /// Whether being stopped ends what the target does: off for what must still be done
    /// once a copy is stopped.
    fn heed(&mut self, stop: bool);
    /// How far before its end a partial file may have a hole after a write that was cut
    /// off: resuming starts that far back.
    fn slack(&self) -> u64;
    /// How exactly the target keeps a modification time.
    fn precision(&self) -> Duration;
    fn set_mtime(&mut self, path: &str, mtime: Duration) -> Result<(), Failure>;
    /// Gives `path` the permissions `mode`, unless it is a link.
    fn chmod(&mut self, path: &str, mode: u32) -> Result<(), Failure>;
    /// Gives `from` the name `to`, in place of a file that is there.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Failure>;
    /// Removes the file `path`; one that is not there is no error.
    fn remove(&mut self, path: &str) -> Result<(), Failure>;
    /// Makes `to`, which is not there, a copy of `from` that shares its data, as some
    /// file systems can (btrfs, XFS, APFS). `false` when that cannot be done.
    fn clone_file(&mut self, _from: &str, _to: &str) -> bool {
        false
    }
    /// Makes the directory `path` and those above it that are missing.
    fn mkdirs(&mut self, path: &str) -> Result<(), Failure>;
    /// Makes the file `path`, which must not be there, and removes it again: the
    /// permissions it got, which tell the target's umask.
    fn probe(&mut self, path: &str) -> Result<u32, Failure>;
}

fn said(what: &str, path: &str, e: &io::Error) -> Failure {
    Failure::Said(format!("{what} {path:?}: {e}"))
}

/// The error for a partial file that is not a regular file, such as a link to another
/// file, which writing would change instead.
fn not_regular(path: &str) -> Failure {
    Failure::Said(format!(
        "refusing to write {path:?}: not a regular file; remove it to copy the file again"
    ))
}

/// This machine's disk.
#[derive(Debug, Default)]
pub struct Local {
    stop: Arc<AtomicBool>,
}

impl Local {
    /// Setting `stop` ends a write under way.
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self { stop }
    }

    /// Opens `path` to be written from `offset` on, where it is cut, or a new file, giving
    /// it `mode` first; the writing starts there.
    fn open_write(path: &str, offset: Option<u64>, mode: Option<u32>) -> Result<File, Failure> {
        use rustix::fs::OFlags;
        if offset.is_some()
            && fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file())
        {
            return Err(not_regular(path));
        }
        // NONBLOCK: a FIFO put there since fails to open instead of waiting for a reader.
        let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits();
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .create_new(offset.is_none())
            .truncate(false)
            .custom_flags(i32::try_from(flags).map_err(|_| Failure::Internal)?)
            .mode(0o666)
            .open(path)
            .map_err(|e| said("opening", path, &e))?;
        if offset.is_some()
            && !file.metadata().map_err(|e| said("reading", path, &e))?.file_type().is_file()
        {
            return Err(not_regular(path));
        }
        if let Some(mode) = mode {
            file.set_permissions(fs::Permissions::from_mode(mode & PERM_BITS))
                .map_err(|e| said("setting the permissions of", path, &e))?;
        }
        if let Some(offset) = offset {
            file.set_len(offset)
                .and_then(|()| file.seek(SeekFrom::Start(offset)))
                .map_err(|e| said("cutting", path, &e))?;
        }
        Ok(file)
    }
}

fn local_stat(meta: &fs::Metadata) -> Stat {
    let kind = meta.file_type();
    let kind = if kind.is_symlink() {
        Kind::Link
    } else if kind.is_dir() {
        Kind::Dir
    } else if kind.is_file() {
        Kind::File
    } else {
        Kind::Other
    };
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    Stat { kind, size: meta.len(), mode: meta.mode() & PERM_BITS, mtime: mtime.unwrap_or_default() }
}

impl Target for Local {
    fn resolve(&mut self, path: &str) -> Result<String, Failure> {
        Ok(path.to_owned())
    }

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Failure> {
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(local_stat(&meta))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(said("reading", path, &e)),
        }
    }

    fn open<'a>(
        &'a mut self,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure> {
        let open = || -> io::Result<File> {
            // Does not wait where a FIFO has taken the file's place.
            let flags = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits());
            let flags = flags.map_err(io::Error::other)?;
            let mut file = File::options().read(true).custom_flags(flags).open(path)?;
            if !file.metadata()?.is_file() {
                return Err(io::Error::other("not a regular file"));
            }
            file.seek(SeekFrom::Start(offset))?;
            Ok(file)
        };
        Ok(Box::new(open().map_err(|e| said("opening", path, &e))?.take(len)))
    }

    fn write(
        &mut self,
        path: &str,
        offset: Option<u64>,
        from: &mut dyn Read,
        mode: Option<u32>,
        written: &AtomicU64,
    ) -> Result<u64, WriteFailed> {
        let mut file = Self::open_write(path, offset, mode)?;
        let mut buffer = vec![0u8; 128 * 1024];
        let mut total = 0u64;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Failure::Stopped.into());
            }
            let n = match from.read(&mut buffer) {
                Ok(0) => return Ok(total),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let failure = Failure::Said(format!("reading the source: {e}"));
                    return Err(WriteFailed { failure, retry: true });
                }
            };
            file.write_all(&buffer[..n]).map_err(|e| said("writing", path, &e))?;
            total += n as u64;
            written.fetch_add(n as u64, Ordering::Relaxed);
        }
    }

    /// Only a write is ended by a stop, and nothing writes once stopped.
    fn heed(&mut self, _stop: bool) {}

    /// Writes to a local file go out in order: whatever is there was written.
    fn slack(&self) -> u64 {
        0
    }

    fn precision(&self) -> Duration {
        Duration::from_nanos(1)
    }

    fn set_mtime(&mut self, path: &str, mtime: Duration) -> Result<(), Failure> {
        use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, UTIME_OMIT, utimensat};
        let times = Timestamps {
            last_access: Timespec { tv_sec: 0, tv_nsec: UTIME_OMIT },
            last_modification: Timespec {
                tv_sec: i64::try_from(mtime.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: mtime.subsec_nanos().into(),
            },
        };
        utimensat(CWD, path, &times, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|e| said("setting the time of", path, &e.into()))
    }

    fn chmod(&mut self, path: &str, mode: u32) -> Result<(), Failure> {
        let meta = fs::symlink_metadata(path).map_err(|e| said("reading", path, &e))?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode & PERM_BITS))
            .map_err(|e| said("setting the permissions of", path, &e))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Failure> {
        fs::rename(from, to).map_err(|e| said("renaming", from, &e))
    }

    fn remove(&mut self, path: &str) -> Result<(), Failure> {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(said("removing", path, &e)),
            _ => Ok(()),
        }
    }

    #[cfg(target_os = "linux")]
    fn clone_file(&mut self, from: &str, to: &str) -> bool {
        let clone = || -> io::Result<()> {
            let from = File::open(from)?;
            let new = OpenOptions::new().write(true).create_new(true).mode(OWNER_RW).open(to)?;
            let cloned = rustix::fs::ioctl_ficlone(&new, &from);
            if cloned.is_err() {
                let _ = fs::remove_file(to);
            }
            Ok(cloned?)
        };
        clone().is_ok()
    }

    #[cfg(target_os = "macos")]
    fn clone_file(&mut self, from: &str, to: &str) -> bool {
        use rustix::fs::{CWD, CloneFlags, fclonefileat};
        File::open(from)
            .is_ok_and(|from| fclonefileat(&from, CWD, to, CloneFlags::NOOWNERCOPY).is_ok())
    }

    fn mkdirs(&mut self, path: &str) -> Result<(), Failure> {
        fs::create_dir_all(path).map_err(|e| said("making", path, &e))
    }

    fn probe(&mut self, path: &str) -> Result<u32, Failure> {
        use rustix::fs::OFlags;
        let flags = i32::try_from(OFlags::NOFOLLOW.bits()).map_err(|_| Failure::Internal)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(flags)
            .mode(0o666)
            .open(path)
            .map_err(|e| said("making", path, &e))?;
        let meta = file.metadata();
        drop(file);
        let _ = fs::remove_file(path);
        meta.map(|meta| meta.mode() & PERM_BITS).map_err(|e| said("reading", path, &e))
    }
}

/// A server reached over sftp, in sessions of our own: one at a time, started when it is
/// first needed, and again after one was lost.
pub struct Sftp {
    command: Vec<String>,
    stop: Arc<AtomicBool>,
    chunk: usize,
    window: usize,
    heeds: bool,
    client: Option<sftp::Client>,
}

impl Sftp {
    /// Through `command`, which speaks sftp on its standard input and output
    /// ([`sftp::subsystem`]). Setting `stop` ends whatever it waits for.
    pub fn new(command: Vec<String>, stop: Arc<AtomicBool>) -> Self {
        Self { command, stop, chunk: sftp::CHUNK, window: sftp::WINDOW, heeds: true, client: None }
    }

    /// Writes carry `chunk` bytes, `window` of them under way at once.
    #[must_use]
    pub fn writing(mut self, chunk: usize, window: usize) -> Self {
        (self.chunk, self.window) = (chunk, window);
        self
    }

    fn client(&mut self) -> Result<&mut sftp::Client, Failure> {
        if self.client.as_ref().is_some_and(sftp::Client::broken) {
            self.client = None;
        }
        if self.client.is_none() {
            // Once stopped, what is still to do gets a session all the same.
            let stop = if self.heeds { self.stop.clone() } else { Arc::default() };
            let mut client =
                sftp::Client::open(&self.command, stop)?.writing(self.chunk, self.window);
            client.heed(self.heeds);
            self.client = Some(client);
        }
        self.client.as_mut().ok_or(Failure::Internal)
    }
}

fn sftp_stat(attrs: &sftp::Attrs) -> Stat {
    let kind = if attrs.is_link() {
        Kind::Link
    } else if attrs.is_dir() {
        Kind::Dir
    } else if attrs.is_regular() {
        Kind::File
    } else {
        Kind::Other
    };
    Stat {
        kind,
        size: attrs.size.unwrap_or(0),
        mode: attrs.mode.unwrap_or(0) & PERM_BITS,
        mtime: Duration::from_secs(u64::from(attrs.mtime.unwrap_or(0))),
    }
}

impl Target for Sftp {
    fn resolve(&mut self, path: &str) -> Result<String, Failure> {
        if Path::new(path).is_absolute() {
            return Ok(path.to_owned());
        }
        let at = if path.is_empty() { "." } else { path };
        let resolved = self.client()?.realpath(at.as_bytes())?;
        String::from_utf8(resolved)
            .map_err(|_| Failure::Said(format!("the server's name for {path:?} is not text")))
    }

    fn stat(&mut self, path: &str) -> Result<Option<Stat>, Failure> {
        Ok(self.client()?.lstat(path.as_bytes())?.map(|attrs| sftp_stat(&attrs)))
    }

    fn open<'a>(
        &'a mut self,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure> {
        self.open_lane(path, offset, len, sftp::Lane::ONLY)
    }

    fn open_lane<'a>(
        &'a mut self,
        path: &str,
        offset: u64,
        len: u64,
        lane: sftp::Lane,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure> {
        Ok(Box::new(self.client()?.lane(path.as_bytes(), offset, len, lane)?))
    }

    fn write(
        &mut self,
        path: &str,
        offset: Option<u64>,
        from: &mut dyn Read,
        mode: Option<u32>,
        written: &AtomicU64,
    ) -> Result<u64, WriteFailed> {
        // A session that cannot be had may be had later.
        let lost = |failure| WriteFailed { retry: failure != Failure::Stopped, failure };
        let heeds = self.heeds;
        let client = self.client().map_err(lost)?;
        if offset.is_some()
            && client.lstat(path.as_bytes())?.is_some_and(|attrs| !attrs.is_regular())
        {
            return Err(not_regular(path).into());
        }
        let file = client.open_write(path.as_bytes(), offset.is_none())?;
        let cut = match offset {
            Some(offset) => client
                .fstat(&file)
                .and_then(|attrs| if attrs.is_regular() { Ok(()) } else { Err(not_regular(path)) })
                .and_then(|()| client.truncate(&file, offset)),
            None => Ok(()),
        };
        let offset = offset.unwrap_or(0);
        let prepared = cut.and_then(|()| mode.map_or(Ok(()), |mode| client.fchmod(&file, mode)));
        if let Err(e) = prepared {
            let _ = client.close(file);
            return Err(e.into());
        }
        match client.write_from(&file, offset, from, written) {
            Ok(n) => Ok(client.close(file).map(|()| n)?),
            Err(end) => {
                // The writes that went through may not end where the file now does; it
                // is cut there even when stopped.
                if let Some(whole_to) = end.whole_to {
                    client.heed(false);
                    let _ = client.truncate(&file, whole_to);
                    let _ = client.close(file);
                    client.heed(heeds);
                }
                let retry =
                    end.failure != Failure::Stopped && (end.source || end.whole_to.is_none());
                Err(WriteFailed { failure: end.failure, retry })
            }
        }
    }

    fn heed(&mut self, stop: bool) {
        self.heeds = stop;
        if let Some(client) = &mut self.client {
            client.heed(stop);
        }
    }

    fn slack(&self) -> u64 {
        (self.chunk.clamp(1024, 255 * 1024) * self.window.clamp(1, 1024)) as u64
    }

    fn precision(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn set_mtime(&mut self, path: &str, mtime: Duration) -> Result<(), Failure> {
        let secs = u32::try_from(mtime.as_secs()).unwrap_or(u32::MAX);
        self.client()?.set_mtime(path.as_bytes(), secs)
    }

    fn chmod(&mut self, path: &str, mode: u32) -> Result<(), Failure> {
        let client = self.client()?;
        match client.lstat(path.as_bytes())? {
            Some(attrs) if attrs.is_link() => Ok(()),
            _ => client.chmod(path.as_bytes(), mode & PERM_BITS),
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Failure> {
        self.client()?.rename(from.as_bytes(), to.as_bytes())
    }

    fn remove(&mut self, path: &str) -> Result<(), Failure> {
        self.client()?.remove(path.as_bytes())
    }

    fn mkdirs(&mut self, path: &str) -> Result<(), Failure> {
        // From the top down, all asked about first: a server may refuse to make what is
        // there with an error that says no more than "failure".
        let client = self.client()?;
        let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
        let dirs: Vec<_> = ends
            .map(|end| &path.as_bytes()[..end])
            .filter(|dir| dir.last().is_some_and(|last| *last != b'/'))
            .collect();
        let mut missing = dirs.len();
        for (at, there) in client.lstats(&dirs)?.into_iter().enumerate() {
            if there?.is_none() {
                missing = at;
                break;
            }
        }
        for dir in &dirs[missing..] {
            // Another copy may have made it meanwhile.
            if let Err(e) = client.mkdir(dir)
                && client.lstat(dir)?.is_none()
            {
                return Err(e);
            }
        }
        Ok(())
    }

    fn probe(&mut self, path: &str) -> Result<u32, Failure> {
        let client = self.client()?;
        let file = client.open_write(path.as_bytes(), true)?;
        let attrs = client.fstat_and_remove(file, path.as_bytes())?;
        Ok(attrs.mode.unwrap_or(0) & PERM_BITS)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn sftp_server() -> Option<Sftp> {
        let found = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/libexec/sftp-server",
        ]
        .into_iter()
        .find(|s| Path::new(s).exists())?;
        Some(Sftp::new(vec![found.to_owned()], Arc::default()))
    }

    /// Every kind of target there is here.
    fn targets() -> Vec<Box<dyn Target>> {
        let mut all: Vec<Box<dyn Target>> = vec![Box::new(Local::default())];
        match sftp_server() {
            Some(server) => all.push(Box::new(server)),
            None => eprintln!("skipped for sftp: no sftp-server"),
        }
        all
    }

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    #[test]
    fn a_partial_file_is_cut_written_on_and_put_in_place() {
        for mut target in targets() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("a/b");
            target.mkdirs(text(&dir)).unwrap();
            target.mkdirs(text(&dir)).unwrap();
            let (part, whole) = (dir.join("f.part"), dir.join("f"));
            fs::write(&part, b"0123456789 and an end to cut").unwrap();
            fs::write(&whole, b"replaced").unwrap();
            assert_eq!(target.read(text(&part), 6, 4).unwrap(), b"6789");
            let written = AtomicU64::new(0);
            let n = target.write(text(&part), Some(10), &mut &b"abcdef"[..], Some(0o640), &written);
            assert_eq!((n, written.load(Ordering::Relaxed)), (Ok(6), 6));
            let stat = target.stat(text(&part)).unwrap().unwrap();
            assert_eq!((stat.kind, stat.size, stat.mode), (Kind::File, 16, 0o640));
            target.set_mtime(text(&part), Duration::from_secs(1_700_000_000)).unwrap();
            target.rename(text(&part), text(&whole)).unwrap();
            assert_eq!(fs::read(&whole).unwrap(), b"0123456789abcdef");
            let stat = target.stat(text(&whole)).unwrap().unwrap();
            assert_eq!(stat.mtime, Duration::from_secs(1_700_000_000));
            target.chmod(text(&whole), 0o600).unwrap();
            assert_eq!(target.stat(text(&whole)).unwrap().unwrap().mode, 0o600);
            target.remove(text(&whole)).unwrap();
            target.remove(text(&whole)).unwrap();
            assert_eq!(target.stat(text(&whole)).unwrap(), None);
        }
    }

    #[test]
    fn what_is_not_a_regular_file_is_never_written() {
        for mut target in targets() {
            let tmp = tempfile::tempdir().unwrap();
            let (kept, link) = (tmp.path().join("kept"), tmp.path().join("f.part"));
            fs::write(&kept, b"kept").unwrap();
            symlink(&kept, &link).unwrap();
            let end = target.write(text(&link), Some(0), &mut &b"x"[..], None, &AtomicU64::new(0));
            assert!(end.unwrap_err().failure.to_string().contains("not a regular file"));
            assert_eq!(fs::read(&kept).unwrap(), b"kept");
            // A link's permissions are those of what it leads to: left alone.
            target.chmod(text(&link), 0o600).unwrap();
            assert_eq!(target.stat(text(&link)).unwrap().unwrap().kind, Kind::Link);
            let dir = tmp.path().join("dir");
            fs::create_dir(&dir).unwrap();
            assert!(
                target
                    .write(text(&dir), Some(0), &mut &b"x"[..], None, &AtomicU64::new(0))
                    .is_err()
            );
            // As a new file, nothing may be there, a file and a link included.
            for taken in [&kept, &link, &dir] {
                let end = target.write(text(taken), None, &mut &b"x"[..], None, &AtomicU64::new(0));
                assert!(end.is_err(), "{taken:?}");
            }
            assert_eq!(target.stat(text(&dir)).unwrap().unwrap().kind, Kind::Dir);
        }
    }

    #[test]
    fn a_probe_tells_the_permissions_a_new_file_gets_and_leaves_nothing() {
        for mut target in targets() {
            let tmp = tempfile::tempdir().unwrap();
            let probe = tmp.path().join(".probe");
            let mode = target.probe(text(&probe)).unwrap();
            assert_eq!(mode & 0o600, 0o600, "{mode:o}");
            assert!(!probe.exists());
            fs::write(&probe, b"taken").unwrap();
            assert!(target.probe(text(&probe)).is_err());
            assert_eq!(fs::read(&probe).unwrap(), b"taken");
        }
    }
}
