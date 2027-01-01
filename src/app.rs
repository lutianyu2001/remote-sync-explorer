//! All interface state and the handling of keys, mouse events and worker results.
//! Nothing here touches the terminal; drawing lives in `ui`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::config::{DropAction, HiddenScope, MultiSelectModifier, UiConfig};
use crate::endpoint::{Address, Endpoint, Scheme};
use crate::event::{BrowseOp, Entry, Event, JobId, JobSnapshot, Mark, PaneId, ReqId};
use crate::exec::Exec;
use crate::hitmap::{HitMap, ScrollbarArea, Target};
use crate::jobs::{Checked, Effect, Engine, JobState, OpKind, Queue, Transfer, same_name};
use crate::keymap::{Action, KeyMode, Keymap, quoted};
use crate::listings::Listings;
use crate::location::{Destination, Location, endpoint_key, remote_colon, safe_name};
use crate::rclone::RpcError;
use crate::rclone::heartbeat::Beat;
use crate::rclone::system_ssh::{LoginNews, SshAnswer, SshQuestion};
use crate::server::{self, RemoteServer};
use crate::ui::text::shown;

mod bookmarks;
mod settings;
mod term;
mod vi;

pub use settings::SettingsPage;
pub use term::{TermState, Terminal};
pub use vi::LineKind;
use vi::ViState;

const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// How long the button is held on a bookmark star before the menu opens.
const LONG_PRESS: Duration = Duration::from_millis(500);
const QUIT_GRACE: Duration = Duration::from_secs(5);
/// How often the unfinished jobs are saved at most while they change.
const SAVE_EVERY: Duration = Duration::from_secs(1);
/// How many times the engine's name flashes once it changed.
const ENGINE_FLASHES: u8 = 3;
const ERROR_LOG_LEN: usize = 100;
const WHEEL_STEP: usize = 3;
/// Default button of the conflict dialog: a stray Enter or double click must not overwrite.
const SKIP: usize = 1;
/// Clicks on a dialog's buttons this soon after it appeared are ignored, so the second
/// click of a double click cannot land on a dialog that opened under the pointer.
const CLICK_GUARD: Duration = Duration::from_millis(300);

/// How long after Esc a digit, `q` or `w` still stands for a function key (see
/// [`App::function_key`]); Midnight Commander waits as long.
const ESC_PREFIX: Duration = Duration::from_secs(1);
/// How long a message stays on the message line, unless a key or click clears it first.
const MESSAGE_SHORT: Duration = Duration::from_secs(5);
/// The same for a failure, which also goes to the error log.
const MESSAGE_LONG: Duration = Duration::from_secs(10);
/// How long the result of a refresh stays under the list.
const REFRESHED_FOR: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Time,
}

impl SortKey {
    fn next(self) -> Self {
        match self {
            Self::Name => Self::Size,
            Self::Size => Self::Time,
            Self::Time => Self::Name,
        }
    }

    /// Names A to Z; sizes and times largest and newest first.
    fn ascending_by_default(self) -> bool {
        self == Self::Name
    }

    pub fn label(self) -> String {
        match self {
            Self::Name => tr!("sort-name"),
            Self::Size => tr!("sort-size"),
            Self::Time => tr!("sort-time"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneStatus {
    Loading,
    Ready,
    Error(String),
}

/// A refresh the user asked for, shown in the row under the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    Running,
    /// Listed at `time` (HH:MM:SS), with the entries that are new, gone or changed since
    /// the listing before; shown while the cursor stays on row `cursor`, for
    /// `REFRESHED_FOR` from `since` (set at the first tick after).
    Done {
        time: String,
        added: usize,
        removed: usize,
        changed: usize,
        cursor: usize,
        since: Option<Instant>,
    },
}

/// How long the message line keeps its message.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Life {
    Short,
    Long,
    /// Until replaced: work under way.
    Lasting,
    /// Short, unless these jobs all finish first: then it says how they went.
    Batch {
        op: OpKind,
        jobs: Vec<JobId>,
    },
}

/// Which listing a pane's entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The latest, or none yet.
    Latest,
    /// An earlier listing, kept from before or kept by a refresh given up.
    Earlier,
    /// An earlier listing whose refresh was given up while the user worked on the
    /// entries: it is made once they are done.
    Held,
    /// An earlier listing whose refresh failed, because the server could not be reached
    /// (`unreachable`) or otherwise. A refresh the user asks for shows the error instead.
    Failed { unreachable: bool },
}

/// One visible row of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Parent,
    Entry(usize),
}

#[derive(Debug, Clone)]
pub struct Pane {
    pub loc: Location,
    pub entries: Vec<Entry>,
    pub view: Vec<Row>,
    pub cursor: usize,
    pub offset: usize,
    pub marks: BTreeSet<Mark>,
    pub generation: u64,
    pub status: PaneStatus,
    pub filter: String,
    pub sort: SortKey,
    pub ascending: bool,
    /// The wheel or a drag scrolled the view away from the cursor: the view stays where it
    /// was scrolled to, the cursor on its entry, until the cursor moves.
    pub detached: bool,
    /// Entry to put the cursor on when the pending listing arrives.
    select: Option<Mark>,
    /// The listing request being worked on. At most one per pane, so a hung remote
    /// occupies one browse worker, not all of them.
    in_flight: Option<u64>,
    pub refresh: Option<Refresh>,
    /// The last listing failed over more than the directory: its server was not reached,
    /// or let nobody in.
    unreachable: bool,
    /// Where the remote's server is by rclone.conf, asked once it is not reached.
    server: Option<RemoteServer>,
    /// When the entries held were listed; `None` while there are none (a directory not
    /// listed yet, or one whose listing failed).
    pub listed_at: Option<jiff::ZonedDateTime>,
    /// Which listing the entries shown are.
    pub shown: Shown,
    /// When the pending listing was asked for.
    loading_since: Option<Instant>,
    /// Whole seconds the pending listing has taken, counted at each tick.
    pub waited: u64,
}

impl Pane {
    fn new(loc: Location) -> Self {
        Self {
            loc,
            entries: Vec::new(),
            view: Vec::new(),
            cursor: 0,
            offset: 0,
            marks: BTreeSet::new(),
            generation: 0,
            status: PaneStatus::Loading,
            filter: String::new(),
            sort: SortKey::Name,
            ascending: true,
            detached: false,
            select: None,
            in_flight: None,
            refresh: None,
            unreachable: false,
            server: None,
            listed_at: None,
            shown: Shown::Latest,
            loading_since: None,
            waited: 0,
        }
    }

    /// The server as the user may change it under the error, `me@box:2222`: while it
    /// cannot be reached, and when there is a host to change.
    pub fn host(&self) -> Option<String> {
        let failed = self.unreachable && matches!(self.status, PaneStatus::Error(_));
        if failed { server::text(&self.loc, self.server.as_ref()) } else { None }
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        match self.view.get(row)? {
            Row::Parent => None,
            Row::Entry(i) => self.entries.get(*i),
        }
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entry(self.cursor)
    }

    pub fn is_marked(&self, row: usize) -> bool {
        self.entry(row).is_some_and(|e| self.marks.contains(&e.mark()))
    }

    /// The marked entries, or the entry under the cursor when nothing is marked.
    pub fn selection(&self) -> Vec<Entry> {
        if self.marks.is_empty() {
            self.current().cloned().into_iter().collect()
        } else {
            self.entries.iter().filter(|e| self.marks.contains(&e.mark())).cloned().collect()
        }
    }

    /// The row of the entry `mark` names: by name and kind, since S3 and others can hold
    /// a file and a directory of one name side by side.
    fn row_of(&self, mark: &Mark) -> Option<usize> {
        (0..self.view.len()).find(|&r| self.entry(r).is_some_and(|e| e.mark() == *mark))
    }

    /// Recomputes the visible rows after a listing, filter, sort or hidden-file change,
    /// keeping the cursor on the same entry when possible.
    fn rebuild(&mut self, show_hidden: bool) {
        let keep = self.select.take().or_else(|| self.current().map(Entry::mark));
        let at_parent = self.view.get(self.cursor) == Some(&Row::Parent);
        let filter = self.filter.to_lowercase();
        let mut idx: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let name = &self.entries[i].name;
                (show_hidden || !name.starts_with('.'))
                    && (filter.is_empty() || name.to_lowercase().contains(&filter))
            })
            .collect();
        let entries = &self.entries;
        idx.sort_by(|&a, &b| {
            let (a, b) = (&entries[a], &entries[b]);
            let by_key = match self.sort {
                SortKey::Name => name_order(&a.name, &b.name),
                SortKey::Size => a.size.cmp(&b.size),
                SortKey::Time => a.mtime.cmp(&b.mtime),
            };
            let by_key = if self.ascending { by_key } else { by_key.reverse() };
            // Directories stay first either way; ties go by name, A to Z.
            b.is_dir.cmp(&a.is_dir).then(by_key).then_with(|| name_order(&a.name, &b.name))
        });
        self.view.clear();
        if self.loc.parent().is_some() {
            self.view.push(Row::Parent);
        }
        self.view.extend(idx.into_iter().map(Row::Entry));
        let visible: BTreeSet<Mark> =
            (0..self.view.len()).filter_map(|r| self.entry(r)).map(Entry::mark).collect();
        self.marks.retain(|m| visible.contains(m));
        self.cursor = match keep.and_then(|mark| self.row_of(&mark)) {
            Some(r) => r,
            None if at_parent => 0,
            None => self.cursor.min(self.view.len().saturating_sub(1)),
        };
    }

    fn move_cursor(&mut self, delta: isize) {
        self.set_cursor(self.cursor.saturating_add_signed(delta));
    }

    /// Puts the cursor on `row` (the last row when past it), bringing it into view.
    fn set_cursor(&mut self, row: usize) {
        self.cursor = row.min(self.view.len().saturating_sub(1));
        self.detached = false;
    }

    /// Sorts by `key`; by the key sorted by already, the other way round.
    fn sort_by(&mut self, key: SortKey, show_hidden: bool) {
        self.ascending =
            if self.sort == key { !self.ascending } else { key.ascending_by_default() };
        self.sort = key;
        self.detached = false;
        self.rebuild(show_hidden);
    }

    /// The first row to show in `height` rows: where the view was scrolled to, or else
    /// so that the cursor is visible.
    pub fn first_shown(&self, height: usize) -> usize {
        if self.detached {
            self.offset.min(self.view.len().saturating_sub(height))
        } else {
            visible_offset(self.offset, self.cursor, height, self.view.len())
        }
    }
}

fn name_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

/// The first row to show so that `cursor` is visible in `height` rows.
pub fn visible_offset(offset: usize, cursor: usize, height: usize, len: usize) -> usize {
    if height == 0 {
        return 0;
    }
    let max = len.saturating_sub(height);
    let offset = offset.min(max);
    if cursor < offset {
        cursor
    } else if cursor >= offset + height {
        cursor + 1 - height
    } else {
        offset
    }
}

/// An operation waiting for confirmation, a conflict check or a drop decision.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub kind: OpKind,
    pub src_dir: Location,
    pub items: Vec<Entry>,
    pub dst_dir: Option<Location>,
    /// Whether a copy or move keeps the source's permissions; `None` where its dialog
    /// does not offer the choice: a delete, or a side that keeps no permissions.
    pub keep_permissions: Option<bool>,
}

impl Plan {
    /// Bytes in the selected files (directory sizes are not known without a scan).
    pub fn file_bytes(&self) -> i64 {
        // Sizes come from the server; a sum past `i64::MAX` must not stop rse.
        self.items.iter().filter(|e| !e.is_dir).fold(0, |n, e| n.saturating_add(e.size.max(0)))
    }

    pub fn dir_count(&self) -> usize {
        self.items.iter().filter(|e| e.is_dir).count()
    }

    pub fn crosses_remotes(&self) -> bool {
        self.dst_dir.as_ref().is_some_and(|d| d.fs != self.src_dir.fs)
    }

    /// The items but those in `skip`; those in `overwrite` replace what the target has
    /// without it being checked again. Both hold lower-cased names, matching how
    /// conflicts are found.
    fn transfers(&self, skip: &BTreeSet<String>, overwrite: &BTreeSet<String>) -> Vec<Transfer> {
        self.items
            .iter()
            .filter(|e| !skip.contains(&e.name.to_lowercase()))
            .map(|e| Transfer {
                kind: self.kind,
                src_dir: self.src_dir.clone(),
                name: e.name.clone(),
                is_dir: e.is_dir,
                dst_dir: self.dst_dir.clone(),
                size: (!e.is_dir).then_some(e.size),
                overwrite: overwrite.contains(&e.name.to_lowercase()),
                keep_permissions: self.keep_permissions == Some(true),
            })
            .collect()
    }

    /// Why this copy or move cannot happen, if it cannot.
    fn invalid_reason(&self) -> Option<String> {
        let dst = self.dst_dir.as_ref()?;
        if *dst == self.src_dir {
            return Some(tr!("same-directory"));
        }
        if self.items.iter().any(|e| e.is_dir && self.src_dir.join(&e.name).contains(dst)) {
            return Some(tr!("into-itself"));
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputPurpose {
    Mkdir,
    Rename(Mark),
    /// `scheme` is the protocol tag in front of the field; the text is what follows
    /// `scheme://`. Without a tag the text is a whole address. On a remote, `within` is
    /// where the pane is and the text only a path on its server ([`Location::path_text`]),
    /// so the server cannot be changed there.
    Goto {
        scheme: Option<Scheme>,
        within: Option<Box<Location>>,
    },
    /// Another host for the active pane's server, which cannot be reached
    /// ([`Pane::host`]), typed in the pane under the error.
    Host,
    /// The password for a server opened by address.
    Login(Box<Address>),
    /// A question from ssh while logging in, such as `me@box's password:`. `remember`:
    /// whether to remember the password, or `None` when that is not offered. `notice`:
    /// why a remembered password did not spare the question, shown under the dialog.
    SshPrompt {
        question: String,
        remember: Option<bool>,
        notice: Option<String>,
    },
}

/// In the ssh question dialog, the "remember password" box comes after OK and Cancel
/// among the clickable areas.
pub const REMEMBER: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    Confirm {
        plan: Plan,
        focus: usize,
    },
    Conflict {
        plan: Plan,
        conflicts: Vec<Entry>,
        index: usize,
        skip: BTreeSet<String>,
        focus: usize,
    },
    /// Queued jobs that found their target taken as they were about to start, each with
    /// what the target has; one is shown at a time.
    JobConflict {
        conflicts: Vec<(JobId, Entry)>,
        index: usize,
        focus: usize,
        /// Whether the job overwriting keeps the source's permissions, as for
        /// [`Plan::keep_permissions`].
        keep: Option<bool>,
    },
    /// Entries an operation was asked for that `dir` no longer has, found as it was
    /// about to be queued. `rest` is the operation on the entries still there, to go on
    /// with if the user chooses; `None` when none is, and the dialog only says so.
    SourceMissing {
        dir: Location,
        missing: Vec<Mark>,
        rest: Option<Plan>,
        focus: usize,
    },
    /// Jobs whose source no longer has their entry, found as they were about to start
    /// or after they failed; one is shown at a time.
    JobSourceMissing {
        jobs: Vec<JobId>,
        index: usize,
        focus: usize,
    },
    Input {
        purpose: InputPurpose,
        text: String,
        cursor: usize,
    },
    Remotes {
        filter: String,
        cursor: usize,
    },
    Drop {
        plan: Plan,
        focus: usize,
        at: (u16, u16),
    },
    /// Quitting would stop `jobs`, running jobs that cannot go on from where they stop.
    Quit {
        jobs: Vec<JobId>,
        focus: usize,
    },
    /// Opening `loc` in `pane` leaves an endpoint `jobs` need, and they cannot go on from
    /// where they stop.
    Leave {
        pane: PaneId,
        loc: Box<Location>,
        jobs: Vec<JobId>,
        focus: usize,
    },
    /// Jobs that failed, retries and all: whether to try them again now, in chunks
    /// (offered when one of them `chunkable`), or later.
    JobFailed {
        jobs: Vec<JobId>,
        chunkable: bool,
        focus: usize,
    },
    Help {
        scroll: usize,
    },
    Errors {
        scroll: usize,
    },
    /// The settings page.
    Settings(Box<SettingsPage>),
    /// Typing a name filter for the active pane.
    Filter,
    /// The bookmarks menu, a half under each address bar; `side` is the half with the
    /// cursor, `cursor` each half's.
    Bookmarks {
        side: PaneId,
        cursor: [usize; 2],
    },
    /// Vi mode: a command or a search typed on the message line.
    Line {
        kind: LineKind,
        text: String,
        cursor: usize,
    },
    /// A login's terminal, [`App::login_term`]: ssh's questions as a terminal shows them,
    /// answered there, until the login ends.
    SshTerminal,
}

/// A login's terminal: what ssh and the server said, and the answer being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginTerm {
    pub login: u64,
    /// What it shows but the answer being typed, as a terminal would get it.
    pub transcript: String,
    pub typed: String,
    /// The answer shows as it is typed, as for yes or no; a terminal shows nothing of a
    /// password or a code.
    pub echo: bool,
    /// A question waits for its answer.
    pub asking: bool,
}

impl LoginTerm {
    fn new(login: u64) -> Self {
        Self { login, transcript: String::new(), typed: String::new(), echo: false, asking: false }
    }

