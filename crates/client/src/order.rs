//! Where each message goes in the chat.
//!
//! Devices with the same messages must show them in the same order, whatever order they arrived in.
//! So a message's place depends only on the messages themselves, and never on when or how they came.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tetherless_core::{ChannelId, MemberId};
use tetherless_store::rusqlite;

/// How many of the latest messages each new one names. It goes below the last of them, and so below
/// everything else its sender had.
pub const MAX_AFTER: usize = 8;

/// A message counts as late if something below it was already here this many seconds earlier.
const LATE_SECONDS: i64 = 60;

/// A date is wrong if someone who had the message wrote this many seconds before it. With less,
/// someone whose own clock is a few days slow would seem to prove that everyone else's is wrong.
const WRONG_SECONDS: i64 = 7 * 24 * 60 * 60;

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
    /// The latest time among other people's messages that the author's app had, or when they were
    /// invited if it had none. If `sent` turns out to be wrong, this is used instead. Whoever made
    /// the group may have neither, and then their message was one of the first.
    pub seen: Option<u64>,
    /// The latest messages the author's app had.
    pub after: Vec<Tag>,
    pub text: String,
}

impl Text {
    /// For plain text, which is always in the first channel.
    pub fn tag(&self, author: MemberId) -> Tag {
        self.hash(Sha256::new_with_prefix(b"tetherless/message/0\0"), author)
    }

    /// For the text of every other kind of message. The channel is part of it. Otherwise an altered
    /// app could send one text as two kinds or to two channels, and each person would see only the
    /// one that reached them first.
    pub fn tag_in(&self, channel: ChannelId, author: MemberId) -> Tag {
        let start = Sha256::new_with_prefix(b"tetherless/message/1\0").chain_update(channel.0);
        self.hash(start, author)
    }

    fn hash(&self, start: Sha256, author: MemberId) -> Tag {
        let whole = postcard::to_allocvec(self).expect("a message always encodes");
        let hash = start.chain_update(author.0).chain_update(whole);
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

/// What a message says about time.
#[derive(Clone, Copy, Debug)]
struct Dates {
    sent: i64,
    seen: Option<i64>,
    /// Someone who had it wrote long before `sent`.
    wrong: bool,
}

impl Dates {
    fn read(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            sent: row.get(0)?,
            seen: row.get(1)?,
            wrong: row.get(2)?,
        })
    }

    /// When it counts as written.
    fn at(&self) -> i64 {
        if self.wrong {
            self.seen.unwrap_or(0)
        } else {
            self.sent
        }
    }

    /// Whether this one, which names `other`, shows that the date of `other` is wrong.
    ///
    /// Not if it is from before what the author of `other` had seen. Then its own clock is slow.
    fn disproves(&self, other: &Self) -> bool {
        let by = |time: i64| {
            time < other.sent.saturating_sub(WRONG_SECONDS) && time >= other.seen.unwrap_or(0)
        };
        // Someone whose clock is ahead may write several in a row, so what is known about the last
        // of them counts for those before it. `sent` still counts too, or what one message shows
        // could change, and then the order would depend on what arrived first.
        by(self.sent) || by(self.at())
    }
}

/// Where a new message was put.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub number: i64,
    pub late: bool,
    /// Messages that this one moved up past others that were here long before them, since their dates
    /// were wrong. To the person that is the same as arriving late.
    pub moved: Vec<i64>,
}

/// The latest messages in a channel that no other one names yet. A new message names these.
pub fn newest(db: &Connection, channel: ChannelId) -> rusqlite::Result<Vec<Tag>> {
    db.prepare_cached(
        "SELECT tag FROM messages WHERE newest = 1 AND channel = ?2
         ORDER BY at DESC, turn DESC, sent DESC, tag DESC LIMIT ?1",
    )?
    .query_map(params![MAX_AFTER as i64, channel.0], |r| r.get(0).map(Tag))?
    .collect()
}

/// The latest time among messages from anyone but `me`, in any channel.
pub fn seen(db: &Connection, me: MemberId) -> rusqlite::Result<Option<u64>> {
    // Looks up each author in turn, so it does not read the messages of someone who wrote thousands.
    let latest: Option<i64> = db
        .prepare_cached(
            "WITH RECURSIVE who (person) AS (
                 SELECT min(author) FROM messages
                 UNION ALL
                 SELECT (SELECT min(author) FROM messages WHERE author > person)
                 FROM who WHERE person IS NOT NULL)
             SELECT max((SELECT max(at) FROM messages WHERE author = person))
             FROM who WHERE person IS NOT NULL AND person != ?1",
        )?
        .query_row([me.0], |r| r.get(0))?;
    Ok(latest.map(|at| at as u64))
}

