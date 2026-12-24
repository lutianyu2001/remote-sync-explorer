//! librse's own copies ([`librse::resume::copy`]) read through the embedded rclone: onto
//! this machine's disk, and onto and from an sftp server, which a script stands for that
//! is given as the remote's ssh command. The sftp cases are skipped without OpenSSH's
//! sftp-server.
// Files are compared with `assert!`: a failure would print megabytes otherwise.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::manual_assert_eq)]

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use librse::rclone::{Backend, Description, Embedded, RpcError};
use librse::resume::copy::{Request, Running};
use librse::transfer::Stats;
use librse::{Failure, Names};
use serde_json::{Value, json};

const MIB: usize = 1 << 20;
const PARTIAL: &str = ".rse-partial";

/// The bandwidth limit is rclone's, for all copies at once: the tests take turns.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The embedded rclone, whose reads can be made to break off.
struct Reads {
    rclone: Embedded,
    /// How many reads still break off, and after how many bytes.
    breaks: Mutex<(usize, u64)>,
    opened: AtomicUsize,
}

impl Reads {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            rclone: Embedded::new(),
            breaks: Mutex::new((0, 0)),
            opened: AtomicUsize::new(0),
        })
    }
}

impl Backend for Reads {
    fn rpc(&self, method: &str, input: Value) -> Result<Value, RpcError> {
        self.rclone.rpc(method, input)
    }

    fn describe(&self) -> Description {
        self.rclone.describe()
    }

    fn reads(&self, fs: &str) -> bool {
        self.rclone.reads(fs)
    }

    fn open(
        &self,
        fs: &str,
        remote: &str,
        offset: u64,
        len: Option<u64>,
        group: &str,
    ) -> Result<Box<dyn Read + Send>, RpcError> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        let from = self.rclone.open(fs, remote, offset, len, group)?;
        let mut breaks = self.breaks.lock().unwrap();
        if breaks.0 == 0 {
            return Ok(from);
        }
        breaks.0 -= 1;
        Ok(Box::new(from.take(breaks.1)))
    }

    fn cancel_reads(&self, group: &str) {
        self.rclone.cancel_reads(group);
    }
}

