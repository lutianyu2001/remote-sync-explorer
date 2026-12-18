//! Which program carries out a copy or move: rsync between the local disk and an sftp
//! server reached through the system ssh that has an `rsync` of its own, when the local one
//! is rsync 3.1 or newer ([`rsync::usable`]), with ssh as its remote shell when the
//! server's is 3.1 or newer too, and joined to the server's as between two servers
//! otherwise; the machine's own `rm` and `mv` for a delete or
//! a move inside the local disk or one such server ([`hostops`]); for a copy inside such a
//! server, and a move there onto what may be replaced, the server's own rsync, 3.1 or newer
//! too, or its `cp` for a copy to a name not taken when it has none; between two such
//! servers, the rsync of one, 3.1 or newer, talking to the rsync of the other through this
//! machine ([`Engines::relay`]); rclone for everything else (other remotes, a server
//! rclone's built-in ssh reaches).

use std::ffi::OsString;
use std::sync::Arc;

use crate::config::EngineChoice;
use crate::hostops::{self, Hosts, Op as HostOp};
use crate::jobs::{Engine, OpKind, Transfer};
use crate::location::Location;
use crate::rclone::RpcError;
use crate::rclone::system_ssh::SystemSsh;
use crate::rsync::{self, Op, Relay, Side};
use crate::terminal::{ShellDir, ShellTarget};

/// What the choice of engine depends on.
pub struct Engines {
    /// The system ssh, which knows the servers rsync reaches; `None` leaves rclone alone.
    ssh: Option<Arc<SystemSsh>>,
    choice: EngineChoice,
    /// Tell files apart by checksum, with either engine.
    pub checksum: bool,
    /// Whether terminals may run on servers; off, [`Self::shell`] reaches none.
    pub terminal: bool,
    /// The machines known to have sh, for [`Self::host_command`].
    hosts: Hosts,
    /// Tests: terminals run sh here instead of ssh.
    #[cfg(test)]
    pub local_shell: Option<ShellTarget>,
}

impl Default for Engines {
    /// rclone alone.
    fn default() -> Self {
        Self {
            ssh: None,
            choice: EngineChoice::Rclone,
            checksum: false,
            terminal: true,
            hosts: Hosts::default(),
            #[cfg(test)]
            local_shell: None,
        }
    }
}

impl Engines {
    pub fn new(ssh: Option<Arc<SystemSsh>>, choice: EngineChoice, checksum: bool) -> Self {
        Self {
            ssh,
            choice,
            checksum,
            terminal: true,
            hosts: Hosts::default(),
            #[cfg(test)]
            local_shell: None,
        }
    }

    /// Before `loc`, whose server could not be reached, is tried again: how it is reached
    /// and what it has are found out anew, so that a server that has come up is used
    /// through the system ssh, and with rsync, though it was not before. Never waits.
    pub fn reconnect(&self, loc: &Location) {
        self.hosts.forget();
        if let Some(ssh) = &self.ssh {
            ssh.reconsider(&loc.fs);
        }
    }

    /// How a terminal reaches `loc`: sh on the local disk, ssh on a server reached through
    /// the system ssh; `None` elsewhere, and with terminals turned off. May
    /// open the master connection, asking the user to log in.
    ///
    /// # Errors
    /// Fails as an rc call on `loc` would when the connection cannot be opened.
    pub fn shell(&self, loc: &Location) -> Result<Option<ShellTarget>, RpcError> {
        if !self.terminal {
            return Ok(None);
        }
        #[cfg(test)]
        if let Some(t) = &self.local_shell {
            return Ok(Some(t.clone()));
        }
        if loc.is_local() {
            return Ok(Some(ShellTarget::local(&loc.fs)));
        }
        match &self.ssh {
            Some(ssh) => ssh.shell(&loc.fs),
            None => Ok(None),
        }
    }

