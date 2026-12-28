//! Making other people's text and IDs safe to show.

use tetherless_core::MemberId;

/// Other people's text could control a terminal or change the direction of a line.
pub fn printable(text: &str) -> String {
    let reorders = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || reorders(*c)))
        .collect()
}

/// Long enough that nobody can make an identity that looks the same.
pub fn short(id: MemberId) -> String {
    id.0[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_harmless_characters_are_kept() {
        assert_eq!(
            printable("rent\t120\n\u{1b}[2J\r\u{202e}ok\u{7}"),
            "rent\t120\n[2Jok"
        );
    }
}
