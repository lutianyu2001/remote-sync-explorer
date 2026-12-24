//! Which target an rclone fs is: read from the fs string and, for a remote of
//! rclone.conf, from its entry there, as rclone reads them. Options that only the
//! environment of rclone sets (`RCLONE_SFTP_SSH`) are not seen here.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::{Local, Sftp, Target};
use crate::rclone::{Backend, SFTP_ENCODING, api, release};
use crate::sftp;
use crate::shell::join;

/// A target that can be appended to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    /// This machine's disk, from `root`.
    Local {
        root: String,
        /// Files may be copied by sharing their data ([`Target::clone_file`]).
        clones: bool,
    },
    /// An sftp server reached through an ssh command.
    Sftp {
        /// The command that runs its last argument on the server.
        ssh: Vec<String>,
        /// What follows `ssh` for an sftp session.
        session: Vec<String>,
        /// The fs root: absolute, or relative to the login directory.
        root: String,
        chunk: usize,
        window: usize,
        /// The remote and its options: two fs of one server have the same.
        server: String,
        /// Names on the server are spelt as on a local disk, control characters as they
        /// are; else a name is on the server as rclone gives it.
        as_on_disk: bool,
        /// Hashes may be had from the server's own shell, which names files as sftp does.
        sums: bool,
    },
}

impl Spec {
    /// A target of this kind, with its own session where it needs one.
    pub fn open(&self, stop: Arc<AtomicBool>) -> Box<dyn Target> {
        match self {
            Self::Local { .. } => Box::new(Local::new(stop)),
            Self::Sftp { ssh, session, chunk, window, .. } => {
                let command = ssh.iter().chain(session).cloned().collect();
                Box::new(Sftp::new(command, stop).writing(*chunk, *window))
            }
        }
    }

    pub fn root(&self) -> &str {
        match self {
            Self::Local { root, .. } | Self::Sftp { root, .. } => root,
        }
    }

    /// The path of `remote`, spelt as rclone spells it, under `root` on this target. An
    /// sftp server's names are rclone's, or a disk's too (`as_on_disk`).
    pub fn path(&self, root: &str, remote: &str) -> String {
        match self {
            Self::Sftp { as_on_disk: false, .. } => join(root, remote),
            Self::Local { .. } | Self::Sftp { .. } => join(root, &on_disk(remote, false)),
        }
    }

