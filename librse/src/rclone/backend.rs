//! The `Backend` trait and its implementations.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// What went wrong on this side of rclone, for a program that says it in its own words
/// ([`word_with`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Local {
    #[error("rclone has been shut down")]
    ShutDown,
    #[error("invalid rc call: {error}")]
    BadCall { error: String },
    #[error("invalid JSON from rclone: {error}")]
    BadJson { error: String },
    #[error("unexpected reply from {method}: {error}")]
    UnexpectedReply { method: String, error: String },
    #[error("{method} did not return a jobid")]
    NoJobId { method: String },
    #[error("cannot reach rclone rcd at {url}: {error}")]
    Unreachable { url: String, error: String },
    #[error("reading reply from rcd: {error}")]
    BadReply { error: String },
}

/// How the program says a [`Local`] error.
static WORDS: std::sync::OnceLock<fn(&Local) -> String> = std::sync::OnceLock::new();

/// Has every [`Local`] error from now on said as `word` says it, in place of English: for
/// a program whose messages are in its user's language. The first call counts.
pub fn word_with(word: fn(&Local) -> String) {
    let _ = WORDS.set(word);
}

/// An error returned by an rc call, or a failure to reach rclone at all.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct RpcError {
    /// HTTP-style status code from rclone; 0 when rclone could not be reached.
    pub status: i32,
    pub message: String,
    /// Set when the error is not rclone's own words but made here.
    pub local: Option<Local>,
}

impl RpcError {
    pub fn new(status: i32, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), local: None }
    }

    /// An error made here, in the program's words for it ([`word_with`]), or in English.
    pub fn local(status: i32, local: Local) -> Self {
        let message = WORDS.get().map_or_else(|| local.to_string(), |word| word(&local));
        Self { status, message, local: Some(local) }
    }

    /// Builds an error from rclone's error JSON (`{"error": "...", "status": 500, ...}`).
    pub fn from_output(status: i32, output: &str) -> Self {
        let message = serde_json::from_str::<Value>(output)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| output.trim().to_owned());
        Self::new(status, message)
    }
}

/// A way to call rclone's rc methods.
pub trait Backend: Send + Sync {
    /// Calls `method` with a JSON object and returns rclone's JSON reply.
    ///
    /// # Errors
    /// Returns the error rclone reported, or a transport error.
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError>;

    /// Releases rclone. No call may follow.
    fn finalize(&self) {}

    /// The fs string rclone is given for `fs`: `fs` itself, unless the backend reaches it
    /// another way.
    fn fs_string(&self, fs: &str) -> String {
        fs.to_owned()
    }

    /// Whether files of `fs` can be read through [`Self::open`], by an rclone that runs
    /// on this machine: what it calls the local disk is this machine's.
    fn reads(&self, _fs: &str) -> bool {
        false
    }

    /// Opens the file `remote` of `fs` for reading from `offset`: `len` bytes, or all
    /// that follow. More than `len` may come from a remote that does not tell the file's
    /// size. `group` names the reads [`Self::cancel_reads`] ends together.
    ///
    /// # Errors
    /// Returns rclone's error, e.g. for a file that is not there.
    fn open(
        &self,
        _fs: &str,
        _remote: &str,
        _offset: u64,
        _len: Option<u64>,
        _group: &str,
    ) -> Result<Box<dyn std::io::Read + Send>, RpcError> {
        Err(RpcError::new(501, "this rclone gives no file to read"))
    }

    /// Ends the reads of `group` that are under way, where the backend can: each then
    /// ends as a file does.
    fn cancel_reads(&self, _group: &str) {}

    /// Which rclone this is, for `--version`.
    fn describe(&self) -> Description;
}

/// Which rclone a [`Backend`] calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Description {
    #[error("embedded librclone")]
    Embedded,
    /// The rclone installed on this machine ([`super::Rcd`]).
    #[error("{program}")]
    Installed { program: String },
    #[error("rclone rcd at {url}")]
    Rcd { url: String },
    #[error("{0}")]
    Other(String),
}

