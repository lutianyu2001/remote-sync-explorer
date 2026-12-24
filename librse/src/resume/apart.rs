//! A large file read through rclone over several connections at once, each part written at
//! its place in a file of this machine.
//!
//! A connection is held by TCP's window, and by what the server gives one. Resuming rests
//! on a partial file being whole up to its end, so where the copy stops before its own,
//! the file is cut to where it is whole. One left by a crash is told by its modification
//! time, as any other, and is not resumed.

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// The smallest part, which each connection starts with, and the largest.
const SMALLEST: u64 = 16 << 20;
const LARGEST: u64 = 256 << 20;
/// How long a part is to take, by the speed of the one before it. Each costs a few round
/// trips, and with FTP a login; those under way when a copy stops are lost.
const PART_MILLIS: u64 = 2000;

/// Opens a part of the source: from where, and how many bytes.
pub type Open<'a> = dyn Fn(u64, u64) -> io::Result<Box<dyn Read + Send>> + Sync + 'a;

/// A part of the file, and how much of it was written.
struct Part {
    at: u64,
    len: u64,
    got: u64,
}

/// The parts given out so far, in their order in the file.
struct Parts {
    given: Vec<Part>,
    next: u64,
    end: u64,
    connections: u64,
    /// What each connection gets of the end of the file, once that is in sight.
    share: Option<u64>,
}

impl Parts {
    /// The next part, of `size` bytes. What is left once a part of that size for each
    /// connection covers it is shared out evenly, so that they end together, each after
    /// one part more.
    fn give(&mut self, size: u64) -> Option<(usize, u64, u64)> {
        let left = self.end - self.next;
        if left == 0 {
            return None;
        }
        if self.share.is_none() && left <= size.saturating_mul(self.connections) {
            self.share = Some(left.div_ceil(self.connections).max(SMALLEST));
        }
        let len = self.share.unwrap_or(size).min(left);
        let at = self.next;
        self.next += len;
        self.given.push(Part { at, len, got: 0 });
        Some((self.given.len() - 1, at, len))
    }

    /// Up to where the file is whole, from the first part on.
    fn whole_to(&self, start: u64) -> u64 {
        let mut to = start;
        for part in &self.given {
            to = part.at + part.got;
            if part.got < part.len {
                break;
            }
        }
        to
    }
}

fn locked(parts: &Mutex<Parts>) -> MutexGuard<'_, Parts> {
    parts.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `len` bytes of the source from `offset` to their place in `file`, over
