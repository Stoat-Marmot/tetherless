//! Leaving the group. Nobody can take themselves out of an MLS group, so a member signs that they want
//! to go, everyone passes that on, and the app of someone who may remove them does it.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use sha2::{Digest, Sha256};
use tetherless_core::{Change, Header, HeaderId, Leave, Log, MemberId, Rank};
use tetherless_store::rusqlite::{Connection, params};

use super::{
    Asked, EMOJI, Engine, Error, Event, Item, JOINING, Nested, encode, meta, meta_number, set_meta,
};

/// That we left the group, and whether we keep the chat. Gone once we are back in it.
pub(super) const LEFT: &str = "left";
/// Someone else has what we signed, so the group will hear of it without us.
pub(super) const LEFT_TOLD: &str = "left_told";
/// We left, but nobody had taken us out when we changed our mind. Holds whether we had deleted the chat.
pub(super) const COMING_BACK: &str = "coming_back";
/// When we last used an invite after we had left. A step that lets us in is then what we want, also if
/// the app was closed before it came.
pub(super) const CHOSE: &str = "chose_to_join";
/// How long what is left of a group waits for that step, in seconds, if it was to be deleted.
const WAITS: u64 = 24 * 60 * 60;
/// The keys of our latest requests to be added back.
pub(super) const ASKED_WITH: &str = "asked_with";

/// What we have left of a group that we left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parting {
    /// We can still read the chat, for as long as we like.
    pub keep: bool,
    /// Another member's app knows, and passes it on.
    pub told: bool,
    /// We are out.
    pub done: bool,
}

/// How many steps the log has, and the last one.
type Version = (usize, HeaderId);

/// What the engine remembers about it between changes.
#[derive(Default)]
pub(super) struct Leaving {
    /// Whether we left, and keep the chat.
    pub keep: Option<bool>,
    pub coming_back: bool,
    /// Everyone's, also those that do not count any more.
    all: BTreeMap<MemberId, Leave>,
    /// Who is leaving, for the version of the log that this was worked out for.
    now: RefCell<Option<(Version, BTreeSet<MemberId>)>>,
    /// Members who use an invite at this moment, since they changed their mind, and the steps that had
    /// let them in before.
    returning: BTreeMap<MemberId, (Instant, Vec<HeaderId>)>,
}

impl Leaving {
    pub fn load(db: &Connection, before: Self) -> Result<Self, Error> {
        let mut all = BTreeMap::new();
        let mut find = db.prepare_cached("SELECT record FROM leaves")?;
        for record in find.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
            let signed: Leave = postcard::from_bytes(&record?).map_err(|_| Error::Damaged)?;
            all.insert(signed.member(), signed);
        }
        Ok(Self {
            keep: meta(db, LEFT)?.map(|keep| keep == [1]),
            coming_back: meta(db, COMING_BACK)?.is_some(),
            all,
            now: Default::default(),
            returning: before.returning,
        })
    }
}

/// Tells two of them by the same person apart.
fn digest(signed: &Leave) -> [u8; 32] {
    Sha256::digest(encode(signed)).into()
}

/// Which of two that someone signed during one stay counts: the larger. The later one names more requests,
/// or a later step. Every app needs a fixed order, or two that each list something else would go back and
/// forth between them without end.
fn place(log: &Log, signed: &Leave) -> (usize, usize, usize, [u8; 32]) {
    let requests: BTreeSet<_> = signed.requests.iter().collect();
    let added: BTreeSet<_> = signed.added.iter().collect();
    let known = log.get(signed.tip).is_some();
    let depth = if known {
        log.ancestors(signed.tip).count()
    } else {
        0
    };
    (requests.len(), depth, added.len(), digest(signed))
}

fn save(db: &Connection, signed: &Leave) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO leaves VALUES (?1, ?2)",
        params![signed.member().0, encode(signed)],
    )?;
    Ok(())
}

pub(super) fn asked_with(db: &Connection) -> Result<Vec<[u8; 32]>, Error> {
    let asked = meta(db, ASKED_WITH)?.map(|asked| postcard::from_bytes(&asked));
    Ok(asked
        .transpose()
        .map_err(|_| Error::Damaged)?
        .unwrap_or_default())
}

