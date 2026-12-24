//! One copy, move or delete, carried out by whichever of librse's ways fits where it
//! happens: rsync between this machine and a server that has an `rsync` of its own, when
//! the local one is rsync 3.1 or newer ([`rsync::usable`]), with ssh as its remote shell
//! when the server's is 3.1 or newer too, and joined to the server's as between two
//! servers otherwise; the machine's own `rm` and `mv` for a delete or a move inside this
//! machine or one server ([`command`]); for a copy inside a server, and a move there onto
//! what may be replaced, the server's own rsync, 3.1 or newer too, or its `cp` for a copy
//! to a name not taken when it has none; between two servers, the rsync of one, 3.1 or
//! newer, talking to the rsync of the other through this machine ([`Engines::relay`]);
//! sftp for a delete on a server that runs no command ([`sftp`]); and rclone for
//! everything else, when it is built in ([`Engines::start_with`]), or else the caller
//! ([`Engines::start`] says so).
//!
//! Which servers there are, and how each is reached, the caller tells through [`Reach`].

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use crate::command::{self, Hosts, Op as HostOp};
use crate::rsync::{self, Op, Relay, RsyncRemote, Side};
use crate::shell::{ShellDir, ShellTarget};
use crate::{Failure, Names, sftp};

/// A directory or an entry: `fs` says which machine or remote it is on, `path` where.
///
/// `fs` is `/` for this machine, whose paths are kept relative to it (`home/sky`).
/// Anything else is a name the caller chooses and [`Reach`] is asked about; with rclone
/// it is an rclone fs (`nas:`, `box:/srv`), and `path` is relative to it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    pub fs: String,
    pub path: String,
}

impl Place {
    pub fn new(fs: impl Into<String>, path: impl Into<String>) -> Self {
        Self { fs: fs.into(), path: path.into() }
    }

    pub fn is_local(&self) -> bool {
        self.fs == "/"
    }

    /// The entry `name` in this directory.
    #[must_use]
    pub fn join(&self, name: &str) -> Self {
        let path = if self.path.is_empty() {
            name.to_owned()
        } else if self.path.ends_with('/') {
            format!("{}{name}", self.path)
        } else {
            format!("{}/{name}", self.path)
        };
        Self { fs: self.fs.clone(), path }
    }

    /// `fs` and `path` as one string: `/home/sky`, `nas:backup/2026`.
    pub fn fs_string(&self) -> String {
        if self.fs.ends_with(':') || self.fs.ends_with('/') {
            format!("{}{}", self.fs, self.path)
        } else {
            format!("{}/{}", self.fs, self.path)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
    Delete,
}

/// What to do with one entry of a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub kind: Kind,
    pub src_dir: Place,
    pub name: String,
    pub is_dir: bool,
    /// The directory the entry goes into; `None` for a delete.
    pub dst_dir: Option<Place>,
    /// What the target has of this name may be replaced: a directory is merged into.
    pub overwrite: bool,
    /// A copy or move gives what it writes the permissions of its source, as `cp -p`
    /// does; otherwise the source's less the target's umask, as `cp` does.
    pub keep_permissions: bool,
}

/// How the servers are reached. librse logs in nowhere: both answers are commands that
/// reach a server without asking anything, such as ssh through a master connection.
pub trait Reach: Send + Sync {
    /// How a command line is run on the server of `fs`, and the fs root there. `None`
    /// when no shell reaches it.
    fn shell(&self, fs: &str) -> Option<ShellTarget>;

    /// How rsync reaches the server of `fs`. `None` when rsync is not to be used there.
    fn rsync_remote(&self, fs: &str) -> Option<RsyncRemote>;
}

/// The program that carries out a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Rclone,
    Rsync,
    /// The machine's own `rm`, `mv` and `cp` ([`command`]).
    Host,
    /// sftp spoken by librse, many requests at once ([`sftp`]).
    Sftp,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rclone => "rclone",
            Self::Rsync => "rsync",
            Self::Host => "sh",
            Self::Sftp => "sftp",
        }
    }
}

/// What the choice of engine depends on.
pub struct Engines {
    /// Who knows the servers; `None` leaves this machine alone.
    reach: Option<Arc<dyn Reach>>,
    /// Off, every transfer is left to rclone or the caller.
    own: bool,
    /// Tell files apart by checksum, with every engine.
    pub checksum: bool,
    /// The names left beside a target while a transfer is under way.
    pub names: Names,
    /// The machines known to have sh, for [`Self::host_command`].
    hosts: Hosts,
}

impl Default for Engines {
    /// Every transfer left to rclone or the caller.
    fn default() -> Self {
        Self { own: false, ..Self::new(None) }
    }
}

impl Engines {
    /// Transfers on this machine and, with `reach`, to, from and on its servers.
    pub fn new(reach: Option<Arc<dyn Reach>>) -> Self {
        Self { reach, own: true, checksum: false, names: Names::default(), hosts: Hosts::default() }
    }

