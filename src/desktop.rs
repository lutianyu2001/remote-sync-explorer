//! The desktop of whoever sits at the terminal: opening a link in their browser, and
//! copying text to their clipboard through the terminal.

use std::process::{Command, Stdio};

use crate::rclone::obscure::base64_url_encode;

/// What opens a link in a browser on this machine; `None` where nothing would show, as
/// over ssh.
pub fn opener() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        return std::env::var_os("SSH_CONNECTION").is_none().then_some("open");
    }
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    (set("WAYLAND_DISPLAY") || set("DISPLAY")).then_some("xdg-open")
}

/// Opens `link` with `opener`, without waiting for it.
///
/// # Errors
/// Fails when it is no link [`link`] finds, or the opener cannot be started.
pub fn open(opener: &str, link: &str) -> std::io::Result<()> {
    if self::link(link) != Some(link) {
        return Err(std::io::Error::other("not a web link"));
    }
    let mut child = Command::new(opener)
        .arg(link)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The first web link in `text`: `http://` or `https://` up to a space, a quote or an
/// angle bracket, without the punctuation that ends a sentence. Only visible ASCII, as a
/// link is when it is written out, so that it can neither be read as an option by what
/// opens it nor look like another one.
pub fn link(text: &str) -> Option<&str> {
    let start = ["https://", "http://"].iter().filter_map(|s| text.find(s)).min()?;
    let rest = &text[start..];
    let ends = |c: char| !c.is_ascii_graphic() || matches!(c, '"' | '\'' | '<' | '>' | '`');
    let link = &rest[..rest.find(ends).unwrap_or(rest.len())];
    let link = link.trim_end_matches(['.', ',', ';', ':', '!', ')', ']', '}']);
    (link.len() > link.find("://")? + 3).then_some(link)
}

/// What a terminal takes as "copy `text` to the clipboard" (OSC 52).
pub fn copy_sequence(text: &str) -> String {
    let mut encoded = base64_url_encode(text.as_bytes()).replace('-', "+").replace('_', "/");
    while !encoded.len().is_multiple_of(4) {
        encoded.push('=');
    }
    format!("\x1b]52;c;{encoded}\x07")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_found_in_what_a_server_says() {
        let prompt = "(me@box) \n====\n  Open: https://sso.example/realms/x/device?user_code=AB-CD\n\
                      Code: AB-CD\n\nPress ENTER: ";
        assert_eq!(link(prompt), Some("https://sso.example/realms/x/device?user_code=AB-CD"));
        assert_eq!(link("see <http://a.example/b>."), Some("http://a.example/b"));
        assert_eq!(link("(at https://a.example/b)."), Some("https://a.example/b"));
        assert_eq!(link("https://a.example/\x1b]52;c;x"), Some("https://a.example/"));
        assert_eq!(link("https://еxample.org"), None, "a Cyrillic letter");
        assert_eq!(link("me@box's password:"), None);
        assert_eq!(link("https:// file:///etc/passwd"), None);
    }

    #[test]
    fn only_links_are_opened() {
        for no in ["file:///etc/passwd", "--help", "https://a.example/ b", "javascript:x"] {
            assert!(open("/no/such/opener", no).unwrap_err().to_string().contains("web link"));
        }
    }

    #[test]
    fn the_clipboard_gets_padded_standard_base64() {
        assert_eq!(copy_sequence("a"), "\x1b]52;c;YQ==\x07");
        assert_eq!(copy_sequence("??>~~"), "\x1b]52;c;Pz8+fn4=\x07");
    }
}