/// Bytes nothing compresses or repeats, another run of them for each `seed`.
fn data(size: usize, seed: u64) -> Vec<u8> {
    let mut x = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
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

fn write(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn partial(path: &Path) -> PathBuf {
    format!("{}{PARTIAL}", path.display()).into()
}

fn set_time(path: &Path, at: SystemTime) {
    fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
}

fn time(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Leaves `data` as the partial file of `target`, as a stopped copy of `src` leaves it.
fn leave_partial(target: &Path, data: &[u8], src: &Path) {
    write(&partial(target), data);
    set_time(&partial(target), time(src));
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// A server whose login directory is `home`: the ssh command of an sftp remote. Each
/// command it runs is noted in `commands` beside it.
struct Server {
    dir: tempfile::TempDir,
    home: PathBuf,
}

impl Server {
    /// `run` is what the server does with a command sent to its shell, `$last`.
    fn running(run: &str) -> Option<Self> {
        let sftp = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/libexec/sftp-server",
        ]
        .into_iter()
        .find(|s| Path::new(s).exists());
        let Some(sftp) = sftp else {
            eprintln!("skipped for sftp: no sftp-server");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        let script = format!(
            "#!/bin/bash\ncd '{home}' || exit 255\nlast=${{!#}}\n\
             if [ \"$1\" = -s ]; then\n\
             echo >> '{sessions}'\n\
             if [ -e '{full}' ] && [ $(wc -l < '{sessions}') -gt 3 ]; then exit 255; fi\n\
             exec {sftp}; fi\n\
             printf '%s\\n' \"${{last//$'\\n'/ }}\" >> '{log}'\n{run}\n",
            home = home.display(),
            log = dir.path().join("commands").display(),
            sessions = dir.path().join("sessions").display(),
            full = dir.path().join("full").display(),
        );
        let ssh = dir.path().join("ssh");
        fs::write(&ssh, script).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        Some(Self { dir, home })
    }

    fn new() -> Option<Self> {
        Self::running(r#"exec sh -c "$last""#)
    }

    fn fs(&self, path: &str) -> String {
        format!(":sftp,ssh='{}':{path}", self.dir.path().join("ssh").display())
    }

    /// Refuses every sftp session after the third it is asked for from now on.
    fn fill(&self) {
        fs::write(self.dir.path().join("sessions"), "").unwrap();
        fs::write(self.dir.path().join("full"), "").unwrap();
    }

    /// How many sftp sessions were asked for.
    fn sessions(&self) -> usize {
        fs::read_to_string(self.dir.path().join("sessions")).unwrap_or_default().lines().count()
    }

    fn commands(&self) -> Vec<String> {
        fs::read_to_string(self.dir.path().join("commands"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn request(b: &Arc<Reads>, src_fs: &str, src: &str, dst_fs: &str, dst: &str) -> Request {
    let mut req = Request::new(&**b, src_fs, dst_fs).expect("a target that can be appended to");
    src.clone_into(&mut req.src_remote);
    dst.clone_into(&mut req.dst_remote);
    req
}

fn dir_request(b: &Arc<Reads>, src_fs: &str, src: &str, dst_fs: &str, dst: &str) -> Request {
    Request { is_dir: true, ..request(b, src_fs, src, dst_fs, dst) }
}

fn finish(mut run: Running) -> (Stats, Result<(), Failure>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let (stats, Some(end)) = run.poll() {
            return (stats, end);
        }
        assert!(Instant::now() < deadline, "the copy did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Runs the copy to its end; the bytes it sent.
fn copy(b: &Arc<Reads>, req: Request) -> Result<usize, Failure> {
    let (stats, end) = finish(Running::spawn(b.clone(), req).unwrap());
    end.map(|()| {
        assert_eq!(stats.bytes, stats.total_bytes, "{stats:?}");
        assert_eq!(stats.transfers, stats.total_transfers, "{stats:?}");
        assert!(stats.transferring.is_empty(), "{stats:?}");
        usize::try_from(stats.bytes).unwrap()
    })
}

fn assert_file(path: &Path, want: &[u8]) {
    assert!(fs::read(path).unwrap() == want, "{} differs", path.display());
    assert!(fs::symlink_metadata(partial(path)).is_err(), "{}: a partial file", path.display());
}

/// A local target that is not cloned to, so that the bytes are copied.
fn plain(path: &Path) -> String {
    format!(":local,no_clone=true:{}", path.display())
}

/// A directory on this disk, and one on a server when there is one: each with its fs.
fn targets(server: Option<&Server>, here: &Path) -> Vec<(PathBuf, String)> {
    let mut all = vec![(here.to_owned(), plain(here))];
    all.extend(server.map(|s| (s.home.clone(), s.fs(text(&s.home)))));
    all
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn write_mode(path: &Path, data: &[u8], mode: u32) {
    write(path, data);
    set_mode(path, mode);
}

/// This process's umask, as a new directory shows it.
fn umask() -> u32 {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("d")).unwrap();
    0o777 & !mode(&tmp.path().join("d"))
}

#[test]
fn a_partial_file_is_resumed_and_only_the_rest_is_sent() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let content = data(5 * MIB, 1);
    write(&src.join("big"), &content);
    leave_partial(&dst.join("big"), &content[..3 * MIB], &src.join("big"));
    let sent = copy(&b, request(&b, text(&src), "big", &plain(&dst), "big"));
    assert_eq!(sent, Ok(2 * MIB));
    assert_file(&dst.join("big"), &content);
    assert_eq!(time(&dst.join("big")), time(&src.join("big")));

    let Some(server) = Server::new() else { return };
    // Relative to the login directory.
    let target = server.home.join("up/in/big");
    leave_partial(&target, &content[..4 * MIB], &src.join("big"));
    let remote = server.fs("up");
    let sent = copy(&b, request(&b, text(&src), "big", &remote, "in/big"));
    // From 2 MiB before the end of the partial file: what writes under way may lack.
    assert_eq!(sent, Ok(3 * MIB));
    assert_file(&target, &content);
    // A new file, into new directories.
    let sent = copy(&b, request(&b, text(&src), "big", &remote, "new/dir/big"));
    assert_eq!(sent, Ok(5 * MIB));
    assert_file(&server.home.join("up/new/dir/big"), &content);
    // And back, resumed: sftp has times to the second.
    let back = dst.join("back");
    write(&partial(&back), &content[..MIB]);
    let secs = time(&target).duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    set_time(&partial(&back), SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
    let from = server.fs(text(&server.home.join("up/in")));
    assert_eq!(copy(&b, request(&b, &from, "big", text(&dst), "back")), Ok(4 * MIB));
    assert_file(&back, &content);
}

/// Not resumed: the partial file of a source changed since, one with the time of its last
/// write, which a crash leaves, one that differs at its end, and one longer than the
/// source.
#[test]
fn what_is_no_part_of_the_source_starts_over() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let (from, to) = (src.join("f"), dst.join("f"));
    let mut content = data(4 * MIB, 2);
    write(&from, &content);
    leave_partial(&to, &content[..3 * MIB], &from);
    content[100] ^= 1;
    write(&from, &content);
    set_time(&from, SystemTime::now() + Duration::from_secs(3600));
    let again = |what: &str| {
        let sent = copy(&b, request(&b, text(&src), "f", &plain(&dst), "f"));
        assert_eq!(sent, Ok(4 * MIB), "{what}");
        assert_file(&to, &content);
        fs::remove_file(&to).unwrap();
    };
    again("a changed source");
    write(&partial(&to), &content[..3 * MIB]);
    again("the time of a crash");
    leave_partial(&to, &data(2 * MIB, 3), &from);
    again("another end");
    leave_partial(&to, &[content.clone(), vec![1]].concat(), &from);
    again("longer than the source");
}

/// A partial file whose end matches but whose middle does not fails the check of the
/// finished file, which is copied again from the start.
#[test]
fn a_corrupt_partial_file_is_copied_again() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let content = data(5 * MIB, 4);
    write(&tmp.path().join("big"), &content);
    let mut bad = content[..4 * MIB].to_vec();
    bad[100] ^= 1;
    let server = Server::new();
    for (dir, fs) in targets(server.as_ref(), &tmp.path().join("dst")) {
        leave_partial(&dir.join("big"), &bad, &tmp.path().join("big"));
        copy(&b, request(&b, text(tmp.path()), "big", &fs, "big")).unwrap();
        assert_file(&dir.join("big"), &content);
    }
}

/// A link, or anything but a regular file, in a partial file's place is never written
/// through.
#[test]
fn a_partial_file_that_is_none_is_refused() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    fs::write(&outside, "keep me").unwrap();
    let src = tmp.path().join("src");
    write(&src.join("f"), &data(1000, 5));
    write(&src.join("d"), &data(1000, 5));
    let server = Server::new();
    fs::create_dir(tmp.path().join("dst")).unwrap();
    for (dir, fs) in targets(server.as_ref(), &tmp.path().join("dst")) {
        symlink(&outside, partial(&dir.join("f"))).unwrap();
        fs::create_dir(partial(&dir.join("d"))).unwrap();
        for file in ["f", "d"] {
            let end = copy(&b, request(&b, text(&src), file, &fs, file)).unwrap_err();
            assert!(end.to_string().contains("not a regular file"), "{fs} {file}: {end}");
        }
        assert_eq!(fs::read(&outside).unwrap(), b"keep me");
    }
}

#[test]
fn the_same_file_is_skipped() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let content = data(100 * 1024, 6);
    write(&src.join("f"), &content);
    let req = || request(&b, text(&src), "f", &plain(&dst), "f");
    assert_eq!(copy(&b, req()), Ok(content.len()));
    assert_eq!(copy(&b, req()), Ok(0), "same size and time");
    // Another time, the same content: only the time is put right.
    set_time(&src.join("f"), SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000));
    set_mode(&dst.join("f"), 0o444);
    assert_eq!(copy(&b, req()), Ok(0), "same content");
    assert_eq!(time(&dst.join("f")), time(&src.join("f")));
    set_mode(&dst.join("f"), 0o644);
    // Same size and time, other content: only a checksum tells.
    write(&dst.join("f"), &data(100 * 1024, 7));
    set_time(&dst.join("f"), time(&src.join("f")));
    assert_eq!(copy(&b, req()), Ok(0));
    assert_eq!(copy(&b, Request { checksum: true, ..req() }), Ok(content.len()));
    assert_file(&dst.join("f"), &content);
    // Onto itself, it is left alone, also by a move.
    let onto = Request { moving: true, ..request(&b, text(&src), "f", text(&src), "f") };
    assert_eq!(copy(&b, onto), Ok(0));
    assert_file(&src.join("f"), &content);
}

#[test]
fn partial_files_are_named_as_the_caller_says() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let content = data(4 * MIB, 8);
    write(&src.join("big"), &content);
    let theirs = dst.join("big.my-partial");
    write(&theirs, &content[..3 * MIB]);
    set_time(&theirs, time(&src.join("big")));
    leave_partial(&dst.join("big"), &content[..MIB], &src.join("big"));
    let names = Names::new(".my-partial", ".my-copy.").unwrap();
    let req = Request { names, ..request(&b, text(&src), "big", &plain(&dst), "big") };
    assert_eq!(copy(&b, req), Ok(MIB));
    assert!(fs::read(dst.join("big")).unwrap() == content);
    assert!(!theirs.exists() && partial(&dst.join("big")).exists());
}

/// Sets rclone's bandwidth limit, and lifts it when dropped.
struct Limit(Arc<Reads>);

impl Limit {
    fn set(b: &Arc<Reads>, rate: &str) -> Self {
        b.rpc("core/bwlimit", json!({ "rate": rate })).unwrap();
        Self(b.clone())
    }
}

impl Drop for Limit {
    fn drop(&mut self) {
        let _ = self.0.rpc("core/bwlimit", json!({ "rate": "off" }));
    }
}

#[test]
fn a_stopped_copy_leaves_what_the_next_resumes() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let content = data(16 * MIB, 9);
    write(&src.join("big"), &content);
    let server = Server::new();
    for (dir, fs) in targets(server.as_ref(), &tmp.path().join("dst")) {
        let slack = if fs.starts_with(":sftp") { 2 * MIB } else { 0 };
        let limit = Limit::set(&b, "6M");
        let mut run =
            Running::spawn(b.clone(), request(&b, text(&src), "big", &fs, "big")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (stats, end) = run.poll();
            assert_eq!(end, None, "ended before it was stopped");
            if stats.bytes >= 5 << 20 {
                assert_eq!((stats.total_bytes, stats.transferring.len()), (16 << 20, 1));
                assert!(stats.speed > 0.0 && stats.eta.is_some(), "{stats:?}");
                break;
            }
            assert!(Instant::now() < deadline, "no progress");
            std::thread::sleep(Duration::from_millis(20));
        }
        let begun = Instant::now();
        run.terminate();
        assert_eq!(finish(run).1, Err(Failure::Stopped));
        assert!(begun.elapsed() < Duration::from_secs(5));
        drop(limit);
        let target = dir.join("big");
        let left = fs::read(partial(&target)).unwrap();
        assert!(left.len() >= 5 * MIB && left.len() < content.len(), "{} left", left.len());
        assert!(left[..] == content[..left.len()] && !target.exists());
        let sent = copy(&b, request(&b, text(&src), "big", &fs, "big"));
        assert_eq!(sent, Ok(content.len() - left.len() + slack));
        assert_file(&target, &content);
    }
}

/// A source that breaks off is read on from where it did, and one that always does fails
/// and leaves its partial file.
#[test]
fn a_source_that_breaks_off_is_read_on() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let content = data(4 * MIB, 10);
    write(&src.join("big"), &content);
    // Not a file of this machine to librse, which would read it itself.
    let from = format!(":alias,remote='{}':", src.display());
    *b.breaks.lock().unwrap() = (1, 1 << 20);
    copy(&b, request(&b, &from, "big", &plain(&dst), "big")).unwrap();
    assert_file(&dst.join("big"), &content);
    // The read that broke off, the end compared, the rest.
    assert_eq!(b.opened.load(Ordering::Relaxed), 3);

    *b.breaks.lock().unwrap() = (1000, 100 * 1024);
    let end = copy(&b, request(&b, &from, "big", &plain(&dst), "other")).unwrap_err();
    assert!(end.to_string().contains("source ended after"), "{end}");
    let left = fs::read(partial(&dst.join("other"))).unwrap();
    assert!(!left.is_empty() && left[..] == content[..left.len()]);
    assert_eq!(time(&partial(&dst.join("other"))), time(&src.join("big")));
}

/// Empty files, names no partial file fits beside, and names rclone spells its own way,
/// which come out as they were.
#[test]
fn odd_files_and_names_are_copied_too() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    let long = "n".repeat(250);
    let names = ["a\u{201B}b", "a\nb", "a\u{240A}b", "a\u{FF0F}b", "d/\tc", &long, "x\u{7F}"];
    write(&src.join("empty"), b"");
    for name in names {
        write(&src.join(name), name.as_bytes());
    }
    // Sent, then skipped.
    for sent in [names.iter().map(|name| name.len()).sum(), 0] {
        let req = dir_request(&b, text(&src), "", &plain(&dst), "");
        assert_eq!(copy(&b, Request { checksum: sent == 0, ..req }), Ok(sent));
        assert_file(&dst.join("empty"), b"");
        for name in names {
            assert_eq!(fs::read(dst.join(name)).unwrap(), name.as_bytes(), "{name:?}");
        }
    }
    if let Some(server) = Server::new() {
        copy(&b, request(&b, text(&src), "empty", &server.fs("d"), "empty")).unwrap();
        assert_file(&server.home.join("d/empty"), b"");
        copy(&b, dir_request(&b, text(&src), "", &server.fs("all"), "")).unwrap();
        // And back to a disk, as they were.
        let back = tmp.path().join("back");
        copy(&b, dir_request(&b, &server.fs("all"), "", text(&back), "")).unwrap();
        for name in names {
            assert_eq!(fs::read(back.join(name)).unwrap(), name.as_bytes(), "{name:?}");
        }
    }
    let moved = Request { moving: true, ..request(&b, text(&src), "empty", text(&dst), "moved") };
    copy(&b, moved).unwrap();
    assert!(dst.join("moved").exists() && !src.join("empty").exists());
    // Onto a directory that is there, so that the files are moved one by one.
    let onto = tmp.path().join("onto");
    fs::create_dir(&onto).unwrap();
    let all = dir_request(&b, text(&src), "", &plain(&onto), "");
    copy(&b, Request { moving: true, ..all }).unwrap();
    assert!(names.iter().all(|name| onto.join(name).exists() && !src.join(name).exists()));
}

#[test]
fn a_directory_goes_with_all_but_partial_files() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let d = src.join("d");
    let (one, two) = (data(1000, 11), data(2000, 12));
    write(&d.join("a"), &one);
    write(&d.join("sub/b"), &two);
    write(&partial(&d.join("sub/c")), &data(10, 13));
    // rsync's partial directory, and a file in one.
    write(&d.join(PARTIAL).join("a"), &data(10, 13));
    write(&d.join("sub").join(PARTIAL).join("x/y"), &data(10, 13));
    write(&partial(&d.join("left/c")), &data(10, 13));
    fs::create_dir(d.join("empty")).unwrap();
    for i in 0..20 {
        fs::create_dir_all(d.join(format!("deep/{i}/empty"))).unwrap();
    }
    let dst = tmp.path().join("dst/d");
    assert_eq!(copy(&b, dir_request(&b, text(&d), "", &plain(&dst), "")), Ok(3000));
    assert_file(&dst.join("a"), &one);
    assert_file(&dst.join("sub/b"), &two);
    assert!(!dst.join(PARTIAL).exists() && !dst.join("sub").join(PARTIAL).exists());
    assert!(dst.join("empty").is_dir() && dst.join("left").is_dir());
    assert!((0..20).all(|i| dst.join(format!("deep/{i}/empty")).is_dir()));

    // Moved onto what is there, addressed within the fs: what differs is replaced, what
    // is the same goes too, and the emptied directories, but not what was left out.
    write(&dst.join("a"), b"changed");
    write(&dst.join("only here"), b"kept");
    let onto = dir_request(&b, text(&src), "d", text(tmp.path()), "dst/d");
    copy(&b, Request { moving: true, ..onto }).unwrap();
    assert_file(&dst.join("a"), &one);
    assert_file(&dst.join("only here"), b"kept");
    assert!(!d.join("a").exists() && !d.join("sub/b").exists() && !d.join("empty").exists());
    assert!(d.join("sub").join(PARTIAL).join("x/y").exists() && d.is_dir());

    // To a name not taken, a directory inside one machine is renamed whole.
    let place = tmp.path().join("new/place");
    let whole = dir_request(&b, text(&dst), "", text(&place), "");
    copy(&b, Request { moving: true, ..whole }).unwrap();
    assert_file(&place.join("sub/b"), &two);
    assert!(!dst.exists());

    if let Some(server) = Server::new() {
        let up = dir_request(&b, text(&place), "", &server.fs(""), "up");
        copy(&b, Request { moving: true, ..up }).unwrap();
        assert_file(&server.home.join("up/sub/b"), &two);
        assert!(server.home.join("up/deep/7/empty").is_dir());
        assert!(!place.join("sub").exists());
    }
}

/// Files that fail do not hold up the others, and are told.
#[test]
fn one_file_that_fails_leaves_the_others() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    for i in 0..30 {
        write(&src.join(format!("f{i}")), &data(100, i));
    }
    fs::create_dir_all(dst.join("f7")).unwrap();
    let req = dir_request(&b, text(&src), "", text(&dst), "");
    let (stats, end) = finish(Running::spawn(b.clone(), req).unwrap());
    assert!(end.unwrap_err().to_string().contains("f7"));
    assert_eq!((stats.transfers, stats.errors, stats.total_transfers), (29, 1, 30));
    assert!((0..30).filter(|i| *i != 7).all(|i| dst.join(format!("f{i}")).is_file()));
}