/// A plain `http://` address of an rcd on another machine, which [`Http::new`] refuses.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "refusing {url}: plain http would send passwords readable over the network; use https, \
     or http to localhost"
)]
pub struct PlainHttp {
    pub url: String,
}

fn parse_reply(status: i32, output: &str) -> Result<Value, RpcError> {
    if status == 200 {
        if output.trim().is_empty() {
            return Ok(Value::Object(serde_json::Map::new()));
        }
        serde_json::from_str(output)
            .map_err(|e| RpcError::local(status, Local::BadJson { error: e.to_string() }))
    } else {
        Err(RpcError::from_output(status, output))
    }
}

/// rclone linked into this process through librclone.
#[cfg(feature = "librclone")]
pub struct Embedded {
    finalized: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "librclone")]
impl Embedded {
    /// Initializes the embedded rclone (once per process).
    ///
    /// The first call that reads rclone's config, such as `config/listremotes`, sets an
    /// environment variable through the C library, which Rust's lock on the environment
    /// does not cover: make it before other threads read the environment.
    pub fn new() -> Self {
        super::ffi::initialize();
        Self { finalized: std::sync::atomic::AtomicBool::new(false) }
    }

    /// The result of a call into rclone, which is refused after [`Backend::finalize`].
    fn call<T>(
        &self,
        call: impl FnOnce() -> Result<T, super::ffi::CallError>,
    ) -> Result<T, RpcError> {
        use super::ffi::CallError;
        if self.finalized.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(RpcError::local(0, Local::ShutDown));
        }
        call().map_err(|e| match e {
            CallError::Nul(e) => RpcError::local(0, Local::BadCall { error: e.to_string() }),
            CallError::ShutDown => RpcError::local(0, Local::ShutDown),
        })
    }
}

#[cfg(feature = "librclone")]
impl Default for Embedded {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "librclone")]
impl Backend for Embedded {
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        let (status, output) = self.call(|| super::ffi::rpc(method, &input.to_string()))?;
        parse_reply(status, &output)
    }

    fn finalize(&self) {
        use std::sync::atomic::Ordering;
        if !self.finalized.swap(true, Ordering::SeqCst) {
            super::ffi::finalize();
        }
    }

    fn reads(&self, _fs: &str) -> bool {
        true
    }

    fn open(
        &self,
        fs: &str,
        remote: &str,
        offset: u64,
        len: Option<u64>,
        group: &str,
    ) -> Result<Box<dyn std::io::Read + Send>, RpcError> {
        let mut params =
            serde_json::json!({ "fs": fs, "remote": remote, "offset": offset, "group": group });
        if let Some(len) = len {
            params["len"] = len.into();
        }
        let (status, output, file) = self.call(|| super::ffi::open(&params.to_string()))?;
        match file {
            Some(file) => Ok(Box::new(file)),
            None => Err(parse_reply(status, &output)
                .err()
                .unwrap_or_else(|| RpcError::new(500, "rse/open gave no file to read"))),
        }
    }

    fn cancel_reads(&self, group: &str) {
        let _ = self.rpc("rse/cancel", serde_json::json!({ "group": group }));
    }

    fn describe(&self) -> Description {
        Description::Embedded
    }
}

/// An external `rclone rcd` reached over HTTP.
pub struct Http {
    base: String,
    auth: Option<String>,
    agent: ureq::Agent,
    /// Found to run here and to serve its files ([`Backend::reads`]).
    serves: std::sync::atomic::AtomicBool,
    /// Whether it also serves what is not in its config ([`unconfigured`]), once asked.
    serves_unconfigured: std::sync::OnceLock<bool>,
    /// The reads under way, by group: set, they end.
    reads: Mutex<HashMap<String, Vec<std::sync::Weak<std::sync::atomic::AtomicBool>>>>,
}

