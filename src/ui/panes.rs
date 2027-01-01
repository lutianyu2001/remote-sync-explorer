//! The two file panes.

use std::fmt::Write as _;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::{line, scrollbar};
use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState, StatefulWidget as _};

use lazyui_ratatui::{Field, Window};
use unicode_segmentation::UnicodeSegmentation as _;

use super::text::{
    ellipsize_middle, ellipsize_name, fit, fit_right, format_time, human_size, shown, width,
};
use crate::app::{
    App, Dialog, Drag, Focus, InputPurpose, Pane, PaneStatus, Refresh, Row, Shown, SortKey,
};
use crate::event::PaneId;
use crate::hitmap::{PaneArea, ScrollbarArea};
use crate::keymap::Action;
use crate::location::Location;

const NAME_MIN: usize = 12;
/// The least the address bar keeps for the path beside the filter and the spinner: room
/// for `« dir`, which a path too long for the bar shows.
const TITLE_MIN: usize = 8;
const SIZE_W: usize = 9;
const TIME_W: usize = 16;
/// Panes narrower than this hide the modification time.
const TIME_MIN_PANE: u16 = 48;
/// The button box right of the address bar: reload, or go once the address is edited.
const REFRESH: &str = "↻";
/// The box left of it while the pane has a terminal: the two keep to one directory while
/// it is lit.
const SYNC: &str = "⇅";
/// The bookmark star: filled while the pane's address is bookmarked for its side.
const STAR_ON: &str = "★";
const STAR_OFF: &str = "☆";
const GO: &str = ">";
const BUTTON_W: u16 = 5;
/// The window with the host of a server that cannot be reached: a row and its border.
const HOST_H: u16 = 3;
/// The least width of that window.
const HOST_MIN: u16 = 12;
/// The address window keeps at least this width before the boxes beside it are dropped.
const BAR_MIN: u16 = 20;

/// The arrow after the header of the column the pane is sorted by.
const ASCENDING: &str = "▲";
const DESCENDING: &str = "▼";

/// The scrollbar's symbols: arrows at the ends of a track of thin lines, a block for the
/// thumb. The arrows are the small triangles, of narrow width: the big ones are of
/// ambiguous width, and fonts often draw them wider than the cell.
const SCROLLBAR: scrollbar::Set<'static> =
    scrollbar::Set {
        track: line::VERTICAL, begin: "▴", end: "▾", ..scrollbar::DOUBLE_VERTICAL
    };
/// The fewest rows of entries that have a scrollbar: an arrow at each end, and a cell of
/// track between them.
const SCROLLBAR_MIN: usize = 3;