    /// Has what the servers have (sh, rsync) asked anew at its next use.
    pub fn forget(&self) {
        self.hosts.forget();
    }

    fn shell(&self, fs: &str) -> Option<ShellTarget> {
        self.reach.as_ref()?.shell(fs)
    }

    /// The command that carries `t` out on the machine it happens on, and the command that
    /// runs it there: a delete, or a move to a name not taken, on this machine or on a
    /// server that has sh, and on such a server a copy to a name not taken too, for one
    /// without an rsync to do it ([`Self::server_rsync`], asked first). `None` leaves `t`
    /// to the other engines: between two machines, for a copy inside this machine, or for
    /// a move or copy onto what may be there ([`Transfer::overwrite`]), which is merged.
    pub fn host_command(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        if !self.own || t.name.is_empty() {
            return None;
        }
        let target = if t.src_dir.is_local() {
            ShellTarget::local(&t.src_dir.fs)
        } else {
            self.shell(&t.src_dir.fs)?
        };
        let entry = |dir: &Place| target.dir(&dir.join(&t.name).path);
        let op = match (t.kind, &t.dst_dir) {
            (Kind::Delete, _) => HostOp::Delete(entry(&t.src_dir)),
            (Kind::Move, Some(dst)) if dst.fs == t.src_dir.fs && !t.overwrite => {
                HostOp::Move { from: entry(&t.src_dir), to: entry(dst) }
            }
            // Not on this machine, where rclone copies without a detour, shows how far
            // it is, and clones the file where the disk can.
            (Kind::Copy, Some(dst))
                if dst.fs == t.src_dir.fs && !t.overwrite && !t.src_dir.is_local() =>
            {
                let keep_permissions = t.keep_permissions;
                HostOp::Copy { from: entry(&t.src_dir), to: entry(dst), keep_permissions }
            }
            _ => return None,
        };
        let command = command::command(&op, &self.names)?;
        self.hosts.has_sh(&target.run).then_some((target.run, command))
    }

    /// How to remove what `t` deletes over sftp, many requests under way at once: the
    /// command that starts the sftp subsystem on the server, and the entry. For a delete
    /// on a server that has no sh, so no `rm` to ask for ([`Self::host_command`]).
    pub fn sftp_removal(&self, t: &Transfer) -> Option<(Vec<String>, ShellDir)> {
        if !self.own || t.kind != Kind::Delete || t.name.is_empty() || t.src_dir.is_local() {
            return None;
        }
        let target = self.shell(&t.src_dir.fs)?;
        if self.hosts.has_sh(&target.run) {
            return None;
        }
        let entry = target.dir(&t.src_dir.join(&t.name).path);
        Some((sftp::subsystem(&target.run), entry))
    }

    /// The server's own rsync for `t`, a transfer inside one server: its command line,
    /// and the command that runs it there. It carries out a copy, and a move onto what
    /// may be there ([`Transfer::overwrite`]), merging into what the target has, without
    /// the files leaving the server. `None` for a move to a name not taken, which is
    /// `mv`'s ([`Self::host_command`]), and when the server has no sh or no rsync that
    /// takes librse's options.
    pub fn server_rsync(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        let op = match t.kind {
            Kind::Copy => Op::Copy,
            Kind::Move if t.overwrite => Op::Move,
            Kind::Move | Kind::Delete => return None,
        };
        let dst = t.dst_dir.as_ref()?;
        if t.name.is_empty() {
            return None;
        }
        let target = self.server_with_rsync(&t.src_dir, dst)?;
        let side = |dir: &Place| {
            Side::Local(match target.dir(&dir.path) {
                // One in the login directory as it is: rsync starts there, as every
                // command does.
                ShellDir::Absolute(path) | ShellDir::Home(path) => path.into(),
            })
        };
        let args = rsync::args(op, &side(&t.src_dir), &side(dst), &t.name, &self.options(t));
        Some((target.run, command::rsync_command(&args)))
    }

    /// The server both `a` and `b` are on, when it has an rsync of its own that takes
    /// librse's options.
    fn server_with_rsync(&self, a: &Place, b: &Place) -> Option<ShellTarget> {
        if !self.own || a.is_local() || a.fs != b.fs {
            return None;
        }
        let target = self.shell(&a.fs)?;
        self.hosts.has_rsync(&target.run).then_some(target)
    }

