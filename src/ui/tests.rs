//! Snapshot tests of whole screens at 80×24 and 160×30.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::Value;

use crate::app::Dialog;
use crate::config::UiConfig;
use crate::event::Entry;
use crate::jobs::{JobState, OpKind, Transfer};
use crate::location::Location;
use crate::rclone::api::{Stats, Transferring};
use crate::testutil::{Harness, dir, fake_fs, file};

fn harness(w: u16, h: u16, left: &str, left_entries: Vec<Value>) -> Harness {
    let (backend, _) = fake_fs(
        &[
            (left, left_entries),
            (
                "nas:backup/2026",
                vec![dir("photos"), file("report-final-v2.pdf", 2_411_724), file("notes.md", 4198)],
            ),
        ],
        &[],
    );
    let loc = Location::parse(left, std::path::Path::new("/"), std::path::Path::new("/"))
        .unwrap_or_else(|e| panic!("{e}"));
    Harness::with(backend, loc, Location::new("nas:", "backup/2026"), UiConfig::default(), w, h)
}

fn projects() -> Vec<Value> {
    vec![
        dir("rse"),
        file("report-final-v3.pdf", 2_516_582),
        file("huge.bin", 1_610_612_736),
        file("very-long-file-name-that-needs-shortening.tar.gz", 12_582_912),
    ]
}

fn with_jobs(h: &mut Harness) {
    let src = Location::new("/", "home/sky/projects");
    let dst = Location::new("nas:", "backup/2026");
    // Chosen to overwrite, so the first starts once its source is seen, without a check
    // of its target.
    let t = |name: &str| Transfer {
        kind: OpKind::Copy,
        src_dir: src.clone(),
        name: name.to_owned(),
        is_dir: false,
        dst_dir: Some(dst.clone()),
        size: None,
        overwrite: true,
        keep_permissions: false,
    };
    h.app.queue.jobs.clear();
    // Build the queue state directly; the fake backend would finish jobs at once.
    let mut q = crate::jobs::Queue::new(1);
    let started = q.push(vec![t("huge.bin"), t("report-final-v3.pdf")]);
    q.pass_source_checks(started);
    q.jobs[0].stats = Stats {
        bytes: 773_094_113,
        total_bytes: 1_610_612_736,
        speed: 54_525_952.0,
        eta: Some(16.0),
        transferring: vec![Transferring {
            name: "huge.bin".into(),
            bytes: 773_094_113,
            size: 1_610_612_736,
        }],
        ..Stats::default()
    };
    h.app.queue = q;
    h.app.panes[0].marks.insert(Entry::file("report-final-v3.pdf", 0).mark());
    h.app.panes[0].marks.insert(Entry::file("huge.bin", 0).mark());
}

#[test]
fn main_screen_80x24() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    insta::assert_snapshot!(h.render());
}

/// The screen at the top of the READMEs, as rse draws it: run with `RSE_README_SCREEN=1`
/// to print it when the drawing has changed.
#[test]
fn the_readmes_show_the_screen_as_rse_draws_it() {
    // The narrowest screen that shows everything, the modification times and a
    // pre-release's version (0.2.0-rc.4) included; the version stands as x.x.x.
    let mut h = harness(109, 24, "/home/sky/projects", projects());
    h.app.version = "x.x.x";
    with_jobs(&mut h);
    // The long name under the cursor, shown whole in the pane's last line.
    h.app.panes[0].cursor = 4;
    let cursor = h.app.panes[1].cursor;
    h.app.panes[1].refresh = Some(crate::app::Refresh::Done {
        time: "14:03:27".into(),
        added: 1,
        removed: 0,
        changed: 0,
        cursor,
        since: None,
    });
    h.app.status = Some(tr!("queued", op = "copy", count = 2));
    let screen = h.render().to_owned();
    if std::env::var_os("RSE_README_SCREEN").is_some() {
        println!("{screen}");
    }
    for (name, readme) in [
        ("README.md", include_str!("../../README.md")),
        ("README/README_CN.md", include_str!("../../README/README_CN.md")),
    ] {
        let block = readme
            .split("```text\n")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .unwrap_or_default();
        let lines = |s: &str| s.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
        assert_eq!(lines(block).trim_end(), lines(&screen).trim_end(), "{name}\n{screen}");
    }
}