/// The protocol box's text.
const TAG: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Draws a pane: a row of the protocol box, the address bar (`[1] Address`) and its
/// button box, the window Go to edits the address in (while it does), then the entries
/// (`[2] Local`, with `[2 marked]` in the bottom right corner) under a row of column
/// headers, which sort the entries. Windows are labelled in
/// their top left corner; the boxes beside the address bar have no key, as they can't
/// be focused.
pub fn draw(buf: &mut Buffer, area: Rect, app: &App, id: PaneId) -> PaneArea {
    let pane = &app.panes[id];
    let edit = match &app.dialog {
        Some(Dialog::Input { purpose: purpose @ InputPurpose::Goto { .. }, text, .. })
            if id == app.active =>
        {
            Some((purpose, text.as_str()))
        }
        _ => None,
    };
    let editing = edit.is_some();
    let focused = id == app.active && app.focus == Focus::Panes && !editing;
    let drop = match &app.drag {
        Drag::Dragging { target: Some(t), .. } if t.pane == id => Some(t.valid),
        _ => None,
    };
    let border = match drop {
        Some(valid) => Style::new().fg(if valid { Color::Green } else { Color::Red }),
        None if focused => super::FOCUSED,
        None => Style::new(),
    };
    let (bar_action, action) = if id == 0 {
        (Action::FocusLeftAddress, Action::FocusLeft)
    } else {
        (Action::FocusRightAddress, Action::FocusRight)
    };
    // Named after what the pane shows, so the names follow a swap or a Go to.
    let name = if pane.loc.is_local() { tr!("window-local") } else { tr!("window-remote") };
    let top = Rect { height: 3.min(area.height), ..area };
    // While editing, the entries move down to make room for the edit window.
    let edit_h = if editing && area.height >= 9 { 3 } else { 0 };
    let edit_box = Rect { y: area.y + top.height, height: edit_h, ..area };
    let used = top.height + edit_h;
    let frame = Rect { y: area.y + used, height: area.height - used, ..area };
    let tag = match edit {
        Some((purpose, text)) => input_tag(app, purpose, text),
        None => tag_text(app, &pane.loc),
    };
    let (tag_box, star, bar, sync, button) =
        address_row(top, tag.as_deref(), app.terminals[id].is_some());

    let selected = editing || (id == app.active && app.focus == Focus::Address);
    let bar_border = if selected { super::FOCUSED } else { Style::new() };
    if let Some(tag) = &tag
        && !tag_box.is_empty()
    {
        let inner = super::window(buf, tag_box, Window::new().border_style(bar_border));
        buf.set_stringn(inner.x + 1, inner.y, tag, width(tag), TAG);
    }
    if !star.is_empty() {
        let inner = super::window(buf, star, Window::new().border_style(bar_border));
        let on = app.bookmarks.contains(&pane.loc, id);
        let style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        buf.set_stringn(inner.x + 1, inner.y, if on { STAR_ON } else { STAR_OFF }, 1, style);
    }
    let address = tr!("window-address");
    let title =
        super::window(buf, bar, super::named(app, bar_action, &address).border_style(bar_border));
    if !button.is_empty() {
        let go = edit.is_some_and(|(purpose, text)| app.address_edited(purpose, text));
        draw_go(buf, button, go, bar_border);
    }
    if !sync.is_empty() {
        let inner = super::window(buf, sync, Window::new().border_style(bar_border));
        let mut style = Style::new().add_modifier(Modifier::BOLD);
        if app.term_sync[id] {
            style = style.add_modifier(Modifier::REVERSED);
            buf.set_style(inner, style);
        }
        buf.set_stringn(inner.x + 1, inner.y, SYNC, 1, style);
    }
    let edit = if edit_h > 0 {
        let dim = Style::new().add_modifier(Modifier::DIM);
        let revising = tr!("address-revising");
        buf.set_stringn(title.x + 1, title.y, revising, usize::from(title.width), dim);
        let inner = super::window(buf, edit_box, Window::new().border_style(super::FOCUSED));
        // An arrow from the address bar to the window that edits it.
        lazyui_ratatui::arrow_down(buf, title.x + 1, bar, edit_box, super::FOCUSED);
        inner
    } else {
        // Too short for an edit window: Go to edits the address bar itself.
        draw_title(buf, title, app, pane);
        title
    };
    let marked =
        if pane.marks.is_empty() { String::new() } else { tr!("marked", count = pane.marks.len()) };
    let inner = super::window(
        buf,
        frame,
        super::named(app, action, &name).note(&marked).border_style(border),
    );
    PaneArea { frame, bar, title, button, sync, star, edit, ..draw_entries(buf, inner, app, id) }
}