    /// rsync for `t`, a copy or move between two servers, or between this machine and a
    /// server whose rsync does not take librse's options: the rsync of one, 3.1 or newer,
    /// which starts the transfer, and the rsync of the other, each as its command line
    /// and the command that runs it there. The target's fetches where it can, the
    /// source's sends otherwise; what one writes the other reads, through this machine
    /// ([`rsync::Running::spawn_relay`]), so neither server logs in to the other. `None`
    /// when a server has no sh or no rsync, neither has one that takes librse's options,
    /// or the first would have the other run what such a transfer does not ask for
    /// ([`rsync::server_args`]).
    pub fn relay(&self, t: &Transfer) -> Option<[(Vec<String>, String); 2]> {
        let op = match t.kind {
            Kind::Copy => Op::Copy,
            Kind::Move => Op::Move,
            Kind::Delete => return None,
        };
        let dst = t.dst_dir.as_ref()?;
        if t.name.is_empty() {
            return None;
        }
        let (relay, src_run, dst_run) = self.relay_between(&t.src_dir, dst)?;
        let dir = |run: &ShellTarget, dir: &Place| match run.dir(&dir.path) {
            ShellDir::Absolute(path) | ShellDir::Home(path) => path,
        };
        let (src_dir, dst_dir) = (dir(&src_run, &t.src_dir), dir(&dst_run, dst));
        let (first, other, path) = match relay {
            // Into the directory, even for a single file; the login directory has no name.
            Relay::Push if dst_dir.is_empty() || dst_dir.ends_with('/') => {
                (src_run.run, dst_run.run, dst_dir.clone())
            }
            Relay::Push => (src_run.run, dst_run.run, format!("{dst_dir}/")),
            Relay::Pull => (dst_run.run, src_run.run, rsync::join(&src_dir, &t.name)),
        };
        let opts = self.options(t);
        let handed = self.hosts.handed(&first, &rsync::show_handed_args(op, relay, &opts));
        let server = rsync::server_args(&handed, op, relay, &opts, &path)?;
        let args = rsync::relay_args(op, relay, &src_dir, &dst_dir, &t.name, &opts);
        Some([(first, command::relay_command(&args)), (other, command::relayed_command(&server))])
    }

    /// Which rsync starts a transfer from `src` to `dst`, and how each side is reached: two
    /// servers that both have sh and rsync, or this machine and a server whose rsync does
    /// not take librse's options (openrsync, an rsync older than 3.1), which the local
    /// rsync then starts. `None` also when that rsync would have the other run what no
    /// copy asks for.
    fn relay_between(&self, src: &Place, dst: &Place) -> Option<(Relay, ShellTarget, ShellTarget)> {
        if !self.own || src.fs == dst.fs {
            return None;
        }
        let servers = self.reach.as_ref()?;
        // This machine with a server whose rsync takes librse's options is rsync's own
        // to carry, with ssh as its remote shell ([`Self::rsync_sides`]).
        if (src.is_local() || dst.is_local()) && self.rsync_sides(src, dst).is_some() {
            return None;
        }
        let reach = |place: &Place| {
            if place.is_local() {
                return Some(ShellTarget::local(&place.fs));
            }
            // Any rsync will do as the other end.
            servers.rsync_remote(&place.fs)?;
            let target = servers.shell(&place.fs)?;
            self.hosts.has_sh(&target.run).then_some(target)
        };
        // Whether the rsync there can start the transfer.
        let starts = |place: &Place, target: &ShellTarget| {
            if place.is_local() { rsync::usable() } else { self.hosts.has_rsync(&target.run) }
        };
        let (from, to) = (reach(src)?, reach(dst)?);
        let relay = if starts(dst, &to) {
            Relay::Pull
        } else if starts(src, &from) {
            Relay::Push
        } else {
            return None;
        };
        let (src, dst) = (from, to);
        // What the first rsync would have the other run must be what a copy asks for.
        let first = if relay == Relay::Pull { &dst.run } else { &src.run };
        let opts = self.plain_options();
        let handed = self.hosts.handed(first, &rsync::show_handed_args(Op::Copy, relay, &opts));
        rsync::server_args(&handed, Op::Copy, relay, &opts, "")?;
        Some((relay, src, dst))
    }

    /// The engine of copies and moves between `a` and `b`, either way. Asks the servers
    /// what they have.
    pub fn between(&self, a: &Place, b: &Place) -> Engine {
        if self.rsync_sides(a, b).is_some()
            || self.server_with_rsync(a, b).is_some()
            || self.relay_between(a, b).is_some()
        {
            Engine::Rsync
        } else {
            Engine::Rclone
        }
    }

    /// rsync's command line for `t`, when the local rsync carries it out with ssh as its
    /// remote shell.
    pub fn rsync_args(&self, t: &Transfer) -> Option<Vec<OsString>> {
        let op = match t.kind {
            Kind::Copy => Op::Copy,
            Kind::Move => Op::Move,
            Kind::Delete => return None,
        };
        let (src, dst) = self.rsync_sides(&t.src_dir, t.dst_dir.as_ref()?)?;
        Some(rsync::args(op, &src, &dst, &t.name, &self.options(t)))
    }

    fn plain_options(&self) -> rsync::Options {
        rsync::Options {
            checksum: self.checksum,
            names: self.names.clone(),
            ..rsync::Options::default()
        }
    }

    /// How rsync compares and copies the files of `t`.
    fn options(&self, t: &Transfer) -> rsync::Options {
        rsync::Options { perms: t.keep_permissions, ..self.plain_options() }
    }

