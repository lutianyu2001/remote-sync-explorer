use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::style::Color;
use serde_json::{Value, json};

use super::*;
use crate::config::{DropAction, UiConfig};
use crate::endpoint::Scheme;
use crate::jobs::Engine;
use crate::rclone::system_ssh::LoginNews;
use crate::rclone::{Backend as _, FakeBackend};
use crate::testutil::{Harness, Tree, dir, fake_fs, file};

fn home() -> Location {
    Location::new("/", "home/sky")
}

fn nas() -> Location {
    Location::new("nas:", "backup")
}

/// Left: /home/sky with two dirs, two files and a dot file. Right: nas:backup.
fn standard() -> Harness {
    let (backend, _) = fake_fs(
        &[
            (
                "/home/sky",
                vec![
                    file("b.txt", 2048),
                    dir("projects"),
                    file(".bashrc", 10),
                    dir("Docs"),
                    file("a.pdf", 3_000_000),
                ],
            ),
            ("/home/sky/projects", vec![file("main.rs", 100), dir("rse")]),
            ("/home/sky/Docs", vec![]),
            ("nas:backup", vec![file("a.pdf", 1), dir("photos")]),
            ("nas:backup/photos", vec![]),
            ("/home", vec![dir("sky")]),
            ("/", vec![dir("home")]),
            ("s3:", vec![dir("bucket")]),
        ],
        &[],
    );
    Harness::new(backend, home(), nas())
}

fn names(h: &Harness, pane: usize) -> Vec<String> {
    let p = &h.app.panes[pane];
    (0..p.view.len()).map(|r| p.entry(r).map_or("..".to_owned(), |e| e.name.clone())).collect()
}

fn cursor_name(h: &Harness, pane: usize) -> String {
    let p = &h.app.panes[pane];
    p.entry(p.cursor).map_or("..".to_owned(), |e| e.name.clone())
}

fn select(h: &mut Harness, name: &str) {
    let p = &h.app.panes[h.app.active];
    let row = (0..p.view.len())
        .find(|&r| p.entry(r).is_some_and(|e| e.name == name))
        .unwrap_or_else(|| panic!("{name} not listed"));
    h.app.panes[h.app.active].cursor = row;
    h.render();
}

fn last_call(h: &Harness, method: &str) -> Value {
    h.calls(method).last().cloned().unwrap_or_else(|| panic!("no call to {method}"))
}

// ----- browsing ------------------------------------------------------------------

#[test]
fn initial_listing_sorts_dirs_first_and_hides_dot_files() {
    let h = standard();
    assert_eq!(h.app.panes[0].status, PaneStatus::Ready);
    assert_eq!(names(&h, 0), ["..", "Docs", "projects", "a.pdf", "b.txt"]);
    assert_eq!(names(&h, 1), ["..", "photos", "a.pdf"]);
}

#[test]
fn enter_and_parent_restore_the_cursor() {
    let mut h = standard();
    select(&mut h, "projects");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, home().join("projects"));
    assert_eq!(names(&h, 0), ["..", "rse", "main.rs"]);
    h.press(KeyCode::Backspace);
    assert_eq!(h.app.panes[0].loc, home());
    assert_eq!(cursor_name(&h, 0), "projects");
    // ".." with "Enter" also goes up.
    h.press(KeyCode::Home);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, Location::new("/", "home"));
    assert_eq!(cursor_name(&h, 0), "sky");
}

#[test]
fn letter_aliases_navigate_too() {
    let mut h = standard();
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(cursor_name(&h, 0), "projects");
    h.press(KeyCode::Char('l'));
    assert_eq!(h.app.panes[0].loc, home().join("projects"));
    h.press(KeyCode::Char('h'));
    assert_eq!(h.app.panes[0].loc, home());
    h.press(KeyCode::End);
    assert_eq!(cursor_name(&h, 0), "b.txt");
    h.press(KeyCode::Char('k'));
    assert_eq!(cursor_name(&h, 0), "a.pdf");
}

#[test]
fn stale_listing_does_not_overwrite_a_newer_one() {
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", vec![dir("slow"), dir("fast")]),
            ("/home/sky/slow", vec![file("old.txt", 1)]),
            ("/home/sky/fast", vec![file("new.txt", 1)]),
            ("nas:backup", vec![]),
        ],
        &[("/home/sky/slow", Duration::from_millis(400))],
    );
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "slow");
    // Enter "slow", then immediately go back and into "fast" while "slow" is still listing.
    let now = Instant::now();
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), now);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)), now);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    select(&mut h, "fast");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, home().join("fast"));
    assert_eq!(names(&h, 0), ["..", "new.txt"]);
}

/// While a directory lists, `..` is there under the cursor, and Enter on it goes back
/// at once: the directory left is shown as listed before, the cursor on the directory
/// just left, while it is listed anew.
#[test]
fn the_parent_row_is_there_while_a_directory_lists() {
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", vec![dir("slow"), file("a.txt", 1)]),
            ("/home/sky/slow", vec![file("old.txt", 1)]),
            ("nas:backup", vec![]),
        ],
        &[("/home/sky/slow", Duration::from_millis(400))],
    );
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "slow");
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Instant::now());
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    assert_eq!(names(&h, 0), [".."]);
    assert_eq!(cursor_name(&h, 0), "..");
    let screen = h.render().to_owned();
    assert!(screen.contains("..") && screen.contains("loading…"), "{screen}");
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Instant::now());
    assert_eq!(h.app.panes[0].loc, home());
    assert_eq!(names(&h, 0), ["..", "slow", "a.txt"], "shown before it is listed");
    assert_eq!(cursor_name(&h, 0), "slow");
    assert_eq!(h.app.panes[0].shown, Shown::Earlier);
    assert!(h.render().contains("list from"), "{}", h.screen);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].shown, Shown::Latest);
    assert_eq!(cursor_name(&h, 0), "slow");
    assert!(h.render().contains("no change"), "{}", h.screen);
}

/// /home/sky lists slowly, its subdirectory at once; the left pane has been in both.
fn back_from_a_subdirectory() -> Harness {
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", vec![dir("sub"), file("a.txt", 1), file("b.txt", 1)]),
            ("/home/sky/sub", vec![]),
            ("nas:backup", vec![]),
        ],
        &[("/home/sky", Duration::from_millis(600))],
    );
    let mut h = Harness::new(backend, home(), nas());
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    select(&mut h, "sub");
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)), Instant::now());
    assert_eq!(h.app.panes[0].shown, Shown::Earlier);
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    // The refresh is under way on the server, which takes its time.
    h.wait_for_calls(|b| b.stalled() == 1);
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    h
}

/// A server that stops answering after a pane has listed its directory: going back up,
/// the earlier listing stays when its refresh fails, and the footer says why; a refresh
/// the user asks for shows the error.
#[test]
fn a_failed_refresh_keeps_the_earlier_listing_until_the_user_refreshes() {
    let lists = Arc::new(AtomicUsize::new(0));
    let n = lists.clone();
    let backend = FakeBackend::new(move |method, input| match method {
        "operations/list" => match (input["fs"].as_str(), input["remote"].as_str()) {
            (Some("nas:backup"), Some("")) if n.fetch_add(1, Ordering::SeqCst) > 0 => {
                Err(RpcError::new(500, "dial tcp 10.0.0.2:445: i/o timeout"))
            }
            (Some("nas:backup"), Some("")) => {
                Ok(json!({"list": [dir("photos"), file("a.pdf", 1)]}))
            }
            _ => Ok(json!({"list": []})),
        },
        "config/listremotes" => Ok(json!({"remotes": ["nas"]})),
        "config/dump" => Ok(json!({"nas": {"type": "smb"}})),
        _ => Ok(json!({})),
    });
    let mut h = Harness::new(Arc::new(backend), home(), nas());
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    h.app.active = 1;
    select(&mut h, "photos");
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    h.press(KeyCode::Backspace);
    h.wait_until(|a| a.panes[1].status != PaneStatus::Loading);
    let p = &h.app.panes[1];
    assert_eq!(p.shown, Shown::Failed { unreachable: true });
    assert_eq!(p.status, PaneStatus::Ready);
    assert!(h.render().contains("no connection"), "{}", h.screen);
    assert!(h.screen.contains("photos/"), "{}", h.screen);
    assert_eq!(h.app.errors.len(), 1, "the error is logged");

    h.press_mod(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.wait_until(|a| a.panes[1].status != PaneStatus::Loading);
    assert!(matches!(h.app.panes[1].status, PaneStatus::Error(_)), "{:?}", h.app.panes[1].status);
    assert!(h.render().contains("error: dial tcp"), "{}", h.screen);
}

/// Marking an entry gives up the refresh of the earlier listing shown: the listing is
/// stopped and the entries stay as they are; unmarked, the refresh is made.
#[test]
fn marking_gives_up_the_refresh_until_nothing_is_marked() {
    let mut h = back_from_a_subdirectory();
    select(&mut h, "a.txt");
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)), Instant::now());
    let p = &h.app.panes[0];
    assert_eq!(p.status, PaneStatus::Ready, "the refresh is given up");
    assert_eq!(p.shown, Shown::Held);
    assert!(p.is_marked(2));
    h.settle();
    assert_eq!(h.backend.calls_to("job/stop").len(), 1, "the listing is stopped");
    let screen = h.render().to_owned();
    assert!(screen.contains("list from") && !screen.contains("refreshing"), "{screen}");
    // Unmarked: the refresh is made, and the cursor stays where it is.
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)), Instant::now());
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)), Instant::now());
    assert!(h.app.panes[0].marks.is_empty());
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].shown, Shown::Latest);
    assert_eq!(cursor_name(&h, 0), "b.txt");
}

/// Moving the cursor while the earlier listing is refreshed does not give the refresh
/// up; the cursor stays on its entry when the new listing arrives.
#[test]
fn moving_the_cursor_keeps_the_refresh() {
    let mut h = back_from_a_subdirectory();
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)), Instant::now());
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].shown, Shown::Latest);
    assert_eq!(cursor_name(&h, 0), "b.txt");
    assert_eq!(h.backend.calls_to("job/stop").len(), 0);
}

/// A dialog that acts on entries gives the refresh up; once it closes, the refresh is
/// made.
#[test]
fn a_dialog_holds_the_refresh_until_it_closes() {
    let mut h = back_from_a_subdirectory();
    select(&mut h, "a.txt");
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE)), Instant::now());
    assert!(matches!(h.app.dialog, Some(Dialog::Confirm { .. })));
    assert_eq!(h.app.panes[0].status, PaneStatus::Ready);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Instant::now());
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.panes[0].status, PaneStatus::Loading);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].shown, Shown::Latest);
}

/// A listing that takes long says how long it has waited.
#[test]
fn a_long_listing_says_how_long_it_has_waited() {
    let (backend, _) = fake_fs(
        &[("/home/sky", vec![dir("slow")]), ("/home/sky/slow", vec![]), ("nas:backup", vec![])],
        &[("/home/sky/slow", Duration::from_secs(2))],
    );
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "slow");
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), Instant::now());
    h.app.handle(Event::Tick, Instant::now() + Duration::from_secs(3));
    assert!(!h.render().contains("waiting"), "{}", h.screen);
    h.app.handle(Event::Tick, Instant::now() + Duration::from_secs(7));
    assert!(h.render().contains("loading… waiting 7 s"), "{}", h.screen);
}

/// While a keepalive of a server's master connection goes unanswered, the pane showing
/// that server says how many have been tried and how long the current one has left.
#[test]
fn a_silent_server_is_told_with_its_keepalives() {
    let mut h = standard();
    let now = Instant::now();
    let beat =
        crate::rclone::heartbeat::Beat { unanswered: 2, of: 3, ends: now + Duration::from_secs(9) };
    h.app.handle(Event::Heartbeat { names: vec!["nas".into()], beat: Some(beat) }, now);
    h.app.handle(Event::Tick, now);
    let screen = h.render().to_owned();
    assert!(screen.contains("no answer, retry 2/3, 9 s left"), "{screen}");
    assert_eq!(screen.matches("no answer, retry").count(), 1, "the local pane says nothing");
    h.app.handle(Event::Heartbeat { names: vec!["nas".into()], beat: None }, now);
    assert!(!h.render().contains("no answer, retry"), "{}", h.screen);
}

#[test]
fn listing_error_is_shown_in_the_pane_and_logged() {
    let mut h = standard();
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("/nope");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].status, PaneStatus::Error("directory not found".into()));
    assert!(h.screen.contains("error: directory not found"), "{}", h.screen);
    assert_eq!(h.app.errors.len(), 1);
    h.press(KeyCode::Char('E'));
    assert!(h.screen.contains("listing \"/nope\": directory not found"), "{}", h.screen);
}

/// A server could list names such as `..` or `a/../b`: they are left out, saying so. Names
/// with characters that would not show, or would reorder the text, show them as marks.
#[test]
fn names_that_lead_out_of_a_directory_are_left_out() {
    let spoof = "invoice-\u{202e}fdp.exe";
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", vec![file("ok.txt", 1), file("..", 1), dir("a/../b"), file(spoof, 1)]),
            ("nas:backup", vec![]),
        ],
        &[],
    );
    let h = Harness::new(backend, home(), nas());
    assert_eq!(names(&h, 0), ["..", spoof, "ok.txt"]);
    let status = h.app.status.clone().unwrap_or_default();
    assert!(status.contains("left out 2 entries"), "{status}");
    assert!(h.screen.contains("invoice-\u{fffd}fdp.exe"), "{}", h.screen);
}

#[test]
fn ssh_errors_get_a_login_hint() {
    assert!(with_hint("ssh: exit status 255").contains("non-interactive login"));
    assert!(
        with_hint("NewFs: couldn't initialise SFTP: error receiving version packet from server: unexpected EOF")
            .contains("non-interactive login")
    );
    assert_eq!(with_hint("directory not found"), "directory not found");
}

#[test]
fn marks_toggle_and_mark_all() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::Char(' '));
    assert_eq!(cursor_name(&h, 0), "b.txt");
    h.press(KeyCode::Insert);
    assert_eq!(h.app.panes[0].marks.len(), 2);
    let sel: Vec<_> = h.app.panes[0].selection().into_iter().map(|e| e.name).collect();
    assert_eq!(sel, ["b.txt", "a.pdf"]);
    h.press(KeyCode::Char('a'));
    assert_eq!(h.app.panes[0].marks.len(), 4);
    h.press(KeyCode::Char('a'));
    assert!(h.app.panes[0].marks.is_empty());
    // `..` cannot be marked.
    h.press(KeyCode::Home);
    h.press(KeyCode::Char(' '));
    assert!(h.app.panes[0].marks.is_empty());
}

/// S3 can list a file `x` next to a directory `x`: marking the file leaves the directory
/// out of what a delete would remove.
#[test]
fn a_file_and_a_directory_of_one_name_are_marked_apart() {
    let mut p = Pane::new(Location::new("s3:", "bucket"));
    p.entries = vec![Entry::dir("x"), Entry::file("x", 1)];
    p.rebuild(true);
    p.marks.insert(Entry::file("x", 1).mark());
    p.rebuild(true);
    assert_eq!(p.selection(), [Entry::file("x", 1)]);
    let marked: Vec<bool> = (0..p.view.len()).map(|r| p.is_marked(r)).collect();
    assert_eq!(marked, [false, false, true], ".., the directory, the file");
}

/// The cursor stays on the one of a file and a directory of one name it was on, across a
/// reload, and renaming renames that one.
#[test]
fn a_file_beside_a_directory_of_its_name_keeps_the_cursor() {
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![dir("x"), file("x", 1)]), ("nas:backup", vec![])], &[]);
    let mut h = Harness::new(backend, home(), nas());
    h.app.panes[0].cursor = 2;
    h.render();
    h.press_mod(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.settle();
    let current = h.app.panes[0].current().cloned();
    assert!(current.is_some_and(|e| e.name == "x" && !e.is_dir), "the file, not the directory");
    h.press(KeyCode::F(2));
    h.type_text("y");
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.has_pending_requests());
    assert_eq!(last_call(&h, "operations/movefile")["dstRemote"], "xy");
}

#[test]
fn sort_filter_and_hidden_files() {
    let mut h = standard();
    h.press(KeyCode::Char('s'));
    assert_eq!(names(&h, 0), ["..", "Docs", "projects", "a.pdf", "b.txt"]);
    assert_eq!(h.app.panes[0].sort, SortKey::Size);
    h.press(KeyCode::Char('s'));
    assert_eq!(h.app.panes[0].sort, SortKey::Time);
    h.press(KeyCode::Char('s'));
    assert_eq!(h.app.panes[0].sort, SortKey::Name);

    h.press(KeyCode::Char('.'));
    assert!(names(&h, 0).contains(&".bashrc".to_owned()));
    h.press(KeyCode::Char('.'));

    h.press(KeyCode::Char('/'));
    h.type_text("PDF");
    assert_eq!(names(&h, 0), ["..", "a.pdf"]);
    h.press(KeyCode::Enter);
    assert!(h.screen.contains("[/PDF]"), "{}", h.screen);
    assert_eq!(h.app.dialog, None);
    h.press(KeyCode::Char('/'));
    h.press(KeyCode::Esc);
    assert_eq!(names(&h, 0).len(), 5);
}

/// Panes on the home directory and a server, both with a dot file in each directory.
fn dot_files() -> Harness {
    let list = || vec![file(".dot", 1), file("a", 1), dir("sub")];
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", list()),
            ("/home/sky/sub", list()),
            ("nas:backup", list()),
            ("nas:backup/sub", list()),
        ],
        &[],
    );
    Harness::new(backend, home(), nas())
}

fn dots_shown(h: &Harness) -> [bool; 2] {
    [0, 1].map(|pane| names(h, pane).contains(&".dot".to_owned()))
}

/// The key shows the dot files of the server the active pane is on: the other server's stay
/// hidden, the state goes with the server from directory to directory and from pane to
/// pane, and two panes on one server show the same.
#[test]
fn dot_files_are_shown_on_the_server_of_the_active_pane() {
    let mut h = dot_files();
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [true, false]);
    h.app.navigate(0, home().join("sub"));
    h.settle();
    assert_eq!(dots_shown(&h), [true, false]);
    // The other pane's server has a state of its own.
    h.press(KeyCode::Tab);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [true, true]);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [true, false]);
    // Both panes on one server.
    h.app.navigate(1, home());
    h.settle();
    assert_eq!(dots_shown(&h), [true, true]);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [false, false]);
}

/// `hidden_scope = "both"` has the key act on both panes; a change of the setting holds at
/// once, from what `show_hidden` says.
#[test]
fn dot_files_can_be_shown_in_both_panes_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    let mut h = dot_files();
    with_settings(&mut h, &path, &[]);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [true, false]);
    h.press(KeyCode::F(4));
    to_setting(&mut h, "ui.hidden_scope");
    h.press(KeyCode::Right);
    h.press(KeyCode::Esc);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[ui]\nhidden_scope = \"both\"\n");
    assert_eq!(dots_shown(&h), [false, false]);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [true, true]);
    h.press(KeyCode::Tab);
    h.press(KeyCode::Char('.'));
    assert_eq!(dots_shown(&h), [false, false]);
}

#[test]
fn size_sort_puts_largest_files_first() {
    let mut h = standard();
    h.press(KeyCode::Char('s'));
    let files: Vec<_> = names(&h, 0).into_iter().skip(3).collect();
    assert_eq!(files, ["a.pdf", "b.txt"]);
    h.press(KeyCode::Char('.'));
    assert_eq!(names(&h, 0).last().map(String::as_str), Some(".bashrc"));
}

#[test]
fn goto_accepts_remote_paths() {
    let mut h = standard();
    h.press(KeyCode::Char(':'));
    assert!(matches!(&h.app.dialog, Some(Dialog::Input { text, .. }) if text == "/home/sky"));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("s3:");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, Location::new("s3:", ""));
    assert_eq!(names(&h, 0), ["bucket"]);
}

// ----- servers by address --------------------------------------------------------

fn goto(h: &mut Harness, address: &str) {
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text(address);
    h.press(KeyCode::Enter);
}

/// The remote picker's first choice with `filter` (Local with none).
fn pick(h: &mut Harness, filter: &str) {
    h.press(KeyCode::Char('g'));
    h.type_text(filter);
    h.press(KeyCode::Enter);
}

fn goto_field(h: &Harness) -> (Option<Scheme>, String) {
    match &h.app.dialog {
        Some(Dialog::Input { purpose: InputPurpose::Goto { scheme, .. }, text, .. }) => {
            (*scheme, text.clone())
        }
        other => panic!("not in Go to: {other:?}"),
    }
}

fn asks_password(h: &Harness) -> bool {
    matches!(&h.app.dialog, Some(Dialog::Input { purpose: InputPurpose::Login(_), .. }))
}

#[test]
fn protocol_tags_in_titles_and_go_to() {
    let (backend, _) = fake_fs(
        &[
            ("/home/sky", vec![]),
            ("nas:backup", vec![]),
            (":sftp,host=box,user=me:/srv", vec![file("x", 1)]),
            (":sftp,host=box,user=me:/home", vec![]),
            (":sftp,host=box,user=me:nas:backup", vec![]),
            (":sftp,host=box,user=me:", vec![]),
        ],
        &[],
    );
    let mut h = Harness::new(backend, home(), nas());
    assert!(h.screen.contains("│ smb:// ││ ☆ ││ nas:backup"), "{}", h.screen);
    assert!(h.screen.contains("│ Local ││ ☆ ││ /home/sky"), "{}", h.screen);

    // On the local disk Go to takes a whole address. A protocol typed becomes the tag;
    // "Backspace" at the start removes it, keeping the text.
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("sftp://me@box/srv");
    assert_eq!(goto_field(&h), (Some(Scheme::Sftp), "me@box/srv".to_owned()));
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    assert_eq!(goto_field(&h), (None, "me@box/srv".to_owned()));
    // Typing another protocol replaces the tag.
    h.press(KeyCode::Home);
    h.type_text("ftps://");
    assert_eq!(goto_field(&h), (Some(Scheme::Ftps), "me@box/srv".to_owned()));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(goto_field(&h), (None, String::new()));
    h.type_text("sftp://me@box/srv");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc.fs_string(), ":sftp,host=box,user=me:/srv");
    assert_eq!(names(&h, 0), ["..", "x"]);
    assert!(h.screen.contains("│ sftp:// ││ me@box/srv"), "{}", h.screen);

    // On a server Go to edits the path alone: the server stays, whatever is typed.
    h.press(KeyCode::Char(':'));
    assert_eq!(goto_field(&h), (None, "/srv".to_owned()));
    assert!(h.screen.contains("│ sftp:// ││ [Revising]"), "{}", h.screen);
    assert!(h.screen.lines().nth(4).is_some_and(|l| l.starts_with("│ /srv ")));
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    h.type_text("ftps://");
    assert_eq!(goto_field(&h), (None, "ftps:///srv".to_owned()));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("/srv/../home/");
    assert!(h.screen.contains("│ sftp:// ││ [Revising]"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc.fs_string(), ":sftp,host=box,user=me:/home");
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("nas:backup");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc.fs_string(), ":sftp,host=box,user=me:nas:backup");
    // Home on the server is '~'.
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("~");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc.fs_string(), ":sftp,host=box,user=me:");
    h.press(KeyCode::Char(':'));
    assert_eq!(goto_field(&h), (None, "~".to_owned()));
}

