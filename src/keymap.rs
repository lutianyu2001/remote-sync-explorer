//! Key bindings, in one of two modes. The default mode's keys are mc's and single
//! letters, and `[keys]` in the config can replace them. Vi mode has vifm's keys: key
//! sequences (`dd`, `gg`, `Ctrl+W x`), counts (`5j`), `:` commands and `/` search; it
//! has no `[keys]`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use anyhow::{Result, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

/// Which keys rse takes: `ui.key_mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyMode {
    /// mc's function keys and single letters, which `[keys]` can change.
    #[default]
    Default,
    /// vifm's keys.
    Vi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    SwitchPane,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Parent,
    Mark,
    MarkAll,
    Filter,
    Sort,
    /// Sort the other way round: Z to A, smallest or oldest first.
    SortReverse,
    ToggleHidden,
    Goto,
    Remote,
    Swap,
    Refresh,
    Copy,
    Move,
    Rename,
    Mkdir,
    Delete,
    /// Turn overwrite mode on or off.
    OverwriteMode,
    Queue,
    /// Open the active pane's terminal under it, or focus it; in it, back to the panes.
    Terminal,
    /// Keep the active pane and its terminal in the same directory, or stop.
    TerminalSync,
    ErrorLog,
    /// Open the settings page.
    Settings,
    Help,
    Quit,
    QueueCancel,
    QueueRetry,
    /// Retry a failed job sending its files in chunks.
    QueueRetryChunked,
    QueueClear,
    /// Focus a window: its key is shown in the window's top left corner.
    FocusLeftAddress,
    FocusLeft,
    FocusRightAddress,
    FocusRight,
    FocusQueue,
    /// Vi mode: the `:` command line.
    Command,
    /// Vi mode: search forward, or backward, for a name.
    Search,
    SearchBack,
    /// Vi mode: the next match of the last search, or the one before.
    SearchNext,
    SearchPrev,
    /// Vi mode: show dot files, or hide them.
    ShowHidden,
    HideHidden,
    /// Bookmark the active pane's address, or take the bookmark away (the star beside the
    /// address bar); `:bmark` in vi mode only adds.
    Bookmark,
    /// Vi mode: take the active pane's address out of the bookmarks.
    Unbookmark,
    /// The bookmarks menu, under the address bars.
    Bookmarks,
}

/// Where an action applies: in the panes or in the transfer queue (or both).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Panes,
    Queue,
    Both,
}

struct Binding {
    action: Action,
    name: &'static str,
    keys: &'static [&'static str],
    scope: Scope,
}