impl Http {
    /// `url` is the rcd address, e.g. `http://localhost:5572`.
    ///
    /// # Errors
    /// Refuses plain `http://` to anything but this machine: the password, rclone.conf
    /// and every password typed into rse would cross the network readable by anyone.
    pub fn new(url: &str, user: Option<&str>, pass: Option<&str>) -> Result<Self, PlainHttp> {
        use base64::Engine;
        if !private_url(url) {
            return Err(PlainHttp { url: url.to_owned() });
        }
        let auth = user.map(|u| {
            let token = base64::engine::general_purpose::STANDARD
                .encode(format!("{u}:{}", pass.unwrap_or_default()));
            format!("Basic {token}")
        });
        // Requests to this machine never go through a proxy from the environment, as with
        // Go's, which rclone uses: plain http on to a proxy elsewhere would carry the
        // passwords in clear. An rc server never redirects, so none is followed.
        let proxy = if loopback(url) { None } else { ureq::Proxy::try_from_env() };
        // A connect timeout has std connect without blocking and wait in `poll`, which goes
        // on after a signal: a blocking connect that a signal (a window change, `SIGWINCH`)
        // interrupts on macOS returns `EINTR`, std's retry finds the socket connecting, and
        // the first write then fails with "Socket is not connected".
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(proxy)
            .max_redirects(0)
            .timeout_connect(Some(std::time::Duration::from_secs(30)))
            .build()
            .into();
        Ok(Self {
            base: url.trim_end_matches('/').to_owned(),
            auth,
            agent,
            serves: std::sync::atomic::AtomicBool::new(false),
            serves_unconfigured: std::sync::OnceLock::new(),
            reads: Mutex::default(),
        })
    }
}

/// Whether `url` is `https://`, or `http://` to the loopback interface.
fn private_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || (lower.starts_with("http://") && loopback(&lower))
}

/// Whether `url` names this machine: `localhost` or a loopback address.
fn loopback(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let Some((_, rest)) = lower.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match hostport.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(h, _)| h),
        None => hostport.split(':').next().unwrap_or_default(),
    };
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Whether `fs` holds settings of its own rather than those of rclone's config: a remote
/// made on the spot (`:sftp,host=box:`) or one with options (`nas,ssh=x:`). rclone 1.76.1
/// and newer serves no files of these.
fn unconfigured(fs: &str) -> bool {
    if fs.starts_with('/') {
        return false;
    }
    let (inline, rest) = fs.strip_prefix(':').map_or((false, fs), |rest| (true, rest));
    let name = rest.split(':').next().unwrap_or_default();
    name.contains(',') || (inline && name != "local")
}

