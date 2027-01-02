//! Backups, and moving a profile to another PC. Only one copy of a profile counts at a time.
//!
//! Each time the group lets another copy in, the log says so, with a number that is one higher. So
//! every copy can tell whether it is still the right one, and stops if it is not.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tetherless_core::{HeaderId, MemberId, Moved, Rank};
use tetherless_store::rusqlite::{Connection, OptionalExtension, params};

use super::away::{BACK, CHANNELS, COMPANY, GAVE_UP, SEEN};
use super::leaving::{ASKED_WITH, CHOSE, COMING_BACK, LEFT, LEFT_TOLD};
use super::{
    ANNOUNCED, ASKED_AGAIN, Asked, CANCELLED, EMOJI, ENCRYPTED, ENDPOINT, Engine, Event, HEARD,
    INVITED, KEEP_MY_NAME, LATEST, MY_NAME, Nested, OLD_ENDPOINT, READ_TO, REMOVED, RESEND,
    SETTINGS, STARTED_AT, UNDERSTOOD, encode, meta, meta_number, note_old_copy, pictures,
    random_id, set_meta,
};
use crate::Error;

/// Which copy of the profile this is. Missing if it was there from the start.
pub const COPY: &str = "copy";
/// There in a backup only: what `COPY` has to say once it is restored.
const RESTORED: &str = "restored";
/// There once the profile was saved to take it to another PC. It does nothing until the person says
/// that they go on here after all.
const RETIRED: &str = "retired";
/// What we call this copy once the group knows that it goes on after all. There until then.
const STAYS: &str = "stays";
/// When the last backup was made.
const SAVED: &str = "saved";
/// There once we have looked at who moved, so that what comes later is news.
const MOVES_NOTED: &str = "moves_noted";

/// What a backup has of our own notes. Anything that is added later stays out of it, unless it is named
/// here. Keys that encrypt must not be in it, or two copies could use one twice.
const IN_BACKUP: [&str; 36] = [
    "identity",
    "position",
    "joined",
    ANNOUNCED,
    ASKED_AGAIN,
    ASKED_WITH,
    BACK,
    CANCELLED,
    CHANNELS,
    CHOSE,
    COMING_BACK,
    COMPANY,
    COPY,
    EMOJI,
    ENDPOINT,
    GAVE_UP,
    HEARD,
    INVITED,
    KEEP_MY_NAME,
    LATEST,
    LEFT,
    LEFT_TOLD,
    MOVES_NOTED,
    MY_NAME,
    OLD_ENDPOINT,
    pictures::KEEP_MINE,
    pictures::MINE,
    READ_TO,
    REMOVED,
    RESEND,
    RESTORED,
    SAVED,
    SEEN,
    SETTINGS,
    STARTED_AT,
    UNDERSTOOD,
];
/// The same for those with the ID of a channel behind it.
const EACH_CHANNEL: [&str; 2] = ["read:", "muted:"];
/// Everything else in there is about keys, or about invites that only work from one copy.
const TABLES: [&str; 23] = [
    "meta",
    "steps",
    "later_steps",
    "posts",
    "messages",
    "deleted",
    "follows",
    "answered",
    "sent",
    "requests",
    "contacts",
    "addresses",
    "signed_addresses",
    "signed_names",
    "signed_pictures",
    "leaves",
    "knows_address",
    "not_heard",
    "to_tell",
    "channels",
    "real_channels",
    "moved",
    "moves",
];

/// Why this copy of the profile does nothing any more. It can still be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// It was saved here to go on somewhere else, and has not heard of that other copy since.
    Retired,
    /// The group let another copy in.
    Replaced,
}

type CopyId = [u8; 16];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mine {
    /// In any other group, this is the first copy.
    community: HeaderId,
    id: CopyId,
    /// The copies it takes the place of, apart from the first. Any other came later, or from elsewhere.
    earlier: Vec<CopyId>,
}

/// What we know about this copy.
#[derive(Clone, Debug, Default)]
pub struct Copy {
    mine: Option<Mine>,
    retired: bool,
    stays: Option<CopyId>,
    /// For our endpoint while we are stopped, so that the other copy can have the real one.
    spare: Option<[u8; 32]>,
}

