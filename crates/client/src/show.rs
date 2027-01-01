//! Making other people's text and IDs safe to show.

use std::collections::{BTreeMap, BTreeSet};

use tetherless_core::MemberId;

/// Other people's text could control a terminal or change the direction of a line.
pub fn printable(text: &str) -> String {
    let reorders = |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || reorders(*c)))
        .collect()
}

/// How many letters and digits `short` has.
const SHORT: usize = 16;

/// Long enough that nobody can make an identity that looks the same.
pub fn short(id: MemberId) -> String {
    id.0[..SHORT / 2]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// How a message names someone. The code is sent and not a name, since each person may call them
/// something else, and a private nickname must stay private.
pub fn mention(id: MemberId) -> String {
    format!("@{}", short(id))
}

/// Whom of these people a text names.
pub fn named_in<'a>(text: &str, people: impl IntoIterator<Item = &'a MemberId>) -> Vec<MemberId> {
    // Found in one pass, or a long text would be read once for every person.
    let codes: BTreeSet<&str> = text
        .match_indices('@')
        .filter_map(|(at, _)| text.get(at + 1..at + 1 + SHORT))
        .collect();
    let mut people: Vec<_> = people.into_iter().copied().collect();
    people.retain(|id| !codes.is_empty() && codes.contains(short(*id).as_str()));
    people
}

/// The text with names where it names these people.
pub fn with_names(text: &str, people: &[(MemberId, String)]) -> String {
    let names: BTreeMap<String, &str> = people.iter().map(|(id, n)| (short(*id), &**n)).collect();
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, after) = rest.split_at(at + 1);
        out += before;
        rest = after;
        if let Some(name) = after.get(..SHORT).and_then(|code| names.get(code)) {
            out += name;
            rest = &after[SHORT..];
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_put_where_people_are_named() {
        let (ann, ben) = (MemberId([0xaa; 32]), MemberId([0xbb; 32]));
        let text = format!("@ @@{}, {}é {}", short(ann), mention(ben), short(ann));
        assert_eq!(named_in(&text, &[ann, ben]), [ann, ben]);
        assert_eq!(named_in(&mention(ben), &[ann, ben]), [ben]);
        assert_eq!(named_in("@aaaaaaaaaaaaaaa", &[ann]), []);
        assert_eq!(named_in("@aaaaaaaaaaaaaaé", &[ann]), []);
        // A name that looks like a code is not replaced again.
        let people = [(ann, mention(ben)), (ben, "Ben".into())];
        let named = format!("@ @@{}, @Benéß {}", mention(ben), short(ann));
        assert_eq!(with_names(&text.replace('é', "éß"), &people), named);
        assert_eq!(with_names(&text, &[]), text);
    }

    #[test]
    fn only_harmless_characters_are_kept() {
        assert_eq!(
            printable("rent\t120\n\u{1b}[2J\r\u{202e}ok\u{7}"),
            "rent\t120\n[2Jok"
        );
    }
}
