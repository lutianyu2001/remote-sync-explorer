//! The rclone installed on this machine, started by librse: how it starts and ends, with
//! scripts standing for it, and librse's own copies read through it. The tests that need
//! rclone itself are skipped without one on the `PATH`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::manual_assert_eq)]

mod program;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use librse::Failure;
use librse::rclone::{Backend, NoRclone, Rcd};
use librse::resume::copy::{Request, Running};
use serde_json::json;

const MIB: usize = 1 << 20;

/// The rclone on the `PATH`, started for a test; `None` where there is none.
fn started(options: &[&str]) -> Option<Rcd> {
    // No remotes, whatever this machine's are.
    match Rcd::start(&[&["--config", "/dev/null"], options].concat()) {
        Err(NoRclone::NotInstalled) => {
            eprintln!("skipped: no rclone");
            None
        }
        rcd => Some(rcd.unwrap()),
    }
}

/// Writes a config whose remote `src:` is the directory `src` of `dir`: not files of this
/// machine to librse, which would read them itself.
fn config(dir: &Path) -> String {
    let file = dir.join("rclone.conf");
    fs::write(&file, format!("[src]\ntype = alias\nremote = {}\n", dir.join("src").display()))
        .unwrap();
    text(&file).to_owned()
}

/// A program that stands for rclone, doing what `script` says.
fn stand_in(dir: &Path, script: &str) -> PathBuf {
    let program = dir.join("rclone");
    program::write(&program, &format!("#!/bin/sh\n{script}\n"));
    program
}

/// Answers one call with `version` as rclone's, and tells how it was asked.
fn one_answer(version: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let asked = std::thread::spawn(move || {
        let (mut call, _) = server.accept().unwrap();
        let mut head = String::new();
        let mut lines = BufReader::new(call.try_clone().unwrap());
        while !head.ends_with("\r\n\r\n") {
            assert!(lines.read_line(&mut head).unwrap() > 0);
        }
        // The call's body is read too: a connection closed with data unread is reset, and
        // the reset can reach the caller before it has read the answer.
        let length = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, length)| length.trim().parse().unwrap());
        lines.read_exact(&mut vec![0; length]).unwrap();
        let body = json!({ "version": version }).to_string();
        write!(call, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        head
    });
    (port, asked)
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
    let tmp = tempfile::tempdir().unwrap();
    let Some(rcd) = started(&["--config", &config(tmp.path())]) else { return };
    let b: Arc<dyn Backend> = Arc::new(rcd);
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
    for (dir, fs, slack) in targets {
        let dst = format!("{fs}{}", text(&dir));
        let req = || {
            let req = Request::new(&*b, "src:", &dst).expect("a target that is appended to");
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
        // rclone finds the file under the name it has at the source.
        let listed = b.rpc("operations/list", json!({ "fs": dst, "remote": "d" })).unwrap();
        let names: Vec<_> = listed["list"].as_array().unwrap().iter().map(|f| &f["Name"]).collect();
        assert!(names.contains(&&json!("a 100%?#[x]\u{240A}ü")), "{names:?}");
    }
}

/// A large file comes in parts over several connections. Stopped, it is kept up to where
/// it is whole, and goes on from there.
#[test]
fn a_large_file_is_read_over_several_connections_and_resumed() {
    let tmp = tempfile::tempdir().unwrap();
    let options = ["--config", &config(tmp.path()), "--multi-thread-cutoff", "20M"];
    let Some(rcd) = started(&options) else { return };
    let b: Arc<dyn Backend> = Arc::new(rcd);
    let content = data(70 * MIB + 9);
    fs::create_dir(tmp.path().join("src")).unwrap();
    fs::write(tmp.path().join("src/big"), &content).unwrap();
    let to = format!(":local,no_clone=true:{}", text(&tmp.path().join("disk")));
    let req = || {
        let req = Request::new(&*b, "src:", &to).expect("a target that is appended to");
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

/// A remote that is not in the config is read only through an rclone that serves it.
#[test]
fn what_rclone_refuses_to_serve_is_not_read() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("src")).unwrap();
    fs::write(tmp.path().join("src/file"), b"text").unwrap();
    let Some(rcd) = started(&["--config", &config(tmp.path())]) else { return };
    let opens = |fs: &str| rcd.open(fs, "file", 0, None, "").is_ok();
    let dir = tmp.path().join("src");
    assert!(rcd.reads("src:") && opens("src:"));
    assert!(rcd.reads(text(&dir)) && opens(text(&dir)));
    for fs in [format!(":alias,remote='{}':", dir.display()), "src,description=x:".to_owned()] {
        assert_eq!(rcd.reads(&fs), opens(&fs), "{fs}");
    }
}

/// Without `--rc-serve` the rcd gives no file to read: the copy is rclone's own.
#[test]
fn an_rcd_that_serves_no_files_is_not_read_from() {
    let Some(rcd) = started(&["--rc-serve=false"]) else { return };
    assert!(Request::new(&rcd, "/", "/tmp").is_none());
}

/// It has the password librse made, which its command line does not show, and is gone once
/// dropped.
#[test]
fn it_is_started_with_a_password_and_stopped_when_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let (port, asked) = one_answer("v1.75.2");
    let told = tmp.path().join("told");
    let script = format!(
        "echo \"$$ $RCLONE_RC_USER $RCLONE_RC_PASS $*\" >'{}'\n\
         echo '2026/01/01 NOTICE: Serving remote control on http://127.0.0.1:{port}/' >&2\n\
         exec sleep 60",
        text(&told)
    );
    let rcd = Rcd::start_program(&stand_in(tmp.path(), &script), &["--extra"]).unwrap();
    let told = fs::read_to_string(told).unwrap();
    let [pid, user, password, args] = told.trim().splitn(4, ' ').collect::<Vec<_>>()[..] else {
        panic!("{told}");
    };
    assert_eq!((user, password.len()), ("librse", 64));
    assert!(args.starts_with("rcd --rc-addr 127.0.0.1:0 ") && args.ends_with(" --extra"), "{args}");
    assert!(!args.contains(password));
    assert!(asked.join().unwrap().to_ascii_lowercase().contains("authorization: basic "));

    let runs = || Command::new("kill").args(["-0", pid]).output().unwrap().status.success();
    assert!(runs());
    drop(rcd);
    assert!(!runs());
}

#[test]
fn an_rclone_too_old_is_told_and_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let (port, _asked) = one_answer("v1.50.2");
    let script = format!("echo 'on http://127.0.0.1:{port}/' >&2; exec sleep 60");
    let program = stand_in(tmp.path(), &script);
    let begun = Instant::now();
    let end = Rcd::start_program(&program, &[]).err();
    let program = text(&program).to_owned();
    assert_eq!(end, Some(NoRclone::TooOld { program, version: "v1.50.2".to_owned() }));
    assert!(begun.elapsed() < Duration::from_secs(3));
}

#[test]
fn an_rclone_that_does_not_start_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let program = stand_in(tmp.path(), "echo usage >&2; echo 'Fatal error: no' >&2; exit 1");
    match Rcd::start_program(&program, &[]).err() {
        Some(NoRclone::NotStarted { error, .. }) => assert_eq!(error, "Fatal error: no"),
        other => panic!("{other:?}"),
    }
}
