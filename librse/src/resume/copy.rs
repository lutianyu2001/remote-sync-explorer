//! The copy itself: a file, or a directory with all it holds, read through rclone and
//! written to a [`Target`], skipping what the target already has and resuming what an
//! earlier copy left. Files of a size rclone does not know, and those whose names are too
//! long for a partial file beside them, are copied by rclone itself.
//!
//! Permissions: where the source is a target too (a local disk, an sftp server reached
//! through an ssh command), what is written gets the permissions of its source: the
//! source's own with [`Request::keep_permissions`], else the source's less the target's
//! umask, a file that replaces another keeping those of the one it replaces. A file
//! gets them as its partial file is opened, with read and write for its owner added
//! until it is complete; directories get theirs once the files in them are done.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::apart;
use super::lanes::{self, Lanes};
use super::spec::{self, Spec};
use super::sums::{Sum, Sums};
use super::{Kind, Local, OWNER_RW, Stat, Target, WriteFailed, unique};
use crate::command::{self, Hosts, Op as HostOp};
use crate::rclone::{Backend, RpcError, api};
use crate::shell::{ShellDir, join};
use crate::transfer::Stats;
use crate::{Failure, Names, rsync};

/// How much of a partial file's end is compared with the source before resuming it.
const TAIL: u64 = 64 * 1024;
/// The longest file name most file systems take.
const MAX_NAME: usize = 255;
/// A file up to this size is hashed by a call that is waited for; a larger one by a job
/// that a stop ends.
const QUICK_HASH: u64 = 64 * 1024 * 1024;

/// What to copy.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct Request {
    pub src_fs: String,
    /// The file, or the directory (empty for the fs root).
    pub src_remote: String,
    pub dst_fs: String,
    /// Where it goes; for a file, empty takes `src_remote`.
    pub dst_remote: String,
    pub is_dir: bool,
    /// Move: the source files are removed as they arrive, and the directories they leave
    /// empty after them.
    pub moving: bool,
    /// Tell files apart by checksum, not by size and modification time.
    pub checksum: bool,
    pub keep_permissions: bool,
    pub names: Names,
    /// The source, when it is a target too: its permissions are read then.
    pub src: Option<Spec>,
    pub dst: Spec,
}

impl Request {
    /// The request for a copy from `src_fs` to `dst_fs`, when this backend can be read
    /// from and `dst_fs` can be appended to ([`spec::resolve`]).
    pub fn new(backend: &dyn Backend, src_fs: &str, dst_fs: &str) -> Option<Self> {
        if !backend.reads(src_fs) {
            return None;
        }
        let dst = spec::resolve(backend, dst_fs)?;
        Some(Self {
            src_fs: src_fs.to_owned(),
            src_remote: String::new(),
            dst_fs: dst_fs.to_owned(),
            dst_remote: String::new(),
            is_dir: false,
            moving: false,
            checksum: false,
            keep_permissions: false,
            names: Names::default(),
            src: spec::resolve(backend, src_fs),
            dst,
        })
    }
}

/// One entry of a listing.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    path: String,
    #[serde(default)]
    size: i64,
    #[serde(default)]
    mod_time: String,
    #[serde(default)]
    is_dir: bool,
    #[serde(default)]
    hashes: Option<HashMap<String, String>>,
}

impl Item {
    fn bytes(&self) -> u64 {
        u64::try_from(self.size).unwrap_or(0)
    }

    fn mtime(&self) -> Duration {
        rfc3339(&self.mod_time).unwrap_or_default()
    }
}

/// A time as rclone writes it (`2026-12-23T21:57:51.070947525-05:00`), since 1970;
/// `None` for one before, or that cannot be read.
fn rfc3339(s: &str) -> Option<Duration> {
    let number = |range: std::ops::Range<usize>| s.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let rest = s.get(19..)?;
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (fraction, zone) = rest.split_at(zone_at);
    let nanos = match fraction.strip_prefix('.') {
        Some(digits) => format!("{digits:0<9}").get(..9)?.parse::<u32>().ok()?,
        None => 0,
    };
    let offset = match zone.as_bytes().first() {
        Some(b'+' | b'-') => {
            let minutes =
                zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?;
            if zone.starts_with('-') { -minutes } else { minutes }
        }
        _ => 0,
    };
    // Days since 1970 of a date of the Gregorian calendar.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset * 60;
    Some(Duration::new(u64::try_from(seconds).ok()?, nanos))
}