/// `connections` at once, counting in `written`. Returns how many bytes from `offset` on
/// are whole, where `file` then ends, and why there are not `len`, where the reason is
/// not the source's.
pub fn write(
    file: &File,
    (offset, len): (u64, u64),
    connections: u64,
    open: &Open<'_>,
    stop: &AtomicBool,
    written: &AtomicU64,
) -> io::Result<(u64, Option<io::Error>)> {
    let end = offset + len;
    let parts =
        Mutex::new(Parts { given: Vec::new(), next: offset, end, connections, share: None });
    // Where the first part starts that ended early: what comes after it is of no use.
    let ended = AtomicU64::new(u64::MAX);
    let failure = Mutex::new(None);
    let begun = written.load(Ordering::Relaxed);
    let work = || {
        let mut size = SMALLEST;
        while ended.load(Ordering::Relaxed) == u64::MAX {
            let Some((number, at, len)) = locked(&parts).give(size) else { break };
            let mut since = Instant::now();
            let mut got = 0;
            let mut copy = || -> Result<(), Option<io::Error>> {
                // What fails to open is as good as a source that ends.
                let mut from = open(at, len).map_err(|_| None)?;
                since = Instant::now();
                let mut buffer = vec![0u8; 128 * 1024];
                while !stop.load(Ordering::Relaxed) && ended.load(Ordering::Relaxed) > at {
                    let n = match from.read(&mut buffer) {
                        // Read up to here also when all of it has come: by then rclone
                        // has its connection back, and the next part needs no new one.
                        Ok(0) => break,
                        Ok(n) => n.min(usize::try_from(len - got).unwrap_or(n)),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) if got == len => break,
                        Err(_) => return Err(None),
                    };
                    // More than was asked for.
                    if n == 0 {
                        break;
                    }
                    file.write_all_at(&buffer[..n], at + got).map_err(Some)?;
                    got += n as u64;
                    written.fetch_add(n as u64, Ordering::Relaxed);
                }
                Ok(())
            };
            if let Err(Some(e)) = copy() {
                failure.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
            }
            locked(&parts).given[number].got = got;
            if got < len {
                ended.fetch_min(at, Ordering::Relaxed);
            }
            let millis = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
            size = (len.saturating_mul(PART_MILLIS) / millis.max(1)).clamp(SMALLEST, LARGEST);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..connections {
            scope.spawn(work);
        }
        work();
    });
    let whole_to = locked(&parts).whole_to(offset);
    if whole_to < end {
        file.set_len(whole_to)?;
        written.store(begun + (whole_to - offset), Ordering::Relaxed);
    }
    Ok((whole_to - offset, failure.into_inner().unwrap_or_else(PoisonError::into_inner)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const MIB: u64 = 1 << 20;

    /// Copies 100 MiB from 3 MiB on, the source ending at `ends` in the part that holds it.
    fn copy(ends: u64) -> (u64, Vec<u8>, Vec<u8>, u64) {
        let size = usize::try_from(100 * MIB).unwrap();
        let source: Vec<u8> =
            (0..size).map(|i| ((i ^ (i >> 16)) % 251).try_into().unwrap()).collect();
        let tmp = tempfile::NamedTempFile::new().unwrap();
        let offset = 3 * MIB;
        let start = usize::try_from(offset).unwrap();
        tmp.as_file().write_all_at(&source[..start], 0).unwrap();
        let open = |at: u64, len: u64| -> io::Result<Box<dyn Read + Send>> {
            let to = if at < ends { (at + len).min(ends) } else { at + len };
            let part = usize::try_from(at).unwrap()..usize::try_from(to).unwrap();
            Ok(Box::new(io::Cursor::new(source[part].to_vec())))
        };
        let written = AtomicU64::new(offset);
        let range = (offset, 100 * MIB - offset);
        let (n, failure) =
            write(tmp.as_file(), range, 4, &open, &AtomicBool::new(false), &written).unwrap();
        assert!(failure.is_none());
        let got = std::fs::read(tmp.path()).unwrap();
        (n, got, source, written.into_inner())
    }

    #[test]
    fn a_file_is_put_together_from_its_parts() {
        let (n, got, source, written) = copy(100 * MIB);
        assert_eq!((n, written), (97 * MIB, 100 * MIB));
        assert!(got == source, "the copy differs");
    }

    #[test]
    fn the_end_of_a_file_is_shared_out_evenly() {
        let mut parts =
            Parts { given: Vec::new(), next: 0, end: 512 * MIB, connections: 4, share: None };
        let mut sizes = Vec::new();
        for size in [SMALLEST; 4].into_iter().chain([120 * MIB; 8]) {
            sizes.extend(parts.give(size).map(|(_, _, len)| len / MIB));
        }
        assert_eq!(sizes, [16, 16, 16, 16, 112, 112, 112, 112]);
    }

    /// Whatever arrived after it, the file ends where it is no longer whole.
    #[test]
    fn a_file_whose_source_ends_early_is_cut_to_what_is_whole() {
        let (n, got, source, written) = copy(30 * MIB + 5);
        assert_eq!((n, written), (27 * MIB + 5, 30 * MIB + 5));
        assert!(got == source[..got.len()], "the copy differs");
        assert_eq!(got.len() as u64, 30 * MIB + 5);
    }
}