#[test]
fn login_asks_once_per_server_and_again_after_a_failure() {
    let smb = ":smb,host=nas,user=me,pass=OB(pw):share";
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![]), ("nas:backup", vec![]), (smb, vec![dir("d")])], &[]);
    let mut h = Harness::new(backend, home(), nas());
    goto(&mut h, "smb://me@nas/share");
    assert!(asks_password(&h));
    assert!(h.screen.contains("Password for smb://me@nas"), "{}", h.screen);
    h.type_text("pw");
    assert!(h.screen.contains("••") && !h.screen.contains("pw"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(h.calls("core/obscure"), [json!({"clear": "pw"})]);
    assert_eq!(h.app.panes[0].loc.fs_string(), smb);
    assert_eq!(names(&h, 0), ["..", "d"]);
    assert!(h.screen.contains("│ smb:// ││ ☆ ││ me@nas/share"), "{}", h.screen);

    // Known now: no question. This listing fails, which forgets the password.
    goto(&mut h, "other");
    assert!(h.app.dialog.is_none());
    assert_eq!(h.app.panes[0].loc.fs, ":smb,host=nas,user=me,pass=OB(pw):");
    assert!(matches!(h.app.panes[0].status, PaneStatus::Error(_)));
    pick(&mut h, "");
    goto(&mut h, "smb://me@nas/share");
    assert!(asks_password(&h));

    // A password in the address is used as it is.
    h.press(KeyCode::Esc);
    goto(&mut h, "webdav://me:s3cret@dav/files");
    assert!(h.app.dialog.is_none());
    assert_eq!(
        h.app.panes[0].loc.fs_string(),
        ":webdav,url='http://dav',user=me,pass=OB(s3cret):files"
    );
    assert!(!h.screen.contains("s3cret"), "{}", h.screen);
}

#[test]
fn address_bar_is_edited_below_it_with_one_refresh_or_go_button() {
    let mut h = standard();
    let bar_line = |h: &Harness| h.screen.lines().nth(1).unwrap_or_default().to_owned();
    let edit_line = |h: &Harness| h.screen.lines().nth(4).unwrap_or_default().to_owned();
    assert!(bar_line(&h).contains("││ ↻ ││"), "{}", h.screen);
    assert!(bar_line(&h).ends_with("││ ↻ │"), "{}", h.screen);

    // The button reloads its own pane, which becomes active.
    let listed = h.calls("operations/list").len();
    let button = h.app.hitmap.panes[1].button;
    h.click(button.x + 2, button.y + 1);
    assert_eq!(h.app.active, 1);
    assert_eq!(h.calls("operations/list").len(), listed + 1);
    assert_eq!(last_call(&h, "operations/list")["fs"], "nas:backup");

    // Clicking the address bar edits the address in a window that opens under it;
    // unchanged, the button still reloads.
    h.app.active = 0;
    let title = h.app.hitmap.panes[1].title;
    h.click(title.x + title.width - 6, title.y);
    assert_eq!(h.app.active, 1);
    assert!(matches!(&h.app.dialog, Some(Dialog::Input { text, .. }) if text == "backup"));
    let line = bar_line(&h);
    assert!(
        line.contains("│ smb:// ││ ☆ ││ [Revising] ") && line.ends_with("│ ↻ │"),
        "{}",
        h.screen
    );
    assert!(edit_line(&h).ends_with("││ backup                               │"), "{}", h.screen);
    // An arrow leads from the address bar down to the window that edits it.
    let lines: Vec<&str> = h.screen.lines().collect();
    assert!(lines[2].ends_with("╰─┬────────────────╯╰───╯"), "{}", h.screen);
    assert!(lines[3].ends_with("╭────────────────▼─────────────────────╮"), "{}", h.screen);
    let listed = h.calls("operations/list").len();
    h.press(KeyCode::Enter);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.calls("operations/list").len(), listed + 1);

    // Edited, it becomes a go button.
    h.press(KeyCode::Char(':'));
    h.type_text("/photos");
    assert!(bar_line(&h).ends_with("│ > │"), "{}", h.screen);
    assert!(edit_line(&h).contains("││ backup/photos "), "{}", h.screen);
    let button = h.app.hitmap.buttons[0];
    h.click(button.x, button.y);
    assert_eq!(h.app.panes[1].loc, Location::new("nas:", "backup/photos"));

    // A long address scrolls, with '<' / '>' where text is cut off.
    h.press(KeyCode::Char(':'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text(&"x".repeat(50));
    let end = format!("││ <{}  │", "x".repeat(34));
    assert!(edit_line(&h).ends_with(&end), "{}", h.screen);
    h.press(KeyCode::Home);
    let start = format!("││ {}> │", "x".repeat(35));
    assert!(edit_line(&h).ends_with(&start), "{}", h.screen);
    h.press(KeyCode::Esc);

    // A click elsewhere cancels editing.
    h.press(KeyCode::Char(':'));
    h.type_text("x");
    h.click(2, 5);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.panes[1].loc, Location::new("nas:", "backup/photos"));
}

fn ssh_asks(h: &mut Harness, prompt: &str) -> crossbeam_channel::Receiver<Option<SshAnswer>> {
    ssh_asks_remember(h, prompt, false, None)
}

fn ssh_asks_remember(
    h: &mut Harness,
    prompt: &str,
    can_remember: bool,
    notice: Option<&str>,
) -> crossbeam_channel::Receiver<Option<SshAnswer>> {
    let (reply, answer) = crossbeam_channel::bounded(1);
    let question = SshQuestion {
        prompt: prompt.to_owned(),
        can_remember,
        notice: notice.map(str::to_owned),
        confirm: false,
        login: 1,
        in_terminal: false,
    };
    h.app.handle(Event::SshPrompt { question, reply }, Instant::now());
    h.render();
    answer
}

/// Login `login` asks `prompt` in its terminal.
fn ssh_asks_in_terminal(
    h: &mut Harness,
    login: u64,
    prompt: &str,
    confirm: bool,
) -> crossbeam_channel::Receiver<Option<SshAnswer>> {
    let (reply, answer) = crossbeam_channel::bounded(1);
    let question = SshQuestion {
        prompt: prompt.to_owned(),
        can_remember: false,
        notice: None,
        confirm,
        login,
        in_terminal: true,
    };
    h.app.handle(Event::SshPrompt { question, reply }, Instant::now());
    h.render();
    answer
}

fn login_ends(h: &mut Harness, login: u64) {
    h.app.handle(Event::Login(LoginNews::Ended(login)), Instant::now());
    h.render();
}

fn typed(text: &str, remember: bool) -> SshAnswer {
    SshAnswer { text: text.to_owned(), remember }
}

/// A server never seen before is asked about in the login's terminal, fingerprint
/// included; the answer shows as it is typed.
#[test]
fn a_new_host_key_is_trusted_only_by_choice() {
    let mut h = standard();
    let prompt = "The authenticity of host 'box (10.0.0.2)' can't be established.\n\
                  ED25519 key fingerprint is SHA256:7J9rpvDFH53wfi5g1MXVyZTrTaofAmCfqmhkhgwAans.\n\
                  Are you sure you want to continue connecting (yes/no/[fingerprint])?";
    let answer = ssh_asks_in_terminal(&mut h, 1, prompt, true);
    assert!(h.screen.contains("key fingerprint is SHA256:7J9rpvDFH53wfi5g1"), "{}", h.screen);
    h.type_text("yes");
    assert!(h.screen.contains("(yes/no/[fingerprint])? yes"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("yes", false))));
    login_ends(&mut h, 1);
    assert_eq!(h.app.dialog, None);
}

#[test]
fn ssh_questions_are_asked_in_a_dialog() {
    let mut h = standard();
    let answer = ssh_asks(&mut h, "me@box's password:");
    assert!(
        h.screen.contains("SSH login") && h.screen.contains("me@box's password:"),
        "{}",
        h.screen
    );
    h.type_text("hunter2");
    assert!(h.screen.contains("•••••••") && !h.screen.contains("hunter2"), "{}", h.screen);
    assert!(!h.screen.contains("Remember password"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("hunter2", false))));
    assert_eq!(h.app.dialog, None);

    // "Esc" cancels.
    let answer = ssh_asks(&mut h, "Verification code:");
    h.press(KeyCode::Esc);
    assert_eq!(answer.try_recv(), Ok(None));
    assert_eq!(h.app.dialog, None);

    // A question arriving while another dialog is open waits for it to close.
    h.press(KeyCode::Char('?'));
    let answer = ssh_asks(&mut h, "Password:");
    assert!(matches!(h.app.dialog, Some(Dialog::Help { .. })));
    h.press(KeyCode::Esc);
    assert!(h.screen.contains("Password:"), "{}", h.screen);
    h.type_text("x");
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("x", false))));
}

const SIGN_IN: &str = "(me@login.example.org) \n\
    ==================================================\n\
    \x20 Open: https://sso.example.org/realms/x/device?user_code=ABCD-EFGH\n\
    \x20 Code: ABCD-EFGH\n\
    ==================================================\n\
    \n\
    Press ENTER after approving in the browser: ";

/// A server's words are shown whole, as a terminal shows them, and answered there; the
/// terminal stays until the login ends, and closes by itself then.
#[test]
fn a_login_is_answered_in_its_terminal_until_it_ends() {
    let mut h = standard();
    let answer = ssh_asks_in_terminal(&mut h, 7, SIGN_IN, false);
    let url = "https://sso.example.org/realms/x/device?user_code=ABCD-EFGH";
    for words in [url, "Code: ABCD-EFGH", "Press ENTER after approving in the browser:"] {
        assert!(h.screen.contains(words), "{words}\n{}", h.screen);
    }
    assert_eq!(h.app.dialog, Some(Dialog::SshTerminal));
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("", false))));
    assert_eq!(h.app.dialog, Some(Dialog::SshTerminal), "until the login ends");

    // The next question of the login follows in the same terminal; a code typed shows
    // nothing, as a password does in a terminal.
    let answer =
        ssh_asks_in_terminal(&mut h, 7, "(me@login.example.org) Verification code:", false);
    assert!(h.screen.contains(url) && h.screen.contains("Verification code:"), "{}", h.screen);
    h.type_text("1234x");
    h.press(KeyCode::Backspace);
    assert!(!h.screen.contains("1234"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("1234", false))));

    // Another login's question waits for this one to end.
    let other = ssh_asks_in_terminal(&mut h, 8, "(me@other) Token:", false);
    assert!(!h.screen.contains("Token:"), "{}", h.screen);
    login_ends(&mut h, 7);
    assert!(h.screen.contains("Token:") && !h.screen.contains(url), "{}", h.screen);

    // "Esc" gives the login up.
    h.press(KeyCode::Esc);
    assert_eq!(other.try_recv(), Ok(None));
    assert!(h.screen.contains("Token: ^C"), "{}", h.screen);
    login_ends(&mut h, 8);
    assert_eq!(h.app.dialog, None);
}

/// A password of the same login is asked in the password dialog, which can remember it;
/// the terminal comes back after it.
#[test]
fn a_password_is_asked_in_its_dialog_between() {
    let mut h = standard();
    let first = ssh_asks_in_terminal(&mut h, 1, SIGN_IN, false);
    h.press(KeyCode::Enter);
    assert_eq!(first.try_recv(), Ok(Some(typed("", false))));
    let password = ssh_asks_remember(&mut h, "me@box's password:", true, None);
    assert!(h.screen.contains("Remember password"), "{}", h.screen);
    h.type_text("pw");
    h.press(KeyCode::Enter);
    assert_eq!(password.try_recv(), Ok(Some(typed("pw", false))));
    h.render();
    assert_eq!(h.app.dialog, Some(Dialog::SshTerminal));
    login_ends(&mut h, 1);
    assert_eq!(h.app.dialog, None);
}

/// Text dragged over in a login's terminal is copied when the button is let go.
#[test]
fn text_dragged_over_in_a_login_is_copied() {
    let mut h = standard();
    let _answer = ssh_asks_in_terminal(&mut h, 1, SIGN_IN, false);
    let url = "https://sso.example.org/realms/x/device?user_code=ABCD-EFGH";
    let (x, y) = h.find(url);
    let end = x + u16::try_from(url.len()).unwrap() - 1;
    let now = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, now);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), end, y, KeyModifiers::NONE, now);
    h.render();
    assert!(h.cell_modifiers(x + 3, y).contains(ratatui::style::Modifier::REVERSED));
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), end, y, KeyModifiers::NONE, now);
    h.render();
    assert_eq!(h.app.copied.as_deref(), Some(url));
    assert!(h.screen.contains("Copied"), "{}", h.screen);
    assert_eq!(h.app.dialog, Some(Dialog::SshTerminal), "selecting answers nothing");

    // Over two lines, they are copied as two.
    let (x, y) = h.find("Code: ABCD-EFGH");
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y - 1, KeyModifiers::NONE, now);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), x + 14, y, KeyModifiers::NONE, now);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), x + 14, y, KeyModifiers::NONE, now);
    let copied = h.app.copied.clone().unwrap_or_default();
    assert!(
        copied.starts_with("Open: https://") && copied.ends_with("\n  Code: ABCD-EFGH"),
        "{copied:?}"
    );
}

/// A login script at work is said in the status line.
#[test]
fn a_login_script_at_work_is_said() {
    let mut h = standard();
    let news = LoginNews::Script("login.example.org".to_owned());
    h.app.handle(Event::Login(news), Instant::now());
    h.render();
    assert!(
        h.screen.contains("Logging in to login.example.org with its login script"),
        "{}",
        h.screen
    );
}

#[test]
fn ssh_passwords_can_be_remembered() {
    let mut h = standard();
    let answer = ssh_asks_remember(&mut h, "me@box's password:", true, None);
    assert!(h.screen.contains("[ ] Remember password  (Tab)"), "{}", h.screen);
    assert!(!h.screen.contains("Why you are asked"), "{}", h.screen);
    h.type_text("pw");
    h.press(KeyCode::Tab);
    assert!(h.screen.contains("[x] Remember password"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("pw", true))));

    // Clicking the box toggles it; the typed text stays.
    let answer = ssh_asks_remember(&mut h, "me@box's password:", true, None);
    h.type_text("pw2");
    let (x, y) = h.find("[ ] Remember");
    h.click(x + 1, y);
    assert!(h.screen.contains("[x] Remember password"), "{}", h.screen);
    h.click(x + 5, y);
    assert!(h.screen.contains("[ ] Remember password"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(answer.try_recv(), Ok(Some(typed("pw2", false))));

    // Why a remembered password was not used shows in a window under the dialog, and
    // stays while the box is toggled.
    let reason = "The remembered password cannot be used: /home/me/.ssh/rse-passwords can \
                  be read by other users, so rse does not use it; run chmod 600 it";
    let answer = ssh_asks_remember(&mut h, "me@box's password:", true, Some(reason));
    let lines: Vec<&str> = h.screen.lines().collect();
    let dialog = lines.iter().position(|l| l.contains("SSH login")).unwrap();
    let notice = lines.iter().position(|l| l.contains("Why you are asked")).unwrap();
    assert_eq!(notice, dialog + 7, "right under the dialog\n{}", h.screen);
    assert!(lines[notice + 1].contains("The remembered password cannot be used"), "{}", h.screen);
    assert!(h.screen.contains("chmod 600"), "{}", h.screen);
    h.press(KeyCode::Tab);
    assert!(h.screen.contains("Why you are asked"), "{}", h.screen);
    h.press(KeyCode::Esc);
    assert_eq!(answer.try_recv(), Ok(None));
    assert!(!h.screen.contains("Why you are asked"), "{}", h.screen);
}

#[test]
fn number_keys_focus_the_windows_named_in_their_corners() {
    let mut h = standard();
    let lines: Vec<&str> = h.screen.lines().collect();
    assert!(lines[0].contains("╭─[1] Address─") && lines[0].contains("╭─[3] Address─"));
    assert!(lines[3].starts_with("╭─[2] Local─") && lines[3].contains("╭─[4] Remote─"));
    assert!(h.screen.contains("╭─[5] Transfers─"), "{}", h.screen);
    h.press(KeyCode::Char('4'));
    assert_eq!((h.app.active, h.app.focus), (1, Focus::Panes));
    h.press(KeyCode::Char('5'));
    assert_eq!(h.app.focus, Focus::Queue);
    h.press(KeyCode::Char('2'));
    assert_eq!((h.app.active, h.app.focus), (0, Focus::Panes));
    // An address window's key focuses that pane's address bar, which lights up with the
    // boxes beside it. The entries' keys wait; "Enter" edits it, "Esc" goes back.
    h.press(KeyCode::Char('3'));
    assert_eq!((h.app.dialog.is_none(), h.app.active, h.app.focus), (true, 1, Focus::Address));
    let (bar, button) = (h.app.hitmap.panes[1].bar, h.app.hitmap.panes[1].button);
    assert_eq!(
        [h.fg(bar.x - 1, bar.y), h.fg(bar.x, bar.y), h.fg(button.x, button.y)],
        [Color::Green; 3]
    );
    h.press(KeyCode::Down);
    assert_eq!(h.app.panes[1].cursor, 0);
    h.press(KeyCode::Enter);
    assert!(matches!(&h.app.dialog, Some(Dialog::Input { text, .. }) if text == "backup"));
    h.press(KeyCode::Esc);
    assert_eq!((h.app.dialog.is_none(), h.app.focus), (true, Focus::Address));
    h.press(KeyCode::Esc);
    assert_eq!((h.app.active, h.app.focus), (1, Focus::Panes));
    // The protocol box is only information: clicking it does nothing.
    h.click(2, 1);
    assert_eq!((h.app.dialog.is_none(), h.app.active), (true, 1));
    // A click on a pane's border focuses that pane; on its address window's, edits it.
    let frame = h.app.hitmap.panes[0].frame;
    h.click(frame.x, frame.y + 3);
    assert_eq!(h.app.active, 0);
    assert!(h.app.dialog.is_none());
    let bar = h.app.hitmap.panes[1].bar;
    h.click(bar.x + 3, bar.y);
    assert_eq!(h.app.active, 1);
    assert!(matches!(&h.app.dialog, Some(Dialog::Input { text, .. }) if text == "backup"));
}

#[test]
fn marks_show_in_the_corner_and_clear_with_esc_or_a_blank_click() {
    let mut h = standard();
    h.press(KeyCode::Down);
    h.press(KeyCode::Char(' '));
    h.press(KeyCode::Char(' '));
    let bottom = |h: &Harness| {
        let frame = h.app.hitmap.panes[0].frame;
        h.screen.lines().nth(usize::from(frame.y + frame.height - 1)).unwrap_or_default().to_owned()
    };
    assert!(bottom(&h).contains("─[2 marked]─╯"), "{}", h.screen);
    h.press(KeyCode::Esc);
    assert!(h.app.panes[0].marks.is_empty());
    assert!(!h.screen.contains("marked"), "{}", h.screen);

    h.press(KeyCode::Char(' '));
    let list = h.app.hitmap.panes[0].list;
    h.click(list.x + 3, list.y + list.height - 1);
    assert!(h.app.panes[0].marks.is_empty());
}

#[test]
fn remote_picker_filters_and_switches() {
    let mut h = standard();
    h.press(KeyCode::Char('g'));
    assert!(
        h.screen.contains("Local (~)") && h.screen.contains("nas:") && h.screen.contains("s3:"),
        "{}",
        h.screen
    );
    h.type_text("s3");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, Location::new("s3:", ""));
    h.press(KeyCode::F(9));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, home());
}

#[test]
fn swap_and_switch_panes() {
    let mut h = standard();
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!((h.app.panes[0].loc.clone(), h.app.panes[1].loc.clone()), (nas(), home()));
    h.press(KeyCode::Tab);
    assert_eq!(h.app.active, 1);
    h.press_mod(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.app.panes[1].status, PaneStatus::Ready);
}

// ----- operations ----------------------------------------------------------------

/// Between the local disk and itself (or an sftp server) the copy dialog offers to keep
/// permissions, unticked unless the settings say otherwise; Space and a click tick it,
/// and the job asks rclone for it. Toward another remote there is no box.
#[test]
fn a_copy_keeps_permissions_when_ticked() {
    let (backend, _) = fake_fs(&[("/home/sky", vec![file("b.txt", 2048)]), ("/srv", vec![])], &[]);
    let mut h = Harness::new(backend, home(), Location::new("/", "srv"));
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    select(&mut h, "b.txt");
    h.press(KeyCode::F(5));
    let ticked = |h: &Harness| match &h.app.dialog {
        Some(Dialog::Confirm { plan, .. }) => plan.keep_permissions,
        _ => None,
    };
    assert_eq!(ticked(&h), Some(false));
    assert!(h.screen.contains("[ ] Keep permissions"), "{}", h.screen);
    h.press(KeyCode::Char(' '));
    assert_eq!(ticked(&h), Some(true));
    assert!(h.screen.contains("[x] Keep permissions"), "{}", h.screen);
    let (col, row) = h.find("Keep permissions");
    h.click(col, row);
    assert_eq!(ticked(&h), Some(false), "a click unticks it");
    h.click(col, row);
    assert_eq!(ticked(&h), Some(true));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert!(h.app.queue.jobs[0].transfer.keep_permissions);
    assert_eq!(last_call(&h, "rse/copy")["keepPermissions"], true);
}

#[test]
fn copy_file_asks_then_submits_copyfile() {
    let mut h = standard();
    select(&mut h, "b.txt");
    h.press(KeyCode::F(5));
    assert!(matches!(&h.app.dialog, Some(Dialog::Confirm { focus: 0, .. })));
    assert!(h.screen.contains("Copy 1 item (2.0 KB in 1 file)"), "{}", h.screen);
    assert!(h.screen.contains("to    nas:backup"), "{}", h.screen);
    // smb keeps no permissions of its own to give.
    assert!(!h.screen.contains("Keep permissions"), "{}", h.screen);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    let call = last_call(&h, "rse/copy");
    assert_eq!(call.get("keepPermissions"), None);
    assert_eq!(call["srcFs"], "/home/sky");
    assert_eq!(call["srcRemote"], "b.txt");
    assert_eq!(call["dstFs"], "nas:backup");
    assert_eq!(call["dstRemote"], "b.txt");
    assert_eq!(call["_async"], true);
    // The target pane is reloaded after the job.
    assert!(h.calls("operations/list").iter().filter(|c| c["fs"] == "nas:backup").count() >= 2);
}

#[test]
fn copy_dir_uses_rse_copy_and_merges_note() {
    let mut h = standard();
    select(&mut h, "projects");
    h.press(KeyCode::Char('c'));
    assert!(h.screen.contains("Directories are merged"), "{}", h.screen);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    let call = last_call(&h, "rse/copy");
    assert_eq!(call["srcFs"], "/home/sky/projects");
    assert_eq!(call["dstFs"], "nas:backup/projects");
    assert_eq!(call["createEmptySrcDirs"], true);
}

#[test]
fn conflicts_ask_per_item() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::Char(' '));
    h.press(KeyCode::Char(' '));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Conflict { conflicts, .. }) if conflicts.len() == 1)
    );
    assert!(h.screen.contains("\"a.pdf\" already exists in \"nas:backup\""), "{}", h.screen);
    // Skip is the default: only b.txt is copied.
    assert!(matches!(&h.app.dialog, Some(Dialog::Conflict { focus: 1, .. })));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    let copied: Vec<_> = h.calls("rse/copy").iter().map(|c| c["srcRemote"].clone()).collect();
    assert_eq!(copied, [json!("b.txt")]);
}

#[test]
fn overwrite_all_copies_everything() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    assert!(matches!(h.app.dialog, Some(Dialog::Conflict { .. })));
    h.press(KeyCode::Right);
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.queue.jobs.is_empty());
    assert_eq!(h.calls("rse/copy").len(), 1);
}

/// The pane showing the target listed it before a.pdf appeared there: the target is listed
/// again, so a.pdf is not overwritten without asking.
#[test]
fn conflict_check_lists_the_target_again() {
    let mut h = standard();
    h.app.panes[1].entries.clear();
    h.app.panes[1].rebuild(false);
    select(&mut h, "a.pdf");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.dialog.is_some());
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Conflict { conflicts, .. }) if conflicts.len() == 1)
    );
}