impl Copy {
    pub fn read(db: &Connection) -> Result<Self, Error> {
        let mine = meta(db, COPY)?;
        let mine = mine.map(|b| postcard::from_bytes(&b).map_err(|_| Error::Damaged));
        Ok(Self {
            mine: mine.transpose()?,
            retired: meta(db, RETIRED)?.is_some(),
            stays: meta(db, STAYS)?
                .map(|b| b.try_into().map_err(|_| Error::Damaged))
                .transpose()?,
            spare: None,
        })
    }
}

/// If this profile was just made from a backup, sets it up to take the place of every other copy.
/// Returns whether it is an old copy now, as `check_mark` does.
pub fn begin(db: &Connection, marked: u64, old_copy: Option<u64>) -> Result<Option<u64>, Error> {
    let Some(from) = meta(db, RESTORED)? else {
        return Ok(old_copy);
    };
    let (community, earlier) = postcard::from_bytes(&from).map_err(|_| Error::Damaged)?;
    let mine = Mine {
        community,
        id: random_id()?,
        earlier,
    };
    let tx = Nested::begin(db)?;
    set_meta(&tx, COPY, &encode(&mine))?;
    note_old_copy(&tx, marked)?;
    // The other copy may still be running, so we need an address of our own. But someone whom we
    // cannot find any more may only know the old one.
    if let Some(endpoint) = meta(&tx, ENDPOINT)? {
        if meta(&tx, OLD_ENDPOINT)?.is_none() {
            set_meta(&tx, OLD_ENDPOINT, &endpoint)?;
        }
        tx.execute("DELETE FROM meta WHERE name = ?1", [ENDPOINT])?;
        let date = meta_number(&tx, LATEST)?.unwrap_or(0);
        tx.execute(
            "INSERT OR IGNORE INTO not_heard SELECT member, ?1, ?2 FROM contacts",
            params![endpoint, date as i64],
        )?;
    }
    tx.execute("DELETE FROM meta WHERE name = ?1", [RESTORED])?;
    tx.commit()?;
    Ok(Some(marked))
}

/// A copy for a backup that still has to be written to its file.
pub struct Backup {
    copied: tetherless_store::Copied,
    date: u64,
}

impl Backup {
    /// Writes it to a file that needs only `passphrase` to be opened. If this fails, whatever had that
    /// name before is still there.
    pub fn save(&mut self, to: &Path, passphrase: &str) -> Result<(), Error> {
        Ok(self.copied.save(to, passphrase)?)
    }
}

/// Someone's profile moved to another PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub member: MemberId,
    /// When we heard of it.
    pub noted: u64,
    /// Goes up with each move of theirs.
    pub number: u64,
}

impl Engine {
    /// Which copy this is, as far as the group we are in goes.
    fn mine(&self) -> Option<&Mine> {
        let community = self.log.as_ref()?.community();
        let mine = self.copy.mine.as_ref();
        mine.filter(|m| m.community == community)
    }

    /// Which copy of our profile the group counts.
    fn right_one(&self) -> Option<CopyId> {
        Some(self.roster()?.moved(self.me())?.copy)
    }

    /// Whether the group counts this copy, and we go on with it.
    pub(super) fn is_right_copy(&self) -> bool {
        let right = self.right_one();
        let is_ours = right == self.mine().map(|m| m.id);
        !self.copy.retired && (is_ours || right.is_some() && right == self.copy.stays)
    }

    /// Why this copy does nothing any more, if so.
    pub fn stopped(&self) -> Option<Stopped> {
        if self.copy.retired {
            return Some(Stopped::Retired);
        }
        let right = self.right_one()?;
        let earlier = self.mine().is_some_and(|m| m.earlier.contains(&right));
        // Nobody counts for someone who is out, so any copy can use a new invite.
        let other = !earlier && !self.is_right_copy() && self.is_member(self.me());
        other.then_some(Stopped::Replaced)
    }