/// What the pane's window `inner` holds: the column headers, the entries under them, the
/// pane's own line under those, and when the entries do not all fit, the scrollbar in the
/// last column beside the headers and the entries. Returns the parts of the pane's area
/// made here.
fn draw_entries(buf: &mut Buffer, inner: Rect, app: &App, id: PaneId) -> PaneArea {
    let pane = &app.panes[id];
    // The headers take the first row when one is left for the entries.
    let (header, list) = if inner.height >= 2 {
        (Rect { height: 1, ..inner }, Rect { y: inner.y + 1, height: inner.height - 1, ..inner })
    } else {
        (Rect::default(), inner)
    };
    // The last row is the pane's own line, when one is left for the entries: the filter,
    // or the whole name of the entry under the cursor. Nothing covers an entry.
    let (list, footer) = if list.height >= 2 {
        let footer = Rect { y: list.y + list.height - 1, height: 1, ..list };
        (Rect { height: list.height - 1, ..list }, footer)
    } else {
        (list, Rect::default())
    };
    let rows = pane.view.len();
    let bar_w =
        u16::from(usize::from(list.height) >= SCROLLBAR_MIN && rows > usize::from(list.height));
    // The scrollbar takes its column and a blank one before it, so the entries do not run
    // into it. Which columns there are does not depend on the scrollbar, so none comes or
    // goes with it: only the name gives up the cells.
    let taken = 2 * bar_w;
    let columns = Columns::new(list.width, taken);
    let narrow = |r: Rect| Rect { width: r.width.saturating_sub(taken), ..r };
    let (header, list) = (narrow(header), narrow(list));
    let bar = Rect { x: list.right() + bar_w, width: bar_w, ..list };
    let offset = pane.first_shown(usize::from(list.height));
    let columns_at = if header.is_empty() {
        <[Rect; 3]>::default()
    } else {
        draw_header(buf, header, pane, columns)
    };
    let (host, host_button) = if let PaneStatus::Error(message) = &pane.status {
        draw_error(buf, list, app, id, message)
    } else {
        draw_list(buf, list, app, id, offset, columns);
        <(Rect, Rect)>::default()
    };
    draw_footer(buf, footer, app, id);

    PaneArea {
        list,
        host,
        host_button,
        footer,
        columns: columns_at,
        scrollbar: draw_scrollbar(buf, bar, (offset, rows)),
        offset,
        rows,
        ..PaneArea::default()
    }
}

/// The widths of the list's columns: a mark, the name, and the size and time when the
/// pane is wide enough for them. The scrollbar takes `scrollbar` cells of the width, from
/// the name's: its column and the blank one before it.
#[derive(Clone, Copy)]
struct Columns {
    name: usize,
    size: bool,
    time: bool,
}

impl Columns {
    fn new(width: u16, scrollbar: u16) -> Self {
        let w = usize::from(width);
        let time = width >= TIME_MIN_PANE;
        let size = w >= 1 + NAME_MIN + 1 + SIZE_W;
        let fixed = 1 + if size { 1 + SIZE_W } else { 0 } + if time { 1 + TIME_W } else { 0 };
        Self { name: w.saturating_sub(fixed + usize::from(scrollbar)).max(1), size, time }
    }
}

/// The column headers, the one the pane is sorted by in bold with an arrow for the
/// order. Returns where the name, size and time headers are, to click on.
fn draw_header(buf: &mut Buffer, area: Rect, pane: &Pane, columns: Columns) -> [Rect; 3] {
    let mut rects = <[Rect; 3]>::default();
    let mut x = area.x;
    let end = area.x + area.width;
    for (i, key) in [SortKey::Name, SortKey::Size, SortKey::Time].into_iter().enumerate() {
        let (w, shown) = match key {
            // The mark column goes with the name.
            SortKey::Name => (1 + columns.name, true),
            SortKey::Size => (1 + SIZE_W, columns.size),
            SortKey::Time => (1 + TIME_W, columns.time),
        };
        if !shown {
            continue;
        }
        let sorted = pane.sort == key;
        let mut label = match key {
            SortKey::Name => tr!("column-name"),
            SortKey::Size => tr!("column-size"),
            SortKey::Time => tr!("column-time"),
        };
        if sorted {
            label.push(' ');
            label.push_str(if pane.ascending { ASCENDING } else { DESCENDING });
        }
        let inner = w - 1;
        let text = match key {
            SortKey::Size => fit_right(&label, inner),
            _ => fit(&label, inner),
        };
        let style = if sorted {
            Style::new().add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::DIM)
        };
        let w16 = u16::try_from(w).unwrap_or(u16::MAX).min(end.saturating_sub(x));
        buf.set_stringn(x + 1, area.y, text, inner, style);
        rects[i] = Rect { x, width: w16, ..area };
        x = x.saturating_add(w16);
    }
    rects
}