    /// Puts `q` to the user, after why they are asked.
    fn ask(&mut self, q: &SshQuestion) {
        if !self.transcript.is_empty() && !self.transcript.ends_with('\n') {
            self.transcript.push('\n');
        }
        for line in q.notice.iter().flat_map(|n| n.lines()) {
            self.transcript.push_str(line);
            self.transcript.push('\n');
        }
        self.transcript.push_str(q.prompt.trim_end());
        self.transcript.push(' ');
        self.typed.clear();
        self.echo = q.confirm;
        self.asking = true;
    }

    /// Its screen at `rows` by `cols`: the lines that end with the last.
    pub fn screen(&self, rows: u16, cols: u16) -> vt100::Parser {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut parser = vt100::Parser::new(size(rows), size(cols), 0);
        let mut text = self.transcript.clone();
        if self.asking && self.echo {
            text.push_str(&self.typed);
        }
        // Only what can be seen: a server's words control no terminal.
        let shown: String =
            text.chars().map(|c| if c != '\n' && c.is_control() { ' ' } else { c }).collect();
        parser.process(shown.replace('\n', "\r\n").as_bytes());
        parser
    }
}

/// Where the mouse selects text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextArea {
    Terminal(PaneId),
    Login,
}

/// Text being selected with the mouse, from the cell pressed to the one under the pointer,
/// as rows and columns of the screen shown; copied when the button is let go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub area: TextArea,
    pub from: (u16, u16),
    pub to: (u16, u16),
}

impl Selection {
    /// The first cell and the last, in reading order.
    pub fn span(&self) -> ((u16, u16), (u16, u16)) {
        if self.from <= self.to { (self.from, self.to) } else { (self.to, self.from) }
    }

    pub fn holds(&self, row: u16, col: u16) -> bool {
        let (a, b) = self.span();
        (a..=b).contains(&(row, col))
    }
}

impl Dialog {
    /// Whether the dialog acts on entries of a pane, which a refresh must not change
    /// under it: an operation to confirm, a drop's menu, a name or an address typed. The
    /// one saying entries are gone is not: the pane is listed anew to show it.
    fn acts_on_entries(&self) -> bool {
        matches!(
            self,
            Self::Confirm { .. }
                | Self::Conflict { .. }
                | Self::Drop { .. }
                | Self::Input {
                    purpose: InputPurpose::Mkdir
                        | InputPurpose::Rename(_)
                        | InputPurpose::Goto { .. },
                    ..
                }
        )
    }

    /// The box that says whether a copy keeps the source's permissions: where it is
    /// among the clickable areas, after the buttons, and whether it is ticked. `None`
    /// for a dialog without one.
    pub fn permissions_box(&self) -> Option<(usize, bool)> {
        let on = match self {
            Self::Confirm { plan, .. } | Self::Conflict { plan, .. } => plan.keep_permissions?,
            Self::JobConflict { keep, .. } => (*keep)?,
            _ => return None,
        };
        Some((self.buttons().len(), on))
    }

    fn toggle_permissions(&mut self) {
        let keep = match self {
            Self::Confirm { plan, .. } | Self::Conflict { plan, .. } => &mut plan.keep_permissions,
            Self::JobConflict { keep, .. } => keep,
            _ => return,
        };
        if let Some(on) = keep {
            *on = !*on;
        }
    }

    pub fn buttons(&self) -> Vec<String> {
        match self {
            Self::Confirm { plan, .. } => vec![plan.kind.title(), tr!("button-cancel")],
            Self::Conflict { .. } | Self::JobConflict { .. } => {
                Choice::ALL.iter().map(|c| c.label()).collect()
            }
            Self::SourceMissing { rest: Some(_), .. } => {
                vec![tr!("button-skip-missing"), tr!("button-cancel")]
            }
            Self::SourceMissing { rest: None, .. } => vec![tr!("button-ok")],
            Self::JobSourceMissing { .. } => {
                vec![tr!("button-skip"), tr!("button-skip-all"), tr!("button-keep-failed")]
            }
            Self::Drop { plan, .. } => drop_buttons(plan.keep_permissions.is_some(), 0),
            Self::Quit { .. } => vec![tr!("button-stop-and-quit"), tr!("button-back")],
            Self::Leave { .. } => vec![tr!("button-pause-and-leave"), tr!("button-stay")],
            Self::Input { .. } => vec![tr!("button-ok"), tr!("button-cancel")],
            Self::JobFailed { chunkable, .. } => {
                let mut buttons = vec![tr!("button-retry-now")];
                if *chunkable {
                    buttons.push(tr!("button-retry-chunked"));
                }
                buttons.push(tr!("button-later"));
                buttons
            }
            Self::Remotes { .. }
            | Self::Help { .. }
            | Self::Errors { .. }
            | Self::Settings(_)
            | Self::Filter
            | Self::Bookmarks { .. }
            | Self::SshTerminal
            | Self::Line { .. } => Vec::new(),
        }
    }

    fn focus_mut(&mut self) -> Option<&mut usize> {
        match self {
            Self::Confirm { focus, .. }
            | Self::Conflict { focus, .. }
            | Self::JobConflict { focus, .. }
            | Self::SourceMissing { focus, .. }
            | Self::JobSourceMissing { focus, .. }
            | Self::Drop { focus, .. }
            | Self::JobFailed { focus, .. }
            | Self::Quit { focus, .. }
            | Self::Leave { focus, .. } => Some(focus),
            _ => None,
        }
    }

    pub fn focus(&self) -> Option<usize> {
        match self {
            Self::Confirm { focus, .. }
            | Self::Conflict { focus, .. }
            | Self::JobConflict { focus, .. }
            | Self::SourceMissing { focus, .. }
            | Self::JobSourceMissing { focus, .. }
            | Self::Drop { focus, .. }
            | Self::JobFailed { focus, .. }
            | Self::Quit { focus, .. }
            | Self::Leave { focus, .. } => Some(*focus),
            _ => None,
        }
    }
}

/// The buttons of the conflict dialogs, always all five, so that none moves while the
/// dialog is open. The "all" ones act on the conflict shown and those after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Overwrite,
    Skip,
    OverwriteAll,
    SkipAll,
    Cancel,
}

impl Choice {
    const ALL: [Self; 5] =
        [Self::Overwrite, Self::Skip, Self::OverwriteAll, Self::SkipAll, Self::Cancel];