/// Saves a message in its place, under its `tag`. Returns nothing if we already had it.
///
/// An altered app can send two different messages with one ID. Both are kept, or people would see
/// whichever reached them first.
///
/// Only messages in the same channel count for its place.
pub fn add(
    db: &Connection,
    channel: ChannelId,
    author: MemberId,
    message: &Text,
    tag: Tag,
    arrived: u64,
) -> rusqlite::Result<Option<Added>> {
    let have = "SELECT EXISTS (SELECT 1 FROM messages WHERE tag = ?1)";
    if db.query_row(have, [tag.0], |r| r.get(0))? {
        return Ok(None);
    }
    for before in &message.after {
        db.prepare_cached(
            "INSERT OR IGNORE INTO follows (before, tag, channel) VALUES (?1, ?2, ?3)",
        )?
        .execute(params![before.0, tag.0, channel.0])?;
        db.prepare_cached(
            "UPDATE messages SET newest = 0 WHERE tag = ?1 AND newest = 1 AND channel = ?2",
        )?
        .execute(params![before.0, channel.0])?;
    }
    let time = |t: u64| i64::try_from(t).unwrap_or(i64::MAX);
    let mut dates = Dates {
        sent: time(message.sent),
        seen: message.seen.map(time),
        wrong: false,
    };
    dates.wrong = db
        .prepare_cached(
            "SELECT sent, seen, wrong FROM follows
             JOIN messages ON messages.tag = follows.tag
             WHERE before = ?1 AND follows.channel = ?2",
        )?
        .query_map(params![tag.0, channel.0], Dates::read)?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|follower| follower.disproves(&dates));
    // Before this one has a place, so that all the others are still in order among themselves.
    let corrected = correct_dates(db, channel, tag, dates)?;
    let mut moved = BTreeMap::new();
    place_again(db, channel, corrected, &mut moved)?;

    let place = work_out(db, channel, tag, dates)?;
    let arrived = time(arrived);
    db.prepare_cached(
        "INSERT INTO messages
             (author, id, sent, seen, wrong, text, tag, at, turn, arrived, channel, newest)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
             NOT EXISTS (SELECT 1 FROM follows WHERE before = ?7 AND channel = ?11))",
    )?
    .execute(params![
        author.0,
        message.id,
        dates.sent,
        dates.seen,
        dates.wrong,
        message.text,
        tag.0,
        place.at,
        place.turn,
        arrived,
        channel.0
    ])?;
    let number = db.last_insert_rowid();
    let below = followers(db, channel, tag)?.into_iter().collect();
    place_again(db, channel, below, &mut moved)?;

    // Only now, since the messages below it may have been above it before they moved.
    let late = is_late(db, channel, place, arrived)?;
    if late {
        db.prepare_cached("UPDATE messages SET late = 1 WHERE seq = ?1")?
            .execute([number])?;
    }
    Ok(Some(Added {
        number,
        late,
        moved: moved_up(db, channel, moved)?,
    }))
}

/// Which of these are above something now that was here well before them, and were not before.
/// `moved` says where each was.
fn moved_up(
    db: &Connection,
    channel: ChannelId,
    moved: BTreeMap<Tag, Place>,
) -> rusqlite::Result<Vec<i64>> {
    let mut up: Vec<(i64, i64, Place)> = Vec::new();
    for (tag, old) in moved {
        let (now, arrived, number) = db
            .prepare_cached(
                "SELECT at, turn, sent, tag, arrived, seq FROM messages WHERE tag = ?1",
            )?
            .query_row([tag.0], |r| Ok((Place::read(r)?, r.get(4)?, r.get(5)?)))?;
        if now < old {
            up.push((arrived, number, now));
        }
    }
    // The last to arrive first. The lowest message that was here before one of them is then never
    // below the one for the message before it, so nothing is read twice, however many moved.
    up.sort_by_key(|(arrived, ..)| std::cmp::Reverse(*arrived));
    let mut lowest = Place {
        at: i64::MAX,
        turn: i64::MAX,
        sent: i64::MAX,
        tag: Tag([u8::MAX; 32]),
    };
    let mut late = Vec::new();
    for (arrived, number, now) in up {
        let before = db
            .prepare_cached(
                "SELECT at, turn, sent, tag FROM messages
                 WHERE channel = ?6 AND (at, turn, sent, tag) <= (?1, ?2, ?3, ?4)
                 AND arrived <= ?5
                 ORDER BY at DESC, turn DESC, sent DESC, tag DESC LIMIT 1",
            )?
            .query_row(
                params![
                    lowest.at,
                    lowest.turn,
                    lowest.sent,
                    lowest.tag.0,
                    arrived.saturating_sub(LATE_SECONDS),
                    channel.0
                ],
                Place::read,
            )
            .optional()?;
        let Some(before) = before else { break };
        lowest = before;
        if now < lowest {
            late.push(number);
        }
    }
    Ok(late)
}

/// Whether something below this place was here well before `arrived`.
fn is_late(
    db: &Connection,
    channel: ChannelId,
    place: Place,
    arrived: i64,
) -> rusqlite::Result<bool> {
    db.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM messages
         WHERE channel = ?6 AND (at, turn, sent, tag) > (?1, ?2, ?3, ?4) AND arrived <= ?5)",
    )?
    .query_row(
        params![
            place.at,
            place.turn,
            place.sent,
            place.tag.0,
            arrived.saturating_sub(LATE_SECONDS),
            channel.0
        ],
        |r| r.get(0),
    )
}

/// Marks the messages whose date is shown to be wrong by a new one, or by another of these. Returns
/// where they are now.
fn correct_dates(
    db: &Connection,
    channel: ChannelId,
    tag: Tag,
    dates: Dates,
) -> rusqlite::Result<BTreeSet<Place>> {
    let mut corrected = BTreeSet::new();
    let mut check = vec![(tag, dates)];
    while let Some((tag, dates)) = check.pop() {
        let named: Vec<(Dates, Place)> = db
            .prepare_cached(
                "SELECT at, turn, sent, messages.tag, seen FROM follows
                 CROSS JOIN messages ON messages.tag = before AND messages.channel = follows.channel
                 WHERE follows.tag = ?1 AND follows.channel = ?2 AND wrong = 0",
            )?
            .query_map(params![tag.0, channel.0], |r| {
                let place = Place::read(r)?;
                let dates = Dates {
                    sent: place.sent,
                    seen: r.get(4)?,
                    wrong: false,
                };
                Ok((dates, place))
            })?
            .collect::<Result<_, _>>()?;
        for (mut named, place) in named {
            if dates.disproves(&named) {
                named.wrong = true;
                db.prepare_cached("UPDATE messages SET wrong = 1 WHERE tag = ?1")?
                    .execute([place.tag.0])?;
                corrected.insert(place);
                check.push((place.tag, named));
            }
        }
    }
    Ok(corrected)
}

