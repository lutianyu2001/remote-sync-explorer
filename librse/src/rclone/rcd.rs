//! An `rclone rcd` of this program's own: the rclone installed on this machine, started
//! in the background and stopped with it.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::backend::{Backend, Description, Http, RpcError};
use super::release;

/// The oldest rclone [`Rcd`] works with: the first that goes on running when it meets an
/// encrypted config, and takes its password afterwards ([`super::api::unlock_config`]).
pub const OLDEST_RCLONE: &str = "v1.72.0";

/// How long rclone may take to say where it listens.
const START: Duration = Duration::from_secs(30);
/// How long it may take to end when asked, before it is killed.
const STOP: Duration = Duration::from_secs(3);

/// Runs the command line it is given until its own input ends, which it does however this
/// program ends, killed outright included. rclone's own input is `/dev/null`, as that of
/// any command a shell puts in the background.
const UNTIL_INPUT_ENDS: &str =
    r#""$@" & pid=$!; exec >/dev/null 2>&1; read -r _; kill "$pid"; wait "$pid""#;

/// Settings of rclone's in the environment that would move, close or open to others the
/// server started here, start another beside it, or hide the line that says where it
/// listens: every variable that starts with one of the first, and the others.
const SERVER_SETTINGS: [&str; 2] = ["RCLONE_RC_", "RCLONE_METRICS_"];
const SETTINGS: [&str; 10] = [
    "RCLONE_RC",
    "RCLONE_LOG_FILE",
    "RCLONE_LOG_FORMAT",
    "RCLONE_LOG_LEVEL",
    "RCLONE_LOG_SYSTEMD",
    "RCLONE_QUIET",
    "RCLONE_SYSLOG",
    "RCLONE_USE_JSON_LOG",
    "RCLONE_VERBOSE",
    "RCLONE_WINDOWS_EVENT_LOG_LEVEL",
];

/// Why there is no rclone to call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoRclone {
    #[error("rclone is not installed: no rclone on the PATH")]
    NotInstalled,
    #[error("{program} is rclone {version}, and {OLDEST_RCLONE} or newer is needed")]
    TooOld { program: String, version: String },
    /// It could not be run, or ended or said nothing where it was to listen.
    #[error("{program} could not be started: {error}")]
    NotStarted { program: String, error: String },
}

/// The rclone installed on this machine, running `rclone rcd` for this program alone: on
/// a free port of the loopback interface, with a password made for the occasion. It is
/// stopped by [`Backend::finalize`], when dropped, and when this program ends in any way.
///
/// What rclone logs goes to this program's standard error, as the built-in one's does.
pub struct Rcd {
    http: Http,
    program: PathBuf,
    /// `None` once stopped.
    process: Mutex<Option<Process>>,
}

impl Rcd {
    /// Starts the `rclone` on the `PATH`, with `options` added to its command line.
    ///
    /// # Errors
    /// Tells whether rclone is not installed, too old, or did not start.
    pub fn start(options: &[&str]) -> Result<Self, NoRclone> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self::start_program(&find_in(&path).ok_or(NoRclone::NotInstalled)?, options)
    }

    /// Starts `program`, an rclone, with `options` added to its command line.
    ///
    /// # Errors
    /// Tells whether it is too old or did not start.
    pub fn start_program(program: &Path, options: &[&str]) -> Result<Self, NoRclone> {
        let failed =
            |error: String| NoRclone::NotStarted { program: program.display().to_string(), error };
        let password = password().map_err(|e| failed(e.to_string()))?;
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", UNTIL_INPUT_ENDS, "sh"])
            .arg(program)
            .args(["rcd", "--rc-addr", "127.0.0.1:0", "--rc-serve", "--ask-password=false"])
            .args(options);
        for (name, _) in std::env::vars_os() {
            let name_bytes = name.as_encoded_bytes();
            if SERVER_SETTINGS.iter().any(|s| name_bytes.starts_with(s.as_bytes())) {
                command.env_remove(name);
            }
        }
        for name in SETTINGS {
            command.env_remove(name);
        }
        // In the environment rather than on the command line, which others see in `ps`.
        command.env("RCLONE_RC_USER", USER).env("RCLONE_RC_PASS", &password);
        // A group of its own: a key that interrupts this program in a terminal is not
        // rclone's, and what is left of the group can be killed at once.
        let mut process = command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| failed(e.to_string()))?;
        let said = process.stderr.take();
        // From here on dropping it stops rclone.
        let (logging, logged) = sync_channel(0);
        let process = Process { shell: process, logged };
        let (send, listens) = sync_channel(1);
        if let Some(said) = said {
            std::thread::Builder::new()
                .name("rclone log".to_owned())
                .spawn(move || {
                    follow(said, &send);
                    drop(logging);
                })
                .map_err(|e| failed(e.to_string()))?;
        }
        let url = match listens.recv_timeout(START) {
            Ok(Ok(url)) => url,
            Ok(Err(said)) => return Err(failed(said)),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return Err(failed("it did not say where it listens".to_owned()));
            }
        };
        let http =
            Http::new(&url, Some(USER), Some(&password)).map_err(|e| failed(e.to_string()))?;
        let version =
            http.rpc("core/version", json!({})).map_err(|e| failed(e.to_string()))?["version"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
        if release(&version) < release(OLDEST_RCLONE) {
            return Err(NoRclone::TooOld { program: program.display().to_string(), version });
        }
        Ok(Self { http, program: program.to_owned(), process: Mutex::new(Some(process)) })
    }

    fn stop(&self) {
        let process = self.process.lock().ok().and_then(|mut slot| slot.take());
        drop(process);
    }
}