    fn label(self) -> String {
        match self {
            Self::Overwrite => tr!("button-overwrite"),
            Self::Skip => tr!("button-skip"),
            Self::OverwriteAll => tr!("button-overwrite-all"),
            Self::SkipAll => tr!("button-skip-all"),
            Self::Cancel => tr!("button-cancel"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Panes,
    /// The active pane's address bar: Enter edits it.
    Address,
    Queue,
    /// The active pane's terminal, under it: every key but the one leaving it goes to its
    /// shell.
    Terminal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropTarget {
    pub pane: PaneId,
    /// The directory row hovered, if the drop goes into a subdirectory.
    pub row: Option<usize>,
    pub dst: Location,
    pub valid: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Drag {
    Idle,
    /// Left button down on an entry, not moved yet. `mark` identifies the entry (`None`
    /// for `..`), because a reload can move rows before the mouse moves.
    Pressed {
        pane: PaneId,
        row: usize,
        mark: Option<Mark>,
        at: (u16, u16),
    },
    Dragging {
        src: PaneId,
        src_dir: Location,
        items: Vec<Entry>,
        at: (u16, u16),
        target: Option<DropTarget>,
    },
    /// Left button down on a pane's scrollbar thumb, or on its track, which put the thumb
    /// there: moving the pointer moves the thumb, wherever the pointer is on the screen,
    /// until the button is released. `grab` is how many rows below the thumb's top the
    /// pointer holds it.
    Scrollbar {
        pane: PaneId,
        grab: u16,
    },
    /// Left button down on a pane's bookmark star since `since`: released there soon, a
    /// click; held for [`LONG_PRESS`], it opens the bookmarks menu.
    Star {
        pane: PaneId,
        since: Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitState {
    Running,
    /// Waiting for stopped jobs to end before exiting.
    Stopping {
        deadline: Instant,
    },
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub time: String,
    pub message: String,
}

enum Pending {
    Mkdir {
        dir: Location,
        name: String,
    },
    Rename {
        dir: Location,
        new_name: String,
        is_dir: bool,
    },
    /// Listing `dir` to see that nothing else there has the name `old` is renamed to.
    RenameCheck {
        dir: Location,
        old: Mark,
        new_name: String,
    },
    /// Listing the source of an operation about to be queued, to see that it still has
    /// the entries asked for.
    SourceCheck(Plan),
    /// Listing the target of an operation about to be queued, for names it has.
    Probe(Plan),
    /// Listing the source of a job, for its check number `check`; then `dst`, its
    /// target, if given.
    JobSource {
        id: JobId,
        check: u64,
        dst: Option<Location>,
    },
    /// Listing the target of a job about to start, for its check number `check`.
    JobCheck {
        id: JobId,
        check: u64,
    },
    /// Obscuring a password before opening `path` on `endpoint` in `pane`.
    Login {
        pane: PaneId,
        endpoint: Endpoint,
        path: String,
    },
    /// Removing a moved directory's empty source; reload `dir` afterwards.
    Cleanup {
        dir: Location,
    },
}

/// Starting state for `App::new`.
pub struct AppInit {
    pub ui: UiConfig,
    pub keymap: Keymap,
    pub max_concurrent: usize,
    pub left: Location,
    pub right: Location,
    /// Remote names and their backend types.
    pub remotes: Vec<(String, String)>,
    pub home: PathBuf,
    pub cwd: PathBuf,
    /// The jobs left unfinished last time, queued again.
    pub saved: Vec<Transfer>,
    /// Where the unfinished jobs are saved; `None` saves nothing.
    pub queue_file: Option<PathBuf>,
    /// Whether the terminal may be opened (`--no-terminal` turns it off).
    pub terminal: bool,
    /// How failed jobs are tried again.
    pub retry: crate::jobs::RetryPolicy,
    /// Whether the dialogs of copies and moves start with permissions kept.
    pub keep_permissions: bool,
    /// Where the settings are from, for the settings page.
    pub settings: crate::settings::Source,
    /// The bookmarks, and the file they are kept in.
    pub bookmarks: crate::bookmarks::Bookmarks,
}

pub struct App {
    pub panes: [Pane; 2],
    pub active: PaneId,
    pub focus: Focus,
    pub queue: Queue,
    pub queue_cursor: usize,
    /// The jobs whose details the transfer window shows, and of those the ones that show
    /// every redo, not the last three alone.
    pub queue_details: HashSet<JobId>,
    pub queue_all_redos: HashSet<JobId>,
    pub dialog: Option<Dialog>,
    pub drag: Drag,
    pub hitmap: HitMap,
    pub errors: VecDeque<LogEntry>,
    /// The message line; set with `say` and the like, which time it.
    pub status: Option<String>,
    /// When the message appeared (stamped at the first tick after), and how long it stays.
    status_since: Option<Instant>,
    status_life: Life,
    pub remotes: Vec<String>,
    /// Backend type of each remote, for the protocol tag.
    pub remote_types: HashMap<String, String>,
    /// Whether dot files are shown, but on the servers of `hidden_on`.
    pub show_hidden: bool,
    /// The servers the key changed it on, by `endpoint_key` (`HiddenScope::Server`).
    hidden_on: HashMap<String, bool>,
    pub ui: UiConfig,
    /// Whether the dialogs of copies and moves start with permissions kept.
    keep_permissions: bool,
    pub keymap: Keymap,
    pub spinner: usize,
    pub quit: QuitState,
    /// Time zone for modification times; `None` means local time.
    pub display_tz: Option<jiff::tz::TimeZone>,
    /// The version shown at the right of the key hints.
    pub version: &'static str,
    exec: Exec,
    home: PathBuf,
    cwd: PathBuf,
    next_gen: u64,
    /// Directories listed this session, shown at once when a pane opens one again.
    listings: Listings,
    /// The servers whose master connection has a keepalive unanswered, by fs name.
    beats: HashMap<String, Beat>,
    /// The time of the last tick, for what counts down.
    pub clock: Instant,
    next_req: ReqId,
    pending: HashMap<ReqId, Pending>,
    /// Obscured passwords of servers opened by address this session, by login.
    passwords: HashMap<Endpoint, String>,
    /// Questions from ssh waiting for an answer, oldest first; the first is shown when no
    /// other dialog is.
    ssh_prompts: VecDeque<(SshQuestion, crossbeam_channel::Sender<Option<SshAnswer>>)>,
    /// Where the answer to the question shown goes, and which login asked it.
    ssh_reply: Option<(u64, crossbeam_channel::Sender<Option<SshAnswer>>)>,
    /// The terminal of a login that asked something there, until the login ends.
    pub login_term: Option<LoginTerm>,
    pub selection: Option<Selection>,
    /// Text for the terminal's clipboard, which the event loop takes there.
    pub copied: Option<String>,
    /// Jobs that found their target taken, with what it has, oldest first; asked about
    /// once no other dialog is open.
    job_conflicts: Vec<(JobId, Entry)>,
    /// Jobs whose source no longer has their entry, oldest first; asked about once no
    /// other dialog is open.
    job_missing: Vec<JobId>,
    /// Jobs that failed, retries and all, oldest first; the user is asked whether to try
    /// them again once no other dialog is open.
    job_failures: Vec<JobId>,
    last_click: Option<((u16, u16), Instant)>,
    /// When Esc was last pressed by itself, for `ESC_PREFIX`.
    esc_at: Option<Instant>,
    /// Vi mode: keys typed toward an action, and the last search.
    vi: ViState,
    /// When the current dialog (or conflict step) appeared, for `CLICK_GUARD`.
    dialog_since: Option<Instant>,
    queue_file: Option<PathBuf>,
    /// The unfinished jobs as last saved, and when.
    saved: Vec<Transfer>,
    saved_at: Option<Instant>,
    /// Asking about leaving an endpoint, waiting for the dialog open now to close.
    leave_pending: Option<Dialog>,
    /// The engine of copies between two endpoints, by [`pair`].
    engines: HashMap<(String, String), Engine>,
    engines_asked: HashSet<(String, String)>,
    /// The engine between the panes last known, kept while the one now is found out, and
    /// the ticks its name still flashes since it changed.
    engine_seen: Option<Engine>,
    engine_flash: u8,
    /// The endpoints that could not be reached when last tried, by `endpoint_key`.
    lost: HashSet<String>,
    /// Each pane's terminal, under it, while open; by pane, so a swap takes them along.
    pub terminals: [Option<Terminal>; 2],
    /// Whether each pane and its terminal keep to one directory (off until asked for).
    pub term_sync: [bool; 2],
    /// Whether the terminal may be opened at all.
    terminal_allowed: bool,
    /// Where the settings are from, and the file the settings page writes.
    settings: crate::settings::Source,
    /// The bookmarks, and the file they are kept in.
    pub bookmarks: crate::bookmarks::Bookmarks,
}

impl App {
    pub fn new(init: AppInit, exec: Exec) -> Self {
        let passwords = [&init.left, &init.right]
            .into_iter()
            .filter_map(|l| l.endpoint.as_ref())
            .filter_map(|ep| Some((ep.login(), ep.pass.clone()?)))
            .collect();
        let mut app = Self {
            panes: [Pane::new(init.left.clone()), Pane::new(init.right.clone())],
            active: 0,
            focus: Focus::Panes,
            queue: Queue::new(init.max_concurrent),
            queue_cursor: 0,
            queue_details: HashSet::new(),
            queue_all_redos: HashSet::new(),
            dialog: None,
            drag: Drag::Idle,
            hitmap: HitMap::default(),
            errors: VecDeque::new(),
            status: None,
            status_since: None,
            status_life: Life::Short,
            remotes: init.remotes.iter().map(|(name, _)| name.clone()).collect(),
            remote_types: init.remotes.into_iter().collect(),
            show_hidden: init.ui.show_hidden,
            hidden_on: HashMap::new(),
            ui: init.ui,
            keymap: init.keymap,
            spinner: 0,
            quit: QuitState::Running,
            display_tz: None,
            version: env!("CARGO_PKG_VERSION"),
            exec,
            home: init.home,
            cwd: init.cwd,
            next_gen: 1,
            listings: Listings::default(),
            beats: HashMap::new(),
            clock: Instant::now(),
            next_req: 1,
            pending: HashMap::new(),
            passwords,
            ssh_prompts: VecDeque::new(),
            ssh_reply: None,
            login_term: None,
            selection: None,
            copied: None,
            job_conflicts: Vec::new(),
            job_missing: Vec::new(),
            job_failures: Vec::new(),
            last_click: None,
            esc_at: None,
            vi: ViState::default(),
            dialog_since: None,
            queue_file: init.queue_file,
            saved: init.saved.clone(),
            saved_at: None,
            leave_pending: None,
            engines: HashMap::new(),
            engines_asked: HashSet::new(),
            engine_seen: None,
            engine_flash: 0,
            lost: HashSet::new(),
            terminals: [None, None],
            term_sync: [false; 2],
            terminal_allowed: init.terminal,
            keep_permissions: init.keep_permissions,
            settings: init.settings,
            bookmarks: init.bookmarks,
        };
        app.queue.set_retry(init.retry);
        app.navigate(0, init.left);
        app.navigate(1, init.right);
        let effects = app.queue.push(init.saved);
        app.run_effects(effects);
        app
    }

    /// Saves the unfinished jobs when they changed since they were last saved: at most
    /// every `SAVE_EVERY` unless `now` is `None`, as when quitting.
    pub fn save_queue(&mut self, now: Option<Instant>) {
        if let (Some(now), Some(at)) = (now, self.saved_at)
            && now.saturating_duration_since(at) < SAVE_EVERY
        {
            return;
        }
        self.saved_at = now;
        let unfinished = self.queue.unfinished();
        if unfinished == self.saved {
            return;
        }
        if let Some(path) = &self.queue_file
            && let Err(e) = crate::state::save_queue(path, &unfinished)
        {
            let path = path.display().to_string();
            self.log_error(tr!("queue-not-saved", path = path, error = e.to_string()));
        }
        self.saved = unfinished;
    }

    /// The workers, for tests that wait until they are at rest.
    #[cfg(test)]
    pub fn exec(&self) -> &Exec {
        &self.exec
    }

    /// Hands the workers back for shutdown.
    pub fn into_exec(self) -> Exec {
        self.exec
    }

    pub fn handle(&mut self, event: Event, now: Instant) {
        let before = dialog_identity(self.dialog.as_ref());
        self.dispatch(event, now);
        self.save_queue(Some(now));
        self.watch_engine();
        // The pane lists its server again, or has: there is no host to change.
        if matches!(self.dialog, Some(Dialog::Input { purpose: InputPurpose::Host, .. }))
            && self.panes[self.active].host().is_none()
        {
            self.dialog = None;
        }
        if self.dialog.is_none() {
            self.dialog = self.leave_pending.take();
        }
        self.sync_ssh_prompt();
        self.sync_job_conflicts();
        self.sync_job_missing();
        self.sync_job_failures();
        self.hold_refreshes();
        let after = dialog_identity(self.dialog.as_ref());
        if after != before {
            self.dialog_since = after.is_some().then_some(now);
        }
    }

    fn dispatch(&mut self, event: Event, now: Instant) {
        match event {
            Event::Key(key) => self.on_key(key, now),
            Event::Mouse(m) => self.on_mouse(m, now),
            Event::Resize(..) => {}
            Event::Tick => self.on_tick(now),
            Event::Listed { generation, result } => self.on_listed(generation, Some(result)),
            Event::ListSkipped { generation } => self.on_listed(generation, None),
            Event::OpDone { req, result } => self.on_op_done(req, result),
            Event::Probed { req, result } => self.on_probed(req, result),
            Event::Server { fs, server } => {
                for p in self.panes.iter_mut().filter(|p| p.loc.fs == fs) {
                    p.server.clone_from(&server);
                }
            }
            Event::Remotes(result) => match result {
                Ok(r) => {
                    self.remotes = r.iter().map(|(name, _)| name.clone()).collect();
                    self.remote_types = r.into_iter().collect();
                }
                Err(e) => self.log_error(tr!("listing-remotes-failed", error = e.to_string())),
            },
            Event::Obscured { req, result } => self.on_obscured(req, result),
            Event::Login(LoginNews::Script(host)) => {
                self.show(tr!("login-script-running", host = host), Life::Long);
            }
            Event::Login(LoginNews::Ended(login)) => self.login_ended(login),
            Event::Heartbeat { names, beat } => {
                for name in names {
                    match beat {
                        Some(beat) => self.beats.insert(name, beat),
                        None => self.beats.remove(&name),
                    };
                }
            }
            Event::SshPrompt { question, reply } => self.ssh_prompts.push_back((question, reply)),
            Event::Jobs(snaps) => self.on_jobs(snaps, now),
            Event::JobStarted { id, engine, resumable, chunkable } => {
                self.queue.started(id, engine, resumable, chunkable);
            }
            Event::Engine { endpoints, engine } => {
                self.engines.insert(pair(endpoints.0, endpoints.1), engine);
            }
            Event::Shell { req, result } => self.on_shell(req, result, now),
            Event::TermOutput { id, bytes } => self.on_term_output(id, &bytes, now),
            Event::TermClosed { id } => self.on_term_closed(id),
            Event::TermIdle { id, idle } => self.on_term_idle(id, idle, now),
            Event::TermWhere { id, idle, dirs } => self.on_term_where(id, idle, dirs, now),
        }
    }

    /// The engine of copies between the endpoints the panes show, once it is known.
    pub fn pane_engine(&self) -> Option<Engine> {
        let (a, b) = (&self.panes[0].loc, &self.panes[1].loc);
        self.engines.get(&pair(endpoint_key(a), endpoint_key(b))).copied()
    }

    /// Has the engine's name flash when it is another one than before.
    fn watch_engine(&mut self) {
        let Some(engine) = self.pane_engine() else { return };
        if self.engine_seen.replace(engine).is_some_and(|before| before != engine) {
            self.engine_flash = 2 * ENGINE_FLASHES;
        }
    }

    /// Whether the engine's name is shown plain now, in the off half of a flash. Each half
    /// is a tick long, the first one on, as the change comes in the middle of a tick.
    pub fn engine_plain(&self) -> bool {
        self.engine_flash % 2 == 1
    }

    /// Asks which engine copies between the panes, once for each pair of endpoints.
    fn ask_engine(&mut self) {
        let (a, b) = (&self.panes[0].loc, &self.panes[1].loc);
        if self.engines_asked.insert(pair(endpoint_key(a), endpoint_key(b))) {
            self.exec.engine(a.clone(), b.clone());
        }
    }

    /// Stores what the last frame drew and adopts its scroll offsets.
    pub fn set_hitmap(&mut self, hitmap: HitMap) {
        for (pane, area) in self.panes.iter_mut().zip(&hitmap.panes) {
            pane.offset = area.offset;
        }
        self.hitmap = hitmap;
        self.terminal_resize();
    }

    fn page(&self, pane: PaneId) -> usize {
        usize::from(self.hitmap.panes[pane].list.height).max(1)
    }

    // ----- navigation -------------------------------------------------------------

    /// The panes' locations.
    fn shown(&self) -> Vec<Location> {
        self.panes.iter().map(|p| p.loc.clone()).collect()
    }

    /// Opens `loc` in `pane`. When that leaves an endpoint that running jobs need and they
    /// cannot go on from where they stop, the user is asked first.
    fn navigate(&mut self, pane: PaneId, loc: Location) {
        if endpoint_key(&loc) != endpoint_key(&self.panes[pane].loc) {
            let mut shown = self.shown();
            shown[pane] = loc.clone();
            let jobs = self.queue.interrupted_by(&shown);
            if !jobs.is_empty() {
                let leave = Dialog::Leave { pane, loc: Box::new(loc), jobs, focus: 1 };
                // A login or a question of ssh's may be open: it waits for that.
                if self.dialog.is_some() {
                    self.leave_pending = Some(leave);
                } else {
                    self.dialog = Some(leave);
                }
                return;
            }
        }
        self.go(pane, loc);
    }

    /// Opens `loc` in `pane`, pausing the jobs that lose an endpoint and starting those
    /// that have theirs now.
    fn go(&mut self, pane: PaneId, loc: Location) {
        self.panes[pane].loc = loc;
        let show_hidden = self.shows_hidden(pane);
        let kept = self.listings.get(&self.panes[pane].loc).cloned();
        let p = &mut self.panes[pane];
        p.entries.clear();
        p.view.clear();
        p.marks.clear();
        p.filter.clear();
        p.cursor = 0;
        p.offset = 0;
        p.detached = false;
        p.refresh = None;
        p.server = None;
        p.select = None;
        p.shown = if kept.is_some() { Shown::Earlier } else { Shown::Latest };
        p.listed_at = None;
        match kept {
            // Shown at once, while it is listed anew.
            Some(kept) => {
                p.entries = kept.entries;
                p.listed_at = Some(kept.at);
                p.rebuild(show_hidden);
            }
            // `..` stays while the listing runs, so the way back is open before it returns.
            None if p.loc.parent().is_some() => p.view.push(Row::Parent),
            None => {}
        }
        let loc = p.loc.clone();
        self.terminal_follow(pane, &loc, Instant::now());
        self.request_listing(pane);
        let effects = self.queue.set_shown(self.shown());
        self.run_effects(effects);
        self.ask_engine();
        self.queue_cursor = self.queue_cursor.min(self.queue.visible().len().saturating_sub(1));
    }

    /// A refresh the user asked for: as `reload`, and says under the list how it went.
    fn refresh(&mut self, pane: PaneId) {
        self.panes[pane].refresh = Some(Refresh::Running);
        self.reload(pane);
    }

    /// Lists the pane's location again, keeping what is shown until the result arrives.
    /// While the user works on the entries shown, the refresh waits until they are done
    /// (one the user asked for does not).
    fn reload(&mut self, pane: PaneId) {
        if self.holds_refresh(pane) {
            self.panes[pane].shown = Shown::Held;
            return;
        }
        if self.panes[pane].select.is_none() {
            self.panes[pane].select = self.panes[pane].current().map(Entry::mark);
        }
        self.request_listing(pane);
    }

    /// Before an endpoint that could not be reached is tried again: how it is reached, and
    /// with it the engine of copies from and to it, is found out anew.
    fn reconnect(&mut self, pane: PaneId) {
        let key = endpoint_key(&self.panes[pane].loc);
        if !self.lost.remove(&key) {
            return;
        }
        self.exec.reconnect(&self.panes[pane].loc);
        self.engines.retain(|(a, b), _| *a != key && *b != key);
        self.engines_asked.retain(|(a, b)| *a != key && *b != key);
        self.ask_engine();
    }

    fn request_listing(&mut self, pane: PaneId) {
        self.reconnect(pane);
        let generation = self.next_gen;
        self.next_gen += 1;
        let p = &mut self.panes[pane];
        p.generation = generation;
        p.status = PaneStatus::Loading;
        p.loading_since = Some(Instant::now());
        p.waited = 0;
        self.exec.set_wanted([self.panes[0].generation, self.panes[1].generation]);
        // With a listing already running, the new one is sent when that one returns.
        if self.panes[pane].in_flight.is_none() {
            self.send_listing(pane);
        }
    }

    fn send_listing(&mut self, pane: PaneId) {
        let p = &mut self.panes[pane];
        p.in_flight = Some(p.generation);
        self.exec.list(p.generation, p.loc.clone());
    }

    fn reload_showing(&mut self, dirs: &[Location], select: Option<&Mark>) {
        // A directory changed: what was kept of it is out of date, unless a pane lists
        // it anew now.
        for dir in dirs {
            if !self.panes.iter().any(|p| p.loc == *dir) {
                self.listings.forget(dir);
            }
        }
        for pane in 0..2 {
            if dirs.contains(&self.panes[pane].loc) {
                if let Some(mark) = select {
                    self.panes[pane].select = Some(mark.clone());
                }
                self.reload(pane);
            }
        }
    }

    /// Lists `dir` again where a pane shows it, after an operation found that the
    /// entries shown are not there any more. It is not held while the user works on the
    /// entries, who decides by what the pane then shows, and it says what changed.
    fn relist_found_changed(&mut self, dir: &Location) {
        for pane in 0..2 {
            if self.panes[pane].loc == *dir {
                self.panes[pane].refresh = Some(Refresh::Running);
            }
        }
        self.reload_showing(std::slice::from_ref(dir), None);
    }

    /// A listing returned (`None`: the worker skipped it as no longer wanted).
    fn on_listed(&mut self, generation: u64, result: Option<Result<Vec<Entry>, RpcError>>) {
        let Some(pane) = self.panes.iter().position(|p| p.in_flight == Some(generation)) else {
            return;
        };
        self.panes[pane].in_flight = None;
        let (Some(result), true) = (result, self.panes[pane].generation == generation) else {
            // Outdated: the pane moved on meanwhile, so list what it shows now, unless
            // its refresh was given up.
            if self.panes[pane].status == PaneStatus::Loading {
                self.send_listing(pane);
            }
            return;
        };
        let show_hidden = self.shows_hidden(pane);
        let p = &mut self.panes[pane];
        p.loading_since = None;
        p.waited = 0;
        match result {
            Ok(mut entries) => {
                let listed = entries.len();
                entries.retain(|e| safe_name(&e.name));
                let left_out = listed - entries.len();
                // What changed is told when the user asked, or saw an earlier listing.
                let changes = (p.refresh == Some(Refresh::Running) || p.shown != Shown::Latest)
                    .then(|| changes(&p.entries, &entries, show_hidden));
                let now = jiff::ZonedDateTime::now();
                self.listings.keep(p.loc.clone(), entries.clone(), now.clone());
                p.entries = entries;
                p.listed_at = Some(now);
                p.shown = Shown::Latest;
                p.status = PaneStatus::Ready;
                p.unreachable = false;
                p.rebuild(show_hidden);
                p.refresh = changes.map(|(added, removed, changed)| Refresh::Done {
                    time: jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string(),
                    added,
                    removed,
                    changed,
                    cursor: p.cursor,
                    since: None,
                });
                if left_out > 0 {
                    let dir = shown(&p.loc.to_string()).into_owned();
                    self.fail(tr!("names-unsafe", count = left_out, dir = dir));
                }
            }
            Err(e)
                if p.listed_at.is_some()
                    && p.shown != Shown::Latest
                    && p.refresh != Some(Refresh::Running)
                    && !is_about_directory(&e) =>
            {
                // The earlier listing stays: the user keeps what they see, and is told.
                let unreachable = !p.loc.is_local();
                p.shown = Shown::Failed { unreachable };
                p.status = PaneStatus::Ready;
                p.refresh = None;
                let loc = p.loc.clone();
                if unreachable {
                    self.lost.insert(endpoint_key(&loc));
                }
                let msg = with_hint(&e.message);
                self.log_error(tr!("listing-failed", dir = loc.to_string(), error = msg.as_str()));
            }
            Err(e) => {
                p.refresh = None;
                p.entries.clear();
                p.listed_at = None;
                p.shown = Shown::Latest;
                p.select = None;
                p.rebuild(show_hidden);
                if is_about_directory(&e) {
                    self.listings.forget(&p.loc);
                }
                let p = &mut self.panes[pane];
                let msg = with_hint(&e.message);
                p.status = PaneStatus::Error(msg.clone());
                let loc = p.loc.clone();
                p.unreachable = !loc.is_local() && !is_about_directory(&e);
                if p.unreachable {
                    self.lost.insert(endpoint_key(&loc));
                    if loc.endpoint.is_none() {
                        self.exec.server(loc.fs.clone());
                    }
                }
                // Possibly a wrong password: ask again next time instead of reusing it.
                if let Some(ep) = &loc.endpoint {
                    self.passwords.remove(&ep.login());
                }
                self.log_error(tr!("listing-failed", dir = loc.to_string(), error = msg.as_str()));
            }
        }
    }

    fn enter(&mut self, pane: PaneId, row: usize) {
        let p = &self.panes[pane];
        match p.view.get(row) {
            Some(Row::Parent) => self.go_parent(pane),
            Some(Row::Entry(_)) => {
                if let Some(e) = p.entry(row).filter(|e| e.is_dir) {
                    let loc = p.loc.join(&e.name);
                    self.navigate(pane, loc);
                }
            }
            None => {}
        }
    }

    fn go_parent(&mut self, pane: PaneId) {
        if let Some((parent, name)) = self.panes[pane].loc.parent() {
            self.navigate(pane, parent.clone());
            self.panes[pane].select = Some(Mark { is_dir: true, name });
            // A listing kept from before is shown already: the cursor goes on the
            // directory left now, not when the new listing arrives.
            if self.panes[pane].loc == parent && self.panes[pane].listed_at.is_some() {
                let show_hidden = self.shows_hidden(pane);
                self.panes[pane].rebuild(show_hidden);
            }
        }
    }

    /// Whether the user works on `pane`'s entries: some are marked, or a drag or a dialog
    /// that acts on entries is under way. Moving the cursor, scrolling and filtering do
    /// not count.
    fn operating_on(&self, pane: PaneId) -> bool {
        !self.panes[pane].marks.is_empty()
            || matches!(self.drag, Drag::Dragging { .. })
            || self.dialog.as_ref().is_some_and(Dialog::acts_on_entries)
    }

    /// Whether a refresh of `pane` waits until the user is done with its entries: it
    /// shows entries, the user works on them, and did not ask for the refresh.
    fn holds_refresh(&self, pane: PaneId) -> bool {
        let p = &self.panes[pane];
        p.listed_at.is_some() && p.refresh != Some(Refresh::Running) && self.operating_on(pane)
    }

    /// Gives up the refresh of a pane the user works on, keeping the entries shown, and
    /// makes it once the user is done.
    fn hold_refreshes(&mut self) {
        let mut given_up = false;
        for pane in 0..self.panes.len() {
            if self.holds_refresh(pane) {
                let generation = self.next_gen;
                let p = &mut self.panes[pane];
                if p.status == PaneStatus::Loading {
                    // The listing under way is no longer wanted, and is stopped.
                    p.generation = generation;
                    p.status = PaneStatus::Ready;
                    p.loading_since = None;
                    p.waited = 0;
                    p.shown = Shown::Held;
                    self.next_gen += 1;
                    given_up = true;
                }
            } else if self.panes[pane].shown == Shown::Held {
                self.panes[pane].shown = Shown::Earlier;
                self.reload(pane);
            }
        }
        if given_up {
            self.exec.set_wanted([self.panes[0].generation, self.panes[1].generation]);
        }
    }

    fn rebuild_all(&mut self) {
        for pane in 0..self.panes.len() {
            let show_hidden = self.shows_hidden(pane);
            self.panes[pane].rebuild(show_hidden);
        }
    }

    /// How the keepalives of the server `pane` shows stand, while one is unanswered.
    pub fn beat(&self, pane: PaneId) -> Option<&Beat> {
        let fs = &self.panes[pane].loc.fs;
        let name = &fs[..remote_colon(fs)?];
        self.beats.get(name)
    }

    /// Whether `pane` shows dot files.
    fn shows_hidden(&self, pane: PaneId) -> bool {
        let here = self.hidden_on.get(&endpoint_key(&self.panes[pane].loc));
        here.copied().unwrap_or(self.show_hidden)
    }

    /// Shows or hides the dot files where the key does: on the server `pane` shows, or in
    /// both panes.
    fn set_hidden(&mut self, pane: PaneId, on: bool) {
        if self.shows_hidden(pane) == on {
            return;
        }
        match self.ui.hidden_scope {
            HiddenScope::Server => {
                self.hidden_on.insert(endpoint_key(&self.panes[pane].loc), on);
            }
            HiddenScope::Both => self.show_hidden = on,
        }
        self.rebuild_all();
    }

    // ----- keys -------------------------------------------------------------------

    /// `key` as the function key it stands for where a terminal or a keyboard has none, as
    /// in Midnight Commander: Alt with 1 to 9 is F1 to F9, with 0 F10, with q F11, with w
    /// F12, and so is each of them pressed within `ESC_PREFIX` of an Esc that closed no
    /// dialog (which first does what Esc does). A key the user's bindings name keeps its own meaning with Alt, and
    /// the terminal under a pane gets every key as it is.
    fn function_key(&mut self, key: KeyEvent, now: Instant) -> KeyEvent {
        let after_esc =
            self.esc_at.take().is_some_and(|at| now.saturating_duration_since(at) < ESC_PREFIX);
        if self.focus == Focus::Terminal && self.dialog.is_none() {
            return key;
        }
        if key.code == KeyCode::Esc && key.modifiers.is_empty() {
            // An "Esc" that closes a dialog is only that: the key after it is often a
            // window's number.
            self.esc_at = self.dialog.is_none().then_some(now);
            return key;
        }
        let number = match key.code {
            KeyCode::Char('0') => 10,
            KeyCode::Char(c @ '1'..='9') => c as u8 - b'0',
            KeyCode::Char('q') => 11,
            KeyCode::Char('w') => 12,
            _ => return key,
        };
        let bound = || self.keymap.pane_action(&key).or(self.keymap.queue_action(&key)).is_some();
        let stands = match key.modifiers {
            KeyModifiers::ALT => !bound(),
            // In vi mode a digit after "Esc" starts a count.
            KeyModifiers::NONE => after_esc && self.keymap.mode() == KeyMode::Default,
            _ => false,
        };
        if stands { KeyEvent::new(KeyCode::F(number), KeyModifiers::NONE) } else { key }
    }

    fn on_key(&mut self, key: KeyEvent, now: Instant) {
        self.selection = None;
        if self.quit != QuitState::Running {
            return;
        }
        let key = self.function_key(key, now);
        self.status = None;
        if key.code == KeyCode::Esc && self.drag != Drag::Idle {
            self.drag = Drag::Idle;
            return;
        }
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if self.dialog.is_some() {
            // A login's terminal takes "Ctrl+C" as a terminal does: it gives the login up.
            if ctrl_c && self.dialog != Some(Dialog::SshTerminal) {
                self.dialog = None;
            } else if matches!(self.dialog, Some(Dialog::Bookmarks { .. })) {
                self.bookmarks_key(key);
            } else {
                self.dialog_key(key, now);
            }
            return;
        }
        if self.focus == Focus::Terminal {
            if self.keymap.pane_action(&key) == Some(Action::Terminal) {
                self.toggle_terminal();
            } else {
                self.terminal_key(&key);
            }
            return;
        }
        if ctrl_c {
            self.action(Action::Quit, now);
            return;
        }
        if self.focus == Focus::Queue {
            if key.code == KeyCode::Esc {
                self.focus = Focus::Panes;
            } else if let Some(action) = self.keymap.queue_action(&key) {
                self.queue_action(action, now);
            }
            return;
        }
        if self.focus == Focus::Address {
            match key.code {
                KeyCode::Enter => self.action(Action::Goto, now),
                KeyCode::Esc => self.focus = Focus::Panes,
                // The entries' keys wait for the entries.
                _ => {
                    if let Some(action) =
                        self.keymap.pane_action(&key).filter(|a| works_in_address_bar(*a))
                    {
                        self.action(action, now);
                    }
                }
            }
            return;
        }
        if self.keymap.mode() == KeyMode::Vi {
            self.vi_key(key, now);
            return;
        }
        if key.code == KeyCode::Esc {
            self.panes[self.active].marks.clear();
            return;
        }
        if let Some(action) = self.keymap.pane_action(&key) {
            self.action(action, now);
        }
    }

    fn queue_action(&mut self, action: Action, now: Instant) {
        let len = self.queue.visible().len();
        let last = len.saturating_sub(1);
        let id = self.queue.visible().get(self.queue_cursor).map(|j| j.id);
        match action {
            Action::Up => self.queue_cursor = self.queue_cursor.saturating_sub(1),
            Action::Down => self.queue_cursor = (self.queue_cursor + 1).min(last),
            Action::PageUp => self.queue_cursor = self.queue_cursor.saturating_sub(8),
            Action::PageDown => self.queue_cursor = (self.queue_cursor + 8).min(last),
            Action::Home => self.queue_cursor = 0,
            Action::End => self.queue_cursor = last,
            Action::QueueCancel => {
                if let Some(id) = id {
                    let effects = self.queue.cancel(id);
                    self.run_effects(effects);
                }
            }
            // A done job is done again.
            Action::QueueRetry => {
                let done = self.queue.visible().get(self.queue_cursor).map(|j| j.state.clone());
                if let Some(id) = id {
                    let effects = if done == Some(JobState::Done) {
                        self.queue.redo(id)
                    } else {
                        self.queue.retry(id)
                    };
                    self.run_effects(effects);
                }
            }
            Action::QueueRetryChunked => {
                let Some(job) = self.queue.visible().get(self.queue_cursor).copied() else {
                    return;
                };
                if job.chunkable() {
                    let effects = self.queue.retry_chunked(job.id);
                    self.run_effects(effects);
                } else {
                    let key = quoted(self.keymap.label(Action::QueueRetry));
                    self.say(tr!("job-not-chunkable", job = job_label(job), key = key));
                }
            }
            Action::QueueClear => {
                self.queue.clear_finished();
                let ids: HashSet<JobId> = self.queue.jobs.iter().map(|j| j.id).collect();
                self.queue_details.retain(|id| ids.contains(id));
                self.queue_all_redos.retain(|id| ids.contains(id));
                self.queue_cursor =
                    self.queue_cursor.min(self.queue.visible().len().saturating_sub(1));
            }
            Action::Queue => self.focus = Focus::Panes,
            other => self.action(other, now),
        }
    }

    /// Runs an action from a key or a click on the key hints.
    #[allow(clippy::too_many_lines, reason = "one arm per action")]
    pub fn action(&mut self, action: Action, now: Instant) {
        let pane = self.active;
        let rows_per_page = self.page(pane);
        match action {
            Action::SwitchPane => self.active = 1 - self.active,
            Action::Up => self.panes[pane].move_cursor(-1),
            Action::Down => self.panes[pane].move_cursor(1),
            Action::PageUp => {
                self.panes[pane].move_cursor(-isize::try_from(rows_per_page).unwrap_or(1));
            }
            Action::PageDown => {
                self.panes[pane].move_cursor(isize::try_from(rows_per_page).unwrap_or(1));
            }
            Action::Home => self.panes[pane].set_cursor(0),
            Action::End => self.panes[pane].set_cursor(usize::MAX),
            // The error covers the entries: "Enter" is for the host under it.
            Action::Enter if !self.hitmap.panes[pane].host.is_empty() => self.edit_host(pane),
            Action::Enter => self.enter(pane, self.panes[pane].cursor),
            Action::Parent => self.go_parent(pane),
            Action::Mark => {
                let p = &mut self.panes[pane];
                if let Some(mark) = p.current().map(Entry::mark) {
                    toggle(&mut p.marks, mark);
                }
                p.move_cursor(1);
            }
            Action::MarkAll => {
                let p = &mut self.panes[pane];
                let all: BTreeSet<Mark> =
                    (0..p.view.len()).filter_map(|r| p.entry(r)).map(Entry::mark).collect();
                p.marks = if p.marks == all { BTreeSet::new() } else { all };
            }
            Action::Filter => self.dialog = Some(Dialog::Filter),
            Action::Sort | Action::SortReverse => {
                let show_hidden = self.shows_hidden(pane);
                let p = &mut self.panes[pane];
                let key = if action == Action::Sort { p.sort.next() } else { p.sort };
                p.sort_by(key, show_hidden);
                self.say(tr!("sorted-by", key = self.panes[pane].sort.label()));
            }
            Action::ToggleHidden => self.set_hidden(pane, !self.shows_hidden(pane)),
            Action::ShowHidden => self.set_hidden(pane, true),
            Action::HideHidden => self.set_hidden(pane, false),
            Action::Bookmark => self.bookmark(None),
            Action::Unbookmark => self.bookmark(Some(false)),
            Action::Bookmarks => self.open_bookmarks(),
            Action::Command => self.open_line(LineKind::Command),
            Action::Search => self.open_line(LineKind::Search),
            Action::SearchBack => self.open_line(LineKind::SearchBack),
            Action::SearchNext | Action::SearchPrev => {
                self.vi_action(action, None, now);
            }
            Action::Goto => self.dialog = Some(self.goto_dialog(pane)),
            Action::Remote => {
                self.exec.remotes();
                self.dialog = Some(Dialog::Remotes { filter: String::new(), cursor: 0 });
            }
            Action::Terminal => self.toggle_terminal(),
            Action::TerminalSync => self.toggle_terminal_sync(self.active, now),
            Action::Swap => {
                self.terminal_swapped();
                self.panes.swap(0, 1);
                self.terminal_focus_check();
                self.exec.set_wanted([self.panes[0].generation, self.panes[1].generation]);
            }
            Action::Refresh => self.refresh(pane),
            Action::Copy => self.start_transfer(OpKind::Copy),
            Action::Move => self.start_transfer(OpKind::Move),
            Action::Delete => self.start_delete(),
            Action::Rename => {
                if let Some(e) = self.panes[pane].current() {
                    let name = e.name.clone();
                    self.dialog = Some(input(InputPurpose::Rename(e.mark()), name));
                } else {
                    self.say(tr!("rename-nothing"));
                }
            }
            Action::Mkdir => self.dialog = Some(input(InputPurpose::Mkdir, String::new())),
            Action::OverwriteMode => {
                self.queue.overwrite = !self.queue.overwrite;
                self.say(if self.queue.overwrite {
                    tr!("overwrite-on")
                } else {
                    tr!("overwrite-off")
                });
            }
            Action::Queue | Action::FocusQueue => {
                self.focus = Focus::Queue;
                self.queue_cursor =
                    self.queue_cursor.min(self.queue.visible().len().saturating_sub(1));
            }
            Action::ErrorLog => self.dialog = Some(Dialog::Errors { scroll: 0 }),
            Action::Settings => self.open_settings(),
            Action::Help => self.dialog = Some(Dialog::Help { scroll: 0 }),
            Action::Quit => {
                let jobs = self.queue.interrupted_by(&[]);
                if jobs.is_empty() {
                    self.stop_and_quit(now);
                } else {
                    self.dialog = Some(Dialog::Quit { jobs, focus: 1 });
                }
            }
            Action::FocusLeft | Action::FocusRight => {
                self.focus = Focus::Panes;
                self.active = usize::from(action == Action::FocusRight);
            }
            Action::FocusLeftAddress | Action::FocusRightAddress => {
                self.focus = Focus::Address;
                self.active = usize::from(action == Action::FocusRightAddress);
            }
            Action::QueueCancel
            | Action::QueueRetry
            | Action::QueueRetryChunked
            | Action::QueueClear => {}
        }
    }

    // ----- dialogs ----------------------------------------------------------------

    #[allow(clippy::too_many_lines, reason = "one arm per kind of dialog")]
    fn dialog_key(&mut self, key: KeyEvent, now: Instant) {
        let Some(mut dialog) = self.dialog.take() else { return };
        match &mut dialog {
            Dialog::Line { kind, text, cursor } => {
                if !self.line_key(*kind, text, cursor, key, now) {
                    return;
                }
            }
            Dialog::Filter => {
                let pane = self.active;
                match key.code {
                    KeyCode::Esc => {
                        self.panes[pane].filter.clear();
                        self.rebuild_all();
                        return;
                    }
                    KeyCode::Enter => return,
                    KeyCode::Backspace => {
                        self.panes[pane].filter.pop();
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.panes[pane].filter.push(c);
                    }
                    KeyCode::Up => self.panes[pane].move_cursor(-1),
                    KeyCode::Down => self.panes[pane].move_cursor(1),
                    // The entries scroll while the filter is typed, as they do without it.
                    KeyCode::PageUp => self.action(Action::PageUp, now),
                    KeyCode::PageDown => self.action(Action::PageDown, now),
                    KeyCode::Home => self.action(Action::Home, now),
                    KeyCode::End => self.action(Action::End, now),
                    _ => {}
                }
                self.rebuild_all();
            }
            Dialog::Input { purpose, text, cursor } => match key.code {
                KeyCode::Esc => return,
                KeyCode::Enter => {
                    self.submit_input(dialog);
                    return;
                }
                KeyCode::Tab => {
                    if let InputPurpose::SshPrompt { remember: Some(r), .. } = purpose {
                        *r = !*r;
                    }
                }
                _ => edit_input(purpose, text, cursor, key),
            },
            Dialog::Remotes { filter, cursor } => match key.code {
                KeyCode::Esc => return,
                KeyCode::Enter => {
                    let choice = self.remote_choices(filter).get(*cursor).cloned();
                    if let Some(loc) = choice.map(|(_, loc)| loc) {
                        self.navigate(self.active, loc);
                    }
                    return;
                }
                KeyCode::Up => *cursor = cursor.saturating_sub(1),
                KeyCode::Down => {
                    *cursor =
                        (*cursor + 1).min(self.remote_choices(filter).len().saturating_sub(1));
                }
                KeyCode::Backspace => {
                    filter.pop();
                    *cursor = 0;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    filter.push(c);
                    *cursor = 0;
                }
                _ => {}
            },
            Dialog::Help { scroll } | Dialog::Errors { scroll } => match key.code {
                KeyCode::Up | KeyCode::Char('k') => *scroll = scroll.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *scroll = (*scroll + 1).min(self.hitmap.scroll_max);
                }
                KeyCode::PageUp => *scroll = scroll.saturating_sub(10),
                KeyCode::PageDown => *scroll = (*scroll + 10).min(self.hitmap.scroll_max),
                _ => return,
            },
            Dialog::Settings(page) => {
                if !self.settings_key(page, key) {
                    return;
                }
            }
            Dialog::SshTerminal => self.login_term_key(key),
            Dialog::Confirm { .. }
            | Dialog::Conflict { .. }
            | Dialog::JobConflict { .. }
            | Dialog::SourceMissing { .. }
            | Dialog::JobSourceMissing { .. }
            | Dialog::JobFailed { .. }
            | Dialog::Drop { .. }
            | Dialog::Quit { .. }
            | Dialog::Bookmarks { .. }
            | Dialog::Leave { .. } => {
                if !self.button_key(&mut dialog, key, now) {
                    return;
                }
            }
        }
        self.dialog = Some(dialog);
    }

    /// A key for a dialog of buttons; whether the dialog stays open.
    fn button_key(&mut self, dialog: &mut Dialog, key: KeyEvent, now: Instant) -> bool {
        let n = dialog.buttons().len();
        // The quit key again goes, as the first button does.
        let leaves = matches!(dialog, Dialog::Quit { .. } | Dialog::Leave { .. });
        if leaves && self.keymap.pane_action(&key) == Some(Action::Quit) {
            self.press_button(std::mem::replace(dialog, Dialog::Filter), 0, now);
            return false;
        }
        match key.code {
            KeyCode::Esc => return false,
            KeyCode::Enter => {
                let focus = dialog.focus().unwrap_or(0);
                self.press_button(std::mem::replace(dialog, Dialog::Filter), focus, now);
                return false;
            }
            KeyCode::Left | KeyCode::BackTab | KeyCode::Up => {
                if let Some(f) = dialog.focus_mut() {
                    *f = (*f + n - 1) % n;
                }
            }
            KeyCode::Right | KeyCode::Tab | KeyCode::Down => {
                if let Some(f) = dialog.focus_mut() {
                    *f = (*f + 1) % n;
                }
            }
            KeyCode::Char(' ') => dialog.toggle_permissions(),
            _ => {}
        }
        true
    }

    /// The protocol a location is reached by (`sftp`, `s3`, …); `None` for local paths
    /// and remotes of unknown type.
    pub fn protocol(&self, loc: &Location) -> Option<String> {
        if let Some(ep) = &loc.endpoint {
            return Some(ep.scheme.name().to_owned());
        }
        if loc.is_local() {
            return None;
        }
        let name = loc.fs.trim_end_matches(':');
        let name = name.split(',').next().unwrap_or(name);
        match name.strip_prefix(':') {
            Some(backend) => Some(backend.to_owned()),
            None => self.remote_types.get(name).filter(|t| !t.is_empty()).cloned(),
        }
    }

    /// Go to for `pane`: its whole address on the local disk; on a remote or a server only
    /// the path, so that the server cannot be changed there.
    fn goto_dialog(&self, pane: PaneId) -> Dialog {
        let loc = &self.panes[pane].loc;
        if loc.is_local() {
            let (scheme, text) = loc.address();
            input(InputPurpose::Goto { scheme, within: None }, text)
        } else {
            let within = Some(Box::new(loc.clone()));
            input(InputPurpose::Goto { scheme: None, within }, loc.path_text())
        }
    }

    /// Edits the host of `pane`'s server, under the error that it cannot be reached.
    fn edit_host(&mut self, pane: PaneId) {
        if let Some(host) = self.panes[pane].host() {
            self.active = pane;
            self.focus = Focus::Panes;
            self.dialog = Some(input(InputPurpose::Host, host));
        }
    }

    /// Opens `pane`'s path on the server `text` names; on the same one, tries again.
    fn change_host(&mut self, pane: PaneId, text: String) {
        let p = &self.panes[pane];
        if p.host().as_deref() == Some(text.trim()) {
            self.refresh(pane);
            return;
        }
        match server::changed(&p.loc, p.server.as_ref(), &text) {
            Ok(Destination::Ready(loc)) => self.navigate(pane, loc),
            Ok(Destination::Login(address)) => self.log_in(pane, address),
            Err(e) => {
                self.say(e);
                self.dialog = Some(input(InputPurpose::Host, text));
            }
        }
    }

    /// Whether the text being edited differs from the active pane's address, or its host.
    pub fn address_edited(&self, purpose: &InputPurpose, text: &str) -> bool {
        let loc = &self.panes[self.active].loc;
        match purpose {
            InputPurpose::Goto { within: Some(_), .. } => loc.path_text() != text.trim(),
            InputPurpose::Goto { scheme, within: None } => {
                loc.address() != (*scheme, text.trim().to_owned())
            }
            InputPurpose::Host => self.panes[self.active].host().as_deref() != Some(text.trim()),
            _ => false,
        }
    }

    /// Where the Go to text (with no tag) leads, when it names a ready location.
    pub fn input_location(&self, purpose: &InputPurpose, text: &str) -> Option<Location> {
        match purpose {
            InputPurpose::Goto { within: Some(loc), .. } => Some(loc.with_path_text(text)),
            InputPurpose::Goto { scheme: None, within: None } => {
                match Location::parse_address(text, None, &self.home, &self.cwd).ok()? {
                    Destination::Ready(loc) => Some(loc),
                    Destination::Login(_) => None,
                }
            }
            _ => None,
        }
    }

    /// The protocol tag for the Go to field: the tag itself, or the protocol the typed
    /// address leads to.
    pub fn input_protocol(&self, purpose: &InputPurpose, text: &str) -> Option<String> {
        match purpose {
            InputPurpose::Goto { within: Some(loc), .. } => self.protocol(loc),
            InputPurpose::Goto { scheme: Some(s), .. } => Some(s.name().to_owned()),
            InputPurpose::Goto { scheme: None, .. } => {
                match Location::parse_address(text, None, &self.home, &self.cwd).ok()? {
                    Destination::Ready(loc) => self.protocol(&loc),
                    Destination::Login(a) => Some(a.endpoint.scheme.name().to_owned()),
                }
            }
            InputPurpose::Login(_)
            | InputPurpose::Host
            | InputPurpose::SshPrompt { .. }
            | InputPurpose::Mkdir
            | InputPurpose::Rename(_) => None,
        }
    }

    /// The remote picker's choices for a filter: local home first, then the remotes.
    pub fn remote_choices(&self, filter: &str) -> Vec<(String, Location)> {
        let f = filter.to_lowercase();
        std::iter::once((tr!("remote-local"), Location::local(&self.home)))
            .chain(self.remotes.iter().map(|r| (format!("{r}:"), Location::remote_root(r))))
            .filter(|(label, _)| f.is_empty() || label.to_lowercase().contains(&f))
            .collect()
    }

    fn submit_input(&mut self, dialog: Dialog) {
        let Dialog::Input { purpose, text, .. } = dialog else { return };
        let pane = self.active;
        let dir = self.panes[pane].loc.clone();
        // Done with the address bar: back to the entries.
        if matches!(purpose, InputPurpose::Goto { .. }) && self.focus == Focus::Address {
            self.focus = Focus::Panes;
        }
        match purpose {
            // An unchanged address reloads, like the address bar's button.
            InputPurpose::Goto { .. } if !self.address_edited(&purpose, &text) => {
                self.refresh(pane);
            }
            InputPurpose::Goto { within: Some(loc), .. } => {
                self.navigate(pane, loc.with_path_text(&text));
            }
            InputPurpose::Goto { scheme, within: None } => {
                match Location::parse_address(&text, scheme, &self.home, &self.cwd) {
                    Ok(Destination::Ready(loc)) => self.navigate(pane, loc),
                    Ok(Destination::Login(address)) => self.log_in(pane, address),
                    Err(e) => self.say(e),
                }
            }
            InputPurpose::Host => self.change_host(pane, text),
            InputPurpose::Login(mut address) => {
                address.password = Some(text);
                self.log_in(pane, *address);
            }
            InputPurpose::SshPrompt { remember, .. } => {
                if let Some((_, reply)) = self.ssh_reply.take() {
                    let _ = reply.send(Some(SshAnswer { text, remember: remember == Some(true) }));
                }
            }
            InputPurpose::Mkdir => {
                if let Err(e) = check_name(&text, &self.panes[pane]) {
                    self.say(e);
                    return;
                }
                let req = self.req(Pending::Mkdir { dir: dir.clone(), name: text.clone() });
                self.exec.op(req, BrowseOp::Mkdir(dir.join(&text)));
            }
            InputPurpose::Rename(old) => {
                if text == old.name {
                    return;
                }
                // Overwrite mode renames onto an existing name.
                let overwrite = self.queue.overwrite;
                let checked = if overwrite {
                    valid_name(&text)
                } else {
                    check_name(&text, &self.panes[pane])
                };
                if let Err(e) = checked {
                    self.say(e);
                    return;
                }
                if overwrite {
                    self.rename(dir, &old, text);
                } else {
                    // The pane may have listed the directory before an entry of the new
                    // name appeared there, which the rename would replace: ask the server.
                    let req =
                        self.req(Pending::RenameCheck { dir: dir.clone(), old, new_name: text });
                    self.exec.probe(req, dir);
                }
            }
        }
    }

    fn rename(&mut self, dir: Location, old: &Mark, new_name: String) {
        let is_dir = old.is_dir;
        let op = BrowseOp::Rename { from: dir.join(&old.name), to: dir.join(&new_name), is_dir };
        let req = self.req(Pending::Rename { dir, new_name, is_dir });
        self.exec.op(req, op);
    }

    /// The directory was listed for a rename: it goes ahead unless the entry has gone,
    /// which a dialog says, or another entry there has the new name, in any case.
    fn on_rename_checked(
        &mut self,
        dir: Location,
        old: &Mark,
        new_name: String,
        result: Result<Vec<Entry>, RpcError>,
    ) {
        if self.quit != QuitState::Running {
            return;
        }
        let entries = match result {
            Ok(entries) => entries,
            // The directory itself has gone.
            Err(e) if is_not_found(&e) => Vec::new(),
            Err(e) => {
                self.fail(tr!("probe-failed", error = with_hint(&e.message)));
                return;
            }
        };
        if !entries.iter().any(|e| e.mark() == *old) {
            self.relist_found_changed(&dir);
            if self.dialog.is_some() {
                // Never replace a dialog the user is looking at.
                let name = shown(&old.name).into_owned();
                self.fail(tr!("rename-missing", name = name, dir = shown(&dir.to_string())));
            } else {
                let missing = vec![old.clone()];
                self.dialog = Some(Dialog::SourceMissing { dir, missing, rest: None, focus: 0 });
            }
            return;
        }
        match entries.iter().find(|e| same_name(&e.name, &new_name) && e.mark() != *old) {
            // Overwrite mode, if it came on meanwhile, renames onto it.
            Some(e) if !self.queue.overwrite => {
                self.fail(tr!("name-exists", name = shown(&e.name)));
                // The pane did not show it.
                self.relist_found_changed(&dir);
            }
            _ => self.rename(dir, old, new_name),
        }
    }

    /// Opens a server by address once its password is settled: a known one is reused,
    /// a missing one is asked for, and a typed one is obscured for rclone first.
    fn log_in(&mut self, pane: PaneId, address: Address) {
        let Address { mut endpoint, path, password } = address;
        let Some(clear) = password else {
            if let Some(pass) = self.passwords.get(&endpoint.login()) {
                endpoint.pass = Some(pass.clone());
                self.navigate(pane, Location::on(endpoint, &path));
            } else {
                let address = Address { endpoint, path, password: None };
                self.dialog = Some(input(InputPurpose::Login(Box::new(address)), String::new()));
            }
            return;
        };
        if clear.is_empty() {
            self.navigate(pane, Location::on(endpoint, &path));
            return;
        }
        let req = self.req(Pending::Login { pane, endpoint, path });
        self.exec.obscure(req, clear);
    }

    /// Shows the oldest question from ssh once no other dialog is open, and answers
    /// `None` (cancel) when its dialog goes away without an answer. While a login's
    /// terminal is open, only that login's questions are shown, and the terminal stays
    /// until the login ends.
    fn sync_ssh_prompt(&mut self) {
        let showing = matches!(
            &self.dialog,
            Some(
                Dialog::Input { purpose: InputPurpose::SshPrompt { .. }, .. } | Dialog::SshTerminal
            )
        );
        if !showing && let Some((_, reply)) = self.ssh_reply.take() {
            let _ = reply.send(None);
            if let Some(term) = &mut self.login_term {
                term.asking = false;
            }
        }
        let free = self.dialog.is_none() || matches!(self.dialog, Some(Dialog::SshTerminal));
        if self.ssh_reply.is_none() && free {
            let open = self.login_term.as_ref().map(|t| t.login);
            let next = self.ssh_prompts.iter().position(|(q, _)| open.is_none_or(|l| q.login == l));
            if let Some((q, reply)) = next.and_then(|i| self.ssh_prompts.remove(i)) {
                self.dialog = Some(if q.in_terminal {
                    let term = self.login_term.get_or_insert_with(|| LoginTerm::new(q.login));
                    term.ask(&q);
                    Dialog::SshTerminal
                } else {
                    let purpose = InputPurpose::SshPrompt {
                        question: q.prompt.trim().to_owned(),
                        remember: q.can_remember.then_some(false),
                        notice: q.notice.clone(),
                    };
                    input(purpose, String::new())
                });
                self.ssh_reply = Some((q.login, reply));
            }
        }
        if self.dialog.is_none() && self.login_term.is_some() {
            self.dialog = Some(Dialog::SshTerminal);
        }
    }

    /// A key in a login's terminal: typed into the answer, which Enter sends; Esc or
    /// Ctrl+C gives the login up.
    fn login_term_key(&mut self, key: KeyEvent) {
        let Some(term) = self.login_term.as_mut().filter(|t| t.asking) else { return };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let answer = match key.code {
            KeyCode::Enter => {
                Some(SshAnswer { text: std::mem::take(&mut term.typed), remember: false })
            }
            KeyCode::Esc => None,
            KeyCode::Char('c') if ctrl => None,
            KeyCode::Char('u') if ctrl => {
                term.typed.clear();
                return;
            }
            KeyCode::Char(c) if !ctrl => {
                term.typed.push(c);
                return;
            }
            KeyCode::Backspace => {
                term.typed.pop();
                return;
            }
            _ => return,
        };
        if let Some(a) = answer.as_ref().filter(|_| term.echo) {
            term.transcript.push_str(&a.text);
        }
        term.transcript.push_str(if answer.is_some() { "\n" } else { "^C\n" });
        term.typed.clear();
        term.asking = false;
        if let Some((_, reply)) = self.ssh_reply.take() {
            let _ = reply.send(answer);
        }
    }

    /// The text `sel` covers, as it is shown now.
    fn selected_text(&self, sel: &Selection) -> Option<String> {
        let (_, rect, first) = *self.hitmap.text.iter().find(|(a, ..)| *a == sel.area)?;
        let ((r0, c0), (r1, c1)) = sel.span();
        let between =
            |screen: &vt100::Screen| screen.contents_between(first + r0, c0, first + r1, c1 + 1);
        match sel.area {
            TextArea::Login => {
                let term = self.login_term.as_ref()?;
                Some(between(term.screen(rect.height, rect.width).screen()))
            }
            TextArea::Terminal(pane) => match &self.terminals[pane].as_ref()?.state {
                TermState::Running(session) => Some(between(session.screen())),
                TermState::Opening(_) => None,
            },
        }
    }

    /// `login` is over: its terminal closes, and what it still asked is not asked.
    fn login_ended(&mut self, login: u64) {
        self.ssh_prompts.retain(|(q, _)| q.login != login);
        if self.ssh_reply.as_ref().is_some_and(|(l, _)| *l == login) {
            self.ssh_reply = None;
            if matches!(
                self.dialog,
                Some(Dialog::Input { purpose: InputPurpose::SshPrompt { .. }, .. })
            ) {
                self.dialog = None;
            }
        }
        if self.login_term.as_ref().is_some_and(|t| t.login == login) {
            self.login_term = None;
            if self.selection.is_some_and(|s| s.area == TextArea::Login) {
                self.selection = None;
            }
            if self.dialog == Some(Dialog::SshTerminal) {
                self.dialog = None;
            }
        }
    }

    /// Asks about the jobs that found their target taken, once no other dialog is open.
    /// Those found while it is open join it, so that its "all" choices take them in.
    fn sync_job_conflicts(&mut self) {
        if self.job_conflicts.is_empty() || self.quit != QuitState::Running {
            return;
        }
        match &mut self.dialog {
            None => {
                let conflicts = std::mem::take(&mut self.job_conflicts);
                let keep = conflicts.first().and_then(|(id, _)| self.job_keeps_permissions(*id));
                self.dialog = Some(Dialog::JobConflict { conflicts, index: 0, focus: SKIP, keep });
            }
            Some(Dialog::JobConflict { conflicts, .. }) => {
                conflicts.append(&mut self.job_conflicts);
            }
            Some(_) => {}
        }
    }

    /// Asks about the jobs whose source has gone, once no other dialog is open. Those
    /// found while it is open join it, so that "Skip all" takes them in. Jobs retried or
    /// cleared meanwhile are left out.
    fn sync_job_missing(&mut self) {
        self.job_missing.retain(|id| {
            self.queue.jobs.iter().any(|j| j.id == *id && matches!(j.state, JobState::Failed(_)))
        });
        if self.job_missing.is_empty() || self.quit != QuitState::Running {
            return;
        }
        match &mut self.dialog {
            None => {
                let jobs = std::mem::take(&mut self.job_missing);
                self.dialog = Some(Dialog::JobSourceMissing { jobs, index: 0, focus: 0 });
            }
            Some(Dialog::JobSourceMissing { jobs, .. }) => jobs.append(&mut self.job_missing),
            Some(_) => {}
        }
    }

    /// Asks whether to try the jobs that failed again, once no other dialog is open.
    /// Those that fail while it is open join it, so that its choices take them in.
    fn sync_job_failures(&mut self) {
        self.job_failures.retain(|id| {
            self.queue.jobs.iter().any(|j| j.id == *id && matches!(j.state, JobState::Failed(_)))
        });
        if self.job_failures.is_empty() || self.quit != QuitState::Running {
            return;
        }
        match &mut self.dialog {
            None => {
                let jobs = std::mem::take(&mut self.job_failures);
                let chunkable =
                    self.queue.jobs.iter().any(|j| jobs.contains(&j.id) && j.chunkable());
                self.dialog = Some(Dialog::JobFailed { jobs, chunkable, focus: 0 });
            }
            Some(Dialog::JobFailed { jobs, .. }) => jobs.append(&mut self.job_failures),
            Some(_) => {}
        }
    }

    fn on_obscured(&mut self, req: ReqId, result: Result<String, RpcError>) {
        let Some(Pending::Login { pane, mut endpoint, path }) = self.pending.remove(&req) else {
            return;
        };
        match result {
            Ok(pass) => {
                self.passwords.insert(endpoint.login(), pass.clone());
                endpoint.pass = Some(pass);
                self.navigate(pane, Location::on(endpoint, &path));
            }
            Err(e) => self.fail(tr!("password-failed", error = e.message)),
        }
    }

    fn req(&mut self, pending: Pending) -> ReqId {
        let id = self.next_req;
        self.next_req += 1;
        self.pending.insert(id, pending);
        id
    }

    /// The choice `button` of the dialog about the failed `jobs`: retry now, in chunks
    /// those that can (the others as they are) when the dialog offers it, or later.
    fn retry_failed(&mut self, jobs: Vec<JobId>, chunkable: bool, button: usize) {
        let chunked = chunkable && button == 1;
        if button != 0 && !chunked {
            return;
        }
        for id in jobs {
            let can = self.queue.jobs.iter().any(|j| j.id == id && j.chunkable());
            let effects =
                if chunked && can { self.queue.retry_chunked(id) } else { self.queue.retry(id) };
            self.run_effects(effects);
        }
    }

    /// The choice `button` of the dialog about the jobs whose target was taken, shown at
    /// `index` of `conflicts`.
    fn decide_job_conflicts(
        &mut self,
        conflicts: Vec<(JobId, Entry)>,
        index: usize,
        button: usize,
        keep: Option<bool>,
    ) {
        let (overwrite, decided) = match Choice::ALL.get(button) {
            Some(Choice::Overwrite) => (true, 1),
            Some(Choice::Skip) => (false, 1),
            Some(Choice::OverwriteAll) => (true, conflicts.len() - index),
            Some(Choice::SkipAll) => (false, conflicts.len() - index),
            // All the jobs not decided stay failed; a retry checks again.
            Some(Choice::Cancel) | None => return,
        };
        for (id, _) in &conflicts[index..index + decided] {
            if overwrite {
                if let Some(on) = keep
                    && self.job_keeps_permissions(*id).is_some()
                {
                    self.queue.keep_permissions(*id, on);
                }
                let effects = self.queue.approve(*id);
                self.run_effects(effects);
            } else {
                self.queue.skip(*id);
            }
        }
        let index = index + decided;
        if index < conflicts.len() {
            // The choice made stays, for the jobs that offer it.
            let next = self.job_keeps_permissions(conflicts[index].0);
            let keep = next.map(|on| keep.unwrap_or(on));
            self.dialog = Some(Dialog::JobConflict { conflicts, index, focus: SKIP, keep });
        }
    }

    /// Whether the job `id` keeps the source's permissions, as [`Plan::keep_permissions`]
    /// has it for its sides.
    fn job_keeps_permissions(&self, id: JobId) -> Option<bool> {
        let t = &self.queue.jobs.iter().find(|j| j.id == id)?.transfer;
        self.permissions_kept(&t.src_dir, t.dst_dir.as_ref()?).then_some(t.keep_permissions)
    }

    /// Whether a copy from `src` to `dst` can give its files permissions: between the
    /// local disk and sftp servers.
    fn permissions_kept(&self, src: &Location, dst: &Location) -> bool {
        let posix =
            |loc: &Location| loc.is_local() || self.protocol(loc).as_deref() == Some("sftp");
        posix(src) && posix(dst)
    }

    /// The plan to `kind` `items` of `src_dir`, into `dst_dir` for a copy or a move,
    /// keeping permissions as the settings say where it can.
    fn plan(
        &self,
        kind: OpKind,
        src_dir: Location,
        items: Vec<Entry>,
        dst_dir: Option<Location>,
    ) -> Plan {
        let keep_permissions = dst_dir
            .as_ref()
            .filter(|dst| kind != OpKind::Delete && self.permissions_kept(&src_dir, dst))
            .map(|_| self.keep_permissions);
        Plan { kind, src_dir, items, dst_dir, keep_permissions }
    }

    /// The choice `button` of the dialog about the jobs whose source has gone, shown at
    /// `index` of `jobs`: skip it, skip it and those after it, or keep them all failed
    /// (also Esc).
    fn skip_missing(&mut self, jobs: Vec<JobId>, index: usize, button: usize) {
        let decided = match button {
            0 => 1,
            1 => jobs.len() - index,
            _ => return,
        };
        for id in &jobs[index..index + decided] {
            self.queue.skip(*id);
        }
        let index = index + decided;
        if index < jobs.len() {
            self.dialog = Some(Dialog::JobSourceMissing { jobs, index, focus: 0 });
        }
    }

    fn press_button(&mut self, mut dialog: Dialog, button: usize, now: Instant) {
        if dialog.permissions_box().is_some_and(|(at, _)| at == button) {
            dialog.toggle_permissions();
            self.dialog = Some(dialog);
            return;
        }
        match dialog {
            Dialog::Confirm { plan, .. } => {
                if button == 0 {
                    self.confirmed(plan);
                }
            }
            Dialog::Drop { mut plan, .. } => {
                let perms = plan.keep_permissions.is_some();
                let Some(&(kind, keep)) = drop_choices(perms).get(button) else { return };
                if perms {
                    plan.keep_permissions = Some(keep);
                }
                if kind == OpKind::Move {
                    plan.kind = OpKind::Move;
                    self.dialog = Some(Dialog::Confirm { plan, focus: 0 });
                } else {
                    self.confirmed(plan);
                }
            }
            Dialog::Conflict { plan, conflicts, mut index, mut skip, .. } => {
                match Choice::ALL.get(button) {
                    Some(Choice::Overwrite) => index += 1,
                    Some(Choice::Skip) => {
                        skip.insert(conflicts[index].name.to_lowercase());
                        index += 1;
                    }
                    Some(Choice::OverwriteAll) => index = conflicts.len(),
                    Some(Choice::SkipAll) => {
                        skip.extend(conflicts[index..].iter().map(|e| e.name.to_lowercase()));
                        index = conflicts.len();
                    }
                    Some(Choice::Cancel) | None => return,
                }
                if index < conflicts.len() {
                    self.dialog =
                        Some(Dialog::Conflict { plan, conflicts, index, skip, focus: SKIP });
                } else {
                    // What was not skipped is to be overwritten.
                    let overwrite = conflicts
                        .iter()
                        .map(|e| e.name.to_lowercase())
                        .filter(|n| !skip.contains(n))
                        .collect();
                    self.enqueue(&plan, &skip, &overwrite);
                }
            }
            Dialog::JobConflict { conflicts, index, keep, .. } => {
                self.decide_job_conflicts(conflicts, index, button, keep);
            }
            Dialog::SourceMissing { rest, .. } => {
                if let (Some(plan), 0) = (rest, button) {
                    self.source_checked(plan);
                }
            }
            Dialog::JobSourceMissing { jobs, index, .. } => self.skip_missing(jobs, index, button),
            Dialog::JobFailed { jobs, chunkable, .. } => {
                self.retry_failed(jobs, chunkable, button);
            }
            Dialog::Quit { .. } => {
                if button == 0 {
                    self.stop_and_quit(now);
                }
            }
            Dialog::Leave { pane, loc, .. } => {
                if button == 0 {
                    self.go(pane, *loc);
                }
            }
            Dialog::Input {
                purpose: InputPurpose::SshPrompt { question, remember: Some(r), notice },
                text,
                cursor,
            } if button == REMEMBER => {
                let purpose = InputPurpose::SshPrompt { question, remember: Some(!r), notice };
                self.dialog = Some(Dialog::Input { purpose, text, cursor });
            }
            dialog @ Dialog::Input { .. } => {
                if button == 0 {
                    self.submit_input(dialog);
                }
            }
            Dialog::Remotes { .. }
            | Dialog::Help { .. }
            | Dialog::Errors { .. }
            | Dialog::Settings(_)
            | Dialog::Filter
            | Dialog::Bookmarks { .. }
            | Dialog::SshTerminal
            | Dialog::Line { .. } => {}
        }
    }

    // ----- operations -------------------------------------------------------------

    fn start_transfer(&mut self, kind: OpKind) {
        let src = &self.panes[self.active];
        let dst = &self.panes[1 - self.active];
        let plan = self.plan(kind, src.loc.clone(), src.selection(), Some(dst.loc.clone()));
        if plan.items.is_empty() {
            self.say(tr!("nothing-selected"));
        } else if let Some(reason) = plan.invalid_reason() {
            self.say(reason);
        } else {
            self.dialog = Some(Dialog::Confirm { plan, focus: 0 });
        }
    }

    /// Copies the file `file` of `pane` to the other pane, whatever is marked. It asks only
    /// where the target has one of that name.
    fn copy_across(&mut self, pane: PaneId, file: Entry) {
        let src = self.panes[pane].loc.clone();
        let dst = self.panes[1 - pane].loc.clone();
        let plan = self.plan(OpKind::Copy, src, vec![file], Some(dst));
        match plan.invalid_reason() {
            Some(reason) => self.say(reason),
            None => self.confirmed(plan),
        }
    }

    fn start_delete(&mut self) {
        let src = &self.panes[self.active];
        let plan = self.plan(OpKind::Delete, src.loc.clone(), src.selection(), None);
        if plan.items.is_empty() {
            self.say(tr!("nothing-selected"));
        } else {
            // Deleting defaults to Cancel.
            self.dialog = Some(Dialog::Confirm { plan, focus: 1 });
        }
    }

    /// The user confirmed `plan`, dropped it where drops copy without asking, or double
    /// clicked its file: its source is listed first, as the pane may show entries that have
    /// gone since it was listed.
    fn confirmed(&mut self, plan: Plan) {
        let dir = plan.src_dir.clone();
        let req = self.req(Pending::SourceCheck(plan));
        self.exec.probe(req, dir);
        self.show(tr!("checking-source"), Life::Lasting);
    }

    /// The source of `plan` has every entry it is for: a delete is queued, a copy or
    /// move has its target checked.
    fn source_checked(&mut self, plan: Plan) {
        if plan.kind == OpKind::Delete {
            self.enqueue(&plan, &BTreeSet::new(), &BTreeSet::new());
        } else {
            self.check_conflicts(plan);
        }
    }

    /// The source of an operation about to be queued was listed. Entries it no longer
    /// has are shown in a dialog, which asks whether to go on with the others; the
    /// pane showing it is listed again. A source directory that has gone has none.
    fn on_source_listed(&mut self, mut plan: Plan, result: Result<Vec<Entry>, RpcError>) {
        self.status = None;
        if self.dialog.is_some() || self.quit != QuitState::Running {
            self.fail(tr!("probe-late", op = plan.kind.verb()));
            return;
        }
        let entries = match result {
            Ok(entries) => entries,
            Err(e) if is_not_found(&e) => Vec::new(),
            Err(e) => {
                self.fail(tr!("probe-source-failed", error = with_hint(&e.message)));
                return;
            }
        };
        let mut missing = Vec::new();
        let mut present = Vec::new();
        for item in std::mem::take(&mut plan.items) {
            // The listing's entry, as it may have changed in size since.
            match entries.iter().find(|e| e.mark() == item.mark()) {
                Some(now) => present.push(now.clone()),
                None => missing.push(item.mark()),
            }
        }
        plan.items = present;
        if missing.is_empty() {
            self.source_checked(plan);
            return;
        }
        let dir = plan.src_dir.clone();
        self.relist_found_changed(&dir);
        let rest = (!plan.items.is_empty()).then_some(plan);
        self.dialog = Some(Dialog::SourceMissing { dir, missing, rest, focus: 0 });
    }

    /// Looks for names that already exist in the target by listing it now. A pane showing
    /// the target may have listed it minutes ago, and a file created since then would be
    /// overwritten without asking. Each job checks again as it starts. In overwrite mode
    /// nothing is checked.
    fn check_conflicts(&mut self, plan: Plan) {
        let Some(dst) = plan.dst_dir.clone() else { return };
        if self.queue.overwrite {
            self.enqueue(&plan, &BTreeSet::new(), &BTreeSet::new());
            return;
        }
        let req = self.req(Pending::Probe(plan));
        self.exec.probe(req, dst);
        self.show(tr!("checking-target"), Life::Lasting);
    }

    fn resolve_conflicts(&mut self, plan: Plan, existing: &[Entry]) {
        let conflicts: Vec<Entry> = existing
            .iter()
            .filter(|e| plan.items.iter().any(|i| same_name(&i.name, &e.name)))
            .cloned()
            .collect();
        // Overwrite mode, if it came on meanwhile, replaces them.
        if conflicts.is_empty() || self.queue.overwrite {
            self.enqueue(&plan, &BTreeSet::new(), &BTreeSet::new());
        } else {
            self.dialog = Some(Dialog::Conflict {
                plan,
                conflicts,
                index: 0,
                skip: BTreeSet::new(),
                focus: SKIP,
            });
        }
    }

    fn enqueue(&mut self, plan: &Plan, skip: &BTreeSet<String>, overwrite: &BTreeSet<String>) {
        let transfers = plan.transfers(skip, overwrite);
        let n = transfers.len();
        if n == 0 {
            self.say(tr!("all-skipped"));
            return;
        }
        let first = self.queue.next_id();
        let shown = self.queue.visible().len();
        let effects = self.queue.push(transfers);
        // The newest jobs come first: the cursor stays on the job it was on.
        if self.focus == Focus::Queue && shown > 0 {
            self.queue_cursor += self.queue.visible().len().saturating_sub(shown);
        }
        let jobs = (first..self.queue.next_id()).collect();
        let queued = tr!("queued", op = plan.kind.verb(), count = n);
        self.show(queued, Life::Batch { op: plan.kind, jobs });
        self.run_effects(effects);
        for p in &mut self.panes {
            if p.loc == plan.src_dir {
                p.marks.clear();
            }
        }
    }

    fn run_effects(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Start { id, transfer, method, params } => {
                    self.exec.submit(id, *transfer, method, params);
                }
                Effect::Check { id, check, src, dst } => {
                    let req = self.req(Pending::JobSource { id, check, dst });
                    self.exec.probe(req, src);
                }
                Effect::Stop(id) => self.exec.stop(id),
                Effect::Retrying { id, error, attempt, of, wait } => {
                    let label = self
                        .queue
                        .jobs
                        .iter()
                        .find(|j| j.id == id)
                        .map(job_label)
                        .unwrap_or_default();
                    self.log_error(tr!(
                        "job-retrying",
                        job = label,
                        attempt = attempt,
                        of = of,
                        seconds = wait.as_secs(),
                        error = with_hint(&error)
                    ));
                }
                Effect::Finished { id, touched, error, ask } => {
                    let done =
                        self.queue.jobs.iter().find(|j| j.id == id && j.state == JobState::Done);
                    if let Some(t) = done.map(|j| &j.transfer)
                        && t.kind == OpKind::Move
                        && t.is_dir
                    {
                        // rclone moves the contents but leaves the emptied source root.
                        let dir = t.src_dir.clone();
                        let gone = dir.join(&t.name);
                        let req = self.req(Pending::Cleanup { dir });
                        self.exec.op(req, BrowseOp::RemoveEmptyDir(gone));
                    }
                    if let Some(e) = error {
                        let label = self
                            .queue
                            .jobs
                            .iter()
                            .find(|j| j.id == id)
                            .map(job_label)
                            .unwrap_or_default();
                        self.log_error(format!("{label}: {}", with_hint(&e)));
                        if ask {
                            self.job_failures.push(id);
                        }
                    }
                    self.reload_showing(&touched, None);
                }
            }
        }
    }

    fn on_jobs(&mut self, snaps: Vec<JobSnapshot>, now: Instant) {
        let effects = self.queue.apply(snaps);
        self.run_effects(effects);
        self.check_quit(now);
    }

    fn on_op_done(&mut self, req: ReqId, result: Result<(), RpcError>) {
        let Some(pending) = self.pending.remove(&req) else { return };
        match (pending, result) {
            (Pending::Mkdir { dir, name }, Ok(())) => {
                self.reload_showing(&[dir], Some(&Mark { is_dir: true, name }));
            }
            (Pending::Rename { dir, new_name: name, is_dir }, Ok(())) => {
                self.reload_showing(&[dir], Some(&Mark { is_dir, name }));
            }
            (Pending::Mkdir { name, .. }, Err(e)) => {
                self.fail(tr!("mkdir-failed", name = name, error = e.message));
            }
            (Pending::Rename { new_name, .. }, Err(e)) => {
                self.fail(tr!("rename-failed", name = new_name, error = e.message));
            }
            (Pending::Cleanup { dir }, Ok(())) => self.reload_showing(&[dir], None),
            (Pending::Cleanup { dir }, Err(e)) => {
                self.fail(tr!("cleanup-failed", dir = dir.to_string(), error = e.message));
            }
            (
                Pending::Probe(_)
                | Pending::SourceCheck(_)
                | Pending::JobSource { .. }
                | Pending::JobCheck { .. }
                | Pending::RenameCheck { .. }
                | Pending::Login { .. },
                _,
            ) => {}
        }
    }

    fn on_probed(&mut self, req: ReqId, result: Result<Vec<Entry>, RpcError>) {
        match self.pending.remove(&req) {
            Some(Pending::SourceCheck(plan)) => self.on_source_listed(plan, result),
            Some(Pending::Probe(plan)) => self.on_target_listed(plan, result),
            Some(Pending::JobSource { id, check, dst }) => {
                self.on_job_source_listed(id, check, dst, result);
            }
            Some(Pending::JobCheck { id, check }) => self.on_job_checked(id, check, result),
            Some(Pending::RenameCheck { dir, old, new_name }) => {
                self.on_rename_checked(dir, &old, new_name, result);
            }
            _ => {}
        }
    }

    /// The target of an operation about to be queued was listed.
    fn on_target_listed(&mut self, plan: Plan, result: Result<Vec<Entry>, RpcError>) {
        self.status = None;
        if self.dialog.is_some() || self.quit != QuitState::Running {
            // Never replace a dialog the user is looking at, or start work while quitting.
            self.fail(tr!("probe-late", op = plan.kind.verb()));
            return;
        }
        match result {
            Ok(entries) => self.resolve_conflicts(plan, &entries),
            // A missing target directory is created by the transfer.
            Err(e) if is_not_found(&e) => self.resolve_conflicts(plan, &[]),
            Err(e) => self.fail(tr!("probe-failed", error = with_hint(&e.message))),
        }
    }

    /// The target of a job about to start was listed. Something of its name there fails
    /// the job, as an error, and the user is asked what to do with it. Nothing changes
    /// when the check was cancelled since, even if the job is checking again.
    fn on_job_checked(&mut self, id: JobId, check: u64, result: Result<Vec<Entry>, RpcError>) {
        let Some(name) = self.queue.checking(id, check).map(|j| j.transfer.name.clone()) else {
            return;
        };
        let outcome = match result {
            Ok(entries) => match entries.into_iter().find(|e| same_name(&e.name, &name)) {
                // Overwrite mode, if it came on meanwhile, replaces it.
                Some(existing) if !self.queue.overwrite => {
                    let error = tr!("job-exists", name = shown(&existing.name));
                    self.job_conflicts.push((id, existing));
                    Checked::Taken(error)
                }
                _ => Checked::Free { target: true },
            },
            Err(e) if is_not_found(&e) => Checked::Free { target: true },
            Err(e) => Checked::Failed(tr!("probe-failed", error = with_hint(&e.message))),
        };
        let effects = self.queue.checked(id, check, outcome);
        self.run_effects(effects);
    }

    /// The source of a job was listed, for its check number `check`. Without the job's
    /// entry, or with its directory gone, the job fails and the user is asked about it;
    /// with it, `dst` is listed next if given, or the job goes on. Nothing changes when
    /// the check was cancelled since.
    fn on_job_source_listed(
        &mut self,
        id: JobId,
        check: u64,
        dst: Option<Location>,
        result: Result<Vec<Entry>, RpcError>,
    ) {
        let Some(job) = self.queue.checking(id, check) else { return };
        let t = &job.transfer;
        let mark = Mark { is_dir: t.is_dir, name: t.name.clone() };
        let missing = || {
            let dir = t.src_dir.to_string();
            tr!("job-source-missing", name = shown(&t.name), dir = shown(&dir))
        };
        let outcome = match result {
            Ok(entries) if entries.iter().any(|e| e.mark() == mark) => match dst {
                Some(dst) => {
                    let req = self.req(Pending::JobCheck { id, check });
                    self.exec.probe(req, dst);
                    return;
                }
                None => Checked::Free { target: false },
            },
            Ok(_) => Checked::Missing(missing()),
            Err(e) if is_not_found(&e) => Checked::Missing(missing()),
            Err(e) => Checked::Failed(tr!("probe-source-failed", error = with_hint(&e.message))),
        };
        let gone = matches!(outcome, Checked::Missing(_));
        let effects = self.queue.checked(id, check, outcome);
        if gone {
            self.job_missing.push(id);
        }
        self.run_effects(effects);
    }

    /// Shows `message` on the message line for `MESSAGE_SHORT`.
    fn say(&mut self, message: String) {
        self.show(message, Life::Short);
    }

    fn show(&mut self, message: String, life: Life) {
        self.status = Some(message);
        self.status_since = None;
        self.status_life = life;
    }

    /// Shows `message` for `MESSAGE_LONG` and logs it.
    fn fail(&mut self, message: String) {
        self.show(message.clone(), Life::Long);
        self.log_error(message);
    }

    /// Clears the message line once its time is up; a batch of jobs that all finished
    /// in that time has its message replaced by how they went.
    fn age_status(&mut self, now: Instant) {
        if self.status.is_none() {
            return;
        }
        if let Life::Batch { op, jobs } = &self.status_life {
            let (op, n) = (*op, jobs.len());
            let ours: Vec<&JobState> =
                self.queue.jobs.iter().filter(|j| jobs.contains(&j.id)).map(|j| &j.state).collect();
            if ours.iter().all(|s| s.is_finished()) {
                let done = ours.iter().filter(|s| **s == &JobState::Done).count();
                let failed = ours.iter().filter(|s| matches!(s, JobState::Failed(_))).count();
                if failed > 0 {
                    let key = quoted(self.keymap.label(Action::ErrorLog));
                    let message =
                        tr!("batch-failed", op = op.verb(), count = n, failed = failed, key = key);
                    self.show(message, Life::Long);
                } else if done > 0 {
                    self.say(tr!("batch-done", op = op.verb(), count = done));
                } else {
                    self.status = None;
                    return;
                }
            }
        }
        let since = *self.status_since.get_or_insert(now);
        let life = match self.status_life {
            Life::Short | Life::Batch { .. } => MESSAGE_SHORT,
            Life::Long => MESSAGE_LONG,
            Life::Lasting => return,
        };
        if now.saturating_duration_since(since) >= life {
            self.status = None;
        }
    }

    /// Ends the result of a refresh once its time is up or the cursor moved.
    fn age_refresh(&mut self, now: Instant) {
        for p in &mut self.panes {
            if let Some(Refresh::Done { cursor, since, .. }) = &mut p.refresh {
                let since = *since.get_or_insert(now);
                if *cursor != p.cursor || now.saturating_duration_since(since) >= REFRESHED_FOR {
                    p.refresh = None;
                }
            }
        }
    }

    pub fn log_error(&mut self, message: String) {
        let time = jiff::ZonedDateTime::now().strftime("%H:%M:%S").to_string();
        self.errors.push_front(LogEntry { time, message });
        self.errors.truncate(ERROR_LOG_LEN);
    }

    fn stop_and_quit(&mut self, now: Instant) {
        let effects = self.queue.pause_all();
        self.run_effects(effects);
        self.quit = QuitState::Stopping { deadline: now + QUIT_GRACE };
        self.check_quit(now);
    }

    fn check_quit(&mut self, now: Instant) {
        if let QuitState::Stopping { deadline } = self.quit
            && (self.queue.active_count() == 0 || now >= deadline)
        {
            self.quit = QuitState::Done;
            self.save_queue(None);
        }
    }

    fn on_tick(&mut self, now: Instant) {
        self.clock = now;
        self.spinner = self.spinner.wrapping_add(1);
        self.engine_flash = self.engine_flash.saturating_sub(1);
        if self.quit == QuitState::Running {
            let effects = self.queue.tick(now);
            self.run_effects(effects);
        }
        self.age_status(now);
        self.age_refresh(now);
        for p in &mut self.panes {
            if let Some(since) = p.loading_since {
                p.waited = now.saturating_duration_since(since).as_secs();
            }
        }
        self.check_quit(now);
        self.terminal_tick(now);
        // Keep scrolling while a drag rests on the top or bottom row of a pane.
        if let Drag::Dragging { at, .. } = self.drag {
            self.autoscroll(at);
        }
        self.hold_star(now);
    }

    // ----- mouse ------------------------------------------------------------------

    fn multi_select_held(&self, mods: KeyModifiers) -> bool {
        match self.ui.multi_select_modifier {
            MultiSelectModifier::Ctrl => mods.contains(KeyModifiers::CONTROL),
            MultiSelectModifier::Alt => mods.contains(KeyModifiers::ALT),
        }
    }

    /// Whether a click with `mods` marks every entry from the cursor to it: with Shift,
    /// where the terminal passes Shift+click on instead of selecting text itself, and with
    /// the one of Ctrl and Alt that does not mark single entries, which every terminal
    /// passes on.
    fn range_select_held(&self, mods: KeyModifiers) -> bool {
        let other = match self.ui.multi_select_modifier {
            MultiSelectModifier::Ctrl => KeyModifiers::ALT,
            MultiSelectModifier::Alt => KeyModifiers::CONTROL,
        };
        mods.contains(KeyModifiers::SHIFT) || mods.contains(other)
    }

    /// Marks the entries of `pane` from its cursor to `row`, keeping the other marks, and
    /// puts the cursor on `row`.
    fn mark_range(&mut self, pane: PaneId, row: usize) {
        let p = &mut self.panes[pane];
        let (from, to) = (p.cursor.min(row), p.cursor.max(row));
        let marks: Vec<Mark> = (from..=to).filter_map(|r| p.entry(r)).map(Entry::mark).collect();
        p.marks.extend(marks);
        p.set_cursor(row);
    }

    fn on_mouse(&mut self, m: MouseEvent, now: Instant) {
        if self.quit != QuitState::Running {
            return;
        }
        let at = (m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.left_down(at, m.modifiers, now),
            MouseEventKind::Down(MouseButton::Right) => self.right_down(at),
            MouseEventKind::Drag(MouseButton::Left) => self.left_drag(at),
            MouseEventKind::Up(MouseButton::Left) => self.left_up(at, now),
            MouseEventKind::ScrollDown => self.wheel(at, true),
            MouseEventKind::ScrollUp => self.wheel(at, false),
            _ => {}
        }
    }

    /// On an entry, a multi-select click: the cursor goes to the row, which is marked or
    /// unmarked. On a bookmark star, the bookmarks menu.
    fn right_down(&mut self, at: (u16, u16)) {
        if self.dialog.is_some() {
            return;
        }
        match self.hitmap.hit(at.0, at.1) {
            Target::Item { pane, row } => {
                self.focus = Focus::Panes;
                self.panes[pane].set_cursor(row);
                self.toggle_mark(pane, row);
            }
            Target::PaneButton { pane, action: Action::Bookmark } => self.open_star_menu(pane),
            _ => {}
        }
    }

    /// A click on the job at `index` in the transfer window, or on a line of its details:
    /// its cancel mark cancels it; a double click on the job shows its details or hides
    /// them, and on the line that `folds` the older redos shows them or hides them.
    fn click_job(&mut self, index: usize, cancel: bool, folds: bool, double: bool) {
        self.focus = Focus::Queue;
        self.queue_cursor = index;
        let Some(id) = self.queue.visible().get(index).map(|j| j.id) else { return };
        if cancel {
            let effects = self.queue.cancel(id);
            self.run_effects(effects);
        } else if double {
            let set = if folds { &mut self.queue_all_redos } else { &mut self.queue_details };
            toggle_job(set, id);
            self.last_click = None;
        }
    }

    fn left_down(&mut self, at: (u16, u16), mods: KeyModifiers, now: Instant) {
        self.status = None;
        let target = self.hitmap.hit(at.0, at.1);
        let range = self.range_select_held(mods);
        // With both held, the range: as in a file manager, where Ctrl+Shift+click adds one.
        let multi = range || self.multi_select_held(mods);
        let double = !multi
            && self
                .last_click
                .is_some_and(|(pos, t)| pos == at && now.duration_since(t) < DOUBLE_CLICK);
        // Only plain clicks start a double click.
        self.last_click = if double || multi { None } else { Some((at, now)) };

        // A click ends filter typing (the filter stays), or the vi line, and then acts
        // normally.
        if matches!(self.dialog, Some(Dialog::Filter | Dialog::Line { .. })) {
            self.dialog = None;
        }
        if self.start_selection(at) {
            return;
        }
        if let Some(dialog) = self.dialog.take() {
            let fresh =
                self.dialog_since.is_some_and(|t| now.saturating_duration_since(t) < CLICK_GUARD);
            match target {
                Target::Button(_) if fresh => self.dialog = Some(dialog),
                Target::Button(i) => self.press_button(dialog, i, now),
                Target::DialogRow(i) => self.click_dialog_row(dialog, i),
                Target::DialogSpot(spot) => self.click_dialog_spot(dialog, spot),
                // A click beside the list opened under a setting closes that list alone.
                _ if matches!(&dialog, Dialog::Settings(page) if page.menu.is_some()) => {
                    self.close_settings_menu(dialog);
                }
                Target::Nothing if goes_with_a_click_outside(&dialog) => {}
                _ => self.dialog = Some(dialog),
            }
            return;
        }

        match target {
            Target::Item { pane, row } => {
                self.active = pane;
                self.focus = Focus::Panes;
                let opens = self.panes[pane].view.get(row) == Some(&Row::Parent)
                    || self.panes[pane].entry(row).is_some_and(|e| e.is_dir);
                if range {
                    self.mark_range(pane, row);
                } else if multi {
                    self.panes[pane].set_cursor(row);
                    self.toggle_mark(pane, row);
                } else if double && opens {
                    self.panes[pane].set_cursor(row);
                    self.enter(pane, row);
                } else if let Some(file) = self.panes[pane].entry(row).filter(|_| double).cloned() {
                    self.panes[pane].set_cursor(row);
                    self.copy_across(pane, file);
                } else {
                    let mark = self.panes[pane].entry(row).map(Entry::mark);
                    self.drag = Drag::Pressed { pane, row, mark, at };
                }
            }
            Target::Blank { pane } => {
                self.active = pane;
                self.focus = Focus::Panes;
                self.panes[pane].marks.clear();
            }
            // Like a file manager's address bar: clicking it edits the address.
            Target::Title { pane } => {
                self.active = pane;
                self.focus = Focus::Address;
                self.action(Action::Goto, now);
            }
            Target::Host { pane } => self.edit_host(pane),
            Target::Sort { pane, key } => {
                self.active = pane;
                self.focus = Focus::Panes;
                let show_hidden = self.shows_hidden(pane);
                self.panes[pane].sort_by(key, show_hidden);
            }
            Target::QueueRow { index, cancel } => self.click_job(index, cancel, false, double),
            Target::QueueDetail { index, toggles } => {
                // Only the line that folds the older redos takes a double click.
                self.click_job(index, false, true, double && toggles);
            }
            // The focus stays where it is: in the terminal, perhaps.
            Target::PaneButton { pane, action: Action::TerminalSync } => {
                self.toggle_terminal_sync(pane, now);
            }
            // Acts once the button is released, or held long enough.
            Target::PaneButton { pane, action: Action::Bookmark } => {
                self.active = pane;
                self.focus = Focus::Panes;
                self.drag = Drag::Star { pane, since: now };
            }
            Target::PaneButton { pane, action } => {
                self.active = pane;
                self.focus = Focus::Panes;
                self.action(action, now);
            }
            // Scrolls like the wheel: the focus, the cursor and the marks stay.
            Target::Scrollbar { pane } => self.press_scrollbar(pane, at.1),
            Target::Queue => self.focus = Focus::Queue,
            Target::Terminal { pane } => {
                self.active = pane;
                self.focus = Focus::Terminal;
            }
            Target::Hint(action) => self.action(action, now),
            Target::Button(_)
            | Target::DialogRow(_)
            | Target::DialogSpot(_)
            | Target::Dialog
            | Target::Nothing => {}
        }
    }

    /// A click on row `row` of the list `dialog` has: the remote picker opens that
    /// remote, the settings page goes to that setting or changes it.
    fn click_dialog_row(&mut self, mut dialog: Dialog, row: usize) {
        match &mut dialog {
            Dialog::Remotes { filter, .. } => {
                if let Some((_, loc)) = self.remote_choices(filter).get(row).cloned() {
                    self.navigate(self.active, loc);
                    return;
                }
            }
            Dialog::Settings(page) => page.click(row),
            _ => {}
        }
        self.dialog = Some(dialog);
    }

    fn click_dialog_spot(&mut self, mut dialog: Dialog, spot: crate::hitmap::Spot) {
        if let crate::hitmap::Spot::Bookmark { pane, row } = spot {
            self.open_bookmark(pane, row);
            return;
        }
        if let Dialog::Settings(page) = &mut dialog {
            self.settings_spot(page, spot);
        }
        self.dialog = Some(dialog);
    }

    fn close_settings_menu(&mut self, mut dialog: Dialog) {
        if let Dialog::Settings(page) = &mut dialog {
            page.menu = None;
        }
        self.dialog = Some(dialog);
    }

    fn toggle_mark(&mut self, pane: PaneId, row: usize) {
        self.active = pane;
        let p = &mut self.panes[pane];
        if let Some(mark) = p.entry(row).map(Entry::mark) {
            toggle(&mut p.marks, mark);
        }
    }

    /// Starts selecting text when `at` is on some; a terminal's takes the keys.
    fn start_selection(&mut self, at: (u16, u16)) -> bool {
        self.selection = None;
        let Some((area, rect, _)) = self.hitmap.text_at(at.0, at.1) else { return false };
        if let TextArea::Terminal(pane) = area {
            self.active = pane;
            self.focus = Focus::Terminal;
        }
        let cell = (at.1 - rect.y, at.0 - rect.x);
        self.selection = Some(Selection { area, from: cell, to: cell });
        true
    }

    fn left_drag(&mut self, at: (u16, u16)) {
        if let Some(sel) = &mut self.selection {
            if let Some((_, rect, _)) = self.hitmap.text.iter().find(|(a, ..)| *a == sel.area) {
                let row = at.1.clamp(rect.y, rect.bottom().saturating_sub(1)) - rect.y;
                let col = at.0.clamp(rect.x, rect.right().saturating_sub(1)) - rect.x;
                sel.to = (row, col);
            }
            return;
        }
        match &self.drag {
            Drag::Pressed { pane, mark, at: start, .. } => {
                if *start == at {
                    return;
                }
                let pane = *pane;
                let p = &self.panes[pane];
                let Some(row) = mark.as_ref().and_then(|m| p.row_of(m)) else {
                    self.drag = Drag::Idle;
                    return;
                };
                let items = if p.is_marked(row) {
                    p.selection()
                } else {
                    p.entry(row).cloned().into_iter().collect()
                };
                if items.is_empty() {
                    self.drag = Drag::Idle;
                    return;
                }
                self.drag =
                    Drag::Dragging { src: pane, src_dir: p.loc.clone(), items, at, target: None };
                self.update_drop_target(at);
            }
            Drag::Dragging { .. } => {
                self.autoscroll(at);
                self.update_drop_target(at);
            }
            Drag::Scrollbar { pane, grab } => {
                let (pane, grab) = (*pane, *grab);
                self.drag_thumb(pane, at.1, grab);
            }
            Drag::Star { pane, .. } => {
                if !self.on_star(*pane, at) {
                    self.drag = Drag::Idle;
                }
            }
            Drag::Idle => {}
        }
    }

    /// An arrow scrolls a row. On the thumb, holds it where the pointer is; on the track
    /// outside it, puts the thumb's middle under the pointer, which goes on holding it.
    fn press_scrollbar(&mut self, pane: PaneId, row: u16) {
        let ScrollbarArea { track, thumb, .. } = self.hitmap.panes[pane].scrollbar;
        let (above, below) = (row < track.top(), row >= track.bottom());
        if above || below {
            self.scroll_pane(pane, below, 1);
            return;
        }
        let held = row.checked_sub(thumb.y).filter(|&below| below < thumb.height);
        let grab = held.unwrap_or(thumb.height / 2);
        self.drag = Drag::Scrollbar { pane, grab };
        if held.is_none() {
            self.drag_thumb(pane, row, grab);
        }
    }

    /// Scrolls `pane` to where the thumb, held `grab` rows below its top, is with the pointer
    /// on screen row `row`: the thumb's travel along the track maps to the view's scroll
    /// range. The view moves, not the cursor, as with the wheel.
    fn drag_thumb(&mut self, pane: PaneId, row: u16, grab: u16) {
        let area = &self.hitmap.panes[pane];
        let ScrollbarArea { track, thumb, .. } = area.scrollbar;
        let travel = usize::from(track.height.saturating_sub(thumb.height));
        if travel == 0 {
            return;
        }
        let top = usize::from(row.saturating_sub(grab).saturating_sub(track.y));
        let top = top.min(travel);
        let max = area.rows.saturating_sub(usize::from(area.list.height));
        let p = &mut self.panes[pane];
        p.offset = (top * max + travel / 2) / travel;
        p.detached = true;
        self.hitmap.panes[pane].offset = p.offset;
    }

    fn update_drop_target(&mut self, at: (u16, u16)) {
        let target = self.hitmap.hit(at.0, at.1);
        let Drag::Dragging { src_dir, items, .. } = &self.drag else { return };
        let (src_dir, items) = (src_dir.clone(), items.clone());
        let drop = match target {
            Target::Item { pane, row } => {
                let p = &self.panes[pane];
                match p.view.get(row) {
                    Some(Row::Parent) => {
                        p.loc.parent().map(|(parent, _)| (pane, Some(row), parent))
                    }
                    Some(Row::Entry(_)) => match p.entry(row) {
                        Some(e) if e.is_dir => Some((pane, Some(row), p.loc.join(&e.name))),
                        _ => Some((pane, None, p.loc.clone())),
                    },
                    None => Some((pane, None, p.loc.clone())),
                }
            }
            Target::Blank { pane }
            | Target::Title { pane }
            | Target::Host { pane }
            | Target::Scrollbar { pane }
            | Target::Sort { pane, .. }
            | Target::PaneButton { pane, .. } => Some((pane, None, self.panes[pane].loc.clone())),
            _ => None,
        };
        let target = drop.map(|(pane, row, dst)| {
            let plan = Plan {
                kind: OpKind::Copy,
                src_dir: src_dir.clone(),
                items: items.clone(),
                dst_dir: Some(dst.clone()),
                keep_permissions: None,
            };
            DropTarget { pane, row, dst, valid: plan.invalid_reason().is_none() }
        });
        if let Drag::Dragging { at: a, target: t, .. } = &mut self.drag {
            *a = at;
            *t = target;
        }
    }

    fn autoscroll(&mut self, at: (u16, u16)) {
        let Some(pane) = self.hitmap.pane_at(at.0, at.1) else { return };
        let list = self.hitmap.panes[pane].list;
        if list.height < 3 {
            return;
        }
        let p = &mut self.panes[pane];
        let max = p.view.len().saturating_sub(usize::from(list.height));
        if at.1 == list.y && p.offset > 0 {
            p.offset -= 1;
        } else if at.1 == list.y + list.height - 1 && p.offset < max {
            p.offset += 1;
        } else {
            return;
        }
        p.detached = true;
        self.hitmap.panes[pane].offset = p.offset;
        self.update_drop_target(at);
    }

    fn left_up(&mut self, at: (u16, u16), now: Instant) {
        if let Some(sel) = self.selection {
            // A click alone selects nothing; what was selected stays shown, copied.
            if sel.from == sel.to {
                self.selection = None;
            } else if let Some(text) = self.selected_text(&sel).filter(|t| !t.is_empty()) {
                self.copied = Some(text);
                self.say(tr!("text-copied"));
            }
            return;
        }
        // Held long enough, though no tick came since.
        self.hold_star(now);
        match std::mem::replace(&mut self.drag, Drag::Idle) {
            Drag::Pressed { pane, row, mark, .. } => {
                // A plain click: move the cursor there and drop other marks.
                let p = &mut self.panes[pane];
                let row = mark.as_ref().and_then(|m| p.row_of(m)).unwrap_or(row);
                p.set_cursor(row);
                p.marks.clear();
            }
            Drag::Dragging { src_dir, items, target, .. } => {
                let Some(target) = target.filter(|t| t.valid) else { return };
                // A dialog that came up during the drag, such as a conflict, keeps its
                // place: nothing is dropped.
                if self.dialog.is_some() {
                    self.say(tr!("drop-dialog"));
                    return;
                }
                let plan = self.plan(OpKind::Copy, src_dir, items, Some(target.dst));
                match self.ui.drop_action {
                    DropAction::Copy => self.confirmed(plan),
                    DropAction::Ask => self.dialog = Some(Dialog::Drop { plan, focus: 0, at }),
                }
            }
            Drag::Star { pane, .. } => {
                if self.dialog.is_none() && self.on_star(pane, at) {
                    self.active = pane;
                    self.bookmark(None);
                }
            }
            Drag::Scrollbar { .. } | Drag::Idle => {}
        }
    }

    /// `down` is a turn of the wheel that scrolls a view down, carrying its content up.
    fn wheel(&mut self, at: (u16, u16), down: bool) {
        // A cursor moves with the content, the way the finger goes under natural scrolling:
        // the turn that carries a pane's entries up moves it up, to the job or choice above.
        let next = !down;
        let choices = match &self.dialog {
            Some(Dialog::Remotes { filter, .. }) => self.remote_choices(filter).len(),
            _ => 0,
        };
        // The entries scroll under the filter being typed, as they do without it.
        if let Some(dialog) =
            self.dialog.as_mut().filter(|d| !matches!(d, Dialog::Filter | Dialog::Line { .. }))
        {
            match dialog {
                Dialog::Help { scroll } | Dialog::Errors { scroll } => {
                    *scroll = if down {
                        (*scroll + WHEEL_STEP).min(self.hitmap.scroll_max)
                    } else {
                        scroll.saturating_sub(WHEEL_STEP)
                    };
                }
                Dialog::Remotes { cursor, .. } => {
                    let last = choices.saturating_sub(1);
                    *cursor = if next { (*cursor + 1).min(last) } else { cursor.saturating_sub(1) };
                }
                Dialog::Settings(page) => page.step(if next { 1 } else { -1 }),
                _ => {}
            }
            return;
        }
        let over = ratatui::layout::Position::new(at.0, at.1);
        if let Some(pane) = self.hitmap.terminal.iter().position(|t| t.contains(over)) {
            self.terminal_wheel(pane, down);
            return;
        }
        if self.hitmap.queue.contains(ratatui::layout::Position::new(at.0, at.1)) {
            let last = self.queue.visible().len().saturating_sub(1);
            self.queue_cursor = if next {
                (self.queue_cursor + 1).min(last)
            } else {
                self.queue_cursor.saturating_sub(1)
            };
            return;
        }
        let Some(pane) = self.hitmap.pane_at(at.0, at.1) else { return };
        self.scroll_pane(pane, down, WHEEL_STEP);
    }

    /// Scrolls `pane`'s view by `step` rows.
    fn scroll_pane(&mut self, pane: PaneId, down: bool, step: usize) {
        let height = usize::from(self.hitmap.panes[pane].list.height).max(1);
        let p = &mut self.panes[pane];
        let max = p.view.len().saturating_sub(height);
        p.offset = if down { (p.offset + step).min(max) } else { p.offset.saturating_sub(step) };
        // Scrolling moves the view, not the cursor, which stays on its entry out of view.
        p.detached = true;
        self.hitmap.panes[pane].offset = p.offset;
    }
}

/// Which dialog is shown, which step of a conflict dialog, and how many conflicts it
/// holds: a change means a new dialog appeared under the pointer, or "all" came to mean
/// more than the user saw.
fn dialog_identity(d: Option<&Dialog>) -> Option<(std::mem::Discriminant<Dialog>, usize, usize)> {
    d.map(|d| {
        let (step, conflicts) = match d {
            Dialog::Conflict { conflicts, index, .. } => (*index, conflicts.len()),
            // A failure that joins changes what the choices take in.
            Dialog::JobFailed { jobs, .. } => (0, jobs.len()),
            // By job, as the next dialog can follow the last one at once.
            Dialog::JobConflict { conflicts, index, .. } => (
                conflicts.get(*index).map_or(0, |(id, _)| usize::try_from(*id).unwrap_or(0)),
                conflicts.len(),
            ),
            // As for conflicts: a job that joins changes what "Skip all" takes in.
            Dialog::JobSourceMissing { jobs, index, .. } => {
                (jobs.get(*index).map_or(0, |id| usize::try_from(*id).unwrap_or(0)), jobs.len())
            }
            // The password prompt replaces Go to: a second click must not answer it.
            Dialog::Input {
                purpose: InputPurpose::Login(_) | InputPurpose::SshPrompt { .. },
                ..
            } => (1, 0),
            _ => (0, 0),
        };
        (std::mem::discriminant(d), step, conflicts)
    })
}

/// Clicking outside a drop menu, or the address or host being edited, dismisses it; other
/// dialogs stay.
fn goes_with_a_click_outside(dialog: &Dialog) -> bool {
    matches!(
        dialog,
        Dialog::Drop { .. }
            | Dialog::Help { .. }
            | Dialog::Errors { .. }
            | Dialog::Settings(_)
            | Dialog::Input { purpose: InputPurpose::Goto { .. } | InputPurpose::Host, .. }
    )
}

fn toggle(set: &mut BTreeSet<Mark>, mark: Mark) {
    if !set.remove(&mark) {
        set.insert(mark);
    }
}

fn input(purpose: InputPurpose, text: String) -> Dialog {
    let cursor = text.chars().count();
    Dialog::Input { purpose, text, cursor }
}

/// Line editing in an input dialog. In Go to, the protocol tag comes and goes: text
/// starting with `ftp://` turns that into the tag, Backspace at the start removes the
/// tag and leaves the text, and Ctrl+U clears both. A path on a remote has no tag.
fn edit_input(purpose: &mut InputPurpose, text: &mut String, cursor: &mut usize, key: KeyEvent) {
    if let InputPurpose::Goto { scheme, within: None } = purpose {
        if key.code == KeyCode::Backspace && *cursor == 0 && scheme.is_some() {
            *scheme = None;
            return;
        }
        if key.code == KeyCode::Char('u') && key.modifiers.contains(KeyModifiers::CONTROL) {
            *scheme = None;
        }
        edit_text(text, cursor, key.code, key.modifiers);
        if let Some((s, rest)) = Scheme::split_prefix(text) {
            let typed = text.chars().count() - rest.chars().count();
            *scheme = Some(s);
            *text = rest.to_owned();
            *cursor = cursor.saturating_sub(typed);
        }
    } else {
        edit_text(text, cursor, key.code, key.modifiers);
    }
}

/// Basic line editing on a char-indexed cursor.
fn edit_text(text: &mut String, cursor: &mut usize, code: KeyCode, mods: KeyModifiers) {
    let byte = |t: &String, c: usize| t.char_indices().nth(c).map_or(t.len(), |(i, _)| i);
    let len = text.chars().count();
    match code {
        KeyCode::Left => *cursor = cursor.saturating_sub(1),
        KeyCode::Right => *cursor = (*cursor + 1).min(len),
        KeyCode::Home => *cursor = 0,
        KeyCode::End => *cursor = len,
        KeyCode::Backspace if *cursor > 0 => {
            let at = byte(text, *cursor - 1);
            text.remove(at);
            *cursor -= 1;
        }
        KeyCode::Delete if *cursor < len => {
            let at = byte(text, *cursor);
            text.remove(at);
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            text.clear();
            *cursor = 0;
        }
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
            let at = byte(text, *cursor);
            text.insert(at, c);
            *cursor += 1;
        }
        _ => {}
    }
}

fn check_name(name: &str, pane: &Pane) -> Result<(), String> {
    valid_name(name)?;
    if pane.entries.iter().any(|e| e.name == name) {
        return Err(tr!("name-exists", name = name));
    }
    Ok(())
}

fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(tr!("name-invalid"));
    }
    if name.contains('/') {
        return Err(tr!("name-slash"));
    }
    Ok(())
}

fn is_not_found(e: &RpcError) -> bool {
    e.status == 404 || e.message.contains("not found") || e.message.contains("no such file")
}

/// Whether a listing failed over the directory alone, its server reached: it is not there,
/// is a file, or may not be read. ssh words a refused login `Permission denied (publickey)`.
fn is_about_directory(e: &RpcError) -> bool {
    let m = e.message.to_lowercase();
    is_not_found(e)
        || m.contains("not a directory")
        || (m.contains("permission denied")
            && !m.contains("permission denied (")
            && !m.contains("ssh"))
}

/// Adds a hint to errors from remotes that run the system ssh: the terminal belongs to
/// rse, so ssh cannot ask for a password.
/// What a new listing has that the one before had not, what it lost, and what changed
/// in size or time, counting only the entries a pane shows.
fn changes(before: &[Entry], after: &[Entry], show_hidden: bool) -> (usize, usize, usize) {
    let shown = |es: &'_ [Entry]| -> HashMap<(String, bool), Entry> {
        es.iter()
            .filter(|e| show_hidden || !e.name.starts_with('.'))
            .map(|e| ((e.name.clone(), e.is_dir), e.clone()))
            .collect()
    };
    let (before, after) = (shown(before), shown(after));
    let added = after.keys().filter(|k| !before.contains_key(*k)).count();
    let removed = before.keys().filter(|k| !after.contains_key(*k)).count();
    let changed = after
        .iter()
        .filter(|(k, e)| before.get(*k).is_some_and(|b| (b.size, b.mtime) != (e.size, e.mtime)))
        .count();
    (added, removed, changed)
}

