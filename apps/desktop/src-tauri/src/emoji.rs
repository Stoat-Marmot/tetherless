//! The skin tone they picked and the emoji they used last, so the window can offer them again.

use serde::{Deserialize, Serialize};
use tetherless_client::{Error, Node};

/// How many of the last ones are kept. Three rows.
pub const RECENT: usize = 24;
/// The longest ones, of a couple with skin tones, have about half of this.
const LONGEST: usize = 64;
/// How many skin tones there are, besides none.
const TONES: u8 = 5;

/// Saved in the encrypted profile, until the group is deleted. Never sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emoji {
    pub tone: u8,
    /// The last one first.
    pub recent: Vec<String>,
}

/// Saves what they changed, if anything, and returns what is saved then.
pub fn change(node: &Node, used: Option<String>, tone: Option<u8>) -> Result<Emoji, Error> {
    node.with(|e| {
        // If it makes no sense, it starts again. There is little to lose.
        let saved: Emoji = e
            .emoji()?
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut now = saved.clone();
        now.tone = tone.unwrap_or(now.tone);
        if let Some(used) = used {
            now.recent.retain(|one| *one != used);
            now.recent.insert(0, used);
        }
        now.recent
            .retain(|one| !one.is_empty() && one.len() <= LONGEST);
        now.recent.truncate(RECENT);
        if now.tone > TONES {
            now.tone = 0;
        }
        if now != saved {
            e.save_emoji(&serde_json::to_vec(&now).expect("emoji always encode"))?;
        }
        Ok(now)
    })
}
