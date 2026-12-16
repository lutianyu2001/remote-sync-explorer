//! The desktop of whoever sits at the terminal: copying text to their clipboard through
//! the terminal.

use crate::rclone::obscure::base64_url_encode;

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
    fn the_clipboard_gets_padded_standard_base64() {
        assert_eq!(copy_sequence("a"), "\x1b]52;c;YQ==\x07");
        assert_eq!(copy_sequence("??>~~"), "\x1b]52;c;Pz8+fn4=\x07");
    }
}
