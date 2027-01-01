//! Vi mode in the panes: counts (`5j`), key sequences (`dd`, `Ctrl+W x`), the `:`
//! command line and search, which follow vifm. The keys themselves are in
//! [`crate::keymap`].

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{App, Dialog, InputPurpose, edit_text, input};
use crate::event::{Entry, Mark};
use crate::keymap::{Action, Key, Step};
use crate::location::{Destination, Location};

/// What the line typed on the message line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// `:`, a command.
    Command,
    /// `/`, a search forward.
    Search,
    /// `?`, a search backward.
    SearchBack,
}

impl LineKind {
    /// The character in front of the line.
    pub fn prompt(self) -> char {
        match self {
            Self::Command => ':',
            Self::Search => '/',
            Self::SearchBack => '?',
        }
    }
}

/// What has been typed toward an action, and the last search.
#[derive(Debug, Clone, Default)]
pub struct ViState {
    keys: Vec<Key>,
    count: Option<usize>,
    /// The text of the last search, and whether it went backward.
    search: Option<(String, bool)>,
}

impl App {
    /// A key for the panes in vi mode.
    pub(super) fn vi_key(&mut self, key: KeyEvent, now: Instant) {
        if key.code == KeyCode::Esc {
            // As in vifm, "Esc" drops what has been typed and the marks.
            self.panes[self.active].marks.clear();
            self.vi.keys.clear();
            self.vi.count = None;
            return;
        }
        let plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
        if let KeyCode::Char(c @ '0'..='9') = key.code
            && plain
            && self.vi.keys.is_empty()
            && (c != '0' || self.vi.count.is_some())
        {
            let digit = usize::from(c as u8 - b'0');
            let count = self.vi.count.unwrap_or(0).saturating_mul(10).saturating_add(digit);
            self.vi.count = Some(count);
            self.show_typed();
            return;
        }
        self.vi.keys.push(Key::from_event(&key));
        match self.keymap.vi_step(&self.vi.keys) {
            Step::Prefix => self.show_typed(),
            Step::Nothing => {
                self.vi.keys.clear();
                self.vi.count = None;
            }
            Step::Action(action) => {
                self.vi.keys.clear();
                let count = self.vi.count.take();
                self.vi_action(action, count, now);
            }
        }
    }

    /// Shows what has been typed so far on the message line, as vifm does.
    fn show_typed(&mut self) {
        let mut typed = self.vi.count.map(|n| n.to_string()).unwrap_or_default();
        for key in &self.vi.keys {
            typed.push_str(&crate::keymap::key_name(*key));
        }
        self.status = Some(typed);
    }

    /// Runs `action`, `count` times where a count means that, or on line `count`.
    pub(super) fn vi_action(&mut self, action: Action, count: Option<usize>, now: Instant) {
        let pane = self.active;
        let times = count.unwrap_or(1).max(1);
        let signed = isize::try_from(times).unwrap_or(isize::MAX);
        match action {
            Action::Up => self.panes[pane].move_cursor(-signed),
            Action::Down => self.panes[pane].move_cursor(signed),
            // "5G" and "5gg" go to the fifth line.
            Action::Home | Action::End if count.is_some() => {
                self.panes[pane].set_cursor(times - 1);
            }
            Action::SearchNext | Action::SearchPrev => {
                self.search_again(action == Action::SearchPrev, times);
            }
            // vifm's 't' marks or unmarks the entry and leaves the cursor on it.
            Action::Mark => {
                let p = &mut self.panes[pane];
                if let Some(mark) = p.current().map(Entry::mark)
                    && !p.marks.remove(&mark)
                {
                    p.marks.insert(mark);
                }
            }
            other => self.action(other, now),
        }
    }

    /// Opens the line for `kind` on the message line.
    pub(super) fn open_line(&mut self, kind: LineKind) {
        self.dialog = Some(Dialog::Line { kind, text: String::new(), cursor: 0 });
    }

    /// A key for the line being typed; returns whether the line stays open.
    pub(super) fn line_key(
        &mut self,
        kind: LineKind,
        text: &mut String,
        cursor: &mut usize,
        key: KeyEvent,
        now: Instant,
    ) -> bool {
        match key.code {
            // As in vifm, "Backspace" on an empty line closes it too.
            KeyCode::Esc => false,
            KeyCode::Backspace if text.is_empty() => false,
            KeyCode::Enter => {
                let text = std::mem::take(text);
                self.run_line(kind, &text, now);
                false
            }
            code => {
                edit_text(text, cursor, code, key.modifiers);
                true
            }
        }
    }