const USER: &str = "librse";

impl Drop for Rcd {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Backend for Rcd {
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        self.http.rpc(method, input)
    }

    fn finalize(&self) {
        self.stop();
    }

    fn reads(&self, fs: &str) -> bool {
        self.http.reads(fs)
    }

    fn open(
        &self,
        fs: &str,
        remote: &str,
        offset: u64,
        len: Option<u64>,
        group: &str,
    ) -> Result<Box<dyn Read + Send>, RpcError> {
        self.http.open(fs, remote, offset, len, group)
    }

    fn cancel_reads(&self, group: &str) {
        self.http.cancel_reads(group);
    }

    fn describe(&self) -> Description {
        Description::Installed { program: self.program.display().to_string() }
    }
}

/// rclone at work, stopped when dropped.
struct Process {
    /// The shell that watches over it.
    shell: Child,
    /// Closed once all that rclone logged is passed on.
    logged: Receiver<()>,
}

impl Drop for Process {
    /// Ends the input of the shell, which stops rclone, and waits for both and for the last
    /// of the log; kills what does not end.
    fn drop(&mut self) {
        drop(self.shell.stdin.take());
        let begun = Instant::now();
        while matches!(self.shell.try_wait(), Ok(None)) {
            if begun.elapsed() > STOP {
                let group = rustix::process::Pid::from_child(&self.shell);
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                let _ = self.shell.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.logged.recv_timeout(Duration::from_secs(1));
    }
}

/// Reads what rclone logs: sends where it listens, or what it said when it ended before,
/// and passes on what follows.
fn follow(said: impl Read, listens: &SyncSender<Result<String, String>>) {
    let mut said = BufReader::new(said);
    let mut before = String::new();
    loop {
        let mut line = Vec::new();
        if !matches!(said.read_until(b'\n', &mut line), Ok(1..)) {
            let _ = listens.send(Err(last_words(&before)));
            return;
        }
        let line = String::from_utf8_lossy(&line);
        if let Some(at) = line.find("http://127.0.0.1:") {
            let url = line[at..].split_whitespace().next().unwrap_or_default();
            let _ = listens.send(Ok(url.trim_end_matches('/').to_owned()));
            break;
        }
        before.push_str(&line);
    }
    // Written as it comes, to whatever standard error is by then. rclone must never find
    // its log closed, which would end it: when nothing takes the log, it is still read.
    let mut part = [0u8; 8 * 1024];
    loop {
        match said.read(&mut part) {
            Ok(0) => return,
            Ok(n) => drop(std::io::stderr().write_all(&part[..n])),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// The last line of `said` with anything in it: the error, after a usage text or a warning.
fn last_words(said: &str) -> String {
    said.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map_or_else(|| "it ended at once".to_owned(), str::to_owned)
}

/// The first `rclone` in the directories of `path` that can be run.
fn find_in(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).map(|dir| dir.join("rclone")).find(|file| {
        file.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// A password nobody guesses.
fn password() -> std::io::Result<String> {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_first_rclone_that_runs_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = ["none", "directory", "no program", "here", "later"].map(|d| tmp.path().join(d));
        for dir in &dirs {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::create_dir(dirs[1].join("rclone")).unwrap();
        for (dir, mode) in [(&dirs[2], 0o644), (&dirs[3], 0o755), (&dirs[4], 0o755)] {
            let file = dir.join("rclone");
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let path = std::env::join_paths(&dirs).unwrap();
        assert_eq!(find_in(&path), Some(dirs[3].join("rclone")));
        assert_eq!(find_in(std::env::join_paths(&dirs[..3]).unwrap().as_os_str()), None);
    }
}