fn said(e: &RpcError) -> Failure {
    Failure::Said(e.to_string())
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A file under way.
struct Current {
    name: String,
    size: u64,
    /// How much of it the target has.
    bytes: AtomicU64,
    /// How much it had before: what a resumed file does not send again.
    had: AtomicU64,
}

impl Current {
    fn sent(&self) -> u64 {
        let had = self.had.load(Ordering::Relaxed);
        self.bytes.load(Ordering::Relaxed).min(self.size).saturating_sub(had)
    }
}

/// How far the copy is.
#[derive(Default)]
struct Progress {
    done_bytes: AtomicU64,
    total_bytes: AtomicU64,
    transfers: AtomicU64,
    total: AtomicU64,
    errors: AtomicU64,
    listed: AtomicU64,
    last_error: Mutex<String>,
    current: Mutex<Vec<Arc<Current>>>,
}

impl Progress {
    fn begin(&self, name: &str, size: u64) -> Arc<Current> {
        let current = Arc::new(Current {
            name: name.to_owned(),
            size,
            bytes: AtomicU64::new(0),
            had: AtomicU64::new(0),
        });
        locked(&self.current).push(current.clone());
        current
    }

    /// The file goes on from `offset`: what comes before is not to be sent.
    fn starts_at(&self, current: &Current, offset: u64) {
        current.bytes.store(offset, Ordering::Relaxed);
        let had = current.had.swap(offset, Ordering::Relaxed);
        self.total_bytes.fetch_add(had, Ordering::Relaxed);
        self.total_bytes.fetch_sub(offset, Ordering::Relaxed);
    }

    fn end(&self, current: &Arc<Current>, done: bool) {
        // First counted as done, then no longer as under way: never as neither.
        if done {
            let sent = current.size - current.had.load(Ordering::Relaxed);
            self.done_bytes.fetch_add(sent, Ordering::Relaxed);
            self.transfers.fetch_add(1, Ordering::Relaxed);
        }
        locked(&self.current).retain(|c| !Arc::ptr_eq(c, current));
    }

    /// A file that needs no copy is none to do.
    fn skip(&self, size: u64) {
        self.total.fetch_sub(1, Ordering::Relaxed);
        self.total_bytes.fetch_sub(size, Ordering::Relaxed);
    }

    fn failed(&self, failure: &Failure) {
        self.errors.fetch_add(1, Ordering::Relaxed);
        *locked(&self.last_error) = failure.to_string();
    }

    fn stats(&self) -> Stats {
        let int = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        let current = locked(&self.current);
        let under_way: u64 = current.iter().map(|c| c.sent()).sum();
        Stats {
            bytes: int(self.done_bytes.load(Ordering::Relaxed) + under_way),
            total_bytes: int(self.total_bytes.load(Ordering::Relaxed)),
            transfers: int(self.transfers.load(Ordering::Relaxed)),
            total_transfers: int(self.total.load(Ordering::Relaxed)),
            errors: int(self.errors.load(Ordering::Relaxed)),
            last_error: locked(&self.last_error).clone(),
            transferring: current
                .iter()
                .map(|c| rsync::Transferring {
                    name: c.name.clone(),
                    bytes: int(c.bytes.load(Ordering::Relaxed).min(c.size)),
                    size: int(c.size),
                })
                .collect(),
            listed: int(self.listed.load(Ordering::Relaxed)),
            ..Stats::default()
        }
    }
}

/// What a copy knows once it has asked rclone and the targets.
struct Job {
    backend: Arc<dyn Backend>,
    req: Request,
    stop: Arc<AtomicBool>,
    /// rclone has librse's own calls: `rse/list` and `rse/hash`.
    built_in: bool,
    /// Names the reads of this copy, to end them together.
    group: String,
    progress: Arc<Progress>,
    /// A hash both sides have.
    hash: Option<String>,
    /// How far apart two modification times of one file may be; `None` where one side
    /// keeps none.
    window: Option<Duration>,
    retries: u32,
    transfers: usize,
    /// The fs roots as the targets name them.
    dst_root: String,
    src_root: Option<String>,
    /// Source and target are one machine.
    same: bool,
    umask: Mutex<Option<Result<u32, Failure>>>,
    /// rclone limits the bandwidth of each file (`--bwlimit-file`).
    file_limit: bool,
    /// Over how many connections rclone reads a file of the source at once, and from which
    /// size on (`--multi-thread-streams`, `--multi-thread-cutoff`).
    streams: (u64, u64),
    /// Whether rclone limited the bandwidth when last asked ([`Job::limited`]).
    limit: Mutex<Option<(Instant, bool)>>,
    hosts: Hosts,
    /// The shells that hash files of the source's server and of the target's.
    src_sums: ServerSums,
    dst_sums: ServerSums,
    sessions: Mutex<Sessions>,
}

/// The sessions that read the source's server.
struct Sessions {
    opened: usize,
    /// Those no thread uses: what a large file still being read goes on over too.
    idle: Vec<Box<dyn Target>>,
}

/// The shells that hash one server's files: one for small files, which large ones
/// would keep waiting, and one for those.
#[derive(Default)]
struct ServerSums {
    small: OnceLock<Option<Sums>>,
    large: OnceLock<Option<Sums>>,
}

impl ServerSums {
    fn ask(&self, spec: &Spec, hash: &str, path: &str, size: u64) -> Option<Sum> {
        let Spec::Sftp { ssh, sums: true, .. } = spec else { return None };
        let shell = if size <= QUICK_HASH { &self.small } else { &self.large };
        shell.get_or_init(|| Sums::new(ssh, hash)).as_ref().map(|sums| sums.ask(path))
    }
}

/// One of the copy's threads, with its own sessions.
struct Worker<'a> {
    job: &'a Job,
    dst: Box<dyn Target>,
    /// Reads the source, and its permissions; `None` when only rclone can.
    src: Option<Box<dyn Target>>,
    /// The directories of the target known to be there.
    made: HashSet<String>,
}

/// A copy under way, on threads of its own. Dropping it stops the copy.
pub struct Running {
    thread: Option<JoinHandle<()>>,
    backend: Arc<dyn Backend>,
    stop: Arc<AtomicBool>,
    group: String,
    progress: Arc<Progress>,
    ended: Arc<Mutex<Option<Result<(), Failure>>>>,
    /// When the reads were last ended, once stopped.
    ended_reads: Option<Instant>,
    /// When the speed was last told, and how far the copy was.
    sample: Option<(Instant, i64, f64)>,
}

