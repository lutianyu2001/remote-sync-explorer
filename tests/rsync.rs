//! Transfers with the system rsync through the master connection `SystemSsh` keeps: both
//! ways, stopped and picked up again, and moves.
//! The server is a private `sshd` started as the current user on a free localhost port,
//! with its own host key and `authorized_keys` in a temporary directory, as in
//! `tests/sftp_ssh.rs`. Skipped when sshd, ssh, ssh-keygen or rsync is missing.
#![cfg(feature = "embedded")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::unbounded;
use rse::config::EngineChoice;
use rse::engine::Engines;
use rse::event::Event;
use rse::exec::Exec;
use rse::jobs::{Engine, OpKind, Transfer};
use rse::location::Location;
use rse::rclone::api::Stats;
use rse::rclone::system_ssh::{SshAnswer, SystemSsh};
use rse::rclone::{Backend, Embedded, api};
use rse::rsync::{Op, Options, PARTIAL_DIR, RsyncRemote, Running, Side, args};

fn have(cmd: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {cmd}")])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn keygen(dir: &Path) -> PathBuf {
    let key = dir.join("id_test");
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    key
}

const SFTP_SERVERS: [&str; 3] = [
    "/usr/lib/openssh/sftp-server",
    "/usr/libexec/openssh/sftp-server",
    "/usr/libexec/sftp-server",
];

/// Kills the private sshd when the test ends, pass or fail.
struct Sshd(std::process::Child);

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A private sshd; with sftp when there is an sftp-server.
fn start_sshd(dir: &Path, client_key: &Path) -> Option<(Sshd, u16)> {
    start_sshd_with(dir, client_key, "")
}

/// Starts the server `start_sshd` set up in `dir`, on its port, once it was ended.
fn restart_sshd(dir: &Path, port: u16) -> Sshd {
    let child = Command::new("/usr/sbin/sshd")
        .args(["-D", "-f"])
        .arg(dir.join("sshd_config"))
        .arg("-E")
        .arg(dir.join("sshd.log"))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let guard = Sshd(child);
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "sshd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    guard
}

/// A private sshd with `more` lines in its configuration.
fn start_sshd_with(dir: &Path, client_key: &Path, more: &str) -> Option<(Sshd, u16)> {
    let sshd = Path::new("/usr/sbin/sshd");
    if !sshd.exists() {
        return None;
    }
    let sftp = SFTP_SERVERS.iter().map(Path::new).find(|p| p.exists());
    let host_key = dir.join("host_key");
    let out = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&host_key)
        .output()
        .ok()?;
    assert!(out.status.success());
    fs::copy(format!("{}.pub", client_key.display()), dir.join("authorized_keys")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let config = dir.join("sshd_config");
    let subsystem = sftp.map(|s| format!("Subsystem sftp {}\n", s.display())).unwrap_or_default();
    fs::write(
        &config,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n\
             StrictModes no\nPidFile {}\n{subsystem}{more}",
            host_key.display(),
            dir.join("authorized_keys").display(),
            dir.join("sshd.pid").display(),
        ),
    )
    .unwrap();
    let child = Command::new(sshd)
        .args(["-D", "-f"])
        .arg(&config)
        .arg("-E")
        .arg(dir.join("sshd.log"))
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let guard = Sshd(child);
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "sshd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    Some((guard, port))
}

/// Closes the master connections at the end of a test, also when an assertion fails.
struct CloseMasters(Arc<SystemSsh>);

impl Drop for CloseMasters {
    fn drop(&mut self) {
        self.0.close_masters();
    }
}

fn logins(dir: &Path) -> usize {
    fs::read_to_string(dir.join("sshd.log"))
        .unwrap_or_default()
        .matches("Accepted publickey")
        .count()
}