    /// The sides rsync sees for a transfer from `src` to `dst`: one this machine, the
    /// other a server that has rsync 3.1 or newer.
    fn rsync_sides(&self, src: &Place, dst: &Place) -> Option<(Side, Side)> {
        if !self.own {
            return None;
        }
        let servers = self.reach.as_ref()?;
        // Before the server is asked: without a local rsync that takes librse's options,
        // whatever the server has is of no use.
        if src.is_local() == dst.is_local() || !rsync::usable() {
            return None;
        }
        // The server's rsync is given the options as the local one passes them on, which
        // only an rsync that knows them takes.
        let remote = |place: &Place| {
            let remote = servers.rsync_remote(&place.fs)?;
            let target = servers.shell(&place.fs)?;
            self.hosts.has_rsync(&target.run).then_some(remote)
        };
        let local = |place: &Place| Side::Local(PathBuf::from(place.fs_string()));
        match (src.is_local(), dst.is_local()) {
            (true, false) => Some((local(src), remote(dst)?.side(&dst.path))),
            (false, true) => Some((remote(src)?.side(&src.path), local(dst))),
            _ => None,
        }
    }

    /// How to remove the directories rsync leaves of the directory `t` moves: rsync moves
    /// the files alone.
    fn emptied(&self, t: &Transfer) -> Option<Emptied> {
        if t.kind != Kind::Move || !t.is_dir || t.name.is_empty() {
            return None;
        }
        let dir = t.src_dir.join(&t.name);
        if dir.is_local() {
            return Some(Emptied::Here(PathBuf::from(dir.fs_string())));
        }
        let target = self.shell(&dir.fs)?;
        let command =
            command::command(&HostOp::RemoveEmptyDirs(target.dir(&dir.path)), &self.names)?;
        Some(Emptied::There { run: target.run, command })
    }

    /// Starts `t` with the first of librse's own ways that fits it. `None` when none
    /// does: the transfer is rclone's ([`Self::start_with`]) or the caller's.
    pub fn start(&self, t: &Transfer) -> Option<Result<Started, NotStarted>> {
        let started = |run: io::Result<Active>, engine, resumable| {
            Some(match run {
                Ok(active) => Ok(Started { active, engine, resumable }),
                Err(e) if engine == Engine::Rsync => Err(NotStarted::Rsync(e)),
                Err(e) => Err(NotStarted::Command(e)),
            })
        };
        let rsync = |run: io::Result<rsync::Running>| {
            run.map(|run| Active::Rsync { run: Box::new(run), emptied: self.emptied(t) })
        };
        if let Some((run, command)) = self.server_rsync(t) {
            return started(rsync(rsync::Running::spawn_on(&run, &command)), Engine::Rsync, true);
        }
        if let Some((command, entry)) = self.sftp_removal(t) {
            return match sftp::Removal::spawn(command, &entry) {
                Some(run) => {
                    started(run.map(|run| Active::Sftp(Box::new(run))), Engine::Sftp, true)
                }
                // A path that names nothing.
                None => Some(Err(NotStarted::NoEntry(entry.shown()))),
            };
        }
        if let Some((run, command)) = self.host_command(t) {
            let run =
                command::Running::spawn(&run, &command).map(|run| Active::Host(Box::new(run)));
            // A stopped copy is removed; a delete or a move keeps what it did.
            return started(run, Engine::Host, t.kind != Kind::Copy);
        }
        if let Some([first, other]) = self.relay(t) {
            let run = rsync::Running::spawn_relay((&first.0, &first.1), (&other.0, &other.1));
            return started(rsync(run), Engine::Rsync, true);
        }
        let args = self.rsync_args(t)?;
        started(rsync(rsync::Running::spawn(args)), Engine::Rsync, true)
    }
}

/// A transfer that was started.
pub struct Started {
    pub active: Active,
    pub engine: Engine,
    /// Whether a stop keeps the file under way: rsync's partial files always do, a delete
    /// or a move loses nothing, and the machine's own copy starts over.
    pub resumable: bool,
}

/// Why a transfer did not start.
#[derive(Debug)]
pub enum NotStarted {
    /// rsync could not be run.
    Rsync(io::Error),
    /// The command, or the command that reaches the server, could not be run.
    Command(io::Error),
    /// The path names nothing that can be removed.
    NoEntry(String),
    /// A copy or move without a target.
    NoTarget,
    /// rclone refused the call.
    #[cfg(feature = "rclone-api")]
    Rclone(crate::rclone::RpcError),
}

impl fmt::Display for NotStarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rsync(e) => write!(f, "rsync could not be started: {e}"),
            Self::Command(e) => write!(f, "the command could not be started: {e}"),
            Self::NoEntry(entry) => write!(f, "the command could not be started: {entry}"),
            Self::NoTarget => f.write_str("a copy or move without a target"),
            #[cfg(feature = "rclone-api")]
            Self::Rclone(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NotStarted {}

/// How far a transfer is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    pub bytes: i64,
    /// 0 while the total is not known.
    pub total_bytes: i64,
    /// Bytes per second.
    pub speed: f64,
    /// Seconds left, once it can be told.
    pub eta: Option<f64>,
    /// Files done; entries removed, for a delete over sftp.
    pub transfers: i64,
    /// Files to do, where the engine tells (rclone).
    pub total_transfers: i64,
    pub errors: i64,
    pub last_error: String,
    /// The files under way.
    pub transferring: Vec<rsync::Transferring>,
    /// Entries listed so far, where the engine tells (rclone).
    pub listed: i64,
}

