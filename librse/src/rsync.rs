//! Copies and moves between the local disk and an sftp server with the system `rsync`: a
//! changed file sends only what changed, and an interrupted one picks up where it stopped.
//!
//! rsync logs in through a master connection the caller keeps to the server
//! ([`RsyncRemote`]), so a transfer is no new login, and is to be used only when the
//! server has an `rsync` of its own, and the local one is rsync 3.1 or newer ([`usable`]):
//! none is shipped or uploaded. [`args`] builds the command line, and [`Running`] runs it
//! and reads its progress. A transfer inside one server is that server's own rsync, run
//! there ([`Running::spawn_on`]).
//!
//! A file rsync is stopped in the middle of is kept in [`PARTIAL_DIR`] beside its target,
//! and the next run sends only what the kept part lacks (`--partial-dir`). Not
//! `--append-verify`, which skips a target as long as the source or longer, even when its
//! content differs.
//!
//! Progress is rsync's whole-job `--info=progress2`. It prints the bytes done and a
//! percentage, no total, so the total is narrowed down from the percentages seen. Files
//! rsync finds up to date count in the total but never as done, so a job that skips files
//! ends short of 100%.

use std::ffi::OsString;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use crate::shell::join;
use crate::{Failure, Names};

/// Where rsync keeps a file it was stopped in the middle of, in the target's directory,
/// unless [`Options::names`] says otherwise.
pub const PARTIAL_DIR: &str = ".rse-partial";

/// Starts rsync's line for each file it updates (`--out-format`), before its size and name.
const FILE_TAG: &str = "rse-file:";
/// The longest output line read; the rest of a longer one is dropped.
const MAX_LINE: usize = 64 * 1024;
/// How much of rsync's error output is kept, from the end.
const MAX_STDERR: usize = 64 * 1024;
/// How long a stopped rsync may take to keep its partial file before it is killed.
const STOP_TIME: Duration = Duration::from_secs(10);
/// How long after rsync exits the last of its output may still come, from the processes
/// it started.
const DRAIN_TIME: Duration = Duration::from_secs(1);

/// How far a transfer is, in the terms of rclone's `core/stats`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    pub bytes: i64,
    /// 0 while the total is not known.
    pub total_bytes: i64,
    /// Bytes per second.
    pub speed: f64,
    /// Seconds left, once it can be told.
    pub eta: Option<f64>,
    /// Files done.
    pub transfers: i64,
    pub errors: i64,
    pub last_error: String,
    /// The file under way.
    pub transferring: Vec<Transferring>,
}

/// A file under way: how much of it is done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transferring {
    pub name: String,
    pub bytes: i64,
    pub size: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Copy,
    Move,
}

/// How rsync reaches an sftp server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsyncRemote {
    /// rsync's remote shell (`--rsh`): ssh through the master connection, without the
    /// destination, which rsync adds.
    pub rsh: String,
    /// The account and server rsync puts before the `:` (`me@box`, `me@[::1]`).
    pub host: String,
    /// The fs root on the server, as rclone's sftp backend reads it: absolute, or relative
    /// to the login directory (empty for that directory itself), where rsync starts too.
    pub root: String,
}

impl RsyncRemote {
    /// For `ssh`, the command that reaches the server with its destination (`me@box`)
    /// last, and the fs root. `None` when rsync would read the destination otherwise than
    /// ssh does: as a local path, or as some other server.
    pub fn new(ssh: &[String], root: &str) -> Option<Self> {
        let (dest, command) = ssh.split_last()?;
        if command.is_empty() {
            return None;
        }
        let rsh: Vec<String> = command.iter().map(|a| rsh_quote(a)).collect();
        Some(Self { rsh: rsh.join(" "), host: host_spec(dest)?, root: root.to_owned() })
    }

    /// The server path of `path` in the fs, joined to the root as rclone joins them.
    pub fn path(&self, path: &str) -> String {
        join(&self.root, path)
    }

    /// `path` in the fs as one side of a transfer.
    pub fn side(&self, path: &str) -> Side {
        Side::Remote(self.clone(), self.path(path))
    }
}

/// One end of a transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// An absolute local path.
    Local(PathBuf),
    /// A path on the server ([`RsyncRemote::path`]).
    Remote(RsyncRemote, String),
}

impl Side {
    fn rsh(&self) -> Option<&str> {
        match self {
            Self::Local(_) => None,
            Self::Remote(remote, _) => Some(&remote.rsh),
        }
    }

    /// The argument naming `name` in this directory, or the directory itself when `name`
    /// is empty: never read as an option, nor a local path as a server's.
    fn arg(&self, name: &str) -> Vec<u8> {
        match self {
            Self::Local(dir) => {
                let dir = dir.as_os_str().as_bytes();
                // A relative path could start with `-`, or hold a `:` before any `/`,
                // which would make rsync read it as a server's.
                let mut arg = if dir.starts_with(b"/") { Vec::new() } else { b"./".to_vec() };
                arg.extend_from_slice(dir);
                if !name.is_empty() {
                    if !arg.ends_with(b"/") {
                        arg.push(b'/');
                    }
                    arg.extend_from_slice(name.as_bytes());
                }
                arg
            }
            Self::Remote(remote, dir) => {
                let path = join(dir, name);
                let path = if path.is_empty() {
                    // The login directory.
                    ".".to_owned()
                } else if path.starts_with(':') {
                    // `box::x` would be an rsync daemon's module.
                    format!("./{path}")
                } else if path.starts_with("//") {
                    // `rsync://` would be a daemon's URL.
                    format!("/{}", path.trim_start_matches('/'))
                } else {
                    path
                };
                format!("{}:{path}", remote.host).into_bytes()
            }
        }
    }
}

/// Whether the local `rsync` takes the options [`args`] passes: rsync 3.1 or newer, the first
/// with `--info=progress2`. Not openrsync, the `rsync` of macOS since 15.4, which has none
/// of `--no-inc-recursive`, `--info` and `--out-format`; nor the rsync 2.6.9 of older
/// macOS. Asked once.
pub fn usable() -> bool {
    static USABLE: OnceLock<bool> = OnceLock::new();
    *USABLE.get_or_init(|| {
        Command::new("rsync")
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success() && supported(&o.stdout))
    })
}

/// Whether the first line `rsync --version` printed, such as `rsync  version v3.2.7
/// protocol version 31` (3.2.3 on put a `v` there), names rsync 3.1 or newer.
pub fn supported(version: &[u8]) -> bool {
    let text = String::from_utf8_lossy(version);
    let mut words = text.lines().next().unwrap_or_default().split_whitespace();
    if words.next() != Some("rsync") || words.next() != Some("version") {
        return false;
    }
    let Some(number) = words.next() else { return false };
    let mut parts = number.trim_start_matches('v').split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (3, 1),
        _ => false,
    }
}

/// How a transfer compares and copies files, beyond what every transfer does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Files are compared by checksum instead of size and time.
    pub checksum: bool,
    /// Permissions are kept (`-p`): otherwise a new file gets the source's less the
    /// receiving side's umask, and a file that is there keeps its own.
    pub perms: bool,
    /// What an unfinished file is kept under.
    pub names: Names,
}

/// rsync's arguments for copying or moving `name`, one path component, from `src_dir` into
/// `dst_dir`, making `dst_dir/name`: a directory with everything in it. At most one side
/// may be remote, as rsync copies between no two servers.
///
/// Times and symbolic links are kept, and permissions as `opts` says; owners and groups
/// are left as the receiving side makes them. Files are compared by size and time, or by
/// checksum. A move removes each source file once it is copied, or found already there,
/// and leaves the source directories, emptied, for the caller to remove
/// ([`crate::transfer`] removes them itself).
pub fn args(op: Op, src_dir: &Side, dst_dir: &Side, name: &str, opts: &Options) -> Vec<OsString> {
    build(op, src_dir, dst_dir, name, opts, true)
}