impl Backend for Http {
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        let url = format!("{}/{method}", self.base);
        let mut req = self.agent.post(&url).header("Content-Type", "application/json");
        if let Some(auth) = &self.auth {
            req = req.header("Authorization", auth);
        }
        let mut resp = req.send(input.to_string()).map_err(|e| {
            RpcError::local(0, Local::Unreachable { url: self.base.clone(), error: e.to_string() })
        })?;
        let status = i32::from(resp.status().as_u16());
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| RpcError::local(status, Local::BadReply { error: e.to_string() }))?;
        parse_reply(status, &body)
    }

    fn describe(&self) -> Description {
        Description::Rcd { url: self.base.clone() }
    }

    /// An rcd on this machine that serves the files of its remotes (`--rc-serve`), found
    /// by a file made here and read through it: a loopback address may lead to another
    /// machine.
    fn reads(&self, fs: &str) -> bool {
        use std::sync::atomic::Ordering;
        if self.file_url(fs, "x").is_none() || !loopback(&self.base) {
            return false;
        }
        if !self.serves.load(Ordering::Relaxed) && self.serves_this_machine() == Some(true) {
            self.serves.store(true, Ordering::Relaxed);
        }
        self.serves.load(Ordering::Relaxed)
            && (!unconfigured(fs)
                || *self.serves_unconfigured.get_or_init(|| self.asked_unconfigured()))
    }

    fn open(
        &self,
        fs: &str,
        remote: &str,
        offset: u64,
        len: Option<u64>,
        group: &str,
    ) -> Result<Box<dyn std::io::Read + Send>, RpcError> {
        let url = self
            .file_url(fs, remote)
            .ok_or_else(|| RpcError::new(400, "an fs or a file the rcd cannot be asked for"))?;
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if let Ok(mut reads) = self.reads.lock() {
            let group = reads.entry(group.to_owned()).or_default();
            group.retain(|read| read.strong_count() > 0);
            group.push(Arc::downgrade(&cancelled));
        }
        let mut req = self.agent.get(url);
        if let Some(auth) = &self.auth {
            req = req.header("Authorization", auth);
        }
        match len {
            Some(len) => {
                let last = offset + len.max(1) - 1;
                req = req.header("Range", format!("bytes={offset}-{last}"));
            }
            None if offset > 0 => req = req.header("Range", format!("bytes={offset}-")),
            None => {}
        }
        // On a thread of its own, so that a server that goes silent can be left.
        let (send, parts) = std::sync::mpsc::sync_channel(8);
        let base = self.base.clone();
        std::thread::Builder::new()
            .name("rcd read".to_owned())
            .spawn(move || pump(req, &base, offset, &send))
            .map_err(|e| RpcError::new(0, e.to_string()))?;
        let mut reader = Pumped { parts, cancelled, part: Vec::new(), at: 0, ended: false };
        match reader.next() {
            // The server has the file: what follows is what it holds.
            Some(Ok(_)) => Ok(Box::new(reader)),
            Some(Err(e)) => Err(e),
            None => Err(RpcError::new(0, "the read was ended")),
        }
    }

    fn cancel_reads(&self, group: &str) {
        let reads = self.reads.lock().ok().and_then(|mut reads| reads.remove(group));
        for read in reads.into_iter().flatten().filter_map(|read| read.upgrade()) {
            read.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Asks for a file and sends an empty part once the server has it, then its bytes.
fn pump(
    req: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    base: &str,
    offset: u64,
    send: &std::sync::mpsc::SyncSender<Result<Vec<u8>, RpcError>>,
) {
    use std::io::Read;
    let lost =
        |e: String| RpcError::local(0, Local::Unreachable { url: base.to_owned(), error: e });
    let mut resp = match req.call() {
        Ok(resp) => resp,
        Err(e) => return drop(send.send(Err(lost(e.to_string())))),
    };
    let status = resp.status().as_u16();
    // 206 for a part; the whole file comes as 200.
    if status != 206 && !(status == 200 && offset == 0) {
        let said = resp.body_mut().read_to_string().unwrap_or_default();
        return drop(send.send(Err(RpcError::from_output(i32::from(status), &said))));
    }
    if send.send(Ok(Vec::new())).is_err() {
        return;
    }
    let mut body = resp.into_body().into_reader();
    loop {
        let mut part = vec![0u8; 128 * 1024];
        let part = match body.read(&mut part) {
            Ok(0) => return,
            Ok(n) => {
                part.truncate(n);
                Ok(part)
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => Err(lost(e.to_string())),
        };
        let failed = part.is_err();
        if send.send(part).is_err() || failed {
            return;
        }
    }
}

/// The reading end of [`pump`].
struct Pumped {
    parts: std::sync::mpsc::Receiver<Result<Vec<u8>, RpcError>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    part: Vec<u8>,
    at: usize,
    ended: bool,
}

impl Pumped {
    /// The next part; `None` at the end, or once cancelled.
    fn next(&mut self) -> Option<Result<Vec<u8>, RpcError>> {
        use std::sync::mpsc::RecvTimeoutError;
        loop {
            if self.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            match self.parts.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(part) => return Some(part),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl std::io::Read for Pumped {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.part.len() {
            if self.ended {
                return Ok(0);
            }
            match self.next() {
                Some(Ok(part)) => (self.part, self.at) = (part, 0),
                Some(Err(e)) => {
                    self.ended = true;
                    return Err(std::io::Error::other(e.to_string()));
                }
                None => self.ended = true,
            }
        }
        let n = buf.len().min(self.part.len() - self.at);
        buf[..n].copy_from_slice(&self.part[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Http {
    /// Whether a file made on this machine is read through the rcd as it is; `None` when
    /// no file could be made.
    fn serves_this_machine(&self) -> Option<bool> {
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        static PROBES: AtomicUsize = AtomicUsize::new(0);
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        let n = PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!(".rse-here.{}.{}.{n}", std::process::id(), since.as_nanos());
        let dir = std::env::temp_dir();
        let path = dir.join(&name);
        let mut options = std::fs::OpenOptions::new();
        let mut file = options.write(true).create_new(true).mode(0o600).open(&path).ok()?;
        let written = file.write_all(name.as_bytes());
        drop(file);
        let read = written.ok().and_then(|()| self.open(dir.to_str()?, &name, 0, None, "").ok());
        let same = read.is_some_and(|read| {
            let mut said = String::new();
            read.take(1024).read_to_string(&mut said).is_ok() && said == name
        });
        let _ = std::fs::remove_file(&path);
        Some(same)
    }

    /// Whether a file of a remote not in the config would be served: one that is not
    /// there is then not found, and not refused.
    fn asked_unconfigured(&self) -> bool {
        self.open(":memory:", "none", 0, None, "").err().is_none_or(|e| e.status == 404)
    }

    /// The address of the file `remote` of `fs`, as `--rc-serve` has it. `None` for what
    /// such an address cannot name.
    fn file_url(&self, fs: &str, remote: &str) -> Option<String> {
        use std::fmt::Write;
        // The fs ends at the first `]`, and a path that ends in `/` is a directory.
        if fs.contains(']') || remote.is_empty() || remote.ends_with('/') {
            return None;
        }
        let mut url = format!("{}/", self.base);
        for byte in format!("[{fs}]/{remote}").bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                url.push(char::from(byte));
            } else {
                let _ = write!(url, "%{byte:02X}");
            }
        }
        Some(url)
    }
}

type Handler = dyn Fn(&str, &Value) -> Result<Value, RpcError> + Send + Sync;

/// Listing jobs by id, with their result once the closure has answered.
type FakeListings = Arc<Mutex<HashMap<i64, Option<Result<Value, RpcError>>>>>;

/// A scripted backend for tests: every call goes to a closure and is logged.
///
/// A listing started as a job (`_async`), as rclone runs it, is answered by the closure
/// in a thread of its own, without `_async` and `_config`; `job/status` and `job/stop`
/// for it are answered here, and its `job/status` calls are not logged.
///
/// A closure that keeps its caller waiting on purpose, as a slow or silent server does,
/// waits with [`FakeBackend::stall`] or [`FakeBackend::stall_until`]: [`FakeBackend::stalled`]
/// then tells a test that waits for the work in hand to end which of it will not end yet.
pub struct FakeBackend {
    handler: Arc<Handler>,
    calls: Mutex<Vec<(String, Value)>>,
    listings: FakeListings,
    next_listing: AtomicI64,
    stalled: Arc<AtomicUsize>,
    /// The calls of the listing jobs under way, by job id.
    held: Mutex<HashMap<i64, Arc<Held>>>,
}

/// One call of the closure: whether it is waiting on purpose, counted in `stalled` while
/// it does and its caller still waits for it.
struct Held {
    stalled: Arc<AtomicUsize>,
    /// Waiting on purpose, and given up by its caller (a listing job that was stopped).
    state: Mutex<(bool, bool)>,
}

impl Held {
    fn new(stalled: &Arc<AtomicUsize>) -> Arc<Self> {
        Arc::new(Self { stalled: stalled.clone(), state: Mutex::new((false, false)) })
    }

    fn waiting(&self, now: bool) {
        if let Ok(mut state) = self.state.lock()
            && state.0 != now
        {
            state.0 = now;
            self.count(now && !state.1, !now && !state.1);
        }
    }

    fn given_up(&self) {
        if let Ok(mut state) = self.state.lock()
            && !state.1
        {
            state.1 = true;
            self.count(false, state.0);
        }
    }

    fn count(&self, up: bool, down: bool) {
        if up {
            self.stalled.fetch_add(1, Ordering::SeqCst);
        } else if down {
            self.stalled.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

thread_local! {
    /// The call of the closure this thread is answering.
    static HELD: RefCell<Option<Arc<Held>>> = const { RefCell::new(None) };
}

/// Runs `handler` as the call `held`, for [`FakeBackend::stall_until`] to find.
fn answer(
    handler: &Handler,
    held: &Arc<Held>,
    method: &str,
    input: &Value,
) -> Result<Value, RpcError> {
    let before = HELD.with(|h| h.replace(Some(held.clone())));
    let reply = handler(method, input);
    HELD.with(|h| h.replace(before));
    reply
}

/// The first job id of a listing, above any the closures make up.
const FAKE_LISTING_IDS: i64 = 1 << 40;

impl FakeBackend {
    pub fn new(
        handler: impl Fn(&str, &Value) -> Result<Value, RpcError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            handler: Arc::new(handler),
            calls: Mutex::new(Vec::new()),
            listings: Arc::default(),
            next_listing: AtomicI64::new(FAKE_LISTING_IDS),
            stalled: Arc::default(),
            held: Mutex::default(),
        }
    }

    /// How many of this backend's closures are waiting on purpose just now, with a caller
    /// that still waits for them: not those of a listing job that was stopped.
    pub fn stalled(&self) -> usize {
        self.stalled.load(Ordering::SeqCst)
    }

    /// Inside a closure: keeps the caller waiting for `time`, as a slow server does.
    pub fn stall(time: Duration) {
        let end = Instant::now() + time;
        Self::stall_until(|| Instant::now() >= end);
    }

    /// Inside a closure: keeps the caller waiting until `done` holds, as a server that has
    /// stopped answering does.
    pub fn stall_until(done: impl Fn() -> bool) {
        let held = HELD.with(|h| h.borrow().clone());
        if let Some(held) = &held {
            held.waiting(true);
        }
        while !done() {
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(held) = &held {
            held.waiting(false);
        }
    }

    /// All calls made so far, in order.
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// The calls to one method.
    pub fn calls_to(&self, method: &str) -> Vec<Value> {
        self.calls().into_iter().filter(|(m, _)| m == method).map(|(_, v)| v).collect()
    }

    fn start_listing(&self, input: &Value) -> Value {
        let id = self.next_listing.fetch_add(1, Ordering::SeqCst);
        let mut sync = input.clone();
        if let Value::Object(map) = &mut sync {
            map.remove("_async");
            map.remove("_config");
        }
        if let Ok(mut l) = self.listings.lock() {
            l.insert(id, None);
        }
        let (handler, listings) = (self.handler.clone(), self.listings.clone());
        let held = Held::new(&self.stalled);
        if let Ok(mut all) = self.held.lock() {
            all.insert(id, held.clone());
        }
        std::thread::spawn(move || {
            let result = answer(&*handler, &held, "operations/list", &sync);
            if let Ok(mut l) = listings.lock()
                && let Some(slot) = l.get_mut(&id)
            {
                *slot = Some(result);
            }
        });
        json!({ "jobid": id })
    }

    /// The answer to `job/status` or `job/stop` for a listing job, `None` for other jobs.
    fn listing_job(&self, method: &str, id: i64) -> Option<Result<Value, RpcError>> {
        let mut listings = self.listings.lock().ok()?;
        let done = listings.get(&id)?.clone();
        Some(match (method, done) {
            ("job/stop", _) => {
                listings.remove(&id);
                if let Some(held) = self.held.lock().ok().and_then(|mut all| all.remove(&id)) {
                    held.given_up();
                }
                Ok(json!({}))
            }
            ("job/status", None) => Ok(json!({ "id": id, "finished": false, "success": false })),
            ("job/status", Some(Ok(output))) => {
                Ok(json!({ "id": id, "finished": true, "success": true, "output": output }))
            }
            ("job/status", Some(Err(e))) => {
                Ok(json!({ "id": id, "finished": true, "success": false, "error": e.message }))
            }
            _ => return None,
        })
    }
}

impl Backend for FakeBackend {
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        let job = input.get("jobid").and_then(Value::as_i64).filter(|&id| id >= FAKE_LISTING_IDS);
        if (method != "job/status" || job.is_none())
            && let Ok(mut calls) = self.calls.lock()
        {
            calls.push((method.to_owned(), input.clone()));
        }
        if method == "operations/list" && input.get("_async").and_then(Value::as_bool) == Some(true)
        {
            return Ok(self.start_listing(&input));
        }
        if let Some(reply) = job.and_then(|id| self.listing_job(method, id)) {
            return reply;
        }
        answer(&*self.handler, &Held::new(&self.stalled), method, &input)
    }

    fn describe(&self) -> Description {
        Description::Other("fake backend".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn error_json_is_unwrapped() {
        let e = RpcError::from_output(404, r#"{"error":"directory not found","status":404}"#);
        assert_eq!(e, RpcError::new(404, "directory not found"));
    }

    #[test]
    fn remotes_with_settings_of_their_own_are_told_from_configured_ones() {
        for fs in ["/a,b:c", "nas:", "nas:a,b", ":local:/a", "my remote:x"] {
            assert!(!unconfigured(fs), "{fs}");
        }
        for fs in [":memory:", ":sftp,host=box:", "nas,ssh='a:b':x", ":local,links=true:/a"] {
            assert!(unconfigured(fs), "{fs}");
        }
    }

    #[test]
    fn non_json_error_is_kept_verbatim() {
        let e = RpcError::from_output(500, "boom\n");
        assert_eq!(e.message, "boom");
    }

    #[test]
    fn empty_ok_reply_is_an_empty_object() {
        assert_eq!(parse_reply(200, "").unwrap(), json!({}));
    }

    /// Serves one HTTP request with `status` and `body`, returning what was received.
    fn one_shot_server(
        status: u16,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = conn.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req);
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if req.len() >= head_end + 4 + len {
                        break;
                    }
                }
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            conn.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&req).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn plain_http_only_to_this_machine() {
        for url in [
            "http://localhost:5572",
            "http://127.0.0.1:1/",
            "http://[::1]:5572",
            "https://nas:5572",
        ] {
            assert!(private_url(url), "{url}");
        }
        for url in [
            "http://nas:5572",
            "http://10.0.0.2",
            "http://localhost.evil.com",
            "http://127.0.0.1@nas/",
            "ftp://localhost",
        ] {
            assert!(!private_url(url), "{url}");
        }
        assert!(Http::new("http://nas:5572", None, None).is_err());
    }

    #[test]
    fn requests_to_this_machine_skip_proxies_and_redirects() {
        let local = Http::new("http://localhost:5572", None, None).unwrap();
        assert!(local.agent.config().proxy().is_none());
        assert_eq!(local.agent.config().max_redirects(), 0);
        assert!(loopback("https://[::1]:5572/") && loopback("http://127.0.0.2"));
        assert!(!loopback("https://nas:5572") && !loopback("http://localhost@nas"));
    }

    #[test]
    fn http_backend_posts_json_with_basic_auth() {
        let (url, server) = one_shot_server(200, r#"{"a":1}"#);
        let b = Http::new(&url, Some("me"), Some("secret")).unwrap();
        assert_eq!(b.rpc("rc/noop", json!({"a": 1})).unwrap(), json!({"a": 1}));
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /rc/noop "), "{req}");
        // `base64("me:secret")`
        assert!(req.contains("Basic bWU6c2VjcmV0"), "{req}");
        assert!(req.ends_with(r#"{"a":1}"#), "{req}");
    }

    #[test]
    fn http_backend_maps_errors() {
        let (url, server) =
            one_shot_server(404, r#"{"error":"couldn't find method","status":404}"#);
        let b = Http::new(&url, None, None).unwrap();
        assert_eq!(
            b.rpc("no/such", json!({})).unwrap_err(),
            RpcError::new(404, "couldn't find method")
        );
        server.join().unwrap();
        let unreachable = Http::new("http://127.0.0.1:1", None, None).unwrap();
        let e = unreachable.rpc("rc/noop", json!({})).unwrap_err();
        assert_eq!(e.status, 0);
        assert!(e.message.contains("cannot reach rclone rcd"), "{e}");
    }

    #[test]
    fn fake_backend_logs_calls() {
        let b = FakeBackend::new(|m, _| Ok(json!({ "m": m })));
        assert_eq!(b.rpc("rc/noop", json!({"a": 1})).unwrap(), json!({"m": "rc/noop"}));
        assert_eq!(b.calls_to("rc/noop"), vec![json!({"a": 1})]);
    }
}
