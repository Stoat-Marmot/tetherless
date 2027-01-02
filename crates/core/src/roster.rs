//! Who belongs to a community, and who may change that.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::{
    channel::{Channel, ChannelId, MAX_CHANNELS, is_allowed_name},
    header::{Change, Header, Leave, MemberId, Moved},
};

/// Most people allowed in one community.
pub const MAX_MEMBERS: usize = 256;
/// Most bots allowed in one community.
pub const MAX_BOTS: usize = 32;

/// Lower ranks have more authority. The owner is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank(u32);

impl Rank {
    pub const OWNER: Self = Self(0);
    /// Everyone without a role, including people who are not members.
    pub const NONE: Self = Self(u32::MAX);

    /// How many admins and owners come before this one.
    pub fn position(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    #[error("only the owner and admins may change membership")]
    NotAdmin,
    #[error("only the owner may set the admin list")]
    NotOwner,
    #[error("only the owner may remove an admin, and nobody may remove the owner")]
    NotRemovable,
    #[error("nobody can be added back without a new request from them")]
    NotAsked,
    #[error("another copy of this profile was faster")]
    AlreadyMoved,
    #[error("the change does not fit the current member list")]
    Conflict,
    #[error("the community is full")]
    Full,
    #[error("there are too many channels")]
    TooManyChannels,
    #[error("a channel cannot have this name")]
    BadChannelName,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roster {
    owner: MemberId,
    admins: Vec<MemberId>,
    members: BTreeSet<MemberId>,
    bots: BTreeSet<MemberId>,
    /// Shared, since the log keeps a list for every step.
    channels: Arc<Vec<Channel>>,
    /// Which copy of each profile counts, for those that moved. Also of people who left, since an old
    /// copy may still be somewhere if they come back. Shared for the same reason.
    moves: Arc<BTreeMap<MemberId, Moved>>,
}

impl Roster {
    pub fn new(owner: MemberId) -> Self {
        Self {
            owner,
            admins: Vec::new(),
            members: BTreeSet::from([owner]),
            bots: BTreeSet::new(),
            channels: Arc::new(vec![Channel::general()]),
            moves: Arc::default(),
        }
    }

    pub fn owner(&self) -> MemberId {
        self.owner
    }

    /// Highest rank first. The owner is not listed.
    pub fn admins(&self) -> &[MemberId] {
        &self.admins
    }

    pub fn members(&self) -> &BTreeSet<MemberId> {
        &self.members
    }

    pub fn bots(&self) -> &BTreeSet<MemberId> {
        &self.bots
    }

    /// The first one is always `ChannelId::GENERAL`. `Log::channels` has them in the order to show.
    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// Which copy of this person's profile counts. Nothing if it never moved.
    pub fn moved(&self, id: MemberId) -> Option<Moved> {
        self.moves.get(&id).copied()
    }

    /// Everyone whose profile moved, also if they left since.
    pub fn moves(&self) -> &BTreeMap<MemberId, Moved> {
        &self.moves
    }

    /// The number of their next move. Only the first copy that the group accepts can have it.
    pub fn next_move(&self, id: MemberId) -> u64 {
        self.moved(id).map_or(0, |m| m.number).saturating_add(1)
    }

    pub fn rank(&self, id: MemberId) -> Rank {
        if id == self.owner {
            return Rank::OWNER;
        }
        match self.admins.iter().position(|a| *a == id) {
            Some(i) => Rank(i as u32 + 1),
            None => Rank::NONE,
        }
    }

    /// Whether someone of this rank may remove a person. One bad admin must not be able to remove
    /// the others, so that is for the owner.
    pub fn may_remove(&self, by: Rank, id: MemberId) -> bool {
        by != Rank::NONE
            && match self.rank(id) {
                Rank::OWNER => false,
                Rank::NONE => true,
                _ => by == Rank::OWNER,
            }
    }

    /// Applies every change in a header, or none of them.
    ///
    /// The log also checks that whoever is added back asked for it.
    pub fn apply(&self, header: &Header) -> Result<Self, Denied> {
        if header.changes.iter().any(|c| matches!(c, Change::Readd(_))) {
            return Err(Denied::NotAsked);
        }
        self.apply_if(header, |roster, by, id| roster.may_remove(by, id))
    }

    /// The same for a header saved earlier. Until 2026-12-31, an admin could remove those ranked
    /// below them, and add people back without their request. A group where that happened must still
    /// open.
    pub fn apply_saved(&self, header: &Header) -> Result<Self, Denied> {
        self.apply_if(header, |roster, by, id| by < roster.rank(id))
    }

    fn apply_if(
        &self,
        header: &Header,
        may_remove: impl Fn(&Self, Rank, MemberId) -> bool,
    ) -> Result<Self, Denied> {
        let rank = self.rank(header.author);
        if rank == Rank::NONE {
            return Err(Denied::NotAdmin);
        }
        let mut next = self.clone();
        // MLS makes all changes at once, in no order. So two about one person could leave them with
        // the group's keys after the last of them removed them here.
        let (mut named, mut channels) = (BTreeSet::new(), BTreeSet::new());
        let mut forgiven = BTreeSet::new();
        for change in &header.changes {
            if change.channel().is_some_and(|id| !channels.insert(id)) {
                return Err(Denied::Conflict);
            }
            if change.member().is_some_and(|id| !named.insert(id)) {
                return Err(Denied::Conflict);
            }
            if let Change::Forgive(id, steps) = change {
                let fits = (1..=Leave::MAX_LISTED).contains(&steps.len())
                    && header.changes.contains(&Change::Add(*id))
                    && forgiven.insert(*id);
                if !fits {
                    return Err(Denied::Conflict);
                }
            }
            if let Some(id) = change.taken_out()
                && next.members.contains(&id)
                && !may_remove(&next, rank, id)
            {
                return Err(Denied::NotRemovable);
            }
            next.apply_one(header.author, rank, change)?;
        }
        Ok(next)
    }

    fn apply_one(&mut self, author: MemberId, rank: Rank, change: &Change) -> Result<(), Denied> {
        let ensure = |ok: bool, err: Denied| if ok { Ok(()) } else { Err(err) };
        match change {
            Change::Add(id) => {
                ensure(!self.bots.contains(id), Denied::Conflict)?;
                ensure(self.members.insert(*id), Denied::Conflict)?;
                ensure(self.members.len() <= MAX_MEMBERS, Denied::Full)
            }
            Change::Remove(_) | Change::Depart(_) => {
                let id = change.taken_out();
                let out = id.is_some_and(|id| self.members.remove(&id));
                ensure(out, Denied::Conflict)?;
                self.admins.retain(|a| Some(*a) != id);
                Ok(())
            }
            Change::Readd(_) | Change::AddBack(_) | Change::Move(..) => {
                // Nobody can replace their own state in a commit they write themselves.
                let own = change.added_back() == Some(author);
                let id = change.member().filter(|_| !own);
                let id = id.filter(|id| self.members.contains(id));
                let id = id.ok_or(Denied::Conflict)?;
                if let Change::Move(_, moved) = change {
                    ensure(moved.number == self.next_move(id), Denied::AlreadyMoved)?;
                    Arc::make_mut(&mut self.moves).insert(id, *moved);
                }
                Ok(())
            }
            Change::SetAdmins(admins) => {
                ensure(rank == Rank::OWNER, Denied::NotOwner)?;
                let unique: BTreeSet<_> = admins.iter().copied().collect();
                let fits = unique.len() == admins.len()
                    && !unique.contains(&self.owner)
                    && unique.is_subset(&self.members);
                ensure(fits, Denied::Conflict)?;
                self.admins.clone_from(admins);
                Ok(())
            }
            Change::AddBot(id) => {
                ensure(!self.members.contains(id), Denied::Conflict)?;
                ensure(self.bots.insert(*id), Denied::Conflict)?;
                ensure(self.bots.len() <= MAX_BOTS, Denied::Full)
            }
            Change::RemoveBot(id) => ensure(self.bots.remove(id), Denied::Conflict),
            // `apply_if` checks it, since it depends on the other changes.
            Change::Forgive(..) => Ok(()),
            Change::SetChannel(channel) => {
                ensure(is_allowed_name(&channel.name), Denied::BadChannelName)?;
                let channels = Arc::make_mut(&mut self.channels);
                if let Some(old) = channels.iter_mut().find(|c| c.id == channel.id) {
                    // What it is for and who can read it stay as they are.
                    let fits = (old.kind, old.keys) == (channel.kind, channel.keys);
                    ensure(fits && old != channel, Denied::Conflict)?;
                    old.clone_from(channel);
                    return Ok(());
                }
                ensure(channels.len() < MAX_CHANNELS, Denied::TooManyChannels)?;
                channels.push(channel.clone());
                Ok(())
            }
            Change::DeleteChannel(id) => {
                let known = *id != ChannelId::GENERAL && self.channel(*id).is_some();
                ensure(known, Denied::Conflict)?;
                Arc::make_mut(&mut self.channels).retain(|c| c.id != *id);
                Ok(())
            }
        }
    }
}
