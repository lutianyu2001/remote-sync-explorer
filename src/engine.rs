//! Which program carries out a copy, move or delete: [`librse::transfer`] decides, with
//! the system ssh telling it how each server is reached; rclone does what none of its
//! own ways fits (other remotes, a server rclone's built-in ssh reaches). Terminals reach
//! a server the same way.

use std::ffi::OsString;
use std::sync::Arc;

use librse::transfer::{self, JobStarted, NotStarted, Reach};
use serde_json::Value;

use crate::config::EngineChoice;
use crate::jobs::{Engine, Transfer};
use crate::location::Location;
use crate::rclone::system_ssh::SystemSsh;
use crate::rclone::{Backend, RpcError};
use crate::rsync::RsyncRemote;
use crate::terminal::{ShellDir, ShellTarget};

impl Reach for SystemSsh {
    fn shell(&self, fs: &str) -> Option<librse::shell::ShellTarget> {
        Self::shell(self, fs).ok().flatten().map(|target| target.reach())
    }

    fn rsync_remote(&self, fs: &str) -> Option<RsyncRemote> {
        Self::rsync_remote(self, fs).ok().flatten()
    }
}

/// What the choice of engine depends on.
pub struct Engines {
    own: transfer::Engines,
    /// The system ssh, which knows the servers rsync reaches; `None` leaves rclone alone.
    ssh: Option<Arc<SystemSsh>>,
    /// Whether terminals may run on servers; off, [`Self::shell`] reaches none.
    pub terminal: bool,
    /// Tests: terminals run sh here instead of ssh.
    #[cfg(test)]
    pub local_shell: Option<ShellTarget>,
}

impl Default for Engines {
    /// rclone alone.
    fn default() -> Self {
        Self::new(None, EngineChoice::Rclone, false)
    }
}

impl Engines {
    pub fn new(ssh: Option<Arc<SystemSsh>>, choice: EngineChoice, checksum: bool) -> Self {
        let mut engines = match choice {
            EngineChoice::Auto => {
                transfer::Engines::new(ssh.clone().map(|ssh| ssh as Arc<dyn Reach>))
            }
            EngineChoice::Rclone => transfer::Engines::default(),
        };
        engines.checksum = checksum;
        Self {
            own: engines,
            ssh,
            terminal: true,
            #[cfg(test)]
            local_shell: None,
        }
    }

    /// Before `loc`, whose server could not be reached, is tried again: how it is reached
    /// and what it has are found out anew, so that a server that has come up is used
    /// through the system ssh, and with rsync, though it was not before. Never waits.
    pub fn reconnect(&self, loc: &Location) {
        self.own.forget();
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

    /// Starts `t`: by the machine's own commands, rsync or sftp where one fits
    /// ([`transfer::Engines::start`]), by rclone's `method` with `params` otherwise. May
    /// open the master connection to a server.
    ///
    /// # Errors
    /// Fails when the program could not be run or rclone refused the call.
    pub fn start(
        &self,
        backend: &Arc<dyn Backend>,
        t: &Transfer,
        method: &str,
        params: Value,
    ) -> Result<JobStarted, NotStarted> {
        self.own.start_with(backend, &t.plain(), method, params)
    }

    /// See [`transfer::Engines::host_command`].
    pub fn host_command(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        self.own.host_command(&t.plain())
    }

    /// See [`transfer::Engines::sftp_removal`].
    pub fn sftp_removal(&self, t: &Transfer) -> Option<(Vec<String>, ShellDir)> {
        self.own.sftp_removal(&t.plain())
    }

    /// See [`transfer::Engines::server_rsync`].
    pub fn server_rsync(&self, t: &Transfer) -> Option<(Vec<String>, String)> {
        self.own.server_rsync(&t.plain())
    }

    /// See [`transfer::Engines::relay`].
    pub fn relay(&self, t: &Transfer) -> Option<[(Vec<String>, String); 2]> {
        self.own.relay(&t.plain())
    }

    /// The engine of copies and moves between `a` and `b`, either way. May open the
    /// master connection to a server, and ask whether it has rsync.
    pub fn between(&self, a: &Location, b: &Location) -> Engine {
        self.own.between(&a.place(), &b.place())
    }

    /// rsync's command line for `t`, when rsync carries it out.
    pub fn rsync_args(&self, t: &Transfer) -> Option<Vec<OsString>> {
        self.own.rsync_args(&t.plain())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::OpKind;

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