impl Running {
    /// Starts the copy `req` asks for, read through `backend`.
    ///
    /// # Errors
    /// Fails when the thread cannot be started.
    pub fn spawn(backend: Arc<dyn Backend>, req: Request) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::default());
        let ended = Arc::new(Mutex::new(None));
        let group = format!("rse-{:016x}", unique());
        let work = {
            let (backend, stop, group) = (backend.clone(), stop.clone(), group.clone());
            let (progress, ended) = (progress.clone(), ended.clone());
            move || {
                let result = run(backend.clone(), req, stop, group.clone(), progress);
                // What rclone counted for the reads.
                backend.cancel_reads(&group);
                let _ = api::stats_delete(&*backend, &group);
                *locked(&ended) = Some(result);
            }
        };
        let thread = std::thread::Builder::new().name("copy".to_owned()).spawn(work)?;
        Ok(Self {
            thread: Some(thread),
            backend,
            stop,
            group,
            progress,
            ended,
            ended_reads: None,
            sample: None,
        })
    }

    /// How far it is, and how it ended once it has.
    pub fn poll(&mut self) -> (Stats, Option<Result<(), Failure>>) {
        let mut stats = self.progress.stats();
        let now = Instant::now();
        let (at, bytes, mut speed) = *self.sample.get_or_insert((now, stats.bytes, 0.0));
        let passed = now.duration_since(at).as_secs_f64();
        if passed >= 0.2 {
            #[allow(clippy::cast_precision_loss)]
            let latest = (stats.bytes - bytes).max(0) as f64 / passed;
            speed = if speed > 0.0 { speed * 0.7 + latest * 0.3 } else { latest };
            self.sample = Some((now, stats.bytes, speed));
        }
        stats.speed = speed;
        #[allow(clippy::cast_precision_loss)]
        if speed > 0.0 && stats.total_bytes > stats.bytes {
            stats.eta = Some((stats.total_bytes - stats.bytes) as f64 / speed);
        }
        let ended = locked(&self.ended).clone();
        if ended.is_none() && self.stop.load(Ordering::Relaxed) {
            self.end_reads();
        }
        (stats, ended)
    }

    /// Asks the copy to stop, without waiting: partial files stay, to be resumed.
    pub fn terminate(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.end_reads();
    }

    /// Ends the reads under way, and again a while later those that were being opened.
    fn end_reads(&mut self) {
        if self.ended_reads.is_none_or(|at| at.elapsed() >= Duration::from_millis(500)) {
            self.backend.cancel_reads(&self.group);
            self.ended_reads = Some(Instant::now());
        }
    }

    /// Stops the copy and waits for it to end.
    pub fn stop(&mut self) {
        self.terminate();
        while self.thread.as_ref().is_some_and(|thread| !thread.is_finished()) {
            self.end_reads();
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What rclone says of an fs.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FsInfo {
    #[serde(default)]
    hashes: Vec<String>,
    #[serde(default)]
    precision: u64,
    #[serde(default)]
    features: HashMap<String, Value>,
}

/// An fs whose modification times are an hour apart keeps none worth comparing.
const NO_MTIME: Duration = Duration::from_secs(3600);

fn run(
    backend: Arc<dyn Backend>,
    req: Request,
    stop: Arc<AtomicBool>,
    group: String,
    progress: Arc<Progress>,
) -> Result<(), Failure> {
    let info = |fs: &str| -> Result<FsInfo, Failure> {
        let v = backend.rpc("operations/fsinfo", json!({ "fs": fs })).map_err(|e| said(&e))?;
        serde_json::from_value(v).map_err(|e| Failure::Said(format!("operations/fsinfo: {e}")))
    };
    let (src_info, dst_info) = (info(&req.src_fs)?, info(&req.dst_fs)?);
    let hash = src_info.hashes.iter().find(|h| dst_info.hashes.contains(h)).cloned();
    let precision = Duration::from_nanos(src_info.precision.max(dst_info.precision));
    let options = backend.rpc("options/get", json!({})).unwrap_or_default();
    let setting = |name: &str, default: u64| options["main"][name].as_u64().unwrap_or(default);

    let mut dst = req.dst.open(stop.clone());
    let dst_root = dst.resolve(req.dst.root())?;
    let mut src = req.src.as_ref().map(|spec| spec.open(stop.clone()));
    let src_root = match (&mut src, &req.src) {
        (Some(target), Some(spec)) => Some(target.resolve(spec.root())?),
        _ => None,
    };
    let window = precision.max(dst.precision());
    // Nothing is read for the group yet: the call only tells whether it is there.
    let built_in = backend.rpc("rse/cancel", json!({ "group": group })).is_ok();
    let job = Job {
        hash,
        window: (window < NO_MTIME).then_some(window),
        retries: u32::try_from(setting("LowLevelRetries", 10)).unwrap_or(10).max(1),
        transfers: usize::try_from(setting("Transfers", 4)).unwrap_or(4).max(1),
        same: req.src.as_ref().is_some_and(|src| src.same_machine(&req.dst)),
        dst_root,
        src_root,
        umask: Mutex::new(None),
        file_limit: options["main"]["BwLimitFile"]
            .as_str()
            .is_some_and(|l| !matches!(l, "" | "off")),
        streams: match src_info.features.get("NoMultiThreading") {
            Some(Value::Bool(true)) => (1, 0),
            _ => (setting("MultiThreadStreams", 4), setting("MultiThreadCutoff", 256 << 20)),
        },
        limit: Mutex::new(None),
        hosts: Hosts::default(),
        src_sums: ServerSums::default(),
        dst_sums: ServerSums::default(),
        sessions: Mutex::new(Sessions { opened: 1, idle: Vec::new() }),
        backend,
        req,
        stop,
        built_in,
        group,
        progress,
    };
    let mut worker = Worker { job: &job, dst, src, made: HashSet::new() };
    if job.req.is_dir {
        return worker.dir();
    }
    if job.req.src_remote.is_empty() {
        return Err(Failure::Said("the source names no file".to_owned()));
    }
    let item = job
        .item(&job.req.src_fs, &job.req.src_remote, None)?
        .filter(|item| !item.is_dir)
        .ok_or_else(|| Failure::Said(format!("`{}`: object not found", job.req.src_remote)))?;
    let remote = match job.req.dst_remote.as_str() {
        "" => job.req.src_remote.clone(),
        remote => remote.to_owned(),
    };
    job.progress.total.store(1, Ordering::Relaxed);
    job.progress.total_bytes.store(item.bytes(), Ordering::Relaxed);
    worker.file(&remote, &item).inspect_err(|e| job.progress.failed(e))
}

impl Job {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), Failure> {
        if self.stopped() { Err(Failure::Stopped) } else { Ok(()) }
    }

    /// One of librse's own rc calls that take the group: a stop ends it with the reads
    /// ([`Running::end_reads`]).
    fn group_call(&self, method: &str, params: Value) -> Result<Value, Failure> {
        self.check()?;
        let result = self.backend.rpc(method, params);
        self.check()?;
        result.map_err(|e| said(&e))
    }

    /// An rc call that takes a while, as a job of rclone's, which a stop ends.
    fn call(&self, method: &str, params: Value) -> Result<Value, Failure> {
        self.check()?;
        let id = api::submit(&*self.backend, method, params).map_err(|e| said(&e))?;
        let mut wait = Duration::from_millis(2);
        let mut asked_to_stop = false;
        loop {
            let status = api::job_status(&*self.backend, id).map_err(|e| said(&e))?;
            if status.finished {
                let _ = api::stats_delete(&*self.backend, &api::job_group(id));
                return if asked_to_stop {
                    Err(Failure::Stopped)
                } else if status.success {
                    Ok(status.output.unwrap_or(Value::Null))
                } else {
                    Err(Failure::Said(status.error))
                };
            }
            if self.stopped() && !asked_to_stop {
                let _ = api::job_stop(&*self.backend, id);
                asked_to_stop = true;
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_millis(20));
        }
    }

    /// All that is in `dir` of the source. The built-in rclone keeps the files it found
    /// for the reads and hashes that follow, until the reads are cancelled.
    fn list(&self, dir: &str) -> Result<Vec<Item>, Failure> {
        let fs = &self.req.src_fs;
        let mut listing = if self.built_in {
            self.group_call("rse/list", json!({ "fs": fs, "remote": dir, "group": self.group }))?
        } else {
            let opt = json!({ "recurse": true, "noMimeType": true });
            self.call("operations/list", json!({ "fs": fs, "remote": dir, "opt": opt }))?
        };
        serde_json::from_value(listing["list"].take())
            .map_err(|e| Failure::Said(format!("listing {dir:?}: {e}")))
    }

    /// What rclone says of `remote` in `fs`, with its `hash` when one is asked for;
    /// `None` when nothing is there.
    fn item(&self, fs: &str, remote: &str, hash: Option<&str>) -> Result<Option<Item>, Failure> {
        let opt = match hash {
            Some(hash) => json!({ "showHash": true, "hashTypes": [hash], "noMimeType": true }),
            None => json!({ "noMimeType": true }),
        };
        let params = json!({ "fs": fs, "remote": remote, "opt": opt });
        let v = self.backend.rpc("operations/stat", params).map_err(|e| said(&e))?;
        Self::stat_item(v)
    }

    fn stat_item(mut v: Value) -> Result<Option<Item>, Failure> {
        match v.get_mut("item").map(Value::take) {
            None | Some(Value::Null) => Ok(None),
            Some(item) => serde_json::from_value(item)
                .map(Some)
                .map_err(|e| Failure::Said(format!("operations/stat: {e}"))),
        }
    }

    /// The hash rclone tells of a file of `size` bytes; empty when it has none for it.
    fn hash_of(&self, fs: &str, remote: &str, hash: &str, size: u64) -> Result<String, Failure> {
        if self.built_in {
            // Known since the listing where that told it. Only a source is listed.
            let params =
                json!({ "fs": fs, "remote": remote, "hashType": hash, "group": self.group });
            let v = self.group_call("rse/hash", params)?;
            return Ok(v["hash"].as_str().unwrap_or_default().to_owned());
        }
        let item = if size <= QUICK_HASH {
            self.item(fs, remote, Some(hash))?
        } else {
            let opt = json!({ "showHash": true, "hashTypes": [hash], "noMimeType": true });
            let params = json!({ "fs": fs, "remote": remote, "opt": opt });
            Self::stat_item(self.call("operations/stat", params)?)?
        };
        Ok(item.and_then(|i| i.hashes).and_then(|mut h| h.remove(hash)).unwrap_or_default())
    }

    /// Asks the source's server for the hash of `src`; `None` when only rclone can.
    fn ask_source_sum(&self, src: &Item) -> Option<Sum> {
        let (spec, path) = (self.req.src.as_ref()?, self.src_path(&src.path)?);
        let sums = if self.same { &self.dst_sums } else { &self.src_sums };
        sums.ask(spec, self.hash.as_ref()?, &path, src.bytes())
    }

    /// The hashes of `src` and of its copy; empty where there is none. `ours` is the
    /// source's when it was asked for before.
    fn hashes(
        &self,
        src: &Item,
        ours: Option<Sum>,
        dst_remote: &str,
        hash: &str,
    ) -> Result<(String, String), Failure> {
        let size = src.bytes();
        let by_rclone = |fs: &str, remote: &str| self.hash_of(fs, remote, hash, size);
        let ours_by_rclone = || by_rclone(&self.req.src_fs, &src.path);
        let theirs_by_rclone = || by_rclone(&self.req.dst_fs, dst_remote);
        let told =
            |sum: Sum, or: &dyn Fn() -> Result<String, Failure>| match sum.wait(&self.stop)? {
                Some(sum) => Ok(sum),
                None => or(),
            };
        // Each reads its whole file: at once, they take as long as the slower one.
        let ours = ours.or_else(|| self.ask_source_sum(src));
        let theirs = self.dst_sums.ask(&self.req.dst, hash, &self.dst_path(dst_remote), size);
        match (ours, theirs) {
            (Some(ours), Some(theirs)) => {
                Ok((told(ours, &ours_by_rclone)?, told(theirs, &theirs_by_rclone)?))
            }
            (Some(ours), None) => {
                let theirs = theirs_by_rclone()?;
                Ok((told(ours, &ours_by_rclone)?, theirs))
            }
            (None, Some(theirs)) => {
                let ours = ours_by_rclone()?;
                Ok((ours, told(theirs, &theirs_by_rclone)?))
            }
            (None, None) => std::thread::scope(|scope| {
                let theirs = scope.spawn(theirs_by_rclone);
                let ours = ours_by_rclone();
                let theirs = theirs.join().unwrap_or(Err(Failure::Internal));
                Ok((ours?, theirs?))
            }),
        }
    }

    /// Whether two files of this machine hold the same.
    fn same_bytes(&self, a: &str, b: &str) -> Result<bool, Failure> {
        let said = |e: io::Error| Failure::Said(format!("comparing {a:?} with {b:?}: {e}"));
        let (mut a, mut b) = (File::open(a).map_err(said)?, File::open(b).map_err(said)?);
        let (mut ours, mut theirs) = (vec![0u8; 128 * 1024], vec![0u8; 128 * 1024]);
        loop {
            self.check()?;
            let n = fill(&mut a, &mut ours).map_err(said)?;
            if fill(&mut b, &mut theirs).map_err(said)? != n || ours[..n] != theirs[..n] {
                return Ok(false);
            }
            if n < ours.len() {
                return Ok(true);
            }
        }
    }

    /// Whether source and target hold the same: byte by byte where both are on this
    /// machine, else by a hash both have; `None` when they have none in common. `ours` is
    /// the source's hash when it was asked for before.
    fn same_content(
        &self,
        src: &Item,
        ours: Option<Sum>,
        dst_remote: &str,
    ) -> Result<Option<bool>, Failure> {
        if let (Some(from), Spec::Local { .. }) = (self.local_src(&src.path), &self.req.dst) {
            return self.same_bytes(&from, &self.dst_path(dst_remote)).map(Some);
        }
        let Some(hash) = &self.hash else { return Ok(None) };
        let (ours, theirs) = self.hashes(src, ours, dst_remote, hash)?;
        Ok((!ours.is_empty() && !theirs.is_empty()).then(|| ours == theirs))
    }

    fn dst_path(&self, remote: &str) -> String {
        self.req.dst.path(&self.dst_root, remote)
    }

    fn src_path(&self, remote: &str) -> Option<String> {
        let (Some(spec), Some(root)) = (&self.req.src, &self.src_root) else { return None };
        Some(spec.path(root, remote))
    }

    /// The path of `remote` when it is a file of this machine.
    fn local_src(&self, remote: &str) -> Option<String> {
        let local = matches!(self.req.src, Some(Spec::Local { .. }));
        self.src_path(remote).filter(|_| local)
    }

    /// Whether rclone holds its transfers to a bandwidth limit, asked once a second.
    fn limited(&self) -> bool {
        if self.file_limit {
            return true;
        }
        let mut known = locked(&self.limit);
        match *known {
            Some((at, limited)) if at.elapsed() < Duration::from_secs(1) => limited,
            _ => {
                let limit = self.backend.rpc("core/bwlimit", json!({}));
                let limited = limit.is_ok_and(|v| v["bytesPerSecond"].as_i64().unwrap_or(-1) > 0);
                *known = Some((Instant::now(), limited));
                limited
            }
        }
    }

    fn suffix(&self) -> &str {
        self.req.names.partial()
    }

    /// Whether `remote` is, or is in, a directory named as partial files end: where
    /// rsync keeps its partial files.
    fn in_partial_dir(&self, remote: &str) -> bool {
        remote.split('/').any(|part| part == self.suffix())
    }

    /// Opens `src` from `offset` to its end: through `own`, which reads the source, else
    /// through rclone.
    fn open<'a>(
        &'a self,
        own: Option<&'a mut (dyn Target + 'static)>,
        src: &Item,
        offset: u64,
    ) -> Result<Box<dyn Read + Send + 'a>, Failure> {
        let (Some(own), Some(path)) = (own, self.src_path(&src.path)) else {
            return self
                .by_backend(&src.path, offset, None)
                .map(|from| from as Box<_>)
                .map_err(|e| Failure::Said(format!("failed to open source object: {e}")));
        };
        let from = own.open(&path, offset, src.bytes().saturating_sub(offset))?;
        Ok(self.own_source(src, offset, from))
    }

    /// `from`, which reads `src` from `offset`, until rclone is given a bandwidth limit.
    fn own_source<'a>(
        &'a self,
        src: &Item,
        offset: u64,
        from: Box<dyn Read + Send + 'a>,
    ) -> Box<dyn Read + Send + 'a> {
        // rclone lists a file of a local disk whose name holds its quote character, but
        // does not find it by that name.
        let hidden = self.local_src(&src.path).is_some() && src.path.contains("\u{201B}\u{201B}");
        Box::new(OwnSource {
            job: self,
            remote: (!hidden).then(|| src.path.clone()),
            from,
            at: offset,
            limited: false,
        })
    }

    /// Whether `want` bytes of a source file are worth reading over several sessions.
    fn shares(&self, want: u64) -> bool {
        matches!(self.req.src, Some(Spec::Sftp { .. })) && want >= lanes::LARGE && !self.limited()
    }

    /// Further sessions to read `want` bytes of the source file `path` over, for as long
    /// as the caller keeps them: idle ones, and new ones while there are fewer than
    /// [`lanes::SESSIONS`].
    fn helpers(&self, path: &str, want: u64) -> Vec<Box<dyn Target>> {
        let Some(spec) = &self.req.src else { return Vec::new() };
        if !self.shares(want) {
            return Vec::new();
        }
        let mut sessions = locked(&self.sessions);
        let kept = sessions.idle.len().saturating_sub(lanes::SESSIONS - 1);
        let mut helpers = sessions.idle.split_off(kept);
        while helpers.len() < lanes::SESSIONS - 1 && sessions.opened < lanes::SESSIONS {
            sessions.opened += 1;
            helpers.push(spec.open(self.stop.clone()));
        }
        drop(sessions);
        // One the server refuses is given up, and still counted, so as not to ask again.
        std::thread::scope(|scope| {
            let asked: Vec<_> = helpers
                .into_iter()
                .map(|mut helper| scope.spawn(move || helper.stat(path).is_ok().then_some(helper)))
                .collect();
            asked.into_iter().filter_map(|helper| helper.join().ok().flatten()).collect()
        })
    }

    fn by_backend(
        &self,
        remote: &str,
        offset: u64,
        len: Option<u64>,
    ) -> Result<Box<dyn Read + Send>, RpcError> {
        self.backend.open(&self.req.src_fs, remote, offset, len, &self.group)
    }

    /// Whether rclone would read `want` bytes of a source file over several connections. A
    /// limit on each file's bandwidth would count for each of them.
    fn streams(&self, want: u64) -> bool {
        self.streams.0 > 1 && want >= self.streams.1 && !self.file_limit
    }

    /// Writes what `src` has after `from` to `part`, a file of this machine, as
    /// [`Worker::write_on`] does, reading it through rclone over several connections.
    fn write_apart(
        &self,
        part: &str,
        src: &Item,
        from: Option<u64>,
        mode: Option<u32>,
        current: &Current,
    ) -> Result<u64, WriteFailed> {
        let offset = from.unwrap_or(0);
        let file = Local::open_write(part, from, mode)?;
        let open = |at, len| {
            let from = self.by_backend(&src.path, at, Some(len));
            from.map_err(|e| io::Error::other(e.to_string()))
        };
        let range = (offset, src.bytes() - offset);
        let written = &current.bytes;
        let said = |e: io::Error| Failure::Said(format!("writing {part:?}: {e}"));
        match apart::write(&file, range, self.streams.0, &open, &self.stop, written) {
            Ok((n, None)) => Ok(n),
            Ok((_, Some(e))) => Err(said(e).into()),
            Err(e) => {
                // It may have holes, and nothing would tell where.
                let _ = std::fs::remove_file(part);
                Err(said(e).into())
            }
        }
    }

    /// Removes a source file that has arrived.
    fn delete_source(&self, src: &Item) -> Result<(), Failure> {
        if let Some(path) = self.local_src(&src.path) {
            return std::fs::remove_file(&path)
                .map_err(|e| Failure::Said(format!("removing {path:?}: {e}")));
        }
        let params = json!({ "fs": self.req.src_fs, "remote": src.path });
        self.backend.rpc("operations/deletefile", params).map(drop).map_err(|e| said(&e))
    }
}