impl Engine {
    /// Whether we left the group, and what is left of it here.
    pub fn parting(&self) -> Result<Option<Parting>, Error> {
        let Some(keep) = self.leaving.keep else {
            // They changed their mind, but were taken out first. `stay_out` settles that in a while.
            let out = self.leaving.coming_back && !self.is_member(self.me());
            let out = out && !self.will_be_added_back() && self.departed(self.me());
            return Ok(match out {
                true => Some(Parting {
                    keep: !self.had_deleted()?,
                    told: true,
                    done: true,
                }),
                false => None,
            });
        };
        Ok(Some(Parting {
            keep,
            told: meta(&self.db, LEFT_TOLD)?.is_some(),
            done: self.is_out()?,
        }))
    }

    /// Whether we left and are out for good. Someone whom only a split left out is not a member, but an
    /// admin's app would add them again, so first another app has to know that they left.
    pub(super) fn is_out(&self) -> Result<bool, Error> {
        let (me, log) = (self.me(), self.log.as_ref());
        let left_out = log.is_some_and(|log| log.carry_over().add.contains(&me));
        Ok(self.has_left()
            && !self.is_member(me)
            && (!left_out || meta(&self.db, LEFT_TOLD)?.is_some()))
    }

    pub fn has_left(&self) -> bool {
        self.leaving.keep.is_some()
    }

    /// Whether this member asked to be taken out, and nobody has done it yet.
    pub fn is_leaving(&self, member: MemberId) -> bool {
        let Some(log) = &self.log else { return false };
        // Asked for every item that is sent, and working it out reads the whole log.
        let version = (log.size(), log.tip());
        let mut now = self.leaving.now.borrow_mut();
        if now.as_ref().is_none_or(|(at, _)| *at != version) {
            let roster = log.roster();
            let all = self.leaving.all.iter().filter(|(id, signed)| {
                roster.members().contains(id) && roster.owner() != **id && log.still_leaves(signed)
            });
            *now = Some((version, all.map(|(id, _)| *id).collect()));
        }
        now.as_ref().is_some_and(|(_, who)| who.contains(&member))
    }

    /// Whether messages, names and addresses go to this member, and come from them.
    pub fn shares_with(&self, member: MemberId) -> bool {
        self.is_member(member) && !self.has_left() && !self.is_leaving(member)
    }

    /// Leaves the group. From now on, we send and take no messages. `keep` is whether the chat stays
    /// on this device. The owner cannot leave, since nobody could ever change the admins again.
    pub fn leave(&mut self, keep: bool) -> Result<(), Error> {
        if self.has_left() {
            return Ok(());
        }
        // The copy that took the place of this one decides that.
        if self.stopped().is_some() {
            return Err(Error::Stopped);
        }
        let me = self.me();
        // Nothing has come since they deleted it, if they were not let in yet.
        let keep = keep && !self.had_deleted()?;
        if !self.is_member(me) && !self.will_be_added_back() {
            return Err(self.why_not_current());
        }
        if self.my_rank() == Rank::OWNER {
            return Err(Error::OwnerStays);
        }
        self.together(|engine| {
            let tx = Nested::begin(&engine.db)?;
            set_meta(&tx, LEFT, &[u8::from(keep)])?;
            tx.execute(
                "DELETE FROM meta WHERE name IN (?1, ?2)",
                [COMING_BACK, CHOSE],
            )?;
            tx.execute("DELETE FROM invites", [])?;
            tx.execute("DELETE FROM requests", [])?;
            if !keep {
                delete_chat(&tx)?;
            }
            tx.commit()?;
            (engine.leaving.keep, engine.leaving.coming_back) = (Some(keep), false);
            engine.asked_to_join = None;
            engine.sign_leave()?;
            engine.rejoins.remove(&me);
            engine.events.push(Event::MembersChanged);
            Ok(())
        })
    }

    /// Deletes the chat that we kept when we left.
    pub fn delete_kept_chat(&mut self) -> Result<(), Error> {
        if !self.has_left() {
            return Err(Error::Behind);
        }
        self.together(|engine| {
            let tx = Nested::begin(&engine.db)?;
            set_meta(&tx, LEFT, &[0])?;
            delete_chat(&tx)?;
            tx.commit()?;
            engine.leaving.keep = Some(false);
            engine.events.push(Event::MembersChanged);
            Ok(())
        })?;
        // The rest stays until the others know.
        match self.is_out()? {
            true => self.delete_group(),
            false => Ok(()),
        }
    }

