//! People who are away: messages that wait for them, what we missed while we were, and members who
//! have not been online for months.

use super::*;

/// How long we have to be without company before we may have missed something for good.
const AWAY: u64 = CARRY_SECONDS;
/// What was named before it arrived usually comes in this time.
const STILL_COMING: u64 = 60;
/// How many times away to remember, if nobody closes what we said about them.
const MOST_BACK: usize = 4;
/// Only what comes this soon after we are back can say that we missed something while we were away.
const BACK_FOR: u64 = 24 * 60 * 60;
/// How long someone has to be away before the owner and admins are asked about them.
pub const QUIET_FOR: u64 = 90 * 24 * 60 * 60;
/// On how many days we need company first. Until then we may be the one who knows nothing new.
const COMPANY_DAYS: u64 = 3;
/// How often we say that we are still here.
pub const SIGN_AGAIN: u64 = 7 * 24 * 60 * 60;
/// How many waiting messages to look at in one go.
const LOOK_AT_ONCE: usize = 500;
/// Smaller differences in when someone was there are not saved.
const WORTH_SAVING: u64 = 24 * 60 * 60;

/// Which messages were given up before messages waited for good. They stay so, or years of them would
/// go out at once.
pub(super) const GAVE_UP: &str = "gave_up";
/// See `Back`.
pub(super) const BACK: &str = "back";
/// On how many days we had company since we were last away.
pub(super) const COMPANY: &str = "company";
/// When we last signed our address just to say that we are here.
const SIGNED: &str = "signed";
/// Which channels there were when we last had company in the group.
pub(super) const CHANNELS: &str = "channels_then";
/// See `Seen`.
pub(super) const SEEN: &str = "seen";

/// Every message of ours up to a number that nobody has confirmed, except for these.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct GaveUp {
    up_to: i64,
    except: BTreeSet<i64>,
}

impl GaveUp {
    pub(super) fn covers(&self, number: i64) -> bool {
        number <= self.up_to && !self.except.contains(&number)
    }
}

/// Set when we come back after being away for long.
#[derive(Serialize, Deserialize)]
struct Back {
    /// The last message that came before.
    after: i64,
    /// The last one that can say we missed something, once we have been back for a while.
    until: Option<i64>,
    at: u64,
    /// Where the person does not want to hear of it any more.
    closed: BTreeSet<ChannelId>,
    /// The channels that we knew before, or there is no telling whether we missed something in one.
    known: BTreeSet<ChannelId>,
}

/// When someone was last there, as far as we know.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Seen {
    at: u64,
    /// The latest dates that they gave themselves. Their clock may be wrong, so only a later one says
    /// that they were there again.
    signed: u64,
    wrote: u64,
    /// When the person last said that they are still part of the group.
    still: u64,
}

/// What `Engine::missed` found, and for which last message and minute.
pub(super) type Missed = Option<((i64, u64), Vec<(ChannelId, u64)>)>;

fn load<T: serde::de::DeserializeOwned>(db: &Connection, name: &str) -> Result<Option<T>, Error> {
    let saved = meta(db, name)?;
    let read = |bytes: Vec<u8>| postcard::from_bytes(&bytes).map_err(|_| Error::Damaged);
    saved.map(read).transpose()
}

impl Engine {
    // Messages that nobody has confirmed

    /// Notes what was given up by an older version of the app. Everything from now on waits.
    pub(super) fn note_given_up(&mut self) -> Result<(), Error> {
        if meta(&self.db, GAVE_UP)?.is_some() {
            return Ok(());
        }
        let waiting = self.waiting_copies()?.into_iter().map(|(id, ..)| id);
        let mut except = BTreeSet::new();
        for id in waiting {
            let find = "SELECT seq FROM messages WHERE author = ?1 AND id = ?2";
            let mut find = self.db.prepare_cached(find)?;
            for number in find.query_map(params![self.me().0, id], |r| r.get(0))? {
                except.insert(number?);
            }
        }
        let up_to = self.last_number()?;
        set_meta(&self.db, GAVE_UP, &encode(&GaveUp { up_to, except }))
    }

    pub(super) fn given_up(&self) -> Result<GaveUp, Error> {
        Ok(load(&self.db, GAVE_UP)?.unwrap_or_default())
    }

