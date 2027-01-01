//! A program of the user's that answers what a server asks when logging in, such as one
//! that approves a single sign-on link: `[login_scripts]` in the settings, a command for
//! each host.
//!
//! It is called as ssh calls an `SSH_ASKPASS` program, so one made for that works here:
//! the question is its first argument, what it prints on one line is the answer (an empty
//! one is Enter), and any exit status but 0 says that it has none. The user is then asked.
//! `RSE_LOGIN_HOST` is the host it is set for.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::system_ssh::{end_session, in_a_session_of_its_own};

/// The most that is kept of what a script prints.
const OUTPUT: u64 = 64 << 10;
/// How long what an ended script printed is waited for: a program it left running may
/// hold its output open.
const DRAIN: Duration = Duration::from_millis(500);

/// The script set for one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoginScript {
    /// The host as the settings name it.
    pub host: String,
    /// A shell command, the question to be added as its last argument.
    command: String,
}

/// Why a script gave no answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// It has none, or failed, saying this.
    Failed(String),
    /// The login ended meanwhile.
    Gone,
}

impl LoginScript {
    /// The script `scripts` has for the first of `hosts` that it names, letter case apart.
    pub fn find(scripts: &BTreeMap<String, String>, hosts: &[&str]) -> Option<Self> {
        hosts.iter().find_map(|host| {
            scripts
                .iter()
                .find(|(name, command)| name.eq_ignore_ascii_case(host) && !command.is_empty())
                .map(|(name, command)| Self { host: name.clone(), command: command.clone() })
        })
    }

    /// What the script answers to `prompt` within `limit`; `gone` says whether the login
    /// ended, when nobody waits for the answer any more.
    pub fn answer(
        &self,
        prompt: &str,
        limit: Duration,
        gone: &mut dyn FnMut() -> bool,
    ) -> Result<String, NoAnswer> {
        let failed = |e: std::io::Error| NoAnswer::Failed(e.to_string());
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("{} \"$@\"", self.command))
            .args(["rse", prompt])
            .env("RSE_LOGIN_HOST", &self.host)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        in_a_session_of_its_own(&mut cmd);
        let mut child = cmd.spawn().map_err(failed)?;
        let out = Output::of(child.stdout.take());
        let err = Output::of(child.stderr.take());
        let status = wait(&mut child, limit, gone)?;
        if status.success() {
            return Ok(out.text().lines().next().unwrap_or_default().to_owned());
        }
        let said = err.text();
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
        Err(NoAnswer::Failed(last.map_or_else(|| status.to_string(), str::to_owned)))
    }
}

/// Waits for the script, ending it, and what it started, at `limit` or with the login.
fn wait(
    child: &mut Child,
    limit: Duration,
    gone: &mut dyn FnMut() -> bool,
) -> Result<ExitStatus, NoAnswer> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(e) => {
                end_session(child);
                return Err(NoAnswer::Failed(e.to_string()));
            }
        }
        if gone() {
            end_session(child);
            return Err(NoAnswer::Gone);
        }
        if Instant::now() > deadline {
            end_session(child);
            let seconds = limit.as_secs();
            return Err(NoAnswer::Failed(tr!("login-script-timed-out", seconds = seconds)));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What a script prints, read while it runs so that it never waits for rse.
struct Output {
    read: Arc<Mutex<Vec<u8>>>,
    ended: Receiver<()>,
}

impl Output {
    fn of(from: Option<impl Read + Send + 'static>) -> Self {
        let read = Arc::new(Mutex::new(Vec::new()));
        let (end, ended) = channel();
        if let Some(mut from) = from {
            let into = read.clone();
            std::thread::spawn(move || {
                let mut part = [0; 4096];
                let mut room = OUTPUT;
                while let Ok(n @ 1..) = from.read(&mut part) {
                    let keep = n.min(usize::try_from(room).unwrap_or(0));
                    room -= keep as u64;
                    if let Ok(mut into) = into.lock() {
                        into.extend_from_slice(&part[..keep]);
                    }
                }
                let _ = end.send(());
            });
        }
        Self { read, ended }
    }

    fn text(&self) -> String {
        let _ = self.ended.recv_timeout(DRAIN);
        self.read.lock().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn script(command: &str) -> LoginScript {
        LoginScript { host: "box".to_owned(), command: command.to_owned() }
    }

    fn ask(command: &str, prompt: &str) -> Result<String, NoAnswer> {
        script(command).answer(prompt, LONG, &mut || false)
    }

    /// Called as an `SSH_ASKPASS` program is, whatever the question holds.
    #[test]
    fn the_question_is_the_last_argument_and_the_first_line_the_answer() {
        let prompt = "(me@box) Open: https://sso.example/?a=1&b='$(id)'\nPress ENTER: ";
        assert_eq!(ask("printf '%s' \"$RSE_LOGIN_HOST\"; :", prompt), Ok("box".to_owned()));
        assert_eq!(ask("WORD=hi sh -c 'echo $WORD; echo no' x", prompt), Ok("hi".to_owned()));
        // The prompt reaches it whole.
        let same =
            format!("f() {{ [ \"$1\" = '{}' ] && echo same; }}; f", prompt.replace('\'', "'\\''"));
        assert_eq!(ask(&same, prompt), Ok("same".to_owned()));
        // Nothing printed is an empty answer, which is "Enter".
        assert_eq!(ask("true", prompt), Ok(String::new()));
    }

    #[test]
    fn a_script_without_an_answer_says_why() {
        let failed = |s: &str| Err(NoAnswer::Failed(s.to_owned()));
        assert_eq!(
            ask("f() { echo one >&2; echo two >&2; echo x; exit 3; }; f", "?"),
            failed("two")
        );
        assert_eq!(ask("f() { exit 3; }; f", "?"), failed("exit status: 3"));
        assert!(matches!(ask("/no/such/program", "?"), Err(NoAnswer::Failed(_))));
    }

    /// One that hangs is ended with what it started, and so is one whose login ended; one
    /// that leaves a program running is not waited for.
    #[test]
    fn a_script_does_not_hold_the_login() {
        let start = Instant::now();
        let slow = script("sh -c 'sleep 60; :'");
        let limit = Duration::from_millis(200);
        assert!(matches!(slow.answer("?", limit, &mut || false), Err(NoAnswer::Failed(_))));
        assert_eq!(slow.answer("?", LONG, &mut || true), Err(NoAnswer::Gone));
        assert_eq!(ask("f() { sleep 5 & echo ok; }; f", "?"), Ok("ok".to_owned()));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn a_script_is_found_by_any_name_of_the_host() {
        let scripts = BTreeMap::from([
            ("Login.example.org".to_owned(), "a".to_owned()),
            ("box".to_owned(), String::new()),
        ]);
        let find = |hosts: &[&str]| LoginScript::find(&scripts, hosts).map(|s| s.host);
        assert_eq!(find(&["alias", "login.example.org"]).as_deref(), Some("Login.example.org"));
        assert_eq!(find(&["box"]), None, "an empty command is none");
        assert_eq!(find(&["other"]), None);
    }
}