impl From<rsync::Stats> for Stats {
    fn from(s: rsync::Stats) -> Self {
        Self {
            bytes: s.bytes,
            total_bytes: s.total_bytes,
            speed: s.speed,
            eta: s.eta,
            transfers: s.transfers,
            errors: s.errors,
            last_error: s.last_error,
            transferring: s.transferring,
            ..Self::default()
        }
    }
}

/// Why a transfer that started did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    Rsync(Failure),
    /// A command of the machine's own, or the sftp removal.
    Command(Failure),
    /// What rclone said of its job; empty when it said nothing.
    #[cfg(feature = "rclone-api")]
    Rclone(String),
    /// rclone no longer knows the job.
    #[cfg(feature = "rclone-api")]
    Lost {
        id: i64,
        error: String,
    },
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rsync(failure) => write!(f, "rsync: {failure}"),
            Self::Command(failure) => write!(f, "{failure}"),
            #[cfg(feature = "rclone-api")]
            Self::Rclone(said) if said.is_empty() => f.write_str("job failed"),
            #[cfg(feature = "rclone-api")]
            Self::Rclone(said) => f.write_str(said),
            #[cfg(feature = "rclone-api")]
            Self::Lost { id, error } => write!(f, "lost track of rclone job {id}: {error}"),
        }
    }
}

impl std::error::Error for Failed {}

/// The directories a move by rsync leaves behind, and how they are removed.
pub enum Emptied {
    /// On this machine.
    Here(PathBuf),
    /// On a server: the command that reaches it, and the command line that removes them.
    There { run: Vec<String>, command: String },
}

/// Removes `dir` and the directories in it, each only when it is empty.
fn remove_empty_dirs(dir: &std::path::Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            // Not through a link: `file_type` is the entry's own.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                remove_empty_dirs(&entry.path());
            }
        }
    }
    // Refused for a directory that holds something, which is no failure here.
    let _ = std::fs::remove_dir(dir);
}

/// A transfer under way by one of librse's own ways.
pub enum Active {
    Host(Box<command::Running>),
    Sftp(Box<sftp::Removal>),
    Rsync {
        run: Box<rsync::Running>,
        /// What is left to remove once a directory has been moved.
        emptied: Option<Emptied>,
    },
    /// rsync has moved a directory's files; the server removes the directories it left.
    Tidying(Box<command::Running>, Stats),
    /// librse's own copy, read through rclone.
    #[cfg(feature = "rclone-api")]
    Copy(Box<crate::resume::copy::Running>),
}

impl Active {
    /// How far it is, and how it ended once it has. Call it until it has ended.
    pub fn poll(&mut self) -> (Stats, Option<Result<(), Failed>>) {
        match self {
            Self::Host(run) => {
                (Stats::default(), run.poll().map(|end| end.map_err(Failed::Command)))
            }
            Self::Sftp(run) => {
                let transfers = i64::try_from(run.removed()).unwrap_or(i64::MAX);
                let stats = Stats { transfers, ..Stats::default() };
                (stats, run.poll().map(|end| end.map_err(Failed::Command)))
            }
            Self::Rsync { run, emptied } => {
                let (stats, finished) = run.poll();
                let stats = Stats::from(stats);
                match (finished, emptied.take()) {
                    (Some(Ok(())), Some(Emptied::Here(dir))) => {
                        remove_empty_dirs(&dir);
                        (stats, Some(Ok(())))
                    }
                    (Some(Ok(())), Some(Emptied::There { run, command })) => {
                        match command::Running::spawn(&run, &command) {
                            Ok(tidy) => {
                                *self = Self::Tidying(Box::new(tidy), stats.clone());
                                (stats, None)
                            }
                            Err(e) => {
                                (stats, Some(Err(Failed::Command(Failure::Said(e.to_string())))))
                            }
                        }
                    }
                    (finished, left) => {
                        *emptied = left;
                        (stats, finished.map(|end| end.map_err(Failed::Rsync)))
                    }
                }
            }
            Self::Tidying(run, stats) => {
                (stats.clone(), run.poll().map(|end| end.map_err(Failed::Command)))
            }
            #[cfg(feature = "rclone-api")]
            Self::Copy(run) => {
                let (stats, end) = run.poll();
                (stats, end.map(|end| end.map_err(|e| Failed::Rclone(e.to_string()))))
            }
        }
    }

