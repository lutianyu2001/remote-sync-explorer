//! The transfer queue below the panes.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::panes::SPINNER;
use super::text::{
    ellipsize_middle, fit, fit_right, format_eta, human_size, shown, take_width, width,
};
use crate::app::{App, Focus, cancellable, job_label};
use crate::jobs::{Job, JobState, Outcome, Redo};
use crate::keymap::Action;

const BAR_W: usize = 12;

/// Rows the transfer window needs, borders and the header row included: no jobs when
/// empty, 3 lines normally, more while focused, for every job and the details shown.
pub fn height(app: &App, screen_height: u16) -> u16 {
    let jobs = if app.focus == Focus::Queue {
        // One more row for the selected job's current file.
        let want = u16::try_from(lines(app, false).len() + 1).unwrap_or(u16::MAX);
        want.clamp(3, (screen_height / 2).saturating_sub(3).max(3))
    } else if app.queue.visible().is_empty() {
        0
    } else {
        3
    };
    jobs + 3
}

/// A job's row on screen: the row, the job's index and the column of its cancel mark.
pub type JobRow = (u16, usize, u16);
/// A row of a job's details: the row, the job's index and whether it folds older redos.
pub type DetailRow = (u16, usize, bool);

/// A line of the transfer window under its header.
enum Line {
    /// A job, by its index in the queue.
    Job(usize),
    /// The file the selected job is sending.
    File(usize),
    /// A line of a job's details; `toggles` for the one that shows or hides older redos.
    Detail { index: usize, text: String, toggles: bool },
}

impl Line {
    fn index(&self) -> usize {
        match self {
            Self::Job(i) | Self::File(i) | Self::Detail { index: i, .. } => *i,
        }
    }
}

/// The redos shown before the rest are folded away under a line of their own.
const RECENT_REDOS: usize = 3;

/// Every line under the header: each job, the selected one's current file while
/// `focused`, and the details of those shown.
fn lines(app: &App, focused: bool) -> Vec<Line> {
    let mut out = Vec::new();
    for (index, job) in app.queue.visible().into_iter().enumerate() {
        out.push(Line::Job(index));
        if focused
            && index == app.queue_cursor
            && job.state.is_active()
            && job.current_file().is_some()
        {
            out.push(Line::File(index));
        }
        if app.queue_details.contains(&job.id) {
            let all = app.queue_all_redos.contains(&job.id);
            out.extend(details(app, job, all).into_iter().map(|(text, toggles)| Line::Detail {
                index,
                text,
                toggles,
            }));
        }
    }
    out
}

/// A job's details: when it was queued and ended, and how many times it was redone,
/// with the last three redos as branches of a tree, the newest first, and a branch that
/// shows the rest under it when `all`, or hides them.
fn details(app: &App, job: &Job, all: bool) -> Vec<(String, bool)> {
    let time = |t: &jiff::Timestamp| clock(t, app.display_tz.as_ref());
    let mut out =
        vec![(format!("     {}", tr!("job-queued-at", time = time(&job.queued_at))), false)];
    if let Some(t) = &job.ended_at {
        let line = if job.state == JobState::Done {
            tr!("job-done-at", time = time(t))
        } else {
            tr!("job-ended-at", time = time(t))
        };
        out.push((format!("     {line}"), false));
    }
    if job.redos.is_empty() {
        return out;
    }
    out.push((format!("     {}", tr!("job-redos", count = job.redos.len())), false));
    let redo = |r: &Redo| {
        let (at, how) = match r.ended {
            Some((at, Outcome::Done)) => (at, tr!("redo-done")),
            Some((at, Outcome::Failed)) => (at, tr!("redo-failed")),
            Some((at, Outcome::Cancelled)) => (at, tr!("job-cancelled")),
            Some((at, Outcome::Skipped)) => (at, tr!("job-skipped")),
            None => (r.at, tr!("redo-running")),
        };
        format!("{}  {how}", time(&at))
    };
    let newest: Vec<&Redo> = job.redos.iter().rev().collect();
    let (recent, older) = newest.split_at(newest.len().min(RECENT_REDOS));
    for (i, r) in recent.iter().enumerate() {
        let last = i + 1 == recent.len() && older.is_empty();
        out.push((format!("     {} {}", if last { "└─" } else { "├─" }, redo(r)), false));
    }
    if !older.is_empty() {
        let toggle = if all { tr!("redos-fewer") } else { tr!("redos-more") };
        out.push((format!("     └─ {toggle}"), true));
        if all {
            for (i, r) in older.iter().enumerate() {
                let branch = if i + 1 == older.len() { "└─" } else { "├─" };
                out.push((format!("        {branch} {}", redo(r)), false));
            }
        }
    }
    out
}

