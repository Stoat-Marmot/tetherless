//! Leaving the group. Nobody can take themselves out of an MLS group, so a member signs that they want
//! to go, everyone passes that on, and the app of someone who may remove them does it.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use sha2::{Digest, Sha256};
use tetherless_core::{Change, HeaderId, Log, MemberId, Rank};
use tetherless_crypto::{Leave, Rejoin, SignedLeave};
use tetherless_store::rusqlite::{Connection, params};

use super::{EMOJI, Engine, Error, Event, Item, JOINING, Nested, encode, meta, set_meta};

/// That we left the group, and whether we keep the chat. Gone once we are back in it.
const LEFT: &str = "left";
/// Someone else has what we signed, so the group will hear of it without us.
const LEFT_TOLD: &str = "left_told";
/// We left, but nobody had taken us out when we changed our mind. Holds whether we had deleted the chat.
pub(super) const COMING_BACK: &str = "coming_back";
/// Most steps that one of these may list. Nobody is let in or added back that often.
const MAX_ADDED: usize = 2048;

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
    all: BTreeMap<MemberId, SignedLeave>,
    /// Who is leaving, for the version of the log that this was worked out for.
    now: RefCell<Option<(Version, BTreeSet<MemberId>)>>,
    /// Members who use an invite at this moment, since they changed their mind.
    returning: BTreeMap<MemberId, Instant>,
}

impl Leaving {
    pub fn load(db: &Connection, before: Self) -> Result<Self, Error> {
        let mut all = BTreeMap::new();
        let mut find = db.prepare_cached("SELECT record FROM leaves")?;
        for record in find.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
            let signed: SignedLeave = postcard::from_bytes(&record?).map_err(|_| Error::Damaged)?;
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
fn digest(signed: &SignedLeave) -> [u8; 32] {
    Sha256::digest(encode(signed)).into()
}

fn save(db: &Connection, signed: &SignedLeave) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO leaves VALUES (?1, ?2)",
        params![signed.member().0, encode(signed)],
    )?;
    Ok(())
}

/// Whether this is still what they want. Not once they were let in or added back again. Steps on a
/// version that lost count too, or a split could take someone out who had come back. But not those
/// of someone who is no admin any more, since not everyone has them.
fn counts(log: &Log, signed: &SignedLeave) -> bool {
    let (member, leave) = (signed.member(), &signed.leave);
    let path: BTreeSet<_> = log.winning_path().iter().collect();
    log.community() == leave.community
        && !log.iter().any(|(id, step, _)| {
            step.header.adds(member)
                && !leave.added.contains(&id)
                && (path.contains(&id) || log.roster().rank(step.header.author) != Rank::NONE)
        })
}

/// The same for someone who is out already, but was let in or added back on a version that lost. They
/// may have left before they heard of that, or it was for what they had asked before they left.
fn is_over(log: &Log, signed: &SignedLeave) -> bool {
    let (member, leave) = (signed.member(), &signed.leave);
    let since = log.iter().filter(|(id, step, _)| {
        !leave.added.contains(id) && log.roster().rank(step.header.author) != Rank::NONE
    });
    let mut changes = since.flat_map(|(_, step, _)| &step.header.changes);
    log.community() == leave.community
        && !changes.any(|change| match change {
            Change::AddBack(r) => r.member() == member && Some(r.keys) != leave.request,
            _ => change.added() == Some(member),
        })
}