pub fn with_hint(message: &str) -> String {
    let m = message.to_lowercase();
    let hint = tr!("ssh-hint");
    if (m.contains("ssh") || m.contains("sftp")) && !message.contains(&hint) {
        format!("{message} ({hint})")
    } else {
        message.to_owned()
    }
}

/// The drop menu's choices before Cancel: the operation, and whether it keeps the source's
/// permissions, which is offered as a choice of its own where a copy can (`perms`).
fn drop_choices(perms: bool) -> Vec<(OpKind, bool)> {
    if perms {
        vec![
            (OpKind::Copy, false),
            (OpKind::Copy, true),
            (OpKind::Move, false),
            (OpKind::Move, true),
        ]
    } else {
        vec![(OpKind::Copy, false), (OpKind::Move, false)]
    }
}

/// The drop menu's choices, as [`drop_choices`] has them, and Cancel. Those that keep
/// permissions have names from the longest to the shortest; `level` picks one, the
/// shortest past the last.
pub fn drop_buttons(perms: bool, level: usize) -> Vec<String> {
    let pick = |names: String| {
        let names: Vec<&str> = names.lines().collect();
        names.get(level).or(names.last()).map_or_else(String::new, |n| (*n).to_owned())
    };
    let mut labels: Vec<String> = drop_choices(perms)
        .into_iter()
        .map(|choice| match choice {
            (OpKind::Move, false) => tr!("button-drop-move"),
            (OpKind::Move, true) => pick(tr!("button-drop-move-permissions")),
            (_, false) => tr!("button-drop-copy"),
            (_, true) => pick(tr!("button-drop-copy-permissions")),
        })
        .collect();
    labels.push(tr!("button-cancel"));
    labels
}

