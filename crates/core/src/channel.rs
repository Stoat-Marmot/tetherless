//! Channels, which are part of the signed log like the members are.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Most channels a community can have at one time.
pub const MAX_CHANNELS: usize = 50;
/// Longest name, in characters.
pub const MAX_CHANNEL_NAME: usize = 32;

/// Chosen at random when a channel is made, so it stays the same if the name changes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ChannelId(pub [u8; 16]);

impl ChannelId {
    /// Every community has this one from the start, and it cannot be deleted. Messages from before
    /// there were channels are in it.
    pub const GENERAL: Self = Self([0; 16]);
}

impl fmt::Debug for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChannelId(")?;
        self.0[..4].iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        write!(f, ")")
    }
}

/// What a channel is for. A new kind needs a new version of the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelKind {
    Text,
}

/// Whose keys protect what is in a channel. A new kind needs a new version of the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelKeys {
    /// The community's own group, so every member can read it.
    Community,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    pub name: String,
    pub kind: ChannelKind,
    pub keys: ChannelKeys,
}

impl Channel {
    pub fn text(id: ChannelId, name: &str) -> Self {
        Self {
            id,
            name: name.into(),
            kind: ChannelKind::Text,
            keys: ChannelKeys::Community,
        }
    }

    pub(crate) fn general() -> Self {
        Self::text(ChannelId::GENERAL, "general")
    }
}

/// Whether to let someone give a channel this name.
pub fn is_channel_name(name: &str) -> bool {
    is_allowed_name(name) && name.chars().any(char::is_alphanumeric)
}

/// Whether someone can call themselves this. Nobody can hide anything in it either.
pub fn is_person_name(name: &str) -> bool {
    is_channel_name(name)
}

/// Whether a step may give a channel this name. Everyone sees it, so an admin must not be able to use
/// it to draw over other things, turn text around, or hide something in it.
///
/// Every app must agree on this, whatever it was built with, or the group would split. So this uses
/// only fixed lists. What Rust knows about letters changes when Unicode adds some.
pub(crate) fn is_allowed_name(name: &str) -> bool {
    let mut marks = 0;
    let piled_up = name.chars().any(|c| {
        marks = if is_mark(c) { marks + 1 } else { 0 };
        marks > MAX_MARKS
    });
    let length = name.chars().count();
    (1..=MAX_CHANNEL_NAME).contains(&length)
        && !name.starts_with(' ')
        && !name.ends_with(' ')
        && !name.chars().any(is_unseen)
        && !piled_up
}

/// Some languages put two on a letter. Many would draw over the lines above and below.
const MAX_MARKS: usize = 3;

/// Marks that are drawn on the letter before.
fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}')
}

/// Characters that cannot be seen, take no room, or change the direction of what is around them.
fn is_unseen(c: char) -> bool {
    matches!(c,
            '\0'..='\u{1f}' | '\u{7f}'..='\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{2800}' | '\u{3000}'
            | '\u{13430}'..='\u{1345f}' | '\u{1bca0}'..='\u{1bca3}'
            | '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0e}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_that_can_be_seen_are_allowed() {
        let long = "a".repeat(MAX_CHANNEL_NAME);
        for name in ["plans", "film night 2", "Größe", "計画", "🎮 games", &long] {
            assert!(is_channel_name(name), "{name:?}");
        }
        // Nothing is wrong with it in a step, since newer apps may know more letters.
        assert!(is_allowed_name("...") && !is_channel_name("..."));
        assert!(is_channel_name("e\u{323}\u{302}\u{301}"));
        let longer = "a".repeat(MAX_CHANNEL_NAME + 1);
        for name in [
            "",
            " ",
            " plans",
            "plans ",
            "a\nb",
            "a\tb",
            "a\u{202e}b",
            "a\u{200b}b",
            "\u{3164}",
            "a\u{2028}b",
            "a\u{a0}b",
            "...",
            "a\u{2800}",
            "a\u{3000}b",
            "a\u{13430}",
            "a\u{1bca0}",
            "e\u{301}\u{301}\u{301}\u{301}",
            &longer,
        ] {
            assert!(!is_channel_name(name), "{name:?}");
        }
    }
}