/// [`args`], with `-s` for a remote shell that is ssh, or without it for [`BRIDGE`].
fn build(
    op: Op,
    src_dir: &Side,
    dst_dir: &Side,
    name: &str,
    opts: &Options,
    secluded: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        if opts.perms { "-rltp" } else { "-rlt" },
        // The whole file list first, so that the percentage is of the whole job.
        "--no-inc-recursive",
        &format!("--partial-dir={}", opts.names.partial()),
        // What rclone keeps of a file it was stopped in the middle of, as rclone skips
        // rsync's: never copied as if it were a file of the user's.
        &format!("--exclude=*{}", opts.names.partial()),
        "--info=progress2,stats1",
        "--no-human-readable",
        &format!("--out-format={FILE_TAG}%l %n"),
    ]
    .iter()
    .map(OsString::from)
    .collect();
    if secluded {
        // Paths reach the server's rsync as they are, not through its shell.
        args.insert(2, "-s".into());
    } else {
        // The remote shell is `cat`, which gives up on a pipe that would have it wait.
        args.insert(2, "--blocking-io".into());
    }
    if opts.checksum {
        args.push("--checksum".into());
    }
    if op == Op::Move {
        args.push("--remove-source-files".into());
    }
    if let Some(rsh) = src_dir.rsh().or_else(|| dst_dir.rsh()) {
        args.push(format!("--rsh={rsh}").into());
    }
    args.push("--".into());
    // No trailing `/`, which would copy what is in the directory rather than it.
    let mut src = src_dir.arg(name);
    while src.len() > 1 && src.ends_with(b"/") {
        src.pop();
    }
    // A trailing `/`: into the directory, even for a single file.
    let mut dst = dst_dir.arg("");
    if !dst.ends_with(b"/") {
        dst.push(b'/');
    }
    args.extend([OsString::from_vec(src), OsString::from_vec(dst)]);
    args
}

/// What stands for the other server in the arguments of an rsync that runs on one server
/// and transfers with another ([`relay_args`]): a name no machine is looked up by.
pub const RELAY_HOST: &str = "rse";

/// The remote shell of an rsync run on one server for a transfer with another: no ssh, but
/// the two ends of the connection its own ssh session has to this machine, which
/// [`crate::command::relay_command`] keeps as descriptors 3 and 4, and which
/// [`Running::spawn_relay`] joins to the rsync of the other server. It ends once that
/// rsync has closed its end, as ssh would.
const BRIDGE: &str =
    r#"/bin/sh -c "exec 5<&0; cat <&5 >&4 & b=$!; cat <&3; kill $b 2>/dev/null; exit 0""#;

/// A remote shell that starts nothing and prints, one a line after [`HANDED_TAG`], the
/// arguments rsync hands it: the command line rsync wants run on the other machine.
const SHOW_HANDED: &str =
    r#"/bin/sh -c 'for a do printf "rse-arg:%s\n" "$a"; done >&2; exit 1' rse"#;
const HANDED_TAG: &str = "rse-arg:";

/// Which of two servers runs rsync, as the one that starts the transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relay {
    /// The source's rsync sends to the target's.
    Push,
    /// The target's rsync fetches from the source's.
    Pull,
}

/// A directory of the other server, as the rsync that starts the transfer names it.
fn relayed(dir: &str) -> Side {
    let remote =
        RsyncRemote { rsh: BRIDGE.to_owned(), host: RELAY_HOST.to_owned(), root: String::new() };
    Side::Remote(remote, dir.to_owned())
}

/// rsync's arguments for copying or moving `name` from `src_dir` on one server into
/// `dst_dir` on another, as [`args`] does between this machine and a server, for the rsync
/// of the server that starts the transfer: the source's for [`Relay::Push`], the target's
/// for [`Relay::Pull`]. Its own directory is a path there, absolute or from the login
/// directory, where it is to be started. Without `-s`: the other server's rsync takes its
/// path from the command line this machine gives it ([`server_args`]), not from what the
/// first rsync sends.
pub fn relay_args(
    op: Op,
    relay: Relay,
    src_dir: &str,
    dst_dir: &str,
    name: &str,
    opts: &Options,
) -> Vec<OsString> {
    let (src, dst) = match relay {
        Relay::Push => (Side::Local(src_dir.into()), relayed(dst_dir)),
        Relay::Pull => (relayed(src_dir), Side::Local(dst_dir.into())),
    };
    build(op, &src, &dst, name, opts, false)
}

/// The arguments that make the rsync of the server starting a transfer say, and do no
/// more, what command line it would have the other server run ([`handed`] reads it): those
/// of [`relay_args`], between places that are never looked at.
pub fn show_handed_args(op: Op, relay: Relay, opts: &Options) -> Vec<OsString> {
    let mut args = relay_args(op, relay, ".", ".", "", opts);
    for arg in &mut args {
        if arg.to_str().is_some_and(|a| a.starts_with("--rsh=")) {
            *arg = format!("--rsh={SHOW_HANDED}").into();
        }
    }
    args
}

/// What rsync handed its remote shell, from the output of an rsync run with
/// [`show_handed_args`]: the server's name, then the command line for it.
pub fn handed(output: &str) -> Vec<String> {
    output.lines().filter_map(|l| l.strip_prefix(HANDED_TAG)).map(str::to_owned).collect()
}

/// The arguments of the rsync the other server runs, for a transfer whose first rsync
/// (`op`, `relay`, `opts`, as given to [`relay_args`]) handed its remote shell
/// `handed`: those options, once each is seen to be one such a transfer asks for, and
/// (but `--info`, which only an rsync of the rsync project knows) and
/// `path`, the entry sent ([`Relay::Pull`]) or the directory received into
/// ([`Relay::Push`]) on that server, absolute or from the login directory. `None` for
/// anything else in `handed`, which comes from a server and is never run as it is: an
/// option that is not expected, such as one that removes the source's files during a
/// copy, leaves the transfer to others.
pub fn server_args(
    handed: &[String],
    op: Op,
    relay: Relay,
    opts: &Options,
    path: &str,
) -> Option<Vec<OsString>> {
    let [host, rsync, server, options @ .., dot, _path] = handed else { return None };
    if host != RELAY_HOST || rsync != "rsync" || server != "--server" || dot != "." {
        return None;
    }
    let mut args: Vec<OsString> = vec!["--server".into()];
    let mut options = options.iter().map(String::as_str).peekable();
    // The sending side says so first.
    if (options.peek() == Some(&"--sender")) != (relay == Relay::Pull) {
        return None;
    }
    if relay == Relay::Pull {
        options.next();
        args.push("--sender".into());
    }
    let mut flags = 0;
    while let Some(option) = options.next() {
        let expected = match option {
            "--log-format=X" | "--no-i-r" | "--no-inc-recursive" => true,
            "--partial-dir" => {
                // Its value is the next argument.
                let dir = options.next()?;
                if dir != opts.names.partial() {
                    return None;
                }
                args.extend([OsString::from(option), dir.into()]);
                continue;
            }
            "--remove-source-files" => op == Op::Move && relay == Relay::Pull,
            // What the other rsync is to print, which nobody reads; an rsync that is not
            // the rsync project's (openrsync, of macOS) refuses the option.
            _ if option.starts_with("--info=") => continue,
            _ => {
                if option.strip_prefix("--partial-dir=").is_some_and(|d| d == opts.names.partial())
                {
                    true
                } else {
                    flags += 1;
                    short_options(option, opts)
                }
            }
        };
        if !expected {
            return None;
        }
        args.push(option.into());
    }
    if flags != 1 {
        return None;
    }
    args.push(".".into());
    // Never read as an option; the login directory is where rsync starts.
    args.push(match path {
        "" => ".".into(),
        _ if path.starts_with('/') => path.into(),
        _ => format!("./{path}").into(),
    });
    Some(args)
}

/// Whether `option` is the short options rsync passes on for [`relay_args`]: of `-rlt`,
/// `-c` with `opts.checksum` and `-p` with `opts.perms`, then `e.` and the letters by
/// which rsync tells the other one what it can do.
fn short_options(option: &str, opts: &Options) -> bool {
    let Some(letters) = option.strip_prefix('-') else { return false };
    let Some((options, can)) = letters.split_once("e.") else { return false };
    let wanted = |c, on| if on { Some(c) } else { None };
    let allowed: String =
        "rlt".chars().chain(wanted('c', opts.checksum)).chain(wanted('p', opts.perms)).collect();
    !options.is_empty()
        && options.chars().all(|c| allowed.contains(c))
        && options.contains('c') == opts.checksum
        && options.contains('p') == opts.perms
        && can.chars().all(|c| c.is_ascii_alphabetic())
}

/// One argument of rsync's remote shell command, which rsync splits at spaces, joining
/// what is in quotes; a quote is doubled to stand for itself.
pub fn rsh_quote(arg: &str) -> String {
    if arg.is_empty() || arg.contains([' ', '\'', '"']) {
        format!("'{}'", arg.replace('\'', "''"))
    } else {
        arg.to_owned()
    }
}