/// A file read without rclone; through it from where a bandwidth limit was set on.
struct OwnSource<'a> {
    job: &'a Job,
    /// The name rclone finds it by; `None` when it does not.
    remote: Option<String>,
    from: Box<dyn Read + Send + 'a>,
    at: u64,
    limited: bool,
}

impl Read for OwnSource<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let (false, Some(remote)) = (self.limited, &self.remote)
            && self.job.limited()
        {
            let from = self.job.by_backend(remote, self.at, None);
            self.from = from.map_err(|e| io::Error::other(e.to_string()))?;
            self.limited = true;
        }
        let n = self.from.read(buf)?;
        self.at += n as u64;
        Ok(n)
    }
}

/// Gives `source` until sessions have come free that would at least double the `used`
/// ones reading it, unless little is left; then sets `freed`.
struct UntilMore<'a, R> {
    source: io::Take<R>,
    job: &'a Job,
    used: usize,
    freed: &'a AtomicBool,
}

impl<R: Read> Read for UntilMore<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.used < lanes::SESSIONS
            && locked(&self.job.sessions).idle.len() >= self.used
            && self.job.shares(self.source.limit())
        {
            self.freed.store(true, Ordering::Relaxed);
            return Ok(0);
        }
        self.source.read(buf)
    }
}

