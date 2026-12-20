//! Screen regions recorded while drawing, so mouse events can be mapped to what is
//! under the pointer.

use ratatui::layout::{Position, Rect};

use crate::app::{SortKey, TextArea};
use crate::event::PaneId;
use crate::keymap::Action;

#[derive(Debug, Clone, Default)]
pub struct PaneArea {
    /// The file list's window, border included.
    pub frame: Rect,
    /// The address bar's window, border included.
    pub bar: Rect,
    pub title: Rect,
    /// The button box right of the address bar (reload, or go while editing).
    pub button: Rect,
    /// The box left of it that keeps the pane and its terminal in one directory; empty
    /// without a terminal, and when the row has no room for it.
    pub sync: Rect,
    /// The star right of the protocol box, which bookmarks the address; empty when the
    /// row has no room for it.
    pub star: Rect,
    /// Where Go to edits the address: the edit window's inside, or the title.
    pub edit: Rect,
    /// The rows of entries, below the column headers, left of the scrollbar's column.
    pub list: Rect,
    /// Under the error of a server that cannot be reached, over the rows: the window with
    /// its host, border included, and its button box (try again, or go while editing).
    /// Empty otherwise.
    pub host: Rect,
    pub host_button: Rect,
    /// The pane's own line under the entries (the filter, the name under the cursor);
    /// empty when the pane is too short for it.
    pub footer: Rect,
    /// The column headers that sort by name, size and time; empty when not shown.
    pub columns: [Rect; 3],
    /// The scrollbar right of the entries; empty when they all fit.
    pub scrollbar: ScrollbarArea,
    /// First visible row of the pane's view.
    pub offset: usize,
    /// Number of rows in the pane's view.
    pub rows: usize,
}

/// A pane's scrollbar: a column inside the right border, as high as the entries, with an
/// arrow at each end.
#[derive(Debug, Clone, Default)]
pub struct ScrollbarArea {
    /// The whole column, the arrows included: the top cell scrolls up, the bottom one down.
    pub bar: Rect,
    /// The cells between the arrows, where the thumb moves.
    pub track: Rect,
    /// Where the visible rows are on the track.
    pub thumb: Rect,
}

impl PaneArea {
    /// The column header at `p`. No loop, which keeps the Kani proof's unwinding bound.
    fn column_at(&self, p: Position) -> Option<SortKey> {
        let [name, size, time] = &self.columns;
        if name.contains(p) {
            Some(SortKey::Name)
        } else if size.contains(p) {
            Some(SortKey::Size)
        } else if time.contains(p) {
            Some(SortKey::Time)
        } else {
            None
        }
    }
}

/// A place in a dialog's list that does something of its own when clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// The arrow before a row's value, which takes the value before it.
    Back(usize),
    /// The arrow after it, which takes the next one.
    Forward(usize),
    /// A choice in the list opened under a row.
    Choice(usize),
    /// A bookmark in the menu: the `row`th of `pane`'s half.
    Bookmark { pane: usize, row: usize },
}

#[derive(Debug, Clone, Default)]
pub struct HitMap {
    pub panes: [PaneArea; 2],
    pub queue: Rect,
    /// Each pane's terminal window, border included, and its screen inside; empty when
    /// closed.
    pub terminal: [Rect; 2],
    pub terminal_screen: [Rect; 2],
    /// Screen row, job index in the queue, and the column of its cancel mark.
    pub queue_rows: Vec<(u16, usize, u16)>,
    /// Screen row of each line of a job's details, the job's index, and whether a double
    /// click there shows or hides the older redos.
    pub queue_details: Vec<(u16, usize, bool)>,
    pub hints: Vec<(Rect, Action)>,
    pub dialog: Option<Rect>,
    pub buttons: Vec<Rect>,
    /// A list inside a dialog (the remote picker): its area and first visible row.
    pub dialog_list: Option<(Rect, usize)>,
    /// Places in a dialog that come before its list.
    pub dialog_spots: Vec<(Rect, Spot)>,
    /// How far the help or error log can scroll at the current size.
    pub scroll_max: usize,
    /// The column after the message on the bottom row, where the hidden cursor waits.
    pub message_end: u16,
    /// Text the mouse selects: where it is, and the row of its screen at the top.
    pub text: Vec<(TextArea, Rect, u16)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Row `row` of a pane's view (row 0 may be `..`).
    Item {
        pane: PaneId,
        row: usize,
    },
    /// Empty space below a pane's last row.
    Blank {
        pane: PaneId,
    },
    /// The address bar.
    Title {
        pane: PaneId,
    },
    /// The host of a pane's server, under the error that it cannot be reached.
    Host {
        pane: PaneId,
    },
    /// A pane's scrollbar: an arrow, the thumb or the track.
    Scrollbar {
        pane: PaneId,
    },
    /// A pane's terminal, under it.
    Terminal {
        pane: PaneId,
    },
    /// A column header, which sorts the pane by its column.
    Sort {
        pane: PaneId,
        key: SortKey,
    },
    /// A button in a pane's title; the action applies to that pane.
    PaneButton {
        pane: PaneId,
        action: Action,
    },
    QueueRow {
        index: usize,
        cancel: bool,
    },
    /// A line of a job's details; `toggles` on the one that shows or hides older redos.
    QueueDetail {
        index: usize,
        toggles: bool,
    },
    Queue,
    Hint(Action),
    Button(usize),
    DialogRow(usize),
    DialogSpot(Spot),
    /// Inside a dialog, not on anything clickable.
    Dialog,
    Nothing,
}