    fn sign_leave(&mut self) -> Result<(), Error> {
        let log = self.log.as_ref().ok_or(Error::NotMember)?;
        let me = self.me.id();
        let leave = Leave {
            community: log.community(),
            tip: log.tip(),
            added: log.let_in_by(me),
            requests: asked_with(&self.db)?,
            public_key: Vec::new(),
            signature: Vec::new(),
        };
        let signed = self.me.sign_leave(leave)?;
        let tx = Nested::begin(&self.db)?;
        save(&tx, &signed)?;
        tx.execute("DELETE FROM meta WHERE name = ?1", [LEFT_TOLD])?;
        tx.commit()?;
        self.leaving.all.insert(me, signed.clone());
        *self.leaving.now.borrow_mut() = None;
        self.outbox.push(Item::Leave(signed));
        Ok(())
    }

    /// An admin's app may have added us back just as we left, as after a split. We still want to go.
    pub(super) fn leave_again(&mut self) -> Result<(), Error> {
        let me = self.me();
        if !self.has_left() || !self.is_member(me) || self.is_leaving(me) {
            return Ok(());
        }
        self.sign_leave()
    }

    /// They use an invite to the group that they left, and its maker's app has accepted it. If nobody has
    /// taken us out yet, we ask to be added back, and then what we signed does not count any more.
    pub fn come_back(&mut self) -> Result<(), Error> {
        let Some(keep) = self.leaving.keep else {
            return Ok(());
        };
        if !self.is_member(self.me()) {
            return Ok(());
        }
        self.together(|engine| {
            let tx = Nested::begin(&engine.db)?;
            set_meta(&tx, COMING_BACK, &[u8::from(!keep)])?;
            forget_parting(&tx)?;
            tx.execute("DELETE FROM leaves WHERE member = ?1", [engine.me.id().0])?;
            tx.commit()?;
            (engine.leaving.keep, engine.leaving.coming_back) = (None, true);
            engine.leaving.all.remove(&engine.me.id());
            *engine.leaving.now.borrow_mut() = None;
            engine.events.push(Event::MembersChanged);
            engine.settle()
        })
    }

    /// A member has just used an invite, so nobody here takes them out while they come back.
    pub fn expect_back(&mut self, member: MemberId) {
        let before = self.log.as_ref().map(|log| log.let_in_by(member));
        let now = (Instant::now(), before.unwrap_or_default());
        self.leaving.returning.insert(member, now);
        // They are waiting for it, however lately they were added back before.
        self.adding_back.remove(&member);
    }

    /// Whether they are doing that now. What they ask for has to reach us.
    pub(super) fn comes_back(&self, member: MemberId) -> bool {
        let used = self.leaving.returning.get(&member);
        used.is_some_and(|(at, _)| at.elapsed() < JOINING)
    }

    /// Whether someone with more say took them out because they had left, just as they used an invite
    /// from us. Then we let them in with the keys that they asked with.
    pub(super) fn changed_their_mind(&self, member: MemberId) -> bool {
        self.comes_back(member) && self.departed(member)
    }

    /// Whether the last that happened to them is that they were taken out because they had left.
    fn departed(&self, member: MemberId) -> bool {
        let Some(log) = &self.log else { return false };
        let mut path = log.winning_path().iter().rev();
        let last = path.find_map(|id| {
            let mut changes = log.get(*id)?.header.changes.iter();
            changes.find(|c| c.member() == Some(member))
        });
        matches!(last, Some(Change::Depart(_)))
    }

    /// Whom we let in on a version of the log that lost, and who still want to be in the group. An
    /// admin's app adds them again by itself.
    pub(super) fn will_be_back(&self) -> BTreeSet<MemberId> {
        let Some(log) = &self.log else {
            return BTreeSet::new();
        };
        let all = log.carry_over().add.iter().copied();
        all.filter(|id| {
            !self
                .leaving
                .all
                .get(id)
                .is_some_and(|l| log.still_leaves(l))
        })
        .collect()
    }

    /// Whether to tell someone who is leaving, and hear it from them. Also those whom a split left out, or
    /// an admin who has not heard of it would add them again.
    pub fn hears_of_leaving(&self, member: MemberId) -> bool {
        let left_out = |log: &Log| log.carry_over().add.contains(&member);
        self.is_member(member) || self.log.as_ref().is_some_and(left_out)
    }

    /// We are in the group again. What was left out of our lists meanwhile is compared again.
    pub(super) fn is_back(&mut self) {
        if self.has_left() || self.leaving.coming_back {
            self.compare_again = true;
        }
        (self.leaving.keep, self.leaving.coming_back) = (None, false);
    }

    /// Whether a step that lets us in is what we want. If we left, only if we are using an invite, or had
    /// used one and then asked to be added back.
    pub(super) fn comes_by_choice(&self, header: &Header) -> Result<bool, Error> {
        let let_in = header
            .changes
            .iter()
            .any(|c| *c == Change::Add(self.me.id()));
        Ok(!self.has_left() || let_in && meta(&self.db, CHOSE)?.is_some())
    }