/// `dest`, ssh's destination (`me@box`), as it goes before the `:` of rsync's argument;
/// `None` when rsync would read it otherwise. rsync takes the account to the last `@` and
/// passes it to ssh with `-l`, and the server in brackets when it holds a `:`.
pub fn host_spec(dest: &str) -> Option<String> {
    let (user, host) = match dest.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, dest),
    };
    // A `/` before the `:` makes the argument a local path; a `[` starts a bracketed
    // server only right after the `@`, and anywhere else a local path too. rsync passes
    // the server to ssh after its options, where a leading `-` would be one.
    let bad_user = user.is_some_and(|u| u.is_empty() || u.contains([':', '/', '[']));
    if host.is_empty() || host.starts_with('-') || host.contains(['/', '[', ']']) || bad_user {
        return None;
    }
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
    Some(match user {
        Some(user) => format!("{user}@{host}"),
        None => host,
    })
}

/// rsync's standard output, read as it comes: progress lines end in `\r`, others in `\n`.
#[derive(Debug, Default, Clone)]
pub struct Progress {
    line: Vec<u8>,
    bytes: u64,
    /// Bytes per second.
    speed: f64,
    /// Files done.
    transfers: u64,
    /// The bounds of the job's total that the percentages so far leave.
    low: u64,
    high: Option<u64>,
    /// The file rsync is on: its name, its size, and the job's bytes when it started.
    file: Option<(String, u64, u64)>,
    /// Bytes sent and received over the connection, from rsync's closing summary.
    wire: Option<(u64, u64)>,
}

/// One `--info=progress2` line.
#[derive(Debug, PartialEq)]
struct Line {
    bytes: u64,
    percent: u64,
    speed: f64,
    /// Files done, on the line printed as one ends.
    done: Option<u64>,
}

impl Progress {
    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            if b == b'\r' || b == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.read(&line);
            } else if self.line.len() < MAX_LINE {
                self.line.push(b);
            }
        }
    }

    fn read(&mut self, line: &[u8]) {
        if let Some(rest) = line.strip_prefix(FILE_TAG.as_bytes()) {
            let Some(space) = rest.iter().position(|&b| b == b' ') else { return };
            let Some(size) = number(&String::from_utf8_lossy(&rest[..space])) else { return };
            let name = unescape(&rest[space + 1..]);
            // A directory is no file to show.
            self.file = (!name.ends_with('/')).then_some((name, size, self.bytes));
            return;
        }
        let Ok(text) = std::str::from_utf8(line) else { return };
        if let Some(line) = progress_line(text) {
            self.progressed(&line);
        } else if let Some(wire) = summary_line(text) {
            self.wire = Some(wire);
        }
    }

    fn progressed(&mut self, line: &Line) {
        self.bytes = line.bytes;
        self.speed = line.speed;
        // A line no total fits, such as 1 byte at 60%, says nothing of it.
        if let Some((low, high)) = total_bounds(line.bytes, line.percent) {
            let (both_low, both_high) = (self.low.max(low), min_some(self.high, high));
            if both_high.is_some_and(|h| both_low > h) {
                // Not one total after all: the latest line is the one to go by.
                (self.low, self.high) = (low, high);
            } else {
                (self.low, self.high) = (both_low, both_high);
            }
        }
        if let Some(done) = line.done {
            if done > self.transfers {
                self.file = None;
            }
            self.transfers = done;
        }
    }

    /// As far as rsync has said: it starts each progress line with `\r` and ends it only
    /// with the next one, so the line it is on is read as far as it goes.
    fn now(&self) -> Self {
        let mut now = Self { line: Vec::new(), file: self.file.clone(), ..*self };
        if let Some(line) = std::str::from_utf8(&self.line).ok().and_then(progress_line) {
            now.progressed(&line);
        }
        now
    }

    /// The job's total as narrowed down so far: at least `.0`, at most `.1` if known.
    #[cfg(any(test, fuzzing))]
    pub fn total_bounds(&self) -> (u64, Option<u64>) {
        let now = self.now();
        (now.low, now.high)
    }

    /// Bytes sent and received over the connection, once rsync has said.
    pub fn wire(&self) -> Option<(u64, u64)> {
        self.wire
    }

    pub fn stats(&self) -> Stats {
        let now = self.now();
        now.read_stats()
    }

    fn read_stats(&self) -> Stats {
        // Unknown until a percentage above 0 bounds it from above.
        let total = self.high.map_or(0, |high| self.low.midpoint(high).max(self.bytes));
        #[allow(clippy::cast_precision_loss)]
        let eta = (self.speed > 0.0 && total > 0)
            .then(|| total.saturating_sub(self.bytes) as f64 / self.speed);
        let transferring = self.file.iter().map(|(name, size, start)| Transferring {
            name: name.clone(),
            bytes: signed(self.bytes.saturating_sub(*start).min(*size)),
            size: signed(*size),
        });
        Stats {
            bytes: signed(self.bytes),
            total_bytes: signed(total),
            speed: self.speed,
            eta,
            transfers: signed(self.transfers),
            transferring: transferring.collect(),
            ..Stats::default()
        }
    }
}

fn signed(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn min_some(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => a.or(b),
    }
}

/// The bounds of a total of which `bytes` is `percent`, `None` when there is none: rsync
/// truncates the percentage, and prints 100 only for all of it.
fn total_bounds(bytes: u64, percent: u64) -> Option<(u64, Option<u64>)> {
    if percent >= 100 {
        return Some((bytes, Some(bytes)));
    }
    let hundred = u128::from(bytes) * 100;
    let low = hundred / u128::from(percent + 1) + 1;
    let high = (percent > 0).then(|| hundred / u128::from(percent));
    let clamp = |n: u128| u64::try_from(n).unwrap_or(u64::MAX);
    let low = clamp(low).max(bytes.saturating_add(1));
    let high = high.map(clamp);
    high.is_none_or(|h| low <= h).then_some((low, high))
}

/// `      1234567  45%    1.23MB/s    0:00:12 (xfr#3, to-chk=10/20)`, the part in
/// brackets only on the line printed as a file ends. rsync 3.5 writes the bytes and the
/// rate with a unit, as bytes: `  1234567B  45%  1289748B/s    0:00:12`.
fn progress_line(text: &str) -> Option<Line> {
    let mut words = text.split_whitespace();
    let bytes = words.next()?;
    let bytes = number(bytes.strip_suffix('B').unwrap_or(bytes))?;
    let percent = words.next()?.strip_suffix('%')?;
    let percent: u64 = percent
        .parse()
        .ok()
        .filter(|p| *p <= 100 && percent.bytes().all(|b| b.is_ascii_digit()))?;
    let speed = rate(words.next()?)?;
    let time = words.next()?;
    // `h:mm:ss`, or `??:??:??`: never a part of one, while rsync is still writing it.
    let clock: Vec<&str> = time.split(':').collect();
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit() || b == b'?');
    if !matches!(clock[..], [h, m, s] if !h.is_empty() && m.len() == 2 && s.len() == 2)
        || !clock.iter().all(|t| digits(t))
    {
        return None;
    }
    let done = match words.next() {
        None => None,
        Some(word) => {
            let done = word.strip_prefix("(xfr#")?.strip_suffix(',')?;
            let check = words.next()?.strip_suffix(')')?;
            let (_, counts) = check.split_once("-chk=")?;
            let (left, all) = counts.split_once('/')?;
            number(left)?;
            number(all)?;
            Some(number(done)?)
        }
    };
    words.next().is_none().then_some(Line { bytes, percent, speed, done })
}

/// `sent 1000506 bytes  received 57 bytes  2001126.00 bytes/sec`.
fn summary_line(text: &str) -> Option<(u64, u64)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    match words[..] {
        ["sent", sent, "bytes", "received", received, "bytes", ..] => {
            Some((number(sent)?, number(received)?))
        }
        _ => None,
    }
}

/// A count as rsync prints it, maybe with digit separators.
fn number(word: &str) -> Option<u64> {
    let mut digits = word.bytes().filter(u8::is_ascii_digit).peekable();
    digits.peek()?;
    let separators = word.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'.');
    if !separators || !word.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    digits.try_fold(0u64, |n, d| n.checked_mul(10)?.checked_add(u64::from(d - b'0')))
}

/// `1.23MB/s` in bytes per second; rsync's units are of 1024. rsync 3.5 writes a whole
/// number of bytes, `1289748B/s`.
fn rate(word: &str) -> Option<f64> {
    let value = word.strip_suffix("B/s")?;
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return value.parse::<f64>().ok().filter(|v| v.is_finite());
    }
    let (value, power) = match value.as_bytes().last()? {
        b'k' => (&value[..value.len() - 1], 1),
        b'M' => (&value[..value.len() - 1], 2),
        b'G' => (&value[..value.len() - 1], 3),
        b'T' => (&value[..value.len() - 1], 4),
        _ => return None,
    };
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let value: f64 = value.parse().ok()?;
    Some(value * 1024f64.powi(power)).filter(|v| v.is_finite())
}