#[test]
fn conflict_check_lists_a_target_no_pane_shows() {
    let mut h = standard();
    // Drop target that is not shown: copy into nas:backup/photos via a drag later; here
    // simulate by pointing the other pane elsewhere and checking a probe happens.
    h.app.panes[1].status = PaneStatus::Loading;
    select(&mut h, "b.txt");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.queue.jobs.is_empty());
    assert!(h.calls("operations/list").iter().filter(|c| c["fs"] == "nas:backup").count() >= 2);
}

#[test]
fn move_across_remotes_warns() {
    let mut h = standard();
    select(&mut h, "b.txt");
    h.press(KeyCode::F(6));
    assert!(h.screen.contains("already gone from the source"), "{}", h.screen);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(last_call(&h, "rse/copy")["dstFs"], "nas:backup");
}

#[test]
fn delete_defaults_to_cancel() {
    let mut h = standard();
    select(&mut h, "projects");
    h.press(KeyCode::F(8));
    assert!(h.screen.contains("including all subdirectories"), "{}", h.screen);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.queue.jobs.len(), 0);

    h.press(KeyCode::Delete);
    h.press(KeyCode::Left);
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.queue.jobs.is_empty());
    assert_eq!(
        last_call(&h, "operations/purge"),
        json!({"fs": "/home/sky", "remote": "projects", "_async": true})
    );
}

#[test]
fn copy_to_the_same_directory_is_refused() {
    let mut h = standard();
    h.app.panes[1].loc = home();
    select(&mut h, "b.txt");
    h.press(KeyCode::F(5));
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.status.as_deref(), Some("source and target are the same directory"));
}

#[test]
fn copying_a_directory_into_itself_is_refused() {
    let mut h = standard();
    h.app.panes[1].loc = home().join("projects").join("rse");
    select(&mut h, "projects");
    h.press(KeyCode::F(5));
    assert_eq!(h.app.status.as_deref(), Some("cannot put a directory inside itself"));
}

#[test]
fn nothing_selected_on_parent_row() {
    let mut h = standard();
    h.press(KeyCode::Home);
    h.press(KeyCode::F(8));
    assert_eq!(h.app.status.as_deref(), Some("nothing selected"));
}

#[test]
fn mkdir_creates_and_selects() {
    let mut h = standard();
    h.press(KeyCode::F(7));
    h.type_text("new dir");
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.panes[0].current().is_some_and(|e| e.name == "new dir"));
    assert_eq!(last_call(&h, "operations/mkdir"), json!({"fs": "/home/sky", "remote": "new dir"}));
}

#[test]
fn mkdir_rejects_existing_and_slash() {
    let mut h = standard();
    h.press(KeyCode::Char('n'));
    h.type_text("Docs");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.status.as_deref(), Some("\"Docs\" already exists"));
    h.press(KeyCode::Char('n'));
    h.type_text("a/b");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.status.as_deref(), Some("a name cannot contain '/'"));
    assert_eq!(h.calls("operations/mkdir").len(), 0);
}

#[test]
fn rename_file_and_directory() {
    let mut h = standard();
    select(&mut h, "b.txt");
    h.press(KeyCode::F(2));
    h.press(KeyCode::Left);
    h.press(KeyCode::Left);
    h.press(KeyCode::Left);
    h.press(KeyCode::Left);
    h.type_text("2");
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.has_pending_requests());
    assert_eq!(
        last_call(&h, "operations/movefile"),
        json!({"srcFs": "/home/sky", "srcRemote": "b.txt", "dstFs": "/home/sky", "dstRemote": "b2.txt"})
    );

    select(&mut h, "Docs");
    h.press(KeyCode::Char('r'));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("Papers");
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.has_pending_requests());
    assert_eq!(last_call(&h, "sync/move")["dstFs"], "/home/sky/Papers");
}

#[test]
fn transfer_queue_cancel_retry_clear() {
    let stopped = Arc::new(AtomicBool::new(false));
    let s = stopped.clone();
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" => Ok(
            json!({"list": if input["fs"] == "/home/sky" { vec![file("big.bin", 1 << 30)] } else { vec![] }}),
        ),
        "rse/copy" => Ok(json!({"jobid": 5})),
        "job/stop" => {
            s.store(true, Ordering::SeqCst);
            Ok(json!({}))
        }
        "job/status" => {
            let done = s.load(Ordering::SeqCst);
            Ok(
                json!({"id": input["jobid"], "finished": done, "success": false, "error": if done { "context canceled" } else { "" }}),
            )
        }
        "core/stats" => {
            Ok(json!({"bytes": 1 << 29, "totalBytes": 1 << 30, "speed": 52e6, "eta": 16}))
        }
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "big.bin");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.stats.bytes > 0));
    assert!(h.screen.contains("copy big.bin → nas:backup"), "{}", h.screen);
    assert!(h.screen.contains("50%"), "{}", h.screen);

    h.press_mod(KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(h.app.focus, Focus::Queue);
    h.press(KeyCode::Char('x'));
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Cancelled);
    assert_eq!(h.calls("job/stop"), vec![json!({"jobid": 5})]);
    assert!(h.app.errors.is_empty(), "a cancel is not an error");

    stopped.store(false, Ordering::SeqCst);
    h.press(KeyCode::Char('r'));
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Running);
    h.press(KeyCode::Char('x'));
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Cancelled);
    h.press(KeyCode::Char('c'));
    assert_eq!(h.app.queue.jobs.len(), 0);
    h.press(KeyCode::Esc);
    assert_eq!(h.app.focus, Focus::Panes);
}

/// A backend with big.bin in /home/sky whose copy runs until it is stopped; the flag is
/// set once `job/stop` has been called.
fn stoppable_copy() -> (Arc<FakeBackend>, Arc<AtomicBool>) {
    let stopped = Arc::new(AtomicBool::new(false));
    let s = stopped.clone();
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" => Ok(
            json!({"list": if input["fs"] == "/home/sky" { vec![file("big.bin", 10)] } else { vec![] }}),
        ),
        "rse/copy" => Ok(json!({"jobid": 1})),
        "job/stop" => {
            s.store(true, Ordering::SeqCst);
            Ok(json!({}))
        }
        "job/status" => {
            Ok(json!({"id": 1, "finished": s.load(Ordering::SeqCst), "success": false}))
        }
        "core/stats" => Ok(json!({"bytes": 4, "totalBytes": 10,
            "transferring": [{"name": "big.bin", "bytes": 4, "size": 10}]})),
        _ => Ok(json!({})),
    }));
    (backend, stopped)
}

fn copy_running(backend: Arc<FakeBackend>) -> Harness {
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "big.bin");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Running));
    h
}

/// A job that would lose the file under way is named before quitting, as it is now; the
/// quit key again quits, pausing it.
#[test]
fn quit_with_a_job_that_cannot_resume_asks_and_q_again_pauses_it() {
    let (backend, stopped) = stoppable_copy();
    let mut h = copy_running(backend);
    h.wait_until(|a| a.queue.jobs[0].stats.bytes == 4);

    h.press(KeyCode::Char('q'));
    assert!(matches!(h.app.dialog, Some(Dialog::Quit { focus: 1, .. })));
    h.render();
    assert!(h.screen.contains("big.bin: 4 B of 10 B would be sent again"), "{}", h.screen);
    h.press(KeyCode::Enter); // "Back" is the default
    assert_eq!(h.app.quit, QuitState::Running);

    h.press(KeyCode::F(10));
    h.press(KeyCode::Char('q'));
    h.wait_until(|a| a.quit == QuitState::Done);
    assert!(stopped.load(Ordering::SeqCst));
    assert_eq!(h.app.queue.jobs[0].state, JobState::Queued, "kept for the next start");
}

/// A job that goes on from where it stops is paused without a question.
#[test]
fn quit_with_jobs_that_resume_is_immediate() {
    let (backend, stopped) = stoppable_copy();
    let mut h = copy_running(backend);
    h.app.queue.started(1, Engine::Rsync, true, false);
    h.press(KeyCode::Char('q'));
    assert!(h.app.dialog.is_none());
    h.wait_until(|a| a.quit == QuitState::Done);
    assert!(stopped.load(Ordering::SeqCst));
}

/// Leaving one of a job's endpoints pauses it, after asking when it would lose the file
/// under way; it is not shown while away, and goes on when the pane comes back.
#[test]
fn leaving_an_endpoint_pauses_its_jobs_until_it_is_shown_again() {
    let (backend, stopped) = stoppable_copy();
    let mut h = copy_running(backend.clone());
    h.app.active = 1;
    pick(&mut h, "");
    assert!(matches!(h.app.dialog, Some(Dialog::Leave { .. })), "{:?}", h.app.dialog);
    h.press(KeyCode::Esc);
    assert_eq!(h.app.panes[1].loc, nas(), "Esc stays");

    pick(&mut h, "");
    h.press(KeyCode::Left);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[1].loc, home());
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Queued);
    assert!(stopped.load(Ordering::SeqCst));
    assert_eq!(h.app.queue.visible().len(), 0);

    stopped.store(false, Ordering::SeqCst);
    goto(&mut h, "nas:backup");
    assert!(h.app.dialog.is_none());
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Running);
    assert_eq!(h.app.queue.visible().len(), 1);
    assert_eq!(backend.calls_to("rse/copy").len(), 2);
}

#[test]
fn quit_without_jobs_is_immediate() {
    let mut h = standard();
    h.press(KeyCode::Char('q'));
    assert_eq!(h.app.quit, QuitState::Done);
}

#[test]
fn quit_gives_up_waiting_after_the_grace_period() {
    let mut h = standard();
    // Running once its source is seen: chosen to overwrite, its target is not checked.
    let started = h.app.queue.push(vec![Transfer {
        kind: OpKind::Copy,
        src_dir: home(),
        name: "x".into(),
        is_dir: false,
        dst_dir: Some(nas()),
        size: None,
        overwrite: true,
        keep_permissions: false,
    }]);
    h.app.queue.pass_source_checks(started);
    let now = Instant::now();
    h.app.stop_and_quit(now);
    assert!(matches!(h.app.quit, QuitState::Stopping { .. }));
    h.app.handle(Event::Tick, now + Duration::from_secs(6));
    assert_eq!(h.app.quit, QuitState::Done);
}

// ----- checks as jobs start, overwrite mode ----------------------------------------

/// Lets the jobs' checks of their target go on when dropped.
struct Checks(Arc<AtomicBool>);

impl Drop for Checks {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// `names` are queued for nas:backup, which has none of them when listed for the
/// conflict check; they arrive there while their jobs list it again before starting.
/// Those listings wait until the `Checks` returned is dropped, so the jobs are checking
/// until then, and the names have arrived when they look.
fn taken_after_queueing(names: &[&str]) -> (Harness, Tree, Checks) {
    let (fs, tree) = fake_fs(
        &[("/home/sky", names.iter().map(|n| file(n, 2048)).collect()), ("nas:backup", vec![])],
        &[],
    );
    let open = Arc::new(AtomicBool::new(false));
    let o = open.clone();
    let listed = AtomicUsize::new(0);
    let backend = Arc::new(FakeBackend::new(move |m, input| {
        // The pane's listing and the conflict check go on; the jobs' checks wait.
        if m == "operations/list"
            && input["fs"] == "nas:backup"
            && listed.fetch_add(1, Ordering::SeqCst) >= 2
        {
            FakeBackend::stall_until(|| o.load(Ordering::SeqCst));
        }
        fs.rpc(m, input.clone())
    }));
    let mut h = Harness::new(backend, home(), nas());
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| {
        a.queue.jobs.len() == names.len()
            && a.queue.jobs.iter().all(|j| j.state == JobState::Checking)
    });
    let arrived = names.iter().map(|n| file(n, 1)).collect();
    tree.lock().unwrap().insert("nas:backup".to_owned(), arrived);
    (h, tree, Checks(open))
}

/// How many jobs the conflict dialog for jobs holds, 0 if it is not open.
fn job_conflicts(app: &App) -> usize {
    match &app.dialog {
        Some(Dialog::JobConflict { conflicts, .. }) => conflicts.len(),
        _ => 0,
    }
}

#[test]
fn a_file_that_arrives_before_the_job_starts_is_not_overwritten() {
    let (mut h, _, _) = taken_after_queueing(&["b.txt"]);
    h.wait_until(|a| a.dialog.is_some());
    assert!(matches!(h.app.dialog, Some(Dialog::JobConflict { focus: 1, .. })), "Skip");
    for text in [
        "copy b.txt → nas:backup did not start:",
        "\"b.txt\" already exists in \"nas:backup\"",
        "existing  1 B, modified 2026-10-20 08:15",
        "new       2.0 KB",
        "Cancel leaves the job failed in the queue;",
        "[ Overwrite ]  [ Skip ]  [ Overwrite all ]  [ Skip all ]  [ Cancel ]",
    ] {
        assert!(h.screen.contains(text), "{text}\n{}", h.screen);
    }
    // An error, in the queue and the log; nothing is copied.
    assert_eq!(
        h.app.queue.jobs[0].state,
        JobState::Failed("\"b.txt\" already exists there".into())
    );
    assert_eq!(h.app.errors[0].message, "copy b.txt → nas:backup: \"b.txt\" already exists there");
    assert_eq!(h.calls("rse/copy").len(), 0);

    h.press(KeyCode::Left);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    assert_eq!(last_call(&h, "rse/copy")["dstRemote"], "b.txt");
}

/// Cancel leaves the job failed. A retry lists the target again: still taken, it asks
/// again; free, it copies.
#[test]
fn a_retry_checks_the_target_again() {
    let (mut h, tree, _) = taken_after_queueing(&["b.txt"]);
    h.wait_until(|a| a.dialog.is_some());
    h.press(KeyCode::Esc);
    assert!(matches!(h.app.queue.jobs[0].state, JobState::Failed(_)));
    h.press(KeyCode::Char('5'));
    h.press(KeyCode::Char('r'));
    h.wait_until(|a| a.dialog.is_some());
    assert_eq!(job_conflicts(&h.app), 1);
    assert_eq!(h.calls("rse/copy").len(), 0);

    h.press(KeyCode::Esc);
    tree.lock().unwrap().insert("nas:backup".to_owned(), vec![]);
    h.press(KeyCode::Char('r'));
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    assert_eq!(h.calls("rse/copy").len(), 1);
    assert!(h.app.dialog.is_none());
}

/// Two jobs find their target taken one after the other: the second joins the dialog the
/// first opened, whose "all" choices then take in both.
#[test]
fn jobs_in_conflict_together_are_decided_together() {
    let (mut h, _, _) = taken_after_queueing(&["a.txt", "b.txt"]);
    h.wait_until(|a| job_conflicts(a) == 2);
    assert!(h.screen.contains("conflict 1 of 2"), "{}", h.screen);
    assert!(matches!(h.app.dialog, Some(Dialog::JobConflict { focus: 1, .. })), "still Skip");
    h.press(KeyCode::Right);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.iter().all(|j| j.state == JobState::Done));
    assert_eq!(h.calls("rse/copy").len(), 2);
    assert!(h.app.dialog.is_none());
}

/// Cancel at the first of two conflicts leaves both jobs failed, as the dialog says, and
/// the second is not asked about until a retry.
#[test]
fn cancel_leaves_every_job_not_yet_decided_failed() {
    let (mut h, _, _) = taken_after_queueing(&["a.txt", "b.txt"]);
    h.wait_until(|a| job_conflicts(a) == 2);
    let note = "Cancel leaves the 2 jobs not yet decided failed in the queue;";
    assert!(h.screen.contains(note), "{}", h.screen);
    h.press(KeyCode::Esc);
    assert_eq!(h.app.dialog, None);
    assert!(h.app.queue.jobs.iter().all(|j| matches!(j.state, JobState::Failed(_))));
}

/// The dialog about a queued job whose target is taken offers the box too, where the
/// job's sides keep permissions, and Space ticks it.
#[test]
fn a_job_conflict_offers_to_keep_permissions() {
    let mut h = standard();
    h.app.dialog = Some(Dialog::JobConflict {
        conflicts: vec![(1, Entry::file("a.pdf", 1))],
        index: 0,
        focus: SKIP,
        keep: Some(true),
    });
    h.render();
    assert!(h.screen.contains("[x] Keep permissions"), "{}", h.screen);
    h.press(KeyCode::Char(' '));
    assert!(matches!(h.app.dialog, Some(Dialog::JobConflict { keep: Some(false), .. })));
    assert!(h.screen.contains("[ ] Keep permissions"), "{}", h.screen);
}

/// A conflict that joins the open dialog makes "all" mean more than the user saw: a click
/// right after is ignored, as on a new dialog. The buttons stay where they were.
#[test]
fn a_click_right_after_a_conflict_joins_is_ignored() {
    let mut h = standard();
    let entry = Entry::file("a.pdf", 1);
    h.app.dialog = Some(Dialog::JobConflict {
        conflicts: vec![(1, entry.clone())],
        index: 0,
        focus: SKIP,
        keep: None,
    });
    h.render();
    let buttons = h.app.hitmap.buttons.clone();
    let t = Instant::now() + Duration::from_secs(5);
    h.app.job_conflicts.push((2, entry));
    h.app.handle(Event::Tick, t);
    h.render();
    assert_eq!(h.app.hitmap.buttons, buttons);
    let all = buttons[2];
    let click = |h: &mut Harness, at| {
        h.mouse_at(MouseEventKind::Down(MouseButton::Left), all.x, all.y, KeyModifiers::NONE, at);
    };
    click(&mut h, t + Duration::from_millis(100));
    assert_eq!(job_conflicts(&h.app), 2, "ignored");
    click(&mut h, t + Duration::from_millis(400));
    assert_eq!(h.app.dialog, None);
}

#[test]
fn a_conflict_waits_for_the_dialog_in_front_of_it() {
    let (mut h, _, checks) = taken_after_queueing(&["b.txt"]);
    h.press(KeyCode::Char('?'));
    drop(checks);
    h.wait_until(|a| matches!(a.queue.jobs[0].state, JobState::Failed(_)));
    assert!(matches!(h.app.dialog, Some(Dialog::Help { .. })));
    h.press(KeyCode::Esc);
    assert_eq!(job_conflicts(&h.app), 1);
}

/// Two items of one name in any case, queued together for one directory: the second waits
/// for the first, then finds what it wrote and asks, instead of both checking an empty
/// target and the last to end winning.
#[test]
fn a_job_waits_for_an_earlier_one_writing_its_name() {
    let target: Arc<Mutex<Vec<Value>>> = Arc::default();
    let t = target.clone();
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => {
            let list = t.lock().unwrap().clone();
            Ok(json!({ "list": list }))
        }
        "operations/list" => Ok(json!({"list": [file("IMG.JPG", 1), file("img.jpg", 2)]})),
        "rse/copy" => {
            t.lock().unwrap().push(file(input["dstRemote"].as_str().unwrap_or_default(), 1));
            Ok(json!({"jobid": 1}))
        }
        "job/status" => Ok(json!({"id": input["jobid"], "finished": true, "success": true})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.dialog.is_some());
    assert_eq!(job_conflicts(&h.app), 1);
    assert!(h.screen.contains("copy img.jpg → nas:backup did not start:"), "{}", h.screen);
    assert!(h.screen.contains("\"IMG.JPG\" already exists in \"nas:backup\""), "{}", h.screen);
    assert_eq!(h.calls("rse/copy").len(), 1);
    assert_eq!(h.app.queue.jobs[0].state, JobState::Done);
}

/// nas:backup answers the pane and the conflict check; the listings after those, the
/// jobs' checks, hang until `release` is set. /home/sky holds `names`, all queued.
fn hanging_checks(names: &[&str]) -> (Harness, Arc<AtomicBool>) {
    let listed = AtomicUsize::new(0);
    let release = Arc::new(AtomicBool::new(false));
    let r = release.clone();
    let files: Vec<Value> = names.iter().map(|n| file(n, 1)).collect();
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => {
            if listed.fetch_add(1, Ordering::SeqCst) >= 2 {
                FakeBackend::stall_until(|| r.load(Ordering::SeqCst));
            }
            Ok(json!({"list": []}))
        }
        "operations/list" => Ok(json!({ "list": files })),
        "job/status" => Ok(json!({"id": input["jobid"], "finished": true, "success": true})),
        _ if input.get("_async").is_some() => Ok(json!({"jobid": 1})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.len() == names.len());
    (h, release)
}

fn states(h: &Harness) -> Vec<JobState> {
    h.app.queue.jobs.iter().map(|j| j.state.clone()).collect()
}

/// Cancelling the jobs whose checks hang makes room for the next one at once; the answers
/// to those checks, when they come, change nothing.
#[test]
fn cancelling_checks_that_hang_starts_the_next_job() {
    let (mut h, release) = hanging_checks(&["a", "b", "c"]);
    assert_eq!(states(&h), [JobState::Checking, JobState::Checking, JobState::Queued]);
    // The newest first: c, then b and a.
    h.press(KeyCode::Char('5'));
    h.press(KeyCode::Down);
    h.press(KeyCode::Char('x'));
    h.press(KeyCode::Down);
    h.press(KeyCode::Char('x'));
    assert_eq!(states(&h), [JobState::Cancelled, JobState::Cancelled, JobState::Checking]);
    release.store(true, Ordering::SeqCst);
    h.wait_until(|a| a.queue.jobs[2].state == JobState::Done);
    assert_eq!(states(&h)[..2], [JobState::Cancelled, JobState::Cancelled]);
    assert_eq!(h.calls("rse/copy").len(), 1);
    assert_eq!(last_call(&h, "rse/copy")["srcRemote"], "c");
}

/// The answer to a check that was cancelled changes nothing, even with the job retried
/// and checking again: it may be older than what the target has now.
#[test]
fn the_answer_to_a_cancelled_check_is_ignored() {
    let (mut h, release) = hanging_checks(&["a"]);
    let cancelled = h.app.job_check(1, 1);
    h.press(KeyCode::Char('5'));
    h.press(KeyCode::Char('x'));
    h.press(KeyCode::Char('r'));
    assert_eq!(states(&h), [JobState::Checking]);
    let taken = Event::Probed { req: cancelled, result: Ok(vec![Entry::file("a", 1)]) };
    h.app.handle(taken, Instant::now());
    assert_eq!((states(&h), h.app.dialog.clone()), (vec![JobState::Checking], None));
    release.store(true, Ordering::SeqCst);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
}

/// A dialog that comes up during a drag, such as a conflict, stays when the drag ends:
/// the drop menu does not take its place.
#[test]
fn a_drop_leaves_a_dialog_that_came_up_during_the_drag() {
    let mut h = standard();
    let from = h.find("b.txt");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), from.0, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), 50, 12, KeyModifiers::NONE, t);
    h.app.job_conflicts.push((1, Entry::file("a.pdf", 1)));
    h.app.handle(Event::Tick, t);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), 50, 12, KeyModifiers::NONE, t);
    assert_eq!(job_conflicts(&h.app), 1);
    let status = h.app.status.as_deref();
    assert_eq!(status, Some("nothing dropped: a dialog opened during the drag"));
}

/// Overwrite mode, turned on while a job lists its target, lets it replace what it finds.
#[test]
fn overwrite_mode_turned_on_during_a_check_applies_to_it() {
    let (mut h, _, checks) = taken_after_queueing(&["b.txt"]);
    h.press(KeyCode::Char('O'));
    drop(checks);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.calls("rse/copy").len(), 1);
}