/// Inside one sftp server the server copies: no byte comes through this machine.
/// A large file of a server is read over 4 sessions, resumed or not, and over those it
/// gives where it refuses some; files copied side by side use no more between them.
#[test]
fn a_large_file_of_a_server_is_read_over_several_sessions() {
    let _turn = turn();
    let b = Reads::new();
    let content = data(41 * MIB + 5, 18);
    for refuses in [false, true] {
        let Some(server) = Server::new() else { return };
        if refuses {
            server.fill();
        }
        let tmp = tempfile::tempdir().unwrap();
        let big = server.home.join("from/big");
        write(&big, &content);
        // sftp tells whole seconds.
        set_time(&big, SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000));
        let from = server.fs("from");
        let req = request(&b, &from, "big", &plain(tmp.path()), "big");
        assert_eq!(copy(&b, req), Ok(content.len()));
        assert_file(&tmp.path().join("big"), &content);
        // And the one rclone looks the file up over.
        assert_eq!(server.sessions(), 5);

        let resumed = tmp.path().join("resumed");
        let kept = 3 * MIB + 7;
        leave_partial(&resumed, &content[..kept], &big);
        if refuses {
            server.fill();
        }
        let req = request(&b, &from, "big", &plain(tmp.path()), "resumed");
        assert_eq!(copy(&b, req), Ok(content.len() - kept));
        assert_file(&resumed, &content);
        assert_eq!(b.opened.load(Ordering::Relaxed), 0, "rclone reads none of it");
    }

    let Some(server) = Server::new() else { return };
    let tmp = tempfile::tempdir().unwrap();
    write(&server.home.join("from/big"), &content);
    for i in 0..9 {
        write(&server.home.join(format!("from/small{i}")), &data(100, i));
    }
    let req = dir_request(&b, &server.fs("from"), "", &plain(tmp.path()), "");
    // What was under way when the large file went on over more sessions is asked again.
    assert_eq!(copy(&b, req), Ok(content.len() + 900));
    assert_file(&tmp.path().join("big"), &content);
    assert!(server.sessions() <= 5, "{} sessions", server.sessions());

    // Back up, from this machine's disk, which no session reads.
    let req = dir_request(&b, &plain(tmp.path()), "", &server.fs("back"), "");
    assert_eq!(copy(&b, req), Ok(content.len() + 900));
    assert_file(&server.home.join("back/big"), &content);
}

