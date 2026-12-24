//! librse's own copies read through a stock rclone (`rclone rcd --rc-serve`), started here
//! for the tests. Skipped without an `rclone` on the `PATH`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::manual_assert_eq)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use librse::Failure;
use librse::rclone::{Backend, Http};
use librse::resume::copy::{Request, Running};
use serde_json::json;

const MIB: usize = 1 << 20;

/// An rcd of its own, on a free port of this machine, stopped when dropped.
struct Rcd {
    process: Child,
    url: String,
}

impl Rcd {
    fn start(options: &[&str]) -> Option<Self> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&path).any(|dir| dir.join("rclone").is_file()) {
            eprintln!("skipped: no rclone");
            return None;
        }
        let mut process = Command::new("rclone")
            .args(["rcd", "--rc-addr", "127.0.0.1:0", "--rc-user", "me", "--rc-pass", "secret"])
            .args(["--config", "/dev/null"])
            .args(options)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // It says where it listens.
        let mut said = BufReader::new(process.stderr.take().unwrap());
        let url = loop {
            let mut line = String::new();
            assert!(said.read_line(&mut line).unwrap() > 0, "rclone rcd ended");
            if let Some(at) = line.find("http://") {
                break line[at..].trim_end().trim_end_matches('/').to_owned();
            }
        };
        std::thread::spawn(move || std::io::copy(&mut said, &mut std::io::sink()));
        Some(Self { process, url })
    }

    fn backend(&self) -> Arc<dyn Backend> {
        Arc::new(Http::new(&self.url, Some("me"), Some("secret")).unwrap())
    }
}

impl Drop for Rcd {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn data(size: usize) -> Vec<u8> {
    let mut x = 1u64;
    let mut out = Vec::with_capacity(size + 8);
    while out.len() < size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(size);
    out
}

fn finish(mut run: Running) -> (i64, Result<(), Failure>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let (stats, Some(end)) = run.poll() {
            return (stats.bytes, end);
        }
        assert!(Instant::now() < deadline, "the copy did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_stock_rclone_reads_for_copies_that_resume() {
    let Some(rcd) = Rcd::start(&["--rc-serve"]) else { return };
    let b = rcd.backend();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(src.join("d/empty dir")).unwrap();
    let content = data(16 * MIB);
    fs::write(src.join("big"), &content).unwrap();
    fs::write(src.join("d/empty"), b"").unwrap();
    fs::write(src.join("d/a 100%?#[x]\nü"), b"odd").unwrap();
    // A copy to a disk that is not cloned to, and to an sftp server that a script stands
    // for, where OpenSSH's is here.
    let mut targets = vec![(tmp.path().join("disk"), ":local,no_clone=true:".to_owned(), 0)];
    let server = "/usr/lib/openssh/sftp-server";
    if Path::new(server).exists() {
        let fs = format!(":sftp,ssh='sh -c',server_command={server}:");
        targets.push((tmp.path().join("server"), fs, 2 * MIB));
    }
    // Not files of this machine to librse, which would read them itself.
    let from = format!(":alias,remote='{}':", src.display());
    for (dir, fs, slack) in targets {
        let dst = format!("{fs}{}", text(&dir));
        let req = || {
            let req = Request::new(&*b, &from, &dst).expect("a target that is appended to");
            Request { is_dir: true, ..req }
        };
        b.rpc("core/bwlimit", json!({ "rate": "20M" })).unwrap();
        let mut run = Running::spawn(b.clone(), req()).unwrap();
        while run.poll().0.bytes < 5 << 20 {
            std::thread::sleep(Duration::from_millis(5));
        }
        run.terminate();
        let begun = Instant::now();
        assert_eq!(finish(run).1, Err(Failure::Stopped));
        assert!(begun.elapsed() < Duration::from_secs(5));
        b.rpc("core/bwlimit", json!({ "rate": "off" })).unwrap();
        let left = fs::read(dir.join("big.rse-partial")).unwrap();
        assert!(left.len() >= 4 * MIB && left[..] == content[..left.len()]);

        let (sent, end) = finish(Running::spawn(b.clone(), req()).unwrap());
        assert_eq!(end, Ok(()));
        assert!(usize::try_from(sent).unwrap() <= content.len() - left.len() + slack + 3);
        assert!(fs::read(dir.join("big")).unwrap() == content);
        assert_eq!(fs::read(dir.join("d/empty")).unwrap(), b"");
        assert!(dir.join("d/empty dir").is_dir());
        // On the server a newline is rclone's symbol for one.
        let name = if slack == 0 { "d/a 100%?#[x]\nü" } else { "d/a 100%?#[x]\u{240A}ü" };
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"odd");
    }
}

/// A large file comes in parts over several connections. Stopped, it is kept up to where
/// it is whole, and goes on from there.
#[test]
fn a_large_file_is_read_over_several_connections_and_resumed() {
    let Some(rcd) = Rcd::start(&["--rc-serve", "--multi-thread-cutoff", "20M"]) else { return };
    let b = rcd.backend();
    let tmp = tempfile::tempdir().unwrap();
    let content = data(70 * MIB + 9);
    fs::create_dir(tmp.path().join("src")).unwrap();
    fs::write(tmp.path().join("src/big"), &content).unwrap();
    let from = format!(":alias,remote='{}':", tmp.path().join("src").display());
    let to = format!(":local,no_clone=true:{}", text(&tmp.path().join("disk")));
    let req = || {
        let req = Request::new(&*b, &from, &to).expect("a target that is appended to");
        Request { is_dir: true, ..req }
    };
    b.rpc("core/bwlimit", json!({ "rate": "40M" })).unwrap();
    let mut run = Running::spawn(b.clone(), req()).unwrap();
    while run.poll().0.bytes < 24 << 20 {
        std::thread::sleep(Duration::from_millis(5));
    }
    run.terminate();
    assert_eq!(finish(run).1, Err(Failure::Stopped));
    b.rpc("core/bwlimit", json!({ "rate": "off" })).unwrap();
    let left = fs::read(tmp.path().join("disk/big.rse-partial")).unwrap();
    assert!(!left.is_empty() && left[..] == content[..left.len()]);

    let (sent, end) = finish(Running::spawn(b.clone(), req()).unwrap());
    assert_eq!(end, Ok(()));
    assert_eq!(usize::try_from(sent).unwrap(), content.len() - left.len());
    assert!(fs::read(tmp.path().join("disk/big")).unwrap() == content);
}

/// Without `--rc-serve` the rcd gives no file to read: the copy is rclone's own.
#[test]
fn an_rcd_that_serves_no_files_is_not_read_from() {
    let Some(rcd) = Rcd::start(&[]) else { return };
    assert!(Request::new(&*rcd.backend(), "/", "/tmp").is_none());
}