/// A time in the details, to the second, as redos may come within a minute.
fn clock(t: &jiff::Timestamp, tz: Option<&jiff::tz::TimeZone>) -> String {
    let tz = tz.cloned().unwrap_or_else(jiff::tz::TimeZone::system);
    t.to_zoned_datetime(tz).strftime("%Y-%m-%d %H:%M:%S").to_string()
}

/// Draws the transfer window, labelled (`[5] Transfers`) in its top left corner: counts
/// on the first row, then a row for each job of the endpoints the panes show, and under
/// a job the details shown. Returns the job rows (row, index, cancel column) and the
/// detail rows (row, index, whether it shows or hides older redos).
pub fn draw(buf: &mut Buffer, area: Rect, app: &App) -> (Vec<JobRow>, Vec<DetailRow>) {
    let focused = app.focus == Focus::Queue;
    // Red while a job of the endpoints shown has failed, so that it is not missed.
    let failed = app.queue.visible().iter().any(|j| matches!(j.state, JobState::Failed(_)));
    let border = match (focused, failed) {
        (true, _) => super::FOCUSED,
        (false, true) => FAILED.add_modifier(Modifier::BOLD),
        (false, false) => Style::new(),
    };
    let name = tr!("window-transfers");
    let window = super::named(app, Action::FocusQueue, &name).border_style(border);
    let area = super::window(buf, area, window);
    if area.height == 0 {
        return (Vec::new(), Vec::new());
    }
    let w = usize::from(area.width);
    draw_header(buf, area, app, focused);

    let jobs = app.queue.visible();
    let rows = usize::from(area.height - 1);
    if rows == 0 || jobs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let lines = lines(app, focused);
    // Focused, the selected job with what is shown under it, as far as it fits. Unfocused,
    // from the newest job under way, waiting for a retry or failed: the jobs below it are
    // older, and those above only queued.
    let start = if focused {
        let first = lines.iter().position(|l| matches!(l, Line::Job(i) if *i == app.queue_cursor));
        let first = first.unwrap_or(0);
        let end = lines.iter().rposition(|l| l.index() == app.queue_cursor).unwrap_or(first);
        (end + 1).saturating_sub(rows).min(first)
    } else {
        let anchor = jobs.iter().position(|j| noteworthy(&j.state)).unwrap_or(0);
        let at = lines.iter().position(|l| matches!(l, Line::Job(i) if *i == anchor));
        at.unwrap_or(0).min(lines.len().saturating_sub(rows))
    };

    let dim = Style::new().add_modifier(Modifier::DIM);
    let (mut hits, mut detail_hits) = (Vec::new(), Vec::new());
    for (y, line) in (area.y + 1..area.y + area.height).zip(lines.iter().skip(start)) {
        match line {
            Line::Job(index) => {
                let selected = focused && *index == app.queue_cursor;
                let row = Rect { y, height: 1, ..area };
                let cancel_x = draw_job(buf, row, app, jobs[*index], selected);
                hits.push((y, *index, cancel_x));
            }
            Line::File(index) => {
                let t = &jobs[*index].stats.transferring[0];
                let line = format!(
                    "     ↳ {}  {} / {}",
                    shown(&t.name),
                    human_size(t.bytes),
                    human_size(t.size)
                );
                buf.set_stringn(area.x, y, ellipsize_middle(&line, w), w, dim);
            }
            Line::Detail { index, text, toggles } => {
                buf.set_stringn(area.x, y, ellipsize_middle(text, w), w, dim);
                detail_hits.push((y, *index, *toggles));
            }
        }
    }
    (hits, detail_hits)
}

/// Failed jobs, and the count of them.
const FAILED: Style = Style::new().fg(Color::Red);
/// Jobs waiting to be tried again.
const RETRYING: Style = Style::new().fg(Color::Yellow);

/// A job the transfer window shows first when it is not focused.
fn noteworthy(state: &JobState) -> bool {
    state.is_active() || matches!(state, JobState::Failed(_) | JobState::Retrying { .. })
}

fn draw_header(buf: &mut Buffer, area: Rect, app: &App, focused: bool) {
    let jobs = app.queue.visible();
    let count = |f: fn(&JobState) -> bool| jobs.iter().filter(|j| f(&j.state)).count();
    let done = count(|s| *s == JobState::Done);
    let failed = count(|s| matches!(s, JobState::Failed(_)));
    let retrying = count(|s| matches!(s, JobState::Retrying { .. }));
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let mut parts = Vec::new();
    if jobs.is_empty() && app.queue.elsewhere() == 0 {
        parts.push((tr!("queue-idle"), bold));
    } else {
        parts.push((tr!("queue-running", count = count(JobState::is_active)), bold));
        parts.push((tr!("queue-queued", count = count(|s| *s == JobState::Queued)), bold));
        if retrying > 0 {
            parts.push((tr!("queue-retrying", count = retrying), RETRYING.patch(bold)));
        }
        if done > 0 {
            parts.push((tr!("queue-done", count = done), bold));
        }
        if failed > 0 {
            parts.push((tr!("queue-failed", count = failed), FAILED.patch(bold)));
        }
        let elsewhere = app.queue.elsewhere();
        if elsewhere > 0 {
            parts.push((tr!("queue-elsewhere", count = elsewhere), bold));
        }
    }
    // `2 running · 1 queued`, each part in its own style.
    let mut x = area.x + 1;
    let end = area.x + area.width;
    for (i, (text, style)) in parts.iter().enumerate() {
        let text = if i == 0 { text.clone() } else { format!(" · {text}") };
        x = put(buf, x, end, area.y, &text, *style);
    }
    if focused {
        // r does again what is selected: a failed job, or a done one.
        let done = jobs.get(app.queue_cursor).is_some_and(|j| j.state == JobState::Done);
        let r = if done { tr!("queue-key-redo") } else { tr!("queue-key-retry") };
        put(buf, x, end, area.y, &format!("   {}", tr!("queue-keys", r = r)), bold);
    }
}

