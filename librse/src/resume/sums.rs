//! Hashes of files on a server, by the server's own `md5sum` or `sha1sum`, in one shell
//! kept open for all of them. A command of its own for each file would take a new ssh
//! session each time, several round trips on a far server, and with many files at once
//! more sessions than a server allows one connection (OpenSSH's `MaxSessions` is 10).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::Failure;

/// How often one waiting for a hash looks whether the copy was stopped.
const TICK: Duration = Duration::from_millis(100);
/// Files asked about while the shell is at work are hashed together, by one command,
/// unless the last one was sent this long ago: then the server is far, and the next
/// command need not wait for the answer.
const PATIENCE: Duration = Duration::from_millis(5);
/// The most commands sent and not answered.
const AHEAD: usize = 8;
/// The most files one command hashes.
const TOGETHER: usize = 32;
/// After this many shells in a row that answered nothing, none is started any more.
const TRIES: u32 = 2;

/// The hash of one file, once the server has told it.
pub struct Sum(Receiver<Option<String>>);

impl Sum {
    /// The hash; `None` when the server's shell cannot tell it.
    pub fn wait(self, stop: &AtomicBool) -> Result<Option<String>, Failure> {
        loop {
            match self.0.recv_timeout(TICK) {
                Ok(sum) => return Ok(sum),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) if stop.load(Ordering::Relaxed) => {
                    return Err(Failure::Stopped);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

struct Ask {
    path: String,
    answer: Sender<Option<String>>,
}

enum Event {
    Ask(Ask),
    /// A line shell `.0` wrote.
    Line(u32, Vec<u8>),
    /// Shell `.0` ended.
    Ended(u32),
    Close,
}

/// One server's shell, started when it is first asked. Dropping it ends the shell, and
/// what it still computes.
pub struct Sums {
    events: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Sums {
    /// Hashes of the kind `hash`, as rclone names it, on the server that `ssh` reaches,
    /// a command that runs its last argument there; `None` for a kind no command is known
    /// for.
    pub fn new(ssh: &[String], hash: &str) -> Option<Self> {
        let (find, digits) = match hash {
            "md5" => ("md5sum:md5sum md5:md5\\ -r", 32),
            "sha1" => ("sha1sum:sha1sum shasum:shasum", 40),
            _ => return None,
        };
        let (events, asked) = mpsc::channel();
        let work = Work {
            ssh: ssh.to_vec(),
            choose: choose(find),
            digits,
            events: events.clone(),
            shell: None,
            shells: 0,
            failed: 0,
            waiting: VecDeque::new(),
            sent: VecDeque::new(),
        };
        let thread = std::thread::Builder::new()
            .name("server hashes".to_owned())
            .spawn(move || work.run(&asked))
            .ok()?;
        Some(Self { events, thread: Some(thread) })
    }

    /// Asks for the hash of the file `path`.
    pub fn ask(&self, path: &str) -> Sum {
        let (answer, sum) = mpsc::channel();
        let _ = self.events.send(Event::Ask(Ask { path: path.to_owned(), answer }));
        Sum(sum)
    }
}

impl Drop for Sums {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Close);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A line of sh that sets `s` to the first program there is of `find`, pairs of a name
/// and the command to run; without any, `s` is a command that fails.
fn choose(find: &str) -> String {
    let mut line = "s=false".to_owned();
    // The first one last, so that it wins. A space in a command is written `\ `.
    let find = find.replace("\\ ", "\u{0}");
    for pair in find.split(' ').rev() {
        if let Some((name, run)) = pair.split_once(':') {
            let run = run.replace('\u{0}', " ");
            line.extend(["; command -v ", name, " >/dev/null 2>&1 && s='", &run, "'"]);
        }
    }
    line.push('\n');
    line
}

/// `path` as one word of sh.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

/// The line of sh that hashes the files of `asks`, one line of output for each in the
/// order it leaves them in, and then writes `mark`. A file with a line break in its name
/// is given as the input, so that the name is not in the output: only GNU's programs
/// write it there on one line.
fn command(asks: &mut [Ask], mark: &str) -> String {
    asks.sort_by_key(|ask| ask.path.contains('\n'));
    let named = asks.partition_point(|ask| !ask.path.contains('\n'));
    let (named, broken) = asks.split_at(named);
    let mut line = String::new();
    if !named.is_empty() {
        line.push_str("$s");
        for ask in named {
            line.extend([" ", &quote(&ask.path)]);
        }
        line.push_str(" 2>/dev/null </dev/null; ");
    }
    for ask in broken {
        line.extend(["$s 2>/dev/null <", &quote(&ask.path), "; "]);
    }
    line.extend(["echo '", mark, "'\n"]);
    line
}

struct Shell {
    child: Child,
    stdin: ChildStdin,
    number: u32,
    /// Ends each command's answer, and what a login says before the first.
    mark: String,
    ready: bool,
}

impl Drop for Shell {
    fn drop(&mut self) {
        // The whole group, not yet waited for, so its number is no other's.
        let group = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.child.wait();
    }
}

/// A command sent: its files, when it was sent, and the hashes told so far.
struct Sent {
    asks: Vec<Ask>,
    at: Instant,
    sums: Vec<Option<String>>,
}

struct Work {
    ssh: Vec<String>,
    choose: String,
    /// How long a hash is, in hexadecimal digits.
    digits: usize,
    events: Sender<Event>,
    shell: Option<Shell>,
    shells: u32,
    /// How many shells in a row ended without an answer.
    failed: u32,
    waiting: VecDeque<Ask>,
    sent: VecDeque<Sent>,
}

impl Work {
    fn run(mut self, events: &Receiver<Event>) {
        loop {
            // Files wait only for the shell to be done, or for `PATIENCE` to pass.
            let timeout = match self.sent.back() {
                Some(last) if !self.waiting.is_empty() && self.sent.len() < AHEAD => {
                    PATIENCE.saturating_sub(last.at.elapsed())
                }
                _ => Duration::from_secs(3600),
            };
            let mut next = match events.recv_timeout(timeout) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            while let Some(event) = next {
                match event {
                    Event::Ask(ask) => self.waiting.push_back(ask),
                    Event::Line(shell, line) => self.line(shell, &line),
                    Event::Ended(shell) => self.ended(shell),
                    Event::Close => return,
                }
                next = events.try_recv().ok();
            }
            self.send();
        }
    }

    fn send(&mut self) {
        while !self.waiting.is_empty() {
            if self.failed >= TRIES {
                // Dropped, they are answered with no hash.
                self.waiting.clear();
                return;
            }
            if let Some(last) = self.sent.back()
                && (self.sent.len() >= AHEAD || last.at.elapsed() < PATIENCE)
            {
                return;
            }
            if self.shell.is_none() {
                self.shell = self.start();
            }
            let Some(shell) = &mut self.shell else {
                self.failed += 1;
                continue;
            };
            let n = self.waiting.len().min(TOGETHER);
            let mut asks: Vec<Ask> = self.waiting.drain(..n).collect();
            let line = command(&mut asks, &shell.mark);
            // One that does not take it has ended, which its reader tells.
            let _ = shell.stdin.write_all(line.as_bytes()).and_then(|()| shell.stdin.flush());
            self.sent.push_back(Sent { asks, at: Instant::now(), sums: Vec::new() });
        }
    }

    fn start(&mut self) -> Option<Shell> {
        self.shells += 1;
        let number = self.shells;
        let (program, args) = self.ssh.split_first()?;
        let mut child = Command::new(program)
            .args(args)
            .arg("exec /bin/sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // A process group of its own: the terminal's signals stay away from it.
            .process_group(0)
            .spawn()
            .ok()?;
        let (stdin, stdout) = (child.stdin.take()?, child.stdout.take()?);
        let mark = format!("rse-{:016x}", super::unique());
        let mut shell = Shell { child, stdin, number, mark, ready: false };
        let events = self.events.clone();
        std::thread::Builder::new()
            .name("server hashes read".to_owned())
            .spawn(move || {
                let mut out = BufReader::new(stdout);
                loop {
                    let mut line = Vec::new();
                    let event = match out.read_until(b'\n', &mut line) {
                        Ok(n) if n > 0 => Event::Line(number, line),
                        _ => Event::Ended(number),
                    };
                    let ended = matches!(event, Event::Ended(_));
                    if events.send(event).is_err() || ended {
                        return;
                    }
                }
            })
            .ok()?;
        let first = format!("{}echo '{}'\n", self.choose, shell.mark);
        let _ = shell.stdin.write_all(first.as_bytes());
        Some(shell)
    }

    fn line(&mut self, number: u32, line: &[u8]) {
        let Some(shell) = self.shell.as_mut().filter(|shell| shell.number == number) else {
            return;
        };
        let line = String::from_utf8_lossy(line);
        let line = line.trim_end_matches('\n');
        if !shell.ready {
            // A greeting may not end its line.
            shell.ready = line.ends_with(&shell.mark);
            return;
        }
        if line != shell.mark {
            if let Some(sent) = self.sent.front_mut() {
                sent.sums.push(sum(line, self.digits));
            }
            return;
        }
        let Some(sent) = self.sent.pop_front() else { return };
        self.failed = 0;
        // A file that could not be read has no line, and then which line is whose is not
        // known.
        if sent.sums.len() == sent.asks.len() {
            for (ask, sum) in sent.asks.into_iter().zip(sent.sums) {
                let _ = ask.answer.send(sum);
            }
        }
    }

    fn ended(&mut self, number: u32) {
        if self.shell.as_ref().is_some_and(|shell| shell.number == number) {
            self.shell = None;
            self.failed += 1;
            self.sent.clear();
        }
    }
}

/// The hash a line of `md5sum` starts with. A backslash comes before it when the name
/// after it is written with escapes.
fn sum(line: &str, digits: usize) -> Option<String> {
    let line = line.strip_prefix('\\').unwrap_or(line);
    let hash = line.split([' ', '\t']).next()?;
    (hash.len() == digits && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// What stands for ssh: a script that runs its last argument with sh, noting each
    /// start in `starts`.
    fn ssh(dir: &std::path::Path, before: &str) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("ssh");
        let starts = dir.join("starts");
        let script = format!(
            "#!/bin/sh\necho start >> '{}'\n{before}\nexec sh -c \"$1\"\n",
            starts.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        vec![path.to_str().unwrap().to_owned()]
    }

    fn starts(dir: &std::path::Path) -> usize {
        fs::read_to_string(dir.join("starts")).unwrap_or_default().lines().count()
    }

    const ABC: &str = "900150983cd24fb0d6963f7d28e17f72";
    const ABC_SHA1: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";

    #[test]
    fn one_shell_hashes_all_files_whatever_their_names() {
        let tmp = tempfile::tempdir().unwrap();
        let go = AtomicBool::new(false);
        let ssh = ssh(tmp.path(), "printf 'a greeting\\nand more'");
        for (hash, want) in [("md5", ABC), ("sha1", ABC_SHA1)] {
            let sums = Sums::new(&ssh, hash).unwrap();
            let names =
                ["f", "it's", "a b", "-x", "$HOME `id` \"q\"", "back\\slash", "文件", "a\nb"];
            let asked: Vec<Sum> = names
                .iter()
                .map(|name| {
                    let path = tmp.path().join(name);
                    fs::write(&path, "abc").unwrap();
                    sums.ask(path.to_str().unwrap())
                })
                .collect();
            for (sum, name) in asked.into_iter().zip(names) {
                assert_eq!(sum.wait(&go).unwrap().as_deref(), Some(want), "{name:?}");
            }
        }
        assert_eq!(starts(tmp.path()), 2);
        assert!(Sums::new(&ssh, "crc32").is_none());
    }

    /// As the `md5sum` of macOS does, unlike GNU's.
    #[test]
    fn a_program_that_writes_line_breaks_as_they_are_hashes_all_files_too() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("md5sum");
        let script = format!(
            "#!/bin/sh\n[ $# = 0 ] && set -- -\nfor f; do printf '%s  %s\\n' {ABC} \"$f\"; done\n"
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("PATH='{}':$PATH; export PATH", tmp.path().display());
        let sums = Sums::new(&ssh(tmp.path(), &path), "md5").unwrap();
        let asked = ["a\nb", "f", "c\n", "g"].map(|name| {
            let file = tmp.path().join(name);
            fs::write(&file, "abc").unwrap();
            sums.ask(file.to_str().unwrap())
        });
        for sum in asked {
            assert_eq!(sum.wait(&AtomicBool::new(false)).unwrap().as_deref(), Some(ABC));
        }
    }

    #[test]
    fn files_with_a_line_break_in_the_name_are_hashed_last_and_as_input() {
        let line = |paths: &[&str]| {
            let ask = |path: &&str| Ask { path: (*path).to_owned(), answer: mpsc::channel().0 };
            let mut asks: Vec<Ask> = paths.iter().map(ask).collect();
            let line = command(&mut asks, "mark");
            (line, asks.into_iter().map(|ask| ask.path).collect::<Vec<_>>())
        };
        let (all, order) = line(&["a\nb", "f", "g"]);
        assert_eq!(all, "$s 'f' 'g' 2>/dev/null </dev/null; $s 2>/dev/null <'a\nb'; echo 'mark'\n");
        assert_eq!(order, ["f", "g", "a\nb"]);
        assert_eq!(line(&["a\nb"]).0, "$s 2>/dev/null <'a\nb'; echo 'mark'\n");
    }

    #[test]
    fn a_file_or_a_shell_that_is_not_there_gives_no_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let go = AtomicBool::new(false);
        let file = tmp.path().join("f");
        fs::write(&file, "abc").unwrap();
        let (file, missing) = (file.to_str().unwrap(), tmp.path().join("missing"));
        let sums = Sums::new(&ssh(tmp.path(), ""), "md5").unwrap();
        assert_eq!(sums.ask(missing.to_str().unwrap()).wait(&go).unwrap(), None);
        assert_eq!(sums.ask(file).wait(&go).unwrap().as_deref(), Some(ABC));
        assert_eq!(starts(tmp.path()), 1);

        // Without a shell, no more are started after a few.
        let none = tempfile::tempdir().unwrap();
        let sums = Sums::new(&ssh(none.path(), "exit 1"), "md5").unwrap();
        for _ in 0..5 {
            assert_eq!(sums.ask(file).wait(&go).unwrap(), None);
        }
        assert_eq!(starts(none.path()), usize::try_from(TRIES).unwrap());
        let sums = Sums::new(&["/nonexistent/ssh".to_owned()], "md5").unwrap();
        assert_eq!(sums.ask(file).wait(&go).unwrap(), None);
    }

    /// Stopped, nobody waits for a server that says nothing, nor does ending the shell.
    #[test]
    fn a_silent_server_holds_nobody_once_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let sums = Sums::new(&ssh(tmp.path(), "exec sleep 60"), "md5").unwrap();
        let begun = Instant::now();
        assert_eq!(sums.ask("/f").wait(&AtomicBool::new(true)), Err(Failure::Stopped));
        drop(sums);
        assert!(begun.elapsed() < Duration::from_secs(10));
    }
}