    /// Whether we used an invite so lately that the step that lets us in may still be on its way.
    pub(super) fn chose_lately(&self) -> Result<bool, Error> {
        let at = meta_number(&self.db, CHOSE)?;
        Ok(at.is_some_and(|at| self.now().abs_diff(at) < WAITS))
    }

    /// We changed our mind, but were taken out before anyone could add us back, and nobody will. Then we
    /// have left after all, and what we chose for the chat still holds.
    pub(super) fn stay_out(&mut self) -> Result<(), Error> {
        let me = self.me();
        let waits = self.is_member(me) || self.will_be_added_back() || self.is_joining();
        if !self.leaving.coming_back || waits || !self.departed(me) {
            return Ok(());
        }
        let deleted = self.had_deleted()?;
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, LEFT, &[u8::from(!deleted)])?;
        set_meta(&tx, LEFT_TOLD, &[])?;
        tx.execute("DELETE FROM meta WHERE name = ?1", [COMING_BACK])?;
        tx.commit()?;
        (self.leaving.keep, self.leaving.coming_back) = (Some(!deleted), false);
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// Whether they had chosen to delete the chat, before they changed their mind.
    pub(super) fn had_deleted(&self) -> Result<bool, Error> {
        Ok(meta(&self.db, COMING_BACK)?.is_some_and(|deleted| deleted == [1]))
    }

    /// Whether they changed their mind while still on the member list, and wait for an admin's app.
    pub fn is_coming_back(&self) -> bool {
        self.leaving.coming_back && self.is_member(self.me())
    }

    /// Whether they asked to be added back before they left, so that it does not count any more.
    pub(super) fn is_void(&self, request: &Asked) -> bool {
        let signed = self.leaving.all.get(&request.member());
        signed.is_some_and(|leave| leave.requests.contains(&request.rejoin.request.keys))
    }

    /// Those whom we can take out now because they asked for it.
    pub(super) fn departures(&self) -> Vec<Change> {
        let Some(log) = &self.log else {
            return Vec::new();
        };
        let (roster, rank) = (log.roster(), self.my_rank());
        let stays = |id: &MemberId| {
            let request = self.rejoins.get(id);
            let wants_keys = |r: &Asked| r.moved.is_none_or(|m| !m.stays);
            let counts = |r: &Asked| self.rejoin_still_applies(r) && !self.is_void(r);
            let asks = request.is_some_and(|r| wants_keys(r) && counts(r));
            asks || self.comes_back(*id)
        };
        let all = self.leaving.all.iter().filter(|(id, _)| {
            self.is_leaving(**id)
                && **id != self.me()
                && roster.may_remove(rank, **id)
                && !stays(id)
        });
        all.map(|(_, leave)| Change::Depart(leave.clone()))
            .collect()
    }

    pub(super) fn receive_leave(&mut self, signed: Leave) -> Result<(), Error> {
        let member = signed.member();
        let Some(log) = &self.log else { return Ok(()) };
        if member == self.me() || log.community() != signed.community {
            return Ok(());
        }
        if !self.hears_of_leaving(member) {
            return match self.was_ever_member(member) {
                true => Ok(()),
                // What let them in may still be on its way.
                false => Err(Error::OutOfOrder),
            };
        }
        // Perhaps they removed someone in that step, and could not any more once they are out.
        let tip = signed.tip;
        if log.get(tip).is_none() && !log.is_ignored(tip) && !log.has_later(tip) {
            return Err(Error::OutOfOrder);
        }
        if !self.replaces(&signed) || !signed.is_authentic(&self.check) {
            return Ok(());
        }
        self.keep_leave(&signed)?;
        self.outbox.push(Item::Leave(signed));
        self.events.push(Event::MembersChanged);
        // If a split had left them out, nobody waits for them any more.
        self.address_checked = None;
        self.renew_address()
    }

    /// Whether this counts, and more than what we have from the same person.
    fn replaces(&self, signed: &Leave) -> bool {
        let Some(log) = &self.log else { return false };
        let known = self.leaving.all.get(&signed.member());
        log.still_leaves(signed)
            && known.is_none_or(|known| {
                !log.still_leaves(known) || place(log, signed) > place(log, known)
            })
    }