    /// The line was typed and Enter pressed.
    fn run_line(&mut self, kind: LineKind, text: &str, now: Instant) {
        match kind {
            LineKind::Command => self.run_command(text, now),
            LineKind::Search | LineKind::SearchBack => {
                let backward = kind == LineKind::SearchBack;
                // An empty search repeats the last one, the other way if so typed.
                let text = match (text.is_empty(), &self.vi.search) {
                    (true, Some((last, _))) => last.clone(),
                    (true, None) => return,
                    (false, _) => text.to_owned(),
                };
                self.vi.search = Some((text, backward));
                self.search_again(false, 1);
            }
        }
    }

    /// Moves to the `times`th entry after the cursor (before it, for a backward search,
    /// or with `reverse`) whose name has the last search's text, from the end round to
    /// the start as vifm does.
    fn search_again(&mut self, reverse: bool, times: usize) {
        let Some((text, backward)) = self.vi.search.clone() else {
            self.say(tr!("vi-no-search"));
            return;
        };
        let backward = backward != reverse;
        let p = &self.panes[self.active];
        let n = p.view.len();
        let hit = |r: usize| p.entry(r).is_some_and(|e| e.name.contains(&text));
        let mut at = p.cursor;
        for _ in 0..times {
            let next = (1..=n)
                .map(|step| if backward { (at + n - step % n) % n } else { (at + step) % n })
                .find(|&r| hit(r));
            let Some(r) = next else {
                self.say(tr!("vi-not-found", text = text));
                return;
            };
            at = r;
        }
        self.panes[self.active].set_cursor(at);
    }

    /// Runs a `:` command: `cd ~/src`, `co`, `mkdir new`, `5` (go to line 5).
    fn run_command(&mut self, line: &str, now: Instant) {
        let line = line.trim().trim_start_matches(':').trim_start();
        if line.is_empty() {
            return;
        }
        // Of vifm's ranges, `%` (every entry) before `select`.
        let (whole, line) = match line.strip_prefix('%') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, line),
        };
        if let Ok(n) = line.parse::<usize>() {
            self.panes[self.active].set_cursor(n.saturating_sub(1));
            return;
        }
        let (word, arg) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let (word, arg) = (word.trim_end_matches('!'), arg.trim());
        let Some(action) = self.keymap.command(word) else {
            self.say(tr!("vi-unknown-command", command = word));
            return;
        };
        let pane = self.active;
        if whole && action != Action::MarkAll {
            self.say(tr!("vi-no-range", command = word));
            return;
        }
        match action {
            Action::Goto => self.change_dir(arg),
            Action::Mkdir if !arg.is_empty() => {
                self.submit_input(input(InputPurpose::Mkdir, arg.to_owned()));
            }
            Action::Rename if !arg.is_empty() => {
                match self.panes[pane].current().map(Entry::mark) {
                    Some(mark) => {
                        self.submit_input(input(InputPurpose::Rename(mark), arg.to_owned()));
                    }
                    None => self.say(tr!("rename-nothing")),
                }
            }
            // `:select` marks the entry under the cursor, `:%select` every entry; neither
            // unmarks, as the default mode's key does.
            Action::MarkAll if arg.is_empty() => {
                let p = &mut self.panes[pane];
                let rows: Vec<usize> =
                    if whole { (0..p.view.len()).collect() } else { vec![p.cursor] };
                let marks: BTreeSet<Mark> =
                    rows.into_iter().filter_map(|r| p.entry(r)).map(Entry::mark).collect();
                p.marks.extend(marks);
            }
            _ if !arg.is_empty() => self.say(tr!("vi-no-argument", command = word)),
            // `:bmark` bookmarks, as in vifm; the star changes over.
            Action::Bookmark => self.bookmark(Some(true)),
            other => self.action(other, now),
        }
    }

    /// `:cd`: home with nothing after it, else a path from the pane's directory, an
    /// absolute path, `~/…`, `remote:path` or an address such as `sftp://me@box`.
    fn change_dir(&mut self, arg: &str) {
        let pane = self.active;
        if arg.is_empty() {
            let home = Location::local(&self.home);
            self.navigate(pane, home);
            return;
        }
        let loc = self.panes[pane].loc.clone();
        let address =
            arg.contains("://") || arg.split_once(':').is_some_and(|(n, _)| !n.contains('/'));
        if !address && !loc.is_local() {
            let text = if arg.starts_with('/') || arg.starts_with('~') {
                arg.to_owned()
            } else {
                match loc.path_text() {
                    base if base.is_empty() => arg.to_owned(),
                    base => format!("{base}/{arg}"),
                }
            };
            self.navigate(pane, loc.with_path_text(&text));
            return;
        }
        let text = if address || arg.starts_with('/') || arg.starts_with('~') {
            arg.to_owned()
        } else {
            Path::new("/").join(&loc.path).join(arg).to_string_lossy().into_owned()
        };
        match Location::parse_address(&text, None, &self.home, &self.cwd) {
            Ok(Destination::Ready(loc)) => self.navigate(pane, loc),
            Ok(Destination::Login(address)) => self.log_in(pane, address),
            Err(e) => self.say(e),
        }
    }
}
