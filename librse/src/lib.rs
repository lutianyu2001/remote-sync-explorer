//! Files on a machine reached through the system ssh, handled by the machine itself: its
//! own `rm`, `mv`, `cp` and rsync, started so that any name passes whatever the login
//! shell, and so that stopping here stops the work there.
//!
//! librse (library of remote sync engine) is what the file manager rse transfers with. It
//! logs in nowhere: its caller gives it an ssh command that reaches the server without
//! asking anything, such as one that goes through a master connection the caller opened.
//!
//! - [`transfer`]: one copy, move or delete, started by whichever of the ways below fits
//!   where it happens, and what cannot be done by any handed back or given to rclone.
//! - [`shell`]: a machine as a shell reaches it, and its directories.
//! - [`command`]: the command lines, and one at work.
//! - [`rclone`]: rclone's rc calls, answered by the rclone built in (the feature `librclone`) or by
//!   an `rclone rcd` reached over HTTP.
//! - [`rsync`]: rsync's command line, and rsync at work with its progress read.
//! - [`sftp`]: removing a tree over sftp alone, many requests under way at once, for a
//!   server that runs no command.

use std::fmt;

pub mod command;
pub mod rclone;
pub mod resume;
pub mod rsync;
pub mod sftp;
pub mod shell;
pub mod transfer;

/// The names of what is kept beside a target until the target is whole. The defaults are
/// rse's; two programs that use the same names go on from what the other left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    partial: String,
    copy: String,
}

impl Names {
    /// `partial` names the directory rsync keeps a file in that it was stopped in the
    /// middle of ([`rsync::PARTIAL_DIR`]), and ends the names of files never copied as the
    /// user's; a copy inside a server is made under `copy` and a number
    /// ([`command::COPY_TEMP`]). `None` unless each is one path component of ASCII
    /// letters, digits, `.`, `_` and `-` that names neither `.` nor `..`.
    pub fn new(partial: &str, copy: &str) -> Option<Self> {
        let plain = |name: &str| {
            !name.is_empty()
                && name != "."
                && name != ".."
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        (plain(partial) && plain(copy))
            .then(|| Self { partial: partial.to_owned(), copy: copy.to_owned() })
    }

    /// The directory of rsync's unfinished files, and the ending of such a file's name.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    /// What starts the name of a copy that is not whole yet.
    pub fn copy(&self) -> &str {
        &self.copy
    }
}

impl Default for Names {
    fn default() -> Self {
        Self { partial: rsync::PARTIAL_DIR.to_owned(), copy: command::COPY_TEMP.to_owned() }
    }
}

/// How a command that did not succeed ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Stopped from here before it was done.
    Stopped,
    /// What it wrote to its error output.
    Said(String),
    /// Its exit code, when it said nothing.
    Exit(i32),
    /// The signal that ended it, when it said nothing.
    Signal(i32),
    /// Its output could not be read here.
    Internal,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("stopped before it was done"),
            Self::Said(said) => f.write_str(said),
            Self::Exit(code) => write!(f, "failed with exit code {code}"),
            Self::Signal(signal) => write!(f, "ended by signal {signal}"),
            Self::Internal => f.write_str("its output could not be read"),
        }
    }
}

impl std::error::Error for Failure {}

#[cfg(test)]
#[path = "../tests/program/mod.rs"]
mod program;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_path_component() {
        let names = Names::new(".zap-partial", ".zap-copy.").unwrap();
        assert_eq!((names.partial(), names.copy()), (".zap-partial", ".zap-copy."));
        for bad in ["", ".", "..", "a/b", "a b", "a'b", "a$b", "é"] {
            assert_eq!(Names::new(bad, ".copy."), None, "{bad:?}");
            assert_eq!(Names::new(".partial", bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_names_given_are_the_ones_used() {
        use std::ffi::OsString;

        let names = Names::new(".zap-partial", ".zap-copy.").unwrap();
        let dir = |path: &str| shell::ShellDir::Absolute(path.to_owned());
        let copy = command::Op::Copy { from: dir("/a"), to: dir("/b"), keep_permissions: false };
        let script = command::command(&copy, &names).unwrap();
        assert!(script.contains("/.zap-copy.$$") && !script.contains(".rse-copy."), "{script}");

        let opts = rsync::Options { names, ..rsync::Options::default() };
        let side = |path: &str| rsync::Side::Local(path.into());
        let args = rsync::args(rsync::Op::Copy, &side("/a"), &side("/b"), "x", &opts);
        for arg in ["--partial-dir=.zap-partial", "--exclude=*.zap-partial"] {
            assert!(args.contains(&OsString::from(arg)), "{args:?}");
        }
        assert!(!args.iter().any(|a| a.to_string_lossy().contains("rse-partial")), "{args:?}");
    }
}