    /// One of our messages was delivered before, but is not any more. So it was never given up.
    pub(super) fn wait_again(&self, id: &[u8; 16]) -> Result<(), Error> {
        let mut gave_up = self.given_up()?;
        let find = "SELECT seq FROM messages WHERE author = ?1 AND id = ?2";
        let mut find = self.db.prepare_cached(find)?;
        let numbers = find.query_map(params![self.me().0, id], |r| r.get(0))?;
        let numbers: Vec<i64> = numbers.collect::<Result<_, _>>()?;
        let covered = numbers.into_iter().filter(|n| gave_up.covers(*n));
        let covered: Vec<_> = covered.collect();
        if covered.is_empty() {
            return Ok(());
        }
        gave_up.except.extend(covered);
        set_meta(&self.db, GAVE_UP, &encode(&gave_up))
    }

    /// Encrypts our messages again that nobody has confirmed, if nobody can get them otherwise. Call
    /// it while another member is connected and we know what happened to the group, or the keys may
    /// be old ones. Someone who joined since can read them too.
    pub fn send_waiting(&mut self) -> Result<(), Error> {
        if !self.is_current() {
            return Ok(());
        }
        let Some(gave_up) = load::<GaveUp>(&self.db, GAVE_UP)? else {
            return Ok(());
        };
        let since = self.date()?.saturating_sub(CARRY_SECONDS);
        let room = MAX_AGAIN.saturating_sub(count_from(&self.db, self.me(), since)?);
        let room = (room as usize).min(AGAIN_AT_ONCE);
        if room == 0 {
            return Ok(());
        }
        // Years of them are looked at a part at a time, going on where the last call stopped.
        let find = "SELECT seq, id, channel FROM messages INDEXED BY messages_waiting
                    WHERE author = ?1 AND held = 0 AND seq > ?2 ORDER BY seq LIMIT ?3";
        let first = gave_up.except.first().map_or(gave_up.up_to, |n| n - 1);
        let from = self.waiting_from.max(first.min(gave_up.up_to));
        let waiting: Vec<(i64, [u8; 16], ChannelId)> = self
            .db
            .prepare_cached(find)?
            .query_map(params![self.me().0, from, LOOK_AT_ONCE as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, ChannelId(r.get(2)?)))
            })?
            .collect::<Result<_, _>>()?;
        self.waiting_from = match waiting.last() {
            Some((last, ..)) if waiting.len() == LOOK_AT_ONCE => *last,
            _ => 0,
        };
        if waiting.is_empty() {
            return Ok(());
        }
        let readable = self.readable_by_others();
        // There is nobody else yet.
        if readable.is_empty() {
            return Ok(());
        }
        self.together(|engine| {
            let mut sent = 0;
            for (number, id, channel) in waiting {
                if gave_up.covers(number) {
                    continue;
                }
                if sent == room {
                    engine.waiting_from = number - 1;
                    break;
                }
                // If it is brought back, they are sent then.
                if !engine.has_channel(channel) {
                    continue;
                }
                let copies = engine.copies_with_steps(&id)?;
                let Some((message, step, _)) = copies.last() else {
                    continue;
                };
                let arrives =
                    |(_, step, carried): &(_, _, bool)| *carried && readable.contains(step);
                if copies.iter().any(arrives) || engine.would_reach_someone_removed(*step) {
                    continue;
                }
                engine.post(message, |_| Ok(()))?;
                engine.timings.sent_again(id);
                sent += 1;
            }
            Ok(())
        })
    }

    /// The steps at which another member could read what we wrote.
    fn readable_by_others(&self) -> BTreeSet<HeaderId> {
        let (Some(log), Some(position)) = (&self.log, self.position) else {
            return BTreeSet::new();
        };
        let others = log.roster().members().iter().filter(|m| **m != self.me());
        others
            .flat_map(|m| readable_steps(log, position, *m))
            .collect()
    }

    /// What carried one of our messages, oldest first: what was sent, at which step, and whether we
    /// still have it to pass on.
    fn copies_with_steps(&self, id: &[u8; 16]) -> Result<Vec<(Vec<u8>, HeaderId, bool)>, Error> {
        // A message starts with its version and kind, then its ID.
        let copies = self
            .db
            .prepare_cached(
                "SELECT message, sent.step, EXISTS (
                     SELECT 1 FROM posts WHERE posts.id = sent.post AND body IS NOT NULL
                 ) FROM sent WHERE substr(message, 1, 18) IN (
                     CAST(x'0100' || ?1 AS BLOB), substr(CAST(x'010601' || ?1 AS BLOB), 1, 18))
                 ORDER BY sent.rowid",
            )?
            .query_map([id], |r| Ok((r.get(0)?, HeaderId(r.get(1)?), r.get(2)?)))?
            .collect::<Result<Vec<(Vec<u8>, _, _)>, _>>()?;
        // The start leaves out the last byte of some IDs.
        let is_this = |message: &[u8]| {
            let content = unpack(message).ok();
            content
                .as_ref()
                .and_then(Content::text)
                .is_some_and(|t| t.id == *id)
        };
        Ok(copies.into_iter().filter(|(m, ..)| is_this(m)).collect())
    }

    // What we missed

    /// We have company again. `last` is when we last had, if we know.
    pub(super) fn note_return(&self, last: Option<u64>, now: u64) -> Result<(), Error> {
        let Some(last) = last.filter(|last| now >= last.saturating_add(AWAY)) else {
            return self.count_day(COMPANY, COMPANY_DAYS);
        };
        // `last` is only saved now and then. Nothing came in the days after it.
        let before = last.saturating_add(HEARD_AGAIN);
        let find = "SELECT seq FROM messages WHERE arrived <= ?1 ORDER BY seq DESC LIMIT 1";
        let after: Option<i64> = self
            .db
            .query_row(find, [before as i64], |r| r.get(0))
            .optional()?;
        // What they were told about an earlier time stays until they close it.
        let mut all = self.backs()?;
        let mut open = Vec::new();
        for back in all.drain(..) {
            if !self.missed_since(&back, now)?.is_empty() {
                open.push(back);
            }
        }
        open.truncate(MOST_BACK - 1);
        open.push(Back {
            after: after.unwrap_or(0),
            until: None,
            at: now,
            closed: BTreeSet::new(),
            known: load(&self.db, CHANNELS)?.unwrap_or_else(|| self.channel_ids()),
        });
        self.forget_meta(&[COMPANY])?;
        *self.missed.borrow_mut() = None;
        set_meta(&self.db, BACK, &encode(&open))
    }

    fn channel_ids(&self) -> BTreeSet<ChannelId> {
        self.channels().iter().map(|c| c.id).collect()
    }

    pub(super) fn note_channels_then(&self) -> Result<(), Error> {
        if !self.is_current() {
            return Ok(());
        }
        set_meta(&self.db, CHANNELS, &encode(&self.channel_ids()))
    }

    fn backs(&self) -> Result<Vec<Back>, Error> {
        Ok(load(&self.db, BACK)?.unwrap_or_default())
    }

    /// What comes long after we are back says nothing about when we were away.
    pub(super) fn stop_looking_back(&self) -> Result<(), Error> {
        let mut all = self.backs()?;
        let now = self.date()?;
        let is_over = |b: &&mut Back| b.until.is_none() && now >= b.at.saturating_add(BACK_FOR);
        let mut changed = false;
        for back in all.iter_mut().filter(is_over) {
            back.until = Some(self.last_number()?);
            changed = true;
        }
        match changed {
            true => set_meta(&self.db, BACK, &encode(&all)),
            false => Ok(()),
        }
    }

    /// The channels in which messages are missing from when we were away, and the time of the first
    /// one that we have again. Each message names those before it, so we know that there were more.
    pub fn missed(&self) -> Result<Vec<(ChannelId, u64)>, Error> {
        let now = self.date()?;
        let backs = self.backs()?;
        // Once we have been back for a while, a new message hardly ever changes anything.
        let last = match backs.iter().any(|b| b.until.is_none()) {
            true => self.last_number()?,
            false => 0,
        };
        let version = (last, now / STILL_COMING);
        if let Some((for_version, found)) = &*self.missed.borrow()
            && *for_version == version
        {
            return Ok(found.clone());
        }
        // The latest one says enough: everything before it has gaps.
        let mut latest = BTreeMap::new();
        for back in backs {
            for (channel, at) in self.missed_since(&back, now)? {
                let known: &mut u64 = latest.entry(channel).or_default();
                *known = at.max(*known);
            }
        }
        let found: Vec<_> = latest.into_iter().collect();
        *self.missed.borrow_mut() = Some((version, found.clone()));
        Ok(found)
    }

    fn missed_since(&self, back: &Back, now: u64) -> Result<Vec<(ChannelId, u64)>, Error> {
        let mut found = Vec::new();
        for channel in self.channels() {
            if back.closed.contains(&channel.id) {
                continue;
            }
            // Someone who never got anything there may just have joined, or it was all from before that.
            let any = "SELECT EXISTS (SELECT 1 FROM messages INDEXED BY messages_by_channel
                       WHERE channel = ?1 AND seq <= ?2)";
            let had_some = || -> Result<bool, Error> {
                let mut any = self.db.prepare_cached(any)?;
                Ok(any.query_row(params![channel.id.0, back.after], |r| r.get(0))?)
            };
            if back.known.contains(&channel.id) && !had_some()? {
                continue;
            }
            // Each missing one is looked at once, however many messages name it, or a member could
            // make this take minutes. What was missing before we went away is not news, such as what
            // was sent before we joined.
            let first: Option<i64> = self
                .db
                .prepare_cached(
                    "WITH came AS MATERIALIZED (
                         SELECT at, turn, sent, messages.tag, follows.before
                         FROM messages INDEXED BY messages_by_channel
                         CROSS JOIN follows ON follows.tag = messages.tag
                         WHERE messages.channel = ?1 AND seq > ?2 AND seq <= ?3 AND arrived <= ?4
                     ), missing AS MATERIALIZED (
                         SELECT before FROM (SELECT DISTINCT before FROM came) AS named
                         WHERE NOT EXISTS (SELECT 1 FROM messages WHERE tag = named.before)
                         AND NOT EXISTS (SELECT 1 FROM deleted WHERE tag = named.before)
                         AND NOT EXISTS (
                             SELECT 1 FROM follows AS earlier
                             CROSS JOIN messages AS old ON old.tag = earlier.tag
                             WHERE earlier.before = named.before AND old.seq <= ?2)
                     )
                     SELECT at FROM came WHERE before IN missing
                     ORDER BY at, turn, sent, tag LIMIT 1",
                )?
                .query_row(
                    params![
                        channel.id.0,
                        back.after,
                        back.until.unwrap_or(i64::MAX),
                        now.saturating_sub(STILL_COMING) as i64
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            found.extend(first.map(|at| (channel.id, at as u64)));
        }
        Ok(found)
    }

    /// The person knows that messages are missing in this channel.
    pub fn saw_missed(&mut self, channel: ChannelId) -> Result<(), Error> {
        self.get_in_step()?;
        let mut all = self.backs()?;
        if !all.is_empty() {
            for back in &mut all {
                back.closed.insert(channel);
            }
            set_meta(&self.db, BACK, &encode(&all))?;
        }
        *self.missed.borrow_mut() = None;
        Ok(())
    }

    // Members who are away

    /// Says that we are still here, if the last time was a while ago. It is our address again with a
    /// later date, which everyone passes on. So others hear of it without ever meeting us.
    fn sign_again(&mut self) -> Result<(), Error> {
        // Until the clock is believed, it may be far too late.
        if !self.is_current() || self.trusted()? < self.now() {
            return Ok(());
        }
        let now = self.trusted_date()?;
        let Some(SignedAddress { address, .. }) = self.signed_address()? else {
            return Ok(());
        };
        // It is in the future if our clock was wrong when our address changed. Each later date still
        // says that we are here.
        let last = match address.since > now {
            true => meta_number(&self.db, SIGNED)?.unwrap_or(0).min(now),
            false => address.since,
        };
        if now < last.saturating_add(SIGN_AGAIN) {
            return Ok(());
        }
        let since = now.max(address.since.saturating_add(WORTH_SAVING));
        let step = self.position.ok_or(Error::NotMember)?;
        let signed = self.me.sign_address(Address {
            since,
            step,
            ..address
        })?;
        let Address {
            endpoint,
            relay,
            since,
            ..
        } = signed.address.clone();
        let said = pack(&Content::Presence {
            endpoint,
            relay,
            since,
        });
        let tx = Nested::begin(&self.db)?;
        save_signed_address(&tx, self.me.id(), &signed)?;
        set_meta(&tx, ANNOUNCED, &said)?;
        set_meta(&tx, SIGNED, &now.to_le_bytes())?;
        tx.commit()?;
        self.outbox.push(Item::Address(signed));
        Ok(())
    }

    /// Notes who was there, and works out whom to ask about. Call it every minute or so.
    pub fn note_presence(&mut self, connected: &BTreeSet<MemberId>) -> Result<(), Error> {
        self.together(|engine| {
            engine.sign_again()?;
            engine.note_seen(connected)
        })?;
        let quiet = self.find_quiet()?;
        if quiet != self.quiet {
            self.quiet = quiet;
            self.events.push(Event::MembersChanged);
        }
        Ok(())
    }

    fn note_seen(&mut self, connected: &BTreeSet<MemberId>) -> Result<(), Error> {
        let Some(roster) = self.roster() else {
            return Ok(());
        };
        let now = self.trusted_date()?;
        let before: BTreeMap<MemberId, Seen> = load(&self.db, SEEN)?.unwrap_or_default();
        let signed = self.address_dates()?;
        let mut after = BTreeMap::new();
        for id in roster.members().iter().filter(|m| **m != self.me()) {
            // Counting starts when we first hear of them.
            let start = || Seen {
                at: now,
                ..Seen::default()
            };
            let mut seen = before.get(id).cloned().unwrap_or_else(start);
            // These are in the future if our clock was wrong then.
            (seen.at, seen.still) = (seen.at.min(now), seen.still.min(now));
            let wrote: Option<i64> = self
                .db
                .prepare_cached(
                    "SELECT sent FROM messages WHERE author = ?1 ORDER BY at DESC LIMIT 1",
                )?
                .query_row([id.0], |r| r.get(0))
                .optional()?;
            let wrote = wrote.unwrap_or(0).max(0) as u64;
            let signed = signed.get(id).copied().unwrap_or(0);
            for (known, said) in [(&mut seen.signed, signed), (&mut seen.wrote, wrote)] {
                if said >= known.saturating_add(WORTH_SAVING) {
                    *known = said;
                    seen.at = seen.at.max(said.min(now));
                }
            }
            if connected.contains(id) && now >= seen.at.saturating_add(WORTH_SAVING) {
                seen.at = now;
            }
            after.insert(*id, seen);
        }
        if after != before {
            set_meta(&self.db, SEEN, &encode(&after))?;
        }
        Ok(())
    }

    fn find_quiet(&self) -> Result<Vec<MemberId>, Error> {
        let now = self.trusted()?;
        let heard = meta_number(&self.db, HEARD)?.unwrap_or(0);
        let company = self.days(COMPANY)?.1 >= COMPANY_DAYS && now < heard.saturating_add(AWAY);
        // Someone we are connected to now may know more, and needs a moment to say so.
        if !self.is_current() || !company {
            return Ok(Vec::new());
        }
        let Some(roster) = self.roster() else {
            return Ok(Vec::new());
        };
        let rank = self.my_rank();
        let seen: BTreeMap<MemberId, Seen> = load(&self.db, SEEN)?.unwrap_or_default();
        let is_long_ago = |at: u64| now >= at.saturating_add(QUIET_FOR);
        let quiet = seen.iter().filter(|(id, seen)| {
            roster.members().contains(id)
                && roster.may_remove(rank, **id)
                && !self.is_leaving(**id)
                && is_long_ago(seen.at)
                && is_long_ago(seen.still)
                // Nothing new until we would have heard, but what is asked already stays.
                && (self.listening || self.quiet.contains(id))
        });
        Ok(quiet.map(|(id, _)| *id).collect())
    }

    /// Members who have not been online for months, for those who could remove them.
    pub fn quiet_members(&self) -> Vec<MemberId> {
        if self.stopped().is_some() {
            return Vec::new();
        }
        let (roster, rank) = (self.roster(), self.my_rank());
        let quiet = self.quiet.iter().copied();
        quiet
            .filter(|id| {
                roster.is_some_and(|r| r.members().contains(id) && r.may_remove(rank, *id))
                    && !self.is_leaving(*id)
            })
            .collect()
    }

    /// The person says that someone is still part of the group. They are asked again in a few months.
    pub fn still_here(&mut self, who: MemberId) -> Result<(), Error> {
        self.get_in_step()?;
        if self.stopped().is_some() {
            return Err(Error::Stopped);
        }
        let now = self.trusted_date()?;
        let mut seen: BTreeMap<MemberId, Seen> = load(&self.db, SEEN)?.unwrap_or_default();
        if let Some(seen) = seen.get_mut(&who) {
            seen.still = now;
        }
        set_meta(&self.db, SEEN, &encode(&seen))?;
        self.quiet.retain(|id| *id != who);
        Ok(())
    }
}