/// Fills `buf` from `from`, up to its end.
fn fill(from: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match from.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(more) => n += more,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn parent(path: &str) -> Option<&str> {
    let (dir, _) = path.rsplit_once('/')?;
    Some(if dir.is_empty() { "/" } else { dir })
}

/// Whether `a` and `b` are one time, as a file system of `precision` keeps it.
fn same_time(a: Duration, b: Duration, precision: Duration) -> bool {
    a.abs_diff(b) <= precision
}

/// A directory of a directory copy on the target, and the source's permissions for it.
struct DirMode {
    path: String,
    mode: u32,
}

impl Worker<'_> {
    /// Copies or moves the directory.
    fn dir(&mut self) -> Result<(), Failure> {
        let job = self.job;
        let (src_dir, dst_dir) = (job.req.src_remote.as_str(), job.req.dst_remote.as_str());
        if job.req.moving && job.same && self.moved_whole(src_dir, dst_dir)? {
            return Ok(());
        }
        let entries = job.list(src_dir)?;
        job.progress.listed.store(entries.len() as u64, Ordering::Relaxed);
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        for entry in entries {
            if job.in_partial_dir(&entry.path) {
                continue;
            }
            if entry.is_dir {
                dirs.push(entry.path);
            } else if !entry.path.ends_with(job.suffix()) {
                files.push(entry);
            }
        }
        // The remote of an entry under the source directory, on the target.
        let prefix = if src_dir.is_empty() { String::new() } else { format!("{src_dir}/") };
        let target = |remote: &str| join(dst_dir, remote.strip_prefix(&prefix).unwrap_or(remote));
        job.progress.total.store(files.len() as u64, Ordering::Relaxed);
        job.progress.total_bytes.store(files.iter().map(Item::bytes).sum(), Ordering::Relaxed);

        let modes = self.dir_modes(src_dir, dst_dir, &dirs, &target)?;
        self.mkdirs(&job.dst_path(dst_dir))?;
        dirs.sort();
        // Those that hold a file or a directory are made as its parents.
        let holds: HashSet<&str> = dirs
            .iter()
            .map(String::as_str)
            .chain(files.iter().map(|f| f.path.as_str()))
            .filter_map(|path| path.rsplit_once('/').map(|(dir, _)| dir))
            .collect();
        for dir in dirs.iter().filter(|dir| !holds.contains(dir.as_str())) {
            job.check()?;
            self.mkdirs(&job.dst_path(&target(dir)))?;
        }

        let errors = self.files(&files, &target);
        let stopped = job.stopped();
        let given = self.give_dir_modes(&modes, stopped || !errors.is_empty());
        if stopped {
            return Err(Failure::Stopped);
        }
        match errors.as_slice() {
            [] => {}
            [only] => return Err(only.clone()),
            [first, ..] => {
                let n = errors.len();
                return Err(Failure::Said(format!("{n} files failed, the first: {first}")));
            }
        }
        given?;
        if job.req.moving {
            // Any that is not empty stays, and so does the directory itself.
            let _ = api::rmdirs(&*job.backend, &job.req.src_fs, src_dir, true);
        }
        Ok(())
    }

    /// Moves the whole directory by renaming it, where nothing is in its place. `false`
    /// when that cannot be done, such as across disks.
    fn moved_whole(&mut self, src_dir: &str, dst_dir: &str) -> Result<bool, Failure> {
        let Some(from) = self.job.src_path(src_dir) else { return Ok(false) };
        let to = self.job.dst_path(dst_dir);
        if from == to || self.dst.stat(&to)?.is_some() {
            return Ok(false);
        }
        if let Some(dir) = parent(&to) {
            self.mkdirs(dir)?;
        }
        Ok(self.dst.rename(&from, &to).is_ok())
    }

    /// Makes a directory of the target, once.
    fn mkdirs(&mut self, path: &str) -> Result<(), Failure> {
        if !self.made.contains(path) {
            self.dst.mkdirs(path)?;
            self.made.insert(path.to_owned());
        }
        Ok(())
    }

    /// Copies or moves `files`, as many at once as rclone's transfers setting says, and
    /// returns what failed.
    fn files(&mut self, files: &[Item], target: &(dyn Fn(&str) -> String + Sync)) -> Vec<Failure> {
        let job = self.job;
        let next = AtomicUsize::new(0);
        let errors = Mutex::new(Vec::new());
        let work = |worker: &mut Worker<'_>| {
            while !job.stopped() {
                let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                match worker.file(&target(&file.path), file) {
                    Ok(()) | Err(Failure::Stopped) => {}
                    Err(e) => {
                        let e = Failure::Said(format!("{}: {e}", file.path));
                        job.progress.failed(&e);
                        locked(&errors).push(e);
                    }
                }
            }
        };
        let workers = job.transfers.min(files.len()).max(1);
        locked(&job.sessions).opened = workers;
        std::thread::scope(|scope| {
            for _ in 1..workers {
                let made = self.made.clone();
                let work = &work;
                scope.spawn(move || {
                    let mut worker = Worker {
                        job,
                        dst: job.req.dst.open(job.stop.clone()),
                        src: job.req.src.as_ref().map(|spec| spec.open(job.stop.clone())),
                        made,
                    };
                    work(&mut worker);
                    locked(&job.sessions).idle.extend(worker.src);
                });
            }
            work(self);
            locked(&job.sessions).idle.extend(self.src.take());
        });
        self.src = locked(&job.sessions).idle.pop();
        errors.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// Copies or moves `src` to `remote` on the target, unless the file there is the same.
    fn file(&mut self, remote: &str, src: &Item) -> Result<(), Failure> {
        let job = self.job;
        job.check()?;
        let size = src.bytes();
        let to = job.dst_path(remote);
        let there = self.dst.stat(&to)?;
        if job.same && job.src_path(&src.path).as_deref() == Some(&to) {
            job.progress.skip(size);
            return Ok(());
        }
        match there {
            Some(Stat { kind: Kind::Dir, .. }) => {
                return Err(Failure::Said(format!("{to}: is a directory")));
            }
            Some(stat)
                if stat.kind == Kind::File && !self.needs_copy(&stat, &to, remote, src)? =>
            {
                job.progress.skip(size);
                return if job.req.moving { job.delete_source(src) } else { Ok(()) };
            }
            _ => {}
        }
        let name = to.rsplit('/').next().unwrap_or(&to);
        let current = job.progress.begin(&src.path, size);
        let result = if src.size < 0 || name.len() + job.suffix().len() > MAX_NAME {
            self.by_rclone(remote, &to, src, there.is_some())
        } else if job.req.moving && job.same && self.renamed(&to, src) {
            Ok(())
        } else {
            self.resumable(remote, &to, src, there.is_some(), &current)
                .and_then(|()| if job.req.moving { job.delete_source(src) } else { Ok(()) })
        };
        job.progress.end(&current, result.is_ok());
        result
    }

    /// Whether the file `stat` at `to` differs from `src`, as rclone tells: by size, then
    /// by modification time, and by hash where the times differ or checksums are asked for.
    fn needs_copy(
        &mut self,
        stat: &Stat,
        to: &str,
        remote: &str,
        src: &Item,
    ) -> Result<bool, Failure> {
        let job = self.job;
        if stat.size != src.bytes() {
            return Ok(true);
        }
        if job.req.checksum {
            return Ok(job.same_content(src, None, remote)? == Some(false));
        }
        let Some(window) = job.window else { return Ok(false) };
        if same_time(stat.mtime, src.mtime(), window) {
            return Ok(false);
        }
        if job.same_content(src, None, remote)? == Some(true) {
            // The same file with another time: the time is put right.
            let _ = self.dst.set_mtime(to, src.mtime());
            return Ok(false);
        }
        Ok(true)
    }

    /// Has rclone copy or move the file, whole.
    fn by_rclone(
        &mut self,
        remote: &str,
        to: &str,
        src: &Item,
        replaced: bool,
    ) -> Result<(), Failure> {
        let job = self.job;
        let mode = self.file_mode(to, src, replaced)?;
        let method = if job.req.moving { "operations/movefile" } else { "operations/copyfile" };
        let params = json!({
            "srcFs": job.req.src_fs, "srcRemote": src.path,
            "dstFs": job.req.dst_fs, "dstRemote": remote,
        });
        job.call(method, params)?;
        match mode {
            Some(mode) => self.dst.chmod(to, mode),
            None => Ok(()),
        }
    }

    /// Moves `src` inside its machine by renaming it. `false` when that cannot be done,
    /// such as across disks: the file is copied then.
    fn renamed(&mut self, to: &str, src: &Item) -> bool {
        let Some(from) = self.job.src_path(&src.path) else { return false };
        if let Some(dir) = parent(to)
            && self.mkdirs(dir).is_err()
        {
            return false;
        }
        self.dst.rename(&from, to).is_ok()
    }

    /// The permissions of `remote` on the source, without following a link.
    fn source_mode(&mut self, remote: &str) -> Result<Option<u32>, Failure> {
        let (Some(src), Some(path)) = (&mut self.src, self.job.src_path(remote)) else {
            return Ok(None);
        };
        match src.stat(&path)? {
            Some(stat) => Ok(Some(stat.mode)),
            None => Err(Failure::Said(format!("`{path}`: no such file"))),
        }
    }

    /// The target's umask, found once by making a file in `dir`, a directory of the
    /// target the copy writes to, and asking what it got: the umask takes from the read
    /// and write bits asked for, and execute is taken away where read is.
    fn umask(&mut self, dir: &str) -> Result<u32, Failure> {
        let job = self.job;
        let mut known = locked(&job.umask);
        if known.is_none() {
            self.mkdirs(dir)?;
            let name = format!(".rse-umask.{}{}", unique(), job.suffix());
            *known = Some(self.dst.probe(&join(dir, &name)).map(|got| {
                let rw = 0o666 & !got;
                rw | ((rw & 0o444) >> 2)
            }));
        }
        known.clone().unwrap_or(Err(Failure::Internal))
    }

    /// The permissions to give `to`, a copy of `src`, where `replaced` says whether the
    /// target has a file there; `None` when the copy gives none.
    fn file_mode(&mut self, to: &str, src: &Item, replaced: bool) -> Result<Option<u32>, Failure> {
        let Some(mode) = self.source_mode(&src.path)? else { return Ok(None) };
        if self.job.req.keep_permissions {
            return Ok(Some(mode));
        }
        if replaced && let Some(stat) = self.dst.stat(to)?.filter(|stat| stat.kind == Kind::File) {
            return Ok(Some(stat.mode));
        }
        Ok(Some(mode & !self.umask(parent(to).unwrap_or("/"))?))
    }

    /// Reads, before a directory copy makes anything, the directories that are to get
    /// permissions, deepest first: all of them when the copy keeps the source's, else
    /// those not there yet.
    fn dir_modes(
        &mut self,
        src_dir: &str,
        dst_dir: &str,
        dirs: &[String],
        target: &dyn Fn(&str) -> String,
    ) -> Result<Vec<DirMode>, Failure> {
        let job = self.job;
        let mut modes = Vec::new();
        if self.src.is_none() {
            return Ok(modes);
        }
        let all = std::iter::once((src_dir, dst_dir.to_owned()))
            .chain(dirs.iter().map(|dir| (dir.as_str(), target(dir))));
        for (dir, remote) in all {
            job.check()?;
            let Some(mode) = self.source_mode(dir)? else { continue };
            let path = job.dst_path(&remote);
            if !job.req.keep_permissions
                && self.dst.stat(&path)?.is_some_and(|stat| stat.kind == Kind::Dir)
            {
                continue;
            }
            modes.push(DirMode { path, mode });
        }
        modes.sort_by_key(|dir| std::cmp::Reverse(dir.path.matches('/').count()));
        Ok(modes)
    }

    /// Gives the directories their permissions, deepest first, less the target's umask
    /// unless the copy keeps the source's. After a copy that did not finish, their owner
    /// keeps all the bits, so that the next copy can go on in them.
    fn give_dir_modes(&mut self, modes: &[DirMode], unfinished: bool) -> Result<(), Failure> {
        if modes.is_empty() {
            return Ok(());
        }
        // Also for a copy that was stopped.
        self.dst.heed(false);
        let given = (|| {
            for dir in modes {
                // A directory the copy did not make, such as an empty one it leaves out.
                if self.dst.stat(&dir.path)?.is_none() {
                    continue;
                }
                let mut mode = dir.mode;
                if !self.job.req.keep_permissions {
                    mode &= !self.umask(&dir.path)?;
                }
                if unfinished {
                    mode |= 0o700;
                }
                self.dst.chmod(&dir.path, mode)?;
            }
            Ok(())
        })();
        self.dst.heed(true);
        given
    }

    /// Copies `src` to `to` through its partial file, which is resumed when it is the
    /// start of `src`, and left in place when the copy is stopped or fails.
    fn resumable(
        &mut self,
        remote: &str,
        to: &str,
        src: &Item,
        replaced: bool,
        current: &Current,
    ) -> Result<(), Failure> {
        let job = self.job;
        let part = format!("{to}{}", job.suffix());
        let part_remote = format!("{remote}{}", job.suffix());
        let size = src.bytes();
        let mode = self.file_mode(to, src, replaced)?;
        // Whether the partial file has its permissions from when it was opened, which
        // leaves only those an owner needs to write it to give once it is renamed.
        let mut given = mode.is_none();
        let partial = self.dst.stat(&part)?;
        if partial.is_some_and(|stat| stat.kind != Kind::File) {
            return Err(Failure::Said(format!(
                "refusing to write {part:?}: not a regular file; remove it to copy the file again"
            )));
        }
        // Inside one server the server copies the file itself, from its start: a partial
        // file there is not resumed, which would take the rest through this machine.
        let on_server = job.same && matches!(job.req.dst, Spec::Sftp { .. });
        let mut offset = match partial {
            Some(stat) if !on_server => self.resume_at(&part, &stat, src, false)?,
            _ => 0,
        };
        job.progress.starts_at(current, offset);

        // A partial file this copy wrote and leaves, stopped or failing, is marked as a
        // copy of this source.
        let mut wrote = false;
        let result = (|| {
            let mut written = false;
            // A clone on the same disk has nothing to resume, nor to check.
            let mut cloned = false;
            if let (None, true, Spec::Local { clones: true, .. }, Some(from)) =
                (partial, job.same, &job.req.dst, job.src_path(&src.path))
            {
                if let Some(dir) = parent(&part) {
                    self.mkdirs(dir)?;
                }
                cloned = self.dst.clone_file(&from, &part);
                written = cloned;
            }
            if !written && on_server {
                written = self.copy_on_server(&part, src)?;
            }
            // The source is hashed while it is sent, where that takes no long reading twice.
            let ask = !cloned && size <= QUICK_HASH;
            let mut ours = ask.then(|| job.ask_source_sum(src)).flatten();
            let mut again = false;
            // Nothing is at its place, and nothing is to be written over there.
            let mut new = partial.is_none() && !written && !on_server;
            loop {
                if !written {
                    wrote = true;
                    let from = (!new).then_some(offset);
                    new = false;
                    let opened = self.write(&part, src, from, mode, current)?;
                    given |= opened && mode.is_some_and(|mode| mode & OWNER_RW == OWNER_RW);
                }
                written = false;
                current.bytes.store(size, Ordering::Relaxed);
                let same = if cloned {
                    Some(true)
                } else {
                    job.same_content(src, ours.take(), &part_remote)?
                };
                let why = if same == Some(true) {
                    None
                } else {
                    let have = self.dst.stat(&part)?.map_or(0, |stat| stat.size);
                    if have == size {
                        same.map(|_| "the contents differ".to_owned())
                    } else {
                        Some(format!("sizes differ: source {size}, partial file {have}"))
                    }
                };
                let Some(why) = why else { break };
                if again {
                    let _ = self.dst.remove(&part);
                    wrote = false;
                    return Err(Failure::Said(format!("corrupted on transfer: {why}")));
                }
                // Once more, from the start.
                again = true;
                cloned = false;
                offset = 0;
                job.progress.starts_at(current, 0);
            }
            let _ = self.dst.set_mtime(&part, src.mtime());
            self.dst.rename(&part, to)?;
            wrote = false;
            if let (false, Some(mode)) = (given, mode) {
                self.dst.chmod(to, mode)?;
            }
            Ok(())
        })();
        if result.is_err() && wrote {
            self.dst.heed(false);
            let _ = self.dst.set_mtime(&part, src.mtime());
            self.dst.heed(true);
        }
        result
    }

    /// Where to resume the partial file `part`, a partial copy of `src`: back by the
    /// target's slack from its end, if what it has there is what `src` has. Otherwise 0,
    /// to start over. Unless this copy wrote it (`own`), it must have the modification
    /// time of `src`, which a copy that leaves one gives it: one whose source has changed
    /// since, or which a crash left with the time of its last write, is not resumed.
    fn resume_at(
        &mut self,
        part: &str,
        partial: &Stat,
        src: &Item,
        own: bool,
    ) -> Result<u64, Failure> {
        if partial.size > src.bytes() {
            return Ok(0);
        }
        if !own && !same_time(partial.mtime, src.mtime(), self.dst.precision()) {
            return Ok(0);
        }
        let offset = partial.size.saturating_sub(self.dst.slack());
        if offset == 0 {
            return Ok(0);
        }
        let n = TAIL.min(offset);
        let len = usize::try_from(n).map_err(|_| Failure::Internal)?;
        let Ok(ours) = self.dst.read(part, offset - n, len) else { return Ok(0) };
        let mut theirs = Vec::with_capacity(len);
        self.job
            .open(self.src.as_deref_mut(), src, offset - n)?
            .take(n)
            .read_to_end(&mut theirs)
            .map_err(|e| Failure::Said(format!("reading {}: {e}", src.path)))?;
        Ok(if ours == theirs { offset } else { 0 })
    }

    /// Copies `src` to the partial file `part`, all of it to a file that is not there yet
    /// (`from` `None`) or what comes after `from` bytes, trying again where the last
    /// try got to when the source or the connection fails. Says whether the file was
    /// opened, and so got its permissions.
    fn write(
        &mut self,
        part: &str,
        src: &Item,
        mut from: Option<u64>,
        mode: Option<u32>,
        current: &Current,
    ) -> Result<bool, Failure> {
        let job = self.job;
        if let Some(dir) = parent(part) {
            self.mkdirs(dir)?;
        }
        let mut opened = false;
        let mut tries = 1;
        loop {
            current.bytes.store(from.unwrap_or(0), Ordering::Relaxed);
            let failed = match self.write_once(part, src, from, mode, current) {
                Ok(once) => return Ok(opened || once),
                Err(failed) => failed,
            };
            opened = true;
            if job.stopped() {
                return Err(Failure::Stopped);
            }
            if !failed.retry || tries >= job.retries {
                return Err(failed.failure);
            }
            tries += 1;
            from = match self.dst.stat(part) {
                Ok(Some(partial)) => match self.resume_at(part, &partial, src, true) {
                    Ok(offset) => Some(offset),
                    Err(_) => return Err(failed.failure),
                },
                Ok(None) => None,
                Err(_) => return Err(failed.failure),
            };
        }
    }

    fn write_once(
        &mut self,
        part: &str,
        src: &Item,
        from: Option<u64>,
        mode: Option<u32>,
        current: &Current,
    ) -> Result<bool, WriteFailed> {
        let size = src.bytes();
        let mut from = from;
        loop {
            let offset = from.unwrap_or(0);
            if offset == size && offset > 0 {
                return Ok(false);
            }
            let freed = AtomicBool::new(false);
            let n = self.write_on(part, src, from, mode, current, &freed)?;
            if offset + n == size {
                return Ok(mode.is_some());
            }
            if self.job.stopped() {
                return Err(WriteFailed { retry: false, failure: Failure::Stopped });
            }
            if !freed.load(Ordering::Relaxed) {
                let failure = format!("source ended after {} of {size} bytes", offset + n);
                return Err(WriteFailed { retry: true, failure: Failure::Said(failure) });
            }
            from = Some(offset + n);
        }
    }

    /// Writes what `src` has after `from` to `part`, reading it over the sessions that
    /// are free. Ends early, and sets `freed`, when others have come free that would at
    /// least double them.
    fn write_on(
        &mut self,
        part: &str,
        src: &Item,
        from: Option<u64>,
        mode: Option<u32>,
        current: &Current,
        freed: &AtomicBool,
    ) -> Result<u64, WriteFailed> {
        let job = self.job;
        let offset = from.unwrap_or(0);
        let want = src.bytes() - offset;
        let mode = mode.map(|mode| mode | OWNER_RW);
        if self.src.is_none() && matches!(job.req.dst, Spec::Local { .. }) && job.streams(want) {
            return job.write_apart(part, src, from, mode, current);
        }
        let path = job.src_path(&src.path).unwrap_or_default();
        let mut helpers = job.helpers(&path, want);
        let used = helpers.len() + 1;
        let n = std::thread::scope(|scope| -> Result<u64, WriteFailed> {
            let source = match self.src.as_deref_mut() {
                _ if want == 0 => Box::new(io::empty()),
                Some(own) if !helpers.is_empty() => {
                    let targets = std::iter::once(own).chain(helpers.iter_mut().map(|h| &mut **h));
                    let lanes = Lanes::read(scope, targets.collect(), &path, offset, want);
                    job.own_source(src, offset, Box::new(lanes))
                }
                own => job.open(own, src, offset)?,
            };
            let mut source = UntilMore { source: source.take(want), job, used, freed };
            self.dst.write(part, from, &mut source, mode, &current.bytes)
        });
        locked(&job.sessions).idle.extend(helpers);
        n
    }

    /// Copies `src`, a file of the target's own server, to `part` with the server's own
    /// `cp`. `false` when the server has no sh to run it.
    fn copy_on_server(&mut self, part: &str, src: &Item) -> Result<bool, Failure> {
        let job = self.job;
        let (Spec::Sftp { ssh, .. }, Some(from)) = (&job.req.dst, job.src_path(&src.path)) else {
            return Ok(false);
        };
        if !job.hosts.has_sh(ssh) {
            return Ok(false);
        }
        if let Some(dir) = parent(part) {
            self.mkdirs(dir)?;
        }
        // A link there would have `cp` write what it leads to.
        self.dst.remove(part)?;
        let op = HostOp::Copy {
            from: ShellDir::Absolute(from),
            to: ShellDir::Absolute(part.to_owned()),
            keep_permissions: true,
        };
        let Some(command) = command::command(&op, &job.req.names) else { return Ok(false) };
        let mut run = command::Running::spawn(ssh, &command)
            .map_err(|e| Failure::Said(format!("ssh: {e}")))?;
        let mut asked = false;
        loop {
            if let Some(end) = run.poll() {
                return if job.stopped() { Err(Failure::Stopped) } else { end.map(|()| true) };
            }
            if job.stopped() && !asked {
                run.terminate();
                asked = true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