    /// The command that carries `t` out on the machine it happens on, and the command that
    /// runs it there: a delete, or a move to a name not taken, on the local disk or on a
    /// server reached through the system ssh that has sh, and on such a server a copy to
    /// a name not taken too, for one without an rsync to do it ([`Self::server_rsync`],
    /// asked first). `None` leaves `t` to the other engines: with rclone chosen for
    /// everything, between two machines, for a copy inside the local disk, or for a move
    /// or copy onto what may be there ([`Transfer::overwrite`]), which is merged.
    /// May open the master connection to the server.
    pub fn host_command(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        if self.choice != EngineChoice::Auto || t.name.is_empty() {
            return None;
        }
        let target = if t.src_dir.is_local() {
            ShellTarget::local(&t.src_dir.fs)
        } else {
            self.ssh.as_ref()?.shell(&t.src_dir.fs).ok().flatten()?
        };
        let entry = |dir: &Location| target.dir(&dir.join(&t.name).path);
        let op = match (t.kind, &t.dst_dir) {
            (OpKind::Delete, _) => HostOp::Delete(entry(&t.src_dir)),
            (OpKind::Move, Some(dst)) if dst.fs == t.src_dir.fs && !t.overwrite => {
                HostOp::Move { from: entry(&t.src_dir), to: entry(dst) }
            }
            // Not on the local disk, where rclone copies without a detour, shows how far
            // it is, and clones the file where the disk can.
            (OpKind::Copy, Some(dst))
                if dst.fs == t.src_dir.fs && !t.overwrite && !t.src_dir.is_local() =>
            {
                let keep_permissions = t.keep_permissions;
                HostOp::Copy { from: entry(&t.src_dir), to: entry(dst), keep_permissions }
            }
            _ => return None,
        };
        let command = hostops::command(&op)?;
        self.hosts.has_sh(&target.run).then_some((target.run, command))
    }

    /// How to remove what `t` deletes over sftp spoken by rse itself, many requests under
    /// way at once: the command that starts the sftp subsystem on the server, and the
    /// entry. For a delete on a server reached through the system ssh that has no sh, so
    /// no `rm` to ask for ([`Self::host_command`]), where rclone would remove one file
    /// at a time. May open the master connection to the server.
    pub fn sftp_removal(&self, t: &Transfer) -> Option<(Vec<String>, ShellDir)> {
        if self.choice != EngineChoice::Auto
            || t.kind != OpKind::Delete
            || t.name.is_empty()
            || t.src_dir.is_local()
        {
            return None;
        }
        let target = self.ssh.as_ref()?.shell(&t.src_dir.fs).ok().flatten()?;
        if self.hosts.has_sh(&target.run) {
            return None;
        }
        let entry = target.dir(&t.src_dir.join(&t.name).path);
        Some((crate::librse::sftp::subsystem(&target.run), entry))
    }

    /// The server's own rsync for `t`, a transfer inside one server reached through the
    /// system ssh: its command line, and the command that runs it there. It carries out a
    /// copy, and a move onto what may be there ([`Transfer::overwrite`]), merging into
    /// what the target has as rclone would, without the files leaving the server. `None`
    /// for a move to a name not taken, which is `mv`'s ([`Self::host_command`]), and when
    /// the server has no sh or no rsync that takes rse's options. May open the master
    /// connection to the server.
    pub fn server_rsync(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        let op = match t.kind {
            OpKind::Copy => Op::Copy,
            OpKind::Move if t.overwrite => Op::Move,
            OpKind::Move | OpKind::Delete => return None,
        };
        let dst = t.dst_dir.as_ref()?;
        if t.name.is_empty() {
            return None;
        }
        let target = self.server_with_rsync(&t.src_dir, dst)?;
        let side = |dir: &Location| {
            Side::Local(match target.dir(&dir.path) {
                // One in the login directory as it is: rsync starts there, as every
                // command does.
                ShellDir::Absolute(path) | ShellDir::Home(path) => path.into(),
            })
        };
        let args = rsync::args(op, &side(&t.src_dir), &side(dst), &t.name, self.options(t));
        Some((target.run, hostops::rsync_command(&args)))
    }

    /// The server both `a` and `b` are on, when it is reached through the system ssh and
    /// has an rsync of its own that rse can use.
    fn server_with_rsync(&self, a: &Location, b: &Location) -> Option<ShellTarget> {
        if self.choice != EngineChoice::Auto || a.is_local() || a.fs != b.fs {
            return None;
        }
        let target = self.ssh.as_ref()?.shell(&a.fs).ok().flatten()?;
        self.hosts.has_rsync(&target.run).then_some(target)
    }

