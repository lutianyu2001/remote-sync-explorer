//! Copies a directory or file to a server, printing how far it is:
//!
//! ```text
//! cargo run --example upload -- <LOCAL_DIR> <NAME> <REMOTE_DIR> <SSH_COMMAND>...
//! ```
//!
//! `<LOCAL_DIR>/<NAME>` becomes `<REMOTE_DIR>/<NAME>`, `<REMOTE_DIR>` absolute or from the
//! login directory. `<SSH_COMMAND>` is an ssh command that reaches the server without
//! asking anything, its destination last: `ssh -o BatchMode=yes <USER>@<HOST>`.

use std::error::Error;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use librse::rsync::RsyncRemote;
use librse::shell::ShellTarget;
use librse::transfer::{Engines, Kind, Place, Reach, Transfer};

/// The one server of this example, whatever name a place gives it.
struct Server(Vec<String>);

impl Reach for Server {
    fn shell(&self, _fs: &str) -> Option<ShellTarget> {
        Some(ShellTarget { run: self.0.clone(), root: String::new() })
    }

    fn rsync_remote(&self, _fs: &str) -> Option<RsyncRemote> {
        RsyncRemote::new(&self.0, "")
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [local_dir, name, remote_dir, ssh @ ..] = &args[..] else {
        return Err("usage: upload <LOCAL_DIR> <NAME> <REMOTE_DIR> <SSH_COMMAND>...".into());
    };
    let local_dir = std::fs::canonicalize(local_dir)?;
    let local_dir = local_dir.to_str().ok_or("the local directory is not UTF-8")?;
    let engines = Engines::new(Some(Arc::new(Server(ssh.to_vec()))));
    let transfer = Transfer {
        kind: Kind::Copy,
        src_dir: Place::new("/", local_dir.trim_start_matches('/')),
        name: name.clone(),
        is_dir: std::fs::metadata(format!("{local_dir}/{name}"))?.is_dir(),
        dst_dir: Some(Place::new("server:", remote_dir.as_str())),
        overwrite: true,
        keep_permissions: false,
    };
    // `None`: neither side has an rsync 3.1 or newer, so the transfer is the caller's.
    let started =
        engines.start(&transfer).ok_or("rsync 3.1 or newer is needed on both sides")??;
    let mut active = started.active;
    loop {
        let (stats, end) = active.poll();
        eprintln!("{} of {} bytes, {} files done", stats.bytes, stats.total_bytes, stats.transfers);
        if let Some(end) = end {
            return Ok(end?);
        }
        sleep(Duration::from_millis(500));
    }
}