    /// Asks it to stop; [`Self::poll`] then tells how it ended.
    pub fn terminate(&mut self) {
        match self {
            Self::Host(run) | Self::Tidying(run, _) => run.terminate(),
            Self::Sftp(run) => run.terminate(),
            Self::Rsync { run, .. } => run.terminate(),
            #[cfg(feature = "rclone-api")]
            Self::Copy(run) => run.terminate(),
        }
    }

    /// Stops it and waits until it has: for a program about to exit.
    pub fn stop(&mut self) {
        match self {
            Self::Host(run) | Self::Tidying(run, _) => run.stop(),
            Self::Sftp(run) => run.stop(),
            Self::Rsync { run, .. } => run.stop(),
            #[cfg(feature = "rclone-api")]
            Self::Copy(run) => run.stop(),
        }
    }
}

#[cfg(feature = "rclone-api")]
pub use with_rclone::{Job, JobStarted};

#[cfg(feature = "rclone-api")]
mod with_rclone {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::{Active, Engine, Engines, Failed, Kind, NotStarted, Stats, Transfer};
    use crate::rclone::api;
    use crate::rclone::{Backend, RpcError};
    use crate::resume::copy;
    use crate::rsync;

    impl From<api::Stats> for Stats {
        fn from(s: api::Stats) -> Self {
            let transferring = s.transferring.into_iter().map(|t| rsync::Transferring {
                name: t.name,
                bytes: t.bytes,
                size: t.size,
            });
            Self {
                bytes: s.bytes,
                total_bytes: s.total_bytes,
                speed: s.speed,
                eta: s.eta,
                transfers: s.transfers,
                total_transfers: s.total_transfers,
                errors: s.errors,
                last_error: s.last_error,
                transferring: transferring.collect(),
                listed: s.listed,
            }
        }
    }

    impl From<Stats> for api::Stats {
        fn from(s: Stats) -> Self {
            let transferring = s.transferring.into_iter().map(|t| api::Transferring {
                name: t.name,
                bytes: t.bytes,
                size: t.size,
            });
            Self {
                bytes: s.bytes,
                total_bytes: s.total_bytes,
                speed: s.speed,
                eta: s.eta,
                transfers: s.transfers,
                total_transfers: s.total_transfers,
                errors: s.errors,
                last_error: s.last_error,
                transferring: transferring.collect(),
                listed: s.listed,
            }
        }
    }

    impl Transfer {
        /// The rc method that carries this out and its parameters (without `_async`).
        ///
        /// # Errors
        /// A copy or move without a target is an error, never a fallback to something else.
        pub fn rc_call(&self) -> Result<(&'static str, Value), NotStarted> {
            let moving = self.kind == Kind::Move;
            let in_dir = || json!({ "fs": self.src_dir.fs_string(), "remote": self.name });
            let kept = |mut params: Value| {
                if self.keep_permissions {
                    params["keepPermissions"] = json!(true);
                }
                params
            };
            Ok(match (self.kind, self.is_dir, &self.dst_dir) {
                (Kind::Copy | Kind::Move, false, Some(dst)) => {
                    let (src_fs, dst_fs) = (self.src_dir.fs_string(), dst.fs_string());
                    let p =
                        api::copy_params(&src_fs, &self.name, &dst_fs, &self.name, false, moving);
                    (api::COPY, kept(p))
                }
                (Kind::Copy | Kind::Move, true, Some(dst)) => {
                    let src_fs = self.src_dir.join(&self.name).fs_string();
                    let dst_fs = dst.join(&self.name).fs_string();
                    (api::COPY, kept(api::copy_params(&src_fs, "", &dst_fs, "", true, moving)))
                }
                (Kind::Delete, false, _) => ("operations/deletefile", in_dir()),
                (Kind::Delete, true, _) => ("operations/purge", in_dir()),
                (Kind::Copy | Kind::Move, _, None) => return Err(NotStarted::NoTarget),
            })
        }
    }

    /// A transfer that was started, by librse's own ways or by rclone.
    pub struct JobStarted {
        pub job: Job,
        pub engine: Engine,
        /// Whether a stop keeps the file under way: as [`super::Started::resumable`], and
        /// not for a copy that rclone carries out.
        pub resumable: bool,
        /// Whether files can be sent in chunks: rclone's copy, onto a target that takes
        /// them.
        pub chunkable: bool,
    }

    /// A transfer under way.
    pub enum Job {
        Rclone { rc_id: i64, stop_sent: bool },
        Own(Active),
    }

