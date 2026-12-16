//! Listings as rclone jobs, against the real embedded rclone: their entries and errors,
//! and stopping one whose server never answers.
#![cfg(feature = "embedded")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use rse::event::Event;
use rse::exec::Exec;
use rse::location::Location;
use rse::rclone::{Backend, Embedded};

/// One browse worker, so a listing that hangs holds up the next until it is stopped.
fn setup() -> (Exec, Receiver<Event>) {
    let backend: Arc<dyn Backend> = Arc::new(Embedded::new());
    let (tx, rx) = unbounded();
    (Exec::spawn(backend, tx, 1, Duration::from_millis(50)), rx)
}

fn next(rx: &Receiver<Event>) -> Event {
    loop {
        let event = rx.recv_timeout(Duration::from_secs(30)).expect("an event");
        if let Event::Listed { .. } | Event::ListSkipped { .. } = event {
            return event;
        }
    }
}

#[test]
fn a_listing_job_lists_a_directory_and_tells_of_a_missing_one() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("a.txt"), "x").unwrap();
    let (exec, rx) = setup();
    exec.set_wanted([1, 0]);
    exec.list(1, Location::local(tmp.path()));
    match next(&rx) {
        Event::Listed { generation: 1, result: Ok(entries) } => {
            let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(names, ["a.txt"]);
        }
        other => panic!("unexpected {other:?}"),
    }
    exec.set_wanted([2, 0]);
    exec.list(2, Location::local(&tmp.path().join("gone")));
    match next(&rx) {
        // The pane takes "not found" for a directory that is gone.
        Event::Listed { generation: 2, result: Err(e) } => {
            assert!(e.message.contains("not found"), "{}", e.message);
        }
        other => panic!("unexpected {other:?}"),
    }
    exec.shutdown();
}

#[test]
fn a_listing_of_a_server_that_never_answers_is_stopped() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    // Takes every connection and never answers.
    thread::spawn(move || {
        let mut held = Vec::new();
        for conn in server.incoming() {
            held.push(conn);
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let (exec, rx) = setup();
    exec.set_wanted([1, 0]);
    exec.list(1, Location::new(format!(":http,url='http://127.0.0.1:{port}/':"), ""));
    thread::sleep(Duration::from_millis(500));
    assert!(rx.try_recv().is_err(), "the server answered");
    let stopped_at = Instant::now();
    exec.set_wanted([2, 0]);
    exec.list(2, Location::local(tmp.path()));
    assert!(matches!(next(&rx), Event::ListSkipped { generation: 1 }));
    assert!(matches!(next(&rx), Event::Listed { generation: 2, result: Ok(_) }));
    assert!(stopped_at.elapsed() < Duration::from_secs(2), "{:?}", stopped_at.elapsed());
    exec.shutdown();
}
