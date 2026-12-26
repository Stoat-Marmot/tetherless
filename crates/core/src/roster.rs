//! Who belongs to a community, and who may change that.

use std::collections::BTreeSet;

use crate::header::{Change, Header, MemberId};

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
    #[error("the author does not outrank this person")]
    NotOutranked,
    #[error("the change does not fit the current member list")]
    Conflict,
    #[error("the community is full")]
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roster {
    owner: MemberId,
    admins: Vec<MemberId>,
    members: BTreeSet<MemberId>,
    bots: BTreeSet<MemberId>,
}

impl Roster {
    pub fn new(owner: MemberId) -> Self {
        Self {
            owner,
            admins: Vec::new(),
            members: BTreeSet::from([owner]),
            bots: BTreeSet::new(),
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

    pub fn rank(&self, id: MemberId) -> Rank {
        if id == self.owner {
            return Rank::OWNER;
        }
        match self.admins.iter().position(|a| *a == id) {
            Some(i) => Rank(i as u32 + 1),
            None => Rank::NONE,
        }
    }

    /// Applies every change in a header, or none of them.
    pub fn apply(&self, header: &Header) -> Result<Self, Denied> {
        let rank = self.rank(header.author);
        if rank == Rank::NONE {
            return Err(Denied::NotAdmin);
        }
        let mut next = self.clone();
        // MLS makes all changes at once, in no order. So two about one person could leave them with
        // the group's keys after the last of them removed them here.
        let mut named = BTreeSet::new();
        for change in &header.changes {
            if let Change::Add(id) | Change::Remove(id) | Change::Readd(id) = change
                && !named.insert(*id)
            {
                return Err(Denied::Conflict);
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
            Change::Remove(id) => {
                ensure(self.members.contains(id), Denied::Conflict)?;
                ensure(rank < self.rank(*id), Denied::NotOutranked)?;
                self.members.remove(id);
                self.admins.retain(|a| a != id);
                Ok(())
            }
            Change::Readd(id) => {
                // Nobody can replace their own state in a commit they write themselves.
                ensure(self.members.contains(id) && *id != author, Denied::Conflict)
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
        }
    }
}