    /// What to ask for when we need fresh keys: to take the place of another copy, or only to be added
    /// back.
    pub(super) fn wants_to_move(&self) -> Option<Moved> {
        let waits = self.mine().filter(|_| !self.is_right_copy());
        let right = self.right_one();
        let stays = self.copy.stays.filter(|id| right != Some(*id));
        Some(Moved {
            number: self.roster()?.next_move(self.me()),
            copy: stays.or(waits.map(|m| m.id))?,
            stays: false,
        })
    }

    /// Every copy that one made now takes the place of.
    fn copies_so_far(&self) -> Vec<CopyId> {
        let mine = self.mine().into_iter();
        let mine = mine.flat_map(|m| m.earlier.iter().copied().chain([m.id]));
        let mut all: Vec<_> = mine
            .chain(self.copy.stays)
            .chain(self.right_one())
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Makes this a new copy, that is to take the place of all others.
    fn take_over(&mut self) -> Result<(), Error> {
        let mine = Mine {
            community: self.community().ok_or(Error::NotMember)?,
            id: random_id()?,
            earlier: self.copies_so_far(),
        };
        // Messages that are not counted outside the profile yet can still go out, and used our keys.
        // A restored backup has no count.
        let counts = [meta_number(&self.db, ENCRYPTED)?, self.old_copy];
        let marked = counts
            .into_iter()
            .flatten()
            .fold(self.marked.get(), u64::max);
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, COPY, &encode(&mine))?;
        tx.execute("DELETE FROM meta WHERE name = ?1", [STAYS])?;
        note_old_copy(&tx, marked)?;
        tx.commit()?;
        (self.old_copy, self.wrong_keys) = (Some(marked), false);
        self.copy = Copy::read(&self.db)?;
        // Nobody waits for it from here. Messages are still in the profile.
        self.outbox.clear();
        Ok(())
    }

    /// Notes what the group now calls this copy, and that using an invite here means going on here.
    pub(super) fn note_right_copy(&mut self) -> Result<(), Error> {
        if let Some(id) = self.copy.stays.filter(|id| self.right_one() == Some(*id)) {
            let mine = Mine {
                community: self.community().ok_or(Error::NotMember)?,
                id,
                earlier: self.copies_so_far(),
            };
            let tx = Nested::begin(&self.db)?;
            set_meta(&tx, COPY, &encode(&mine))?;
            tx.execute("DELETE FROM meta WHERE name = ?1", [STAYS])?;
            tx.commit()?;
            self.copy = Copy::read(&self.db)?;
        }
        if self.stopped() == Some(Stopped::Replaced) && self.is_joining() {
            self.take_over()?;
        }
        Ok(())
    }

    /// Until the group knows that this copy goes on, a copy that the person gave up on could still
    /// take its place.
    pub(super) fn ask_to_stay(&mut self) -> Result<(), Error> {
        let (Some(copy), true) = (self.copy.stays, self.is_current()) else {
            return Ok(());
        };
        let me = self.me();
        let (Some(log), Some(roster)) = (&self.log, self.roster()) else {
            return Ok(());
        };
        let moved = Moved {
            number: roster.next_move(me),
            copy,
            stays: true,
        };
        let asked = self.rejoins.get(&me);
        if asked.is_some_and(|r| r.moved == Some(moved) && self.rejoin_still_applies(r)) {
            return Ok(());
        }
        let rejoin = self.me.sign_move(log.tip(), Vec::new(), moved)?;
        let asked = Asked {
            rejoin,
            moved: Some(moved),
        };
        self.outbox.push(asked.item());
        self.rejoins.insert(me, asked);
        Ok(())
    }

    /// Whether this copy waits to take the place of another one, after it was restored.
    pub fn is_moving(&self) -> bool {
        self.stopped().is_none() && !self.is_right_copy()
    }

    /// Notes that we have stopped or go on again. Returns whether we have stopped.
    pub(super) fn note_stopped(&mut self) -> bool {
        let stopped = self.stopped().is_some();
        if stopped && !self.said_stopped {
            self.rejoins.remove(&self.me());
            self.events.push(Event::Stopped);
        }
        self.said_stopped = stopped;
        stopped
    }

