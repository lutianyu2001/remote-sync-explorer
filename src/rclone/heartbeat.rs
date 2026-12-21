//! ssh's own keepalives on a master connection rse opened, read from the master's log.
//!
//! At `-vvv` ssh logs each packet but channel data it sends and receives: a keepalive is
//! `debug3: send packet: type 80`, and any answer from the server a `debug3: receive
//! packet: type …` line (seen with OpenSSH 9.6p1). ssh sends a keepalive after
//! `ServerAliveInterval` without a word from the server, another each interval while
//! none comes, and gives up after `ServerAliveCountMax` of them, logging `Timeout, server
//! … not responding.`. The watcher tells how many are unanswered, and when the latest
//! one's wait ends.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How the keepalives of a master connection stand while one goes unanswered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beat {
    /// Keepalives sent without an answer, the latest included: 1 to `of`.
    pub unanswered: u32,
    /// How many ssh sends before it gives up.
    pub of: u32,
    /// When the latest one's wait ends: ssh then sends the next, or gives up.
    pub ends: Instant,
}

/// Told the fs names a master serves and how its keepalives stand: `Some` while one is
/// unanswered past [`GRACE`], `None` once answered or once the connection is gone.
pub type Sink = dyn Fn(&[String], Option<Beat>) + Send + Sync;

/// A keepalive's answer normally comes within this (or half the interval, if less);
/// one later is told.
const GRACE: Duration = Duration::from_secs(2);
/// How often the log is read.
const POLL: Duration = Duration::from_millis(250);
/// The log is emptied past this size. ssh appends to it, so only what it writes between
/// a read and the emptying is lost.
const LOG_MAX: u64 = 1 << 20;

/// What the log has said so far.
#[derive(Debug, Default)]
pub struct Tracker {
    unanswered: u32,
    /// When the first unanswered keepalive was read.
    first: Option<Instant>,
    /// When the latest unanswered keepalive was read.
    sent: Option<Instant>,
    gone: bool,
}

impl Tracker {
    /// Takes one line of the log, read at `now`.
    pub fn line(&mut self, line: &str, now: Instant) {
        let line = line.trim();
        if line.ends_with("send packet: type 80") {
            self.unanswered += 1;
            self.first.get_or_insert(now);
            self.sent = Some(now);
        } else if line.contains("receive packet: type ") {
            self.unanswered = 0;
            self.first = None;
            self.sent = None;
        } else if line.starts_with("Timeout, server") && line.ends_with("not responding.") {
            self.gone = true;
        }
    }

    /// How the keepalives stand at `now`, keepalives every `interval` and `of` of them.
    pub fn beat(&self, now: Instant, interval: Duration, of: u32) -> Option<Beat> {
        let (first, sent) = (self.first?, self.sent?);
        // Only the first keepalive gets a grace: the ones after it follow one unanswered.
        if self.gone || now.saturating_duration_since(first) < GRACE.min(interval / 2) {
            return None;
        }
        Some(Beat { unanswered: self.unanswered.min(of), of, ends: sent + interval })
    }

    pub fn gone(&self) -> bool {
        self.gone
    }

    /// Forgets the unanswered keepalives once the latest one's wait is over by [`GRACE`]
    /// with no other sent: ssh sends the next when the wait ends unless the server has
    /// said something, so it has, though the log did not show it (an answer written while
    /// the log was emptied is lost). ssh's count then starts again, and so does this one.
    pub fn expire(&mut self, now: Instant, interval: Duration) {
        if self.sent.is_some_and(|sent| now > sent + interval + GRACE) {
            *self = Self { gone: self.gone, ..Self::default() };
        }
    }
}