/// Its place, below everything it names that we have.
fn work_out(
    db: &Connection,
    channel: ChannelId,
    tag: Tag,
    dates: Dates,
) -> rusqlite::Result<Place> {
    let mut place = Place {
        at: dates.at(),
        turn: 0,
        sent: dates.sent,
        tag,
    };
    // `CROSS` keeps SQLite from reading the whole channel first.
    let mut named = db.prepare_cached(
        "SELECT at, turn, sent, messages.tag FROM follows
         CROSS JOIN messages ON messages.tag = before AND messages.channel = follows.channel
         WHERE follows.tag = ?1 AND follows.channel = ?2",
    )?;
    for before in named.query_map(params![tag.0, channel.0], Place::read)? {
        place.go_below(&before?);
    }
    Ok(place)
}

/// Where the messages that name this one are now.
fn followers(db: &Connection, channel: ChannelId, tag: Tag) -> rusqlite::Result<Vec<Place>> {
    db.prepare_cached(
        "SELECT at, turn, sent, messages.tag FROM follows
         JOIN messages ON messages.tag = follows.tag
         WHERE before = ?1 AND follows.channel = ?2",
    )?
    .query_map(params![tag.0, channel.0], Place::read)?
    .collect()
}

/// Works out the places of these again, then of whatever names those that moved, and so on. Notes in
/// `moved` where each was at first.
fn place_again(
    db: &Connection,
    channel: ChannelId,
    mut waiting: BTreeSet<Place>,
    moved: &mut BTreeMap<Tag, Place>,
) -> rusqlite::Result<()> {
    // Highest first, by where they are now. Whatever names a message is below it, so by the time we
    // reach one, everything it comes after has been moved, and each moves only once.
    while let Some(old) = waiting.pop_first() {
        let dates = db
            .prepare_cached("SELECT sent, seen, wrong FROM messages WHERE tag = ?1")?
            .query_row([old.tag.0], Dates::read)?;
        let new = work_out(db, channel, old.tag, dates)?;
        if new != old {
            moved.entry(old.tag).or_insert(old);
            db.prepare_cached("UPDATE messages SET at = ?2, turn = ?3 WHERE tag = ?1")?
                .execute(params![new.tag.0, new.at, new.turn])?;
            waiting.extend(followers(db, channel, old.tag)?);
        }
    }
    Ok(())
}