/// Splits the address row into the protocol box, the bookmark star, the address window,
/// the terminal's sync box and the button box. A box is left out (an empty rect) when the
/// address window would get too narrow: the sync box first, then the star.
fn address_row(row: Rect, tag: Option<&str>, with_sync: bool) -> (Rect, Rect, Rect, Rect, Rect) {
    let mut bar = row;
    let mut button = Rect::default();
    let mut sync = Rect::default();
    let mut tag_box = Rect::default();
    if bar.width >= BUTTON_W + BAR_MIN {
        bar.width -= BUTTON_W;
        button = Rect { x: bar.x + bar.width, width: BUTTON_W, ..row };
    }
    if let Some(tag) = tag {
        let w = u16::try_from(width(tag) + 4).unwrap_or(u16::MAX);
        if bar.width >= w + BAR_MIN {
            tag_box = Rect { width: w, ..row };
            bar.x += w;
            bar.width -= w;
        }
    }
    let mut star = Rect::default();
    if !button.is_empty() && bar.width >= BUTTON_W + BAR_MIN {
        star = Rect { x: bar.x, width: BUTTON_W, ..row };
        bar.x += BUTTON_W;
        bar.width -= BUTTON_W;
    }
    // Last, so that it is the first to go when the row is narrow.
    if with_sync && !button.is_empty() && bar.width >= BUTTON_W + BAR_MIN {
        bar.width -= BUTTON_W;
        sync = Rect { x: bar.x + bar.width, width: BUTTON_W, ..row };
    }
    (tag_box, star, bar, sync, button)
}

/// What the protocol box shows for a location: `sftp://`, or `Local` on the local disk.
fn tag_text(app: &App, loc: &Location) -> Option<String> {
    match app.protocol(loc) {
        Some(p) => Some(format!("{p}://")),
        None => loc.is_local().then(|| tr!("tag-local")),
    }
}

/// What the protocol box shows while Go to edits the address: the tag, or the protocol
/// the typed address leads to.
fn input_tag(app: &App, purpose: &InputPurpose, text: &str) -> Option<String> {
    match app.input_location(purpose, text) {
        Some(loc) => tag_text(app, &loc),
        None => app.input_protocol(purpose, text).map(|p| format!("{p}://")),
    }
}

/// The address bar: clickable path, filter and sort notes.
fn draw_title(buf: &mut Buffer, area: Rect, app: &App, pane: &Pane) {
    let style = Style::new().add_modifier(Modifier::BOLD);

    let mut extra = String::new();
    if !pane.filter.is_empty() {
        let _ = write!(extra, " [/{}]", pane.filter);
    }
    if pane.status == PaneStatus::Loading {
        extra.push(' ');
        extra.push_str(SPINNER[app.spinner % SPINNER.len()]);
    }
    // One cell of padding on each side.
    let w = usize::from(area.width).saturating_sub(1);
    let extra = super::text::take_width(&extra, w.saturating_sub(TITLE_MIN)).to_owned();
    let room = w.saturating_sub(width(&extra) + 1);

    let base = area.x + 1;
    buf.set_stringn(base, area.y, breadcrumb(&pane.loc, room), room, style);
    let ex = area.x + u16::try_from(w.saturating_sub(width(&extra))).unwrap_or(0);
    buf.set_stringn(ex, area.y, &extra, width(&extra), style);
}

/// The active pane's address bar while Go to edits it, or the host under its error. The
/// protocol box and the button box beside it follow the text. Returns the cursor position.
pub fn draw_address_edit(
    buf: &mut Buffer,
    title: Rect,
    purpose: &InputPurpose,
    text: &str,
    cursor: usize,
) -> (u16, u16) {
    buf.set_stringn(
        title.x,
        title.y,
        " ".repeat(usize::from(title.width)),
        usize::MAX,
        Style::new(),
    );
    let field = Rect::new(title.x + 1, title.y, title.width.saturating_sub(2), 1);
    let underline = Style::new().add_modifier(Modifier::UNDERLINED);
    let at = Field::new(text, cursor).style(underline).render(field, buf);
    if let InputPurpose::Goto { scheme: None, within } = purpose
        && text.is_empty()
    {
        let hint = if within.is_some() { tr!("address-path-hint") } else { tr!("address-hint") };
        let dim = underline.add_modifier(Modifier::DIM);
        buf.set_stringn(field.x, field.y, &hint, usize::from(field.width), dim);
    }
    (at.x, at.y)
}