    /// The key for the endpoint to answer at. While we are stopped, it is one that nobody knows, since
    /// our real one may now belong to the other copy.
    pub fn secret_to_answer_at(&mut self) -> Result<[u8; 32], Error> {
        if self.stopped().is_none() {
            return self.endpoint_secret();
        }
        match self.copy.spare {
            Some(secret) => Ok(secret),
            None => Ok(*self.copy.spare.insert(super::random_secret()?)),
        }
    }

    /// Whether this profile has nothing of a group, so that nothing is lost if a backup takes its place.
    pub fn is_unused(&self) -> bool {
        self.log.is_none()
    }

    /// Only someone else can add us back. An owner without an admin would be stuck.
    pub fn nobody_could_add_us_back(&self) -> bool {
        // The app of someone who left does nothing for the group any more.
        let alone = |r: &tetherless_core::Roster| r.admins().iter().all(|a| self.is_leaving(*a));
        self.my_rank() == Rank::OWNER && self.roster().is_some_and(alone)
    }

    /// Makes a copy of everything for a backup. It has no keys of the group, so whoever restores it has
    /// to be added back.
    ///
    /// `Backup::save` then needs no engine, since a file can take long on a slow drive. Once that
    /// worked, `note_backup` says so.
    pub fn start_backup(&mut self) -> Result<Backup, Error> {
        let community = self.log.as_ref().ok_or(Error::NotMember)?.community();
        // Or restoring it could take the place of a copy that came later.
        self.check_may_encrypt()?;
        if !self.is_in_group() {
            return Err(self.why_not_current());
        }
        let earlier = self.copies_so_far();
        let date = self.date()?;
        self.get_in_step()?;
        // Messages that wait here to be sent leave this PC with the file. An older copy of the profile
        // folder must not use their keys again.
        self.save_mark()?;
        let copied = tetherless_store::copy_for_backup(&self.db, |db| {
            leave_out(db)?;
            set_meta(db, SAVED, &date.to_le_bytes())?;
            set_meta(db, RESTORED, &encode(&(community, &earlier)))
        })?;
        Ok(Backup { copied, date })
    }

    /// Notes that it was saved.
    pub fn note_backup(&mut self, backup: &Backup) -> Result<(), Error> {
        set_meta(&self.db, SAVED, &backup.date.to_le_bytes())
    }

    /// Saves everything to a file that needs only `passphrase` to be opened, also on another PC.
    pub fn save_backup(&mut self, to: &Path, passphrase: &str) -> Result<(), Error> {
        let mut backup = self.start_backup()?;
        backup.save(to, passphrase)?;
        self.note_backup(&backup)
    }

    /// The same, and stops this copy, since the profile goes on elsewhere.
    pub fn move_away(&mut self, to: &Path, passphrase: &str) -> Result<(), Error> {
        if self.nobody_could_add_us_back() {
            return Err(Error::NoAdmin);
        }
        self.check_may_encrypt()?;
        if !self.is_current() {
            return Err(self.why_not_current());
        }
        self.save_backup(to, passphrase)?;
        set_meta(&self.db, RETIRED, &[])?;
        self.copy.retired = true;
        self.outbox.clear();
        self.note_stopped();
        Ok(())
    }

    /// Goes on with this copy after all. If another one has taken its place, asks the group to let this
    /// one in again. The other then stops. An owner may wait for that until they have made someone an
    /// admin there.
    pub fn use_this_copy(&mut self) -> Result<(), Error> {
        let Some(stopped) = self.stopped() else {
            return Ok(());
        };
        self.together(|engine| {
            match stopped {
                Stopped::Retired => {
                    let tx = Nested::begin(&engine.db)?;
                    tx.execute("DELETE FROM meta WHERE name = ?1", [RETIRED])?;
                    let stays: CopyId = random_id()?;
                    set_meta(&tx, STAYS, &stays)?;
                    tx.commit()?;
                    engine.copy = Copy::read(&engine.db)?;
                }
                Stopped::Replaced => {
                    engine.take_over()?;
                    // If we had left from here, another copy has undone that, and now we want to go on.
                    engine.come_back()?;
                }
            }
            engine.address_checked = None;
            engine.events.push(Event::MembersChanged);
            // Nobody looked while this copy was not in use.
            if engine.ask_for_right_keys()? {
                engine.events.push(Event::WrongKeys);
            }
            engine.settle()
        })?;
        // The owner and admins can tell the group themselves. If that does not work now, it is tried
        // again later, as with any repair.
        if stopped == Stopped::Retired && self.my_rank() != Rank::NONE {
            let _ = self.repair();
        }
        Ok(())
    }