    impl Engines {
        /// Starts `t` with the first of librse's own ways that fits it, and with rclone
        /// otherwise, by the rc call `method` with `params` ([`Transfer::rc_call`], or
        /// the caller's own). A copy or move ([`api::COPY`]) onto a target that can be
        /// appended to is librse's own, which rclone reads the source for
        /// ([`copy::Request::new`]).
        ///
        /// # Errors
        /// Fails when the program could not be run or rclone refused the call.
        pub fn start_with(
            &self,
            backend: &Arc<dyn Backend>,
            t: &Transfer,
            method: &str,
            mut params: Value,
        ) -> Result<JobStarted, NotStarted> {
            if let Some(started) = self.start(t) {
                let started = started?;
                return Ok(JobStarted {
                    job: Job::Own(started.active),
                    engine: started.engine,
                    resumable: started.resumable,
                    chunkable: false,
                });
            }
            if method == api::COPY
                && let Some(req) = self.own_copy(&**backend, &params)
            {
                let run = copy::Running::spawn(backend.clone(), req)
                    .map_err(|e| NotStarted::Rclone(RpcError::new(0, e.to_string())))?;
                return Ok(JobStarted {
                    job: Job::Own(Active::Copy(Box::new(run))),
                    engine: Engine::Rclone,
                    resumable: true,
                    chunkable: false,
                });
            }
            let backend = &**backend;
            let mut method = method;
            let resumable = method != api::COPY;
            let mut chunkable = false;
            if method == api::COPY {
                match api::chunkable(backend, params["dstFs"].as_str().unwrap_or_default()) {
                    Ok(yes) => chunkable = yes,
                    // An rclone without librse's additions (an external rcd) copies as
                    // rclone does.
                    Err(e) if api::is_unknown_method(&e) => {
                        (method, params) = api::plain_copy(&params);
                    }
                    // The copy says what is wrong.
                    Err(_) => {}
                }
            }
            if method == api::COPY && self.checksum {
                params["checksum"] = json!(true);
            }
            if method == api::COPY && self.names != crate::Names::default() {
                params["partialSuffix"] = json!(self.names.partial());
            }
            let rc_id = api::submit(backend, method, params).map_err(NotStarted::Rclone)?;
            Ok(JobStarted {
                job: Job::Rclone { rc_id, stop_sent: false },
                engine: Engine::Rclone,
                resumable,
                chunkable,
            })
        }
    }

    impl Engines {
        /// The copy `params` of [`api::COPY`] ask for, when librse can carry it out. It
        /// resumes files, so it sends none in chunks, `chunked` or not.
        fn own_copy(&self, backend: &dyn Backend, params: &Value) -> Option<copy::Request> {
            let text = |key: &str| params[key].as_str().unwrap_or_default();
            let on = |key: &str| params[key].as_bool().unwrap_or(false);
            let mut req = copy::Request::new(backend, text("srcFs"), text("dstFs"))?;
            text("srcRemote").clone_into(&mut req.src_remote);
            text("dstRemote").clone_into(&mut req.dst_remote);
            req.is_dir = on("isDir");
            req.moving = on("move");
            req.checksum = self.checksum || on("checksum");
            req.keep_permissions = on("keepPermissions");
            req.names = self.names.clone();
            Some(req)
        }
    }

    impl Job {
        /// How far it is, and how it ended once it has. Call it until it has ended.
        pub fn poll(&mut self, backend: &dyn Backend) -> (Stats, Option<Result<(), Failed>>) {
            match self {
                Self::Rclone { rc_id, .. } => poll_rclone(backend, *rc_id),
                Self::Own(active) => active.poll(),
            }
        }

        /// Asks it to stop; [`Self::poll`] then tells how it ended.
        pub fn terminate(&mut self, backend: &dyn Backend) {
            match self {
                Self::Rclone { rc_id, stop_sent } => {
                    // An error here means the job already ended; the next poll reports it.
                    let _ = api::job_stop(backend, *rc_id);
                    *stop_sent = true;
                }
                Self::Own(active) => active.terminate(),
            }
        }

        /// Stops it, waiting for a program of this machine: for a program about to exit.
        pub fn stop(&mut self, backend: &dyn Backend) {
            match self {
                Self::Rclone { rc_id, stop_sent: false } => {
                    let _ = api::job_stop(backend, *rc_id);
                }
                Self::Rclone { .. } => {}
                Self::Own(active) => active.stop(),
            }
        }
    }

