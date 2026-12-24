//! Bookmarks in the interface: the star beside each address bar, which bookmarks the
//! pane's address for its side or takes the bookmark away, and the menu, one half under
//! each address bar, which lists the bookmarks of the server that pane is on. Holding the
//! star, or a right click on it, opens the menu.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};

use super::{App, Dialog, Drag, Focus, LONG_PRESS};
use crate::event::PaneId;
use crate::hitmap::Target;
use crate::keymap::Action;
use crate::location::{Destination, Location};

impl App {
    /// Bookmarks the active pane's address, or takes it away; `on` says which, else the
    /// star changes over.
    pub(super) fn bookmark(&mut self, on: Option<bool>) {
        let pane = self.active;
        let loc = self.panes[pane].loc.clone();
        let on = on.unwrap_or_else(|| !self.bookmarks.contains(&loc, pane));
        match self.bookmarks.set(&loc, pane, on) {
            Ok(()) if on => self.say(tr!("bookmark-added", address = loc.to_string())),
            Ok(()) => self.say(tr!("bookmark-removed", address = loc.to_string())),
            Err(e) => self.say(tr!("bookmark-failed", error = format!("{e:#}"))),
        }
    }

    /// Opens the menu, its cursor in the active pane's half.
    pub(super) fn open_bookmarks(&mut self) {
        self.dialog = Some(Dialog::Bookmarks { side: self.active, cursor: [0, 0] });
    }

    /// Opens the menu from the star of `pane`, its cursor in that pane's half.
    pub(super) fn open_star_menu(&mut self, pane: PaneId) {
        self.active = pane;
        self.focus = Focus::Panes;
        self.open_bookmarks();
    }

    /// Whether `at` is on the star of `pane`.
    pub(super) fn on_star(&self, pane: PaneId, at: (u16, u16)) -> bool {
        self.hitmap.hit(at.0, at.1) == Target::PaneButton { pane, action: Action::Bookmark }
    }

    /// Opens the menu once the button has been held on a star long enough. A dialog that
    /// came up meanwhile keeps its place.
    pub(super) fn hold_star(&mut self, now: Instant) {
        let Drag::Star { pane, since } = self.drag else { return };
        if now.saturating_duration_since(since) < LONG_PRESS {
            return;
        }
        self.drag = Drag::Idle;
        if self.dialog.is_none() {
            self.open_star_menu(pane);
        }
    }

    /// The bookmarks the menu lists for `pane`: those of the server it is on.
    pub fn bookmark_list(&self, pane: PaneId) -> &[String] {
        self.bookmarks.list(&self.panes[pane].loc, pane)
    }

    /// How the menu shows a bookmark: its path, as the address bar shows it (`~/src` on
    /// the local disk), since the half is the server's already.
    pub fn bookmark_label(&self, address: &str) -> String {
        match Location::parse_address(address, None, &self.home, &self.cwd) {
            Ok(Destination::Ready(loc)) if loc.is_local() => {
                let path = loc.to_string();
                let home = self.home.to_string_lossy();
                match path.strip_prefix(home.as_ref()) {
                    Some("") => "~".to_owned(),
                    Some(rest) if rest.starts_with('/') => format!("~{rest}"),
                    _ => path,
                }
            }
            Ok(Destination::Ready(loc)) => match loc.path_text() {
                text if text.is_empty() => "/".to_owned(),
                text => text,
            },
            _ => address.to_owned(),
        }
    }

    /// A key in the open menu.
    pub(super) fn bookmarks_key(&mut self, key: KeyEvent) {
        let Some(Dialog::Bookmarks { mut side, mut cursor }) = self.dialog.take() else { return };
        if self.menu_key(&mut side, &mut cursor, key) {
            self.dialog = Some(Dialog::Bookmarks { side, cursor });
        }
    }

    /// Returns whether the menu stays open.
    fn menu_key(&mut self, side: &mut PaneId, cursor: &mut [usize; 2], key: KeyEvent) -> bool {
        let len = self.bookmark_list(*side).len();
        let at = &mut cursor[*side];
        match key.code {
            KeyCode::Esc => return false,
            KeyCode::Tab | KeyCode::BackTab => *side = 1 - *side,
            KeyCode::Left | KeyCode::Char('h') => *side = 0,
            KeyCode::Right | KeyCode::Char('l') => *side = 1,
            KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => *at = (*at + 1).min(len.saturating_sub(1)),
            KeyCode::Home => *at = 0,
            KeyCode::End => *at = len.saturating_sub(1),
            KeyCode::Enter => {
                self.open_bookmark(*side, *at);
                return false;
            }
            KeyCode::Delete | KeyCode::Char('d') => {
                if let Some(address) = self.bookmark_list(*side).get(*at).cloned() {
                    let loc = self.panes[*side].loc.clone();
                    if let Err(e) = self.bookmarks.remove(&loc, *side, &address) {
                        self.say(tr!("bookmark-failed", error = format!("{e:#}")));
                    }
                    let len = self.bookmark_list(*side).len();
                    cursor[*side] = cursor[*side].min(len.saturating_sub(1));
                }
            }
            _ => {}
        }
        true
    }

    /// Opens the `index`th bookmark of `pane`'s half in that pane.
    pub(super) fn open_bookmark(&mut self, pane: PaneId, index: usize) {
        let Some(address) = self.bookmark_list(pane).get(index).cloned() else { return };
        self.active = pane;
        self.focus = Focus::Panes;
        match Location::parse_address(&address, None, &self.home, &self.cwd) {
            Ok(Destination::Ready(loc)) => self.navigate(pane, loc),
            Ok(Destination::Login(address)) => self.log_in(pane, address),
            Err(e) => self.say(e),
        }
    }
}