/// A large file of another remote is read in parts over several connections, from the
/// size on that rclone's own copy does so, and goes on where one of them breaks off.
#[test]
fn a_large_file_of_any_remote_is_read_over_several_connections() {
    let _turn = turn();
    let b = Reads::new();
    let tmp = tempfile::tempdir().unwrap();
    let content = data(70 * MIB + 9, 21);
    write(&tmp.path().join("big"), &content);
    let there = json!({
        "srcFs": plain(tmp.path()), "srcRemote": "big", "dstFs": ":memory:lanes", "dstRemote": "big",
    });
    b.rpc("operations/copyfile", there).unwrap();
    let cutoff = |mib: usize| {
        let set = json!({ "main": { "MultiThreadCutoff": mib * MIB } });
        b.rpc("options/set", set).unwrap();
    };
    // How often the file was opened, and with how many of those broken off after 5 MiB.
    let opened = |to: &str, breaks: usize| {
        *b.breaks.lock().unwrap() = (breaks, 5 * MIB as u64);
        b.opened.store(0, Ordering::Relaxed);
        let req = request(&b, ":memory:lanes", "big", &plain(tmp.path()), to);
        finish(Running::spawn(b.clone(), req).unwrap()).1.unwrap();
        assert_file(&tmp.path().join(to), &content);
        b.opened.load(Ordering::Relaxed)
    };
    assert_eq!(opened("one", 0), 1, "below the size");
    cutoff(20);
    assert!((4..=5).contains(&opened("many", 0)), "parts of 16 MiB or more");
    assert!(opened("broken", 1) > 4);
    cutoff(256);
}