    fn poll_rclone(backend: &dyn Backend, rc_id: i64) -> (Stats, Option<Result<(), Failed>>) {
        let group = api::job_group(rc_id);
        let stats = api::stats(backend, &group).unwrap_or_default();
        let finished = match api::job_status(backend, rc_id) {
            Ok(s) if s.finished && s.success => Some(Ok(())),
            Ok(s) if s.finished => {
                let said = if s.error.is_empty() { stats.last_error.clone() } else { s.error };
                Some(Err(Failed::Rclone(said)))
            }
            Ok(_) => None,
            Err(e) => Some(Err(Failed::Lost { id: rc_id, error: e.to_string() })),
        };
        if finished.is_some() {
            let _ = api::stats_delete(backend, &group);
        }
        (stats.into(), finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(kind: Kind, src: &str, dst: Option<Place>, overwrite: bool) -> Transfer {
        Transfer {
            kind,
            src_dir: Place::new("/", src),
            name: "a b".into(),
            is_dir: true,
            dst_dir: dst,
            overwrite,
            keep_permissions: false,
        }
    }

    #[test]
    fn places_join_as_rclone_joins_them() {
        assert_eq!(Place::new("/", "").join("a").fs_string(), "/a");
        assert_eq!(Place::new("/", "home").join("a").fs_string(), "/home/a");
        assert_eq!(Place::new("box:", "/srv/").join("a").fs_string(), "box:/srv/a");
        assert_eq!(Place::new("box:/srv", "x").fs_string(), "box:/srv/x");
    }

    /// A delete, and a move to a free name, inside this machine are its own to do.
    #[test]
    fn deletes_and_moves_inside_this_machine_run_here() {
        let e = Engines::new(None);
        let (run, command) = e.host_command(&transfer(Kind::Delete, "tmp/x", None, false)).unwrap();
        assert_eq!(run, ["/bin/sh", "-c"]);
        assert!(command.ends_with(r#"exec rm -rf -- "$s"'"#), "{command}");
        let there = Some(Place::new("/", "tmp/y"));
        let (_, command) =
            e.host_command(&transfer(Kind::Move, "tmp/x", there.clone(), false)).unwrap();
        assert!(command.ends_with(r#"exec mv -- "$s" "$d"'"#), "{command}");
        // Not a copy, a move onto what is to be replaced, or one to another machine.
        assert_eq!(e.host_command(&transfer(Kind::Copy, "tmp/x", there.clone(), false)), None);
        assert_eq!(e.host_command(&transfer(Kind::Move, "tmp/x", there, true)), None);
        let nas = Some(Place::new("nas:", "x"));
        assert_eq!(e.host_command(&transfer(Kind::Move, "tmp/x", nas, false)), None);
        // Nor on a server nothing reaches, nor with everything left to the caller.
        let mut remote = transfer(Kind::Delete, "x", None, false);
        remote.src_dir = Place::new("nas:", "x");
        assert_eq!(e.host_command(&remote), None);
        let none = Engines::default();
        assert_eq!(none.host_command(&transfer(Kind::Delete, "tmp/x", None, false)), None);
    }

    /// What no way of librse's own fits is handed back.
    #[test]
    fn a_transfer_nothing_here_fits_is_handed_back() {
        let e = Engines::new(None);
        let nas = Some(Place::new("nas:", "x"));
        assert!(e.start(&transfer(Kind::Copy, "tmp/x", nas.clone(), false)).is_none());
        assert_eq!(e.between(&Place::new("/", "tmp"), &Place::new("nas:", "x")), Engine::Rclone);
        assert_eq!(e.rsync_args(&transfer(Kind::Copy, "tmp/x", nas, false)), None);
    }

    /// What rsync leaves of a moved directory goes, and nothing that holds a file.
    #[test]
    fn empty_directories_go_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let moved = dir.path().join("moved");
        std::fs::create_dir_all(moved.join("a/b")).unwrap();
        std::fs::create_dir_all(moved.join("kept/c")).unwrap();
        std::fs::write(moved.join("kept/file"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path(), moved.join("a/link")).unwrap();
        remove_empty_dirs(&moved);
        assert!(moved.join("kept/file").exists() && !moved.join("kept/c").exists());
        // A link is no directory: what it leads to is left alone, and so is its parent.
        assert!(moved.join("a/link").is_symlink() && !moved.join("a/b").exists());
        assert!(dir.path().exists());
        std::fs::remove_file(moved.join("a/link")).unwrap();
        std::fs::remove_file(moved.join("kept/file")).unwrap();
        remove_empty_dirs(&moved);
        assert!(!moved.exists());
    }

    /// The command a server removes them with does the same.
    #[test]
    fn a_server_removes_its_empty_directories() {
        let dir = tempfile::tempdir().unwrap();
        let moved = dir.path().join("mo ved");
        std::fs::create_dir_all(moved.join("a/b")).unwrap();
        std::fs::create_dir_all(moved.join("kept")).unwrap();
        std::fs::write(moved.join("kept/file"), b"x").unwrap();
        let entry = ShellDir::Absolute(moved.to_str().unwrap().to_owned());
        let command = command::command(&HostOp::RemoveEmptyDirs(entry), &Names::default()).unwrap();
        let sh = ["/bin/sh".to_owned(), "-c".to_owned()];
        let mut run = command::Running::spawn(&sh, &command).unwrap();
        let end = loop {
            if let Some(end) = run.poll() {
                break end;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(end, Ok(()));
        assert!(!moved.join("a").exists() && moved.join("kept/file").exists());
    }

    /// A delete on this machine runs to its end, and tells how it ended.
    #[test]
    fn a_delete_here_runs_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a b/c")).unwrap();
        let here = dir.path().to_str().unwrap().trim_start_matches('/').to_owned();
        let started =
            Engines::new(None).start(&transfer(Kind::Delete, &here, None, false)).unwrap().unwrap();
        assert_eq!((started.engine, started.resumable), (Engine::Host, true));
        let mut active = started.active;
        let end = loop {
            if let (_, Some(end)) = active.poll() {
                break end;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(end, Ok(()));
        assert!(!dir.path().join("a b").exists());
    }
}