/// A job whose total is not known yet says how many entries it has listed.
#[test]
fn a_job_without_a_total_shows_what_it_has_listed() {
    let mut h = harness(120, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    h.app.queue.jobs[0].stats = Stats::default();
    assert!(h.render().contains("starting"), "{}", h.render());
    h.app.queue.jobs[0].stats = Stats { listed: 103_495, ..Stats::default() };
    assert!(h.render().contains("listing, 103495 entries so far"), "{}", h.render());
}

#[test]
fn pane_names_follow_a_swap() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.press_mod(KeyCode::Char('u'), crossterm::event::KeyModifiers::CONTROL);
    let screen = h.render().to_owned();
    let row = screen.lines().nth(3).unwrap_or_default();
    let (remote, local) = (row.find("[2] Remote"), row.find("[4] Local"));
    assert!(remote.is_some() && local.is_some(), "{screen}");
}

#[test]
fn main_screen_in_chinese() {
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    let screen = h.render().to_owned();
    assert!(screen.contains("[1] 地址") && screen.contains("[5] 传输"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn delete_confirmation_and_help_in_chinese() {
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.app.panes[0].marks.insert(Entry::dir("rse").mark());
    h.app.panes[0].marks.insert(Entry::file("huge.bin", 0).mark());
    h.press(KeyCode::F(8));
    insta::assert_snapshot!("delete_in_chinese", h.render());
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('?'));
    insta::assert_snapshot!("help_in_chinese", h.render());
}

#[test]
fn overwrite_mode_row_in_chinese() {
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.press(KeyCode::Char('O'));
    let screen = h.render().to_owned();
    let top = screen.lines().next().unwrap_or_default();
    assert_eq!(top, " 覆写模式  已有的文件会被直接覆盖，不再询问；按 O 关闭", "{screen}");
    // The panes move down a row.
    assert!(screen.lines().nth(1).is_some_and(|l| l.starts_with("╭──────╮")), "{screen}");
}

#[test]
fn main_screen_160x30_shows_times() {
    let mut h = harness(160, 30, "/home/sky/projects", projects());
    with_jobs(&mut h);
    let screen = h.render().to_owned();
    assert!(screen.contains("2026-10-20 08:15"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn narrow_panes_hide_the_time_column() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    assert!(!h.render().contains("2026-10-20"));
    let mut wide = harness(100, 24, "/home/sky/projects", projects());
    assert!(wide.render().contains("2026-10-20 08:15"));
}

#[test]
fn long_path_keeps_name_column_and_ellipsizes_title() {
    let deep = "/home/sky/a-really-long-directory-name/another-quite-long-directory/photos/2026";
    let mut h = harness(80, 24, deep, projects());
    let screen = h.render().to_owned();
    let bar = screen.lines().nth(1).unwrap_or_default();
    assert!(bar.starts_with("│ Local ││ ☆ ││ « 2026 "), "{bar}");
    // The name column still shows names, not just sizes.
    assert!(screen.contains("report-final-v3.pdf"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn empty_queue_shows_idle() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    let screen = h.render().to_owned();
    let lines: Vec<&str> = screen.lines().collect();
    let n = lines.len();
    // The key hints and the message line under the window.
    assert!(lines[n - 5].starts_with("╭─") && lines[n - 5].contains("[5] Transfers"));
    assert!(lines[n - 4].starts_with("│ idle "), "{screen}");
    assert!(lines[n - 3].starts_with("╰─"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn focused_queue_expands_with_current_file() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    h.app.focus = crate::app::Focus::Queue;
    // The running job, under the newer one queued.
    h.app.queue_cursor = 1;
    let screen = h.render().to_owned();
    assert!(screen.contains("↳ huge.bin"), "{screen}");
    insta::assert_snapshot!(screen);
}

#[test]
fn failed_and_done_jobs() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    h.app.queue.jobs[0].state = JobState::Done;
    h.app.queue.jobs[1].state = JobState::Failed("permission denied".into());
    let screen = h.render().to_owned();
    assert!(screen.contains("failed: permission denied"), "{screen}");
    assert!(screen.contains("1 done · 1 failed"), "{screen}");
}

/// Two clicks within the double-click time, at a cell.
fn double_click(h: &mut Harness, x: u16, y: u16) {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
    let t = std::time::Instant::now() + std::time::Duration::from_secs(5);
    for at in [t, t + std::time::Duration::from_millis(200)] {
        h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, at);
        h.mouse_at(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE, at);
    }
    h.settle();
}

#[test]
fn r_redoes_a_done_job_and_marks_it_redone() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    h.app.queue.jobs[0].state = JobState::Done;
    h.app.focus = crate::app::Focus::Queue;
    h.app.queue_cursor = 1;
    let screen = h.render().to_owned();
    assert!(screen.contains("r redo"), "{screen}");
    h.press(KeyCode::Char('r'));
    // The fake backend does it again at once, and the redo is noted as done.
    let job = &h.app.queue.jobs[0];
    assert_eq!(job.redos.len(), 1);
    assert!(matches!(job.redos[0].ended, Some((_, crate::jobs::Outcome::Done))));
    let screen = h.render().to_owned();
    assert!(screen.contains("(redone) copy huge.bin"), "{screen}");
}

#[test]
fn a_double_click_shows_a_jobs_details_and_its_redos_as_a_tree() {
    use crate::jobs::{Outcome, Redo};
    let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap();
    let mut h = harness(80, 40, "/home/sky/projects", projects());
    with_jobs(&mut h);
    let job = &mut h.app.queue.jobs[0];
    job.state = JobState::Done;
    job.queued_at = at("2026-12-20T09:00:00Z");
    job.ended_at = Some(at("2026-12-20T09:30:05Z"));
    job.redos = (1..=5)
        .map(|i| Redo {
            at: at(&format!("2026-12-20T09:{i}0:00Z")),
            ended: Some((
                at(&format!("2026-12-20T09:{i}0:0{i}Z")),
                if i == 4 { Outcome::Failed } else { Outcome::Done },
            )),
        })
        .collect();
    h.render();
    let (x, y) = h.find("copy huge.bin");
    double_click(&mut h, x, y);
    let screen = h.render().to_owned();
    for line in [
        "Queued at 2026-12-20 09:00:00",
        "Done at 2026-12-20 09:30:05",
        "Redone 5 times",
        "├─ 2026-12-20 09:50:05  succeeded",
        "├─ 2026-12-20 09:40:04  failed",
        "├─ 2026-12-20 09:30:03  succeeded",
        "└─ (more)",
    ] {
        assert!(screen.contains(line), "{line}\n{screen}");
    }
    assert!(!screen.contains("09:20:02"), "{screen}");
    // (more) shows the older redos a level down, and becomes (less).
    let (x, y) = h.find("(more)");
    double_click(&mut h, x, y);
    let screen = h.render().to_owned();
    assert!(screen.contains("└─ (less)"), "{screen}");
    assert!(screen.contains("   ├─ 2026-12-20 09:20:02  succeeded"), "{screen}");
    assert!(screen.contains("   └─ 2026-12-20 09:10:01  succeeded"), "{screen}");
    insta::assert_snapshot!(screen);
    let (x, y) = h.find("(less)");
    double_click(&mut h, x, y);
    let screen = h.render().to_owned();
    assert!(screen.contains("└─ (more)") && !screen.contains("09:20:02"), "{screen}");
    // A double click on the job hides its details.
    let (x, y) = h.find("copy huge.bin");
    double_click(&mut h, x, y);
    assert!(!h.render().contains("Redone"));
}

/// Key hints cut at the window's right end are marked there with a reverse `…`.
#[test]
fn cut_queue_hints_end_in_a_reverse_ellipsis() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    with_jobs(&mut h);
    h.app.queue.jobs[0].state = JobState::Done;
    h.app.focus = crate::app::Focus::Queue;
    let area = Rect::new(0, 0, 80, 24);
    let mut buf = Buffer::empty(area);
    crate::ui::draw_buffer(&mut buf, area, &h.app);
    let y = (0..24)
        .find(|&y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>().contains("r retry"))
        .unwrap();
    let row: String = (0..80).map(|x| buf[(x, y)].symbol()).collect();
    assert!(row.ends_with("… │"), "{row}");
    assert!(buf[(77, y)].modifier.contains(ratatui::style::Modifier::REVERSED));
    assert!(!buf[(76, y)].modifier.contains(ratatui::style::Modifier::REVERSED));
}

#[test]
fn job_details_in_chinese() {
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let mut h = harness(80, 30, "/home/sky/projects", projects());
    with_jobs(&mut h);
    let job = &mut h.app.queue.jobs[0];
    job.state = JobState::Done;
    job.queued_at = "2026-12-20T09:00:00Z".parse().unwrap();
    job.ended_at = Some("2026-12-20T09:30:05Z".parse().unwrap());
    job.redos = vec![crate::jobs::Redo { at: job.queued_at, ended: None }];
    h.app.queue_details.insert(job.id);
    h.app.focus = crate::app::Focus::Queue;
    h.app.queue_cursor = 1;
    let screen = h.render().to_owned();
    for line in [
        "（已重做）",
        "加入于 2026-12-20 09:00:00",
        "重做 1 次",
        "└─ 2026-12-20 09:00:00  进行中",
        "r 重做",
    ] {
        assert!(screen.contains(line), "{line}\n{screen}");
    }
}

#[test]
fn delete_confirmation_dialog() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.app.panes[0].marks.insert(Entry::dir("rse").mark());
    h.app.panes[0].marks.insert(Entry::file("huge.bin", 0).mark());
    h.press(KeyCode::F(8));
    assert!(matches!(h.app.dialog, Some(Dialog::Confirm { focus: 1, .. })));
    insta::assert_snapshot!(h.render());
}

#[test]
fn long_remote_filter_scrolls_inside_the_picker() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.press(KeyCode::Char('g'));
    h.type_text(&"x".repeat(60));
    let area = Rect::new(0, 0, 80, 24);
    let (map, cursor) = crate::ui::draw_buffer(&mut Buffer::empty(area), area, &h.app);
    let (picker, (x, y)) = (map.dialog.unwrap(), cursor.unwrap());
    assert!(x > picker.x && x + 1 < picker.right() && y == picker.y + 1, "{x},{y} in {picker:?}");
    assert!(h.render().contains("│ <xxxxxxxxxx"), "{}", h.screen);
}

#[test]
fn wide_file_names_line_up() {
    let mut h = harness(
        80,
        24,
        "/home/sky/projects",
        vec![file("报告-最终版本-第三稿-很长的名字.pdf", 1), file("ascii.txt", 2)],
    );
    let screen = h.render().to_owned();
    let sizes: Vec<usize> = screen
        .lines()
        .filter(|l| l.contains(".pdf") || l.contains("ascii.txt"))
        .map(|l| crate::ui::text::width(l.split_once('│').map_or(l, |(left, _)| left)))
        .collect();
    assert!(sizes.len() >= 2, "{screen}");
    assert!(sizes.iter().all(|w| *w == sizes[0]), "size column misaligned:\n{screen}");
}

#[test]
fn tiny_terminal_does_not_panic() {
    for (w, hgt) in [(1, 1), (9, 3), (12, 6), (30, 8), (40, 10)] {
        let mut h = harness(w, hgt, "/home/sky/projects", projects());
        with_jobs(&mut h);
        h.press(KeyCode::F(8));
        h.render();
        h.app.queue.overwrite = true;
        h.render();
    }
}

/// Every hint has a place in the order they are left out in, and only one.
#[test]
fn every_hint_has_a_priority() {
    let mut shown: Vec<_> = super::HINTS.iter().map(|(a, _)| format!("{a:?}")).collect();
    let mut kept: Vec<_> = super::HINT_PRIORITY.iter().map(|a| format!("{a:?}")).collect();
    shown.sort();
    kept.sort();
    assert_eq!(shown, kept);
}

/// At 80 columns the hints leave room for help, and nothing covers the hints row.
#[test]
fn help_is_always_among_the_hints() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    let screen = h.render().to_owned();
    let hints = screen.lines().nth(22).unwrap_or_default();
    assert!(hints.contains("? Help"), "{hints}");
    h.app.dialog = Some(Dialog::Help { scroll: 0 });
    let screen = h.render().to_owned();
    let hints = screen.lines().nth(22).unwrap_or_default();
    assert!(hints.starts_with(" F2 Rename"), "{hints}");
}

#[test]
fn settings_page() {
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    h.press(KeyCode::F(4));
    h.press(KeyCode::PageDown);
    h.press(KeyCode::Down);
    insta::assert_snapshot!("settings_page", h.render());
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    insta::assert_snapshot!("settings_page_in_chinese", h.render());
    // The list of a setting's values, opened under it.
    h.press(KeyCode::Enter);
    insta::assert_snapshot!("settings_page_with_a_list_open", h.render());
}

/// With room for it, the arrows of all values stand in two columns, each value in the
/// middle between them.
#[test]
fn settings_page_on_a_wide_screen() {
    let mut h = harness(120, 30, "/home/sky/projects", projects());
    h.press(KeyCode::F(4));
    insta::assert_snapshot!("settings_page_wide", h.render());
    // A value being typed stays in the middle, where it stood, in a field as wide as the
    // cells between the arrows, and stays in the middle as the text grows.
    h.press(KeyCode::Down);
    let (x, y) = h.find("4  ");
    h.press(KeyCode::Enter);
    assert_eq!(h.find("4  "), (x, y));
    let (back, forward) = (h.find("◂").0, h.find("▸").0);
    let underlined = |h: &crate::testutil::Harness, x| {
        h.cell_modifiers(x, y).contains(ratatui::style::Modifier::UNDERLINED)
    };
    assert!(underlined(&h, back + 2) && underlined(&h, forward - 2));
    assert!(!underlined(&h, back + 1) && !underlined(&h, forward - 1));
    h.press(KeyCode::Char('2'));
    h.press(KeyCode::Char('0'));
    assert_eq!(h.find("420  "), (x - 1, y));
}

/// The host of a server that cannot be reached, under the error, and while it is edited.
#[test]
fn a_server_not_reached_in_chinese() {
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let backend = crate::rclone::FakeBackend::new(|method, input| match method {
        "operations/list" if input["fs"] == "/home/sky" => Ok(serde_json::json!({ "list": [] })),
        "operations/list" => {
            let why = "NewFs: couldn't connect SSH: dial tcp: lookup ws1: no such host";
            Err(crate::rclone::RpcError::new(500, why))
        }
        "config/get" => Ok(serde_json::json!({"type": "sftp", "host": "ws1"})),
        _ => Ok(serde_json::json!({})),
    });
    let (left, right) = (Location::new("/", "home/sky"), Location::new("ws1:", "/srv"));
    let mut h = Harness::new(std::sync::Arc::new(backend), left, right);
    h.wait_until(|a| a.panes[1].host().is_some());
    h.press(KeyCode::Tab);
    insta::assert_snapshot!("not_reached_in_chinese", h.render());
    h.press(KeyCode::Enter);
    h.type_text("0");
    insta::assert_snapshot!("host_edited_in_chinese", h.render());
}

/// A server's sign-in words in a login's terminal, the code typed so far hidden; then in
/// Chinese, and on a screen too low for them all.
#[test]
fn a_login_terminal() {
    let prompt = "(me@login.example.org) \n\
        ==================================================\n\
        \x20 Open: https://sso.example.org/realms/x/device?user_code=ABCD-EFGH\n\
        \x20 Code: ABCD-EFGH\n\
        \x20 Authenticate with your credentials\n\
        ==================================================\n\
        \n\
        Press ENTER after approving in the browser: ";
    let ask = |h: &mut Harness| {
        let (reply, _answer) = crossbeam_channel::bounded(1);
        let question = crate::rclone::system_ssh::SshQuestion {
            prompt: prompt.to_owned(),
            can_remember: false,
            notice: Some("ssh: Permission denied, please try again.".to_owned()),
            confirm: false,
            login: 1,
            in_terminal: true,
        };
        h.app.handle(crate::event::Event::SshPrompt { question, reply }, std::time::Instant::now());
        h.type_text("abc");
        h.render().to_owned()
    };
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    insta::assert_snapshot!("login_terminal", ask(&mut h));
    crate::i18n::set_for_this_thread(crate::config::Language::ZhCn);
    let mut h = harness(80, 24, "/home/sky/projects", projects());
    insta::assert_snapshot!("login_terminal_in_chinese", ask(&mut h));
    let mut h = harness(80, 8, "/home/sky/projects", projects());
    let screen = ask(&mut h);
    assert!(screen.contains("Press ENTER") && !screen.contains("abc"), "{screen}");
}