    /// rsync for `t`, a copy or move between two servers reached through the system ssh,
    /// or between the local disk and one whose rsync does not take rse's options:
    /// the rsync of one, 3.1 or newer, which starts the transfer, and the rsync of the
    /// other, each as its command line and the command that runs it there. The target's
    /// fetches where it can, the source's sends otherwise; what one writes the other
    /// reads, through this machine ([`rsync::Running::spawn_relay`]), so neither server
    /// logs in to the other. `None` when a server has no sh or no rsync, neither has one
    /// that takes rse's options, or the first would have the other run what such a
    /// transfer does not ask for ([`rsync::server_args`]). May open the master
    /// connections.
    pub fn relay(&self, t: &Transfer) -> Option<[(Vec<String>, String); 2]> {
        let op = match t.kind {
            OpKind::Copy => Op::Copy,
            OpKind::Move => Op::Move,
            OpKind::Delete => return None,
        };
        let dst = t.dst_dir.as_ref()?;
        if t.name.is_empty() {
            return None;
        }
        let (relay, src_run, dst_run) = self.relay_between(&t.src_dir, dst)?;
        let dir = |run: &ShellTarget, dir: &Location| match run.dir(&dir.path) {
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
        let handed = self.hosts.handed(&first, &rsync::show_handed_args(op, relay, opts));
        let server = rsync::server_args(&handed, op, relay, opts, &path)?;
        let args = rsync::relay_args(op, relay, &src_dir, &dst_dir, &t.name, opts);
        Some([(first, hostops::relay_command(&args)), (other, hostops::relayed_command(&server))])
    }

    /// Which rsync starts a transfer from `src` to `dst`, and how each side is reached: two
    /// servers reached through the system ssh that both have sh and rsync, or the local
    /// disk and such a server whose rsync does not take rse's options (openrsync, an
    /// rsync older than 3.1), which the local rsync then starts. `None` also when that
    /// rsync would have the other run what no copy asks for.
    fn relay_between(
        &self,
        src: &Location,
        dst: &Location,
    ) -> Option<(Relay, ShellTarget, ShellTarget)> {
        if self.choice != EngineChoice::Auto || src.fs == dst.fs {
            return None;
        }
        let ssh = self.ssh.as_ref()?;
        // The local disk with a server whose rsync takes rse's options is rsync's own
        // to carry, with ssh as its remote shell ([`Self::rsync_sides`]).
        if (src.is_local() || dst.is_local()) && self.rsync_sides(src, dst).is_some() {
            return None;
        }
        let reach = |loc: &Location| {
            if loc.is_local() {
                return Some(ShellTarget::local(&loc.fs));
            }
            // Any rsync will do as the other end.
            ssh.rsync_remote(&loc.fs).ok().flatten()?;
            let target = ssh.shell(&loc.fs).ok().flatten()?;
            self.hosts.has_sh(&target.run).then_some(target)
        };
        // Whether the rsync there can start the transfer.
        let starts = |loc: &Location, target: &ShellTarget| {
            if loc.is_local() { rsync::usable() } else { self.hosts.has_rsync(&target.run) }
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
        let opts = rsync::Options { checksum: self.checksum, perms: false };
        let handed = self.hosts.handed(first, &rsync::show_handed_args(Op::Copy, relay, opts));
        rsync::server_args(&handed, Op::Copy, relay, opts, "")?;
        Some((relay, src, dst))
    }

    /// The engine of copies and moves between `a` and `b`, either way. May open the
    /// master connection to a server, and ask whether it has rsync.
    pub fn between(&self, a: &Location, b: &Location) -> Engine {
        if self.rsync_sides(a, b).is_some()
            || self.server_with_rsync(a, b).is_some()
            || self.relay_between(a, b).is_some()
        {
            Engine::Rsync
        } else {
            Engine::Rclone
        }
    }

    /// rsync's command line for `t`, when rsync carries it out.
    pub fn rsync_args(&self, t: &Transfer) -> Option<Vec<OsString>> {
        let op = match t.kind {
            OpKind::Copy => Op::Copy,
            OpKind::Move => Op::Move,
            OpKind::Delete => return None,
        };
        let (src, dst) = self.rsync_sides(&t.src_dir, t.dst_dir.as_ref()?)?;
        Some(rsync::args(op, &src, &dst, &t.name, self.options(t)))
    }

    /// How rsync compares and copies the files of `t`.
    fn options(&self, t: &Transfer) -> rsync::Options {
        rsync::Options { checksum: self.checksum, perms: t.keep_permissions }
    }

    /// The sides rsync sees for a transfer from `src` to `dst`: one the local disk, the
    /// other a server that has rsync 3.1 or newer.
    fn rsync_sides(&self, src: &Location, dst: &Location) -> Option<(Side, Side)> {
        if self.choice != EngineChoice::Auto {
            return None;
        }
        let ssh = self.ssh.as_ref()?;
        // Before the server is asked: without a local rsync that takes rse's options,
        // whatever the server has is of no use.
        if src.is_local() == dst.is_local() || !rsync::usable() {
            return None;
        }
        // The server's rsync is given rse's options as the local one passes them on,
        // which only an rsync that knows them takes.
        let remote = |loc: &Location| {
            let remote = ssh.rsync_remote(&loc.fs).ok().flatten()?;
            let target = ssh.shell(&loc.fs).ok().flatten()?;
            self.hosts.has_rsync(&target.run).then_some(remote)
        };
        match (src.is_local(), dst.is_local()) {
            (true, false) => Some((rsync::local(src), remote(dst)?.side(&dst.path))),
            (false, true) => Some((remote(src)?.side(&src.path), rsync::local(dst))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The local disk has a terminal without the system ssh; remotes have none.
    #[test]
    fn terminals_on_the_local_disk_need_no_ssh() {
        let e = Engines::new(None, EngineChoice::Auto, false);
        let target = e.shell(&Location::new("/", "home")).unwrap().unwrap();
        assert_eq!(target.dir("home"), crate::terminal::ShellDir::Absolute("/home".into()));
        assert_eq!(e.shell(&Location::new("nas:", "x")).unwrap(), None);
    }

    #[test]
    fn without_the_system_ssh_rclone_does_everything() {
        let e = Engines::new(None, EngineChoice::Auto, false);
        let (local, nas) = (Location::new("/", "home"), Location::new("nas:", "x"));
        assert_eq!(e.between(&local, &nas), Engine::Rclone);
        let t = Transfer {
            kind: OpKind::Copy,
            src_dir: local,
            name: "a".into(),
            is_dir: false,
            dst_dir: Some(nas),
            size: None,
            overwrite: false,
            keep_permissions: false,
        };
        assert_eq!(e.rsync_args(&t), None);
    }

    fn transfer(kind: OpKind, src: &str, dst: Option<Location>, overwrite: bool) -> Transfer {
        Transfer {
            kind,
            src_dir: Location::new("/", src),
            name: "a b".into(),
            is_dir: true,
            dst_dir: dst,
            size: None,
            overwrite,
            keep_permissions: false,
        }
    }

    /// A delete, and a move to a free name, inside the local disk are the disk's own to do.
    #[test]
    fn deletes_and_moves_inside_the_local_disk_run_there() {
        let e = Engines::new(None, EngineChoice::Auto, false);
        let (run, command) =
            e.host_command(&transfer(OpKind::Delete, "tmp/x", None, false)).unwrap();
        assert_eq!(run, ["/bin/sh", "-c"]);
        assert!(command.ends_with(r#"exec rm -rf -- "$s"'"#), "{command}");
        let there = Some(Location::new("/", "tmp/y"));
        let (_, command) =
            e.host_command(&transfer(OpKind::Move, "tmp/x", there.clone(), false)).unwrap();
        assert!(command.ends_with(r#"exec mv -- "$s" "$d"'"#), "{command}");
        // Not a copy, which is the machine's own only on a server, a move onto what is to
        // be replaced, or one to another machine.
        assert_eq!(e.host_command(&transfer(OpKind::Copy, "tmp/x", there.clone(), false)), None);
        assert_eq!(e.host_command(&transfer(OpKind::Move, "tmp/x", there.clone(), true)), None);
        let nas = Some(Location::new("nas:", "x"));
        assert_eq!(e.host_command(&transfer(OpKind::Move, "tmp/x", nas, false)), None);
        // Nor on a remote the system ssh does not reach, nor with rclone chosen for all.
        let mut remote = transfer(OpKind::Delete, "x", None, false);
        remote.src_dir = Location::new("nas:", "x");
        assert_eq!(e.host_command(&remote), None);
        let rclone = Engines::new(None, EngineChoice::Rclone, false);
        assert_eq!(rclone.host_command(&transfer(OpKind::Delete, "tmp/x", None, false)), None);
        assert_eq!(
            Engines::default().host_command(&transfer(OpKind::Delete, "x", None, false)),
            None
        );
    }

    /// Turned off, terminals reach no server, whatever else could reach it.
    #[test]
    fn terminals_turned_off_reach_no_server() {
        let shell = ShellTarget {
            open: vec!["sh".into()],
            run: vec!["sh".into()],
            root: String::new(),
            env: vec![],
        };
        let mut e = Engines { local_shell: Some(shell), ..Engines::default() };
        let nas = Location::new("nas:", "x");
        let local = Location::new("/", "home");
        assert!(e.shell(&nas).unwrap().is_some());
        e.terminal = false;
        assert_eq!(e.shell(&nas).unwrap(), None);
        assert_eq!(e.shell(&local).unwrap(), None);
    }
}