/// Puts `id` into `set`, or takes it out.
fn toggle_job(set: &mut HashSet<JobId>, id: JobId) {
    if !set.remove(&id) {
        set.insert(id);
    }
}

/// Two endpoint keys in an order of their own, so that either way is one key.
fn pair(a: String, b: String) -> (String, String) {
    if a <= b { (a, b) } else { (b, a) }
}

/// `copy huge.bin → nas:backup/2026`
pub fn job_label(job: &crate::jobs::Job) -> String {
    let t = &job.transfer;
    let name = shown(&t.name);
    let name = if t.is_dir { format!("{name}/") } else { name.into_owned() };
    let dir = shown(&t.dst_dir.as_ref().unwrap_or(&t.src_dir).to_string()).into_owned();
    if t.dst_dir.is_some() {
        tr!("job-to", op = t.kind.verb(), name = name, dir = dir)
    } else {
        tr!("job-in", op = t.kind.verb(), name = name, dir = dir)
    }
}

/// Whether a job is in a state where cancel makes sense.
/// Keys that work while the address bar has the focus: switching windows, reloading
/// and the like.
fn works_in_address_bar(action: Action) -> bool {
    matches!(
        action,
        Action::FocusLeftAddress
            | Action::FocusLeft
            | Action::FocusRightAddress
            | Action::FocusRight
            | Action::FocusQueue
            | Action::Queue
            | Action::Goto
            | Action::Remote
            | Action::Refresh
            | Action::TerminalSync
            | Action::ErrorLog
            | Action::OverwriteMode
            | Action::Settings
            | Action::Help
            | Action::Quit
    )
}

pub fn cancellable(state: &JobState) -> bool {
    matches!(
        state,
        JobState::Queued | JobState::Checking | JobState::Running | JobState::Retrying { .. }
    )
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