/// A master connection's watcher, stopped by [`Watcher::stop`]; it also ends once the log
/// is removed or ssh gives up.
pub struct Watcher {
    pub log: PathBuf,
    /// The fs names the master serves.
    pub names: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl Watcher {
    /// Reads `log` in a thread of its own, telling `sink` how the keepalives stand.
    pub fn start(log: PathBuf, name: &str, every: (Duration, u32), sink: Arc<Sink>) -> Self {
        let names = Arc::new(Mutex::new(vec![name.to_owned()]));
        let stop = Arc::new(AtomicBool::new(false));
        let (path, n, s) = (log.clone(), names.clone(), stop.clone());
        thread::spawn(move || watch(&path, &n, every, &*sink, &s));
        Self { log, names, stop }
    }

    /// Ends the watch and removes the log.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&self.log);
    }
}

fn watch(
    log: &Path,
    names: &Mutex<Vec<String>>,
    (interval, of): (Duration, u32),
    sink: &Sink,
    stop: &AtomicBool,
) {
    let mut tracker = Tracker::default();
    let mut told = None;
    let mut pos = 0;
    let mut partial = Vec::new();
    let tell = |beat: Option<Beat>| {
        let names = names.lock().map(|n| n.clone()).unwrap_or_default();
        sink(&names, beat);
    };
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        let Ok(mut file) = File::open(log) else { break };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < pos {
            pos = 0;
            partial.clear();
        }
        let mut new = Vec::new();
        if file.seek(SeekFrom::Start(pos)).is_ok() {
            let _ = file.take(len - pos).read_to_end(&mut new);
        }
        pos += new.len() as u64;
        partial.extend_from_slice(&new);
        tracker.expire(now, interval);
        while let Some(end) = partial.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = partial.drain(..=end).collect();
            tracker.line(&String::from_utf8_lossy(&line), now);
        }
        let beat = tracker.beat(now, interval, of);
        if beat != told {
            tell(beat);
            told = beat;
        }
        if tracker.gone() {
            break;
        }
        if pos > LOG_MAX
            && partial.is_empty()
            && fs::OpenOptions::new().write(true).open(log).and_then(|f| f.set_len(0)).is_ok()
        {
            pos = 0;
        }
        thread::sleep(POLL);
    }
    if told.is_some() {
        tell(None);
    }
}