/// Overwrite mode: a row in white on red across the top says so, and a copy onto a file
/// the target has goes ahead with neither a question nor a listing of the target.
#[test]
fn overwrite_mode_copies_without_checking_and_says_so() {
    let mut h = standard();
    assert!(!h.screen.contains("Overwrite mode"), "{}", h.screen);
    h.press(KeyCode::Char('O'));
    let top = h.screen.lines().next().unwrap_or_default().to_owned();
    assert_eq!(
        top,
        " Overwrite mode  existing files are overwritten without asking; 'O' turns it off"
    );
    assert_eq!((h.fg(1, 0), h.bg(1, 0), h.bg(79, 0)), (Color::White, Color::Red, Color::Red));
    let listed =
        |h: &Harness| h.calls("operations/list").iter().filter(|c| c["fs"] == "nas:backup").count();
    let before = listed(&h);

    select(&mut h, "a.pdf");
    h.press(KeyCode::F(5));
    assert!(h.screen.contains("Overwrite mode is on"), "{}", h.screen);
    assert!(h.screen.starts_with(" Overwrite mode "), "over the dialog too\n{}", h.screen);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    assert_eq!(last_call(&h, "rse/copy")["dstRemote"], "a.pdf");
    assert_eq!(listed(&h), before + 1, "only the reload after the copy");

    h.press(KeyCode::Char('O'));
    assert!(!h.screen.contains("Overwrite mode"), "{}", h.screen);
}

fn rename(h: &mut Harness, from: &str, to: &str) {
    select(h, from);
    h.press(KeyCode::F(2));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text(to);
    h.press(KeyCode::Enter);
    h.wait_until(|a| !a.has_pending_requests() && a.panes[0].status == PaneStatus::Ready);
}

/// The pane listed /home/sky before B2.txt arrived. Renaming b.txt to b2.txt asks the
/// server and leaves B2.txt alone, as names differing only in case are one to many
/// targets; its own name in another case is no conflict. Overwrite mode renames onto it.
#[test]
fn a_rename_onto_a_name_only_the_server_has_is_refused() {
    let (backend, tree) =
        fake_fs(&[("/home/sky", vec![file("b.txt", 1)]), ("nas:backup", vec![])], &[]);
    let mut h = Harness::new(backend, home(), nas());
    tree.lock().unwrap().entry("/home/sky".to_owned()).or_default().push(file("B2.txt", 1));
    rename(&mut h, "b.txt", "b2.txt");
    assert_eq!(h.app.status.as_deref(), Some("\"B2.txt\" already exists"));
    assert_eq!(h.calls("operations/movefile").len(), 0);
    assert_eq!(names(&h, 0), ["..", "b.txt", "B2.txt"], "the pane shows it now");

    rename(&mut h, "b.txt", "B.txt");
    assert_eq!(last_call(&h, "operations/movefile")["dstRemote"], "B.txt");

    h.press(KeyCode::Char('O'));
    rename(&mut h, "b.txt", "B2.txt");
    assert_eq!(last_call(&h, "operations/movefile")["dstRemote"], "B2.txt");
}

// ----- sources that have gone -----------------------------------------------------

/// /home/sky with a.txt and b.txt, both marked; nas:backup empty.
fn two_marked() -> (Harness, Tree) {
    let (backend, tree) = fake_fs(
        &[("/home/sky", vec![file("a.txt", 1), file("b.txt", 1)]), ("nas:backup", vec![])],
        &[],
    );
    let mut h = Harness::new(backend, home(), nas());
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    h.press(KeyCode::Char('a'));
    (h, tree)
}

fn remove(tree: &Tree, dir: &str, name: &str) {
    let mut tree = tree.lock().unwrap();
    let entries = tree.get_mut(dir).unwrap();
    entries.retain(|e| e["Name"] != name);
}

/// The source is listed when the operation is confirmed: an entry gone since the pane
/// listed it is named in a dialog, the pane lists it again, and Skip goes on with the
/// others.
#[test]
fn entries_gone_before_confirming_are_named_and_can_be_skipped() {
    let (mut h, tree) = two_marked();
    h.press(KeyCode::F(5));
    remove(&tree, "/home/sky", "b.txt");
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::SourceMissing { .. })));
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    for text in [
        "No longer there",
        "\"/home/sky\" no longer has:",
        "  b.txt",
        "The pane now shows the directory as it is.",
        "Skip them: copy the other item.",
        "Cancel: nothing is queued.",
        "[ Skip them ]  [ Cancel ]",
    ] {
        assert!(h.render().contains(text), "{text}\n{}", h.screen);
    }
    assert_eq!(names(&h, 0), ["..", "a.txt"]);
    assert_eq!(h.calls("rse/copy").len(), 0);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.iter().all(|j| j.state == JobState::Done));
    assert_eq!(h.app.queue.jobs.len(), 1);
    assert_eq!(last_call(&h, "rse/copy")["srcRemote"], "a.txt");
}

#[test]
fn cancel_queues_nothing_when_entries_have_gone() {
    let (mut h, tree) = two_marked();
    h.press(KeyCode::F(6));
    remove(&tree, "/home/sky", "a.txt");
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::SourceMissing { .. })));
    h.press(KeyCode::Esc);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.queue.jobs.len(), 0);
}

/// Nothing left to do: the dialog only says what has gone. A source directory that has
/// gone itself has nothing.
#[test]
fn a_delete_of_entries_all_gone_only_says_so() {
    let (mut h, tree) = two_marked();
    h.press(KeyCode::F(8));
    tree.lock().unwrap().remove("/home/sky");
    h.press(KeyCode::Left);
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::SourceMissing { rest: None, .. })));
    let screen = h.render().to_owned();
    for text in ["  a.txt", "  b.txt", "[ OK ]"] {
        assert!(screen.contains(text), "{text}\n{screen}");
    }
    assert!(!screen.contains("Skip them"), "{screen}");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.queue.jobs.len(), 0);
    assert_eq!(h.calls("operations/deletefile").len(), 0);
}

/// A dropped entry goes through the same check as one copied with a key.
#[test]
fn a_drop_checks_its_source_too() {
    let (mut h, tree) = two_marked();
    remove(&tree, "/home/sky", "a.txt");
    remove(&tree, "/home/sky", "b.txt");
    let plan = Plan {
        kind: OpKind::Copy,
        src_dir: home(),
        items: vec![Entry::file("a.txt", 1)],
        dst_dir: Some(nas()),
        keep_permissions: None,
    };
    h.app.press_button(Dialog::Drop { plan, focus: 0, at: (0, 0) }, 0, Instant::now());
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::SourceMissing { rest: None, .. })));
    assert_eq!(h.app.queue.jobs.len(), 0);
}

/// A job checks its source as it starts: the entry may have gone while it waited. It
/// fails without a retry and the user is asked; Skip leaves it undone.
#[test]
fn a_job_whose_source_went_while_it_waited_asks_what_to_do() {
    let (mut h, tree) = two_marked();
    remove(&tree, "/home/sky", "b.txt");
    let t = |name: &str| Transfer {
        kind: OpKind::Copy,
        src_dir: home(),
        name: name.to_owned(),
        is_dir: false,
        dst_dir: Some(nas()),
        size: Some(1),
        overwrite: false,
        keep_permissions: false,
    };
    let effects = h.app.queue.push(vec![t("b.txt"), t("a.txt")]);
    h.app.run_effects(effects);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::JobSourceMissing { .. })));
    for text in [
        "No longer there",
        "copy b.txt → nas:backup:",
        "\"/home/sky\" no longer has \"b.txt\"",
        "Skip: leave the job undone. Keep failed: it stays failed in the queue;",
        "job 1 of 1",
        "[ Skip ]  [ Skip all ]  [ Keep failed ]",
    ] {
        assert!(h.render().contains(text), "{text}\n{}", h.screen);
    }
    assert!(h.app.errors[0].message.contains("\"/home/sky\" no longer has \"b.txt\""));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.dialog, None);
    h.wait_until(|a| a.queue.jobs[1].state == JobState::Done);
    assert_eq!(h.app.queue.jobs[0].state, JobState::Skipped);
    assert_eq!(h.calls("rse/copy").len(), 1);
    assert_eq!(last_call(&h, "rse/copy")["srcRemote"], "a.txt");
}

/// Keep failed leaves the job in the queue; a retry checks its source again.
#[test]
fn a_job_kept_failed_checks_its_source_again_when_retried() {
    let (mut h, tree) = two_marked();
    remove(&tree, "/home/sky", "a.txt");
    remove(&tree, "/home/sky", "b.txt");
    h.press(KeyCode::Esc);
    h.app.panes[0].marks.clear();
    let effects = h.app.queue.push(vec![Transfer {
        kind: OpKind::Delete,
        src_dir: home(),
        name: "a.txt".into(),
        is_dir: false,
        dst_dir: None,
        size: Some(1),
        overwrite: false,
        keep_permissions: false,
    }]);
    h.app.run_effects(effects);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::JobSourceMissing { .. })));
    h.press(KeyCode::Esc);
    assert!(matches!(h.app.queue.jobs[0].state, JobState::Failed(_)));
    tree.lock().unwrap().get_mut("/home/sky").unwrap().push(file("a.txt", 1));
    h.press(KeyCode::Char('5'));
    h.press(KeyCode::Char('r'));
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    assert_eq!(h.calls("operations/deletefile").len(), 1);
}

/// A job that fails has its source listed before it is tried again: gone, the job is
/// not tried again and the user is asked at once.
#[test]
fn a_job_that_fails_as_its_source_goes_is_not_retried() {
    let gone = Arc::new(AtomicBool::new(false));
    let g = gone.clone();
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => Ok(json!({"list": []})),
        "operations/list" if g.load(Ordering::SeqCst) => Ok(json!({"list": []})),
        "operations/list" => Ok(json!({"list": [file("a", 1)]})),
        "job/status" => Ok(json!({
            "id": input["jobid"], "finished": true, "success": false,
            "error": "object not found"
        })),
        _ if input.get("_async").is_some() => {
            g.store(true, Ordering::SeqCst);
            Ok(json!({"jobid": 1}))
        }
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    let retry =
        crate::jobs::RetryPolicy { retries: 3, delay: Duration::ZERO, ..Default::default() };
    h.app.queue.set_retry(retry);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::JobSourceMissing { .. })));
    assert_eq!(h.calls("rse/copy").len(), 1);
    assert_eq!(h.app.queue.jobs[0].attempts, 0);
    assert!(h.app.errors.iter().all(|e| !e.message.contains("retry")));
    assert!(h.render().contains("\"/home/sky\" no longer has \"a\""), "{}", h.screen);
}

/// A rename of an entry that has gone is not attempted: a dialog says so, and the pane
/// lists the directory again.
#[test]
fn a_rename_of_an_entry_that_has_gone_says_so() {
    let (backend, tree) =
        fake_fs(&[("/home/sky", vec![file("b.txt", 1)]), ("nas:backup", vec![])], &[]);
    let mut h = Harness::new(backend, home(), nas());
    remove(&tree, "/home/sky", "b.txt");
    rename(&mut h, "b.txt", "c.txt");
    assert!(matches!(h.app.dialog, Some(Dialog::SourceMissing { rest: None, .. })));
    assert!(h.render().contains("\"/home/sky\" no longer has:"), "{}", h.screen);
    assert_eq!(h.calls("operations/movefile").len(), 0);
    assert_eq!(names(&h, 0), [".."]);
}

// ----- mouse ---------------------------------------------------------------------

#[test]
fn click_moves_cursor_and_clears_marks() {
    let mut h = standard();
    h.app.panes[0].marks.insert(Entry::file("b.txt", 0).mark());
    let (x, y) = h.find("a.pdf");
    h.click(x, y);
    assert_eq!(cursor_name(&h, 0), "a.pdf");
    assert!(h.app.panes[0].marks.is_empty());
    // Clicking in the other pane focuses it.
    let (x, y) = h.find("photos/");
    h.click(x, y);
    assert_eq!(h.app.active, 1);
}

#[test]
fn ctrl_click_and_right_click_toggle_marks() {
    let mut h = standard();
    let (x, y) = h.find("a.pdf");
    h.click_mod(x, y, KeyModifiers::CONTROL);
    let (x2, y2) = h.find("b.txt");
    h.click_mod(x2, y2, KeyModifiers::CONTROL);
    assert_eq!(h.app.panes[0].marks.len(), 2);
    h.mouse_at(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE, Instant::now());
    h.settle();
    assert_eq!(h.app.panes[0].marks.iter().map(|m| &m.name).collect::<Vec<_>>(), ["b.txt"]);
    assert_eq!(cursor_name(&h, 0), "a.pdf");
}

#[test]
fn right_click_takes_the_cursor_and_the_focus_to_the_row() {
    let mut h = standard();
    h.app.focus = Focus::Queue;
    let (x, y) = h.find("b.txt");
    h.mouse_at(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE, Instant::now());
    h.settle();
    assert_eq!((h.app.focus, h.app.active), (Focus::Panes, 0));
    assert_eq!(cursor_name(&h, 0), "b.txt");
    // In the other pane too, which becomes the active one.
    let (x, y) = h.find("photos/");
    h.mouse_at(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE, Instant::now());
    h.settle();
    assert_eq!(h.app.active, 1);
    assert_eq!(cursor_name(&h, 1), "photos");
    assert_eq!(h.app.panes[1].marks.iter().map(|m| &m.name).collect::<Vec<_>>(), ["photos"]);
}

#[test]
fn alt_modifier_can_replace_ctrl() {
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![file("a", 1), file("b", 1)]), ("nas:backup", vec![])], &[]);
    let ui = UiConfig {
        multi_select_modifier: crate::config::MultiSelectModifier::Alt,
        ..UiConfig::default()
    };
    let mut h = Harness::with(backend, home(), nas(), ui, 80, 24);
    let (x, y) = h.find(" a ");
    h.click_mod(x + 1, y, KeyModifiers::ALT);
    assert_eq!(h.app.panes[0].marks.len(), 1);
    // "Ctrl" is now the key of ranges: from the cursor, on a, to b.
    let (bx, by) = h.find(" b ");
    h.click_mod(bx + 1, by, KeyModifiers::CONTROL);
    assert_eq!(h.app.panes[0].marks.len(), 2);
}

/// Shift, where the terminal passes it on, and the one of Ctrl and Alt that marks no single
/// entry mark all from the cursor to the click, keeping the other marks.
#[test]
fn shift_click_and_alt_click_mark_a_range() {
    let mut h = standard();
    let names = |h: &Harness| -> Vec<String> {
        h.app.panes[0].marks.iter().map(|m| m.name.clone()).collect()
    };
    let rows = h.app.panes[0].view.len();
    assert!(rows >= 4, "{rows} rows");
    h.app.panes[0].set_cursor(1);
    let (x, y) = h.find("a.pdf");
    let first = h.app.panes[0].entry(1).unwrap().name.clone();
    let last_row = rows - 1;
    let last = h.app.panes[0].entry(last_row).unwrap().name.clone();
    // The row of the last entry, counted from the one a.pdf is on.
    let a_row = (0..rows).find(|r| h.app.panes[0].entry(*r).is_some_and(|e| e.name == "a.pdf"));
    let at = |row: usize| y + u16::try_from(row).unwrap() - u16::try_from(a_row.unwrap()).unwrap();
    h.click_mod(x, at(last_row), KeyModifiers::ALT);
    assert_eq!(names(&h).len(), last_row);
    assert!(names(&h).contains(&first) && names(&h).contains(&last));
    assert_eq!(h.app.panes[0].cursor, last_row);
    // A plain click clears the marks; "Shift" marks back up from there.
    h.click(x, at(last_row));
    h.click_mod(x, at(last_row - 1), KeyModifiers::SHIFT);
    assert_eq!(names(&h).len(), 2);
    // A single one more with "Ctrl".
    h.click_mod(x, at(1), KeyModifiers::CONTROL);
    assert_eq!(names(&h).len(), 3);
}

#[test]
fn ctrl_a_marks_all_and_then_none() {
    let mut h = standard();
    let all = (0..h.app.panes[0].view.len()).filter(|r| h.app.panes[0].entry(*r).is_some()).count();
    h.press_mod(KeyCode::Char('a'), KeyModifiers::CONTROL);
    assert_eq!(h.app.panes[0].marks.len(), all);
    h.press_mod(KeyCode::Char('a'), KeyModifiers::CONTROL);
    assert!(h.app.panes[0].marks.is_empty());
}

/// Without function keys: Alt with a digit, or Esc and then the digit, as in Midnight
/// Commander.
#[test]
fn alt_and_esc_with_a_digit_stand_for_function_keys() {
    let mut h = standard();
    let settings = |h: &Harness| matches!(h.app.dialog, Some(Dialog::Settings(_)));
    h.press_mod(KeyCode::Char('4'), KeyModifiers::ALT);
    assert!(settings(&h), "Alt+4 is F4");
    h.press_mod(KeyCode::Char('4'), KeyModifiers::ALT);
    assert!(!settings(&h), "and closes the page as F4 does");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('4'));
    assert!(settings(&h), "Esc 4 is F4");
    h.press(KeyCode::Esc);
    // Too long after "Esc", '4' is the key of the right pane again.
    let now = Instant::now();
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), now);
    let later = now + Duration::from_secs(2);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE)), later);
    h.settle();
    assert!(!settings(&h));
    assert_eq!((h.app.active, h.app.focus), (1, Focus::Panes));
    // "Esc" '0' is "F10", which quits.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('0'));
    assert_ne!(h.app.quit, QuitState::Running);
}

#[test]
fn double_click_enters_directories_and_parent() {
    let mut h = standard();
    let (x, y) = h.find("projects/");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
        KeyModifiers::NONE,
        t + Duration::from_millis(200),
    );
    h.mouse_at(
        MouseEventKind::Up(MouseButton::Left),
        x,
        y,
        KeyModifiers::NONE,
        t + Duration::from_millis(200),
    );
    h.settle();
    assert_eq!(h.app.panes[0].loc, home().join("projects"));

    let (x, y) = h.find("..");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
        KeyModifiers::NONE,
        t + Duration::from_millis(100),
    );
    h.settle();
    assert_eq!(h.app.panes[0].loc, home());
}

/// Two clicks on the entry shown as `name`, `apart` milliseconds from each other.
fn click_twice(h: &mut Harness, name: &str, apart: u64) {
    let (x, y) = h.find(name);
    let t = Instant::now();
    for t in [t, t + Duration::from_millis(apart)] {
        h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
        h.mouse_at(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    }
}

#[test]
fn double_click_copies_that_file_to_the_other_pane() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::Char(' '));
    assert_eq!(h.app.panes[0].marks.len(), 1);
    click_twice(&mut h, "b.txt", 200);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(h.app.dialog, None);
    let calls = h.calls("rse/copy");
    assert_eq!(calls.len(), 1, "the marked one stays");
    assert_eq!(
        (&calls[0]["srcFs"], &calls[0]["srcRemote"]),
        (&json!("/home/sky"), &json!("b.txt"))
    );
    assert_eq!(
        (&calls[0]["dstFs"], &calls[0]["dstRemote"]),
        (&json!("nas:backup"), &json!("b.txt"))
    );
}

#[test]
fn double_click_copies_from_the_right_pane_too() {
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![]), ("nas:backup", vec![file("far.txt", 1)])], &[]);
    let mut h = Harness::new(backend, home(), nas());
    click_twice(&mut h, "far.txt", 200);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    let call = last_call(&h, "rse/copy");
    assert_eq!((&call["srcFs"], &call["dstFs"]), (&json!("nas:backup"), &json!("/home/sky")));
}

#[test]
fn double_click_asks_before_it_replaces_a_file() {
    let mut h = standard();
    click_twice(&mut h, "a.pdf", 200);
    h.wait_until(|a| a.dialog.is_some());
    assert!(matches!(h.app.dialog, Some(Dialog::Conflict { .. })));
    assert_eq!(h.calls("rse/copy").len(), 0);
}

#[test]
fn double_click_with_the_same_directory_on_both_sides_copies_nothing() {
    let mut h = standard();
    h.app.panes[1].loc = home();
    click_twice(&mut h, "b.txt", 200);
    h.settle();
    assert_eq!(h.app.status.as_deref(), Some("source and target are the same directory"));
    assert_eq!(h.app.queue.jobs.len(), 0);
}

#[test]
fn two_slow_clicks_on_a_file_copy_nothing() {
    let mut h = standard();
    click_twice(&mut h, "b.txt", 600);
    h.settle();
    assert_eq!((h.app.dialog.as_ref(), h.app.queue.jobs.len()), (None, 0));
}

#[test]
fn slow_second_click_is_not_a_double_click() {
    let mut h = standard();
    let (x, y) = h.find("projects/");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
        KeyModifiers::NONE,
        t + Duration::from_millis(600),
    );
    h.mouse_at(
        MouseEventKind::Up(MouseButton::Left),
        x,
        y,
        KeyModifiers::NONE,
        t + Duration::from_millis(600),
    );
    h.settle();
    assert_eq!(h.app.panes[0].loc, home());
}

#[test]
fn wheel_scrolls_the_pane_under_the_pointer_without_focus() {
    let entries: Vec<Value> = (0..100).map(|i| file(&format!("f{i:03}"), 1)).collect();
    let (backend, _) = fake_fs(&[("/home/sky", vec![]), ("nas:backup", entries)], &[]);
    let mut h = Harness::new(backend, home(), nas());
    let (x, y) = (60, 5);
    h.mouse_at(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE, Instant::now());
    h.mouse_at(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE, Instant::now());
    h.settle();
    assert_eq!(h.app.active, 0);
    assert_eq!(h.app.panes[1].offset, 6);
    assert!(h.screen.contains("f005") && !h.screen.contains("f004 "), "{}", h.screen);
    h.mouse_at(MouseEventKind::ScrollUp, x, y, KeyModifiers::NONE, Instant::now());
    h.settle();
    assert_eq!(h.app.panes[1].offset, 3);
}

/// Over the transfer window, the wheel moves the cursor the way it moves a pane's entries:
/// the turn that scrolls a view down (a finger pushed up under natural scrolling) moves it up.
#[test]
fn wheel_moves_the_transfer_cursor_with_the_content() {
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" => Ok(json!({"list": if input["fs"] == "/home/sky" {
            vec![file("a", 10), file("b", 10), file("c", 10)]
        } else {
            vec![]
        }})),
        "rse/copy" | "operations/copyfile" => Ok(json!({"jobid": 1})),
        "job/status" => Ok(json!({"id": 1, "finished": false, "success": false})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    for name in ["a", "b", "c"] {
        select(&mut h, name);
        h.press(KeyCode::F(5));
        h.press(KeyCode::Enter);
    }
    h.wait_until(|a| a.queue.jobs.len() == 3);
    let q = h.app.hitmap.queue;
    let (x, y) = (q.x + 5, q.y + 2);
    h.mouse_at(MouseEventKind::ScrollUp, x, y, KeyModifiers::NONE, Instant::now());
    h.mouse_at(MouseEventKind::ScrollUp, x, y, KeyModifiers::NONE, Instant::now());
    assert_eq!(h.app.queue_cursor, 2);
    h.mouse_at(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE, Instant::now());
    assert_eq!(h.app.queue_cursor, 1);
}

/// The wheel moves the view, not the highlight: the cursor stays on its entry out of view,
/// and the view comes back to it when the cursor moves.
#[test]
fn wheel_leaves_the_cursor_on_its_entry() {
    let entries: Vec<Value> = (0..100).map(|i| file(&format!("f{i:03}"), 1)).collect();
    let (backend, _) = fake_fs(&[("/home/sky", vec![]), ("nas:backup", entries)], &[]);
    let mut h = Harness::new(backend, home(), nas());
    h.press(KeyCode::Tab);
    h.press(KeyCode::Down);
    assert_eq!(h.app.panes[1].cursor, 1);
    for _ in 0..4 {
        h.mouse_at(MouseEventKind::ScrollDown, 60, 5, KeyModifiers::NONE, Instant::now());
    }
    h.settle();
    assert_eq!(h.app.panes[1].offset, 12, "the view stays where it was scrolled to");
    assert_eq!(h.app.panes[1].cursor, 1);
    assert_eq!(h.app.panes[1].current().unwrap().name, "f000");
    h.press(KeyCode::Down);
    assert_eq!(h.app.panes[1].current().unwrap().name, "f001");
    assert_eq!(h.app.panes[1].offset, 2, "back to the cursor");
}

