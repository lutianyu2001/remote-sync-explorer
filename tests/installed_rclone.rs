//! A build without the embedded rclone, where no rclone it can use is installed.
#![cfg(not(feature = "embedded"))]
#![allow(clippy::unwrap_used)]

use std::process::{Command, Stdio};

fn rse_without_rclone(args: &[&str]) -> (bool, String, String) {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rse"))
        .args(args)
        .env("PATH", home.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("XDG_CACHE_HOME", home.path())
        .env_remove("LANGUAGE")
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.success(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn it_says_to_install_rclone() {
    let (ok, _, err) = rse_without_rclone(&[]);
    assert!(!ok);
    assert_eq!(err, "rse: rclone not found. Install it first: https://rclone.org/install/\n");
}

#[test]
fn the_version_is_told_all_the_same() {
    let (ok, out, _) = rse_without_rclone(&["--version"]);
    assert!(ok);
    let version = format!("rse {} (remote-sync-explorer)\n", env!("CARGO_PKG_VERSION"));
    assert!(out.starts_with(&version) && out.contains("rclone not found"), "{out}");
}
