//! Programs the tests write and then run.

use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `script` to `path` as a program. Another process writes it: a file this one had
/// open for writing would be open too in whatever another test starts at that moment, and
/// Linux runs no program that is open for writing ("Text file busy").
pub fn write(path: &Path, script: &str) {
    let written = Command::new("/bin/sh")
        .args(["-c", "printf %s \"$2\" >\"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .arg(script)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(written.success());
}