/// The right pane holds `count` entries, more than it shows; the left one has two.
fn right_with(count: usize) -> Harness {
    let entries: Vec<Value> = (0..count).map(|i| file(&format!("f{i:03}"), 1)).collect();
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![file("x", 1), file("y", 1)]), ("nas:backup", entries)], &[]);
    Harness::new(backend, home(), nas())
}

fn long_right() -> Harness {
    right_with(100)
}

/// The most the right pane's view can scroll.
fn max_offset(h: &Harness) -> usize {
    h.app.panes[1].view.len() - usize::from(h.app.hitmap.panes[1].list.height)
}

/// Marks an entry of the right pane and goes back to the left one; returns the marks
/// and where the right pane's cursor is.
fn mark_in_right(h: &mut Harness) -> (BTreeSet<Mark>, usize) {
    h.press(KeyCode::Tab);
    h.press(KeyCode::Down);
    h.press(KeyCode::Char(' '));
    h.press(KeyCode::Tab);
    assert_eq!(h.app.panes[1].marks.len(), 1);
    (h.app.panes[1].marks.clone(), h.app.panes[1].cursor)
}

fn mouse(h: &mut Harness, kind: MouseEventKind, at: (u16, u16)) {
    h.mouse_at(kind, at.0, at.1, KeyModifiers::NONE, Instant::now());
}

#[test]
fn the_scrollbar_is_a_column_inside_the_border_while_the_entries_do_not_fit() {
    let h = long_right();
    let ScrollbarArea { bar, track, thumb } = h.app.hitmap.panes[1].scrollbar.clone();
    let (list, frame) = (h.app.hitmap.panes[1].list, h.app.hitmap.panes[1].frame);
    assert_eq!(bar.x, list.right() + 1, "right of the entries, a blank column between");
    assert!((list.y..list.bottom()).all(|y| h.symbol(list.right(), y) == " "));
    assert_eq!(bar.x + 2, frame.right(), "with the border after it");
    assert_eq!((bar.y, bar.height), (list.y, list.height));
    assert_eq!((track.y, track.height), (bar.y + 1, bar.height - 2), "between the arrows");
    assert_eq!(thumb.y, track.y, "at the top, as the view is");
    assert!(thumb.height >= 1 && thumb.height < track.height);
    assert_eq!(h.symbol(bar.x, bar.y), "▴");
    assert_eq!(h.symbol(bar.x, bar.bottom() - 1), "▾");
    for y in track.top()..track.bottom() {
        let on_thumb = y >= thumb.top() && y < thumb.bottom();
        let want = if on_thumb { "█" } else { "│" };
        assert_eq!(h.symbol(track.x, y), want, "row {y}:\n{}", h.screen);
    }
    // All of it quiet, and the border is a border still.
    for y in bar.top()..bar.bottom() {
        assert!(h.cell_modifiers(bar.x, y).contains(ratatui::style::Modifier::DIM), "row {y}");
        assert_eq!(h.symbol(bar.x + 1, y), "│");
    }
}

#[test]
fn the_scrollbar_takes_a_column_only_while_shown_and_no_other_column_goes() {
    // 100 columns: panes just wide enough for the time column.
    let entries: Vec<Value> = (0..100).map(|i| file(&format!("f{i:03}"), 1)).collect();
    let (backend, _) = fake_fs(&[("/home/sky", vec![file("x", 1)]), ("nas:backup", entries)], &[]);
    let h = Harness::with(backend, home(), nas(), UiConfig::default(), 100, 24);
    let (left, right) = (&h.app.hitmap.panes[0], &h.app.hitmap.panes[1]);
    // The entries of the left pane fit: nothing is drawn, and the list reaches the border.
    assert!(left.scrollbar.bar.is_empty() && left.scrollbar.thumb.is_empty());
    assert_eq!(left.list.right() + 1, left.frame.right());
    // The right one gives the scrollbar the last column and a blank one before it, and
    // the name column the two cells.
    assert_eq!(right.scrollbar.bar.x, right.list.right() + 1);
    assert_eq!(right.list.width + 2, left.list.width);
    // The size and time columns are there in both, the time one at the width it needs.
    assert!(left.columns.iter().chain(&right.columns).all(|c| !c.is_empty()));
    assert!(h.screen.contains("2026-10-20 08:15"), "{}", h.screen);
}

#[test]
fn the_thumb_follows_the_view_to_the_end() {
    let mut h = long_right();
    for _ in 0..60 {
        mouse(&mut h, MouseEventKind::ScrollDown, (60, 5));
    }
    h.settle();
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
    assert_eq!(thumb.bottom(), track.bottom(), "at the bottom, as the view is");
}

#[test]
fn dragging_the_thumb_scrolls_the_pane_wherever_the_pointer_goes() {
    let mut h = long_right();
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    let travel = track.height - thumb.height;
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, thumb.y));
    assert_eq!(h.app.drag, Drag::Scrollbar { pane: 1, grab: 0 });
    assert_eq!(h.app.panes[1].offset, 0, "pressing on the thumb does not move it");
    // Half the way down, and well out of the one-column strip.
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x - 25, thumb.y + travel / 2));
    h.render();
    let half = h.app.panes[1].offset;
    assert!(half.abs_diff(max_offset(&h) / 2) <= max_offset(&h) / usize::from(travel), "{half}");
    assert_eq!(
        h.app.hitmap.panes[1].scrollbar.thumb.y,
        thumb.y + travel / 2,
        "the thumb is under the pointer"
    );
    assert!(h.screen.contains(&format!("f{half:03}")), "{}", h.screen);
    // Past the end of the track: the end of the list.
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (3, track.bottom() + 5));
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
    // And back up past the start.
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, 0));
    assert_eq!(h.app.panes[1].offset, 0);
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, thumb.y + travel / 2));
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), (track.x, thumb.y + travel / 2));
    assert_eq!(h.app.drag, Drag::Idle);
    // Released: moving on does nothing more.
    let kept = h.app.panes[1].offset;
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, track.bottom()));
    assert_eq!(h.app.panes[1].offset, kept);
}

#[test]
fn dragging_the_thumb_keeps_the_hold_on_it() {
    let mut h = right_with(20);
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    assert!(thumb.height >= 2, "{thumb:?}");
    // Held by its last row: that row stays under the pointer.
    let held = thumb.bottom() - 1;
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, held));
    assert_eq!(h.app.drag, Drag::Scrollbar { pane: 1, grab: thumb.height - 1 });
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, held + 4));
    h.render();
    assert_eq!(h.app.hitmap.panes[1].scrollbar.thumb.bottom() - 1, held + 4, "{}", h.screen);
}

#[test]
fn dragging_the_thumb_moves_the_view_not_the_cursor() {
    let mut h = long_right();
    h.press(KeyCode::Tab);
    h.press(KeyCode::Down);
    h.press(KeyCode::Tab);
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, thumb.y));
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, track.bottom() - 1));
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), (track.x, track.bottom() - 1));
    h.settle();
    assert_eq!(h.app.panes[1].offset, max_offset(&h), "the view stays where it was scrolled to");
    assert_eq!(h.app.panes[1].cursor, 1);
    assert_eq!(h.app.active, 0, "the focus stays");
    h.press(KeyCode::Tab);
    h.press(KeyCode::Down);
    assert_eq!(h.app.panes[1].current().unwrap().name, "f001");
    assert_eq!(h.app.panes[1].offset, 2, "back to the cursor");
}

#[test]
fn clicking_the_track_puts_the_thumb_there() {
    let mut h = long_right();
    let track = h.app.hitmap.panes[1].scrollbar.track;
    let len = h.app.hitmap.panes[1].scrollbar.thumb.height;
    // Below the thumb: its middle goes to the click.
    let y = track.y + track.height / 2;
    h.click(track.x, y);
    let thumb = h.app.hitmap.panes[1].scrollbar.thumb;
    assert!(h.app.panes[1].offset > 0);
    assert!(
        (thumb.y + thumb.height / 2).abs_diff(y) <= 1 && thumb.height == len,
        "{thumb:?} for a click on {y}"
    );
    assert_eq!(h.app.drag, Drag::Idle);
    // The bottom of the track is the end of the list, the top its start.
    h.click(track.x, track.bottom() - 1);
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
    h.click(track.x, track.y);
    assert_eq!(h.app.panes[1].offset, 0);
    // Not a click on an entry or on the border: the cursor, the marks and the focus stay.
    assert_eq!((h.app.active, h.app.panes[1].cursor), (0, 0));
    assert!(h.app.panes[1].marks.is_empty() && h.app.dialog.is_none());
}

#[test]
fn a_click_on_the_track_goes_on_as_a_drag() {
    let mut h = long_right();
    let track = h.app.hitmap.panes[1].scrollbar.track;
    let y = track.y + track.height / 2;
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, y));
    let jumped = h.app.panes[1].offset;
    assert!(jumped > 0);
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x + 5, y + 2));
    assert!(h.app.panes[1].offset > jumped);
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), (track.x, y + 2));
    assert_eq!(h.app.drag, Drag::Idle);
}

#[test]
fn pressing_the_scrollbar_does_not_start_a_file_drag() {
    let mut h = long_right();
    let (marked, cursor) = mark_in_right(&mut h);
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, thumb.y));
    // Over the other pane, where a file drag would offer a drop.
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (5, 8));
    assert!(matches!(h.app.drag, Drag::Scrollbar { pane: 1, .. }), "{:?}", h.app.drag);
    h.render();
    assert!(h.app.panes[1].offset > 0);
    assert_eq!(h.app.panes[0].offset, 0, "only the pane whose scrollbar it is scrolls");
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), (5, 8));
    h.settle();
    assert_eq!(h.app.dialog, None, "no drop menu");
    assert!(h.calls("rse/copy").is_empty() && h.app.queue.jobs.is_empty());
    assert_eq!(h.app.panes[1].marks, marked, "the marks stay");
    assert_eq!((h.app.active, h.app.panes[1].cursor), (0, cursor));
}

#[test]
fn a_click_on_the_scrollbar_keeps_the_marks_and_the_cursor() {
    let mut h = long_right();
    let (marked, cursor) = mark_in_right(&mut h);
    let track = h.app.hitmap.panes[1].scrollbar.track;
    h.click(track.x, track.y + 3);
    assert_eq!(h.app.panes[1].marks, marked);
    assert_eq!((h.app.active, h.app.panes[1].cursor), (0, cursor));
}

#[test]
fn the_arrows_scroll_a_row_like_the_wheel() {
    let mut h = long_right();
    let bar = h.app.hitmap.panes[1].scrollbar.bar;
    let (up, down) = (bar.y, bar.bottom() - 1);
    let (marked, cursor) = mark_in_right(&mut h);
    h.click(bar.x, down);
    assert_eq!(h.app.panes[1].offset, 1);
    h.click(bar.x, down);
    h.click(bar.x, down);
    assert_eq!(h.app.panes[1].offset, 3);
    h.click(bar.x, up);
    assert_eq!(h.app.panes[1].offset, 2);
    // The view moves: the cursor, the marks and the focus stay.
    assert!(h.app.panes[1].detached);
    assert_eq!(h.app.panes[1].marks, marked);
    assert_eq!((h.app.active, h.app.panes[1].cursor), (0, cursor));
    assert_eq!(h.app.dialog, None);
    // At the start the up arrow does nothing more, nor does the down arrow at the end.
    h.click(bar.x, up);
    h.click(bar.x, up);
    h.click(bar.x, up);
    assert_eq!(h.app.panes[1].offset, 0);
    for _ in 0..60 {
        mouse(&mut h, MouseEventKind::ScrollDown, (60, 5));
    }
    h.settle();
    h.click(bar.x, down);
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
}

#[test]
fn pressing_an_arrow_starts_no_drag() {
    let mut h = long_right();
    let bar = h.app.hitmap.panes[1].scrollbar.bar;
    let down = (bar.x, bar.bottom() - 1);
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), down);
    assert_eq!(h.app.drag, Drag::Idle);
    // Neither a file drag nor a scrollbar one follows the pointer away.
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (5, 8));
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (bar.x, bar.y + 4));
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), (bar.x, bar.y + 4));
    h.settle();
    assert_eq!(h.app.panes[1].offset, 1);
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.queue.jobs.len(), 0);
}

#[test]
fn the_arrows_are_not_the_track() {
    let mut h = long_right();
    let ScrollbarArea { bar, track, .. } = h.app.hitmap.panes[1].scrollbar.clone();
    // The first and last track cells jump to the ends; the arrows beside them go a row.
    h.click(track.x, track.top());
    assert_eq!(h.app.panes[1].offset, 0);
    h.click(track.x, track.bottom() - 1);
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
    h.click(bar.x, bar.y);
    assert_eq!(h.app.panes[1].offset, max_offset(&h) - 1);
    h.click(bar.x, bar.bottom() - 1);
    assert_eq!(h.app.panes[1].offset, max_offset(&h));
}

#[test]
fn the_right_border_is_just_a_border() {
    let mut h = long_right();
    let (_, cursor) = mark_in_right(&mut h);
    let bar = h.app.hitmap.panes[1].scrollbar.bar;
    h.click(bar.x + 1, bar.y + 4);
    assert_eq!(h.app.panes[1].offset, 0, "nothing scrolls");
    // As anywhere on the pane that is not an entry: the focus comes, the marks go.
    assert!(h.app.panes[1].marks.is_empty());
    assert_eq!((h.app.active, h.app.panes[1].cursor), (1, cursor));
}

#[test]
fn esc_ends_a_scrollbar_drag() {
    let mut h = long_right();
    let (track, thumb) =
        (h.app.hitmap.panes[1].scrollbar.track, h.app.hitmap.panes[1].scrollbar.thumb);
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), (track.x, thumb.y));
    h.press(KeyCode::Esc);
    assert_eq!(h.app.drag, Drag::Idle);
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), (track.x, track.bottom() - 1));
    assert_eq!(h.app.panes[1].offset, 0);
}

#[test]
fn a_file_dropped_on_the_scrollbar_goes_to_that_pane() {
    let mut h = long_right();
    let from = h.find(" x ");
    let track = h.app.hitmap.panes[1].scrollbar.track;
    drag(&mut h, from, (track.x, track.y + 2));
    assert!(matches!(&h.app.dialog, Some(Dialog::Drop { plan, .. })
        if plan.dst_dir == Some(nas())));
}

#[test]
fn the_wheel_over_the_scrollbar_scrolls_like_anywhere_in_the_pane() {
    let mut h = long_right();
    let track = h.app.hitmap.panes[1].scrollbar.track;
    mouse(&mut h, MouseEventKind::ScrollDown, (track.x, track.y + 1));
    assert_eq!(h.app.panes[1].offset, 3);
}

#[test]
fn nothing_to_scroll_means_a_click_on_the_border_is_an_ordinary_one() {
    let mut h = standard();
    h.press(KeyCode::Down);
    h.press(KeyCode::Char(' '));
    assert_eq!(h.app.panes[0].marks.len(), 1);
    let frame = h.app.hitmap.panes[0].frame;
    h.click(frame.x + frame.width - 1, frame.y + 4);
    assert!(h.app.panes[0].marks.is_empty(), "a blank click clears the marks");
}

#[test]
fn clicking_a_column_header_sorts_by_it_and_again_the_other_way() {
    let mut h = standard();
    let (x, y) = h.find("Size");
    h.click(x, y);
    assert_eq!((h.app.panes[0].sort, h.app.panes[0].ascending), (SortKey::Size, false));
    assert_eq!(names(&h, 0)[3..], ["a.pdf", "b.txt"]);
    h.click(x, y);
    assert_eq!((h.app.panes[0].sort, h.app.panes[0].ascending), (SortKey::Size, true));
    assert_eq!(names(&h, 0)[3..], ["b.txt", "a.pdf"]);
    assert!(h.screen.contains("Size ▲"), "{}", h.screen);
    let (x, y) = h.find("Name");
    h.click(x, y);
    assert_eq!((h.app.panes[0].sort, h.app.panes[0].ascending), (SortKey::Name, true));
    h.click(x, y);
    assert!(!h.app.panes[0].ascending);
    assert_eq!(names(&h, 0), ["..", "projects", "Docs", "b.txt", "a.pdf"], "directories first");
}

#[test]
fn clicking_the_path_edits_it() {
    let mut h = standard();
    let start = h.app.panes[0].loc.clone();
    let (x, y) = h.find("home");
    h.click(x + 1, y);
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Input { purpose: InputPurpose::Goto { .. }, .. })),
        "{}",
        h.screen
    );
    assert_eq!(h.app.panes[0].loc, start);
}

#[test]
fn clicking_a_key_hint_runs_it() {
    let mut h = standard();
    let (x, y) = h.find("F2 Rename");
    h.click(x, y);
    assert_eq!(h.app.status.as_deref(), Some("Move the cursor to the entry to rename"));
    h.press(KeyCode::Down);
    let (x, y) = h.find("F2 Rename");
    h.click(x, y);
    assert!(matches!(h.app.dialog, Some(Dialog::Input { purpose: InputPurpose::Rename(_), .. })));
    let (x, y) = h.find("[ Cancel ]");
    h.click(x + 2, y);
    assert_eq!(h.app.dialog, None);
}

fn drag(h: &mut Harness, from: (u16, u16), to: (u16, u16)) {
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), from.0, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), from.0 + 1, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), to.0, to.1, KeyModifiers::NONE, t);
    h.render();
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), to.0, to.1, KeyModifiers::NONE, t);
    h.settle();
}

#[test]
fn drag_to_other_pane_offers_copy_or_move() {
    let mut h = standard();
    let from = h.find("b.txt");
    drag(&mut h, from, (50, 12));
    assert!(matches!(&h.app.dialog, Some(Dialog::Drop { focus: 0, .. })));
    let buttons = h.app.dialog.as_ref().map(Dialog::buttons).unwrap_or_default();
    assert_eq!(buttons, ["Copy", "Move", "Cancel"], "{}", h.screen);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(last_call(&h, "rse/copy")["dstFs"], "nas:backup");
}

/// Between the local disk and itself the drop menu offers each operation keeping the
/// source's permissions too; a move keeping them still confirms, with the box ticked.
#[test]
fn drag_menu_offers_to_keep_permissions() {
    let mut h = standard();
    let from = h.find("b.txt");
    let to = h.find("Docs/");
    drag(&mut h, from, to);
    for label in ["Copy (with permissions)", "Move (with permissions)"] {
        assert!(h.screen.contains(label), "{label}:\n{}", h.screen);
    }
    let (x, y) = h.find("Move (with permissions)");
    h.click(x, y);
    assert!(matches!(&h.app.dialog, Some(Dialog::Confirm { plan, .. })
        if plan.kind == OpKind::Move && plan.keep_permissions == Some(true)));
    h.press(KeyCode::Esc);

    let from = h.find("b.txt");
    drag(&mut h, from, to);
    let (x, y) = h.find("Copy (with permissions)");
    h.click(x, y);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert!(h.app.queue.jobs[0].transfer.keep_permissions);

    // Toward a remote other than sftp there is no such choice.
    let from = h.find("b.txt");
    drag(&mut h, from, (50, 12));
    assert!(matches!(&h.app.dialog, Some(Dialog::Drop { .. })), "{}", h.screen);
    assert!(!h.screen.contains("(with permissions)"), "{}", h.screen);
}

/// On a screen too narrow for the drop menu, the choices that keep permissions take the
/// longest of their shorter names that fits; narrower still, a choice cut short ends in
/// `…` in reverse video, and the target in the title is shortened to fit.
#[test]
fn a_narrow_drop_menu_shortens_and_marks_what_it_cuts() {
    let mut h = standard();
    h.app.dialog = Some(Dialog::Drop {
        plan: Plan {
            kind: OpKind::Copy,
            src_dir: home(),
            items: vec![Entry::file("b.txt", 0)],
            dst_dir: Some(home().join("Docs")),
            keep_permissions: Some(false),
        },
        focus: 0,
        at: (0, 5),
    });
    let draw = |w: u16| {
        let area = ratatui::layout::Rect::new(0, 0, w, 14);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        crate::ui::draw_buffer(&mut buf, area, &h.app);
        buf
    };
    let rows = |buf: &ratatui::buffer::Buffer| -> Vec<String> {
        let a = buf.area;
        (0..a.height).map(|y| (0..a.width).map(|x| buf[(x, y)].symbol()).collect()).collect()
    };
    for (w, name) in [
        (29, "Copy (with permissions) "),
        (27, "Copy (w/ permissions) "),
        (24, "Copy (permissions) "),
        (21, "Copy (w/ perms) "),
        (18, "Copy (perms) "),
    ] {
        let screen = rows(&draw(w)).join("\n");
        assert!(screen.contains(name), "{w}:\n{screen}");
    }

    let buf = draw(14);
    let lines = rows(&buf);
    let y = lines.iter().position(|r| r.contains("Copy (per")).expect("the choice");
    let y = u16::try_from(y).unwrap();
    let x = (0..14).find(|&x| buf[(x, y)].symbol() == "…").expect("a mark where it is cut");
    assert!(buf[(x, y)].modifier.contains(ratatui::style::Modifier::REVERSED));
    let title = lines.iter().find(|r| r.contains("1 item")).expect("the title");
    assert!(title.contains('…') && title.ends_with('╮'), "{title}");
}

#[test]
fn drag_menu_move_still_confirms() {
    let mut h = standard();
    let from = h.find("b.txt");
    drag(&mut h, from, (50, 12));
    h.press(KeyCode::Down);
    h.press(KeyCode::Enter);
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Confirm { plan, .. }) if plan.kind == OpKind::Move)
    );
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(h.calls("rse/copy").len(), 1);
}

#[test]
fn dragging_a_marked_entry_drags_all_marked() {
    let mut h = standard();
    let a = h.find("a.pdf");
    let b = h.find("b.txt");
    h.click_mod(a.0, a.1, KeyModifiers::CONTROL);
    h.click_mod(b.0, b.1, KeyModifiers::CONTROL);
    let photos = h.find("photos/");
    drag(&mut h, b, photos);
    let Some(Dialog::Drop { plan, .. }) = &h.app.dialog else {
        panic!("no drop menu:\n{}", h.screen)
    };
    assert_eq!(plan.items.len(), 2);
    // Dropped on a directory: that directory is the target.
    assert_eq!(plan.dst_dir, Some(nas().join("photos")));
}

#[test]
fn dragging_an_unmarked_entry_drags_only_it() {
    let mut h = standard();
    let a = h.find("a.pdf");
    h.click_mod(a.0, a.1, KeyModifiers::CONTROL);
    let b = h.find("b.txt");
    drag(&mut h, b, (50, 12));
    let Some(Dialog::Drop { plan, .. }) = &h.app.dialog else { panic!() };
    assert_eq!(plan.items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["b.txt"]);
}

#[test]
fn drop_into_subdirectory_of_the_same_pane() {
    let mut h = standard();
    let from = h.find("b.txt");
    let to = h.find("Docs/");
    drag(&mut h, from, to);
    let Some(Dialog::Drop { plan, .. }) = &h.app.dialog else { panic!("{}", h.screen) };
    assert_eq!(plan.dst_dir, Some(home().join("Docs")));
}

