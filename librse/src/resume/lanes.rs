//! A large file of a server read over several sessions at once, a stripe over each in
//! turn, and given in order.
//!
//! ssh holds each session to 2 MiB under way, so that over a connection with a round trip
//! of 20 ms one session gives at most 100 MiB/s. Only the source is read so: a partial
//! file stays whole up to its end, which is what resuming it rests on.

use std::io::{self, Read};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::Scope;

use super::Target;
use crate::sftp::{Lane, STRIPE};

/// The most sessions that read one server's files, those of the files copied side by
/// side included: with the copy's others they stay within the 10 sshd allows one login.
pub const SESSIONS: usize = 4;
/// Less than this is read over one session: more take a few round trips to start.
pub const LARGE: u64 = 32 << 20;

/// How much is handed over at a time, and how many of those may wait in each lane.
const BLOCK: usize = 256 * 1024;
const WAITING: usize = 8;

/// What one lane gives: its stripes, one after another.
struct Stream {
    blocks: Receiver<io::Result<Vec<u8>>>,
    /// The block being given, and how much of it was.
    block: Vec<u8>,
    taken: usize,
}

/// The file, given in order.
pub struct Lanes {
    streams: Vec<Stream>,
    /// The lane being given, and how much of its stripe is left.
    current: usize,
    left: u64,
}

impl Lanes {
    /// Reads `len` bytes of `path` from `offset` over all of `targets`, each on a thread
    /// of `scope`. Dropping it ends them.
    pub fn read<'scope>(
        scope: &'scope Scope<'scope, '_>,
        targets: Vec<&'scope mut (dyn Target + 'static)>,
        path: &str,
        offset: u64,
        len: u64,
    ) -> Self {
        let count = targets.len() as u64;
        let streams = targets.into_iter().zip(0..).map(|(target, number)| {
            let (give, blocks) = sync_channel(WAITING);
            let path = path.to_owned();
            scope.spawn(move || {
                let lane = Lane { number, count };
                if let Err(e) = give_lane(target, &path, offset, len, lane, &give) {
                    // Nobody waits for it once the copy has ended.
                    let _ = give.send(Err(e));
                }
            });
            Stream { blocks, block: Vec::new(), taken: 0 }
        });
        Self { streams: streams.collect(), current: 0, left: STRIPE }
    }
}

fn give_lane(
    target: &mut dyn Target,
    path: &str,
    offset: u64,
    len: u64,
    lane: Lane,
    give: &SyncSender<io::Result<Vec<u8>>>,
) -> io::Result<()> {
    let from = target.open_lane(path, offset, len, lane);
    let mut from = from.map_err(|e| io::Error::other(e.to_string()))?;
    loop {
        let mut block = Vec::with_capacity(BLOCK);
        let n = (&mut from).take(BLOCK as u64).read_to_end(&mut block)?;
        if n == 0 || give.send(Ok(block)).is_err() {
            return Ok(());
        }
    }
}

impl Read for Lanes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            (self.current, self.left) = ((self.current + 1) % self.streams.len(), STRIPE);
        }
        let Some(Stream { blocks, block, taken }) = self.streams.get_mut(self.current) else {
            return Ok(0);
        };
        if *taken == block.len() {
            // A lane that has ended is at the end of the file.
            let Ok(next) = blocks.recv() else { return Ok(0) };
            (*block, *taken) = (next?, 0);
        }
        let left = usize::try_from(self.left).unwrap_or(usize::MAX);
        let n = buf.len().min(block.len() - *taken).min(left);
        buf[..n].copy_from_slice(&block[*taken..*taken + n]);
        *taken += n;
        self.left -= n as u64;
        Ok(n)
    }
}
