//! A pane's terminal, under it: its shell's screen in a window as wide as the pane.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::panes::SPINNER;
use crate::app::{App, Focus, Selection, TermState, TextArea};
use crate::event::PaneId;
use crate::keymap::Action;
use crate::terminal::ShellDir;

/// The terminal's share of the panes' room, and what the panes keep at least.
const SHARE: (u16, u16) = (2, 5);
const MIN: u16 = 6;
const PANES_MIN: u16 = 8;
/// The height, border included, of a terminal without the keys: five lines of its screen.
pub const FOLDED: u16 = 7;

/// The terminal's height, border included, out of the panes' `room`; 0 when there is
/// not enough room for it.
pub fn height(room: u16) -> u16 {
    let h = (room * SHARE.0 / SHARE.1).max(MIN).min(room.saturating_sub(PANES_MIN));
    if h < 3 { 0 } else { h }
}

/// What [`draw`] put where: the text cursor while the terminal has the keys, and the
/// screen's text with the row of the shell's screen at its top, for selecting.
#[derive(Debug, Default)]
pub struct Drawn {
    pub cursor: Option<(u16, u16)>,
    pub text: Option<(Rect, u16)>,
}

/// Draws `pane`'s terminal window over `area`. A window shorter than the screen (folded)
/// shows the lines that end at the cursor's.
pub fn draw(buf: &mut Buffer, area: Rect, app: &App, pane: PaneId) -> Drawn {
    let Some(term) = &app.terminals[pane] else { return Drawn::default() };
    let focused = app.focus == Focus::Terminal && app.active == pane && app.dialog.is_none();
    let border = if focused { super::FOCUSED } else { Style::new() };
    let name = tr!("window-terminal");
    let note = match &term.state {
        // Unknown once a line was typed into a shell its pane does not follow.
        TermState::Running(s) => s.dir().map(ShellDir::shown).unwrap_or_default(),
        TermState::Opening(_) => String::new(),
    };
    let inner = super::window(
        buf,
        area,
        super::named(app, Action::Terminal, &name).note(&note).border_style(border),
    );
    if inner.is_empty() {
        return Drawn::default();
    }
    let spinner = SPINNER[app.spinner % SPINNER.len()];
    let dim = Style::new().add_modifier(Modifier::DIM);
    let session = match &term.state {
        TermState::Running(s) if s.shown() => s,
        TermState::Running(_) => {
            let text = tr!("terminal-starting", spinner = spinner);
            buf.set_stringn(inner.x + 1, inner.y, text, usize::from(inner.width - 1), dim);
            return Drawn::default();
        }
        TermState::Opening(_) => {
            let text = tr!("terminal-connecting", spinner = spinner);
            buf.set_stringn(inner.x + 1, inner.y, text, usize::from(inner.width - 1), dim);
            return Drawn::default();
        }
    };
    let screen = session.screen();
    let (row, col) = screen.cursor_position();
    // Folded, the lines up to the cursor's; scrolled back, the top of what is scrolled to.
    let first = if session.scroll == 0 { (row + 1).saturating_sub(inner.height) } else { 0 };
    let selected = app.selection.filter(|s| s.area == TextArea::Terminal(pane));
    paint(buf, inner, screen, first, selected.as_ref());
    let cursor = (focused && session.scroll == 0 && !screen.hide_cursor())
        .then(|| (inner.x + col, inner.y + row - first))
        .filter(|&(x, y)| x < inner.x + inner.width && y < inner.y + inner.height);
    Drawn { cursor, text: Some((inner, first)) }
}

/// Draws `screen` from its row `first` into `area`, the cells `selected` reversed.
pub fn paint(
    buf: &mut Buffer,
    area: Rect,
    screen: &vt100::Screen,
    first: u16,
    selected: Option<&Selection>,
) {
    let (rows, cols) = screen.size();
    for at_row in 0..rows.get().saturating_sub(first).min(area.height) {
        for col in 0..cols.get().min(area.width) {
            let Some(cell) = screen.cell(first + at_row, col) else { continue };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut style = style(cell);
            if selected.is_some_and(|s| s.holds(at_row, col)) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let at = &mut buf[(area.x + col, area.y + at_row)];
            at.set_symbol(if cell.has_contents() { cell.contents() } else { " " });
            at.set_style(style);
        }
    }
}

fn style(cell: &vt100::Cell) -> Style {
    let mut style = Style::new().fg(color(cell.fgcolor())).bg(color(cell.bgcolor()));
    for (on, m) in [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ] {
        if on {
            style = style.add_modifier(m);
        }
    }
    style
}

fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}