#[test]
fn invalid_drops_do_nothing() {
    let mut h = standard();
    // Onto its own directory (a file in the same pane).
    let from = h.find("b.txt");
    let to = h.find("a.pdf");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), from.0, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), to.0, to.1, KeyModifiers::NONE, t);
    h.render();
    assert!(h.screen.contains("⊘ 1 item"), "{}", h.screen);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), to.0, to.1, KeyModifiers::NONE, t);
    h.settle();
    assert_eq!(h.app.dialog, None);
    // A directory onto itself.
    let p = h.find("projects/");
    drag(&mut h, p, (p.0 + 3, p.1));
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.queue.jobs.len(), 0);
}

#[test]
fn esc_cancels_a_drag() {
    let mut h = standard();
    let from = h.find("b.txt");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), from.0, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), 50, 12, KeyModifiers::NONE, t);
    h.press(KeyCode::Esc);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), 50, 12, KeyModifiers::NONE, t);
    h.settle();
    assert_eq!(h.app.dialog, None);
    assert_eq!(h.app.drag, Drag::Idle);
}

#[test]
fn drop_action_copy_skips_the_menu() {
    let (backend, _) =
        fake_fs(&[("/home/sky", vec![file("b.txt", 1)]), ("nas:backup", vec![])], &[]);
    let ui = UiConfig { drop_action: DropAction::Copy, ..UiConfig::default() };
    let mut h = Harness::with(backend, home(), nas(), ui, 80, 24);
    let from = h.find("b.txt");
    drag(&mut h, from, (50, 5));
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(h.calls("rse/copy").len(), 1);
}

#[test]
fn drag_rests_on_bottom_edge_autoscrolls() {
    let entries: Vec<Value> = (0..100).map(|i| file(&format!("f{i:03}"), 1)).collect();
    let (backend, _) = fake_fs(&[("/home/sky", vec![file("x", 1)]), ("nas:backup", entries)], &[]);
    let mut h = Harness::new(backend, home(), nas());
    let from = h.find(" x ");
    let bottom = h.app.hitmap.panes[1].list;
    let edge = (bottom.x + 3, bottom.y + bottom.height - 1);
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), from.0 + 1, from.1, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), edge.0, edge.1, KeyModifiers::NONE, t);
    h.app.handle(Event::Tick, t);
    h.app.handle(Event::Tick, t);
    assert!(h.app.panes[1].offset >= 2, "offset {}", h.app.panes[1].offset);
}

#[test]
fn clicking_a_queue_cross_cancels() {
    let backend = Arc::new(FakeBackend::new(|m, input| match m {
        "operations/list" => Ok(
            json!({"list": if input["fs"] == "/home/sky" { vec![file("big.bin", 10)] } else { vec![] }}),
        ),
        "rse/copy" => Ok(json!({"jobid": 1})),
        "job/status" => Ok(json!({"id": 1, "finished": false, "success": false})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "big.bin");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Running));
    let (x, y) = h.find("✕");
    h.click(x, y);
    assert_eq!(h.app.queue.jobs[0].state, JobState::Cancelling);
    assert_eq!(h.calls("job/stop").len(), 1);
}

#[test]
fn help_scroll_stops_at_the_end() {
    let mut h = standard();
    h.press(KeyCode::Char('?'));
    for _ in 0..20 {
        h.press(KeyCode::PageDown);
    }
    let max = h.app.hitmap.scroll_max;
    assert!(max > 0);
    assert_eq!(h.app.dialog, Some(Dialog::Help { scroll: max }));
    h.press(KeyCode::Up);
    assert_eq!(h.app.dialog, Some(Dialog::Help { scroll: max - 1 }));
}

#[test]
fn help_and_error_log_open_and_close() {
    let mut h = standard();
    h.press(KeyCode::Char('?'));
    assert!(h.screen.contains("Switch between the panes"), "{}", h.screen);
    h.press(KeyCode::Esc);
    assert_eq!(h.app.dialog, None);
    h.press(KeyCode::Char('E'));
    assert!(h.screen.contains("No errors."), "{}", h.screen);
}

impl App {
    fn has_pending_requests(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The request that lists the target for the job's check number `check`.
    fn job_check(&self, id: JobId, check: u64) -> ReqId {
        let found = self.pending.iter().find(
            |(_, p)| matches!(p, Pending::JobCheck { id: i, check: c } if (*i, *c) == (id, check)),
        );
        *found.expect("no such check").0
    }
}

// ----- regressions from review --------------------------------------------------

#[test]
fn double_click_on_copy_does_not_hit_the_conflict_dialog() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::F(5));
    let (x, y) = h.find("[ Copy ]");
    let t = Instant::now() + Duration::from_secs(5);
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x + 2, y, KeyModifiers::NONE, t);
    // The target is listed again; the conflict dialog appears 50 ms after the click.
    h.wait_until_at(Some(t + Duration::from_millis(50)), |a| a.dialog.is_some());
    assert!(matches!(h.app.dialog, Some(Dialog::Conflict { .. })));
    // The second click of the double click lands on whatever the new dialog shows there.
    for (bx, by) in h.app.hitmap.buttons.clone().iter().map(|r| (r.x, r.y)) {
        h.mouse_at(
            MouseEventKind::Down(MouseButton::Left),
            bx,
            by,
            KeyModifiers::NONE,
            t + Duration::from_millis(150),
        );
    }
    h.settle();
    assert!(matches!(h.app.dialog, Some(Dialog::Conflict { .. })), "a button fired too early");
    assert_eq!(h.calls("rse/copy").len(), 0);
}

/// The second Enter comes while the target is being listed: nothing is overwritten, and
/// the conflict question waits with Skip as its default.
#[test]
fn double_enter_on_confirm_skips_instead_of_overwriting() {
    let mut h = standard();
    select(&mut h, "a.pdf");
    h.press(KeyCode::F(5));
    let now = Instant::now();
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), now);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), now);
    h.wait_until(|a| a.dialog.is_some());
    assert!(matches!(h.app.dialog, Some(Dialog::Conflict { focus: 1, .. })));
    assert_eq!(h.calls("rse/copy").len(), 0);
    h.press(KeyCode::Enter);
    assert_eq!(h.app.status.as_deref(), Some("nothing to do: all items skipped"));
}

#[test]
fn late_target_check_does_not_replace_an_open_dialog() {
    let (backend, _) = fake_fs(
        &[("/home/sky", vec![file("b.txt", 1)]), ("nas:backup", vec![file("b.txt", 1)])],
        &[("nas:backup", Duration::from_millis(300))],
    );
    let mut h = Harness::new(backend, home(), nas());
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    h.app.panes[1].status = PaneStatus::Loading; // forces a fresh listing of the target
    select(&mut h, "b.txt");
    let now = Instant::now();
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE)), now);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)), now);
    h.app.handle(Event::Key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)), now);
    h.settle();
    assert!(matches!(h.app.dialog, Some(Dialog::Help { .. })));
    assert!(h.app.errors.front().is_some_and(|e| e.message.contains("copy not started")));
    assert_eq!(h.calls("rse/copy").len(), 0);
}

#[test]
fn moved_directory_source_is_removed() {
    let mut h = standard();
    select(&mut h, "projects");
    h.press(KeyCode::F(6));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    h.settle();
    assert_eq!(h.calls("operations/rmdir"), vec![json!({"fs": "/home/sky", "remote": "projects"})]);
}

#[test]
fn one_listing_per_pane_in_flight() {
    let (backend, _) = fake_fs(
        &[("/home/sky", vec![file("a", 1)]), ("nas:backup", vec![])],
        &[("/home/sky", Duration::from_millis(200))],
    );
    let mut h = Harness::new(backend, home(), nas());
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    let before = h.calls("operations/list").iter().filter(|c| c["fs"] == "/home/sky").count();
    let now = Instant::now();
    for _ in 0..5 {
        h.app.handle(Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)), now);
    }
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    let after = h.calls("operations/list").iter().filter(|c| c["fs"] == "/home/sky").count();
    // At most one listing runs at a time and the other requests collapse into one
    // follow-up (or, if the first was still queued, into that one).
    assert!((1..=2).contains(&(after - before)), "{} listings", after - before);
}

#[test]
fn drag_follows_the_entry_not_the_row() {
    let mut h = standard();
    let (x, y) = h.find("b.txt");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    // A reload adds an entry above b.txt before the pointer moves.
    h.app.panes[0].entries.push(Entry::file("aa.txt", 1));
    h.app.panes[0].rebuild(false);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), 50, 12, KeyModifiers::NONE, t);
    let Drag::Dragging { items, .. } = &h.app.drag else { panic!("not dragging") };
    assert_eq!(items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["b.txt"]);
}

#[test]
fn names_differing_only_in_case_conflict() {
    let (backend, _) = fake_fs(
        &[("/home/sky", vec![file("Report.pdf", 1)]), ("nas:backup", vec![file("report.pdf", 2)])],
        &[],
    );
    let mut h = Harness::new(backend, home(), nas());
    select(&mut h, "Report.pdf");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Conflict { conflicts, .. }) if conflicts[0].name == "report.pdf")
    );
    h.press(KeyCode::Enter); // Skip
    assert_eq!(h.calls("rse/copy").len(), 0);
}

#[test]
fn wheel_in_remote_picker_stops_at_the_last_choice() {
    let mut h = standard();
    h.press(KeyCode::Char('g'));
    // The cursor goes the way the content of a pane would: down on the turn that scrolls up.
    for _ in 0..10 {
        h.mouse_at(MouseEventKind::ScrollUp, 40, 12, KeyModifiers::NONE, Instant::now());
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.app.panes[0].loc, Location::new("s3:", ""));
}

// ----- terminal ------------------------------------------------------------------

/// The screen of the first running terminal as text.
fn term_text(h: &Harness) -> String {
    running(&h.app).map(|s| s.screen().contents()).unwrap_or_default()
}

/// Whether a line of the screen ends with `text`: a command's output, which can share its line
/// with a prompt the shell printed only after the command was typed.
fn ends_a_line(screen: &str, text: &str) -> bool {
    screen.lines().any(|line| line.trim_end().ends_with(text))
}

/// Handles events and ticks until `done` holds of the app (or panics after a minute, far
/// longer than a shell takes on the busiest machine).
fn tick_until(h: &mut Harness, what: &str, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(&h.app) {
        assert!(Instant::now() < deadline, "{what}:\n{}", term_text(h));
        h.app.handle(Event::Tick, Instant::now());
        h.settle();
        // The shell and the threads that read it need the processor too.
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first running terminal.
fn running(app: &App) -> Option<&crate::terminal::Session> {
    (0..2).find_map(|pane| running_in(app, pane))
}

fn running_in(app: &App, pane: PaneId) -> Option<&crate::terminal::Session> {
    match &app.terminals[pane] {
        Some(crate::app::Terminal { state: crate::app::TermState::Running(s), .. }) => Some(s),
        _ => None,
    }
}

fn type_in(h: &mut Harness, text: &str) {
    for c in text.chars() {
        let code = if c == '\r' { KeyCode::Enter } else { KeyCode::Char(c) };
        h.app.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), Instant::now());
    }
    h.settle();
}

/// Left alone, the pane and its terminal go their own ways; the box beside the refresh
/// button, there while the pane has a terminal, ties them together and lights up.
#[test]
fn the_pane_and_its_terminal_keep_together_only_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().to_string_lossy().into_owned();
    std::fs::create_dir(tmp.path().join("sub")).unwrap();
    let (backend, _) =
        fake_fs(&[("srv:", vec![dir("sub")]), ("srv:sub", vec![]), ("/home/sky", vec![])], &[]);
    let shell = crate::terminal::ShellTarget {
        open: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        run: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        root: root.clone(),
        env: [("SHELL", "/bin/sh"), ("HOME", root.as_str()), ("PS1", "$ ")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec(),
    };
    let mut h = Harness::with_shell(backend, Location::new("srv:", ""), home(), shell);
    assert!(h.app.hitmap.panes[0].sync.is_empty(), "no box without a terminal");
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    tick_until(&mut h, "shell shown", |a| running(a).is_some_and(crate::terminal::Session::shown));
    let wait = |h: &mut Harness| {
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(150));
            h.app.handle(Event::Tick, Instant::now());
            h.settle();
        }
    };

    // The shell moves: the pane stays.
    type_in(&mut h, "cd sub; echo there\r");
    tick_until(&mut h, "printed", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), "there"))
    });
    wait(&mut h);
    assert_eq!(h.app.panes[0].loc.path, "");
    // The pane moves: the shell is sent nowhere.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    h.press(KeyCode::Enter);
    h.press(KeyCode::Backspace);
    wait(&mut h);
    assert_eq!(h.app.panes[0].loc.path, "");
    assert!(!term_text(&h).contains("cd '"), "{}", term_text(&h));

    // The box: lit, and the terminal comes to where the pane is. The keys stay where
    // they are.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    let sync = h.app.hitmap.panes[0].sync;
    assert!(!h.cell_modifiers(sync.x + 2, sync.y + 1).contains(ratatui::style::Modifier::REVERSED));
    h.click(sync.x + 2, sync.y + 1);
    assert_eq!(h.app.focus, Focus::Terminal);
    assert!(h.app.term_sync[0] && !h.app.term_sync[1]);
    assert!(h.cell_modifiers(sync.x + 2, sync.y + 1).contains(ratatui::style::Modifier::REVERSED));
    tick_until(&mut h, "cd typed", |a| {
        running(a).is_some_and(|s| s.screen().contents().contains(&format!("cd '{root}'")))
    });
    // From now on a `cd` in the shell takes the pane along.
    wait(&mut h);
    type_in(&mut h, "cd sub\r");
    tick_until(&mut h, "the pane in sub", |a| a.panes[0].loc.path == "sub");

    // The key puts it out again.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    h.press_mod(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert!(!h.app.term_sync[0]);
    assert!(!h.cell_modifiers(sync.x + 2, sync.y + 1).contains(ratatui::style::Modifier::REVERSED));
    h.press(KeyCode::Backspace);
    wait(&mut h);
    assert_eq!(h.app.panes[0].loc.path, "");
    assert_eq!(term_text(&h).matches("cd '").count(), 1, "{}", term_text(&h));
}

/// A shell where the pane is, which follows the pane once nothing runs in it. sh with a
/// known setup stands in for ssh to a server.
#[test]
fn the_terminal_opens_in_the_pane_directory_and_follows_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy().into_owned();
    std::fs::create_dir(tmp.path().join("sub dir")).unwrap();
    let (backend, _) = fake_fs(
        &[("srv:", vec![dir("sub dir")]), ("srv:sub dir", vec![]), ("/home/sky", vec![])],
        &[],
    );
    let shell = crate::terminal::ShellTarget {
        open: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        run: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        root: root.clone(),
        env: [("SHELL", "/bin/sh"), ("HOME", root.as_str()), ("PS1", "$ ")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec(),
    };
    let mut h = Harness::with_shell(backend, Location::new("srv:", ""), home(), shell);

    h.press_mod(KeyCode::Char('s'), KeyModifiers::CONTROL);
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert_eq!(h.app.focus, Focus::Terminal);
    tick_until(&mut h, "shell shown", |a| running(a).is_some_and(crate::terminal::Session::shown));
    type_in(&mut h, "pwd\r");
    tick_until(&mut h, "in the pane's directory", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), &root))
    });
    assert!(h.screen.contains("Terminal"), "{}", h.screen);

    // Back to the panes, into "sub dir": the shell follows.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert_eq!(h.app.focus, Focus::Panes);
    h.press(KeyCode::Enter);
    let sub = format!("{root}/sub dir");
    tick_until(&mut h, "cd typed", |a| {
        running(a).is_some_and(|s| s.screen().contents().contains("cd '"))
    });
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    type_in(&mut h, "pwd\r");
    tick_until(&mut h, "in sub dir", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), &sub))
    });

    // While a command runs, the `cd` waits for it.
    type_in(&mut h, "sleep 2\r");
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    h.press(KeyCode::Backspace);
    for _ in 0..3 {
        h.app.handle(Event::Tick, Instant::now());
        h.settle();
    }
    assert!(!term_text(&h).contains(&format!("cd '{root}'")), "{}", term_text(&h));
    tick_until(&mut h, "cd after the command", |a| {
        running(a).is_some_and(|s| s.screen().contents().contains(&format!("cd '{root}'")))
    });

    // `exit` closes it.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    type_in(&mut h, "exit\r");
    tick_until(&mut h, "closed", |a| a.terminals.iter().all(Option::is_none));
    assert_eq!(h.app.focus, Focus::Panes);
}

/// A `cd` typed into the terminal takes the pane along, once the shell is back at its
/// prompt; the pane's own moves still take the shell along.
#[test]
fn the_pane_follows_the_terminal_to_where_its_shell_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().to_string_lossy().into_owned();
    std::fs::create_dir_all(tmp.path().join("sub dir/deeper")).unwrap();
    let (backend, _) = fake_fs(
        &[
            ("srv:", vec![dir("sub dir")]),
            ("srv:sub dir", vec![dir("deeper")]),
            ("srv:sub dir/deeper", vec![]),
            ("/home/sky", vec![]),
        ],
        &[],
    );
    let shell = crate::terminal::ShellTarget {
        open: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        run: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        root: root.clone(),
        env: [("SHELL", "/bin/sh"), ("HOME", root.as_str()), ("PS1", "$ ")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec(),
    };
    let mut h = Harness::with_shell(backend, Location::new("srv:", ""), home(), shell);
    h.press_mod(KeyCode::Char('s'), KeyModifiers::CONTROL);
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    tick_until(&mut h, "shell shown", |a| running(a).is_some_and(crate::terminal::Session::shown));
    // Where the shell starts is only taken note of.
    type_in(&mut h, "true\r");
    tick_until(&mut h, "the shell's directory known", |a| {
        running(a).is_some_and(crate::terminal::Session::placed)
    });
    assert_eq!(h.app.panes[0].loc.path, "");

    type_in(&mut h, "cd 'sub dir/deeper'\r");
    tick_until(&mut h, "the pane in deeper", |a| a.panes[0].loc.path == "sub dir/deeper");
    assert_eq!(h.app.focus, Focus::Terminal, "the keys stay with the terminal");
    // Not while a program runs in the shell, whatever it prints: once it is done.
    type_in(&mut h, "cd ..; echo moved; sleep 1\r");
    tick_until(&mut h, "printed", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), "moved"))
    });
    assert_eq!(h.app.panes[0].loc.path, "sub dir/deeper");
    tick_until(&mut h, "the pane in sub dir", |a| a.panes[0].loc.path == "sub dir");
    // The shell was not sent back: no `cd` of rse's was typed for a move of its own.
    assert!(!term_text(&h).contains("cd '/"), "{}", term_text(&h));

    // The pane's own move still takes the shell along, and is not taken for the shell's.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    h.press(KeyCode::Backspace);
    assert_eq!(h.app.panes[0].loc.path, "");
    tick_until(&mut h, "cd typed", |a| {
        running(a).is_some_and(|s| s.screen().contents().contains(&format!("cd '{root}'")))
    });
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(150));
        h.app.handle(Event::Tick, Instant::now());
        h.settle();
    }
    assert_eq!(h.app.panes[0].loc.path, "");
    // Outside the root the pane has nowhere to go: it stays.
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    type_in(&mut h, "cd /; echo out\r");
    tick_until(&mut h, "printed", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), "out"))
    });
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(150));
        h.app.handle(Event::Tick, Instant::now());
        h.settle();
    }
    assert_eq!(h.app.panes[0].loc.path, "");
}

/// On the local disk the terminal is the user's own shell, in the pane's directory.
#[test]
fn the_terminal_opens_on_the_local_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().to_string_lossy().into_owned();
    let local = Location::new("/", path.trim_start_matches('/'));
    let (backend, _) = fake_fs(&[(path.as_str(), vec![]), ("nas:backup", vec![])], &[]);
    let mut h = Harness::new(backend, local, nas());
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    tick_until(&mut h, "shell shown", |a| running(a).is_some_and(crate::terminal::Session::shown));
    type_in(&mut h, "pwd\r");
    tick_until(&mut h, "in the pane's directory", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), &path))
    });
    // "Ctrl+C" reaches the command running in it, not rse.
    type_in(&mut h, "sleep 30\r");
    h.press_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.app.quit, QuitState::Running);
    // Typed before the shell is back, the command is echoed beside "^C" and its output shares a
    // line with the prompt: the line that ends in the output is not the one typed.
    type_in(&mut h, "echo stopped; true\r");
    tick_until(&mut h, "sleep interrupted", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), "stopped"))
    });
    type_in(&mut h, "exit\r");
    tick_until(&mut h, "closed", |a| a.terminals.iter().all(Option::is_none));
}

/// Each pane has a terminal of its own under it, half the width; a swap takes them along.
#[test]
fn each_pane_has_its_own_terminal_under_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy().into_owned();
    let local = Location::new("/", root.trim_start_matches('/'));
    let (backend, _) = fake_fs(&[(root.as_str(), vec![])], &[]);
    let shell = crate::terminal::ShellTarget {
        open: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        run: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        root: "/".to_owned(),
        env: [("SHELL", "/bin/sh"), ("HOME", root.as_str()), ("PS1", "$ ")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec(),
    };
    let mut h = Harness::with_shell(backend, local.clone(), local, shell);
    let ctrl_o = |h: &mut Harness| h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);

    // The left pane's terminal: under the left pane only, which alone gets shorter.
    ctrl_o(&mut h);
    tick_until(&mut h, "left shell", |a| running_in(a, 0).is_some());
    h.settle();
    let map = &h.app.hitmap;
    assert_eq!((map.terminal[0].x, map.terminal[0].width), (0, 50));
    assert!(map.terminal[1].is_empty());
    assert_eq!(map.panes[0].frame.bottom(), map.terminal[0].y);
    assert!(map.panes[1].frame.bottom() > map.terminal[0].y);

    // Back to the panes, to the right one: its own terminal, beside the first.
    let whole = h.app.hitmap.terminal[0].height;
    ctrl_o(&mut h);
    assert_eq!(h.app.hitmap.terminal[0].height, 7);
    ctrl_o(&mut h);
    assert_eq!(h.app.hitmap.terminal[0].height, whole);
    ctrl_o(&mut h);
    h.press(KeyCode::Tab);
    ctrl_o(&mut h);
    assert_eq!((h.app.focus, h.app.active), (Focus::Terminal, 1));
    tick_until(&mut h, "right shell", |a| running_in(a, 1).is_some());
    h.settle();
    let map = &h.app.hitmap;
    assert_eq!((map.terminal[1].x, map.terminal[1].width), (50, 50));
    // The left one, without the keys, folds to five lines of its screen, whose shell keeps
    // the full size; the right one, with them, is whole.
    assert_eq!(map.terminal[0].height, 7);
    assert!(map.terminal[1].height > 7);
    assert_eq!(map.terminal[0].bottom(), map.terminal[1].bottom());
    assert_eq!(map.terminal_screen[0].height, map.terminal[1].height - 2);
    assert_eq!(map.panes[0].frame.bottom(), map.terminal[0].y);
    let right = running_in(&h.app, 1).map(|s| s.id);

    // A swap takes each terminal to the other side with its pane.
    ctrl_o(&mut h);
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(running_in(&h.app, 0).map(|s| s.id), right);
    assert!(running_in(&h.app, 1).is_some());

    // A click on a terminal gives it the keys and makes its pane the active one.
    h.press(KeyCode::Tab);
    let t = h.app.hitmap.terminal[0];
    h.click(t.x + 2, t.y + 2);
    assert_eq!((h.app.focus, h.app.active), (Focus::Terminal, 0));
}

/// `--no-terminal`: no terminal opens, and the server is not even asked how to reach it.
#[test]
fn a_terminal_turned_off_never_opens() {
    let mut h = standard();
    h.app.terminal_allowed = false;
    h.press(KeyCode::Tab);
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert!(h.app.terminals.iter().all(Option::is_none));
    assert_eq!(h.app.focus, Focus::Panes);
    assert!(h.screen.contains("turned off"), "{}", h.screen);
}