/// The title text for a location within `room` cells. Too long: only the current
/// directory after `«`, as Windows Explorer's address bar does.
pub fn breadcrumb(loc: &Location, room: usize) -> String {
    let segs = loc.segments();
    let mut text = String::new();
    for (i, (label, _)) in segs.iter().enumerate() {
        // Roots end in '/' or ':' ('/', "nas:"), or not ("box", "me@box/~").
        if i > 0 && !text.ends_with(['/', ':']) {
            text.push('/');
        }
        text.push_str(&shown(label));
    }
    if width(&text) <= room {
        return text;
    }
    match segs.last() {
        Some((label, _)) if segs.len() > 1 && room > 3 => {
            format!("« {}", ellipsize_middle(&shown(label), room - 2))
        }
        _ => ellipsize_middle(&loc.address().1, room),
    }
}

/// Why the pane's directory cannot be listed, in place of its entries. When its server was
/// not reached, the window with the server's host follows, to change it there, and a button
/// box as the address bar's: try again, or go once the host is edited. Returns where the
/// two are; empty when not shown, as in a pane without the rows for them and a line of the
/// error.
fn draw_error(buf: &mut Buffer, area: Rect, app: &App, id: PaneId, message: &str) -> (Rect, Rect) {
    let w = usize::from(area.width);
    if area.height == 0 || w == 0 {
        return <(Rect, Rect)>::default();
    }
    let fits = area.height > HOST_H && area.width >= HOST_MIN + BUTTON_W;
    let host = app.panes[id].host().filter(|_| fits);
    let lines = wrap(&tr!("pane-error", error = shown(message)), w.saturating_sub(2));
    let room = area.height - if host.is_some() { HOST_H } else { 0 };
    let mut y = area.y;
    for line in lines.iter().take(usize::from(room)) {
        buf.set_stringn(area.x + 1, y, line, w - 1, Style::new().fg(Color::Red));
        y += 1;
    }
    let Some(host) = host else { return <(Rect, Rect)>::default() };
    // A blank row between the two when there is one to spare.
    y += u16::from(y + HOST_H < area.bottom());
    let window = Rect { y, height: HOST_H, width: area.width - BUTTON_W, ..area };
    let button = Rect { x: window.right(), width: BUTTON_W, ..window };
    let edit = match &app.dialog {
        Some(Dialog::Input { purpose: InputPurpose::Host, text, .. }) if id == app.active => {
            Some(text)
        }
        _ => None,
    };
    let border = if edit.is_some() { super::FOCUSED } else { Style::new() };
    // "Enter" edits it in the pane that has the focus, so only there it is named after it.
    let focused = id == app.active && app.focus == Focus::Panes;
    let key = if focused { app.keymap.label(Action::Enter) } else { "" };
    let title = tr!("window-host");
    let inner = super::window(buf, window, Window::new().name(key, &title).border_style(border));
    if edit.is_none() {
        let room = usize::from(inner.width).saturating_sub(2);
        let bold = Style::new().add_modifier(Modifier::BOLD);
        buf.set_stringn(inner.x + 1, inner.y, ellipsize_middle(&shown(&host), room), room, bold);
    }
    let go = edit.is_some_and(|text| app.address_edited(&InputPurpose::Host, text));
    draw_go(buf, button, go, border);
    (window, button)
}

/// The button box beside an address: reload, or go there (`go`) once it is edited.
fn draw_go(buf: &mut Buffer, area: Rect, go: bool, border: Style) {
    let inner = super::window(buf, area, Window::new().border_style(border));
    let bold = Style::new().add_modifier(Modifier::BOLD);
    buf.set_stringn(inner.x + 1, inner.y, if go { GO } else { REFRESH }, 1, bold);
}