/// The lines of ssh's log that tell the user something: without the debugging that
/// `-vvv` adds, its version, its account of the connection and its closing figures.
pub fn told_lines(log: &str) -> impl Iterator<Item = &str> {
    log.lines().map(str::trim_end).filter(|l| {
        !(l.starts_with("debug1: ")
            || l.starts_with("debug2: ")
            || l.starts_with("debug3: ")
            || l.starts_with("OpenSSH_")
            || l.starts_with("Authenticated to ")
            || l.starts_with("Authenticated using ")
            || l.starts_with("  #")
            || l.starts_with("Transferred: sent ")
            || l.starts_with("Bytes per second: "))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    const INTERVAL: Duration = Duration::from_secs(15);

    #[test]
    fn an_answered_keepalive_is_not_told() {
        let mut t = Tracker::default();
        let at = Instant::now();
        t.line("debug3: send packet: type 80\r\n", at);
        t.line("debug3: receive packet: type 82\r\n", at);
        assert_eq!(t.beat(at + Duration::from_secs(5), INTERVAL, 3), None);
    }

    #[test]
    fn unanswered_keepalives_are_counted_until_ssh_gives_up() {
        let mut t = Tracker::default();
        let at = Instant::now();
        t.line("debug3: send packet: type 80", at);
        assert_eq!(t.beat(at + Duration::from_secs(1), INTERVAL, 3), None, "within the grace");
        let later = at + Duration::from_secs(3);
        assert_eq!(
            t.beat(later, INTERVAL, 3),
            Some(Beat { unanswered: 1, of: 3, ends: at + INTERVAL })
        );
        let second = at + INTERVAL;
        t.line("debug3: send packet: type 80", second);
        let beat = t.beat(second, INTERVAL, 3).expect("told at once: the first is unanswered");
        assert_eq!((beat.unanswered, beat.ends), (2, second + INTERVAL));
        t.line("Timeout, server box not responding.\r", second + INTERVAL);
        assert!(t.gone());
        assert_eq!(t.beat(second + INTERVAL, INTERVAL, 3), None);
    }

    /// An answer the log lost: no keepalive follows when the wait ends, which only an
    /// answer stops, and the next one, after another silence, is counted from one.
    #[test]
    fn a_wait_over_with_no_keepalive_after_it_was_answered() {
        let mut t = Tracker::default();
        let at = Instant::now();
        t.line("debug3: send packet: type 80", at);
        assert!(t.beat(at + INTERVAL, INTERVAL, 3).is_some(), "the wait ends");
        let late = at + INTERVAL + GRACE;
        t.expire(late, INTERVAL);
        assert!(t.beat(late, INTERVAL, 3).is_some(), "the next keepalive may still come");
        let over = late + Duration::from_millis(250);
        t.expire(over, INTERVAL);
        assert_eq!(t.beat(over, INTERVAL, 3), None);
        let next = over + INTERVAL;
        t.line("debug3: send packet: type 80", next);
        t.expire(next, INTERVAL);
        let beat = t.beat(next + GRACE, INTERVAL, 3).expect("told after its grace");
        assert_eq!((beat.unanswered, beat.ends), (1, next + INTERVAL));
    }

    #[test]
    fn any_answer_from_the_server_ends_the_wait() {
        let mut t = Tracker::default();
        let at = Instant::now();
        t.line("debug3: send packet: type 80", at);
        t.line("debug3: send packet: type 80", at);
        t.line("debug3: receive packet: type 98", at);
        assert_eq!(t.beat(at + Duration::from_secs(5), INTERVAL, 3), None);
    }

    #[test]
    fn the_watcher_tells_an_unanswered_keepalive_and_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("ssh.log");
        fs::write(&log, "debug1: Authentication succeeded (publickey).\r\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let sink: Arc<Sink> = Arc::new(move |names: &[String], beat| {
            let _ = tx.lock().unwrap().send((names.to_vec(), beat));
        });
        let watcher = Watcher::start(log.clone(), "box", (INTERVAL, 3), sink);
        let mut f = fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(&mut f, b"debug3: send packet: type 80\r\n").unwrap();
        let (names, beat) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(names, ["box"]);
        assert_eq!(beat.map(|b| (b.unanswered, b.of)), Some((1, 3)));
        std::io::Write::write_all(&mut f, b"debug3: receive packet: type 82\r\n").unwrap();
        let (_, beat) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(beat, None);
        watcher.stop();
        assert!(!log.exists(), "the log goes with the watch");
    }

    /// The watcher clears a wait that ended with no keepalive after it, though no answer
    /// was read.
    #[test]
    fn the_watcher_ends_a_wait_whose_answer_the_log_lost() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("ssh.log");
        fs::write(&log, "debug3: send packet: type 80\r\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let sink: Arc<Sink> = Arc::new(move |_: &[String], beat| {
            let _ = tx.lock().unwrap().send(beat);
        });
        let interval = Duration::from_secs(1);
        let watcher = Watcher::start(log, "box", (interval, 3), sink);
        let beat = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(beat.map(|b| b.unanswered), Some(1));
        let started = Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), None);
        assert!(started.elapsed() >= GRACE, "not before the next keepalive was due");
        watcher.stop();
    }

    #[test]
    fn the_user_is_told_only_what_ssh_says_without_its_debugging() {
        let log = "OpenSSH_9.6p1 Ubuntu-3ubuntu13.20, OpenSSL 3.0.13 30 Jan 2024\r\n\
                   debug1: Reading configuration data /etc/ssh/ssh_config\r\n\
                   Open: https://example.org/device?user_code=ABCD\r\n\
                   debug3: send packet: type 50\r\n\
                   Authenticated to box ([10.0.0.2]:22) using \"keyboard-interactive\".\r\n\
                   Permission denied, please try again.\r\n";
        let told: Vec<&str> = told_lines(log).collect();
        assert_eq!(
            told,
            [
                "Open: https://example.org/device?user_code=ABCD",
                "Permission denied, please try again."
            ]
        );
    }
}
