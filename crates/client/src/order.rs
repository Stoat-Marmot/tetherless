//! Where each message goes in the chat.
//!
//! Devices with the same messages must show them in the same order, whatever order they arrived in.
//! So a message's place depends only on the messages themselves, and never on when or how they came.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tetherless_core::MemberId;
use tetherless_store::rusqlite;

/// How many of the latest messages each new one names. It goes below the last of them, and so below
/// everything else its sender had.
pub const MAX_AFTER: usize = 8;

/// A message counts as late if something below it was already here this many seconds earlier.
const LATE_SECONDS: i64 = 60;

/// Names one message. It covers everything in it, including what it names itself, so no two messages
/// can ever each claim to come after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Tag(pub [u8; 32]);

/// A text message as its author wrote it. The ID must stay first: the database finds copies of a
/// message by how it starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub id: [u8; 16],
    pub sent: u64,
    /// The latest messages the author's app had.
    pub after: Vec<Tag>,
    pub text: String,
}

impl Text {
    pub fn tag(&self, author: MemberId) -> Tag {
        let whole = postcard::to_allocvec(self).expect("a message always encodes");
        let hash = Sha256::new_with_prefix(b"tetherless/message/0\0")
            .chain_update(author.0)
            .chain_update(whole);
        Tag(hash.finalize().into())
    }
}

/// Messages are shown from the lowest place to the highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    /// When it was written, or the time of a message it comes after if that is later.
    pub at: i64,
    /// Counts up along messages that got their time from the one before.
    pub turn: i64,
    /// Both of these only settle ties.
    pub sent: i64,
    pub tag: Tag,
}

impl Place {
    fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            at: row.get(0)?,
            turn: row.get(1)?,
            sent: row.get(2)?,
            tag: Tag(row.get(3)?),
        })
    }

    /// Moves down, if needed, to be below `other`.
    fn go_below(&mut self, other: &Self) {
        (self.at, self.turn) = (self.at, self.turn).max((other.at, other.turn + 1));
    }
}

/// Where a new message was put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    pub number: i64,
    pub late: bool,
}

/// The latest messages that no other one names yet. A new message names these.
pub fn newest(db: &Connection) -> rusqlite::Result<Vec<Tag>> {
    db.prepare_cached(
        "SELECT tag FROM messages WHERE newest = 1
         ORDER BY at DESC, turn DESC, sent DESC, tag DESC LIMIT ?1",
    )?
    .query_map([MAX_AFTER as i64], |r| r.get(0).map(Tag))?
    .collect()
}

/// Saves a message in its place. Returns nothing if we already had it.
pub fn add(
    db: &Connection,
    author: MemberId,
    message: &Text,
    arrived: u64,
) -> rusqlite::Result<Option<Added>> {
    let have = "SELECT EXISTS (SELECT 1 FROM messages WHERE author = ?1 AND id = ?2)";
    if db.query_row(have, params![author.0, message.id], |r| r.get(0))? {
        return Ok(None);
    }
    let sent = i64::try_from(message.sent).unwrap_or(i64::MAX);
    let mut place = Place {
        at: sent,
        turn: 0,
        sent,
        tag: message.tag(author),
    };
    for before in &message.after {
        let found = db
            .prepare_cached("SELECT at, turn, sent, tag FROM messages WHERE tag = ?1")?
            .query_row([before.0], Place::read)
            .optional()?;
        if let Some(found) = found {
            place.go_below(&found);
            db.execute("UPDATE messages SET newest = 0 WHERE tag = ?1", [before.0])?;
        }
        db.execute(
            "INSERT OR IGNORE INTO follows (before, tag) VALUES (?1, ?2)",
            [before.0, place.tag.0],
        )?;
    }
    let arrived = i64::try_from(arrived).unwrap_or(i64::MAX);
    let late: bool = db
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM messages
             WHERE (at, turn, sent, tag) > (?1, ?2, ?3, ?4) AND arrived <= ?5)",
        )?
        .query_row(
            params![
                place.at,
                place.turn,
                sent,
                place.tag.0,
                arrived.saturating_sub(LATE_SECONDS)
            ],
            |r| r.get(0),
        )?;
    db.execute(
        "INSERT INTO messages (author, id, sent, text, tag, at, turn, arrived, late, newest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
             NOT EXISTS (SELECT 1 FROM follows WHERE before = ?5))",
        params![
            author.0,
            message.id,
            sent,
            message.text,
            place.tag.0,
            place.at,
            place.turn,
            arrived,
            late
        ],
    )?;
    let number = db.last_insert_rowid();
    move_followers(db, place)?;
    Ok(Some(Added { number, late }))
}