    /// When the last backup was made, if ever.
    pub fn last_backup(&self) -> Result<Option<u64>, Error> {
        meta_number(&self.db, SAVED)
    }

    /// Notes who moved to another PC since we last looked. What happened before we joined is not news.
    pub(super) fn note_moves(&mut self) -> Result<(), Error> {
        if !self.is_current() {
            return Ok(());
        }
        let (Some(log), Some(roster)) = (&self.log, self.roster()) else {
            return Ok(());
        };
        let first = meta(&self.db, MOVES_NOTED)?.is_none();
        if !first && roster.moves().is_empty() {
            return Ok(());
        }
        let mut find = self
            .db
            .prepare_cached("SELECT copy FROM moves WHERE member = ?1")?;
        let mut new = Vec::new();
        for (member, moved) in roster.moves() {
            let known: Option<[u8; 16]> = find.query_row([member.0], |r| r.get(0)).optional()?;
            if known != Some(moved.copy) {
                new.push((*member, *moved));
            }
        }
        drop(find);
        if !first && new.is_empty() {
            return Ok(());
        }
        let joined: Option<[u8; 32]> = meta(&self.db, "joined")?.and_then(|b| b.try_into().ok());
        let before = joined
            .filter(|_| first)
            .and_then(|at| log.roster_at(HeaderId(at)));
        let date = self.date()?;
        let tx = Nested::begin(&self.db)?;
        for (member, moved) in new {
            let old = before.is_some_and(|r| r.moved(member) == Some(moved));
            let seen = old || moved.stays || member == self.me.id();
            tx.execute(
                "INSERT OR REPLACE INTO moves (member, copy, number, noted, seen)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![member.0, moved.copy, moved.number as i64, date as i64, seen],
            )?;
        }
        set_meta(&tx, MOVES_NOTED, &[])?;
        tx.commit()?;
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// Everyone whose profile moved to another PC, until the person has seen that.
    pub fn new_moves(&self) -> Result<Vec<Move>, Error> {
        let mut find = self.db.prepare_cached(
            "SELECT member, noted, number FROM moves WHERE seen = 0 ORDER BY noted, member",
        )?;
        let found = find.query_map([], |r| {
            Ok(Move {
                member: MemberId(r.get(0)?),
                noted: r.get::<_, i64>(1)? as u64,
                number: r.get::<_, i64>(2)? as u64,
            })
        })?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    /// The person was told of this move of someone's. A later one is news again.
    pub fn saw_move(&mut self, member: MemberId, number: u64) -> Result<(), Error> {
        self.db.execute(
            "UPDATE moves SET seen = 1 WHERE member = ?1 AND number = ?2",
            params![member.0, number as i64],
        )?;
        Ok(())
    }

    /// For tests: the names of our own notes, and which of them a backup has.
    #[doc(hidden)]
    pub fn notes(&self) -> Result<Vec<(String, bool)>, Error> {
        let mut find = self.db.prepare("SELECT name FROM meta ORDER BY name")?;
        let names = find.query_map([], |r| r.get::<_, String>(0))?;
        let names = names.collect::<Result<Vec<_>, _>>()?;
        let kept = |name: String| {
            let is = is_in_backup(&name);
            (name, is)
        };
        Ok(names.into_iter().map(kept).collect())
    }
}

fn is_in_backup(name: &str) -> bool {
    IN_BACKUP.contains(&name) || EACH_CHANNEL.iter().any(|start| name.starts_with(start))
}

/// Takes the keys of the group out of a copy, and what is only about this PC.
fn leave_out(db: &Connection) -> Result<(), Error> {
    tetherless_store::empty_all_but(db, &TABLES)?;
    let names: Vec<String> = db
        .prepare("SELECT name FROM meta")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for name in names.iter().filter(|name| !is_in_backup(name)) {
        db.execute("DELETE FROM meta WHERE name = ?1", [name])?;
    }
    Ok(())
}
