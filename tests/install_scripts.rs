//! `scripts/install.sh`, which the release archives carry as `install.sh` and as
//! `uninstall.sh`: run on an archive laid out as release.yml packs it, under each POSIX shell
//! found on `PATH`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Whether the script is here: the crate published to crates.io leaves `scripts/` out.
fn script_here() -> bool {
    let here = repo("scripts/install.sh").is_file();
    if !here {
        eprintln!("scripts/install.sh is not in this copy of the source; skipped");
    }
    here
}

fn repo(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// The shells to run the script under: those on `PATH`, looked up without running them.
fn shells() -> Vec<Vec<String>> {
    let found = |name: &str| {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|dir| dir.join(name).is_file())
    };
    let mut shells = vec![vec!["sh".to_owned()]];
    for (name, args) in [("dash", &[][..]), ("bash", &["--posix"][..]), ("busybox", &["sh"][..])] {
        if found(name) {
            let mut cmd = vec![name.to_owned()];
            cmd.extend(args.iter().map(|a| (*a).to_owned()));
            shells.push(cmd);
        }
    }
    shells
}

/// An archive's directory as release.yml packs it, with a stand-in for the program.
fn archive(dir: &Path) -> PathBuf {
    let a = dir.join("rse-0.0.0-test");
    fs::create_dir_all(a.join("third-party/go/github.com/x")).unwrap();
    fs::write(a.join("rse"), "#!/bin/sh\necho rse\n").unwrap();
    fs::set_permissions(a.join("rse"), fs::Permissions::from_mode(0o755)).unwrap();
    for f in ["README.md", "LICENSE"] {
        fs::copy(repo(f), a.join(f)).unwrap();
    }
    fs::write(a.join("VERSIONS"), "rse 0.0.0\n").unwrap();
    fs::write(a.join("third-party/licenses.txt"), "licenses\n").unwrap();
    fs::write(a.join("third-party/go/github.com/x/LICENSE"), "MIT\n").unwrap();
    for page in ["man/man1/rse.1", "man/zh_CN/man1/rse.1"] {
        fs::create_dir_all(a.join(page).parent().unwrap()).unwrap();
        fs::copy(repo(page), a.join(page)).unwrap();
    }
    for name in ["install.sh", "uninstall.sh"] {
        fs::copy(repo("scripts/install.sh"), a.join(name)).unwrap();
    }
    a
}

fn run(shell: &[String], script: &Path, args: &[&str], cwd: &Path) -> Output {
    Command::new(&shell[0])
        .args(&shell[1..])
        .arg(script)
        .args(args)
        .current_dir(cwd)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const INSTALLED: [&str; 9] = [
    "bin/rse",
    "share/man/man1/rse.1",
    "share/man/zh_CN/man1/rse.1",
    "share/doc/rse/README.md",
    "share/doc/rse/LICENSE",
    "share/doc/rse/third-party/licenses.txt",
    "share/doc/rse/third-party/go/github.com/x/LICENSE",
    "lib/rse/manifest",
    "lib/rse/uninstall.sh",
];

#[test]
fn install_and_uninstall_under_each_posix_shell() {
    if !script_here() {
        return;
    }
    for shell in shells() {
        let dir = tempfile::tempdir().unwrap();
        let a = archive(dir.path());
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::write(prefix.join("bin/other"), "keep").unwrap();

        // From another directory, twice: a second install replaces the first.
        for _ in 0..2 {
            let out = run(&shell, &a.join("install.sh"), &["--prefix=prefix"], dir.path());
            assert!(out.status.success(), "{shell:?}: {}", text(&out));
            assert!(text(&out).contains("rse is installed"), "{shell:?}: {}", text(&out));
            assert!(text(&out).contains("is not on your `PATH`"), "{shell:?}: {}", text(&out));
        }
        for f in INSTALLED {
            assert!(prefix.join(f).is_file(), "{shell:?}: {f} missing");
        }
        let mode = fs::metadata(prefix.join("bin/rse")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "{shell:?}");
        let manifest = fs::read_to_string(prefix.join("lib/rse/manifest")).unwrap();
        assert_eq!(manifest.lines().count(), 7, "{shell:?}: {manifest}");
        assert_eq!(fs::read_dir(prefix.join("bin")).unwrap().count(), 2, "{shell:?}: leftovers");

        // The copy it left takes no options, and knows where it is.
        let uninstall = prefix.join("lib/rse/uninstall.sh");
        let out = run(&shell, &uninstall, &["--prefix=/"], dir.path());
        assert!(!out.status.success() && text(&out).contains("does not take any arguments"));
        let out = run(&shell, &uninstall, &[], dir.path());
        assert!(out.status.success(), "{shell:?}: {}", text(&out));
        assert!(text(&out).contains("rse is uninstalled"), "{shell:?}: {}", text(&out));
        for f in INSTALLED {
            assert!(!prefix.join(f).exists(), "{shell:?}: {f} left");
        }
        for d in ["share/doc/rse", "share/man/man1", "share/man/zh_CN/man1", "lib/rse"] {
            assert!(!prefix.join(d).exists(), "{shell:?}: {d} left");
        }
        assert!(prefix.join("bin/other").exists(), "{shell:?}: another program removed");

        // The archive's `uninstall.sh`, once nothing is installed.
        let out = run(&shell, &a.join("uninstall.sh"), &["--prefix=prefix"], dir.path());
        assert!(!out.status.success() && text(&out).contains("not installed"), "{shell:?}");
    }
}

#[test]
fn destdir_stages_and_uninstall_takes_the_same_options() {
    if !script_here() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let a = archive(dir.path());
    let sh = ["sh".to_owned()];
    let stage = dir.path().join("stage");
    let destdir = format!("--destdir={}", stage.display());
    let out = run(&sh, &a.join("install.sh"), &["--prefix=/usr", &destdir], dir.path());
    assert!(out.status.success(), "{}", text(&out));
    assert!(stage.join("usr/bin/rse").is_file());
    assert!(stage.join("usr/share/man/man1/rse.1").is_file());
    let out =
        run(&sh, &a.join("install.sh"), &["--uninstall", "--prefix=/usr", &destdir], dir.path());
    assert!(out.status.success(), "{}", text(&out));
    assert!(!stage.join("usr/bin/rse").exists());
}

#[test]
fn a_bad_option_an_unwritable_prefix_or_a_missing_program_stops_it() {
    if !script_here() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let a = archive(dir.path());
    let sh = ["sh".to_owned()];
    let out = run(&sh, &a.join("install.sh"), &["--bogus"], &a);
    assert!(!out.status.success() && text(&out).contains("not recognized"), "{}", text(&out));

    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    // Root writes anywhere, so the refusal shows only to another user.
    if fs::write(locked.join("probe"), "").is_err() {
        let prefix = format!("--prefix={}", locked.display());
        let out = run(&sh, &a.join("install.sh"), &[&prefix], &a);
        assert!(!out.status.success() && text(&out).contains("sudo"), "{}", text(&out));
    }

    fs::remove_file(a.join("rse")).unwrap();
    let out = run(&sh, &a.join("install.sh"), &["--prefix=p"], &a);
    assert!(!out.status.success() && text(&out).contains("missing"), "{}", text(&out));
    assert!(!a.join("p").exists());
}