impl HitMap {
    /// The text at `col`, `row` that the mouse can select: a dialog's alone while one is
    /// open.
    pub fn text_at(&self, col: u16, row: u16) -> Option<(TextArea, Rect, u16)> {
        let p = Position::new(col, row);
        let ours = |area: &TextArea| (*area == TextArea::Login) == self.dialog.is_some();
        self.text.iter().find(|(area, rect, _)| ours(area) && rect.contains(p)).copied()
    }

    pub fn hit(&self, col: u16, row: u16) -> Target {
        let p = Position::new(col, row);
        if let Some(dialog) = self.dialog {
            if let Some(i) = self.buttons.iter().position(|b| b.contains(p)) {
                return Target::Button(i);
            }
            if let Some((_, spot)) = self.dialog_spots.iter().find(|(area, _)| area.contains(p)) {
                return Target::DialogSpot(*spot);
            }
            if let Some((area, offset)) = self.dialog_list
                && area.contains(p)
            {
                return Target::DialogRow(offset + usize::from(row - area.y));
            }
            return if dialog.contains(p) { Target::Dialog } else { Target::Nothing };
        }
        if let Some(pane) = self.terminal.iter().position(|t| t.contains(p)) {
            return Target::Terminal { pane };
        }
        for (pane, area) in self.panes.iter().enumerate() {
            if area.host_button.contains(p) {
                return Target::PaneButton { pane, action: Action::Refresh };
            }
            if area.host.contains(p) {
                return Target::Host { pane };
            }
            if area.list.contains(p) {
                let r = area.offset + usize::from(row - area.list.y);
                return if r < area.rows {
                    Target::Item { pane, row: r }
                } else {
                    Target::Blank { pane }
                };
            }
            if area.scrollbar.bar.contains(p) {
                return Target::Scrollbar { pane };
            }
            if let Some(key) = area.column_at(p) {
                return Target::Sort { pane, key };
            }
            if area.button.contains(p) {
                return Target::PaneButton { pane, action: Action::Refresh };
            }
            if area.sync.contains(p) {
                return Target::PaneButton { pane, action: Action::TerminalSync };
            }
            if area.star.contains(p) {
                return Target::PaneButton { pane, action: Action::Bookmark };
            }
            if area.bar.contains(p) {
                return Target::Title { pane };
            }
            // The rest of the border: the pane, like the space below its entries.
            if area.frame.contains(p) {
                return Target::Blank { pane };
            }
        }
        if let Some(&(_, index, cancel_x)) = self.queue_rows.iter().find(|(y, _, _)| *y == row) {
            return Target::QueueRow { index, cancel: col == cancel_x };
        }
        if let Some(&(_, index, toggles)) = self.queue_details.iter().find(|(y, _, _)| *y == row) {
            return Target::QueueDetail { index, toggles };
        }
        if self.queue.contains(p) {
            return Target::Queue;
        }
        if let Some((_, action)) = self.hints.iter().find(|(r, _)| r.contains(p)) {
            return Target::Hint(*action);
        }
        Target::Nothing
    }