/// Moves whatever names this message below it, then whatever names those, and so on.
fn move_followers(db: &Connection, first: Place) -> rusqlite::Result<()> {
    // Highest first, by where they are now. Whatever names a message is below it, so by the time we
    // reach one, everything it comes after has been moved, and each moves only once.
    let mut waiting = BTreeMap::from([(first, first)]);
    while let Some((old, above)) = waiting.pop_first() {
        // Saved only now, when it is final. Until then the database has the old place, which is how
        // we find the one that is waiting.
        if above != old {
            db.prepare_cached("UPDATE messages SET at = ?2, turn = ?3 WHERE tag = ?1")?
                .execute(params![above.tag.0, above.at, above.turn])?;
        }
        let followers: Vec<Place> = db
            .prepare_cached(
                "SELECT at, turn, sent, messages.tag FROM follows
                 JOIN messages ON messages.tag = follows.tag WHERE before = ?1",
            )?
            .query_map([above.tag.0], Place::read)?
            .collect::<Result<_, _>>()?;
        for old in followers {
            let mut new = *waiting.get(&old).unwrap_or(&old);
            new.go_below(&above);
            if new != old {
                waiting.insert(old, new);
            }
        }
    }
    Ok(())
}

/// Where to start reading so that `more` messages come before number `from`, or before the end.
/// Also says whether there are any older ones.
pub fn start(
    db: &Connection,
    from: Option<i64>,
    more: usize,
) -> rusqlite::Result<(Option<Place>, bool)> {
    let from = match from {
        Some(number) => db
            .query_row(
                "SELECT at, turn, sent, tag FROM messages WHERE seq = ?1",
                [number],
                Place::read,
            )
            .optional()?,
        None => None,
    };
    let sql = |which| {
        format!(
            "SELECT at, turn, sent, tag FROM messages {which}
             ORDER BY at DESC, turn DESC, sent DESC, tag DESC LIMIT ?1"
        )
    };
    let limit = i64::try_from(more).unwrap_or(i64::MAX).saturating_add(1);
    let mut older: Vec<Place> = match &from {
        Some(p) => db
            .prepare_cached(&sql("WHERE (at, turn, sent, tag) < (?2, ?3, ?4, ?5)"))?
            .query_map(params![limit, p.at, p.turn, p.sent, p.tag.0], Place::read)?
            .collect::<Result<_, _>>()?,
        None => db
            .prepare_cached(&sql(""))?
            .query_map([limit], Place::read)?
            .collect::<Result<_, _>>()?,
    };
    let any_left = older.len() > more;
    older.truncate(more);
    Ok((older.last().copied().or(from), any_left))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const ANN: MemberId = MemberId([1; 32]);
    const BEN: MemberId = MemberId([2; 32]);

    /// Only the tables, in memory, since the random test makes hundreds.
    fn new() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../store/src/schema.sql"))
            .unwrap();
        db
    }

    fn write(n: u32, sent: u64, after: Vec<Tag>) -> Text {
        let mut id = [0; 16];
        id[..4].copy_from_slice(&n.to_be_bytes());
        let text = n.to_string();
        Text {
            id,
            sent,
            after,
            text,
        }
    }

    fn shown(db: &Connection) -> Vec<String> {
        db.prepare("SELECT text FROM messages ORDER BY at, turn, sent, tag")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Both wrote in the same second, before either had the other's.
    #[test]
    fn a_tie_is_settled_the_same_way_everywhere() {
        let messages = [(ANN, write(1, 100, vec![])), (BEN, write(2, 100, vec![]))];
        let (a, b) = (new(), new());
        for (author, m) in &messages {
            add(&a, *author, m, 100).unwrap().unwrap();
        }
        for (author, m) in messages.iter().rev() {
            add(&b, *author, m, 100).unwrap().unwrap();
        }
        assert_eq!(shown(&a), shown(&b));
    }

    /// The clock of whoever answers is an hour slow, and the question arrives last.
    #[test]
    fn an_answer_goes_below_its_question() {
        let question = write(1, 5000, vec![]);
        let answer = write(2, 1400, vec![question.tag(ANN)]);
        let later = write(3, 1400, vec![answer.tag(BEN)]);
        let db = new();
        add(&db, BEN, &later, 1).unwrap();
        add(&db, BEN, &answer, 1).unwrap();
        add(&db, ANN, &question, 1).unwrap();
        assert_eq!(shown(&db), ["1", "2", "3"]);
        assert_eq!(newest(&db).unwrap(), [later.tag(BEN)]);
    }

    #[test]
    fn only_what_went_above_older_arrivals_is_late() {
        let db = new();
        let put = |n, sent, arrived| {
            let m = write(n, sent, vec![]);
            add(&db, ANN, &m, arrived).unwrap().unwrap().late
        };
        assert!(!put(1, 1000, 1000));
        assert!(!put(2, 990, 1059), "arrived within a minute");
        assert!(put(3, 995, 1060));
        assert!(!put(4, 1001, 9000), "nothing is below it");
    }

    #[test]
    fn a_message_counts_once() {
        let db = new();
        let m = write(1, 5, vec![]);
        assert!(add(&db, ANN, &m, 5).unwrap().is_some());
        assert!(add(&db, ANN, &m, 6).unwrap().is_none());
        assert!(add(&db, BEN, &m, 6).unwrap().is_some(), "someone else's");
    }

    /// A wrong or false time must not overflow anything, or move what does not follow it.
    #[test]
    fn a_time_at_the_end_of_the_calendar_is_safe() {
        let db = new();
        let far = write(1, u64::MAX, vec![]);
        add(&db, ANN, &far, 10).unwrap();
        add(&db, BEN, &write(2, 11, vec![far.tag(ANN)]), 11).unwrap();
        add(&db, BEN, &write(3, 12, vec![]), 12).unwrap();
        assert_eq!(shown(&db), ["3", "1", "2"]);
    }

    #[test]
    fn pages_join_up_with_nothing_missing_or_repeated() {
        let db = new();
        for n in 0..25 {
            // Several share a time.
            add(&db, ANN, &write(n, u64::from(n / 4), vec![]), 0).unwrap();
        }
        let all: Vec<(i64, Place)> = db
            .prepare("SELECT at, turn, sent, tag, seq FROM messages ORDER BY at, turn, sent, tag")
            .unwrap()
            .query_map([], |r| Ok((r.get(4)?, Place::read(r)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let place = |wanted: Place| all.iter().position(|(_, p)| *p == wanted).unwrap();
        let mut from = None;
        for (at, older) in [(15, true), (5, true), (0, false), (0, false)] {
            let (start, any) = start(&db, from, 10).unwrap();
            assert_eq!((place(start.unwrap()), any), (at, older));
            from = start.map(|s| all[place(s)].0);
        }
        let empty = new();
        let (first, older) = start(&db, None, usize::MAX).unwrap();
        assert_eq!((place(first.unwrap()), older), (0, false), "everything");
        assert_eq!(start(&empty, None, 10).unwrap(), (None, false));
    }

    /// Each names the two before it, and the first arrives last. Otherwise a long chat could take
    /// very long to rearrange.
    #[test]
    fn each_message_moves_only_once() {
        let mut all: Vec<Text> = Vec::new();
        for n in 0..12 {
            let after = all.iter().rev().take(2).map(|m| m.tag(ANN)).collect();
            all.push(write(n, if n == 0 { 1000 } else { n.into() }, after));
        }
        let db = new();
        for m in &all[1..] {
            add(&db, ANN, m, 0).unwrap();
        }
        let before = db.total_changes();
        add(&db, ANN, &all[0], 0).unwrap();
        assert_eq!(db.total_changes() - before, 12, "one added and 11 moved");
    }

    proptest! {
        /// Each message follows some that came before it, with any clock at all. Whatever order they
        /// arrive in, everyone ends up with the same chat, and nothing is above what it follows.
        #[test]
        fn any_order_of_arrival_gives_the_same_chat(
            chat in prop::collection::vec(
                (0u64..6, prop::collection::vec(any::<prop::sample::Index>(), 0..3)), 1..14),
            mix in any::<[u32; 14]>(),
        ) {
            let mut all: Vec<Text> = Vec::new();
            for (n, (sent, after)) in chat.iter().enumerate() {
                let after = after.iter().filter(|_| n > 0);
                let after = after.map(|i| all[i.index(n)].tag(ANN)).collect();
                all.push(write(n as u32, *sent, after));
            }
            let mut mixed: Vec<_> = all.iter().collect();
            mixed.sort_by_key(|m| mix[m.text.parse::<usize>().unwrap()]);
            let (a, b) = (new(), new());
            for m in &all {
                add(&a, ANN, m, 0).unwrap();
            }
            for m in mixed {
                add(&b, ANN, m, 0).unwrap();
            }
            let order = shown(&a);
            prop_assert_eq!(&order, &shown(&b));
            prop_assert_eq!(newest(&a).unwrap(), newest(&b).unwrap());
            let at = |t: &Tag| {
                let of = all.iter().find(|m| m.tag(ANN) == *t).unwrap();
                order.iter().position(|o| *o == of.text).unwrap()
            };
            for m in &all {
                for before in &m.after {
                    prop_assert!(at(before) < at(&m.tag(ANN)));
                }
            }
        }
    }
}