fn draw_list(buf: &mut Buffer, area: Rect, app: &App, id: PaneId, offset: usize, cols: Columns) {
    let pane = &app.panes[id];
    let w = usize::from(area.width);
    if area.height == 0 || w == 0 {
        return;
    }
    let dim = Style::new().add_modifier(Modifier::DIM);

    let Columns { name: name_w, size: show_size, time: show_time } = cols;

    let focused = id == app.active && app.focus == Focus::Panes && app.dialog.is_none();
    let hover_row = match &app.drag {
        Drag::Dragging { target: Some(t), .. } if t.pane == id => t.row.map(|r| (r, t.valid)),
        _ => None,
    };
    let dragging = matches!(app.drag, Drag::Dragging { .. });

    for (screen_row, row) in (offset..pane.view.len()).take(usize::from(area.height)).enumerate() {
        let y = area.y + u16::try_from(screen_row).unwrap_or(0);
        let (name, size, time, is_dir) = match pane.view[row] {
            Row::Parent => ("..".to_owned(), String::new(), String::new(), true),
            Row::Entry(i) => {
                let e = &pane.entries[i];
                let name = shown(&e.name);
                let name = if e.is_dir { format!("{name}/") } else { name.into_owned() };
                let size = if e.is_dir { tr!("dir-size") } else { human_size(e.size) };
                let time = e
                    .mtime
                    .as_ref()
                    .map(|t| format_time(t, app.display_tz.as_ref()))
                    .unwrap_or_default();
                (name, size, time, e.is_dir)
            }
        };
        let marked = pane.is_marked(row);
        let mut line = String::with_capacity(w);
        line.push(if marked { '*' } else { ' ' });
        line.push_str(&fit(&ellipsize_name(&name, name_w), name_w));
        if show_size {
            line.push(' ');
            line.push_str(&fit_right(&size, SIZE_W));
        }
        if show_time {
            line.push(' ');
            line.push_str(&fit(&time, TIME_W));
        }

        let mut style = Style::new();
        if is_dir {
            style = style.fg(Color::Blue).add_modifier(Modifier::BOLD);
        }
        if marked {
            style = style.fg(Color::Yellow).add_modifier(Modifier::BOLD);
        }
        if row == pane.cursor && !dragging {
            style = if focused {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style.add_modifier(Modifier::UNDERLINED)
            };
        }
        if let Some((r, valid)) = hover_row
            && r == row
        {
            style = style.fg(Color::Black).bg(if valid { Color::Green } else { Color::Red });
        }
        buf.set_stringn(area.x, y, &line, w, style);
    }

    // Under `..`, when nothing else is listed: that the listing runs, or why it shows none.
    if pane.view.iter().all(|r| *r == Row::Parent) {
        let msg = match pane.status {
            PaneStatus::Loading => Some(with_wait(
                tr!("pane-loading", spinner = SPINNER[app.spinner % SPINNER.len()]),
                pane,
            )),
            PaneStatus::Ready if pane.entries.is_empty() => Some(tr!("pane-empty")),
            PaneStatus::Ready => Some(tr!("pane-no-match")),
            PaneStatus::Error(_) => None,
        };
        let y = area.y + u16::try_from(pane.view.len()).unwrap_or(0);
        if let Some(msg) = msg
            && y < area.y + area.height
        {
            buf.set_stringn(area.x + 1, y, msg, w - 1, dim);
        }
    }
}

/// The scrollbar in the column `bar`, as high as the entries: an arrow at each end, and
/// between them a track with a thumb that marks the visible rows, `(first, count)` of the
/// `count` rows. Nothing is drawn in an empty `bar`, when the entries all fit. Returns
/// where the column, the track and the thumb are for the mouse; the thumb is read back
/// from what the widget drew, so a click lands on what is shown. All of it is dim, so it
/// stays quiet.
fn draw_scrollbar(buf: &mut Buffer, bar: Rect, (first, count): (usize, usize)) -> ScrollbarArea {
    if bar.is_empty() {
        return ScrollbarArea::default();
    }
    let height = usize::from(bar.height);
    let track = Rect { y: bar.y + 1, height: bar.height.saturating_sub(2), ..bar };
    // One position for each way to scroll, so the thumb is at the end when the view is.
    let mut state = ScrollbarState::new(count.saturating_sub(height) + 1)
        .position(first)
        .viewport_content_length(height);
    Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .symbols(SCROLLBAR)
        .style(Style::new().add_modifier(Modifier::DIM))
        .render(bar, buf, &mut state);
    let mut rows =
        (track.top()..track.bottom()).filter(|&y| buf[(track.x, y)].symbol() == SCROLLBAR.thumb);
    let thumb = rows.next().map_or_else(Rect::default, |top| Rect {
        y: top,
        height: 1 + u16::try_from(rows.count()).unwrap_or(0),
        ..track
    });
    ScrollbarArea { bar, track, thumb }
}