/// Many entries in a pane, all with `file` in their names.
fn crowded() -> Harness {
    let files: Vec<Value> = (0..40).map(|i| file(&format!("file-{i:02}.txt"), 1)).collect();
    let (backend, _) = fake_fs(&[("/home/sky", files), ("nas:backup", vec![])], &[]);
    Harness::new(backend, home(), nas())
}

/// The filter being typed has the pane's own last row, so no entry is hidden under it, and
/// the entries still scroll by page and by wheel.
#[test]
fn the_filter_has_a_row_of_its_own_and_the_entries_still_scroll() {
    let mut h = crowded();
    let list = h.app.hitmap.panes[0].list;
    let footer = h.app.hitmap.panes[0].footer;
    assert_eq!(footer.y, list.y + list.height, "the line comes after the entries");
    h.press(KeyCode::Char('/'));
    h.type_text("file");
    let row = h.screen.lines().nth(usize::from(footer.y)).unwrap_or_default().to_owned();
    assert!(row.starts_with("│/file"), "{row}");
    let above = h.screen.lines().nth(usize::from(footer.y - 1)).unwrap_or_default().to_owned();
    assert!(above.contains("file-"), "the last entry row shows an entry: {above}");
    h.press(KeyCode::PageDown);
    assert!(h.app.panes[0].cursor > 1);
    h.press(KeyCode::End);
    assert_eq!(cursor_name(&h, 0), "file-39.txt");
    h.press(KeyCode::Home);
    let (x, y) = (list.x + 2, list.y + 1);
    h.mouse_at(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE, Instant::now());
    assert!(h.app.panes[0].offset > 0, "the wheel scrolls under the filter");
    assert_eq!(h.app.dialog, Some(Dialog::Filter));
    // Kept, the filter stays on that line, with the whole name of the entry under the cursor.
    h.press(KeyCode::Enter);
    h.press(KeyCode::End);
    let row = h.screen.lines().nth(usize::from(footer.y)).unwrap_or_default().to_owned();
    assert!(row.contains("/file") && row.contains("file-39.txt"), "{row}");
}

/// The engine of copies between the panes is shown in reverse video, apart from the hints.
#[test]
fn the_engine_stands_out() {
    let mut h = standard();
    h.render();
    let (x, y) = h.find(" rclone");
    for x in x..x + 8 {
        assert!(h.cell_modifiers(x, y).contains(ratatui::style::Modifier::REVERSED), "{x}");
    }
}

/// Whether the engine's name is in reverse video now, and after each of `ticks` ticks.
fn engine_reversed(h: &mut Harness, name: &str, ticks: usize) -> Vec<bool> {
    let mut seen = Vec::new();
    for i in 0..=ticks {
        if i > 0 {
            h.app.handle(Event::Tick, Instant::now());
        }
        h.render();
        let (x, y) = h.find(&format!(" {name}"));
        seen.push(h.cell_modifiers(x + 1, y).contains(ratatui::style::Modifier::REVERSED));
    }
    seen
}

/// Another engine than before flashes three times; the first one known, and the same one
/// found again, do not.
#[test]
fn a_changed_engine_flashes_three_times() {
    let mut h = standard();
    let endpoints = ("/".to_owned(), "nas:".to_owned());
    let found = |engine| Event::Engine { endpoints: endpoints.clone(), engine };
    assert_eq!(engine_reversed(&mut h, "rclone", 3), [true; 4]);
    h.app.handle(found(Engine::Rclone), Instant::now());
    assert_eq!(engine_reversed(&mut h, "rclone", 3), [true; 4]);
    // Not known for a while, as when a server is tried again.
    h.app.engines.clear();
    h.app.handle(Event::Tick, Instant::now());
    h.app.handle(found(Engine::Rsync), Instant::now());
    let flashes = [true, false, true, false, true, false, true, true];
    assert_eq!(engine_reversed(&mut h, "rsync", 7), flashes);
}

#[test]
fn the_hidden_cursor_waits_at_the_bottom_row_for_an_input_method() {
    let mut h = standard();
    let (shown, at) = h.draw_and_park();
    assert!(!shown);
    assert_eq!((at.x, at.y), (0, 23)); // 80 by 24: the start of the last row
    // A message there keeps its place: the cursor waits after it, below the key hints.
    h.app.status = Some("nothing selected".to_owned());
    let (_, at) = h.draw_and_park();
    assert_eq!((at.x, at.y), (18, 23));
    assert!(h.render().lines().nth(23).is_some_and(|l| l.starts_with(" nothing selected")));
    h.app.status = None;
    // Typing in the address bar shows the cursor there, and it stays there.
    h.press(KeyCode::Char(':'));
    let (shown, at) = h.draw_and_park();
    assert!(shown);
    assert!(at.y < 23, "{at:?}");
}

// ----- a server that cannot be reached -----------------------------------------------

/// /home/sky on the left; `fs` on the right, none of whose servers answers but `up`'s, at
/// `/srv`. `ws` is an sftp remote at `me@ws1`, `nas` an smb one.
fn unreachable(fs: &str, up: &'static str) -> Harness {
    let backend = FakeBackend::new(move |method, input| match method {
        "operations/list" => match input["fs"].as_str().unwrap_or_default() {
            "/home/sky" => Ok(json!({ "list": [] })),
            fs if fs == format!("{up}/srv") => Ok(json!({ "list": [file("found", 1)] })),
            fs if fs.starts_with(up) => Err(RpcError::new(404, "directory not found")),
            _ => Err(RpcError::new(500, "dial tcp: lookup ws1: no such host")),
        },
        "config/get" => Ok(match input["name"].as_str() {
            Some("ws") => json!({"type": "sftp", "host": "ws1", "user": "me"}),
            Some("s3") => json!({"type": "s3"}),
            _ => json!({}),
        }),
        "core/obscure" => Ok(json!({"obscured": "OB"})),
        _ => Ok(json!({})),
    });
    let mut h = Harness::new(
        Arc::new(backend),
        home(),
        Location::parse(fs, std::path::Path::new("/"), std::path::Path::new("/")).unwrap(),
    );
    h.wait_until(|a| matches!(a.panes[1].status, PaneStatus::Error(_)));
    h.settle();
    h.press(KeyCode::Tab);
    h
}

fn edits_host(h: &Harness) -> Option<&str> {
    match &h.app.dialog {
        Some(Dialog::Input { purpose: InputPurpose::Host, text, .. }) => Some(text),
        _ => None,
    }
}

#[test]
fn the_host_of_a_server_not_reached_is_changed_under_the_error() {
    let mut h = unreachable("ws:/srv", "ws,host=ws2:");
    assert!(h.screen.contains("lookup ws1"), "{}", h.screen);
    assert!(h.screen.contains("[Enter] Host") && h.screen.contains("│ me@ws1 "), "{}", h.screen);
    // Not typed into until asked for: the keys stay the pane's.
    assert!(h.app.dialog.is_none());
    h.press(KeyCode::Enter);
    assert_eq!(edits_host(&h), Some("me@ws1"));
    assert!(h.draw_and_park().0, "the text cursor is shown");
    h.press(KeyCode::Backspace);
    h.type_text("2");
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[1].loc, Location::new("ws,host=ws2:", "/srv"));
    assert_eq!(names(&h, 1), ["..", "found"]);
    assert!(h.app.dialog.is_none() && !h.screen.contains("Host"), "{}", h.screen);
}

#[test]
fn a_server_by_address_changes_its_host_with_the_mouse() {
    let mut h = unreachable("me@ws1:/srv", ":sftp,host=ws2,user=me:");
    let (x, y) = h.find("│ me@ws1 ");
    h.click(x + 3, y);
    assert_eq!(edits_host(&h), Some("me@ws1"));
    // What is no host is said, and stays to be corrected.
    h.type_text("/x");
    h.press(KeyCode::Enter);
    assert!(h.screen.contains("only a host goes here"), "{}", h.screen);
    assert_eq!(edits_host(&h), Some("me@ws1/x"));
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("me@ws2");
    let button = h.app.hitmap.panes[1].host_button;
    assert_eq!(h.symbol(button.x + 2, button.y + 1), ">");
    h.click(button.x + 2, button.y + 1);
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[1].loc.to_string(), "sftp://me@ws2/srv");
}

#[test]
fn an_unchanged_host_is_tried_again_and_a_click_elsewhere_cancels() {
    let mut h = unreachable("ws:/srv", "ws,host=ws2:");
    let listed = |h: &Harness| h.calls("operations/list").len();
    let before = listed(&h);
    h.press(KeyCode::Enter);
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.panes[1].status, PaneStatus::Error(_)));
    assert_eq!((listed(&h), h.app.panes[1].loc.fs.as_str()), (before + 1, "ws:"));
    let button = h.app.hitmap.panes[1].host_button;
    assert_eq!(h.symbol(button.x + 2, button.y + 1), "↻");
    h.click(button.x + 2, button.y + 1);
    h.wait_until(|a| matches!(a.panes[1].status, PaneStatus::Error(_)));
    assert_eq!(listed(&h), before + 2);
    h.press(KeyCode::Enter);
    assert!(edits_host(&h).is_some());
    let list = h.app.hitmap.panes[0].list;
    h.click(list.x + 1, list.y + 3);
    assert!(h.app.dialog.is_none());
}

/// A directory that is not there, or not to be read, says nothing against the host, and a
/// remote without one has none to change.
#[test]
fn only_a_server_not_reached_shows_its_host() {
    for (fs, up) in [("ws:/gone", "ws:"), ("s3:bucket", "none:")] {
        let mut h = unreachable(fs, up);
        assert!(!h.screen.contains("Host"), "{fs}: {}", h.screen);
        h.press(KeyCode::Enter);
        assert!(h.app.dialog.is_none(), "{fs}");
    }
    let about = |m: &str| is_about_directory(&RpcError::new(500, m));
    assert!(about("error in ListJSON: permission denied") && about("is a file not a directory"));
    assert!(!about("me@box: Permission denied (publickey,password)."));
    assert!(!about("NewFs: couldn't connect SSH: ssh: handshake failed"));
}

/// The engine found while the server could not be reached is forgotten once it is tried
/// again, and asked for anew.
#[test]
fn trying_again_chooses_the_engine_anew() {
    let mut h = unreachable("ws:/srv", "ws,host=ws2:");
    let ws = pair("/".to_owned(), "ws:".to_owned());
    h.wait_until(|a| a.pane_engine().is_some());
    h.app.engines.insert(ws.clone(), Engine::Sftp);
    h.app.handle(
        Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
        Instant::now(),
    );
    assert_eq!(h.app.engines.get(&ws), None);
    h.wait_until(|a| a.pane_engine() == Some(Engine::Rclone));
}

/// The error gives way to the host in a low pane, and the host to the error in one too low
/// for both.
#[test]
fn the_host_fits_into_what_the_pane_has() {
    let h = unreachable("ws:/srv", "ws,host=ws2:");
    let mut app = h.app;
    for height in 5..24 {
        let area = ratatui::layout::Rect::new(0, 0, 80, height);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let (map, _) = crate::ui::draw_buffer(&mut buf, area, &app);
        let p = map.panes[1].clone();
        assert!(p.host.is_empty() || p.host.y > p.list.y, "{height}: an error line is left");
        assert!(p.host.is_empty() || p.host.union(p.list) == p.list, "{height}: inside the rows");
        app.set_hitmap(map);
    }
    assert!(!app.hitmap.panes[1].host.is_empty());
    app.into_exec().shutdown();
}

// ----- the message line and refreshes -----------------------------------------------

#[test]
fn messages_go_after_a_while() {
    let mut h = standard();
    let t = Instant::now();
    let after = |s| t + Duration::from_secs(s);
    h.app.say("nothing selected".to_owned());
    h.app.handle(Event::Tick, t);
    h.app.handle(Event::Tick, after(4));
    assert!(h.app.status.is_some());
    h.app.handle(Event::Tick, after(5));
    assert_eq!(h.app.status, None);
    // A failure, logged too, stays longer.
    h.app.fail("cannot create x".to_owned());
    h.app.handle(Event::Tick, t);
    h.app.handle(Event::Tick, after(9));
    assert!(h.app.status.is_some());
    h.app.handle(Event::Tick, after(10));
    assert_eq!(h.app.status, None);
    // Work under way stays until it ends.
    h.app.show(tr!("checking-target"), Life::Lasting);
    h.app.handle(Event::Tick, t);
    h.app.handle(Event::Tick, after(60));
    assert!(h.app.status.is_some());
}

#[test]
fn a_batch_that_ends_at_once_says_how_it_went() {
    let mut h = standard();
    select(&mut h, "b.txt");
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.first().is_some_and(|j| j.state == JobState::Done));
    assert_eq!(h.app.status.as_deref(), Some("copy 1 item queued"));
    let t = Instant::now();
    h.app.handle(Event::Tick, t);
    assert_eq!(h.app.status.as_deref(), Some("copy 1 item done"));
    h.app.handle(Event::Tick, t + Duration::from_secs(5));
    assert_eq!(h.app.status, None);
}

#[test]
fn a_batch_with_failures_says_where_to_look() {
    let backend = Arc::new(FakeBackend::new(|m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => Ok(json!({"list": []})),
        "operations/list" => Ok(json!({"list": [file("a", 1), file("b", 1)]})),
        "job/status" => Ok(json!({
            "id": input["jobid"], "finished": true, "success": false, "error": "disk full"
        })),
        _ if input.get("_async").is_some() => Ok(json!({"jobid": 1})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs.len() == 2 && a.queue.jobs.iter().all(|j| j.state.is_finished()));
    h.app.handle(Event::Tick, Instant::now());
    let key = crate::keymap::quoted(h.app.keymap.label(Action::ErrorLog));
    let expected = format!("copy: 2 of 2 failed; {key} shows why");
    assert_eq!(h.app.status.as_deref(), Some(expected.as_str()));
}

/// A batch still under way when its message's time is up leaves the line empty, and its
/// end later says nothing there: the transfers window shows it.
#[test]
fn a_batch_still_running_is_not_announced_later() {
    let (mut h, release) = hanging_checks(&["a"]);
    let t = Instant::now();
    h.app.handle(Event::Tick, t);
    assert_eq!(h.app.status.as_deref(), Some("copy 1 item queued"));
    h.app.handle(Event::Tick, t + Duration::from_secs(5));
    assert_eq!(h.app.status, None);
    release.store(true, Ordering::SeqCst);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    h.app.handle(Event::Tick, t + Duration::from_secs(6));
    assert_eq!(h.app.status, None);
}

#[test]
fn a_refresh_says_when_and_what_changed() {
    let (backend, tree) = fake_fs(
        &[("/home/sky", vec![file("a", 1), file("b", 1), file("c", 1)]), ("nas:backup", vec![])],
        &[],
    );
    let mut h = Harness::new(backend, home(), nas());
    tree.lock()
        .unwrap()
        .insert("/home/sky".into(), vec![file("a", 1), file("b", 2), file("d", 1), file(".e", 1)]);
    let ctrl_r = || Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    h.app.handle(ctrl_r(), Instant::now());
    assert_eq!(h.app.panes[0].refresh, Some(Refresh::Running));
    assert!(h.render().contains(" refreshing…"), "{}", h.screen);
    h.wait_until(|a| matches!(a.panes[0].refresh, Some(Refresh::Done { .. })));
    // The hidden .e is not counted.
    let Some(Refresh::Done { added, removed, changed, .. }) = h.app.panes[0].refresh else {
        unreachable!()
    };
    assert_eq!((added, removed, changed), (1, 1, 1));
    assert!(h.screen.contains("refreshed at "), "{}", h.screen);
    // Gone after a while, and the row shows the current entry again.
    let t = Instant::now();
    h.app.handle(Event::Tick, t);
    h.app.handle(Event::Tick, t + Duration::from_secs(3));
    assert_eq!(h.app.panes[0].refresh, None);
    assert!(!h.render().contains("refreshed at "), "{}", h.screen);
    // Nothing changed: it says so. Moving the cursor ends it at once.
    h.press_mod(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.wait_until(|a| matches!(a.panes[0].refresh, Some(Refresh::Done { .. })));
    assert!(h.screen.contains(" · no change"), "{}", h.screen);
    h.press(KeyCode::Down);
    assert!(!h.screen.contains("no change"), "{}", h.screen);
}

/// Listings rse makes itself, such as after a job, say nothing under the list.
#[test]
fn only_a_refresh_asked_for_is_shown() {
    let mut h = standard();
    h.app.reload(0);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].refresh, None);
}

/// The settings of a file of the test's own, with `env` as the environment.
fn with_settings(h: &mut Harness, file: &std::path::Path, env: &[(&'static str, &'static str)]) {
    let env = env.to_vec();
    h.app.settings = crate::settings::Source {
        file: Some(file.to_path_buf()),
        overrides: Vec::new(),
        environment: layeredcfg::Environment::new(move |name| {
            env.iter().find(|(k, _)| name == *k).map(|(_, v)| (*v).into())
        }),
    };
}

fn settings_page(h: &Harness) -> &SettingsPage {
    match &h.app.dialog {
        Some(Dialog::Settings(page)) => page,
        other => panic!("no settings page: {other:?}"),
    }
}

/// Puts the settings page's cursor on `key`.
fn to_setting(h: &mut Harness, key: &str) {
    let Some(Dialog::Settings(page)) = &mut h.app.dialog else { panic!("no settings page") };
    page.cursor = page.rows.iter().position(|r| r.key == key).unwrap_or_else(|| panic!("{key}"));
    h.render();
}

#[test]
fn the_settings_page_writes_a_change_to_the_file_and_it_holds_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# mine\n[ui]\nmouse = true  # the mouse\n").unwrap();
    let mut h = standard();
    with_settings(&mut h, &path, &[]);
    assert!(!names(&h, 0).contains(&".bashrc".to_owned()));
    h.press(KeyCode::F(4));
    assert_eq!(settings_page(&h).cursor, 0);
    h.press(KeyCode::Down);
    h.press(KeyCode::Up);
    assert_eq!(settings_page(&h).rows[0].key, "rclone.config");
    // "Enter" opens the list of the setting's values, the cursor on the one it has, joined
    // to the setting's row: the arrows beside the value give way to one pointing down.
    to_setting(&mut h, "ui.show_hidden");
    assert!(h.render().contains("show_hidden              ◂ Off ▸  false"), "{}", h.render());
    h.press(KeyCode::Enter);
    assert_eq!(settings_page(&h).menu, Some(1));
    let screen = h.render().to_owned();
    assert!(screen.contains("show_hidden           ╭  ▾  Off  false ╮"), "{screen}");
    assert!(
        screen.contains("│ ( ) On   true  │") && screen.contains("│ (*) Off  false │"),
        "{screen}"
    );
    // The page's cursor stays where it is while the list is open; "Esc" closes the list.
    h.press(KeyCode::Down);
    assert_eq!(settings_page(&h).menu, Some(1));
    h.press(KeyCode::Esc);
    assert_eq!(settings_page(&h).menu, None);
    assert_eq!(settings_page(&h).rows[settings_page(&h).cursor].key, "ui.show_hidden");
    assert!(!path.exists() || !std::fs::read_to_string(&path).unwrap().contains("hidden"));
    h.press(KeyCode::Enter);
    h.press(KeyCode::Up);
    h.press(KeyCode::Enter);
    assert_eq!(settings_page(&h).menu, None);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# mine\n[ui]\nmouse = true  # the mouse\nshow_hidden = true\n"
    );
    assert!(h.app.show_hidden && names(&h, 0).contains(&".bashrc".to_owned()));
    assert_eq!(h.app.status.as_deref(), Some("Saved `ui.show_hidden`"));
    assert!(h.render().contains("show_hidden              ◂ On ▸  true"), "{}", h.render());
    // One of a few values: Right goes on, Left back.
    to_setting(&mut h, "ui.drop_action");
    h.press(KeyCode::Right);
    assert_eq!(h.app.ui.drop_action, DropAction::Copy);
    h.press(KeyCode::Left);
    assert_eq!(h.app.ui.drop_action, DropAction::Ask);
    // "Del" takes the setting out of the file, for its default.
    to_setting(&mut h, "ui.show_hidden");
    h.press(KeyCode::Delete);
    assert!(!h.app.show_hidden);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text, "# mine\n[ui]\nmouse = true  # the mouse\ndrop_action = \"ask\"\n");
    // A setting read at the start says so.
    to_setting(&mut h, "rclone.transfers");
    h.press(KeyCode::Enter);
    h.press_mod(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.type_text("8");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.app.status.as_deref(),
        Some("Saved `rclone.transfers`: it holds from the next start of rse")
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.app.dialog, None);
}

#[test]
fn a_typed_value_that_is_none_of_its_setting_stays_to_be_corrected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rse/config.toml");
    let mut h = standard();
    with_settings(&mut h, &path, &[]);
    h.press(KeyCode::F(4));
    to_setting(&mut h, "jobs.max_concurrent");
    h.press(KeyCode::Enter);
    assert_eq!(settings_page(&h).edit, Some(("2".to_owned(), 1)));
    h.press(KeyCode::Backspace);
    h.type_text("0");
    h.press(KeyCode::Enter);
    assert!(settings_page(&h).edit.is_some());
    let status = h.app.status.clone().unwrap_or_default();
    assert!(status.starts_with("Not saved: ") && status.contains("at least 1"), "{status}");
    assert!(!path.exists());
    h.press(KeyCode::Backspace);
    h.type_text("x");
    h.press(KeyCode::Enter);
    assert_eq!(h.app.status.as_deref(), Some("Not saved: \"x\" is not a number"));
    h.press(KeyCode::Backspace);
    h.type_text("3");
    h.press(KeyCode::Enter);
    assert_eq!(settings_page(&h).edit, None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[jobs]\nmax_concurrent = 3\n");
    // "Esc" leaves a value as it was.
    h.press(KeyCode::Enter);
    h.type_text("9");
    h.press(KeyCode::Esc);
    assert_eq!(settings_page(&h).edit, None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[jobs]\nmax_concurrent = 3\n");
}

#[test]
fn keys_changed_on_the_settings_page_work_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut h = standard();
    with_settings(&mut h, &path, &[]);
    h.press(KeyCode::F(4));
    to_setting(&mut h, "keys.help");
    h.press(KeyCode::Enter);
    h.type_text(" F1");
    h.press(KeyCode::Enter);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[keys]\nhelp = [\"?\", \"F1\"]\n");
    // A key another action has is refused.
    h.press(KeyCode::Enter);
    h.type_text(" F5");
    h.press(KeyCode::Enter);
    assert!(h.app.status.as_deref().is_some_and(|s| s.contains("bound to both")));
    h.press(KeyCode::Esc);
    // The settings key closes the page too.
    h.press(KeyCode::F(4));
    assert_eq!(h.app.dialog, None);
    h.press(KeyCode::F(1));
    assert_eq!(h.app.dialog, Some(Dialog::Help { scroll: 0 }));
}