/// Writes `text` at `x` on row `y`, as much of it as fits before `end`, a cut marked
/// with a reverse `…` given two columns; returns where it ends.
fn put(buf: &mut Buffer, x: u16, end: u16, y: u16, text: &str, style: Style) -> u16 {
    let room = usize::from(end.saturating_sub(x));
    if width(text) <= room {
        buf.set_stringn(x, y, text, room, style);
        return x + u16::try_from(width(text)).unwrap_or(0);
    }
    let kept = take_width(text, room.saturating_sub(2));
    buf.set_stringn(x, y, kept, room, style);
    if room >= 2 {
        let at = x + u16::try_from(width(kept)).unwrap_or(0);
        buf.set_stringn(at, y, "…", 1, style.add_modifier(Modifier::REVERSED));
    }
    end
}

/// Draws one job row and returns the column of its cancel mark.
fn draw_job(buf: &mut Buffer, area: Rect, app: &App, job: &Job, selected: bool) -> u16 {
    let w = usize::from(area.width);
    let right = match &job.state {
        JobState::Queued => tr!("job-queued"),
        JobState::Checking => tr!("job-checking", spinner = SPINNER[app.spinner % SPINNER.len()]),
        JobState::Running | JobState::Cancelling | JobState::Pausing => running_text(app, job),
        JobState::Done => tr!("job-done"),
        JobState::Failed(e) => tr!("job-failed", error = e.as_str()),
        JobState::Cancelled => tr!("job-cancelled"),
        JobState::Skipped => tr!("job-skipped"),
        JobState::Retrying { error, left, .. } => tr!(
            "job-retrying-in",
            attempt = job.attempts,
            of = app.queue.retry_policy().retries,
            seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0),
            error = error.as_str()
        ),
    };
    let right_w = match job.state {
        JobState::Failed(_) | JobState::Retrying { .. } => (w / 2).min(width(&right)),
        _ => width(&right),
    };
    let right = take_width(&right, right_w);
    let marker = if selected { " > " } else { "   " };
    let label = if job.redos.is_empty() {
        job_label(job)
    } else {
        format!("{} {}", tr!("job-redone"), job_label(job))
    };
    let label_w = w.saturating_sub(3 + right_w + 2 + 2);
    let line = format!(
        "{marker}{}  {}{}",
        fit(&ellipsize_middle(&label, label_w), label_w),
        fit_right(right, right_w),
        if cancellable(&job.state) { " ✕" } else { "  " }
    );
    let style = match job.state {
        JobState::Failed(_) => FAILED.add_modifier(Modifier::BOLD),
        JobState::Retrying { .. } => RETRYING,
        JobState::Done | JobState::Cancelled | JobState::Skipped => {
            Style::new().add_modifier(Modifier::DIM)
        }
        _ => Style::new(),
    };
    let style = if selected { style.add_modifier(Modifier::REVERSED) } else { style };
    buf.set_stringn(area.x, area.y, &line, w, style);
    area.x + area.width.saturating_sub(1)
}

fn running_text(app: &App, job: &Job) -> String {
    if matches!(job.state, JobState::Cancelling | JobState::Pausing) {
        return tr!("job-stopping");
    }
    let Some(f) = job.fraction() else {
        let spinner = SPINNER[app.spinner % SPINNER.len()];
        // A directory's entries are counted before its total is known.
        return match job.stats.listed {
            0 => tr!("job-starting", spinner = spinner),
            listed => tr!("job-listing", spinner = spinner, count = listed),
        };
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let filled = ((f * BAR_W as f64).round() as usize).min(BAR_W);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(BAR_W - filled));
    #[allow(clippy::cast_possible_truncation)]
    let speed = format!("{}/s", human_size(job.stats.speed as i64));
    let eta = job.stats.eta.map(format_eta).unwrap_or_default();
    format!("{bar} {:>4} {:>10} {:>6}", format!("{:.0}%", f * 100.0), speed, eta)
}