    /// The pane whose list area contains `row` and `col`.
    pub fn pane_at(&self, col: u16, row: u16) -> Option<PaneId> {
        let p = Position::new(col, row);
        self.panes.iter().position(|a| {
            a.frame.contains(p) || a.list.contains(p) || a.title.contains(p) || a.bar.contains(p)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> HitMap {
        let mut m = HitMap::default();
        m.panes[0] = PaneArea {
            title: Rect::new(0, 0, 10, 1),
            button: Rect::new(6, 0, 2, 1),
            sync: Rect::new(4, 0, 2, 1),
            star: Rect::default(),
            edit: Rect::default(),
            frame: Rect::default(),
            bar: Rect::new(0, 0, 10, 1),
            list: Rect::new(0, 1, 10, 5),
            host: Rect::default(),
            host_button: Rect::default(),
            footer: Rect::default(),
            columns: [Rect::new(0, 6, 4, 1), Rect::new(4, 6, 3, 1), Rect::default()],
            scrollbar: ScrollbarArea::default(),
            offset: 10,
            rows: 12,
        };
        m.panes[1].list = Rect::new(11, 1, 10, 5);
        m.queue = Rect::new(0, 7, 21, 2);
        m.queue_rows = vec![(8, 0, 20)];
        m.hints = vec![(Rect::new(0, 10, 8, 1), Action::Copy)];
        m
    }

    #[test]
    fn rows_account_for_scroll_offset() {
        let m = map();
        assert_eq!(m.hit(2, 1), Target::Item { pane: 0, row: 10 });
        assert_eq!(m.hit(2, 2), Target::Item { pane: 0, row: 11 });
        assert_eq!(m.hit(2, 3), Target::Blank { pane: 0 });
        assert_eq!(m.hit(12, 1), Target::Blank { pane: 1 });
    }

    #[test]
    fn the_scrollbar_is_the_column_right_of_the_entries() {
        let mut m = map();
        m.panes[0].scrollbar = ScrollbarArea {
            bar: Rect::new(10, 1, 1, 5),
            track: Rect::new(10, 2, 1, 3),
            thumb: Rect::new(10, 3, 1, 1),
        };
        // The arrows and the track alike.
        for row in 1..=5 {
            assert_eq!(m.hit(10, row), Target::Scrollbar { pane: 0 });
        }
        assert_eq!(m.hit(9, 2), Target::Item { pane: 0, row: 11 });
        assert_eq!(m.hit(10, 6), Target::Nothing);
        // Without a scrollbar, the column is blank space.
        m.panes[0].scrollbar = ScrollbarArea::default();
        assert_eq!(m.hit(10, 1), Target::Nothing);
    }

    #[test]
    fn column_headers_sort() {
        let m = map();
        assert_eq!(m.hit(3, 6), Target::Sort { pane: 0, key: SortKey::Name });
        assert_eq!(m.hit(4, 6), Target::Sort { pane: 0, key: SortKey::Size });
        assert_eq!(m.hit(7, 6), Target::Nothing);
    }

    #[test]
    fn title_queue_and_hints() {
        let m = map();
        assert_eq!(m.hit(2, 0), Target::Title { pane: 0 });
        assert_eq!(m.hit(7, 0), Target::PaneButton { pane: 0, action: Action::Refresh });
        assert_eq!(m.hit(5, 0), Target::PaneButton { pane: 0, action: Action::TerminalSync });
        assert_eq!(m.hit(8, 0), Target::Title { pane: 0 });
        assert_eq!(m.hit(3, 8), Target::QueueRow { index: 0, cancel: false });
        assert_eq!(m.hit(20, 8), Target::QueueRow { index: 0, cancel: true });
        assert_eq!(m.hit(3, 7), Target::Queue);
        assert_eq!(m.hit(3, 10), Target::Hint(Action::Copy));
        assert_eq!(m.hit(30, 30), Target::Nothing);
    }

    #[test]
    fn dialog_captures_everything() {
        let mut m = map();
        m.dialog = Some(Rect::new(2, 2, 10, 5));
        m.buttons = vec![Rect::new(3, 5, 4, 1)];
        m.dialog_list = Some((Rect::new(3, 3, 8, 2), 4));
        assert_eq!(m.hit(4, 5), Target::Button(0));
        assert_eq!(m.hit(4, 4), Target::DialogRow(5));
        assert_eq!(m.hit(2, 2), Target::Dialog);
        assert_eq!(m.hit(2, 1), Target::Nothing);
    }
}

/// Proofs over every input, checked by `cargo kani` (see SECURITY.md).
#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_rect() -> Rect {
        Rect::new(kani::any(), kani::any(), kani::any(), kani::any())
    }

    /// For any screen position and any layout the drawing recorded, mapping a click never
    /// overflows; a row in a list is the row clicked.
    #[kani::proof]
    // The longest loop is over the two panes; the other lists stay empty.
    #[kani::unwind(3)]
    fn every_click_maps_without_overflow() {
        let mut map = HitMap::default();
        let offset: usize = kani::any_where(|&o| o <= usize::from(u16::MAX));
        if kani::any() {
            map.dialog = Some(any_rect());
            map.dialog_list = Some((any_rect(), offset));
        }
        map.panes[0].list = any_rect();
        map.panes[0].offset = offset;
        map.panes[0].rows = kani::any();
        let (col, row) = (kani::any(), kani::any());
        if let Target::Item { pane: 0, row: r } = map.hit(col, row) {
            assert!(r >= offset && r < map.panes[0].rows);
        }
    }
}