#[test]
fn a_copy_inside_a_server_stays_there() {
    let _turn = turn();
    let b = Reads::new();
    let Some(server) = Server::new() else { return };
    let name = "it's a $HOME `file`\n -rf";
    let (from, to) = (server.home.join("from/dir"), server.home.join("to/dir"));
    let (content, same) = (data(3 * MIB, 14), data(MIB, 15));
    write(&from.join(name), &content);
    write(&from.join("sub/same"), &same);
    write(&to.join("sub/same"), &same);
    set_time(&to.join("sub/same"), time(&from.join("sub/same")));
    write(&to.join(name), b"old");
    write(&to.join("only here"), b"kept");
    // Two roots of the one server, one relative to the login directory. A partial file
    // left there is not resumed.
    write(&partial(&to.join(name)), b"left");
    let req = dir_request(&b, &server.fs("from/dir"), "", &server.fs(text(&to)), "");
    assert_eq!(copy(&b, req), Ok(content.len()));
    assert_file(&to.join(name), &content);
    assert_file(&to.join("sub/same"), &same);
    assert_file(&to.join("only here"), b"kept");
    assert_eq!(b.opened.load(Ordering::Relaxed), 0, "nothing is read here");
    let copies = server.commands().iter().filter(|c| c.contains("cp -RPp")).count();
    assert_eq!(copies, 1, "one file differed");
}