    /// Whether `other` is on the same machine, reached the same way.
    pub fn same_machine(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local { .. }, Self::Local { .. }) => true,
            (Self::Sftp { server: a, .. }, Self::Sftp { server: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// An fs string taken apart: `name,key=value:path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The remote's name, or `:backend` for one made on the fly; `None` for a path of
    /// the local disk.
    pub name: Option<String>,
    pub options: Vec<(String, String)>,
    pub path: String,
}

/// Takes `fs` apart as rclone does (`fs/fspath`). What is no remote is a local path.
pub fn parse(fs: &str) -> Parsed {
    let local = || Parsed { name: None, options: Vec::new(), path: fs.to_owned() };
    let chars: Vec<char> = fs.chars().collect();
    let name_char = |c: char| c.is_alphanumeric() || "_-.+@ ".contains(c);
    let mut i = usize::from(chars.first() == Some(&':'));
    while i < chars.len() && name_char(chars[i]) {
        i += 1;
    }
    let name: String = chars[..i].iter().collect();
    if name.is_empty() || name == ":" || name.starts_with(['-', ' ']) || name.ends_with(' ') {
        return local();
    }
    let mut options = Vec::new();
    while chars.get(i) == Some(&',') {
        i += 1;
        let start = i;
        while i < chars.len() && !"=,:".contains(chars[i]) {
            i += 1;
        }
        let key: String = chars[start..i].iter().collect();
        let mut value = String::new();
        if chars.get(i) == Some(&'=') {
            i += 1;
            match chars.get(i) {
                Some(&quote) if quote == '\'' || quote == '"' => {
                    i += 1;
                    loop {
                        match (chars.get(i), chars.get(i + 1)) {
                            // Doubled, the quote is itself.
                            (Some(&c), Some(&d)) if c == quote && d == quote => {
                                value.push(quote);
                                i += 2;
                            }
                            (Some(&c), _) if c == quote => {
                                i += 1;
                                break;
                            }
                            (Some(&c), _) => {
                                value.push(c);
                                i += 1;
                            }
                            (None, _) => return local(),
                        }
                    }
                }
                _ => {
                    while i < chars.len() && !",:".contains(chars[i]) {
                        value.push(chars[i]);
                        i += 1;
                    }
                }
            }
        } else {
            "true".clone_into(&mut value);
        }
        if key.is_empty() {
            return local();
        }
        options.push((key, value));
    }
    if chars.get(i) != Some(&':') {
        return local();
    }
    Parsed { name: Some(name), options, path: chars[i + 1..].iter().collect() }
}

/// A list as rclone writes one in an option: separated by spaces, a part that holds a
/// space in double quotes, where a doubled quote is one.
fn space_list(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' {
            chars.next();
            continue;
        }
        let mut part = String::new();
        if c == '"' {
            chars.next();
            while let Some(c) = chars.next() {
                if c != '"' {
                    part.push(c);
                } else if chars.peek() == Some(&'"') {
                    part.push('"');
                    chars.next();
                } else {
                    break;
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != ' ') {
                part.push(c);
            }
        }
        parts.push(part);
    }
    parts
}

/// A size as rclone writes one: a number of bytes, or of `K`, `M`, `G` (1024 each).
fn size(s: &str) -> Option<usize> {
    let s = s.trim().trim_end_matches('B').trim_end_matches('i');
    let (digits, unit) = match s.chars().last()? {
        'k' | 'K' => (&s[..s.len() - 1], 1024),
        'm' | 'M' => (&s[..s.len() - 1], 1024 * 1024),
        'g' | 'G' => (&s[..s.len() - 1], 1024 * 1024 * 1024),
        _ => (s, 1),
    };
    digits.trim().parse::<usize>().ok()?.checked_mul(unit)
}

/// The target `fs` is, or `None` when it cannot be appended to: a path of the local
/// disk from its root, a local remote, or an sftp remote with an `ssh` command. A
/// remote whose names are spelt another way than rclone's default is none.
pub fn resolve(backend: &dyn Backend, fs: &str) -> Option<Spec> {
    let parsed = parse(&backend.fs_string(fs));
    let Some(name) = &parsed.name else {
        return parsed
            .path
            .starts_with('/')
            .then(|| Spec::Local { root: on_disk(&parsed.path, true), clones: true });
    };
    let mut options: Vec<(String, String)> = Vec::new();
    let kind = if let Some(kind) = name.strip_prefix(':') {
        kind.to_owned()
    } else {
        let entry = backend.rpc("config/get", json!({ "name": name })).ok()?;
        for (key, value) in entry.as_object()? {
            let value = match value {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            options.push((key.clone(), value));
        }
        options.iter().find(|(key, _)| key == "type")?.1.clone()
    };
    // What the fs string says comes before the entry.
    options.splice(0..0, parsed.options.iter().cloned());
    let get = |key: &str| options.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    // Another spelling of names, and links as files of another name.
    let on = |key: &str| get(key).is_some_and(|value| value != "false");
    let encoding = get("encoding").filter(|e| kind != "sftp" || *e != SFTP_ENCODING);
    if encoding.is_some() || on("links") || on("unicode_normalization") {
        return None;
    }
    match kind.as_str() {
        "local" => parsed.path.starts_with('/').then(|| Spec::Local {
            root: on_disk(&parsed.path, true),
            clones: get("no_clone") != Some("true"),
        }),
        "sftp" => {
            let ssh = space_list(get("ssh")?);
            if ssh.is_empty() {
                return None;
            }
            let session = match get("server_command").filter(|c| !c.is_empty()) {
                Some(command) => vec![command.to_owned()],
                None => {
                    vec!["-s".to_owned(), get("subsystem").unwrap_or("sftp").to_owned()]
                }
            };
            let chunk = get("chunk_size").and_then(size).unwrap_or(sftp::CHUNK);
            let window = if get("disable_concurrent_writes") == Some("true") {
                1
            } else {
                get("concurrency").and_then(|n| n.parse().ok()).unwrap_or(sftp::WINDOW)
            };
            // Set by the user to something of their own, they are left to rclone, which
            // writes the usual ones it finds into the entry itself.
            let usual = |key: &str, usual: &[&str]| {
                get(key).is_none_or(|value| value.is_empty() || usual.contains(&value))
            };
            let sums = usual("path_override", &[])
                && usual("shell_type", &["unix"])
                && usual("md5sum_command", &["md5sum", "md5 -r"])
                && usual("sha1sum_command", &["sha1sum", "sha1 -r"]);
            let as_on_disk = get("encoding").is_none() && spells_as_on_disk(backend);
            let mut said = parsed.options.clone();
            said.sort();
            Some(Spec::Sftp {
                ssh,
                session,
                root: if as_on_disk { on_disk(&parsed.path, true) } else { parsed.path },
                chunk,
                window,
                server: format!("{name},{said:?}"),
                as_on_disk,
                sums,
            })
        }
        _ => None,
    }
}

/// Whether this rclone's sftp, told no encoding, spells names as on a local disk: 1.76.0
/// and newer do.
fn spells_as_on_disk(backend: &dyn Backend) -> bool {
    api::version(backend).is_ok_and(|v| release(&v) >= (1, 76))
}

/// rclone's mark before a character of a name that stands for itself.
const QUOTE: char = '\u{201B}';

/// The path on a local disk of `path`, spelt as rclone spells names in its calls:
/// control characters as their symbols (`U+240A` for a newline), and a character that
/// would be read as such a symbol after [`QUOTE`]. A quote that is part of the name is
/// doubled in both; with `doubled`, it stays so, as rclone writes it to a disk, else it
/// is written once, as it is in a name rclone read from one.
fn on_disk(path: &str, doubled: bool) -> String {
    let mut out = String::with_capacity(path.len());
    let quote = |out: &mut String| {
        out.push(QUOTE);
        if doubled {
            out.push(QUOTE);
        }
    };
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            QUOTE => match chars.peek().copied() {
                Some(QUOTE) => {
                    chars.next();
                    quote(&mut out);
                }
                Some(symbol @ ('\u{2401}'..='\u{241F}' | '\u{2421}')) => {
                    chars.next();
                    out.push(symbol);
                }
                // These a disk's names have quoted too.
                Some(kept @ ('\u{2400}' | '\u{FF0F}' | '\u{FF0E}')) => {
                    chars.next();
                    out.extend([QUOTE, kept]);
                }
                _ => quote(&mut out),
            },
            '\u{2401}'..='\u{241F}' => {
                out.push(char::from_u32(u32::from(c) - 0x2400).unwrap_or(c));
            }
            '\u{2421}' => out.push('\u{7F}'),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rclone::FakeBackend;

    fn parsed(name: Option<&str>, options: &[(&str, &str)], path: &str) -> Parsed {
        Parsed {
            name: name.map(str::to_owned),
            options: options.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            path: path.to_owned(),
        }
    }

    #[test]
    fn an_fs_string_is_taken_apart_as_rclone_does() {
        assert_eq!(parse("/home/sky"), parsed(None, &[], "/home/sky"));
        assert_eq!(parse("work/a:b"), parsed(None, &[], "work/a:b"));
        assert_eq!(parse("nas:backup/2026"), parsed(Some("nas"), &[], "backup/2026"));
        assert_eq!(parse("nas:"), parsed(Some("nas"), &[], ""));
        assert_eq!(
            parse(":sftp,ssh='ssh -o A=b:c h',user=\"x,y\",flag:dir"),
            parsed(
                Some(":sftp"),
                &[("ssh", "ssh -o A=b:c h"), ("user", "x,y"), ("flag", "true")],
                "dir"
            )
        );
        assert_eq!(parse("ws,ssh='it''s':/x"), parsed(Some("ws"), &[("ssh", "it's")], "/x"));
        // Not closed, it is no remote.
        assert_eq!(parse(":sftp,ssh='unclosed:x"), parsed(None, &[], ":sftp,ssh='unclosed:x"));
        assert_eq!(parse("-x:y").name, None);
    }

    #[test]
    fn lists_and_sizes_read_as_rclone_writes_them() {
        assert_eq!(space_list("ssh -p 22  me@box"), ["ssh", "-p", "22", "me@box"]);
        assert_eq!(space_list(r#"ssh -o "A b" "say ""hi""""#), ["ssh", "-o", "A b", r#"say "hi""#]);
        assert_eq!(space_list(""), Vec::<String>::new());
        assert_eq!(size("32Ki"), Some(32 * 1024));
        assert_eq!(size("255k"), Some(255 * 1024));
        assert_eq!(size("1M"), Some(1024 * 1024));
        assert_eq!(size("4096"), Some(4096));
        assert_eq!(size("big"), None);
    }

    #[test]
    fn local_disks_and_sftp_remotes_with_an_ssh_command_are_targets() {
        let backend = FakeBackend::new(|method, input| match (method, input["name"].as_str()) {
            ("config/get", Some("box")) => Ok(json!({
                "type": "sftp", "ssh": "ssh -p 2 me@box", "chunk_size": "64Ki", "concurrency": "8",
            })),
            ("config/get", Some("plain")) => Ok(json!({ "type": "sftp", "host": "h" })),
            ("config/get", Some("disk")) => Ok(json!({ "type": "local" })),
            ("config/get", Some("odd")) => {
                Ok(json!({ "type": "sftp", "ssh": "ssh h", "encoding": "Slash" }))
            }
            ("config/get", Some("cloud")) => Ok(json!({ "type": "s3" })),
            _ => Ok(json!({})),
        });
        let local = |root: &str| Some(Spec::Local { root: root.to_owned(), clones: true });
        assert_eq!(resolve(&backend, "/srv/x"), local("/srv/x"));
        assert_eq!(resolve(&backend, "disk:/srv"), local("/srv"));
        let no_clone = Some(Spec::Local { root: "/srv".to_owned(), clones: false });
        assert_eq!(resolve(&backend, ":local,no_clone=true:/srv"), no_clone);
        // Where rclone runs is not known here.
        assert_eq!(resolve(&backend, "relative/x"), None);
        let Some(Spec::Sftp { ssh, session, root, chunk, window, server, sums, .. }) =
            resolve(&backend, "box:dir")
        else {
            panic!("an sftp remote with an ssh command")
        };
        assert_eq!(ssh, ["ssh", "-p", "2", "me@box"]);
        assert_eq!((session, root.as_str()), (vec!["-s".to_owned(), "sftp".to_owned()], "dir"));
        assert_eq!((chunk, window), (64 * 1024, 8));
        assert!(sums);
        for (options, usual) in [
            ("shell_type=unix,md5sum_command=md5sum", true),
            ("shell_type=none", false),
            ("path_override='/volume1'", false),
            ("md5sum_command='busybox md5sum'", false),
        ] {
            let spec = resolve(&backend, &format!("box,{options}:x"));
            assert!(matches!(spec, Some(Spec::Sftp { sums, .. }) if sums == usual), "{options}");
        }
        // Another directory of the server is the same machine; another command is not.
        let other = resolve(&backend, "box:/else").unwrap();
        assert!(other.same_machine(&resolve(&backend, "box:dir").unwrap()));
        let made = resolve(&backend, ":sftp,ssh='ssh h',server_command=srv:/x").unwrap();
        assert!(!made.same_machine(&other));
        let Spec::Sftp { session, server: made_server, .. } = made else { panic!() };
        assert_eq!(session, ["srv"]);
        assert_ne!(made_server, server);
        // The fs string's own options come first.
        assert_eq!(resolve(&backend, "box,ssh='':x"), None);
        for none in ["plain:x", "odd:x", "cloud:bucket", "unknown:x"] {
            assert_eq!(resolve(&backend, none), None, "{none}");
        }
    }

    /// What rclone 1.76.0 lists files of these names as.
    #[test]
    fn names_are_those_of_the_disk() {
        for (disk, listed) in [
            ("a b/文件，！.txt", "a b/文件，！.txt"),
            ("a\nb", "a\u{240A}b"),
            ("a\u{240A}b", "a\u{201B}\u{240A}b"),
            ("a\u{201B}b", "a\u{201B}\u{201B}b"),
            ("c\u{201B}", "c\u{201B}\u{201B}"),
            ("a\u{201B}\u{240A}b", "a\u{201B}\u{201B}\u{201B}\u{240A}b"),
            ("a\u{201B}\u{FF0F}b", "a\u{201B}\u{FF0F}b"),
            ("a\u{FF0F}b", "a\u{FF0F}b"),
            ("a\u{2400}b", "a\u{2400}b"),
            ("x\u{7F}y", "x\u{2421}y"),
            ("\u{FF0E}", "\u{FF0E}"),
        ] {
            assert_eq!(on_disk(listed, false), disk, "{listed}");
        }
        assert_eq!(on_disk("a\u{201B}\u{201B}b", true), "a\u{201B}\u{201B}b");
        // On a server too, with rclone 1.76 and newer and no encoding given.
        for (version, encoding, on_server) in [
            ("v1.75.2", "", "/x/a\u{240A}b"),
            ("v1.76.0", "", "/x/a\nb"),
            ("v1.76.0", ",encoding='Slash,Del,Ctl,Dot'", "/x/a\u{240A}b"),
        ] {
            let backend = FakeBackend::new(move |_, _| Ok(json!({ "version": version })));
            let sftp = resolve(&backend, &format!(":sftp,ssh=ssh{encoding}:/x")).unwrap();
            assert_eq!(sftp.path("/x", "a\u{240A}b"), on_server, "{version}{encoding}");
        }
    }
}