#[test]
fn the_settings_page_shows_what_the_environment_sets_and_takes_clicks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut h = standard();
    with_settings(&mut h, &path, &[("RSE_UI_MOUSE", "false")]);
    h.press(KeyCode::F(4));
    to_setting(&mut h, "ui.mouse");
    let screen = h.render().to_owned();
    assert!(screen.contains("mouse                    ◂ On ▸  → Off"), "{screen}");
    assert!(screen.contains("for this run Off, from the environment variable `RSE_UI_MOUSE`"));
    // The file's value changes; this run keeps the environment's. "Space" takes the next
    // value without the list.
    h.press(KeyCode::Char(' '));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[ui]\nmouse = false\n");
    h.press(KeyCode::Char(' '));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[ui]\nmouse = true\n");
    assert!(!h.app.ui.mouse);
    // A click on a setting goes to it and opens its list, a click on a choice takes it.
    let (x, y) = h.find("show_hidden");
    h.click(x, y);
    assert_eq!(settings_page(&h).rows[settings_page(&h).cursor].key, "ui.show_hidden");
    assert_eq!(settings_page(&h).menu, Some(1));
    assert!(!h.app.show_hidden);
    let (on_x, on_y) = h.find("( ) On");
    h.click(on_x, on_y);
    assert!(h.app.show_hidden && settings_page(&h).menu.is_none());
    // The arrows beside the value take the one before and the next, without the list.
    let arrow = x + 25;
    assert_eq!(h.find("show_hidden              ◂ On ▸"), (x, y));
    h.click(arrow, y);
    assert!(!h.app.show_hidden && settings_page(&h).menu.is_none());
    h.click(arrow + 6, y);
    assert!(h.app.show_hidden);
    // A click beside an open list closes the list alone, also one outside the page.
    h.press(KeyCode::Enter);
    h.click(0, 0);
    assert!(settings_page(&h).menu.is_none());
    h.click(x, y);
    h.click(x, y + 6);
    assert!(settings_page(&h).menu.is_none());
    assert_eq!(settings_page(&h).rows[settings_page(&h).cursor].key, "ui.show_hidden");
    // The wheel moves the cursor with the content; a click outside closes the page.
    h.mouse_at(MouseEventKind::ScrollUp, x, y, KeyModifiers::NONE, Instant::now());
    assert_eq!(settings_page(&h).rows[settings_page(&h).cursor].key, "ui.hidden_scope");
    h.mouse_at(MouseEventKind::ScrollDown, x, y, KeyModifiers::NONE, Instant::now());
    assert_eq!(settings_page(&h).rows[settings_page(&h).cursor].key, "ui.show_hidden");
    h.click(0, 0);
    assert_eq!(h.app.dialog, None);
}

#[test]
fn more_jobs_at_once_start_those_waiting() {
    let mut q = Queue::new(1);
    let t = |name: &str| Transfer {
        kind: OpKind::Delete,
        src_dir: home(),
        name: name.to_owned(),
        is_dir: false,
        dst_dir: None,
        size: None,
        overwrite: false,
        keep_permissions: false,
    };
    assert_eq!(q.push(vec![t("a"), t("b"), t("c")]).len(), 1);
    assert_eq!(q.set_max_concurrent(3).len(), 2);
    assert_eq!(q.set_max_concurrent(0).len(), 0);
}

/// A backend whose first copy fails with "disk full" and whose later ones succeed, onto
/// a target that can take files in chunks.
fn failing_once() -> Harness {
    let submitted = Arc::new(AtomicUsize::new(0));
    let backend = Arc::new(FakeBackend::new(move |m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => Ok(json!({"list": []})),
        "operations/list" => Ok(json!({"list": [file("a", 1)]})),
        "rse/chunkable" => Ok(json!({"chunkable": true})),
        "job/status" => {
            let ok = input["jobid"] != 1;
            let error = if ok { "" } else { "disk full" };
            Ok(json!({"id": input["jobid"], "finished": true, "success": ok, "error": error}))
        }
        _ if input.get("_async").is_some() => {
            Ok(json!({"jobid": submitted.fetch_add(1, Ordering::SeqCst) + 1}))
        }
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::JobFailed { .. })));
    h
}

/// A job that has failed, retries and all, is asked about at once: retry now, in
/// chunks, or later; and the transfer window shows it in red until then.
#[test]
fn a_failed_job_asks_whether_to_retry_now_in_chunks_or_later() {
    let mut h = failing_once();
    let screen = h.render().to_owned();
    for text in ["Transfer failed", "disk full", "Retry now", "Retry in chunks", "Later"] {
        assert!(screen.contains(text), "{text}:\n{screen}");
    }
    assert!(matches!(h.app.dialog, Some(Dialog::JobFailed { focus: 0, chunkable: true, .. })));
    // Retry in chunks: rclone is asked for them.
    h.press(KeyCode::Right);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    let copies = h.calls("rse/copy");
    assert_eq!(copies.len(), 2);
    assert_eq!((copies[0].get("chunked"), &copies[1]["chunked"]), (None, &json!(true)));
    assert_eq!(copies[1]["chunkSize"], json!(64 << 20));
    assert!(h.app.dialog.is_none());
}

#[test]
fn later_leaves_the_job_failed_for_the_queue_keys() {
    let mut h = failing_once();
    h.press(KeyCode::Esc);
    assert!(h.app.dialog.is_none());
    assert!(matches!(h.app.queue.jobs[0].state, JobState::Failed(_)));
    // The transfer window's frame is red, and so is the count of failures.
    let (x, y) = h.find("1 failed");
    assert_eq!(h.fg(x, y), Color::Red);
    assert_eq!(h.fg(0, y - 1), Color::Red, "the frame:\n{}", h.screen);
    // In the queue, R retries it in chunks.
    h.press(KeyCode::Char('5'));
    h.press_mod(KeyCode::Char('R'), KeyModifiers::SHIFT);
    h.wait_until(|a| a.queue.jobs[0].state == JobState::Done);
    assert_eq!(h.calls("rse/copy")[1]["chunked"], json!(true));
}

/// A failed job is tried again by itself first, the retry logged; only then is the user
/// asked.
#[test]
fn a_failed_job_is_retried_by_itself_before_the_user_is_asked() {
    let backend = Arc::new(FakeBackend::new(|m, input| match m {
        "operations/list" if input["fs"] == "nas:backup" => Ok(json!({"list": []})),
        "operations/list" => Ok(json!({"list": [file("a", 1)]})),
        "job/status" => Ok(json!({
            "id": input["jobid"], "finished": true, "success": false, "error": "disk full"
        })),
        _ if input.get("_async").is_some() => Ok(json!({"jobid": 1})),
        _ => Ok(json!({})),
    }));
    let mut h = Harness::new(backend, home(), nas());
    let retry =
        crate::jobs::RetryPolicy { retries: 1, delay: Duration::ZERO, ..Default::default() };
    h.app.queue.set_retry(retry);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::F(5));
    h.press(KeyCode::Enter);
    h.wait_until(|a| matches!(a.queue.jobs[0].state, JobState::Retrying { .. }));
    assert!(h.app.dialog.is_none());
    assert!(h.app.errors[0].message.contains("retry 1 of 1 in 0 s: disk full"));
    h.app.handle(Event::Tick, Instant::now());
    h.wait_until(|a| matches!(a.dialog, Some(Dialog::JobFailed { chunkable: false, .. })));
    assert_eq!(h.calls("rse/copy").len(), 2);
    // Without a target that takes chunks, no chunked retry is offered.
    assert!(!h.render().contains("Retry in chunks"));
    assert!(h.screen.contains("after 1 automatic retries each"), "{}", h.screen);
    // Asked for in the queue, it is refused with the key that retries the job as it is.
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('5'));
    h.press_mod(KeyCode::Char('R'), KeyModifiers::SHIFT);
    let said = h.app.status.as_deref().unwrap_or_default();
    assert!(said.ends_with("cannot take files in chunks; 'r' retries it as it is"), "{said}");
    assert_eq!(h.calls("rse/copy").len(), 2);
}

/// The transfer window shows the newest jobs first, and unfocused, the newest that is
/// under way or failed.
#[test]
fn the_newest_jobs_come_first() {
    let mut h = standard();
    for name in ["b.txt", "projects"] {
        select(&mut h, name);
        h.press(KeyCode::F(5));
        h.press(KeyCode::Enter);
        h.wait_until(|a| a.queue.jobs.iter().all(|j| j.state == JobState::Done));
    }
    let (_, older) = h.find("copy b.txt");
    let (_, newer) = h.find("copy projects/");
    assert!(newer < older, "{}", h.screen);
}

// ----- vi mode -------------------------------------------------------------------

/// [`standard`] with vi mode's keys.
fn vi() -> Harness {
    let mut h = standard();
    h.app.keymap = Keymap::new(&std::collections::BTreeMap::new(), KeyMode::Vi)
        .unwrap_or_else(|e| panic!("{e}"));
    h.render();
    h
}

/// Types `line` on vi mode's line, opened with its first character, and presses Enter.
fn vi_line(h: &mut Harness, line: &str) {
    h.type_text(line);
    h.press(KeyCode::Enter);
}

#[test]
fn vi_moves_by_counts_and_key_sequences() {
    let mut h = vi();
    assert_eq!(names(&h, 0), ["..", "Docs", "projects", "a.pdf", "b.txt"]);
    h.type_text("3j");
    assert_eq!(cursor_name(&h, 0), "a.pdf");
    h.type_text("gg");
    assert_eq!(cursor_name(&h, 0), "..");
    h.type_text("G");
    assert_eq!(cursor_name(&h, 0), "b.txt");
    h.type_text("2G");
    assert_eq!(cursor_name(&h, 0), "Docs");
    h.type_text("3gg");
    assert_eq!(cursor_name(&h, 0), "projects");
    h.type_text("12k");
    assert_eq!(cursor_name(&h, 0), "..");
    // What is typed toward a sequence shows on the message line, as in vifm.
    h.type_text("2g");
    assert_eq!(h.app.status.as_deref(), Some("2g"));
    h.press(KeyCode::Esc);
    h.type_text("j");
    assert_eq!(cursor_name(&h, 0), "Docs", "Esc dropped the count");
    // A digit right after "Esc" is a count, not an F key as in the default mode.
    h.type_text("gg");
    h.press(KeyCode::Esc);
    h.type_text("2j");
    assert_eq!((cursor_name(&h, 0).as_str(), h.app.dialog.is_none()), ("projects", true));
}

#[test]
fn vi_sequences_reach_the_actions() {
    let mut h = vi();
    select(&mut h, "a.pdf");
    h.type_text("d");
    assert!(h.app.dialog.is_none(), "d alone waits for the next key");
    h.type_text("x");
    assert!(h.app.dialog.is_none(), "dx is nothing");
    h.type_text("dd");
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Confirm { plan, .. }) if plan.kind == OpKind::Delete)
    );
    h.press(KeyCode::Esc);
    h.type_text("cw");
    assert!(matches!(
        &h.app.dialog,
        Some(Dialog::Input { purpose: InputPurpose::Rename(m), .. }) if m.name == "a.pdf"
    ));
    h.press(KeyCode::Esc);
    h.type_text("zo");
    assert!(names(&h, 0).contains(&".bashrc".to_owned()));
    h.type_text("zo");
    assert!(names(&h, 0).contains(&".bashrc".to_owned()), "zo only shows");
    h.type_text("zm");
    assert!(!names(&h, 0).contains(&".bashrc".to_owned()));
    h.type_text("za");
    assert!(names(&h, 0).contains(&".bashrc".to_owned()));
    h.press_mod(KeyCode::Char('w'), KeyModifiers::CONTROL);
    h.type_text("l");
    assert_eq!(h.app.active, 1);
    h.press_mod(KeyCode::Char('w'), KeyModifiers::CONTROL);
    h.type_text("x");
    assert_eq!((h.app.panes[0].loc.clone(), h.app.panes[1].loc.clone()), (nas(), home()));
    // 't' marks, as "Space" does in the default mode, where "Space" here switches panes.
    h.press(KeyCode::Char(' '));
    assert_eq!(h.app.active, 0);
    h.type_text("jt");
    assert_eq!(h.app.panes[0].marks.len(), 1);
    assert_eq!(h.app.panes[0].cursor, 1, "t leaves the cursor where it is");
    h.type_text("t");
    assert!(h.app.panes[0].marks.is_empty(), "t again unmarks");
    h.type_text("t2");
    h.press(KeyCode::Esc);
    assert!(h.app.panes[0].marks.is_empty(), "Esc drops the marks, as in vifm");
    h.type_text("j");
    assert_eq!(h.app.panes[0].cursor, 2, "and the count");
}

#[test]
fn vi_commands() {
    let mut h = vi();
    select(&mut h, "b.txt");
    vi_line(&mut h, ":co");
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Confirm { plan, .. }) if plan.kind == OpKind::Copy)
    );
    h.press(KeyCode::Esc);
    vi_line(&mut h, ":move");
    assert!(
        matches!(&h.app.dialog, Some(Dialog::Confirm { plan, .. }) if plan.kind == OpKind::Move)
    );
    h.press(KeyCode::Esc);
    vi_line(&mut h, ":cd projects");
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].loc, Location::new("/", "home/sky/projects"));
    vi_line(&mut h, ":cd ..");
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].loc, home());
    vi_line(&mut h, ":cd /home");
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].loc, Location::new("/", "home"));
    vi_line(&mut h, ":cd");
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].loc, home(), ":cd alone goes home");
    vi_line(&mut h, ":3");
    assert_eq!(cursor_name(&h, 0), "projects");
    vi_line(&mut h, ":sel");
    assert_eq!(h.app.panes[0].marks.len(), 1, ":select marks the entry under the cursor");
    vi_line(&mut h, ":%select");
    assert_eq!(h.app.panes[0].marks.len(), 4);
    vi_line(&mut h, ":%sel");
    assert_eq!(h.app.panes[0].marks.len(), 4, ":select does not unmark");
    vi_line(&mut h, ":%d");
    assert_eq!(
        h.app.status.as_deref(),
        Some("Of ranges, rse has only `%` before `select`: `d` takes none")
    );
    vi_line(&mut h, ":nope");
    assert_eq!(h.app.status.as_deref(), Some("Not a command: nope"));
    vi_line(&mut h, ":co /tmp");
    assert_eq!(h.app.status.as_deref(), Some("`:co` takes nothing after it"));
    h.type_text(":mkdir");
    h.press(KeyCode::Esc);
    assert!(h.app.dialog.is_none(), "Esc leaves the line");
    vi_line(&mut h, ":mkdir new");
    assert_eq!(last_call(&h, "operations/mkdir"), json!({"fs": "/home/sky", "remote": "new"}));
    vi_line(&mut h, ":q");
    assert_ne!(h.app.quit, QuitState::Running);
}

#[test]
fn vi_searches_names() {
    let mut h = vi();
    vi_line(&mut h, "/s");
    assert_eq!(cursor_name(&h, 0), "Docs");
    h.type_text("n");
    assert_eq!(cursor_name(&h, 0), "projects");
    h.type_text("n");
    assert_eq!(cursor_name(&h, 0), "Docs", "from the end round to the start");
    h.type_text("N");
    assert_eq!(cursor_name(&h, 0), "projects");
    vi_line(&mut h, "?pdf");
    assert_eq!(cursor_name(&h, 0), "a.pdf");
    vi_line(&mut h, "/S");
    assert_eq!(h.app.status.as_deref(), Some("No name has S"), "case counts, as in vifm");
}

#[test]
fn vi_hints_and_window_names_show_vi_keys() {
    let (backend, _) = fake_fs(&[("/home/sky", vec![]), ("nas:backup", vec![])], &[]);
    let mut h = Harness::with(backend, home(), nas(), UiConfig::default(), 160, 30);
    h.app.keymap = Keymap::new(&std::collections::BTreeMap::new(), KeyMode::Vi)
        .unwrap_or_else(|e| panic!("{e}"));
    h.render();
    for hint in ["cw Rename", ":co Copy", ":m Move", "dd Delete", ":h Help", ":q Quit"] {
        assert!(h.screen.contains(hint), "{hint}\n{}", h.screen);
    }
    assert!(!h.screen.contains("[1]") && !h.screen.contains("[2]"), "{}", h.screen);
    h.type_text(":cd ~");
    let screen = h.render().to_owned();
    let last = screen.lines().last().unwrap_or_default();
    assert!(last.starts_with(":cd ~"), "{last}");
}

// ----- bookmarks -----------------------------------------------------------------

/// The column of the right pane's star on the 80-column screen.
fn right_star(h: &Harness) -> (u16, u16) {
    let line = h.screen.lines().nth(1).unwrap_or_default();
    let half = crate::ui::text::width(line) / 2;
    let col = line
        .char_indices()
        .map(|(i, c)| (crate::ui::text::width(&line[..i]), c))
        .find(|&(col, c)| col >= half && (c == '☆' || c == '★'))
        .map_or_else(|| panic!("no right star:\n{}", h.screen), |(col, _)| col);
    (u16::try_from(col).unwrap_or(0), 1)
}

#[test]
fn the_star_bookmarks_the_address_for_its_pane() {
    let mut h = standard();
    let (x, y) = h.find("☆");
    h.click(x, y);
    assert!(h.app.bookmarks.contains(&home(), 0));
    assert!(!h.app.bookmarks.contains(&home(), 1), "only for the left pane");
    h.render();
    assert_eq!(h.find("★"), (x, y));
    assert_eq!(h.app.status.as_deref(), Some("Bookmarked \"/home/sky\""));
    h.click(x, y);
    assert!(!h.app.bookmarks.contains(&home(), 0));
    // The right pane's star is its own.
    let (x, y) = right_star(&h);
    h.click(x, y);
    assert!(h.app.bookmarks.contains(&nas(), 1) && h.app.active == 1);
}

#[test]
fn a_right_click_on_the_star_opens_the_menu_in_its_half() {
    let mut h = standard();
    let (x, y) = right_star(&h);
    h.mouse_at(MouseEventKind::Down(MouseButton::Right), x, y, KeyModifiers::NONE, Instant::now());
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { side: 1, .. })));
    assert_eq!(h.app.active, 1);
    assert!(!h.app.bookmarks.contains(&nas(), 1), "the address is not bookmarked");
}

#[test]
fn holding_the_star_opens_the_menu_and_bookmarks_nothing() {
    let (down, up) =
        (MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left));
    let mut h = standard();
    let (x, y) = right_star(&h);
    let t = Instant::now();
    h.mouse_at(down, x, y, KeyModifiers::NONE, t);
    h.app.handle(Event::Tick, t + Duration::from_millis(400));
    assert!(h.app.dialog.is_none(), "not held long enough");
    h.app.handle(Event::Tick, t + Duration::from_millis(500));
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { side: 1, .. })));
    // The release leaves the menu open.
    h.mouse_at(up, x, y, KeyModifiers::NONE, t + Duration::from_millis(900));
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { side: 1, .. })));
    assert!(!h.app.bookmarks.contains(&nas(), 1));

    // Held as long with no tick in between, the release opens it.
    h.press(KeyCode::Esc);
    let t = t + Duration::from_secs(5);
    h.mouse_at(down, x, y, KeyModifiers::NONE, t);
    h.mouse_at(up, x, y, KeyModifiers::NONE, t + Duration::from_millis(600));
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { side: 1, .. })));
    assert!(!h.app.bookmarks.contains(&nas(), 1));
}

#[test]
fn leaving_the_star_with_the_button_down_does_nothing() {
    let mut h = standard();
    let (x, y) = h.find("☆");
    let t = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), x, y + 4, KeyModifiers::NONE, t);
    h.app.handle(Event::Tick, t + Duration::from_secs(1));
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), x, y, KeyModifiers::NONE, t);
    assert!(h.app.dialog.is_none());
    assert!(!h.app.bookmarks.contains(&home(), 0));
}

#[test]
fn the_menu_lists_each_panes_server_and_opens_in_that_pane() {
    let mut h = standard();
    let projects = Location::new("/", "home/sky/projects");
    h.app.bookmarks.set(&projects, 0, true).unwrap();
    h.app.bookmarks.set(&Location::new("/", "home"), 0, true).unwrap();
    h.app.bookmarks.set(&Location::new("nas:", "backup/photos"), 1, true).unwrap();
    // A left bookmark of "nas:" is not the right pane's.
    h.app.bookmarks.set(&Location::new("nas:", "elsewhere"), 0, true).unwrap();
    h.press(KeyCode::Char('b'));
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { side: 0, .. })));
    h.render();
    assert!(h.screen.contains("~/projects") && h.screen.contains("/home"), "{}", h.screen);
    assert!(h.screen.contains("backup/photos") && !h.screen.contains("elsewhere"));
    h.press(KeyCode::Tab);
    h.press(KeyCode::Enter);
    h.wait_until(|a| a.panes[1].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[1].loc, Location::new("nas:", "backup/photos"));
    assert_eq!(h.app.active, 1);
    // A click on a row opens it too.
    h.app.active = 0;
    h.press(KeyCode::Char('b'));
    h.render();
    let (x, y) = h.find("~/projects");
    h.click(x, y);
    h.wait_until(|a| a.panes[0].status == PaneStatus::Ready);
    assert_eq!(h.app.panes[0].loc, projects);
    assert!(h.app.dialog.is_none());
}

#[test]
fn the_menu_removes_bookmarks_and_says_when_there_are_none() {
    let mut h = standard();
    h.app.bookmarks.set(&Location::new("/", "home"), 0, true).unwrap();
    h.press(KeyCode::Char('b'));
    h.press(KeyCode::Delete);
    assert_eq!(h.app.bookmark_list(0), [] as [String; 0]);
    h.render();
    assert!(h.screen.contains("None on this server yet"), "{}", h.screen);
    h.press(KeyCode::Esc);
    assert!(h.app.dialog.is_none());
}

#[test]
fn vi_mode_has_vifms_bookmark_commands() {
    let mut h = vi();
    vi_line(&mut h, ":bmark");
    assert!(h.app.bookmarks.contains(&home(), 0));
    vi_line(&mut h, ":bmark");
    assert!(h.app.bookmarks.contains(&home(), 0), ":bmark only adds");
    vi_line(&mut h, ":bmarks");
    assert!(matches!(h.app.dialog, Some(Dialog::Bookmarks { .. })));
    h.press(KeyCode::Esc);
    vi_line(&mut h, ":delbmarks");
    assert!(!h.app.bookmarks.contains(&home(), 0));
}

/// Text dragged over in a pane's terminal is copied when the button is let go, a wrapped
/// line whole.
#[test]
fn text_dragged_over_in_the_terminal_is_copied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_string_lossy().into_owned();
    let (backend, _) = fake_fs(&[("srv:", vec![]), ("/home/sky", vec![])], &[]);
    let shell = crate::terminal::ShellTarget {
        open: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        run: ["/bin/sh", "-c"].map(str::to_owned).to_vec(),
        root: root.clone(),
        env: [("SHELL", "/bin/sh"), ("HOME", root.as_str()), ("PS1", "$ ")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .to_vec(),
    };
    let mut h = Harness::with_shell(backend, Location::new("srv:", ""), home(), shell);
    h.press_mod(KeyCode::Char('s'), KeyModifiers::CONTROL);
    h.press_mod(KeyCode::Char('o'), KeyModifiers::CONTROL);
    tick_until(&mut h, "shell shown", |a| running(a).is_some_and(crate::terminal::Session::shown));
    type_in(&mut h, "printf 'ab%scd\\n' XY\r");
    tick_until(&mut h, "printed", |a| {
        running(a).is_some_and(|s| ends_a_line(&s.screen().contents(), "abXYcd"))
    });
    h.render();
    let lines: Vec<&str> = h.screen.lines().collect();
    let y = lines.iter().rposition(|l| l.contains("abXYcd")).unwrap();
    let x = crate::ui::text::width(&lines[y][..lines[y].find("abXYcd").unwrap()]);
    let (x, y) = (u16::try_from(x).unwrap(), u16::try_from(y).unwrap());
    let now = Instant::now();
    h.mouse_at(MouseEventKind::Down(MouseButton::Left), x, y, KeyModifiers::NONE, now);
    assert_eq!(h.app.focus, Focus::Terminal);
    h.mouse_at(MouseEventKind::Drag(MouseButton::Left), x + 5, y, KeyModifiers::NONE, now);
    h.mouse_at(MouseEventKind::Up(MouseButton::Left), x + 5, y, KeyModifiers::NONE, now);
    assert_eq!(h.app.copied.as_deref(), Some("abXYcd"));
    // A key goes to the shell, and the selection goes.
    type_in(&mut h, "x");
    assert_eq!(h.app.selection, None);
}