/// Every file under `dir` and its content, without rsync's partial files.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(d) = todo.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().is_some_and(|n| n == PARTIAL_DIR) {
                continue;
            }
            if path.is_dir() {
                todo.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                files.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// Runs rsync to its end: the last progress, the result, and the bytes it sent and received.
fn run(args: Vec<OsString>) -> (Stats, Result<(), String>, Option<(u64, u64)>) {
    let mut running = Running::spawn(args).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let (stats, Some(result)) = running.poll() {
            let result = result.map_err(rse::rsync::said);
            return (rse::rsync::stats(stats), result, running.wire());
        }
        assert!(Instant::now() < deadline, "rsync did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `args` going at `kbps` KB/s.
fn slowly(mut args: Vec<OsString>, kbps: u32) -> Vec<OsString> {
    let at = args.iter().position(|a| a == "--").unwrap();
    args.insert(at, format!("--bwlimit={kbps}").into());
    args
}

/// Starts rsync on `args`, stops it once it has done `bytes`, and checks it says so.
fn stop_after(args: Vec<OsString>, bytes: i64) {
    let mut running = Running::spawn(args).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (stats, result) = running.poll();
        assert!(result.is_none(), "finished before it was stopped: {result:?}");
        if stats.bytes >= bytes {
            break;
        }
        assert!(Instant::now() < deadline, "no progress: {stats:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    running.stop();
    let (_, result) = running.poll();
    assert!(result.is_some_and(|r| r.is_err()), "a stopped run fails");
}

/// Waits for `path` to hold at least `len` bytes.
fn wait_for(path: &Path, len: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::metadata(path).is_ok_and(|m| m.len() >= len) {
        assert!(Instant::now() < deadline, "no partial file at {}", path.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `to` written relative to directory `from`, both absolute.
fn relative(from: &Path, to: &Path) -> String {
    let up = from.components().count() - 1;
    format!("{}{}", "../".repeat(up), to.strip_prefix("/").unwrap().display())
}

/// The login directory of the user running the tests, as the passwd database says.
fn login_dir() -> Option<PathBuf> {
    let uid = rse::rclone::system_ssh::current_uid().to_string();
    let out = Command::new("getent").args(["passwd", &uid]).output().ok()?;
    let line = String::from_utf8(out.stdout).ok()?;
    line.trim().split(':').nth(5).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A directory for ssh's master sockets, whose paths may be no longer than about 100
/// bytes: under /tmp, not the temporary directory, which on macOS is a long path.
fn socket_work_dir() -> tempfile::TempDir {
    tempfile::tempdir_in("/tmp").unwrap()
}

#[test]
fn rsync_through_the_master_connection() {
    if !have("ssh") || !have("ssh-keygen") || !rse::rsync::usable() {
        eprintln!("skipped: ssh, ssh-keygen or rsync 3.1 or newer not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let Some((_sshd, port)) = start_sshd(work.path(), &key) else {
        eprintln!("skipped: no sshd");
        return;
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &work.path().join("sockets"), Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    // The server's host key is new: trusted.
    ssh.set_prompter(Box::new(|question| {
        assert!(question.confirm, "only the host key is asked about: {question:?}");
        Some(SshAnswer { text: "yes".to_owned(), remember: false })
    }));
    let fs_name = format!(
        ":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',known_hosts_file='{}':",
        key.display(),
        work.path().join("known_hosts").display()
    );

    // rsync is found through the master connection, which this opens.
    assert_eq!(ssh.rsync_remote("/").unwrap(), None);
    let remote = ssh.rsync_remote(&fs_name).unwrap().expect("the server has rsync");
    assert_eq!(remote.host, format!("{user}@127.0.0.1"));
    assert_eq!(remote.root, "");
    assert!(remote.rsh.contains("ControlPath=") && remote.rsh.contains(&format!("-p {port}")));
    assert_eq!(ssh.rsync_remote(&fs_name).unwrap(), Some(remote.clone()), "asked once");
    assert_eq!(logins(work.path()), 1);

    let server = work.path().join("server");
    let local = work.path().join("local");
    fs::create_dir_all(server.join("tree/sub")).unwrap();
    fs::create_dir_all(local.join("tree/sub")).unwrap();
    fs::create_dir_all(local.join("down")).unwrap();
    fs::create_dir_all(server.join("up")).unwrap();
    fs::write(local.join("one file.txt"), "local file").unwrap();
    fs::write(local.join("tree/a"), vec![1u8; 300_000]).unwrap();
    fs::write(local.join("tree/sub/b's"), "b").unwrap();
    fs::write(server.join("notes.md"), "server notes").unwrap();
    fs::write(server.join("tree/c"), vec![2u8; 200_000]).unwrap();
    fs::write(server.join("tree/sub/d"), "d").unwrap();

    copies_both_ways(&remote, &local, &server);
    empty_files(&remote, &local, &server);
    stopped_transfers_pick_up_again(&remote, &local, &server);
    moves(&remote, &local, &server);
    relative_paths(&ssh, &fs_name, &remote, &local, &server);
    the_job_worker_chooses_rsync(&ssh, &fs_name, &local, &server);
    the_server_deletes_and_moves_what_is_on_it(&ssh, &fs_name, &server);
    assert_eq!(logins(work.path()), 1, "every transfer through the one login");
}

/// `len` bytes that do not repeat, so that rsync finds no part of a file in another.
/// A server that was down when first asked for is left to rclone's built-in ssh, until it
/// is tried again: then it is used through the system ssh, and with rsync.
#[test]
fn a_server_that_comes_up_is_used_with_rsync_once_tried_again() {
    if !have("ssh") || !have("ssh-keygen") || !rse::rsync::usable() {
        eprintln!("skipped: ssh, ssh-keygen or rsync 3.1 or newer not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let Some((sshd, port)) = start_sshd(work.path(), &key) else {
        eprintln!("skipped: no sshd");
        return;
    };
    drop(sshd);
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let sockets = work.path().join("sockets");
    let ssh = Arc::new(SystemSsh::new(Arc::new(Embedded::new()), &sockets, Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    ssh.set_prompter(Box::new(|_| Some(SshAnswer { text: "yes".to_owned(), remember: false })));
    let fs_name = format!(
        ":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',known_hosts_file='{}':",
        key.display(),
        work.path().join("known_hosts").display()
    );
    let engines = Engines::new(Some(ssh.clone()), EngineChoice::Auto, false);
    let (here, there) = (Location::local(work.path()), Location::new(&*fs_name, "/"));
    assert!(api::list(&*ssh, &there.fs_string(), "").is_err());
    assert_eq!(engines.between(&here, &there), Engine::Rclone);

    let _sshd = restart_sshd(work.path(), port);
    assert_eq!(engines.between(&here, &there), Engine::Rclone, "not asked again by itself");
    engines.reconnect(&there);
    assert_eq!(engines.between(&here, &there), Engine::Rsync);
    // A connection in use stays.
    engines.reconnect(&there);
    assert_eq!(engines.between(&here, &there), Engine::Rsync);
    assert_eq!(logins(work.path()), 1);
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

fn here(dir: &Path) -> Side {
    rse::rsync::local(&Location::local(dir))
}

fn there(remote: &RsyncRemote, dir: &Path) -> Side {
    remote.side(dir.to_str().unwrap())
}

/// Local to the server and back, a file and a directory each.
fn copies_both_ways(remote: &RsyncRemote, local: &Path, server: &Path) {
    for name in ["one file.txt", "tree"] {
        let (stats, result, _) = run(args(
            Op::Copy,
            &here(local),
            &there(remote, &server.join("up")),
            name,
            Options::default(),
        ));
        assert_eq!(result, Ok(()), "{name}");
        assert!(stats.bytes > 0);
    }
    assert_eq!(fs::read_to_string(server.join("up/one file.txt")).unwrap(), "local file");
    assert_eq!(tree(&server.join("up/tree")), tree(&local.join("tree")));
    for name in ["notes.md", "tree"] {
        let (_, result, _) = run(args(
            Op::Copy,
            &there(remote, server),
            &here(&local.join("down")),
            name,
            Options { checksum: true, ..Options::default() },
        ));
        assert_eq!(result, Ok(()), "{name}");
    }
    assert_eq!(fs::read_to_string(local.join("down/notes.md")).unwrap(), "server notes");
    assert_eq!(tree(&local.join("down/tree")), tree(&server.join("tree")));
}

/// An empty file, up and down: written, with nothing to send and nothing left over.
fn empty_files(remote: &RsyncRemote, local: &Path, server: &Path) {
    fs::write(local.join("empty up"), "").unwrap();
    fs::write(server.join("empty down"), "").unwrap();
    let up = args(
        Op::Copy,
        &here(local),
        &there(remote, &server.join("up")),
        "empty up",
        Options::default(),
    );
    let down = args(
        Op::Copy,
        &there(remote, server),
        &here(&local.join("down")),
        "empty down",
        Options::default(),
    );
    for (args, written, dir) in [
        (up, server.join("up/empty up"), server.join("up")),
        (down, local.join("down/empty down"), local.join("down")),
    ] {
        let (stats, result, _) = run(args);
        assert_eq!(result, Ok(()), "{}", written.display());
        assert_eq!((stats.bytes, stats.total_bytes, stats.errors), (0, 0, 0));
        assert_eq!(fs::read(&written).unwrap(), b"");
        assert!(!dir.join(PARTIAL_DIR).exists());
    }
}

/// A stopped upload leaves its partial file on the server, and the next run sends only the
/// rest; a stopped download, here.
fn stopped_transfers_pick_up_again(remote: &RsyncRemote, local: &Path, server: &Path) {
    let size = 8_000_000;
    let data = noise(usize::try_from(size).unwrap());
    fs::write(local.join("big"), &data).unwrap();
    let up =
        args(Op::Copy, &here(local), &there(remote, &server.join("up")), "big", Options::default());
    stop_after(slowly(up.clone(), 2000), 6_000_000);
    wait_for(&server.join("up").join(PARTIAL_DIR).join("big"), 5_000_000);
    assert!(!server.join("up/big").exists());
    let (_, result, wire) = run(up);
    assert_eq!(result, Ok(()));
    let (sent, _) = wire.unwrap();
    eprintln!("the upload picked up again sent {sent} bytes of {size}");
    assert!(sent < size / 2, "sent {sent} of {size}");
    assert_eq!(fs::read(server.join("up/big")).unwrap(), data);
    assert!(!server.join("up").join(PARTIAL_DIR).exists());

    let down = args(
        Op::Copy,
        &there(remote, &server.join("up")),
        &here(&local.join("down")),
        "big",
        Options::default(),
    );
    stop_after(slowly(down.clone(), 2000), 6_000_000);
    wait_for(&local.join("down").join(PARTIAL_DIR).join("big"), 5_000_000);
    let (_, result, wire) = run(down);
    assert_eq!(result, Ok(()));
    let (_, received) = wire.unwrap();
    eprintln!("the download picked up again received {received} bytes of {size}");
    assert!(received < size / 2, "received {received} of {size}");
    assert_eq!(fs::read(local.join("down/big")).unwrap(), data);
}

/// A move removes the source files and leaves their directories.
fn moves(remote: &RsyncRemote, local: &Path, server: &Path) {
    let want = tree(&local.join("tree"));
    let (_, result, _) = run(args(
        Op::Move,
        &here(local),
        &there(remote, &server.join("moved")),
        "tree",
        Options::default(),
    ));
    assert_eq!(result, Ok(()));
    assert_eq!(tree(&server.join("moved/tree")), want);
    assert!(tree(&local.join("tree")).is_empty(), "files moved");
    assert!(local.join("tree/sub").is_dir(), "directories left");
    let (_, result, _) =
        run(args(Op::Move, &there(remote, server), &here(local), "notes.md", Options::default()));
    assert_eq!(result, Ok(()));
    assert!(!server.join("notes.md").exists());
    assert_eq!(fs::read_to_string(local.join("notes.md")).unwrap(), "server notes");
}

/// A relative path is in the login directory, for rsync as for rclone.
fn relative_paths(
    ssh: &SystemSsh,
    fs_name: &str,
    remote: &RsyncRemote,
    local: &Path,
    server: &Path,
) {
    if let Some(home) = login_dir()
        && fs::canonicalize(&home).ok() == Some(home.clone())
    {
        let rel = relative(&home, &fs::canonicalize(server).unwrap());
        let (_, result, _) =
            run(args(Op::Copy, &remote.side(&rel), &here(local), "tree", Options::default()));
        assert_eq!(result, Ok(()));
        assert_eq!(tree(&local.join("tree")), tree(&server.join("tree")));
        if SFTP_SERVERS.iter().any(|s| Path::new(s).exists()) {
            let listed = api::list(ssh, &format!("{fs_name}{rel}/tree"), "").unwrap();
            let mut names: Vec<_> = listed.into_iter().map(|i| i.name).collect();
            names.sort();
            assert_eq!(names, ["c", "sub"]);
        }
    }
}

fn engines_between(ssh: &Arc<SystemSsh>, a: &Location, b: &Location) -> Engine {
    Engines::new(Some(ssh.clone()), EngineChoice::Auto, false).between(a, b)
}

/// The job worker copies to and from the server with rsync, and between two places on the
/// local disk with rclone, as `Engines` decides; `Engines::between` tells the same.
fn the_job_worker_chooses_rsync(ssh: &Arc<SystemSsh>, fs_name: &str, local: &Path, server: &Path) {
    let engines = Engines::new(Some(ssh.clone()), EngineChoice::Auto, false);
    let here = Location::local(local);
    let there = Location::new(fs_name, server.join("by-job").to_str().unwrap());
    fs::create_dir_all(server.join("by-job")).unwrap();
    assert_eq!(engines.between(&here, &there), Engine::Rsync);
    assert_eq!(engines.between(&there, &here), Engine::Rsync);
    assert_eq!(engines.between(&here, &Location::local(server)), Engine::Rclone);

    let (tx, rx) = unbounded();
    let exec = Exec::spawn_with(ssh.clone(), tx, 1, Duration::from_millis(50), engines);
    let transfer = Transfer {
        kind: OpKind::Copy,
        src_dir: here,
        name: "one file.txt".to_owned(),
        is_dir: false,
        dst_dir: Some(there),
        size: None,
        overwrite: true,
        keep_permissions: false,
    };
    let (method, params) = transfer.rc_call().unwrap();
    exec.submit(1, transfer, method, params);
    let deadline = Instant::now() + Duration::from_secs(30);
    let (mut engine, mut finished) = (None, None);
    while finished.is_none() && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::JobStarted { engine: e, resumable, .. }) => {
                assert!(resumable);
                engine = Some(e);
            }
            Ok(Event::Jobs(snaps)) => finished.clone_from(&snaps[0].finished),
            _ => {}
        }
    }
    exec.shutdown();
    assert_eq!((engine, finished), (Some(Engine::Rsync), Some(Ok(()))));
    assert_eq!(fs::read_to_string(server.join("by-job/one file.txt")).unwrap(), "local file");
}

/// A delete and a move inside the server are the server's own `rm` and `mv`, and a copy,
/// or a move onto what is there, its own rsync, which merges: all run through the master
/// connection, whatever the names, and no file leaves the server.
fn the_server_deletes_and_moves_what_is_on_it(ssh: &Arc<SystemSsh>, fs_name: &str, server: &Path) {
    let name = "it's a $HOME `tree` -rf";
    fs::create_dir_all(server.join("ops/old").join(name).join("deep")).unwrap();
    fs::write(server.join("ops/old").join(name).join("deep/file"), "x").unwrap();
    fs::create_dir_all(server.join("ops/new")).unwrap();
    let engines = Engines::new(Some(ssh.clone()), EngineChoice::Auto, false);
    let (tx, rx) = unbounded();
    let exec = Exec::spawn_with(ssh.clone(), tx, 1, Duration::from_millis(50), engines);
    let at = |dir: &str| Location::new(fs_name, server.join(dir).to_str().unwrap());
    assert_eq!(engines_between(ssh, &at("ops/old"), &at("ops/new")), Engine::Rsync);
    let finish = |id, transfer: Transfer, by: Engine| {
        let (method, params) = transfer.rc_call().unwrap();
        exec.submit(id, transfer, method, params);
        let deadline = Instant::now() + Duration::from_secs(30);
        let (mut engine, mut finished) = (None, None);
        while finished.is_none() && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::JobStarted { engine: e, .. }) => engine = Some(e),
                Ok(Event::Jobs(snaps)) => finished.clone_from(&snaps[0].finished),
                _ => {}
            }
        }
        assert_eq!((engine, finished), (Some(by), Some(Ok(()))));
    };
    let entry = |kind, dir: &str, dst: Option<&str>| Transfer {
        kind,
        src_dir: at(dir),
        name: name.to_owned(),
        is_dir: true,
        dst_dir: dst.map(at),
        size: None,
        overwrite: false,
        keep_permissions: false,
    };
    let (old, new) = (server.join("ops/old").join(name), server.join("ops/new").join(name));
    finish(1, entry(OpKind::Move, "ops/old", Some("ops/new")), Engine::Host);
    assert!(new.join("deep/file").exists());
    assert!(!old.exists());
    finish(3, entry(OpKind::Copy, "ops/new", Some("ops/old")), Engine::Rsync);
    assert_eq!(fs::read_to_string(old.join("deep/file")).unwrap(), "x");
    assert!(new.join("deep/file").exists());
    assert_eq!(fs::read_dir(server.join("ops/old")).unwrap().count(), 1, "only the copy");
    // Onto what is there, merging: what differs is replaced, what only the target has stays.
    fs::write(new.join("deep/file"), "changed here").unwrap();
    fs::write(new.join("deep/added"), "new").unwrap();
    fs::write(old.join("only in the target"), "kept").unwrap();
    let onto = |kind| Transfer { overwrite: true, ..entry(kind, "ops/new", Some("ops/old")) };
    finish(4, onto(OpKind::Copy), Engine::Rsync);
    assert_eq!(fs::read_to_string(old.join("deep/file")).unwrap(), "changed here");
    assert_eq!(fs::read_to_string(old.join("deep/added")).unwrap(), "new");
    assert_eq!(fs::read_to_string(old.join("only in the target")).unwrap(), "kept");
    assert!(new.join("deep/added").exists(), "a copy leaves the source");
    // A move onto it takes the source away, directories too.
    fs::write(new.join("deep/moved"), "last").unwrap();
    finish(5, onto(OpKind::Move), Engine::Rsync);
    assert_eq!(fs::read_to_string(old.join("deep/moved")).unwrap(), "last");
    assert_eq!(fs::read_to_string(old.join("only in the target")).unwrap(), "kept");
    // The moved directory itself, emptied, is left to the caller, as after rclone's move.
    assert_eq!(fs::read_dir(&new).unwrap().count(), 0, "moved away");
    fs::remove_dir(&new).unwrap();
    fs::rename(&old, &new).unwrap();
    finish(2, entry(OpKind::Delete, "ops/new", None), Engine::Host);
    assert!(!server.join("ops/new").join(name).exists());
    assert!(server.join("ops/new").exists() && server.join("ops/old").exists());
    exec.shutdown();
}

/// A server that lets the account in for sftp only runs no command, so it has no `rm` to
/// ask for: what is deleted there is removed over sftp by rse itself, through the master
/// connection, and rclone is asked for none of it.
#[test]
fn a_tree_on_a_server_without_a_shell_is_removed_over_sftp() {
    if !have("ssh") || !have("ssh-keygen") {
        eprintln!("skipped: ssh or ssh-keygen not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let sftp_only = "ForceCommand internal-sftp\n";
    let Some((_sshd, port)) = start_sshd_with(work.path(), &key, sftp_only) else {
        eprintln!("skipped: no sshd");
        return;
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &work.path().join("sockets"), Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    ssh.set_prompter(Box::new(|question| {
        assert!(question.confirm, "only the host key is asked about: {question:?}");
        Some(SshAnswer { text: "yes".to_owned(), remember: false })
    }));
    let fs_name = format!(
        ":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',known_hosts_file='{}':",
        key.display(),
        work.path().join("known_hosts").display()
    );

    let server = work.path().join("server");
    let name = "it's a $HOME `tree` -rf";
    let tree = server.join(name);
    for d in 0..5 {
        let dir = tree.join(format!("dir {d}/deep"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..120 {
            fs::write(dir.join(format!("file {f}")), "x").unwrap();
        }
    }
    fs::write(server.join("kept"), "x").unwrap();
    std::os::unix::fs::symlink(server.join("kept"), tree.join("link")).unwrap();

    let engines = Engines::new(Some(ssh.clone()), EngineChoice::Auto, false);
    let (tx, rx) = unbounded();
    let exec = Exec::spawn_with(ssh.clone(), tx, 1, Duration::from_millis(50), engines);
    let transfer = Transfer {
        kind: OpKind::Delete,
        src_dir: Location::new(&fs_name, server.to_str().unwrap()),
        name: name.to_owned(),
        is_dir: true,
        dst_dir: None,
        size: None,
        overwrite: false,
        keep_permissions: false,
    };
    let (method, params) = transfer.rc_call().unwrap();
    exec.submit(1, transfer, method, params);
    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut engine, mut finished, mut removed) = (None, None, 0);
    while finished.is_none() && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::JobStarted { engine: e, .. }) => engine = Some(e),
            Ok(Event::Jobs(snaps)) => {
                removed = removed.max(snaps[0].stats.transfers);
                finished.clone_from(&snaps[0].finished);
            }
            _ => {}
        }
    }
    exec.shutdown();
    assert_eq!((engine, finished), (Some(Engine::Sftp), Some(Ok(()))));
    // 5 × (120 files + 2 directories), the link and the tree itself.
    assert_eq!(removed, 5 * 122 + 2);
    assert!(fs::symlink_metadata(&tree).is_err(), "the tree is gone");
    assert!(server.join("kept").exists(), "what the link led to stays");
    assert_eq!(logins(work.path()), 1, "through the one login");
}

/// A remote whose key is in rclone.conf itself (`key_pem`) logs in through the system
/// ssh, with the key put into a private ssh-agent from memory: never into a file. A key
/// with a passphrase is asked about as a key file's is.
#[test]
fn an_inline_key_logs_in_through_a_private_agent() {
    if !have("ssh") || !have("ssh-keygen") || !have("ssh-agent") || !have("ssh-add") {
        eprintln!("skipped: ssh, ssh-keygen, ssh-agent or ssh-add not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let Some((_sshd, port)) = start_sshd(work.path(), &key) else {
        eprintln!("skipped: no sshd");
        return;
    };
    // The same key, with a passphrase, as a second copy.
    let locked = work.path().join("id_locked");
    fs::copy(&key, &locked).unwrap();
    let changed = Command::new("ssh-keygen")
        .args(["-q", "-p", "-P", "", "-N", "phrase", "-f"])
        .arg(&locked)
        .output()
        .unwrap();
    assert!(changed.status.success(), "{}", String::from_utf8_lossy(&changed.stderr));
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let sockets = work.path().join("sockets");
    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &sockets, Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    ssh.set_prompter(Box::new(move |question| {
        seen.lock().unwrap().push(question.prompt.clone());
        let text = if question.confirm { "yes" } else { "phrase" };
        Some(SshAnswer { text: text.to_owned(), remember: false })
    }));
    let server = work.path().join("server");
    fs::create_dir_all(server.join("in")).unwrap();
    fs::write(server.join("in/file"), "x").unwrap();
    // As rclone keeps it: the key's line breaks as \n, in quotes.
    let inline = |file: &Path, port_name: &str| {
        let pem = fs::read_to_string(file).unwrap().replace('\n', "\\n");
        format!(
            ":sftp,host=127.0.0.1,port={port},user={user},known_hosts_file='{}',key_pem='{pem}',\
             shell_type=unix,description={port_name}:",
            work.path().join("known_hosts").display()
        )
    };
    for (file, name) in [(&key, "plain"), (&locked, "locked")] {
        let fs_name = inline(file, name);
        assert!(ssh.shell(&fs_name).unwrap().is_some(), "{name}: through the system ssh");
        let listed = api::list(&*ssh, &format!("{fs_name}{}", server.display()), "").unwrap();
        assert_eq!(listed.into_iter().map(|i| i.name).collect::<Vec<_>>(), ["in"], "{name}");
    }
    let prompts = asked.lock().unwrap().clone();
    let passphrases = prompts.iter().filter(|p| p.contains("(stdin)")).count();
    assert_eq!(passphrases, 1, "only the locked key's passphrase is asked for: {prompts:?}");
    // The agents' sockets and public keys are there; no file holds a private key.
    let names: Vec<String> = fs::read_dir(&sockets)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.iter().filter(|n| n.starts_with("agent-")).count(), 4, "{names:?}");
    for entry in fs::read_dir(&sockets).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let text = fs::read(&path).unwrap();
            assert!(!String::from_utf8_lossy(&text).contains("PRIVATE KEY"), "{}", path.display());
        }
    }
    assert_eq!(logins(work.path()), 2, "one login for each remote");
}

/// A remote that pins its host keys (`host_keys`, `pin_host_key`) is reached through the
/// system ssh, which checks the server against those keys alone: a pinned key lets it in
/// without a question, another is refused rather than fallen back from, and on first use
/// the user is asked, as about any new server.
#[test]
fn pinned_host_keys_are_checked_by_the_system_ssh() {
    if !have("ssh") || !have("ssh-keygen") {
        eprintln!("skipped: ssh or ssh-keygen not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let Some((_sshd, port)) = start_sshd(work.path(), &key) else {
        eprintln!("skipped: no sshd");
        return;
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &work.path().join("sockets"), Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    ssh.set_prompter(Box::new(move |question| {
        seen.lock().unwrap().push((question.confirm, question.prompt.clone()));
        Some(SshAnswer { text: "yes".to_owned(), remember: false })
    }));
    let pub_key = |file: &Path| {
        let text = fs::read_to_string(file).unwrap();
        text.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
    };
    let server_key = pub_key(&work.path().join("host_key.pub"));
    let other_dir = work.path().join("other");
    fs::create_dir(&other_dir).unwrap();
    let other_key = pub_key(&keygen(&other_dir).with_extension("pub"));
    let remote = |more: &str| {
        format!(":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',{more}:", key.display())
    };
    let server = work.path().join("server");
    fs::create_dir_all(server.join("in")).unwrap();
    let lists = |fs_name: &str| {
        let listed = api::list(&*ssh, &format!("{fs_name}{}", server.display()), "").unwrap();
        listed.into_iter().map(|i| i.name).collect::<Vec<_>>()
    };

    let right = remote(&format!("host_keys='{server_key}'"));
    assert!(ssh.shell(&right).unwrap().is_some(), "through the system ssh");
    assert_eq!(lists(&right), ["in"]);
    assert!(asked.lock().unwrap().is_empty(), "a pinned key is asked about by no one");

    let wrong = remote(&format!("host_keys='{other_key}'"));
    let refused = ssh.shell(&wrong).unwrap_err();
    assert!(refused.message.to_lowercase().contains("host key"), "{}", refused.message);
    assert!(asked.lock().unwrap().is_empty());

    let first_use = remote("pin_host_key=true");
    assert!(ssh.shell(&first_use).unwrap().is_some());
    assert_eq!(lists(&first_use), ["in"]);
    let questions = asked.lock().unwrap().clone();
    assert_eq!(questions.len(), 1, "{questions:?}");
    assert!(questions[0].0 && questions[0].1.contains("SHA256:"), "{questions:?}");
    assert_eq!(logins(work.path()), 2, "the refused server was never logged in to");
}

/// A remote with its certificate in rclone.conf itself (`pubkey`) logs in through the
/// system ssh, with the certificate given to ssh in a file of the session's: with a key
/// file, and with an inline key in a private agent.
#[test]
fn an_inline_certificate_logs_in_through_the_system_ssh() {
    if !have("ssh") || !have("ssh-keygen") || !have("ssh-agent") || !have("ssh-add") {
        eprintln!("skipped: ssh, ssh-keygen, ssh-agent or ssh-add not installed");
        return;
    }
    let work = socket_work_dir();
    // The server trusts the certificate authority's signature, and no key of its own.
    let ca_dir = work.path().join("ca");
    let holder_dir = work.path().join("holder");
    fs::create_dir(&ca_dir).unwrap();
    fs::create_dir(&holder_dir).unwrap();
    let ca = keygen(&ca_dir);
    let unrelated = keygen(work.path());
    let trust = format!("TrustedUserCAKeys {}.pub\n", ca.display());
    let Some((_sshd, port)) = start_sshd_with(work.path(), &unrelated, &trust) else {
        eprintln!("skipped: no sshd");
        return;
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let key = keygen(&holder_dir);
    let signed = Command::new("ssh-keygen")
        .args(["-q", "-s"])
        .arg(&ca)
        .args(["-I", "rse test", "-n", &user])
        .arg(key.with_extension("pub"))
        .output()
        .unwrap();
    assert!(signed.status.success(), "{}", String::from_utf8_lossy(&signed.stderr));
    // Not beside the key, where ssh would find it by itself.
    let cert_file = holder_dir.join("id_test-cert.pub");
    let cert = fs::read_to_string(&cert_file).unwrap().trim().to_owned();
    fs::remove_file(&cert_file).unwrap();

    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &work.path().join("sockets"), Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    ssh.set_prompter(Box::new(|question| {
        assert!(question.confirm, "only the host key is asked about: {question:?}");
        Some(SshAnswer { text: "yes".to_owned(), remember: false })
    }));
    let server = work.path().join("server");
    fs::create_dir_all(server.join("in")).unwrap();
    let known = work.path().join("known_hosts");
    let remote = |more: &str| {
        format!(
            ":sftp,host=127.0.0.1,port={port},user={user},known_hosts_file='{}',pubkey='{cert}',{more}:",
            known.display()
        )
    };
    let pem = fs::read_to_string(&key).unwrap().replace('\n', "\\n");
    for (fs_name, how) in [
        (remote(&format!("key_file='{}'", key.display())), "key file"),
        (remote(&format!("key_pem='{pem}'")), "inline key"),
    ] {
        assert!(ssh.shell(&fs_name).unwrap().is_some(), "{how}: through the system ssh");
        let listed = api::list(&*ssh, &format!("{fs_name}{}", server.display()), "").unwrap();
        assert_eq!(listed.into_iter().map(|i| i.name).collect::<Vec<_>>(), ["in"], "{how}");
    }
    assert_eq!(logins(work.path()), 2);
    // What is no certificate stays with rclone's built-in ssh.
    let not_a_cert = format!(
        ":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',pubkey='ssh-ed25519 AAAA':",
        key.display()
    );
    assert_eq!(ssh.shell(&not_a_cert).unwrap(), None);
}

/// Runs a transfer between two servers to its end, as [`run`] runs rsync here.
fn run_relay(commands: &[(Vec<String>, String); 2]) -> (Result<(), String>, Option<(u64, u64)>) {
    let [first, other] = commands;
    let mut running = Running::spawn_relay((&first.0, &first.1), (&other.0, &other.1)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let (_, Some(result)) = running.poll() {
            return (result.map_err(rse::rsync::said), running.wire());
        }
        assert!(Instant::now() < deadline, "rsync did not finish");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The commands of a transfer of `name` from `src` on the server `from` reaches to `dst`
/// on the one `to` reaches, started by the rsync `relay` names, going at `kbps` KB/s if
/// given.
fn relay_commands(
    relay: rse::rsync::Relay,
    (from, src): (&[String], &Path),
    (to, dst): (&[String], &Path),
    name: &str,
    kbps: Option<u32>,
) -> [(Vec<String>, String); 2] {
    use rse::rsync::{Relay, relay_args, server_args, show_handed_args};
    let (src, dst) = (src.to_str().unwrap(), dst.to_str().unwrap());
    let (first, other, path) = match relay {
        Relay::Push => (from, to, format!("{dst}/")),
        Relay::Pull => (to, from, format!("{src}/{name}")),
    };
    let hosts = rse::hostops::Hosts::default();
    let handed = hosts.handed(first, &show_handed_args(Op::Copy, relay, Options::default()));
    let mut server = server_args(&handed, Op::Copy, relay, Options::default(), &path)
        .unwrap_or_else(|| panic!("rsync handed its remote shell {handed:?}"));
    let mut args = relay_args(Op::Copy, relay, src, dst, name, Options::default());
    if let Some(kbps) = kbps {
        // The side that sends is the one that can go slowly.
        args = slowly(args, kbps);
        let at = server.len() - 2;
        server.insert(at, format!("--bwlimit={kbps}").into());
    }
    [
        (first.to_vec(), rse::hostops::relay_command(&args)),
        (other.to_vec(), rse::hostops::relayed_command(&server)),
    ]
}

/// Either server's rsync starts the transfer of a file from `src` on one server to `dst`
/// on the other; stopped, it keeps the file under way where it is received, and the next
/// run sends what that lacks.
fn stopped_relays_pick_up_again(
    (run_a, src): (&[String], &Path),
    (run_b, dst): (&[String], &Path),
) {
    let size = 8_000_000;
    let data = noise(usize::try_from(size).unwrap());
    for (relay, file) in [(rse::rsync::Relay::Push, "pushed"), (rse::rsync::Relay::Pull, "pulled")]
    {
        fs::write(src.join(file), &data).unwrap();
        let commands = |kbps| relay_commands(relay, (run_a, src), (run_b, dst), file, kbps);
        let [first, other] = commands(Some(2000));
        let mut running = Running::spawn_relay((&first.0, &first.1), (&other.0, &other.1)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (stats, result) = running.poll();
            assert!(result.is_none(), "finished before it was stopped: {result:?}");
            if stats.bytes >= 6_000_000 {
                break;
            }
            assert!(Instant::now() < deadline, "no progress: {stats:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        running.stop();
        let (_, result) = running.poll();
        assert_eq!(result, Some(Err(rse::hostops::Failure::Stopped)));
        wait_for(&dst.join(PARTIAL_DIR).join(file), 5_000_000);
        assert!(!dst.join(file).exists());
        let (result, wire) = run_relay(&commands(None));
        assert_eq!(result, Ok(()));
        let (sent, received) = wire.unwrap();
        eprintln!("{relay:?} picked up again: sent {sent}, received {received} of {size}");
        assert!(sent.min(received) < size / 2 && sent.max(received) < size / 2);
        assert_eq!(fs::read(dst.join(file)).unwrap(), data);
    }
}

/// Between two servers the rsync of one talks to the rsync of the other through this
/// machine: whatever the names, either of them starting, through the one login each
/// server has, and a stopped transfer picks up again.
#[test]
fn rsync_between_two_servers() {
    if !have("ssh") || !have("ssh-keygen") || !rse::rsync::usable() {
        eprintln!("skipped: ssh, ssh-keygen or rsync 3.1 or newer not installed");
        return;
    }
    let work = socket_work_dir();
    let key = keygen(work.path());
    let (a, b) = (work.path().join("a"), work.path().join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let (Some((_sshd_a, port_a)), Some((_sshd_b, port_b))) =
        (start_sshd(&a, &key), start_sshd(&b, &key))
    else {
        eprintln!("skipped: no sshd");
        return;
    };
    let user = std::env::var("USER").unwrap_or_else(|_| "root".to_owned());
    let embedded: Arc<dyn Backend> = Arc::new(Embedded::new());
    let askpass = PathBuf::from(env!("CARGO_BIN_EXE_rse"));
    let ssh = Arc::new(SystemSsh::new(embedded, &work.path().join("sockets"), Some(askpass)));
    let _close = CloseMasters(ssh.clone());
    ssh.set_prompter(Box::new(|question| {
        assert!(question.confirm, "only the host keys are asked about: {question:?}");
        Some(SshAnswer { text: "yes".to_owned(), remember: false })
    }));
    let fs_of = |port: u16| {
        format!(
            ":sftp,host=127.0.0.1,port={port},user={user},key_file='{}',known_hosts_file='{}':",
            key.display(),
            work.path().join("known_hosts").display()
        )
    };
    let (fs_a, fs_b) = (fs_of(port_a), fs_of(port_b));
    let at_a = |dir: &str| Location::new(fs_a.as_str(), a.join(dir).to_str().unwrap());
    let at_b = |dir: &str| Location::new(fs_b.as_str(), b.join(dir).to_str().unwrap());

    let name = "it's a $HOME `tree` -rf";
    fs::create_dir_all(a.join("src").join(name).join("deep/empty")).unwrap();
    fs::write(a.join("src").join(name).join("deep/file"), "x").unwrap();
    fs::write(a.join("src").join(name).join("-n"), vec![3u8; 300_000]).unwrap();
    std::os::unix::fs::symlink("deep/file", a.join("src").join(name).join("link")).unwrap();
    fs::create_dir_all(b.join("dst")).unwrap();
    fs::create_dir_all(b.join("back")).unwrap();
    fs::create_dir_all(a.join("back")).unwrap();

    let engines = Engines::new(Some(ssh.clone()), EngineChoice::Auto, false);
    assert_eq!(engines.between(&at_a("src"), &at_b("dst")), Engine::Rsync);
    assert_eq!(engines_between(&ssh, &at_b("dst"), &at_a("src")), Engine::Rsync);
    let rclone = Engines::new(Some(ssh.clone()), EngineChoice::Rclone, false);
    assert_eq!(rclone.between(&at_a("src"), &at_b("dst")), Engine::Rclone);

    let (tx, rx) = unbounded();
    let exec = Exec::spawn_with(ssh.clone(), tx, 1, Duration::from_millis(50), engines);
    let finish = |id, transfer: Transfer| {
        let (method, params) = transfer.rc_call().unwrap();
        exec.submit(id, transfer, method, params);
        let deadline = Instant::now() + Duration::from_secs(30);
        let (mut engine, mut finished) = (None, None);
        while finished.is_none() && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::JobStarted { engine: e, resumable, .. }) => {
                    assert!(resumable);
                    engine = Some(e);
                }
                Ok(Event::Jobs(snaps)) => finished.clone_from(&snaps[0].finished),
                _ => {}
            }
        }
        assert_eq!((engine, finished), (Some(Engine::Rsync), Some(Ok(()))));
    };
    let entry = |kind, src_dir: Location, dst_dir: Location| Transfer {
        kind,
        src_dir,
        name: name.to_owned(),
        is_dir: true,
        dst_dir: Some(dst_dir),
        size: None,
        overwrite: false,
        keep_permissions: false,
    };
    finish(1, entry(OpKind::Copy, at_a("src"), at_b("dst")));
    let (src, dst) = (a.join("src").join(name), b.join("dst").join(name));
    assert_eq!(tree(&dst), tree(&src));
    assert!(dst.join("deep/empty").is_dir());
    assert_eq!(fs::read_link(dst.join("link")).unwrap(), Path::new("deep/file"));
    // A move takes the source away, directories too, all but the moved one itself.
    finish(2, entry(OpKind::Move, at_b("dst"), at_a("back")));
    assert_eq!(tree(&a.join("back").join(name)), tree(&src));
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 0, "moved away");
    exec.shutdown();

    let run_on = |fs: &str| ssh.shell(fs).unwrap().unwrap().run;
    let (run_a, run_b) = (run_on(&fs_a), run_on(&fs_b));
    stopped_relays_pick_up_again((&run_a, &a.join("src")), (&run_b, &b.join("back")));
    // The local disk takes a server's place the same way, for a server whose rsync does
    // not take the options the local one would pass on.
    let sh = ["/bin/sh".to_owned(), "-c".to_owned()];
    fs::create_dir_all(b.join("from here")).unwrap();
    stopped_relays_pick_up_again((&sh, &a.join("src")), (&run_b, &b.join("from here")));
    handed_never_runs_as_it_is(&run_a);
    assert_eq!((logins(&a), logins(&b)), (1, 1), "every transfer through the one login each");
}

/// What the first rsync, on the server `run` reaches, would have the other run is never
/// run as it is.
fn handed_never_runs_as_it_is(run: &[String]) {
    let handed = rse::hostops::Hosts::default().handed(
        run,
        &rse::rsync::show_handed_args(Op::Copy, rse::rsync::Relay::Push, Options::default()),
    );
    let mut more = handed.clone();
    more.insert(3, "--remove-source-files".to_owned());
    for handed in [more, handed[1..].to_vec()] {
        let args = rse::rsync::server_args(
            &handed,
            Op::Copy,
            rse::rsync::Relay::Push,
            Options::default(),
            "x",
        );
        assert_eq!(args, None, "{handed:?}");
    }
}