const BINDINGS: &[Binding] = &[
    Binding {
        action: Action::SwitchPane,
        name: "switch_pane",
        keys: &["Tab"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Up, name: "up", keys: &["Up", "k"], scope: Scope::Both },
    Binding { action: Action::Down, name: "down", keys: &["Down", "j"], scope: Scope::Both },
    Binding { action: Action::PageUp, name: "page_up", keys: &["PgUp"], scope: Scope::Both },
    Binding { action: Action::PageDown, name: "page_down", keys: &["PgDn"], scope: Scope::Both },
    Binding { action: Action::Home, name: "home", keys: &["Home"], scope: Scope::Both },
    Binding { action: Action::End, name: "end", keys: &["End"], scope: Scope::Both },
    Binding { action: Action::Enter, name: "enter", keys: &["Enter", "l"], scope: Scope::Panes },
    Binding {
        action: Action::Parent,
        name: "parent",
        keys: &["Backspace", "h"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Mark, name: "mark", keys: &["Space", "Insert"], scope: Scope::Panes },
    Binding {
        action: Action::MarkAll,
        name: "mark_all",
        keys: &["a", "Ctrl+A"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Filter, name: "filter", keys: &["/"], scope: Scope::Panes },
    Binding { action: Action::Sort, name: "sort", keys: &["s"], scope: Scope::Panes },
    Binding {
        action: Action::SortReverse,
        name: "sort_reverse",
        keys: &["S"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::ToggleHidden,
        name: "toggle_hidden",
        keys: &["."],
        scope: Scope::Panes,
    },
    Binding { action: Action::Goto, name: "goto", keys: &[":"], scope: Scope::Panes },
    Binding { action: Action::Bookmarks, name: "bookmarks", keys: &["b"], scope: Scope::Panes },
    Binding { action: Action::Bookmark, name: "bookmark", keys: &[], scope: Scope::Panes },
    Binding { action: Action::Remote, name: "remote", keys: &["F9", "g"], scope: Scope::Panes },
    Binding { action: Action::Swap, name: "swap", keys: &["Ctrl+U"], scope: Scope::Panes },
    Binding { action: Action::Refresh, name: "refresh", keys: &["Ctrl+R"], scope: Scope::Panes },
    Binding { action: Action::Copy, name: "copy", keys: &["F5", "c"], scope: Scope::Panes },
    Binding { action: Action::Move, name: "move", keys: &["F6", "m"], scope: Scope::Panes },
    Binding { action: Action::Rename, name: "rename", keys: &["F2", "r"], scope: Scope::Panes },
    Binding { action: Action::Mkdir, name: "mkdir", keys: &["F7", "n"], scope: Scope::Panes },
    Binding {
        action: Action::Delete,
        name: "delete",
        keys: &["F8", "Delete"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::OverwriteMode,
        name: "overwrite_mode",
        keys: &["O"],
        scope: Scope::Both,
    },
    Binding { action: Action::Queue, name: "queue", keys: &["Ctrl+T"], scope: Scope::Both },
    Binding { action: Action::Terminal, name: "terminal", keys: &["Ctrl+O"], scope: Scope::Both },
    Binding {
        action: Action::TerminalSync,
        name: "terminal_sync",
        keys: &["Ctrl+S"],
        scope: Scope::Both,
    },
    Binding {
        action: Action::FocusLeftAddress,
        name: "focus_left_address",
        keys: &["1"],
        scope: Scope::Both,
    },
    Binding { action: Action::FocusLeft, name: "focus_left", keys: &["2"], scope: Scope::Both },
    Binding {
        action: Action::FocusRightAddress,
        name: "focus_right_address",
        keys: &["3"],
        scope: Scope::Both,
    },
    Binding { action: Action::FocusRight, name: "focus_right", keys: &["4"], scope: Scope::Both },
    Binding { action: Action::FocusQueue, name: "focus_queue", keys: &["5"], scope: Scope::Both },
    Binding { action: Action::ErrorLog, name: "error_log", keys: &["E"], scope: Scope::Both },
    Binding { action: Action::Settings, name: "settings", keys: &["F4"], scope: Scope::Both },
    Binding { action: Action::Help, name: "help", keys: &["?"], scope: Scope::Both },
    Binding { action: Action::Quit, name: "quit", keys: &["F10", "q"], scope: Scope::Both },
    Binding {
        action: Action::QueueCancel,
        name: "queue_cancel",
        keys: &["x"],
        scope: Scope::Queue,
    },
    Binding { action: Action::QueueRetry, name: "queue_retry", keys: &["r"], scope: Scope::Queue },
    Binding {
        action: Action::QueueRetryChunked,
        name: "queue_retry_chunked",
        keys: &["R"],
        scope: Scope::Queue,
    },
    Binding { action: Action::QueueClear, name: "queue_clear", keys: &["c"], scope: Scope::Queue },
];

/// Vi mode's keys, which follow vifm's. A key with spaces is a sequence (`d d` is `dd`);
/// one that starts with `:` and has more after it is a command, written as vifm's manual
/// writes it: `:co[py]` is `:co`, `:cop` or `:copy`. A command may come first, to be the
/// key the hints show. No action here takes digits, which are counts.
const VI_BINDINGS: &[Binding] = &[
    Binding {
        action: Action::SwitchPane,
        name: "switch_pane",
        keys: &["Tab", "Space", "Ctrl+W w", "Ctrl+W Ctrl+W"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Up, name: "up", keys: &["Up", "k"], scope: Scope::Both },
    Binding { action: Action::Down, name: "down", keys: &["Down", "j"], scope: Scope::Both },
    Binding {
        action: Action::PageUp,
        name: "page_up",
        keys: &["PgUp", "Ctrl+B"],
        scope: Scope::Both,
    },
    Binding {
        action: Action::PageDown,
        name: "page_down",
        keys: &["PgDn", "Ctrl+F"],
        scope: Scope::Both,
    },
    Binding { action: Action::Home, name: "home", keys: &["g g", "Home"], scope: Scope::Both },
    Binding { action: Action::End, name: "end", keys: &["G", "End"], scope: Scope::Both },
    Binding { action: Action::Enter, name: "enter", keys: &["l", "Enter"], scope: Scope::Panes },
    Binding {
        action: Action::Parent,
        name: "parent",
        keys: &["h", "Backspace"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Mark, name: "tag", keys: &["t"], scope: Scope::Panes },
    Binding { action: Action::MarkAll, name: "select", keys: &[":sel[ect]"], scope: Scope::Panes },
    Binding { action: Action::Filter, name: "filter", keys: &["="], scope: Scope::Panes },
    Binding { action: Action::Sort, name: "sort", keys: &["s", ":sor[t]"], scope: Scope::Panes },
    Binding {
        action: Action::SortReverse,
        name: "sort_reverse",
        keys: &["S"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::ToggleHidden,
        name: "toggle_hidden",
        keys: &["z a"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::ShowHidden,
        name: "show_hidden",
        keys: &["z o"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::HideHidden,
        name: "hide_hidden",
        keys: &["z m"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Goto, name: "goto", keys: &[":cd"], scope: Scope::Panes },
    Binding {
        action: Action::Bookmarks,
        name: "bookmarks",
        keys: &[":bmarks"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::Bookmark,
        name: "bookmark_add",
        keys: &[":bmark"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::Unbookmark,
        name: "bookmark_delete",
        keys: &[":delbmarks"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Remote, name: "remote", keys: &["F9"], scope: Scope::Panes },
    Binding {
        action: Action::Swap,
        name: "swap",
        keys: &["Ctrl+W x", "Ctrl+W Ctrl+X"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Refresh, name: "refresh", keys: &["Ctrl+L"], scope: Scope::Panes },
    Binding { action: Action::Copy, name: "copy", keys: &[":co[py]", "F5"], scope: Scope::Panes },
    Binding { action: Action::Move, name: "move", keys: &[":m[ove]", "F6"], scope: Scope::Panes },
    Binding {
        action: Action::Rename,
        name: "rename",
        keys: &["c w", ":rename", "F2"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Mkdir, name: "mkdir", keys: &[":mkdir", "F7"], scope: Scope::Panes },
    Binding {
        action: Action::Delete,
        name: "delete",
        keys: &["d d", "D D", ":d[elete]", "F8", "Delete"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::OverwriteMode,
        name: "overwrite_mode",
        keys: &["O"],
        scope: Scope::Both,
    },
    Binding { action: Action::Queue, name: "queue", keys: &["Ctrl+T"], scope: Scope::Both },
    Binding {
        action: Action::Terminal,
        name: "terminal",
        keys: &[":sh[ell]", "F3"],
        scope: Scope::Both,
    },
    Binding {
        action: Action::TerminalSync,
        name: "terminal_sync",
        keys: &["Ctrl+S"],
        scope: Scope::Both,
    },
    Binding {
        action: Action::FocusLeft,
        name: "focus_left",
        keys: &["Ctrl+W h", "Ctrl+W Ctrl+H"],
        scope: Scope::Panes,
    },
    Binding {
        action: Action::FocusRight,
        name: "focus_right",
        keys: &["Ctrl+W l", "Ctrl+W Ctrl+L"],
        scope: Scope::Panes,
    },
    Binding { action: Action::Command, name: "command", keys: &[":"], scope: Scope::Panes },
    Binding { action: Action::Search, name: "search", keys: &["/"], scope: Scope::Panes },
    Binding { action: Action::SearchBack, name: "search_back", keys: &["?"], scope: Scope::Panes },
    Binding { action: Action::SearchNext, name: "search_next", keys: &["n"], scope: Scope::Panes },
    Binding { action: Action::SearchPrev, name: "search_prev", keys: &["N"], scope: Scope::Panes },
    Binding { action: Action::ErrorLog, name: "error_log", keys: &["E"], scope: Scope::Both },
    Binding { action: Action::Settings, name: "settings", keys: &["F4"], scope: Scope::Both },
    Binding { action: Action::Help, name: "help", keys: &[":h[elp]", "F1"], scope: Scope::Both },
    Binding {
        action: Action::Quit,
        name: "quit",
        keys: &[":q[uit]", ":qa[ll]", "Z Z", "Z Q", "F10"],
        scope: Scope::Both,
    },
    Binding {
        action: Action::QueueCancel,
        name: "queue_cancel",
        keys: &["x"],
        scope: Scope::Queue,
    },
    Binding { action: Action::QueueRetry, name: "queue_retry", keys: &["r"], scope: Scope::Queue },
    Binding {
        action: Action::QueueRetryChunked,
        name: "queue_retry_chunked",
        keys: &["R"],
        scope: Scope::Queue,
    },
    Binding { action: Action::QueueClear, name: "queue_clear", keys: &["c"], scope: Scope::Queue },
];

/// A vi mode command as written in the table: `:co[py]` is `("co", "copy")`.
fn command_forms(written: &str) -> Option<(&str, String)> {
    let body = written.strip_prefix(':').filter(|b| !b.is_empty())?;
    Some(match body.split_once('[') {
        Some((short, rest)) => (short, format!("{short}{}", rest.trim_end_matches(']'))),
        None => (body, body.to_owned()),
    })
}

/// How a key of the table is shown: `dd` for `d d`, `:co` for `:co[py]`.
fn shown(written: &str) -> String {
    if let Some((short, _)) = command_forms(written) {
        return format!(":{short}");
    }
    let parts: Vec<&str> = written.split(' ').collect();
    if parts.len() > 1 && parts.iter().all(|p| p.chars().count() == 1) {
        parts.concat()
    } else {
        written.to_owned()
    }
}

/// Where keys typed in vi mode have got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// They make up this action's keys.
    Action(Action),
    /// They begin a sequence: wait for the next key.
    Prefix,
    /// They make up nothing.
    Nothing,
}

/// A key with its relevant modifiers (Ctrl, Alt).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Key {
    pub fn from_event(ev: &KeyEvent) -> Self {
        let mut mods = ev.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT);
        let code = match ev.code {
            // Terminals report "Ctrl+U" as either 'u' or 'U' with "Ctrl".
            KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => {
                KeyCode::Char(c.to_ascii_lowercase())
            }
            KeyCode::BackTab => {
                mods |= KeyModifiers::SHIFT;
                KeyCode::Tab
            }
            c => c,
        };
        Self { code, mods }
    }

    /// Parses `F5`, `c`, `E`, `Ctrl+U`, `Alt+x`, `Space`, `PgDn`, ...
    pub fn parse(s: &str) -> Result<Self> {
        let mut mods = KeyModifiers::NONE;
        let mut rest = s;
        loop {
            if let Some(r) = strip_prefix_ci(rest, "ctrl+") {
                mods |= KeyModifiers::CONTROL;
                rest = r;
            } else if let Some(r) = strip_prefix_ci(rest, "alt+") {
                mods |= KeyModifiers::ALT;
                rest = r;
            } else {
                break;
            }
        }
        let mut chars = rest.chars();
        let code = match (chars.next(), chars.next()) {
            (Some(c), None) if mods.contains(KeyModifiers::CONTROL) => {
                KeyCode::Char(c.to_ascii_lowercase())
            }
            (Some(c), None) => KeyCode::Char(c),
            _ => match rest.to_ascii_lowercase().as_str() {
                "tab" => KeyCode::Tab,
                "enter" | "return" => KeyCode::Enter,
                "esc" | "escape" => KeyCode::Esc,
                "backspace" => KeyCode::Backspace,
                "space" => KeyCode::Char(' '),
                "insert" | "ins" => KeyCode::Insert,
                "delete" | "del" => KeyCode::Delete,
                "up" => KeyCode::Up,
                "down" => KeyCode::Down,
                "left" => KeyCode::Left,
                "right" => KeyCode::Right,
                "pgup" | "pageup" => KeyCode::PageUp,
                "pgdn" | "pagedown" => KeyCode::PageDown,
                "home" => KeyCode::Home,
                "end" => KeyCode::End,
                f if f.starts_with('f')
                    && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) =>
                {
                    KeyCode::F(f[1..].parse()?)
                }
                _ => bail!("{}", tr!("keys-unknown-key", key = s)),
            },
        };
        Ok(Self { code, mods })
    }
}

/// The action bound to the key of `ev`; for a full-width character bound to nothing, the
/// action of its ASCII form, which is what the key typed with the input method off.
fn lookup(map: &HashMap<Key, Action>, ev: &KeyEvent) -> Option<Action> {
    let key = Key::from_event(ev);
    map.get(&key).copied().or_else(|| match key.code {
        KeyCode::Char(c) => map.get(&Key { code: KeyCode::Char(halfwidth(c)?), ..key }).copied(),
        _ => None,
    })
}

/// The ASCII character a key gives where a Chinese or Japanese input method gives `c`:
/// most punctuation comes out full-width while one is on (`？` for `?`, `：` for `:`), and
/// `、` and `。` for `/` (or `\`) and `.`.
fn halfwidth(c: char) -> Option<char> {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(u32::from(c) - 0xFEE0),
        '\u{3000}' => Some(' '),
        '、' => Some('/'),
        '。' => Some('.'),
        _ => None,
    }
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, rest) = s.split_at_checked(prefix.len())?;
    (!rest.is_empty() && head.eq_ignore_ascii_case(prefix)).then_some(rest)
}

#[derive(Debug, Clone)]
pub struct Keymap {
    mode: KeyMode,
    panes: HashMap<Key, Action>,
    queue: HashMap<Key, Action>,
    labels: HashMap<Action, String>,
    /// Vi mode: the panes' key sequences, and every sequence's beginnings.
    sequences: HashMap<Vec<Key>, Action>,
    prefixes: HashSet<Vec<Key>>,
    /// Vi mode: each command's shortest and full form.
    commands: Vec<(&'static str, String, Action)>,
    /// Vi mode: each action's first single key, which a window's name shows.
    window_keys: HashMap<Action, String>,
}

impl Default for Keymap {
    fn default() -> Self {
        // The built-in table is valid; an empty override cannot fail.
        Self::new(&BTreeMap::new(), KeyMode::Default).unwrap_or_else(|_| unreachable!())
    }
}

/// Every action's name with its default keys, in the order of the help screen.
pub fn default_keys() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    BINDINGS.iter().map(|b| (b.name, b.keys))
}

/// Every action's name with its keys in vi mode, as the help screen shows them.
pub fn vi_keys() -> impl Iterator<Item = (&'static str, Vec<String>)> {
    VI_BINDINGS.iter().map(|b| (b.name, b.keys.iter().map(|k| shown(k)).collect()))
}

impl Keymap {
    /// Builds the keymap of `mode`: in the default mode, the defaults with the config's
    /// `[keys]` over them; in vi mode, vi's keys, `[keys]` only checked.
    ///
    /// # Errors
    /// Fails on unknown action names, unparsable keys, or a key bound to two actions.
    pub fn new(overrides: &BTreeMap<String, Vec<String>>, mode: KeyMode) -> Result<Self> {
        for name in overrides.keys() {
            if !BINDINGS.iter().any(|b| b.name == name) {
                bail!("{}", tr!("keys-unknown-action", name = name.as_str()));
            }
        }
        let mut map = Self {
            mode,
            panes: HashMap::new(),
            queue: HashMap::new(),
            labels: HashMap::new(),
            sequences: HashMap::new(),
            prefixes: HashSet::new(),
            commands: Vec::new(),
            window_keys: HashMap::new(),
        };
        for b in BINDINGS {
            let keys: Vec<String> = match overrides.get(b.name) {
                Some(keys) => keys.clone(),
                None => b.keys.iter().map(|k| (*k).to_owned()).collect(),
            };
            if let Some(first) = keys.first() {
                map.labels.insert(b.action, first.clone());
            }
            for k in &keys {
                let key = Key::parse(k).map_err(|e| {
                    anyhow::anyhow!("{}", tr!("keys-bad-key", name = b.name, error = e.to_string()))
                })?;
                if matches!(b.scope, Scope::Panes | Scope::Both) {
                    insert_unique(&mut map.panes, key, b, k)?;
                }
                if matches!(b.scope, Scope::Queue | Scope::Both) {
                    insert_unique(&mut map.queue, key, b, k)?;
                }
            }
        }
        if mode == KeyMode::Vi {
            map.vi()?;
        }
        Ok(map)
    }

    /// Replaces the keys with vi mode's.
    fn vi(&mut self) -> Result<()> {
        self.panes.clear();
        self.queue.clear();
        self.labels.clear();
        for b in VI_BINDINGS {
            if let Some(first) = b.keys.first() {
                self.labels.insert(b.action, shown(first));
            }
            for k in b.keys {
                if let Some((short, full)) = command_forms(k) {
                    self.commands.push((short, full, b.action));
                    continue;
                }
                let keys = k.split(' ').map(Key::parse).collect::<Result<Vec<_>>>()?;
                if let [key] = keys[..] {
                    self.window_keys.entry(b.action).or_insert_with(|| KeyLabel(key).to_string());
                    if matches!(b.scope, Scope::Panes | Scope::Both) {
                        insert_unique(&mut self.panes, key, b, k)?;
                    }
                    if matches!(b.scope, Scope::Queue | Scope::Both) {
                        insert_unique(&mut self.queue, key, b, k)?;
                    }
                } else {
                    for n in 1..keys.len() {
                        self.prefixes.insert(keys[..n].to_vec());
                    }
                    self.sequences.insert(keys, b.action);
                }
            }
        }
        Ok(())
    }

    pub fn mode(&self) -> KeyMode {
        self.mode
    }

    pub fn pane_action(&self, ev: &KeyEvent) -> Option<Action> {
        lookup(&self.panes, ev)
    }

    pub fn queue_action(&self, ev: &KeyEvent) -> Option<Action> {
        lookup(&self.queue, ev)
    }

    /// Vi mode: what the keys typed in the panes so far make up. A full-width character
    /// counts as its ASCII form, as in [`Keymap::pane_action`].
    pub fn vi_step(&self, keys: &[Key]) -> Step {
        let ascii: Vec<Key> = keys
            .iter()
            .map(|k| match k.code {
                KeyCode::Char(c) => {
                    halfwidth(c).map_or(*k, |c| Key { code: KeyCode::Char(c), ..*k })
                }
                _ => *k,
            })
            .collect();
        for keys in [keys, &ascii[..]] {
            if let [key] = keys
                && let Some(action) = self.panes.get(key)
            {
                return Step::Action(*action);
            }
            if let Some(action) = self.sequences.get(keys) {
                return Step::Action(*action);
            }
            if self.prefixes.contains(keys) {
                return Step::Prefix;
            }
        }
        Step::Nothing
    }

    /// Vi mode: the action of the command `word` (`co`, `copy`).
    pub fn command(&self, word: &str) -> Option<Action> {
        self.commands
            .iter()
            .find(|(short, full, _)| word.starts_with(short) && full.starts_with(word))
            .map(|(_, _, action)| *action)
    }

    /// The first key bound to `action`, as written in the config (`F5`); in vi mode as
    /// the help shows it (`dd`, `:co`).
    pub fn label(&self, action: Action) -> &str {
        self.labels.get(&action).map_or("", String::as_str)
    }

    /// The key a window's name shows, which focuses it (or, in the terminal's, leaves
    /// it). In vi mode a window has one only where a single key does that: the panes are
    /// reached with `Ctrl+W h` and `Ctrl+W l`, the queue with the key that enters it, the
    /// terminal with its function key.
    pub fn window_key(&self, action: Action) -> &str {
        match (self.mode, action) {
            (KeyMode::Default, action) => self.label(action),
            (KeyMode::Vi, Action::FocusQueue) => self.window_key(Action::Queue),
            (KeyMode::Vi, action) => self.window_keys.get(&action).map_or("", String::as_str),
        }
    }

    /// (keys, description) for the help screen.
    pub fn help(&self) -> Vec<(String, String)> {
        let describe = |name: &str| crate::i18n::text(&help_id(name), std::iter::empty());
        if self.mode == KeyMode::Vi {
            let mut out = vec![(tr!("vi-count-keys"), tr!("vi-count"))];
            out.extend(VI_BINDINGS.iter().map(|b| {
                let keys: Vec<String> = b.keys.iter().map(|k| shown(k)).collect();
                (keys.join(" / "), describe(b.name))
            }));
            return out;
        }
        BINDINGS
            .iter()
            .map(|b| {
                let source = if b.scope == Scope::Queue { &self.queue } else { &self.panes };
                let mut keys: Vec<String> = source
                    .iter()
                    .filter(|(_, a)| **a == b.action)
                    .map(|(k, _)| KeyLabel(*k).to_string())
                    .collect();
                keys.sort();
                keys.dedup();
                (keys.join(" / "), describe(b.name))
            })
            // An action with no key, such as the bookmark star's, is not one to look up.
            .filter(|(keys, _)| !keys.is_empty())
            .collect()
    }
}

/// A key as the config spells it: `Ctrl+W`, `g`.
pub fn key_name(key: Key) -> String {
    KeyLabel(key).to_string()
}

/// A key's label as a sentence names it, in quotation marks: single ones around a single
/// character (`'q'`), double ones around a longer label (`"F5"`, `":co"`). Chinese has its own
/// marks for both. An action with no key has none to quote.
pub fn quoted(label: &str) -> String {
    let single = label.chars().count() == 1;
    match (single, crate::i18n::is_chinese()) {
        _ if label.is_empty() => String::new(),
        (true, false) => format!("'{label}'"),
        (false, false) => format!("\"{label}\""),
        (true, true) => format!("‘{label}’"),
        (false, true) => format!("“{label}”"),
    }
}

/// The Fluent message describing the action named `name` (`key-copy`).
fn help_id(name: &str) -> String {
    format!("key-{name}")
}

/// The Fluent messages describing the actions, for checking they all exist.
#[cfg(test)]
pub fn help_ids() -> impl Iterator<Item = String> {
    BINDINGS.iter().chain(VI_BINDINGS).map(|b| help_id(b.name))
}

fn insert_unique(
    map: &mut HashMap<Key, Action>,
    key: Key,
    b: &Binding,
    written: &str,
) -> Result<()> {
    if let Some(other) = map.insert(key, b.action)
        && other != b.action
    {
        {
            let other_name = BINDINGS
                .iter()
                .chain(VI_BINDINGS)
                .find(|x| x.action == other)
                .map_or("?", |x| x.name);
            bail!(
                "{}",
                tr!("keys-bound-twice", key = written, first = other_name, second = b.name)
            );
        }
    }
    Ok(())
}

/// Displays a key the way the config spells it.
struct KeyLabel(Key);

impl fmt::Display for KeyLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Key { code, mods } = self.0;
        if mods.contains(KeyModifiers::CONTROL) {
            f.write_str("Ctrl+")?;
        }
        if mods.contains(KeyModifiers::ALT) {
            f.write_str("Alt+")?;
        }
        match code {
            KeyCode::Char(' ') => f.write_str("Space"),
            KeyCode::Char(c) if mods.contains(KeyModifiers::CONTROL) => {
                write!(f, "{}", c.to_ascii_uppercase())
            }
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::F(n) => write!(f, "F{n}"),
            KeyCode::PageUp => f.write_str("PgUp"),
            KeyCode::PageDown => f.write_str("PgDn"),
            other => write!(f, "{other:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_in_a_sentence_is_quoted_by_its_length() {
        let all = || ["q", "F5", ":co", ""].map(quoted);
        assert_eq!(all(), ["'q'", "\"F5\"", "\":co\"", ""]);
        crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
        assert_eq!(all(), ["‘q’", "“F5”", "“:co”", ""]);
    }

    fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    /// What a Chinese input method types for `?`, `:`, `/` and `.` while it is on.
    #[test]
    fn full_width_punctuation_acts_as_its_ascii_form() {
        let k = Keymap::default();
        let shift = KeyModifiers::SHIFT;
        assert_eq!(k.pane_action(&ev(KeyCode::Char('？'), shift)), Some(Action::Help));
        assert_eq!(k.queue_action(&ev(KeyCode::Char('？'), shift)), Some(Action::Help));
        assert_eq!(k.pane_action(&ev(KeyCode::Char('：'), shift)), Some(Action::Goto));
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('／'), KeyModifiers::NONE)),
            Some(Action::Filter)
        );
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('、'), KeyModifiers::NONE)),
            Some(Action::Filter)
        );
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('。'), KeyModifiers::NONE)),
            Some(Action::ToggleHidden)
        );
        // A full-width key bound in the config keeps its own action.
        let mut keys = BTreeMap::new();
        keys.insert("quit".to_owned(), vec!["？".to_owned()]);
        let k = Keymap::new(&keys, KeyMode::Default).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(k.pane_action(&ev(KeyCode::Char('？'), shift)), Some(Action::Quit));
    }

    #[test]
    fn default_keys_map_to_their_actions() {
        let k = Keymap::default();
        assert_eq!(k.pane_action(&ev(KeyCode::F(5), KeyModifiers::NONE)), Some(Action::Copy));
        assert_eq!(k.pane_action(&ev(KeyCode::Char('c'), KeyModifiers::NONE)), Some(Action::Copy));
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('u'), KeyModifiers::CONTROL)),
            Some(Action::Swap)
        );
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('U'), KeyModifiers::CONTROL)),
            Some(Action::Swap)
        );
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('E'), KeyModifiers::SHIFT)),
            Some(Action::ErrorLog)
        );
        assert_eq!(k.pane_action(&ev(KeyCode::Char('?'), KeyModifiers::SHIFT)), Some(Action::Help));
        assert_eq!(k.pane_action(&ev(KeyCode::Char(' '), KeyModifiers::NONE)), Some(Action::Mark));
        assert_eq!(k.pane_action(&ev(KeyCode::Delete, KeyModifiers::NONE)), Some(Action::Delete));
        assert_eq!(
            k.pane_action(&ev(KeyCode::Char('r'), KeyModifiers::NONE)),
            Some(Action::Rename)
        );
        // The same key means something else inside the queue.
        assert_eq!(
            k.queue_action(&ev(KeyCode::Char('r'), KeyModifiers::NONE)),
            Some(Action::QueueRetry)
        );
        assert_eq!(
            k.queue_action(&ev(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(Action::QueueCancel)
        );
        assert_eq!(k.queue_action(&ev(KeyCode::Down, KeyModifiers::NONE)), Some(Action::Down));
        assert_eq!(k.pane_action(&ev(KeyCode::Char('x'), KeyModifiers::NONE)), None);
        // A capital, so that it is not turned on by a slip.
        assert_eq!(
            k.queue_action(&ev(KeyCode::Char('O'), KeyModifiers::SHIFT)),
            Some(Action::OverwriteMode)
        );
        assert_eq!(k.pane_action(&ev(KeyCode::Char('o'), KeyModifiers::NONE)), None);
        assert_eq!(k.label(Action::Copy), "F5");
        // "F10" quits and "F9" chooses a remote, as "F10" quits and "F9" opens the menu in mc.
        assert_eq!(k.pane_action(&ev(KeyCode::F(10), KeyModifiers::NONE)), Some(Action::Quit));
        assert_eq!(k.queue_action(&ev(KeyCode::F(10), KeyModifiers::NONE)), Some(Action::Quit));
        assert_eq!(k.pane_action(&ev(KeyCode::F(9), KeyModifiers::NONE)), Some(Action::Remote));
    }

    #[test]
    fn overrides_replace_defaults() {
        let mut o = BTreeMap::new();
        o.insert("copy".to_owned(), vec!["F12".to_owned(), "Alt+c".to_owned()]);
        let k = Keymap::new(&o, KeyMode::Default).unwrap();
        assert_eq!(k.pane_action(&ev(KeyCode::F(12), KeyModifiers::NONE)), Some(Action::Copy));
        assert_eq!(k.pane_action(&ev(KeyCode::Char('c'), KeyModifiers::ALT)), Some(Action::Copy));
        assert_eq!(k.pane_action(&ev(KeyCode::F(5), KeyModifiers::NONE)), None);
        assert_eq!(k.label(Action::Copy), "F12");
    }

    #[test]
    fn bad_overrides_are_rejected() {
        let one = |name: &str, key: &str| {
            let mut o = BTreeMap::new();
            o.insert(name.to_owned(), vec![key.to_owned()]);
            Keymap::new(&o, KeyMode::Default)
        };
        assert!(one("copyy", "F5").is_err());
        assert!(one("copy", "F99").is_err());
        assert!(one("copy", "Hyper+x").is_err());
        let err = one("copy", "m").unwrap_err().to_string();
        assert!(err.contains("`m` is bound to both"), "{err}");
    }

    #[test]
    fn parses_key_names() {
        assert_eq!(
            Key::parse("ctrl+t").unwrap(),
            Key { code: KeyCode::Char('t'), mods: KeyModifiers::CONTROL }
        );
        assert_eq!(Key::parse("PgDn").unwrap().code, KeyCode::PageDown);
        assert_eq!(Key::parse("+").unwrap().code, KeyCode::Char('+'));
        assert_eq!(Key::parse("F12").unwrap().code, KeyCode::F(12));
        assert!(Key::parse("ctr日").is_err(), "no byte slicing inside a character");
    }

    fn vi() -> Keymap {
        Keymap::new(&BTreeMap::new(), KeyMode::Vi).unwrap_or_else(|e| panic!("{e}"))
    }

    fn keys(text: &str) -> Vec<Key> {
        text.split(' ').map(|k| Key::parse(k).unwrap_or_else(|e| panic!("{e}"))).collect()
    }

    #[test]
    fn vi_keys_follow_vifm() {
        let k = vi();
        assert_eq!(k.vi_step(&keys("d")), Step::Prefix);
        assert_eq!(k.vi_step(&keys("d d")), Step::Action(Action::Delete));
        assert_eq!(k.vi_step(&keys("d x")), Step::Nothing);
        assert_eq!(k.vi_step(&keys("g g")), Step::Action(Action::Home));
        assert_eq!(k.vi_step(&keys("G")), Step::Action(Action::End));
        assert_eq!(k.vi_step(&keys("c w")), Step::Action(Action::Rename));
        assert_eq!(k.vi_step(&keys("Ctrl+W x")), Step::Action(Action::Swap));
        assert_eq!(k.vi_step(&keys("Ctrl+W Ctrl+X")), Step::Action(Action::Swap));
        assert_eq!(k.vi_step(&keys("Z Z")), Step::Action(Action::Quit));
        assert_eq!(k.vi_step(&keys(":")), Step::Action(Action::Command));
        assert_eq!(k.vi_step(&keys("：")), Step::Action(Action::Command), "full-width");
        assert_eq!(k.vi_step(&keys("=")), Step::Action(Action::Filter));
        assert_eq!(k.vi_step(&keys("Space")), Step::Action(Action::SwitchPane));
        // Keys the default mode has that mean something else in vifm.
        assert_eq!(k.vi_step(&keys("q")), Step::Nothing);
        assert_eq!(k.vi_step(&keys("m")), Step::Nothing);
        assert_eq!(k.pane_action(&ev(KeyCode::Char('c'), KeyModifiers::NONE)), None);
        assert_eq!(
            k.queue_action(&ev(KeyCode::Char('x'), KeyModifiers::NONE)),
            Some(Action::QueueCancel)
        );
        for (word, action) in [
            ("co", Some(Action::Copy)),
            ("copy", Some(Action::Copy)),
            ("c", None),
            ("copyy", None),
            ("m", Some(Action::Move)),
            ("mkdir", Some(Action::Mkdir)),
            ("q", Some(Action::Quit)),
            ("qa", Some(Action::Quit)),
            ("d", Some(Action::Delete)),
            ("cd", Some(Action::Goto)),
            ("sel", Some(Action::MarkAll)),
            ("se", None),
            ("sor", Some(Action::Sort)),
            ("sh", Some(Action::Terminal)),
            ("h", Some(Action::Help)),
            ("rename", Some(Action::Rename)),
        ] {
            assert_eq!(k.command(word), action, "{word}");
        }
        assert_eq!(k.label(Action::Copy), ":co");
        assert_eq!(k.label(Action::Delete), "dd");
        assert_eq!(k.label(Action::Rename), "cw");
        assert_eq!(k.label(Action::Quit), ":q");
        assert_eq!(k.window_key(Action::Terminal), "F3");
        assert_eq!(k.window_key(Action::FocusQueue), "Ctrl+T");
        assert_eq!(k.window_key(Action::FocusLeft), "");
        assert_eq!(Keymap::default().window_key(Action::FocusLeft), "2");
    }

    /// No single key is also the start of a sequence, which it would hide, and no key is
    /// a digit, which starts a count.
    #[test]
    fn vi_keys_do_not_overlap() {
        let k = vi();
        for prefix in &k.prefixes {
            assert!(!k.panes.contains_key(&prefix[0]), "{}", key_name(prefix[0]));
        }
        for key in k.panes.keys().chain(k.queue.keys()).chain(k.sequences.keys().flatten()) {
            assert!(!matches!(key.code, KeyCode::Char('0'..='9')), "{}", key_name(*key));
        }
    }

    #[test]
    fn vi_mode_checks_keys_but_leaves_them_to_the_default_mode() {
        let mut o = BTreeMap::new();
        o.insert("copy".to_owned(), vec!["y".to_owned()]);
        let k = Keymap::new(&o, KeyMode::Vi).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(k.vi_step(&keys("y")), Step::Nothing);
        o.insert("copy".to_owned(), vec!["NoSuchKey".to_owned()]);
        assert!(Keymap::new(&o, KeyMode::Vi).is_err());
    }

    #[test]
    fn vi_help_lists_every_action_and_counts() {
        let help = vi().help();
        assert_eq!(help.len(), VI_BINDINGS.len() + 1);
        assert!(help.iter().any(|(k, _)| k == "dd / DD / :d / F8 / Delete"), "{help:?}");
    }

    #[test]
    fn help_lists_every_action() {
        let help = Keymap::default().help();
        assert_eq!(help.len(), BINDINGS.iter().filter(|b| !b.keys.is_empty()).count());
        assert!(help.iter().any(|(k, d)| k == "F5 / c" && d.starts_with("Copy")));
    }
}

/// Proofs over every input up to a size, checked by `cargo kani` (see SECURITY.md).
#[cfg(kani)]
mod proofs {
    use super::*;

    /// Any text of up to 7 bytes: never sliced inside a character, and what is left is the
    /// end of it.
    #[kani::proof]
    #[kani::unwind(9)]
    fn prefixes_are_cut_at_character_boundaries() {
        let bytes: [u8; 7] = kani::any();
        let len: usize = kani::any_where(|&n| n <= 7);
        let Ok(text) = std::str::from_utf8(&bytes[..len]) else { return };
        if let Some(rest) = strip_prefix_ci(text, "alt+") {
            assert!(text.ends_with(rest) && rest.len() + 4 == text.len());
        }
    }
}