/// Takes out a message, as if it had never come. Returns when it did.
pub fn take_out(db: &Connection, tag: Tag) -> rusqlite::Result<Option<u64>> {
    let found = db
        .query_row(
            "DELETE FROM messages WHERE tag = ?1 RETURNING channel, arrived",
            [tag.0],
            |r| Ok((ChannelId(r.get(0)?), r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((channel, arrived)) = found else {
        return Ok(None);
    };
    let named: Vec<[u8; 32]> = db
        .prepare("DELETE FROM follows WHERE tag = ?1 RETURNING before")?
        .query_map([tag.0], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for before in named {
        db.execute(
            "UPDATE messages SET newest = 1 WHERE tag = ?1 AND channel = ?2
             AND NOT EXISTS (SELECT 1 FROM follows WHERE before = ?1 AND channel = ?2)",
            params![before, channel.0],
        )?;
    }
    let below = followers(db, channel, tag)?.into_iter().collect();
    place_again(db, channel, below, &mut BTreeMap::new())?;
    Ok(Some(arrived as u64))
}

/// Moves these messages from one channel to another, where only the messages there count for their
/// places. Both channels are then as if each message had always been where it is now.
///
/// All at once, since an altered app can name messages so that moving each by itself would move all the
/// others too.
pub fn move_all(
    db: &Connection,
    tags: &[Tag],
    from: ChannelId,
    to: ChannelId,
) -> rusqlite::Result<()> {
    let moving: BTreeSet<Tag> = tags.iter().copied().collect();
    let mut named = BTreeSet::new();
    let mut left = BTreeSet::new();
    for tag in &moving {
        named.extend(names(db, from, *tag)?.difference(&moving));
        let below = followers(db, from, *tag)?.into_iter().map(|p| p.tag);
        left.extend(below.filter(|tag| !moving.contains(tag)));
    }
    for tag in &moving {
        db.prepare_cached("UPDATE follows SET channel = ?2 WHERE tag = ?1")?
            .execute(params![tag.0, to.0])?;
        db.prepare_cached("UPDATE messages SET channel = ?2, wrong = 0 WHERE tag = ?1")?
            .execute(params![tag.0, to.0])?;
    }

    // What showed that these dates are wrong may be gone. The same goes for what they showed in turn.
    let mut doubted = BTreeSet::new();
    let mut check: Vec<Tag> = named.iter().copied().collect();
    while let Some(tag) = check.pop() {
        let clear = "UPDATE messages SET wrong = 0 WHERE tag = ?1 AND wrong = 1";
        if db.prepare_cached(clear)?.execute([tag.0])? > 0 {
            doubted.insert(tag);
            check.extend(names(db, from, tag)?);
        }
    }
    for tag in &doubted {
        for follower in followers(db, from, *tag)? {
            correct_dates(db, from, follower.tag, dates_of(db, follower.tag)?)?;
        }
    }
    left.extend(doubted);
    place_all(db, from, left)?;
    note_newest(db, from, &named)?;

    let mut affected = moving.clone();
    for tag in &moving {
        for named in correct_dates(db, to, *tag, dates_of(db, *tag)?)? {
            affected.insert(named.tag);
        }
        for follower in followers(db, to, *tag)? {
            for named in correct_dates(db, to, follower.tag, dates_of(db, follower.tag)?)? {
                affected.insert(named.tag);
            }
        }
    }
    place_all(db, to, affected)?;
    let mut ends = moving.clone();
    for tag in &moving {
        ends.extend(names(db, to, *tag)?);
    }
    note_newest(db, to, &ends)
}

/// The messages in this channel that this one names.
fn names(db: &Connection, channel: ChannelId, tag: Tag) -> rusqlite::Result<BTreeSet<Tag>> {
    db.prepare_cached(
        "SELECT before FROM follows
         CROSS JOIN messages ON messages.tag = before AND messages.channel = follows.channel
         WHERE follows.tag = ?1 AND follows.channel = ?2",
    )?
    .query_map(params![tag.0, channel.0], |r| r.get(0).map(Tag))?
    .collect()
}

fn dates_of(db: &Connection, tag: Tag) -> rusqlite::Result<Dates> {
    db.prepare_cached("SELECT sent, seen, wrong FROM messages WHERE tag = ?1")?
        .query_row([tag.0], Dates::read)
}

/// Notes again whether nothing in this channel names these.
fn note_newest(db: &Connection, channel: ChannelId, tags: &BTreeSet<Tag>) -> rusqlite::Result<()> {
    for tag in tags {
        db.prepare_cached(
            "UPDATE messages SET newest =
                 NOT EXISTS (SELECT 1 FROM follows WHERE before = ?1 AND channel = ?2)
             WHERE tag = ?1 AND channel = ?2",
        )?
        .execute(params![tag.0, channel.0])?;
    }
    Ok(())
}

/// Works out the places of these again, and of everything below them, each once. Unlike for
/// `place_again`, the places so far do not have to be in order.
fn place_all(
    db: &Connection,
    channel: ChannelId,
    from: impl IntoIterator<Item = Tag>,
) -> rusqlite::Result<()> {
    let mut found: BTreeSet<Tag> = from.into_iter().collect();
    let mut look: Vec<Tag> = found.iter().copied().collect();
    while let Some(tag) = look.pop() {
        for below in followers(db, channel, tag)? {
            if found.insert(below.tag) {
                look.push(below.tag);
            }
        }
    }
    // How many of the messages that each one names have no place yet.
    let mut waits = BTreeMap::new();
    for tag in &found {
        let count = names(db, channel, *tag)?.intersection(&found).count();
        waits.insert(*tag, count);
    }
    let mut ready: Vec<Tag> = found.into_iter().filter(|tag| waits[tag] == 0).collect();
    while let Some(tag) = ready.pop() {
        let place = work_out(db, channel, tag, dates_of(db, tag)?)?;
        db.prepare_cached(
            "UPDATE messages SET at = ?2, turn = ?3 WHERE tag = ?1 AND (at, turn) != (?2, ?3)",
        )?
        .execute(params![tag.0, place.at, place.turn])?;
        for below in followers(db, channel, tag)? {
            if let Some(count) = waits.get_mut(&below.tag) {
                *count -= 1;
                if *count == 0 {
                    ready.push(below.tag);
                }
            }
        }
    }
    Ok(())
}

/// Part of the chat: where it starts and how long it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub first: Place,
    pub length: usize,
    /// Whether there are any before it.
    pub older: bool,
}

/// Finds up to `before` messages in a channel before number `around`, then that one and up to `after`
/// more. Without `around`, or if it is not in this channel, finds the last `before` messages.
pub fn part(
    db: &Connection,
    channel: ChannelId,
    around: Option<i64>,
    before: usize,
    after: usize,
) -> rusqlite::Result<Option<Part>> {
    let around = match around {
        Some(number) => db
            .query_row(
                "SELECT at, turn, sent, tag FROM messages WHERE seq = ?1 AND channel = ?2",
                params![number, channel.0],
                Place::read,
            )
            .optional()?,
        None => None,
    };
    let sql = |which| {
        format!(
            "SELECT at, turn, sent, tag FROM messages WHERE channel = ?2 {which}
             ORDER BY at DESC, turn DESC, sent DESC, tag DESC LIMIT ?1"
        )
    };
    let limit = i64::try_from(before).unwrap_or(i64::MAX).saturating_add(1);
    let mut found: Vec<Place> = match &around {
        Some(p) => db
            .prepare_cached(&sql("AND (at, turn, sent, tag) < (?3, ?4, ?5, ?6)"))?
            .query_map(
                params![limit, channel.0, p.at, p.turn, p.sent, p.tag.0],
                Place::read,
            )?
            .collect::<Result<_, _>>()?,
        None => db
            .prepare_cached(&sql(""))?
            .query_map(params![limit, channel.0], Place::read)?
            .collect::<Result<_, _>>()?,
    };
    let older = found.len() > before;
    found.truncate(before);
    let rest = around.map_or(0, |_| after.saturating_add(1));
    Ok(found.last().copied().or(around).map(|first| Part {
        first,
        length: found.len().saturating_add(rest),
        older,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const DAY: u64 = 24 * 60 * 60;

    const ANN: MemberId = MemberId([1; 32]);
    const BEN: MemberId = MemberId([2; 32]);
    const OTHER: ChannelId = ChannelId([1; 16]);

    // Most of these need only one channel.
    fn add(db: &Connection, who: MemberId, m: &Text, at: u64) -> rusqlite::Result<Option<Added>> {
        super::add(db, ChannelId::GENERAL, who, m, m.tag(who), at)
    }

    fn newest(db: &Connection) -> rusqlite::Result<Vec<Tag>> {
        super::newest(db, ChannelId::GENERAL)
    }

    fn part(
        db: &Connection,
        around: Option<i64>,
        before: usize,
        after: usize,
    ) -> rusqlite::Result<Option<Part>> {
        super::part(db, ChannelId::GENERAL, around, before, after)
    }

    /// An altered app can name messages from another channel. If that did anything, deleting one
    /// channel would change the order in the other.
    #[test]
    fn channels_have_nothing_to_do_with_each_other() {
        let first = write(1, 100 * DAY, vec![]);
        // By its date, it would show that the first one is wrong, and go below it.
        let other = answer(2, 50 * DAY, 0, &[&first]);
        let last = write(3, 60 * DAY, vec![other.tag(ANN)]);
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
            let db = new();
            for n in order {
                let (m, channel) = [
                    (&first, ChannelId::GENERAL),
                    (&other, OTHER),
                    (&last, ChannelId::GENERAL),
                ][n];
                super::add(&db, channel, ANN, m, m.tag(ANN), 200 * DAY)
                    .unwrap()
                    .unwrap();
            }
            assert_eq!(shown(&db), ["2", "3", "1"], "each by its own date");
            let mut open = newest(&db).unwrap();
            open.sort();
            let mut both = vec![first.tag(ANN), last.tag(ANN)];
            both.sort();
            assert_eq!(open, both);
            assert_eq!(super::newest(&db, OTHER).unwrap(), [other.tag(ANN)]);
            assert_eq!(part(&db, None, 10, 0).unwrap().unwrap().length, 2);
            // Number 2 is in another channel, or the last one is shown instead.
            let number = "SELECT seq FROM messages WHERE tag = ?1";
            let number = db.query_row(number, [other.tag(ANN).0], |r| r.get(0));
            let around = part(&db, Some(number.unwrap()), 10, 0).unwrap().unwrap();
            assert_eq!(around, part(&db, None, 10, 0).unwrap().unwrap());
        }
    }

    #[test]
    fn taking_a_message_out_leaves_no_trace_of_it() {
        let first = write(1, 100, vec![]);
        let second = write(2, 500, vec![first.tag(ANN)]);
        let third = write(3, 200, vec![second.tag(ANN)]);
        let places = |db: &Connection| -> Vec<(i64, i64, i64)> {
            db.prepare("SELECT at, turn, newest FROM messages ORDER BY at, turn")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let (all, without) = (new(), new());
        for m in [&first, &second, &third] {
            add(&all, ANN, m, 7).unwrap();
        }
        for m in [&first, &third] {
            add(&without, ANN, m, 7).unwrap();
        }
        assert_eq!(take_out(&all, second.tag(ANN)).unwrap(), Some(7));
        assert_eq!(places(&all), places(&without));
        assert_eq!(take_out(&all, second.tag(ANN)).unwrap(), None);
        add(&all, ANN, &second, 7).unwrap();
        assert_eq!(shown(&all), ["1", "2", "3"]);
    }

    /// Only the tables, in memory, since the random test makes hundreds.
    /// Everything that a channel's order is made of.
    type Shape = Vec<([u8; 32], [u8; 16], i64, i64, bool, bool)>;

    fn shape(db: &Connection) -> Shape {
        let all = "SELECT tag, channel, at, turn, wrong, newest FROM messages ORDER BY tag";
        let mut all = db.prepare(all).unwrap();
        let rows = all.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        });
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }

    proptest! {
        /// Whoever gets the messages of a lost channel later puts them in the first one at once.
        #[test]
        fn moving_messages_is_as_if_they_had_always_been_there(
            made in prop::collection::vec(
                (0..40u64, prop::option::of(0..40u64), any::<bool>(),
                 prop::collection::vec(any::<prop::sample::Index>(), 0..4)),
                1..14,
            ),
        ) {
            let mut all: Vec<(Text, bool)> = Vec::new();
            for (n, (sent, seen, lost, after)) in made.into_iter().enumerate() {
                let mut tags = BTreeSet::new();
                if n > 0 {
                    tags.extend(after.iter().map(|i| all[i.index(n)].0.tag(ANN)));
                }
                let m = Text {
                    seen: seen.map(|d| d * DAY),
                    ..write(n as u32, sent * DAY, tags.into_iter().collect())
                };
                all.push((m, lost));
            }
            let (apart, together) = (new(), new());
            for (m, lost) in &all {
                let channel = if *lost { OTHER } else { ChannelId::GENERAL };
                super::add(&apart, channel, ANN, m, m.tag(ANN), 1).unwrap();
                add(&together, ANN, m, 1).unwrap();
            }
            let before = shape(&apart);
            let lost: Vec<Tag> = all.iter().filter(|m| m.1).map(|m| m.0.tag(ANN)).collect();
            move_all(&apart, &lost, OTHER, ChannelId::GENERAL).unwrap();
            prop_assert_eq!(shape(&apart), shape(&together));
            move_all(&together, &lost, ChannelId::GENERAL, OTHER).unwrap();
            prop_assert_eq!(shape(&together), before);
        }
    }

    /// Each names the one before, but is from an earlier time. So each move would shift all that are left.
    #[test]
    fn moving_many_reads_each_only_a_few_times() {
        let took = [1000, 4000].map(|count| {
            let db = new();
            let mut tags: Vec<Tag> = Vec::new();
            for n in 0..count {
                let after = tags.last().copied().into_iter().collect();
                let m = write(n, 7 * DAY - u64::from(n), after);
                tags.push(m.tag(ANN));
                super::add(&db, OTHER, ANN, &m, m.tag(ANN), 1).unwrap();
            }
            let start = std::time::Instant::now();
            move_all(&db, &tags, OTHER, ChannelId::GENERAL).unwrap();
            start.elapsed()
        });
        assert!(took[1] < 10 * took[0], "{took:?}");
    }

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
            seen: None,
            after,
            text,
        }
    }

    /// Follows what these say, and has seen all of it.
    fn answer(n: u32, sent: u64, seen: u64, after: &[&Text]) -> Text {
        Text {
            seen: Some(seen),
            ..write(n, sent, after.iter().map(|m| m.tag(ANN)).collect())
        }
    }

    /// Adds these one after the other, each with when it arrived. Returns which ones the last moved
    /// up past something that was here well before them.
    fn moved_by_the_last(messages: &[(&Text, u64)]) -> Vec<i64> {
        let db = new();
        let added = messages
            .iter()
            .map(|(m, arrived)| add(&db, ANN, m, *arrived).unwrap().unwrap());
        let mut moved = added.last().unwrap().moved;
        moved.sort();
        moved
    }

    #[test]
    fn only_what_moved_up_past_older_ones_counts_as_moved() {
        let old = write(1, 58 * DAY, vec![]);
        let wrong = write(2, 60 * DAY, vec![]);
        // It names the wrong one, so it was below that, and moves up with it.
        let after = answer(3, 55 * DAY, 60 * DAY, &[&wrong]);
        let honest = answer(4, 31 * DAY, 0, &[&wrong]);
        let (first, later) = (31 * DAY, 31 * DAY + 100);
        let all = [
            (&old, first),
            (&wrong, later),
            (&after, later + 1),
            (&honest, later + 2),
        ];
        assert_eq!(moved_by_the_last(&all), [2, 3]);
        let soon = all.map(|(m, _)| (m, first));
        assert_eq!(moved_by_the_last(&soon), [0; 0], "they came together");

        // This one moves down, below what it answers, and is still above an old one.
        let question = write(5, 20 * DAY, vec![]);
        let reply = answer(6, 19 * DAY, 0, &[&question]);
        let down = [(&old, first), (&reply, later), (&question, later)];
        assert_eq!(moved_by_the_last(&down), [0; 0]);
    }

    /// Only an altered app would make one of these, but it must not keep everyone else's busy.
    #[test]
    fn correcting_a_long_chain_does_not_read_it_again_for_each_message() {
        let correct = |length: u32| {
            let db = new();
            let now = 100 * DAY;
            add(&db, BEN, &write(0, now, vec![]), now).unwrap();
            let mut last: Option<Text> = None;
            for n in 1..=length {
                let sent = now + 10 * DAY + u64::from(n);
                let after = last.iter().map(|m| m.tag(ANN)).collect();
                let message = write(n, sent, after);
                add(&db, ANN, &message, now + 100 + u64::from(n)).unwrap();
                last = Some(message);
            }
            let honest = answer(length + 1, now + 200, now, &[&last.unwrap()]);
            let started = std::time::Instant::now();
            let added = add(&db, BEN, &honest, now + 2 * DAY).unwrap().unwrap();
            assert_eq!(added.moved.len(), length as usize);
            started.elapsed()
        };
        // Twenty times as many. Reading the chain for each of them takes well over a hundred times. Both are
        // measured right after each other, since other programs can keep the PC busy for only one.
        let is_fine = |_| {
            let (small, large) = (correct(300), correct(6_000));
            println!("correcting a chain of 300: {small:?}, of 6000: {large:?}");
            large < small * 60
        };
        assert!((0..5).any(is_fine), "it is never fast");
    }

    /// Checking what is late reads whatever is below, so many messages that come backwards are slower.
    /// Compare these before keeping messages for longer, since more of them can then come at once.
    #[test]
    fn many_at_once_in_any_order_end_up_the_same() {
        const MANY: u32 = 2_000;
        let messages: Vec<_> = (0..MANY)
            .map(|n| write(n, DAY + u64::from(n), Vec::new()))
            .collect();
        // From two people who were away, one after the other.
        let halves = (0..MANY).step_by(2).chain((1..MANY).step_by(2));
        let orders: [(&str, Vec<u32>); 3] = [
            ("in order", (0..MANY).collect()),
            ("mixed", halves.collect()),
            ("backwards", (0..MANY).rev().collect()),
        ];
        for (name, order) in orders {
            let db = new();
            let started = std::time::Instant::now();
            for n in order {
                let added = add(&db, ANN, &messages[n as usize], 2 * DAY).unwrap();
                assert!(!added.unwrap().late, "they all came at once");
            }
            println!("{MANY} messages, {name}: {:?}", started.elapsed());
            let sorted: Vec<u64> = db
                .prepare("SELECT sent FROM messages ORDER BY at, turn, sent, tag")
                .unwrap()
                .query_map([], |r| Ok(r.get::<_, i64>(0)? as u64))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert!(
                sorted.is_sorted() && sorted.len() == MANY as usize,
                "{name}"
            );
        }
    }

    /// Adds them in every order, and checks that the chat is the same each time.
    fn in_any_order(messages: &[Text]) -> Vec<String> {
        fn each(left: &[&Text], done: &mut Vec<Text>, chats: &mut Vec<Vec<String>>) {
            if left.is_empty() {
                let db = new();
                for m in &*done {
                    add(&db, ANN, m, 0).unwrap();
                }
                chats.push(shown(&db));
            }
            for (i, m) in left.iter().enumerate() {
                let rest = [&left[..i], &left[i + 1..]].concat();
                done.push((*m).clone());
                each(&rest, done, chats);
                done.pop();
            }
        }
        let mut chats = Vec::new();
        let all: Vec<&Text> = messages.iter().collect();
        each(&all, &mut Vec::new(), &mut chats);
        assert!(chats.iter().all(|c| *c == chats[0]), "{chats:?}");
        chats.remove(0)
    }

    /// Two in a row from someone ten years ahead, then a normal answer. Someone who had none of it
    /// wrote last.
    #[test]
    fn a_wrong_date_does_not_spoil_what_comes_later() {
        let early = write(1, 100 * DAY, vec![]);
        let fast = answer(2, 4000 * DAY, 100 * DAY, &[&early]);
        let again = answer(3, 4000 * DAY + 5, 100 * DAY, &[&fast]);
        let normal = answer(4, 101 * DAY, 4000 * DAY, &[&again]);
        let newcomer = write(5, 103 * DAY, vec![]);
        let chat = [early, fast, again, normal, newcomer];
        assert_eq!(in_any_order(&chat), ["1", "2", "3", "4", "5"]);
        assert_eq!(in_any_order(&chat[..3]), ["1", "2", "3"]);
    }

    /// Nobody had written before them, and nobody invited them, so nothing says when it was.
    #[test]
    fn whoever_made_the_group_can_have_a_wrong_date_too() {
        let first = write(1, 4000 * DAY, vec![]);
        let second = write(2, 4000 * DAY + 5, vec![first.tag(ANN)]);
        let answer = answer(3, 101 * DAY, 4000 * DAY, &[&second]);
        let newcomer = write(4, 103 * DAY, vec![]);
        let chat = [first, second, answer, newcomer];
        assert_eq!(in_any_order(&chat), ["1", "2", "3", "4"]);
    }

    /// Whoever is slow follows a message with a good date, and must not seem to correct it.
    #[test]
    fn a_slow_clock_does_not_move_other_messages() {
        for (seen, slow) in [(98, 20), (92, 94), (92, 93)] {
            let early = write(1, seen * DAY, vec![]);
            let good = answer(2, 100 * DAY, seen * DAY, &[&early]);
            let slow = answer(3, slow * DAY, 100 * DAY, &[&good]);
            let other = write(4, 99 * DAY, vec![]);
            let order = in_any_order(&[early, good, slow, other]);
            assert_eq!(order, ["1", "4", "2", "3"]);
        }
        // One second more than seven days, and it is the other clock that is wrong.
        for (sent, wrong) in [(93 * DAY, false), (93 * DAY - 1, true)] {
            let good = Dates {
                sent: 100 * DAY as i64,
                seen: Some(0),
                wrong: false,
            };
            let by = Dates {
                sent: sent as i64,
                seen: None,
                wrong: false,
            };
            assert_eq!(by.disproves(&good), wrong);
        }
    }

    #[test]
    fn what_others_wrote_counts_as_seen() {
        let db = new();
        assert_eq!(seen(&db, ANN).unwrap(), None);
        add(&db, ANN, &write(1, 900, vec![]), 0).unwrap();
        assert_eq!(seen(&db, ANN).unwrap(), None, "only our own");
        add(&db, BEN, &write(2, 500, vec![]), 0).unwrap();
        add(&db, MemberId([3; 32]), &write(3, 400, vec![]), 0).unwrap();
        assert_eq!(seen(&db, ANN).unwrap(), Some(500));
        assert_eq!(seen(&db, BEN).unwrap(), Some(900));
    }

    /// The answer, by a slightly slower clock, was above its question until the question came.
    #[test]
    fn a_late_question_is_marked() {
        let question = write(1, 1030, vec![]);
        let reply = write(2, 1010, vec![question.tag(ANN)]);
        let db = new();
        add(&db, BEN, &reply, 1010).unwrap();
        let added = add(&db, ANN, &question, 1010 + 3600).unwrap().unwrap();
        assert_eq!(shown(&db), ["1", "2"]);
        assert!(added.late);
    }

    /// Only an altered app would do this. Everyone must still see the same.
    #[test]
    fn two_versions_of_one_message_are_both_shown() {
        let one = write(1, 100, vec![]);
        let other = Text {
            sent: 900,
            text: "other".into(),
            ..one.clone()
        };
        assert_eq!(
            in_any_order(&[one, other, write(2, 500, vec![])]),
            ["1", "2", "other"]
        );
    }

    #[test]
    fn a_new_message_names_the_latest_ones() {
        let db = new();
        let all: Vec<_> = (0..MAX_AFTER as u32 + 3)
            .map(|n| write(n, n.into(), vec![]))
            .collect();
        for m in &all {
            add(&db, ANN, m, 0).unwrap();
        }
        let latest: Vec<_> = all
            .iter()
            .rev()
            .take(MAX_AFTER)
            .map(|m| m.tag(ANN))
            .collect();
        assert_eq!(newest(&db).unwrap(), latest);
        let next = write(99, 0, latest);
        add(&db, ANN, &next, 0).unwrap();
        assert_eq!(shown(&db).last().unwrap(), "99", "below everything it had");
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
        add(&db, BEN, &write(2, u64::MAX, vec![far.tag(ANN)]), 11).unwrap();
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
        let mut around = None;
        for (at, length, older) in [(15, 10, true), (5, 13, true), (0, 8, false), (0, 3, false)] {
            let part = part(&db, around, 10, 2).unwrap().unwrap();
            assert_eq!(
                (place(part.first), part.length, part.older),
                (at, length, older)
            );
            around = Some(all[at].0);
        }
        let everything = part(&db, None, usize::MAX, usize::MAX).unwrap().unwrap();
        assert_eq!((place(everything.first), everything.older), (0, false));
        assert_eq!(part(&new(), None, 10, 10).unwrap(), None);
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

    /// The same places, worked out in the simplest way: all of them again until nothing changes.
    fn expected(all: &[Text]) -> Vec<String> {
        let dates = |m: &Text, wrong| Dates {
            sent: m.sent as i64,
            seen: m.seen.map(|s| s as i64),
            wrong,
        };
        let tags: Vec<Tag> = all.iter().map(|m| m.tag(ANN)).collect();
        let mut wrong = vec![false; all.len()];
        // Each message only names earlier ones, so going back once finds every wrong date.
        for n in (0..all.len()).rev() {
            wrong[n] = (n + 1..all.len()).any(|f| {
                all[f].after.contains(&tags[n])
                    && dates(&all[f], wrong[f]).disproves(&dates(&all[n], false))
            });
        }
        let mut places: Vec<Place> = Vec::new();
        for (n, m) in all.iter().enumerate() {
            let dates = dates(m, wrong[n]);
            let mut place = Place {
                at: dates.at(),
                turn: 0,
                sent: dates.sent,
                tag: tags[n],
            };
            for before in 0..n {
                if m.after.contains(&tags[before]) {
                    place.go_below(&places[before]);
                }
            }
            places.push(place);
        }
        places.sort();
        let text = |p: &Place| {
            all[tags.iter().position(|t| *t == p.tag).unwrap()]
                .text
                .clone()
        };
        places.iter().map(text).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        /// Each message follows some that came before it, with any clock at all. Whatever order they
        /// arrive in, everyone ends up with the same chat, and nothing is above what it follows.
        #[test]
        fn any_order_of_arrival_gives_the_same_chat(
            chat in prop::collection::vec(
                // Times are in steps of four days, so some are close and others prove dates wrong.
                (0u64..6, prop::option::of(0u64..6),
                    prop::collection::vec(any::<prop::sample::Index>(), 0..3)), 1..14),
            mix in any::<[u32; 14]>(),
        ) {
            let mut all: Vec<Text> = Vec::new();
            for (n, (sent, seen, after)) in chat.iter().enumerate() {
                let after = after.iter().filter(|_| n > 0);
                let after = after.map(|i| all[i.index(n)].tag(ANN)).collect();
                let seen = seen.map(|s| s * 4 * DAY);
                all.push(Text { seen, ..write(n as u32, sent * 4 * DAY, after) });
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
            prop_assert_eq!(&order, &expected(&all));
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

        /// `moved_up` takes a shortcut to avoid reading the same messages many times. It must find
        /// the same ones as asking about each message that moved up by itself.
        #[test]
        fn what_moved_up_is_what_is_late_when_asked_one_by_one(
            chat in prop::collection::vec(
                (0u64..6, prop::option::of(0u64..6),
                    prop::collection::vec(any::<prop::sample::Index>(), 0..3)), 1..14),
            mix in any::<[u32; 14]>(),
            // Some within the minute that is not late, and not always in the order they were added,
            // as when the clock is put back.
            arrived in prop::array::uniform14(0u64..300),
        ) {
            let mut all: Vec<Text> = Vec::new();
            for (n, (sent, seen, after)) in chat.iter().enumerate() {
                let after = after.iter().filter(|_| n > 0);
                let after = after.map(|i| all[i.index(n)].tag(ANN)).collect();
                let seen = seen.map(|s| s * 4 * DAY);
                all.push(Text { seen, ..write(n as u32, sent * 4 * DAY, after) });
            }
            all.sort_by_key(|m| mix[m.text.parse::<usize>().unwrap()]);
            let db = new();
            let places = || -> BTreeMap<i64, (Place, i64)> {
                db.prepare("SELECT at, turn, sent, tag, seq, arrived FROM messages")
                    .unwrap()
                    .query_map([], |r| Ok((r.get(4)?, (Place::read(r)?, r.get(5)?))))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap()
            };
            for (m, arrived) in all.iter().zip(arrived) {
                let before = places();
                let mut moved = add(&db, ANN, m, arrived).unwrap().unwrap().moved;
                moved.sort();
                let now = places();
                let expected: Vec<i64> = before
                    .iter()
                    .filter(|(number, (old, arrived))| {
                        let place = now[*number].0;
                        place < *old && is_late(&db, ChannelId::GENERAL, place, *arrived).unwrap()
                    })
                    .map(|(number, _)| *number)
                    .collect();
                prop_assert_eq!(moved, expected);
            }
        }
    }
}