/// The pane's last row. While the filter is typed it is drawn over this, by `ui::draw`;
/// otherwise a kept filter (`/rep`) and the whole name of the entry under the cursor,
/// which the list may have shortened.
fn draw_footer(buf: &mut Buffer, area: Rect, app: &App, id: PaneId) {
    let pane = &app.panes[id];
    let w = usize::from(area.width);
    let typing = id == app.active && app.dialog == Some(Dialog::Filter);
    if area.height == 0 || w < 2 || typing {
        return;
    }
    let mut x = area.x + 1;
    let mut room = w - 1;
    if !pane.filter.is_empty() {
        let filter = format!("/{}", shown(&pane.filter));
        let filter = ellipsize_middle(&filter, room.min(w / 2).max(1));
        let (end, _) = buf.set_stringn(x, area.y, &filter, room, Style::new().fg(Color::Yellow));
        room = room.saturating_sub(usize::from(end - x) + 2);
        x = end + 2;
    }
    if room == 0 {
        return;
    }
    if let Some(refresh) = refresh_note(app, id) {
        let style = match pane.refresh {
            _ if app.beat(id).is_some() => Style::new().fg(Color::Yellow),
            _ if matches!(pane.shown, Shown::Failed { .. })
                && pane.status != PaneStatus::Loading =>
            {
                Style::new().fg(Color::Yellow)
            }
            Some(Refresh::Done { .. }) => Style::new().fg(Color::Green),
            _ => Style::new(),
        };
        buf.set_stringn(x, area.y, &refresh, room, style);
    } else if let Some(e) = pane.current() {
        let name = shown(&e.name);
        let name = if e.is_dir { format!("{name}/") } else { name.into_owned() };
        let dim = Style::new().add_modifier(Modifier::DIM);
        buf.set_stringn(x, area.y, ellipsize_middle(&name, room), room, dim);
    }
}

/// A listing's wait is told once it has lasted this many seconds.
const WAIT_TOLD: u64 = 5;

/// `note`, and how long the pending listing has taken once that is long.
fn with_wait(note: String, pane: &Pane) -> String {
    if pane.status == PaneStatus::Loading && pane.waited >= WAIT_TOLD {
        format!("{note} {}", tr!("waited", seconds = pane.waited))
    } else {
        note
    }
}

/// When a listing was made: the time, and the day too when it was not today.
fn listing_time(at: &jiff::ZonedDateTime) -> String {
    let today = jiff::ZonedDateTime::now().date() == at.date();
    at.strftime(if today { "%H:%M:%S" } else { "%m-%d %H:%M" }).to_string()
}

/// That the entries shown are an earlier listing, and whether it is listed anew; or how
/// the refresh the user asked for goes: under way, or what it found, until the cursor
/// moves.
fn refresh_note(app: &App, id: PaneId) -> Option<String> {
    let pane = &app.panes[id];
    if let Some(beat) = app.beat(id) {
        // Rounded up: the last second shows 1, not 0.
        let left = beat.ends.saturating_duration_since(app.clock).as_millis().div_ceil(1000);
        return Some(tr!("server-silent", tried = beat.unanswered, of = beat.of, seconds = left));
    }
    if let (true, Some(at)) = (pane.shown != Shown::Latest, pane.listed_at.as_ref()) {
        let time = listing_time(at);
        return Some(match pane.shown {
            _ if pane.status == PaneStatus::Loading => {
                let spinner = SPINNER[app.spinner % SPINNER.len()];
                with_wait(tr!("earlier-listing-refreshing", spinner = spinner, time = time), pane)
            }
            Shown::Failed { unreachable: true } => tr!("earlier-listing-unreachable", time = time),
            Shown::Failed { unreachable: false } => tr!("earlier-listing-failed", time = time),
            _ => tr!("earlier-listing", time = time),
        });
    }
    match pane.refresh.as_ref()? {
        Refresh::Running => {
            Some(with_wait(tr!("refreshing", spinner = SPINNER[app.spinner % SPINNER.len()]), pane))
        }
        Refresh::Done { cursor, .. } if *cursor != pane.cursor => None,
        Refresh::Done { time, added, removed, changed, .. } => {
            let found: Vec<String> = [
                (*added > 0).then(|| tr!("refresh-added", count = *added)),
                (*removed > 0).then(|| tr!("refresh-removed", count = *removed)),
                (*changed > 0).then(|| tr!("refresh-changed", count = *changed)),
            ]
            .into_iter()
            .flatten()
            .collect();
            let found = if found.is_empty() {
                tr!("refresh-same")
            } else {
                found.join(&tr!("list-separator"))
            };
            Some(format!("{} · {found}", tr!("refreshed", time = time.as_str())))
        }
    }
}