/// A name as rsync prints it, with `\#ooo` for each byte it would not print as it is.
fn unescape(name: &[u8]) -> String {
    let mut out = Vec::with_capacity(name.len());
    let mut i = 0;
    while i < name.len() {
        let octal = name.get(i..i + 5).filter(|e| {
            e.starts_with(b"\\#")
                && e[2..].iter().all(|d| (b'0'..=b'7').contains(d))
                && e[2] <= b'3'
        });
        if let Some(e) = octal {
            out.push((e[2] - b'0') * 64 + (e[3] - b'0') * 8 + (e[4] - b'0'));
            i += 5;
        } else {
            out.push(name[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// rsync at work, its output read on threads of their own. Dropping it stops rsync.
pub struct Running {
    child: Child,
    /// Of an rsync that runs on a server ([`Self::spawn_on`]), held open while it runs:
    /// closing it is what stops rsync there.
    stdin: Option<ChildStdin>,
    output: Arc<Mutex<Output>>,
    /// How rsync ended, and when that was seen.
    exit: Option<(ExitStatus, Instant)>,
    stopped: bool,
    /// When a rsync asked to stop and still running is killed.
    kill_at: Option<Instant>,
    /// Of a transfer between two servers ([`Self::spawn_relay`]): the ssh that carries
    /// the other server's rsync, which leads the process group of both.
    peer: Option<Child>,
}

#[derive(Default)]
struct Output {
    progress: Progress,
    /// The end of rsync's error output.
    stderr: Vec<u8>,
    /// Standard output and error read to their end, and the other server's error output
    /// in a transfer between two.
    closed: [bool; 3],
    /// The line under way of an output that carries progress and messages together.
    mixed: Vec<u8>,
}

impl Output {
    /// Takes `data` of an output that carries what rsync prints and what it complains of
    /// together: all of it is read as progress, and the lines that are none are kept as
    /// messages.
    fn feed_mixed(&mut self, data: &[u8]) {
        self.progress.feed(data);
        for &b in data {
            if b != b'\r' && b != b'\n' {
                if self.mixed.len() < MAX_LINE {
                    self.mixed.push(b);
                }
                continue;
            }
            let line = std::mem::take(&mut self.mixed);
            // A complaint may follow a progress line, which ends in no line break.
            let said = (0..line.len())
                .filter(|&at| line[at..].starts_with(b"rsync"))
                .find(|&at| at > 0 && printed(&line[..at]))
                .map_or(&line[..], |at| &line[at..]);
            if !printed(said) {
                self.say(said);
                self.say(b"\n");
            }
        }
    }

    /// Keeps `data` of the error output, dropping the oldest beyond `MAX_STDERR`.
    fn say(&mut self, data: &[u8]) {
        self.stderr.extend_from_slice(data);
        let over = self.stderr.len().saturating_sub(MAX_STDERR);
        self.stderr.drain(..over);
    }
}

/// Whether `line` is one rsync prints as it works, not a complaint: empty, a file's, a
/// progress line or part of the closing summary.
fn printed(line: &[u8]) -> bool {
    let text = String::from_utf8_lossy(line);
    let text = text.trim();
    text.is_empty()
        || text.starts_with(FILE_TAG)
        || text.starts_with("total size is ")
        || progress_line(text).is_some()
        || summary_line(text).is_some()
}

impl Running {
    /// Starts `rsync` with `args` (from [`args`], maybe with more options before the `--`).
    pub fn spawn(args: Vec<OsString>) -> io::Result<Self> {
        let mut rsync = Command::new("rsync");
        // Numbers and messages as they are read here.
        rsync.args(args).env("LC_ALL", "C").stdin(Stdio::null());
        Self::start(rsync)
    }

    /// Starts a server's own rsync, for a transfer inside that server: `command`
    /// ([`crate::command::rsync_command`]) with `run`, the command that runs a command
    /// line on the server. Its output is read as that of an rsync here.
    ///
    /// # Errors
    /// Fails when the program of `run` cannot be started.
    pub fn spawn_on(run: &[String], command: &str) -> io::Result<Self> {
        let (program, args) = run.split_first().ok_or(io::ErrorKind::InvalidInput)?;
        let mut ssh = Command::new(program);
        ssh.args(args).arg(command).stdin(Stdio::piped());
        Self::start(ssh)
    }

    /// Starts a transfer between two servers: `first`, the rsync of the server that starts
    /// it ([`crate::command::relay_command`], with [`relay_args`]), and `other`,
    /// the rsync it talks to on the other server
    /// ([`crate::command::relayed_command`], with [`server_args`]), each with the
    /// command that runs a command line on its server. What one writes the other reads,
    /// through this machine, and the first one's progress comes with its messages.
    ///
    /// # Errors
    /// Fails when the program of either command cannot be started.
    pub fn spawn_relay(first: (&[String], &str), other: (&[String], &str)) -> io::Result<Self> {
        let ssh = |(run, command): (&[String], &str)| {
            let (program, args) = run.split_first().ok_or(io::ErrorKind::InvalidInput)?;
            let mut ssh = Command::new(program);
            ssh.args(args).arg(command).stderr(Stdio::piped());
            Ok::<_, io::Error>(ssh)
        };
        let mut peer = ssh(other)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // A process group for both, as in `start`.
            .process_group(0)
            .spawn()?;
        let (Some(to_peer), Some(from_peer)) = (peer.stdin.take(), peer.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let group = i32::try_from(peer.id()).unwrap_or_default();
        let started = ssh(first).and_then(|mut ssh| {
            ssh.stdin(Stdio::from(from_peer))
                .stdout(Stdio::from(to_peer))
                .process_group(group)
                .spawn()
        });
        let mut child = match started {
            Ok(child) => child,
            Err(e) => {
                let _ = peer.kill();
                let _ = peer.wait();
                return Err(e);
            }
        };
        let output = Arc::new(Mutex::new(Output::default()));
        let (said, peer_said) = (child.stderr.take(), peer.stderr.take());
        let running = Self {
            child,
            stdin: None,
            output,
            exit: None,
            stopped: false,
            kill_at: None,
            peer: Some(peer),
        };
        if let Ok(mut o) = running.output.lock() {
            // No standard output of its own to read.
            o.closed[0] = true;
        }
        if let Some(pipe) = said {
            read_into(pipe, &running.output, 1, Output::feed_mixed)?;
        }
        if let Some(pipe) = peer_said {
            read_into(pipe, &running.output, 2, Output::say)?;
        }
        Ok(running)
    }

    fn start(mut command: Command) -> io::Result<Self> {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A process group of its own, with the processes it starts (ssh and its own):
            // the terminal's signals stay away from them, and stopping reaches them all.
            .process_group(0)
            .spawn()?;
        let output = Arc::new(Mutex::new(Output::default()));
        let stdin = child.stdin.take();
        let mut running =
            Self { child, stdin, output, exit: None, stopped: false, kill_at: None, peer: None };
        if let Ok(mut o) = running.output.lock() {
            // No other server whose messages are read.
            o.closed[2] = true;
        }
        let (stdout, stderr) = (running.child.stdout.take(), running.child.stderr.take());
        if let Some(pipe) = stdout {
            read_into(pipe, &running.output, 0, |o, data| o.progress.feed(data))?;
        }
        if let Some(pipe) = stderr {
            read_into(pipe, &running.output, 1, Output::say)?;
        }
        Ok(running)
    }

    /// The progress so far, and how rsync ended once it has: `Err` with what it said, or
    /// that it was stopped.
    pub fn poll(&mut self) -> (Stats, Option<Result<(), Failure>>) {
        if self.exit.is_none() {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exit = Some((status, Instant::now()));
                    // What watches it on the server ends too.
                    self.stdin = None;
                }
                _ if self.kill_at.is_some_and(|at| Instant::now() >= at) => {
                    self.signal(rustix::process::Signal::KILL);
                    self.kill_at = None;
                }
                _ => {}
            }
        }
        if let Some((_, seen)) = self.exit {
            self.reap_peer(seen.elapsed() > DRAIN_TIME);
        }
        let Ok(output) = self.output.lock() else {
            return (Stats::default(), Some(Err(Failure::Internal)));
        };
        let mut stats = output.progress.stats();
        let said = messages(&output.stderr);
        let errors: Vec<&String> = said.iter().filter(|l| l.starts_with("rsync: ")).collect();
        stats.errors = i64::try_from(errors.len()).unwrap_or(i64::MAX);
        stats.last_error = errors.last().map(|e| (*e).clone()).unwrap_or_default();
        let result = self.exit.and_then(|(status, seen)| {
            // Also for a stopped rsync, whose own words are not needed: the processes it
            // started end after it, and the one that receives is still keeping the partial
            // file then.
            let read = output.closed.iter().all(|c| *c) || seen.elapsed() > DRAIN_TIME;
            read.then(|| self.result(status, &said))
        });
        (stats, result)
    }

    fn result(&self, status: ExitStatus, said: &[String]) -> Result<(), Failure> {
        // Finished before the stop reached it: done all the same.
        if status.success() {
            Ok(())
        } else if self.stopped {
            Err(Failure::Stopped)
        } else if !said.is_empty() {
            Err(Failure::Said(said.join("\n")))
        } else if let Some(code) = status.code() {
            Err(Failure::Exit(code))
        } else {
            Err(Failure::Signal(status.signal().unwrap_or_default()))
        }
    }

    /// Bytes sent and received over the connection, once rsync has finished and said.
    pub fn wire(&self) -> Option<(u64, u64)> {
        self.output.lock().ok()?.progress.wire()
    }

    /// Asks rsync to stop with SIGTERM, without waiting: [`poll`] kills it if it is still
    /// running `STOP_TIME` later, and reports the end as for [`stop`].
    ///
    /// [`poll`]: Self::poll
    /// [`stop`]: Self::stop
    pub fn terminate(&mut self) {
        if self.exit.is_some() || self.stopped {
            return;
        }
        self.stopped = true;
        self.ask_to_stop();
        self.kill_at = Some(Instant::now() + STOP_TIME);
    }

    /// SIGTERM for an rsync here. One on a server is stopped there, by closing its input:
    /// ending the ssh that carries it would leave it no time to keep its partial file,
    /// and ssh ends by itself once rsync has.
    fn ask_to_stop(&mut self) {
        if self.stdin.take().is_none() {
            self.signal(rustix::process::Signal::TERM);
        }
    }

    /// Stops rsync with SIGTERM, on which it keeps the file it is in the middle of in
    /// [`PARTIAL_DIR`], and waits for it to end, killing it after `STOP_TIME`, and then up
    /// to `DRAIN_TIME` for the processes it started. [`poll`] then reports `Err`, unless
    /// rsync had finished already.
    ///
    /// [`poll`]: Self::poll
    pub fn stop(&mut self) {
        if self.exit.is_some() {
            self.reap_peer(true);
            return;
        }
        if let Ok(Some(status)) = self.child.try_wait() {
            self.exit = Some((status, Instant::now()));
        } else {
            if !self.stopped {
                self.stopped = true;
                self.ask_to_stop();
            }
            let deadline = self.kill_at.unwrap_or_else(|| Instant::now() + STOP_TIME);
            let status = loop {
                match self.child.try_wait() {
                    Ok(Some(status)) => break Some(status),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    _ => {
                        self.signal(rustix::process::Signal::KILL);
                        break self.child.wait().ok();
                    }
                }
            };
            self.exit = status.map(|s| (s, Instant::now()));
        }
        self.stdin = None;
        // The processes rsync started end after it, and the one that receives is still
        // keeping the partial file: they are gone when the output they share has ended.
        let drained = Instant::now() + DRAIN_TIME;
        while !self.output_ended() && Instant::now() < drained {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.reap_peer(true);
    }

    /// Waits for the ssh of the other server once it has ended, or ends it with `kill`:
    /// only after rsync's own ssh was waited for, since signals go to the group it leads.
    fn reap_peer(&mut self, kill: bool) {
        let Some(peer) = &mut self.peer else { return };
        if !matches!(peer.try_wait(), Ok(Some(_))) {
            if !kill {
                return;
            }
            let _ = peer.kill();
            let _ = peer.wait();
        }
        self.peer = None;
    }

    /// Whether standard output and error were read to their end: no process holds them.
    fn output_ended(&self) -> bool {
        self.output.lock().map_or(true, |o| o.closed.iter().all(|c| *c))
    }

    /// Sends `signal` to rsync's process group; only while rsync is not yet waited for,
    /// when the group's number cannot be another's.
    fn signal(&self, signal: rustix::process::Signal) {
        use rustix::process::{Pid, kill_process_group};
        let leader = self.peer.as_ref().unwrap_or(&self.child);
        let _ = kill_process_group(Pid::from_child(leader), signal);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Reads `pipe` on a thread of its own into `output` with `take`, marking stream `which`
/// closed at its end.
fn read_into(
    mut pipe: impl Read + Send + 'static,
    output: &Arc<Mutex<Output>>,
    which: usize,
    take: fn(&mut Output, &[u8]),
) -> io::Result<()> {
    let output = output.clone();
    std::thread::Builder::new().name("rsync output".to_owned()).spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            let n = match pipe.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(n) => n,
                Err(_) => 0,
            };
            let Ok(mut output) = output.lock() else { return };
            if n == 0 {
                output.closed[which] = true;
                return;
            }
            take(&mut output, &buf[..n]);
        }
    })?;
    Ok(())
}

/// rsync's error output, one message a line, without ssh's notes about new host keys.
fn messages(stderr: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added"))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    /// rsync 3.2.7 copying a directory, at 2 MB/s, with the options [`args`] gives: a
    /// directory, a file, a symbolic link, a name with a line break and an `é`.
    const FIRST: &str = "rse-file:12 d/\nrse-file:3000000 d/big\n\r          32768   1%    \
        0.00kB/s    0:00:00  \r        2097152  69%    1.96MB/s    0:00:00  \r        \
        3000000  99%    2.11MB/s    0:00:01 (xfr#1, to-chk=4/6)\nrse-file:34 d/sub/\n\
        rse-file:5 d/sub/link\nrse-file:1 d/sub/na me\\#012\\#303\\#251\n\r        3000001  \
        99%    2.11MB/s    0:00:01 (xfr#2, to-chk=1/6)\nrse-file:3 d/sub/small\n\r        \
        3000004  99%    2.11MB/s    0:00:01 (xfr#3, to-chk=0/6)\r        3000004  99%    \
        2.11MB/s    0:00:01 (xfr#3, to-chk=0/6)\r        3000004  99%    1.93MB/s    \
        0:00:01 (xfr#3, to-chk=0/6)\r        3000004  99%    1.93MB/s    0:00:01 (xfr#3, \
        to-chk=0/6)\n\nsent 3001003 bytes  received 82 bytes  2000723.33 bytes/sec\n\
        total size is 3000009  speedup is 1.00\n";

    /// The same again after adding a file and changing one: the others are up to date.
    const SECOND: &str = "rse-file:18 d/\nrse-file:1000000 d/mid\n\r          32768   0%    \
        0.00kB/s    0:00:00  \r        1000000  24%  307.47MB/s    0:00:00 (xfr#1, \
        to-chk=4/7)\nrse-file:8 d/sub/small\n\r        1000008  25%  230.61MB/s    0:00:00 \
        (xfr#2, to-chk=0/7)\r        1000008  25%  230.61MB/s    0:00:00 (xfr#2, to-chk=0/7)\n\
        \nsent 1000499 bytes  received 57 bytes  2001112.00 bytes/sec\n\
        total size is 4000014  speedup is 4.00\n";

    fn remote(root: &str) -> RsyncRemote {
        let ssh: Vec<String> =
            ["ssh", "-o", "ControlPath=/run/rse/%C-1a2b", "-p", "2222", "me@box"]
                .map(Into::into)
                .into();
        RsyncRemote::new(&ssh, root).unwrap()
    }

    fn strings(args: &[OsString]) -> Vec<&str> {
        args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    /// What rsync 3.2.8 hands its remote shell for [`relay_args`], sending and fetching.
    fn handed_by(relay: Relay, moving: bool) -> Vec<String> {
        let words: &[&str] = match (relay, moving) {
            (Relay::Push, _) => &[
                "rse",
                "rsync",
                "--server",
                "-ltre.LsfxCIvu",
                "--log-format=X",
                "--partial-dir",
                ".rse-partial",
                "--info=STATS",
                ".",
                "./",
            ],
            (Relay::Pull, false) => &[
                "rse",
                "rsync",
                "--server",
                "--sender",
                "-ltre.LsfxCIvu",
                "--info=STATS",
                ".",
                ".",
            ],
            (Relay::Pull, true) => &[
                "rse",
                "rsync",
                "--server",
                "--sender",
                "-ltre.LsfxCIvu",
                "--info=STATS",
                "--remove-source-files",
                ".",
                ".",
            ],
        };
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    /// The other server's rsync gets the options the first one asks for, without `--info`,
    /// and a path of rse's own that is never an option.
    #[test]
    fn the_other_servers_rsync_runs_what_the_transfer_asks_for() {
        let push = server_args(
            &handed_by(Relay::Push, false),
            Op::Copy,
            Relay::Push,
            &Options::default(),
            "up/",
        );
        assert_eq!(
            strings(&push.unwrap()),
            [
                "--server",
                "-ltre.LsfxCIvu",
                "--log-format=X",
                "--partial-dir",
                ".rse-partial",
                ".",
                "./up/"
            ]
        );
        let pull = server_args(
            &handed_by(Relay::Pull, false),
            Op::Copy,
            Relay::Pull,
            &Options::default(),
            "/srv/-x",
        );
        assert_eq!(
            strings(&pull.unwrap()),
            ["--server", "--sender", "-ltre.LsfxCIvu", ".", "/srv/-x"]
        );
        let moved = server_args(
            &handed_by(Relay::Pull, true),
            Op::Move,
            Relay::Pull,
            &Options::default(),
            "",
        );
        assert_eq!(
            strings(&moved.unwrap()),
            ["--server", "--sender", "-ltre.LsfxCIvu", "--remove-source-files", ".", "."]
        );
        let dashed = server_args(
            &handed_by(Relay::Push, false),
            Op::Copy,
            Relay::Push,
            &Options::default(),
            "-rf",
        );
        assert_eq!(strings(&dashed.unwrap()).last(), Some(&"./-rf"));
    }

    /// Anything a transfer does not ask for leaves it to others: the source's files are
    /// not removed by a copy, no other program is run, no option is added.
    #[test]
    fn what_a_server_adds_to_the_command_line_is_refused() {
        let ok = handed_by(Relay::Pull, false);
        let with = |at: usize, word: &str| {
            let mut handed = ok.clone();
            handed.insert(at, word.to_owned());
            handed
        };
        let swapped = |at: usize, word: &str| {
            let mut handed = ok.clone();
            handed[at] = word.to_owned();
            handed
        };
        for handed in [
            with(5, "--remove-source-files"),
            with(5, "--files-from=/etc/passwd"),
            with(5, "--rsync-path=sh"),
            with(5, "-ltre.LsfxCIvu"),
            with(5, "-K"),
            swapped(1, "sh"),
            swapped(0, "box"),
            swapped(2, "--daemon"),
            swapped(3, "-ltre.LsfxCIvu"),
            swapped(4, "-ltrKe.LsfxCIvu"),
            swapped(4, "-ltrce.LsfxCIvu"),
            swapped(4, "-ltre.Ls;id"),
            swapped(6, ".."),
            ok[..6].to_vec(),
            Vec::new(),
        ] {
            assert_eq!(
                server_args(&handed, Op::Copy, Relay::Pull, &Options::default(), "x"),
                None,
                "{handed:?}"
            );
        }
        // A move may remove what it sent, when the server that has it is the one asked;
        // the checksum option comes only with the setting.
        assert_eq!(
            server_args(
                &handed_by(Relay::Pull, true),
                Op::Copy,
                Relay::Pull,
                &Options::default(),
                "x"
            ),
            None
        );
        assert!(
            server_args(
                &swapped(4, "-ltrce.LsfxCIvu"),
                Op::Copy,
                Relay::Pull,
                &Options { checksum: true, ..Options::default() },
                "x"
            )
            .is_some()
        );
        assert_eq!(
            server_args(
                &ok,
                Op::Copy,
                Relay::Pull,
                &Options { checksum: true, ..Options::default() },
                "x"
            ),
            None
        );
        assert_eq!(server_args(&ok, Op::Copy, Relay::Push, &Options::default(), "x"), None);
    }

    /// Between two servers the first rsync names its own directory as a path and the
    /// other's after [`RELAY_HOST`], with the bridge as its remote shell and no `-s`.
    #[test]
    fn args_between_two_servers() {
        let push =
            relay_args(Op::Copy, Relay::Push, "src dir", "/srv/up", "a b", &Options::default());
        let push = strings(&push);
        assert!(push.contains(&"--blocking-io") && !push.contains(&"-s"), "{push:?}");
        assert!(push.contains(&format!("--rsh={BRIDGE}").as_str()), "{push:?}");
        assert_eq!(push[push.len() - 3..], ["--", "./src dir/a b", "rse:/srv/up/"]);
        let pull = relay_args(
            Op::Move,
            Relay::Pull,
            "",
            "-x",
            "a",
            &Options { checksum: true, ..Options::default() },
        );
        let pull = strings(&pull);
        assert!(pull.contains(&"--remove-source-files") && pull.contains(&"--checksum"));
        assert_eq!(pull[pull.len() - 3..], ["--", "rse:a", "./-x/"]);
        let show = show_handed_args(Op::Copy, Relay::Pull, &Options::default());
        assert!(strings(&show).contains(&format!("--rsh={SHOW_HANDED}").as_str()));
        assert_eq!(
            handed("rse-arg:rse\nrsync: connection unexpectedly closed\nrse-arg:rsync\n"),
            ["rse", "rsync"]
        );
    }

    /// An output that carries progress and complaints together gives both: the progress
    /// as from an output of its own, and only the complaints as what rsync said.
    #[test]
    fn progress_and_complaints_from_one_output() {
        let mut output = Output::default();
        let complaint =
            "rsync: connection unexpectedly closed (117 bytes received so far) [receiver]";
        let data = format!(
            "{FIRST}\r        3000004  99%    1.93MB/s    0:00:01  {complaint}\nsh: 1: rsync: not found\n"
        );
        for piece in data.as_bytes().chunks(7) {
            output.feed_mixed(piece);
        }
        let mut alone = Progress::default();
        alone.feed(FIRST.as_bytes());
        assert_eq!(output.progress.stats().bytes, alone.stats().bytes);
        assert_eq!(output.progress.wire(), Some((3_001_003, 82)));
        assert_eq!(messages(&output.stderr), [complaint, "sh: 1: rsync: not found"]);
    }

    const OPTIONS: [&str; 8] = [
        "-rlt",
        "--no-inc-recursive",
        "-s",
        "--partial-dir=.rse-partial",
        "--exclude=*.rse-partial",
        "--info=progress2,stats1",
        "--no-human-readable",
        "--out-format=rse-file:%l %n",
    ];

    #[test]
    fn arguments_for_each_way() {
        let box_ = remote("");
        let rsh = "--rsh=ssh -o ControlPath=/run/rse/%C-1a2b -p 2222";
        let home = Side::Local("/home/me".into());
        let up = args(Op::Copy, &home, &box_.side("/srv/in"), "photos", &Options::default());
        let mut want = OPTIONS.to_vec();
        want.extend([rsh, "--", "/home/me/photos", "me@box:/srv/in/"]);
        assert_eq!(strings(&up), want);

        let down = args(
            Op::Move,
            &box_.side("notes"),
            &home,
            "a b.md",
            &Options { checksum: true, ..Options::default() },
        );
        let mut want = OPTIONS.to_vec();
        want.extend(["--checksum", "--remove-source-files", rsh, "--", "me@box:notes/a b.md"]);
        want.push("/home/me/");
        assert_eq!(strings(&down), want);

        // The root of the local disk, and the login directory.
        let root = Side::Local("/".into());
        let last = |a: Vec<OsString>| a[a.len() - 2..].to_vec();
        assert_eq!(
            strings(&last(args(Op::Copy, &root, &box_.side(""), "etc", &Options::default()))),
            ["/etc", "me@box:./"]
        );
        assert_eq!(
            strings(&last(args(Op::Copy, &box_.side(""), &root, "x", &Options::default()))),
            ["me@box:x", "/"]
        );
        // Local to local needs no remote shell.
        let local = args(Op::Copy, &root, &home, "etc", &Options::default());
        assert!(!strings(&local).iter().any(|a| a.starts_with("--rsh")));
    }

    #[test]
    fn paths_are_never_read_as_something_else() {
        let box_ = remote("");
        let arg = |path: &str| String::from_utf8(box_.side(path).arg("")).unwrap();
        assert_eq!(arg(""), "me@box:.");
        // A daemon's module, or its URL.
        assert_eq!(arg(":mod"), "me@box:./:mod");
        assert_eq!(arg("//srv"), "me@box:/srv");
        assert_eq!(arg("-rf"), "me@box:-rf");
        let local = |path: &str| String::from_utf8(Side::Local(path.into()).arg("x")).unwrap();
        assert_eq!(local("/a:b"), "/a:b/x");
        assert_eq!(local("box:dir"), "./box:dir/x");
        assert_eq!(local("-rf"), "./-rf/x");
        // A directory's trailing `/` would copy what is in it.
        let up =
            args(Op::Copy, &Side::Local("/a/".into()), &box_.side("b/"), "", &Options::default());
        assert_eq!(strings(&up[up.len() - 2..]), ["/a", "me@box:b/"]);
    }

    #[test]
    fn the_fs_root_is_joined_as_rclone_joins_it() {
        assert_eq!(remote("").path("docs"), "docs");
        assert_eq!(remote("").path("/srv"), "/srv");
        assert_eq!(remote("/srv").path("docs"), "/srv/docs");
        assert_eq!(remote("/srv/").path("docs"), "/srv/docs");
        assert_eq!(remote("data").path(""), "data");
    }

    #[test]
    fn hosts_as_rsync_reads_them() {
        assert_eq!(host_spec("me@box").as_deref(), Some("me@box"));
        assert_eq!(host_spec("box").as_deref(), Some("box"));
        assert_eq!(host_spec("me@::1").as_deref(), Some("me@[::1]"));
        assert_eq!(host_spec("fe80::1%eth0").as_deref(), Some("[fe80::1%eth0]"));
        assert_eq!(host_spec("a@b@box").as_deref(), Some("a@b@box"));
        for bad in ["me@a/b", "us:er@box", "u/s@box", "[::1]", "me@", "@box", "x[y@box", "me@-oX"] {
            assert_eq!(host_spec(bad), None, "{bad}");
        }
        let ssh: Vec<String> = vec!["me@box".into()];
        assert_eq!(RsyncRemote::new(&ssh, ""), None, "no command");
    }

    #[test]
    fn remote_shell_quoting() {
        assert_eq!(rsh_quote("-p"), "-p");
        assert_eq!(rsh_quote(""), "''");
        assert_eq!(rsh_quote("/a b/key"), "'/a b/key'");
        assert_eq!(rsh_quote("it's"), "'it''s'");
        assert_eq!(rsh_quote("say \"hi\""), "'say \"hi\"'");
    }

    #[test]
    fn progress_of_a_whole_job() {
        let mut p = Progress::default();
        let cut = FIRST.find("\r        3000000").unwrap();
        p.feed(&FIRST.as_bytes()[..cut]);
        let s = p.stats();
        assert_eq!(s.bytes, 2_097_152);
        assert_eq!(p.total_bounds(), (2_995_932, Some(3_039_350)));
        assert_eq!(s.total_bytes, 3_017_641);
        assert!((s.speed - 1.96 * 1024.0 * 1024.0).abs() < 1.0, "{}", s.speed);
        let eta = s.eta.unwrap();
        assert!((eta - (3_017_641.0 - 2_097_152.0) / s.speed).abs() < 1e-9, "{eta}");
        assert_eq!(
            s.transferring,
            [Transferring { name: "d/big".into(), bytes: 2_097_152, size: 3_000_000 }]
        );
        assert_eq!(p.wire(), None);

        // On to the name with a line break and an `é`.
        let cut = FIRST.find("\n\r        3000001").unwrap();
        p.feed(&FIRST.as_bytes()[FIRST.find("\r        3000000").unwrap()..=cut]);
        let s = p.stats();
        assert_eq!(s.transfers, 1);
        assert_eq!(
            s.transferring,
            [Transferring { name: "d/sub/na me\né".into(), bytes: 0, size: 1 }]
        );

        p.feed(&FIRST.as_bytes()[cut + 1..]);
        let s = p.stats();
        assert_eq!((s.bytes, s.transfers), (3_000_004, 3));
        // The true total is 3000009.
        let (low, high) = p.total_bounds();
        assert!(low <= 3_000_009 && high.unwrap() >= 3_000_009, "{low} {high:?}");
        assert!((s.total_bytes - 3_000_009).abs() < 3_000_009 / 100, "{}", s.total_bytes);
        assert!(s.transferring.is_empty(), "every file done");
        assert_eq!(p.wire(), Some((3_001_003, 82)));
    }

    #[test]
    fn files_up_to_date_count_in_the_total_only() {
        let mut p = Progress::default();
        p.feed(SECOND.as_bytes());
        let s = p.stats();
        assert_eq!((s.bytes, s.transfers), (1_000_008, 2));
        let (low, high) = p.total_bounds();
        assert!(low <= 4_000_014 && high.unwrap() >= 4_000_014, "{low} {high:?}");
        assert_eq!(p.wire(), Some((1_000_499, 57)));
    }

    #[test]
    fn output_is_read_the_same_however_it_comes() {
        let mut whole = Progress::default();
        whole.feed(FIRST.as_bytes());
        for size in [1, 2, 7, 64] {
            let mut p = Progress::default();
            for chunk in FIRST.as_bytes().chunks(size) {
                p.feed(chunk);
            }
            assert_eq!(p.stats(), whole.stats(), "{size}");
        }
    }

    #[test]
    fn progress_lines() {
        let line = |t: &str| progress_line(t);
        assert_eq!(
            line("  1,234,567  45%  1.50kB/s    0:00:12 (xfr#3, ir-chk=10/20)"),
            Some(Line { bytes: 1_234_567, percent: 45, speed: 1536.0, done: Some(3) })
        );
        assert_eq!(
            line("0 0% 0.00kB/s ??:??:??"),
            Some(Line { bytes: 0, percent: 0, speed: 0.0, done: None })
        );
        assert_eq!(line("1 100% 2.00GB/s 1:02:03").map(|l| l.speed), Some(2.0 * 1024f64.powi(3)));
        // As rsync 3.5.2 writes them.
        assert_eq!(
            line("         100000B  99% 67232000B/s    0:00:00 (xfr#1, to-chk=2/4)"),
            Some(Line { bytes: 100_000, percent: 99, speed: 67_232_000.0, done: Some(1) })
        );
        assert_eq!(
            line("          32768B  32%       0B/s    0:00:00  "),
            Some(Line { bytes: 32_768, percent: 32, speed: 0.0, done: None })
        );
        for bad in [
            "",
            "1 101% 1.00kB/s 0:00:00",
            "1 +1% 1.00kB/s 0:00:00",
            "1 1% 1.00B/s 0:00:00",
            "B 1% 0B/s 0:00:00",
            "1BB 1% 0B/s 0:00:00",
            "1 1% B/s 0:00:00",
            "1 1% -1B/s 0:00:00",
            "1 1% infkB/s 0:00:00",
            "1 1% 1e3kB/s 0:00:00",
            "1 1% 1.00kB/s 0:00",
            "1 1% 1.00kB/s 0:00:0",
            "1 1% 1.00kB/s 0:0:00",
            "1 1% 1.00kB/s 0:00:00 (xfr#1, to-chk=1/2) more",
            "-1 1% 1.00kB/s 0:00:00",
            "99999999999999999999 1% 1.00kB/s 0:00:00",
            "total size is 3000009  speedup is 1.00",
        ] {
            assert_eq!(line(bad), None, "{bad}");
        }
        assert_eq!(total_bounds(0, 0), Some((1, None)));
        assert_eq!(total_bounds(u64::MAX, 1), Some((u64::MAX, Some(u64::MAX))));
        assert_eq!(total_bounds(7, 100), Some((7, Some(7))));
        assert_eq!(total_bounds(1, 50), Some((2, Some(2))));
        assert_eq!(total_bounds(1, 60), None, "no total has 1 byte as 60%");
        assert_eq!(total_bounds(0, 5), None);
    }

    #[test]
    fn escaped_names() {
        assert_eq!(unescape(b"a\\#012b"), "a\nb");
        assert_eq!(unescape(b"\\#303\\#251"), "é");
        // Not an escape: kept as it is.
        assert_eq!(unescape(b"\\#400 \\#01 \\#9"), "\\#400 \\#01 \\#9");
        assert_eq!(unescape(b"\\#134#"), "\\#");
    }

    // Running rsync itself, between two local directories.

    fn have_rsync() -> bool {
        usable()
    }

    #[test]
    fn only_rsync_3_1_on_is_used() {
        for (line, ok) in [
            ("rsync  version v3.2.7  protocol version 31", true),
            ("rsync  version 3.1.0  protocol version 31", true),
            ("rsync  version 4.0.0  protocol version 32", true),
            ("rsync  version 3.0.9  protocol version 30", false),
            ("rsync  version 2.6.9  protocol version 29", false),
            ("openrsync: protocol version 29", false),
            ("rsync version 2.6.9 compatible", false),
            ("rsync  version", false),
            ("", false),
        ] {
            assert_eq!(supported(format!("{line}\nCopyright\n").as_bytes()), ok, "{line}");
        }
    }

    fn finish(run: &mut Running) -> (Stats, Result<(), Failure>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let (stats, Some(result)) = run.poll() {
                return (stats, result);
            }
            assert!(Instant::now() < deadline, "rsync did not finish");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether process `pid` is gone, not even a zombie.
    fn gone(pid: u32) -> bool {
        !Path::new(&format!("/proc/{pid}")).exists()
    }

    /// With permissions kept, rsync is given `-p`, and the other server's rsync of a
    /// transfer between two may be asked for it; without, neither. A copy kept so has the
    /// source's permissions; one that is not, the source's less the umask, as `cp` gives.
    #[test]
    fn permissions_are_kept_only_when_asked() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let perms = &Options { perms: true, ..Options::default() };
        let (a, b) = (Side::Local("/a".into()), Side::Local("/b".into()));
        assert_eq!(strings(&args(Op::Copy, &a, &b, "x", perms))[0], "-rltp");
        assert_eq!(strings(&args(Op::Copy, &a, &b, "x", &Options::default()))[0], "-rlt");
        let mut with_p = handed_by(Relay::Pull, false);
        // As rsync 3.2.8 hands it.
        with_p[4] = "-ltpre.LsfxCIvu".to_owned();
        assert!(server_args(&with_p, Op::Copy, Relay::Pull, perms, "x").is_some());
        assert_eq!(server_args(&with_p, Op::Copy, Relay::Pull, &Options::default(), "x"), None);
        let without = handed_by(Relay::Pull, false);
        assert_eq!(server_args(&without, Op::Copy, Relay::Pull, perms, "x"), None);
        assert!(relay_args(Op::Copy, Relay::Push, "a", "b", "x", perms).contains(&"-rltp".into()));

        if !have_rsync() {
            eprintln!("skipped: no rsync");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join("probe");
        fs::OpenOptions::new().write(true).create_new(true).mode(0o666).open(&probe).unwrap();
        let umask = 0o666 & !fs::metadata(&probe).unwrap().permissions().mode() & 0o777;
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("f"), "x").unwrap();
        fs::set_permissions(src.join("f"), fs::Permissions::from_mode(0o666)).unwrap();
        for (opts, want) in [(&Options::default(), 0o666 & !umask), (perms, 0o666)] {
            let dst = dir.path().join(format!("dst-{}", opts.perms));
            fs::create_dir(&dst).unwrap();
            let from = Side::Local(src.clone());
            let mut run =
                Running::spawn(args(Op::Copy, &from, &Side::Local(dst.clone()), "f", opts));
            assert_eq!(finish(run.as_mut().unwrap()).1, Ok(()));
            let mode = fs::metadata(dst.join("f")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, want, "{opts:?}");
        }
    }

    #[test]
    fn runs_rsync_to_its_end() {
        if !have_rsync() {
            eprintln!("skipped: no rsync");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir_all(src.join("d/sub")).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("d/a"), vec![7u8; 100_000]).unwrap();
        fs::write(src.join("d/sub/b"), "b").unwrap();
        let (from, to) = (Side::Local(src.clone()), Side::Local(dst.clone()));
        let mut run = Running::spawn(args(Op::Move, &from, &to, "d", &Options::default())).unwrap();
        let pid = run.child.id();
        let (stats, result) = finish(&mut run);
        assert_eq!(result, Ok(()));
        assert_eq!(stats.bytes, 100_001);
        assert_eq!(stats.transfers, 2);
        assert_eq!(fs::read(dst.join("d/a")).unwrap(), vec![7u8; 100_000]);
        assert_eq!(fs::read_to_string(dst.join("d/sub/b")).unwrap(), "b");
        assert!(!src.join("d/a").exists() && src.join("d/sub").is_dir(), "files moved, dirs left");
        assert!(run.wire().is_some());
        drop(run);
        assert!(gone(pid));

        // What rsync says when it fails.
        let mut run =
            Running::spawn(args(Op::Copy, &from, &to, "none", &Options::default())).unwrap();
        let (_, result) = finish(&mut run);
        let err = result.unwrap_err().to_string();
        assert!(err.contains("No such file or directory"), "{err}");
        let (stats, _) = run.poll();
        assert_eq!(stats.errors, 1, "{stats:?}");
    }

    #[test]
    fn a_stopped_run_keeps_its_partial_file() {
        if !have_rsync() {
            eprintln!("skipped: no rsync");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let data: Vec<u8> = (0..4_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        fs::write(src.join("big"), &data).unwrap();
        let (from, to) = (Side::Local(src.clone()), Side::Local(dst.clone()));
        let mut slow = args(Op::Copy, &from, &to, "big", &Options::default());
        let at = slow.iter().position(|a| a == "--").unwrap();
        slow.insert(at, "--bwlimit=1000".into());
        let mut run = Running::spawn(slow).unwrap();
        let pid = run.child.id();
        let deadline = Instant::now() + Duration::from_secs(20);
        while run.poll().0.bytes < 1_000_000 {
            assert!(Instant::now() < deadline, "no progress");
            std::thread::sleep(Duration::from_millis(20));
        }
        run.stop();
        assert!(gone(pid), "waited for");
        let (stats, result) = run.poll();
        assert_eq!(result, Some(Err(Failure::Stopped)));
        assert!(stats.bytes >= 1_000_000);
        let partial = fs::metadata(dst.join(PARTIAL_DIR).join("big")).unwrap().len();
        assert!(partial >= 1_000_000, "{partial}");
        assert!(!dst.join("big").exists());

        let mut run =
            Running::spawn(args(Op::Copy, &from, &to, "big", &Options::default())).unwrap();
        assert_eq!(finish(&mut run).1, Ok(()));
        assert_eq!(fs::read(dst.join("big")).unwrap(), data);
        assert!(!dst.join(PARTIAL_DIR).exists(), "the partial directory is gone once used");
    }

    /// An rsync that a machine runs for itself, as a server does for a transfer inside
    /// it: its progress is read, and closing its input stops it with the partial file kept.
    #[test]
    fn an_rsync_on_its_machine_is_read_and_stopped_the_same() {
        if !have_rsync() {
            eprintln!("skipped: no rsync");
            return;
        }
        let sh = ["/bin/sh".to_owned(), "-c".to_owned()];
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let data: Vec<u8> = (0..4_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        fs::write(src.join("big"), &data).unwrap();
        let (from, to) = (Side::Local(src.clone()), Side::Local(dst.clone()));
        let mut slow = args(Op::Copy, &from, &to, "big", &Options::default());
        let at = slow.iter().position(|a| a == "--").unwrap();
        slow.insert(at, "--bwlimit=1000".into());
        let mut run = Running::spawn_on(&sh, &crate::command::rsync_command(&slow)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while run.poll().0.bytes < 1_000_000 {
            assert!(Instant::now() < deadline, "no progress");
            std::thread::sleep(Duration::from_millis(20));
        }
        let begun = Instant::now();
        run.stop();
        assert!(begun.elapsed() < STOP_TIME, "killed, not stopped");
        assert_eq!(run.poll().1, Some(Err(Failure::Stopped)));
        let partial = fs::metadata(dst.join(PARTIAL_DIR).join("big")).unwrap().len();
        assert!(partial >= 1_000_000, "{partial}");
        assert!(!dst.join("big").exists());

        let command =
            crate::command::rsync_command(&args(Op::Copy, &from, &to, "big", &Options::default()));
        let mut run = Running::spawn_on(&sh, &command).unwrap();
        let (stats, result) = finish(&mut run);
        assert_eq!(result, Ok(()));
        assert_eq!(stats.bytes, 4_000_000, "{stats:?}");
        assert_eq!(fs::read(dst.join("big")).unwrap(), data);
    }

    #[test]
    fn dropping_a_run_stops_it() {
        if !have_rsync() {
            eprintln!("skipped: no rsync");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("big"), vec![0u8; 2_000_000]).unwrap();
        fs::create_dir(dir.path().join("dst")).unwrap();
        let from = Side::Local(dir.path().to_owned());
        let mut slow =
            args(Op::Copy, &from, &Side::Local(dir.path().join("dst")), "big", &Options::default());
        slow.insert(0, "--bwlimit=100".into());
        let run = Running::spawn(slow).unwrap();
        let pid = run.child.id();
        std::thread::sleep(Duration::from_millis(300));
        drop(run);
        assert!(gone(pid));
    }
}