#[test]
fn a_copy_inside_a_server_without_sh_goes_through_here() {
    let _turn = turn();
    let b = Reads::new();
    let Some(server) = Server::running("exit 127") else { return };
    let content = data(MIB, 16);
    write(&server.home.join("from/big"), &content);
    fs::create_dir(server.home.join("to")).unwrap();
    let req = request(&b, &server.fs("from"), "big", &server.fs("to"), "big");
    assert_eq!(copy(&b, req), Ok(MIB));
    assert_file(&server.home.join("to/big"), &content);
}

#[test]
fn a_stopped_copy_inside_a_server_ends_there() {
    let _turn = turn();
    let b = Reads::new();
    // A cp that takes a minute to begin.
    let slow = r#"exec sh -c "${last//cp -RPp/touch running; sleep 60; cp -RPp}""#;
    let Some(server) = Server::running(slow) else { return };
    write(&server.home.join("from/big"), &data(MIB, 17));
    fs::create_dir(server.home.join("to")).unwrap();
    let req = request(&b, &server.fs("from"), "big", &server.fs("to"), "big");
    let mut run = Running::spawn(b.clone(), req).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !server.home.join("running").exists() {
        assert!(Instant::now() < deadline, "cp did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    run.terminate();
    let begun = Instant::now();
    assert_eq!(finish(run).1, Err(Failure::Stopped));
    assert!(begun.elapsed() < Duration::from_secs(15));
    assert_eq!(fs::read_dir(server.home.join("to")).unwrap().count(), 0, "nothing is left");
}

/// Without the source's own permissions kept, a copy has them less the umask, as `cp`
/// gives them, and a private file stays private either way.
#[test]
fn files_get_the_permissions_of_their_source() {
    let _turn = turn();
    let b = Reads::new();
    let u = umask();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let modes = [("private", 0o600), ("shared", 0o664), ("tool", 0o755), ("read", 0o444)];
    for (name, mode) in modes {
        write_mode(&src.join(name), &data(MIB, 18), mode);
    }
    write_mode(&src.join("empty"), b"", 0o640);
    let server = Server::new();
    for keep_permissions in [false, true] {
        let here = tmp.path().join(format!("dst-{keep_permissions}"));
        let cloned = here.join("cloned");
        let mut all = targets(server.as_ref(), &here);
        all.push((cloned.clone(), text(&cloned).to_owned()));
        for (dir, fs) in all {
            let sub = format!("sub-{keep_permissions}");
            fs::create_dir_all(dir.join(&sub)).unwrap();
            for (name, given) in modes.into_iter().chain([("empty", 0o640)]) {
                let req = request(&b, text(&src), name, &fs, &format!("{sub}/{name}"));
                copy(&b, Request { keep_permissions, ..req }).unwrap();
                let want = if keep_permissions { given } else { given & !u };
                assert_eq!(mode(&dir.join(&sub).join(name)), want, "{fs} {name}");
            }
        }
    }
    // One that replaces another keeps the permissions of the one it replaces.
    let dst = tmp.path().join("replaced");
    write_mode(&dst.join("tool"), b"old", 0o600);
    let req = || request(&b, text(&src), "tool", text(&dst), "tool");
    copy(&b, req()).unwrap();
    assert_eq!(mode(&dst.join("tool")), 0o600);
    write_mode(&src.join("tool"), b"changed", 0o750);
    copy(&b, Request { keep_permissions: true, ..req() }).unwrap();
    assert_eq!(mode(&dst.join("tool")), 0o750);
}

#[test]
fn directories_get_the_permissions_of_their_source() {
    let _turn = turn();
    let b = Reads::new();
    let u = umask();
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("tree");
    write_mode(&tree.join("secret/key"), &data(100, 19), 0o600);
    write_mode(&tree.join("pub/x"), &data(100, 19), 0o644);
    fs::create_dir(tree.join("empty")).unwrap();
    let dir_modes = [("empty", 0o750), ("secret", 0o700), ("pub", 0o555), ("", 0o751)];
    for (dir, mode) in dir_modes {
        set_mode(&tree.join(dir), mode);
    }
    let out = tmp.path().join("out");
    let req = || dir_request(&b, text(&tree), "", text(&out), "");
    copy(&b, req()).unwrap();
    for (dir, given) in dir_modes {
        assert_eq!(mode(&out.join(dir)), given & !u, "{dir:?}");
    }
    assert_eq!(mode(&out.join("secret/key")), 0o600);
    // Into what is there, the directories keep theirs, unless the source's are kept.
    set_mode(&out.join("pub"), 0o700);
    copy(&b, req()).unwrap();
    assert_eq!(mode(&out.join("pub")), 0o700);
    copy(&b, Request { keep_permissions: true, ..req() }).unwrap();
    assert_eq!((mode(&out.join("pub")), mode(&out)), (0o555, 0o751));
    for dir in [&tree, &out] {
        set_mode(&dir.join("pub"), 0o755);
    }
}

/// What cannot be appended to is not this copy's.
#[test]
fn other_targets_are_left_to_rclone() {
    let _turn = turn();
    let b = Reads::new();
    for (dst, own) in [
        ("/tmp", true),
        (":local:/tmp", true),
        (":sftp,ssh='ssh box':/srv", true),
        (":sftp,host=box:/srv", false),
        (":sftp,ssh='',host=box:/srv", false),
        (":memory:bucket", false),
        (":crypt,remote='/tmp':", false),
        ("nosuchremote:", false),
    ] {
        assert_eq!(Request::new(&*b, "/", dst).is_some(), own, "{dst}");
    }
    // From a source that is no target, such as a bucket, it reads all the same.
    let tmp = tempfile::tempdir().unwrap();
    write(&tmp.path().join("f"), b"from a bucket");
    let up = json!({
        "srcFs": text(tmp.path()), "srcRemote": "f", "dstFs": ":memory:copy", "dstRemote": "d/f",
    });
    b.rpc("operations/copyfile", up).unwrap();
    let out = tmp.path().join("out");
    copy(&b, dir_request(&b, ":memory:copy", "", text(&out), "")).unwrap();
    assert_file(&out.join("d/f"), b"from a bucket");
}