/// Greedy word wrap to `w` cells; long words are cut, and words of wide characters
/// (Chinese, which has no spaces between words) break anywhere to fill the line. A
/// paragraph's indent starts each of its lines, up to half the width.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let body = para.trim_start_matches(' ');
        let indent = " ".repeat((para.len() - body.len()).min(w / 2));
        let mut line = indent.clone();
        for word in body.split(' ') {
            let mut word = word.to_owned();
            loop {
                let empty = line.trim_start_matches(' ').is_empty();
                let sep = usize::from(!empty);
                if width(&line) + sep + width(&word) <= w {
                    if sep == 1 {
                        line.push(' ');
                    }
                    line.push_str(&word);
                    break;
                }
                // A line with no room even for the space takes nothing more, not even
                // characters of no width, which would bring the space along.
                let used = width(&line) + sep;
                let room = w.saturating_sub(used);
                let wide = width(&word) > word.chars().count();
                let mut head = if used <= w && (wide || empty) {
                    super::text::take_width(&word, room).to_owned()
                } else {
                    String::new()
                };
                // A character wider than the line goes on one of its own, or this never ends;
                // without the indent, which would only make that line wider still.
                if head.is_empty() && empty {
                    line.clear();
                    word.graphemes(true).next().unwrap_or_default().clone_into(&mut head);
                }
                if !head.is_empty() {
                    if sep == 1 {
                        line.push(' ');
                    }
                    line.push_str(&head);
                    word = word.split_off(head.len());
                    if word.is_empty() {
                        break;
                    }
                }
                lines.push(std::mem::replace(&mut line, indent.clone()));
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_too_wide_for_the_indent_goes_without_it() {
        // A wide character, and a cluster of a jamo with a syllable, each fill a line of
        // two cells on their own, but not after the indent's cell.
        assert_eq!(wrap(" 中", 2), ["中"]);
        assert_eq!(wrap(" \u{a96f}\u{ac38}", 2), ["\u{a96f}\u{ac38}"]);
        assert_eq!(wrap(" 中文", 3), [" 中", " 文"]);
    }

    #[test]
    fn a_full_line_takes_no_characters_of_no_width() {
        assert_eq!(wrap("( \0中中", 1), ["(", "\0", "中", "中"]);
    }

    #[test]
    fn breadcrumb_joins_the_levels() {
        assert_eq!(breadcrumb(&Location::new("nas:", "backup/2026"), 80), "nas:backup/2026");
        assert_eq!(breadcrumb(&Location::new("/", "home/sky"), 80), "/home/sky");
    }

    #[test]
    fn long_breadcrumb_shows_only_the_current_directory() {
        let loc = Location::new("nas:", "a-long-dir/another-long-dir/photos/2026");
        assert_eq!(breadcrumb(&loc, 20), "« 2026");
        let loc = Location::new("/", "home/a-very-long-directory-name");
        assert_eq!(breadcrumb(&loc, 12), "« a-ver…name");
    }

    #[test]
    fn wrap_breaks_on_words_and_cuts_long_ones() {
        assert_eq!(wrap("aa bb cc", 5), ["aa bb", "cc"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("  ab cd", 5), ["  ab", "  cd"]);
        assert_eq!(wrap("按 Tab 切换窗格", 9), ["按 Tab 切", "换窗格"]);
        assert_eq!(wrap("  一二三四五六", 8), ["  一二三", "  四五六"]);
        assert_eq!(wrap("文件", 1), ["文", "件"]);
        assert_eq!(wrap("\r ab", 1), ["\r", "a", "b"], "only spaces are indent");
    }
}