impl Engine {
    /// Whether we left the group, and what is left of it here.
    pub fn parting(&self) -> Result<Option<Parting>, Error> {
        let Some(keep) = self.leaving.keep else {
            return Ok(None);
        };
        Ok(Some(Parting {
            keep,
            told: meta(&self.db, LEFT_TOLD)?.is_some(),
            done: !self.is_member(self.me()),
        }))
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
                roster.members().contains(id) && roster.owner() != **id && counts(log, signed)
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
        let me = self.me();
        if !self.is_member(me) && !self.will_be_added_back() {
            return Err(self.why_not_current());
        }
        if self.my_rank() == Rank::OWNER {
            return Err(Error::OwnerStays);
        }
        self.together(|engine| {
            let tx = Nested::begin(&engine.db)?;
            set_meta(&tx, LEFT, &[u8::from(keep)])?;
            tx.execute("DELETE FROM meta WHERE name = ?1", [COMING_BACK])?;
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
        match self.is_member(self.me()) {
            true => Ok(()),
            false => self.delete_group(),
        }
    }

    fn sign_leave(&mut self) -> Result<(), Error> {
        let log = self.log.as_ref().ok_or(Error::NotMember)?;
        let me = self.me.id();
        let added = log.iter().filter(|(_, step, _)| step.header.adds(me));
        let leave = Leave {
            community: log.community(),
            added: added.map(|(id, ..)| id).take(MAX_ADDED).collect(),
            request: self.rejoins.get(&me).map(|r| r.request.keys),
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

    /// They use an invite to the group that they left, and its maker's app has answered. If nobody has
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
        self.leaving.returning.insert(member, Instant::now());
    }

    /// Whether they are doing that now. What they ask for has to reach us.
    pub(super) fn comes_back(&self, member: MemberId) -> bool {
        let used = self.leaving.returning.get(&member);
        used.is_some_and(|at| at.elapsed() < JOINING)
    }

    /// Whether someone with more say took them out because they had left, just as they used an invite
    /// from us. Then we let them in with the keys that they asked with.
    pub(super) fn changed_their_mind(&self, member: MemberId) -> bool {
        let Some(log) = &self.log else { return false };
        let mut path = log.winning_path().iter().rev();
        let about = |id: &HeaderId| {
            let changes = log.get(*id)?.header.changes.iter();
            changes.rev().find(|c| c.member() == Some(member)).cloned()
        };
        self.comes_back(member) && matches!(path.find_map(about), Some(Change::Depart(_)))
    }

    /// Whom we let in on a version of the log that lost, and who still want to be in the group. An
    /// admin's app adds them again by itself.
    pub(super) fn will_be_back(&self) -> BTreeSet<MemberId> {
        let Some(log) = &self.log else {
            return BTreeSet::new();
        };
        let all = log.carry_over().add.iter().copied();
        all.filter(|id| !self.leaving.all.get(id).is_some_and(|l| is_over(log, l)))
            .collect()
    }

    /// We are in the group again. What was left out of our lists meanwhile is compared again.
    pub(super) fn is_back(&mut self) {
        if self.has_left() || self.leaving.coming_back {
            self.compare_again = true;
        }
        (self.leaving.keep, self.leaving.coming_back) = (None, false);
    }

    /// Whether they asked to be added back before they left, so that it does not count any more.
    pub(super) fn is_void(&self, request: &Rejoin) -> bool {
        let signed = self.leaving.all.get(&request.member());
        signed.zip(self.log.as_ref()).is_some_and(|(signed, log)| {
            signed.leave.request == Some(request.request.keys) && counts(log, signed)
        })
    }

    /// Those whom we can take out now because they asked for it.
    pub(super) fn departures(&self) -> Vec<Change> {
        let Some(log) = &self.log else {
            return Vec::new();
        };
        let (roster, rank) = (log.roster(), self.my_rank());
        let stays = |id: &MemberId| {
            let request = self.rejoins.get(id);
            let asks = request.is_some_and(|r| self.rejoin_still_applies(r) && !self.is_void(r));
            asks || self.comes_back(*id)
        };
        let all = self.leaving.all.keys().filter(|id| {
            self.is_leaving(**id)
                && **id != self.me()
                && roster.may_remove(rank, **id)
                && !stays(id)
        });
        all.map(|id| Change::Depart(*id)).collect()
    }

    pub(super) fn receive_leave(&mut self, signed: SignedLeave) -> Result<(), Error> {
        let member = signed.member();
        let Some(log) = &self.log else { return Ok(()) };
        if member == self.me()
            || log.community() != signed.leave.community
            || signed.leave.added.len() > MAX_ADDED
        {
            return Ok(());
        }
        if !self.is_member(member) && !log.carry_over().add.contains(&member) {
            return match self.was_ever_member(member) {
                true => Ok(()),
                // What let them in may still be on its way.
                false => Err(Error::OutOfOrder),
            };
        }
        let known = self.leaving.all.get(&member);
        if known.is_some_and(|known| *known == signed || counts(log, known))
            || !counts(log, &signed)
            || !self.check.check_leave(&signed)
        {
            return Ok(());
        }
        save(&self.db, &signed)?;
        self.leaving.all.insert(member, signed.clone());
        *self.leaving.now.borrow_mut() = None;
        self.outbox.push(Item::Leave(signed));
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// Who is leaving, and which of what they signed we have.
    pub fn leaves(&self) -> BTreeMap<MemberId, [u8; 32]> {
        let all = self.leaving.all.iter();
        let all = all.filter(|(id, _)| self.is_leaving(**id));
        all.map(|(id, signed)| (*id, digest(signed))).collect()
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

    /// Those that a peer lacks.
    pub fn leaves_missing_from(&self, have: &BTreeMap<MemberId, [u8; 32]>) -> Vec<Item> {
        let lacks = self
            .leaves()
            .into_keys()
            .filter(|id| !have.contains_key(id));
        let signed = lacks.filter_map(|id| self.leaving.all.get(&id).cloned());
        signed.map(Item::Leave).collect()
    }
}

/// Every message, and what we kept to pass on. Not what tells us who is in the group, or how to reach
/// them, since they still have to hear that we left.
fn delete_chat(db: &Connection) -> Result<(), Error> {
    for table in [
        "posts", "messages", "follows", "answered", "sent", "requests", "moved",
    ] {
        db.execute(&format!("DELETE FROM {table}"), [])?;
    }
    db.execute("DELETE FROM meta WHERE name = ?1", [EMOJI])?;
    Ok(())
}

/// Nothing is left to say about a group that we are in again.
pub(super) fn forget_parting(db: &Connection) -> Result<(), Error> {
    db.execute("DELETE FROM meta WHERE name IN (?1, ?2)", [LEFT, LEFT_TOLD])?;
    Ok(())
}