    /// Keeps what those whom this step takes out have signed, which the log has checked. If the step is on
    /// a version that loses, they still want to go.
    pub(super) fn keep_departures(&mut self, step: HeaderId) -> Result<(), Error> {
        let step = self.log.as_ref().and_then(|log| log.get(step));
        let changes = step.map_or(&[][..], |step| &step.header.changes);
        let signed = changes.iter().filter_map(|change| match change {
            Change::Depart(leave) => Some(leave.clone()),
            _ => None,
        });
        for leave in signed.collect::<Vec<_>>() {
            if leave.member() != self.me() && self.replaces(&leave) {
                self.keep_leave(&leave)?;
            }
        }
        Ok(())
    }

    fn keep_leave(&mut self, signed: &Leave) -> Result<(), Error> {
        let member = signed.member();
        save(&self.db, signed)?;
        self.leaving.all.insert(member, signed.clone());
        // They came back and have left again since, so nobody waits for them now.
        let asked = self.rejoins.get(&member).is_some_and(|r| self.is_void(r));
        let returned = self.leaving.returning.get(&member);
        let again =
            returned.is_some_and(|(_, old)| signed.added.iter().any(|id| !old.contains(id)));
        if asked || again {
            self.leaving.returning.remove(&member);
        }
        *self.leaving.now.borrow_mut() = None;
        *self.visible.borrow_mut() = Default::default();
        Ok(())
    }

    /// Who is leaving, and which of what they signed we have. Also for those whom a split left out, since
    /// the log alone says that they are to be added again.
    pub fn leaves(&self) -> BTreeMap<MemberId, [u8; 32]> {
        let Some(log) = &self.log else {
            return BTreeMap::new();
        };
        let left_out = &log.carry_over().add;
        let all = self.leaving.all.iter().filter(|(id, leave)| {
            self.is_leaving(**id) || left_out.contains(id) && log.still_leaves(leave)
        });
        all.map(|(id, signed)| (*id, digest(signed))).collect()
    }

    /// What we signed when we left, if that still holds.
    pub fn our_leave(&self) -> Option<Item> {
        let signed = self.leaving.all.get(&self.me());
        signed.filter(|_| self.has_left()).cloned().map(Item::Leave)
    }

    /// Whether we have exactly this, and it counts.
    pub fn has_leave(&self, leave: &Leave) -> bool {
        self.leaves().get(&leave.member()) == Some(&digest(leave))
    }

    /// A member has these. If ours is among them, the group will hear of it.
    pub fn others_have_leaves(&mut self, have: &BTreeMap<MemberId, [u8; 32]>) -> Result<(), Error> {
        let me = self.me();
        let ours = self.leaving.all.get(&me).map(digest);
        if self.has_left()
            && ours.is_some()
            && have.get(&me).copied() == ours
            && meta(&self.db, LEFT_TOLD)?.is_none()
        {
            set_meta(&self.db, LEFT_TOLD, &[])?;
            self.events.push(Event::MembersChanged);
        }
        Ok(())
    }

    /// Those that a peer lacks, or has an earlier one of.
    pub fn leaves_missing_from(&self, have: &BTreeMap<MemberId, [u8; 32]>) -> Vec<Item> {
        let ours = self.leaves().into_iter();
        let lacks = ours.filter(|(id, digest)| have.get(id) != Some(digest));
        let signed = lacks.filter_map(|(id, _)| self.leaving.all.get(&id).cloned());
        signed.map(Item::Leave).collect()
    }
}

/// Every message and picture, and what we kept to pass on. Not what tells us who is in the group, or how to reach
/// them, since they still have to hear that we left.
fn delete_chat(db: &Connection) -> Result<(), Error> {
    remember_deleted(db)?;
    for table in [
        "posts",
        "messages",
        "follows",
        "answered",
        "sent",
        "requests",
        "moved",
        "signed_pictures",
    ] {
        db.execute(&format!("DELETE FROM {table}"), [])?;
    }
    db.execute("DELETE FROM meta WHERE name = ?1", [EMOJI])?;
    Ok(())
}

/// Notes which messages are about to be deleted, so that they stay gone. See `was_deleted`.
pub(super) fn remember_deleted(db: &Connection) -> Result<(), Error> {
    db.execute("INSERT OR IGNORE INTO deleted SELECT tag FROM messages", [])?;
    Ok(())
}

/// Nothing is left to say about a group that we are in again.
pub(super) fn forget_parting(db: &Connection) -> Result<(), Error> {
    db.execute("DELETE FROM meta WHERE name IN (?1, ?2)", [LEFT, LEFT_TOLD])?;
    Ok(())
}
