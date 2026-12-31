//! The tree of headers, and the rule that picks one version of it.
//!
//! The rule is explained in `docs/decisions/0004-community-log.md`.

use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use crate::{
    header::{Change, HeaderId, Later, MemberId, SignatureCheck, SignedHeader},
    roster::{Denied, Rank, Roster},
};

/// Most headers kept from any one admin. The owner has no limit, so can always remove them.
pub const MAX_PER_ADMIN: usize = 2_000;
/// Most ignored headers remembered, in case someone senior turns out to have built on them.
const MAX_IGNORED: usize = 10_000;
/// Most steps from one person that we keep without understanding them. After an update, the rest
/// comes from other members.
const MAX_LATER_EACH: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InsertError {
    #[error("the header has an unsupported version or too many changes")]
    Unsupported,
    #[error("the signature or author is wrong")]
    BadSignature,
    #[error("the header belongs to another community")]
    WrongCommunity,
    #[error("the parent header has not arrived yet")]
    MissingParent(HeaderId),
    #[error("the change is not allowed: {0}")]
    Denied(#[from] Denied),
    /// Not a fault in whoever passed it on. They may have stored it while it still counted.
    #[error("the author has no authority now, or has added too many steps")]
    Ignored,
}

struct Node {
    signed: SignedHeader,
    /// The member list after this header.
    roster: Roster,
    children: BTreeSet<HeaderId>,
    /// Everyone who wrote this header or one after it.
    authors: BTreeSet<MemberId>,
}

/// The answers that depend on every header, worked out once after each change.
struct Outcome {
    path: Vec<HeaderId>,
    carry_over: CarryOver,
    beyond_us: Vec<Beyond>,
}

/// Steps that count, but that only a newer version of the app understands.
struct Beyond {
    /// Who made the first of them.
    author: MemberId,
    /// The step they build on.
    from: HeaderId,
    /// The most senior person who made any of them.
    rank: Rank,
}

/// Every valid header a device knows for one community.
pub struct Log {
    first: HeaderId,
    nodes: BTreeMap<HeaderId, Node>,
    outcome: OnceCell<Outcome>,
    written: BTreeMap<MemberId, usize>,
    /// Headers not kept, with their parents.
    ignored: BTreeMap<HeaderId, HeaderId>,
    /// Ignored headers that someone has built on, and who did.
    vouched: BTreeMap<HeaderId, MemberId>,
    ask_again: bool,
    /// Steps we cannot read, with their parents and authors.
    later: BTreeMap<HeaderId, (HeaderId, MemberId)>,
}

/// Work from losing versions that `Log::carry_over` says to redo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CarryOver {
    pub remove: BTreeSet<MemberId>,
    pub add: BTreeSet<MemberId>,
}

impl Log {
    pub fn new(first: SignedHeader, check: &impl SignatureCheck) -> Result<Self, InsertError> {
        if !first.header.supported() || !first.header.changes.is_empty() {
            return Err(InsertError::Unsupported);
        }
        if first.header.parent.is_some() {
            return Err(InsertError::WrongCommunity);
        }
        if !first.is_authentic(check) {
            return Err(InsertError::BadSignature);
        }
        let id = first.header.id();
        let roster = Roster::new(first.header.author);
        let node = Node {
            authors: BTreeSet::from([first.header.author]),
            signed: first,
            roster,
            children: BTreeSet::new(),
        };
        Ok(Self {
            first: id,
            nodes: BTreeMap::from([(id, node)]),
            outcome: OnceCell::new(),
            written: BTreeMap::new(),
            ignored: BTreeMap::new(),
            vouched: BTreeMap::new(),
            ask_again: false,
            later: BTreeMap::new(),
        })
    }

    pub fn community(&self) -> HeaderId {
        self.first
    }

    pub fn get(&self, id: HeaderId) -> Option<&SignedHeader> {
        self.nodes.get(&id).map(|n| &n.signed)
    }

    /// The member list as it was after a header.
    pub fn roster_at(&self, id: HeaderId) -> Option<&Roster> {
        self.nodes.get(&id).map(|n| &n.roster)
    }

    /// Every header with the member list after it, in no useful order.
    pub fn iter(&self) -> impl Iterator<Item = (HeaderId, &SignedHeader, &Roster)> {
        self.nodes.iter().map(|(id, n)| (*id, &n.signed, &n.roster))
    }

    /// How many headers are kept.
    pub fn size(&self) -> usize {
        self.nodes.len()
    }

    /// The headers someone who is not a member now may see.
    ///
    /// Those are any that were added while they belonged, including their own removal, but
    /// nothing after it. If their version lost, they also see as far as the header that beat it,
    /// or they would never know.
    pub fn visible_to(&self, peer: MemberId) -> BTreeSet<HeaderId> {
        // Someone added on a losing version needs the winning one before they can ask to be kept.
        if self.carry_over().add.contains(&peer) {
            return self.nodes.keys().copied().collect();
        }
        let belongs = |id: &HeaderId| self.nodes[id].roster.members().contains(&peer);
        let parent = |id: &HeaderId| self.nodes[id].signed.header.parent;
        let mut out: BTreeSet<_> = self
            .nodes
            .keys()
            .copied()
            .filter(|id| parent(id).is_some_and(|p| belongs(&p)))
            .collect();

        // Everything before a version they belong to.
        let mut theirs = BTreeSet::new();
        for id in self.nodes.keys().filter(|id| belongs(id)) {
            for at in self.ancestors(*id) {
                // Stops where an earlier one already went.
                if !theirs.insert(at) {
                    break;
                }
            }
        }
        let path = self.winning_path();
        let Some(fork) = path.iter().rposition(|id| theirs.contains(id)) else {
            return out;
        };
        let roster = &self.nodes[&path[fork]].roster;
        // The most senior person whose work is in their losing version, if it starts here.
        let losing = self.nodes[&path[fork]]
            .children
            .iter()
            .filter(|c| theirs.contains(c))
            .flat_map(|c| self.subtree(*c))
            .filter(|n| theirs.contains(&n.signed.header.id()))
            .map(|n| roster.rank(n.signed.header.author))
            .min();
        if let Some(losing) = losing {
            for id in &path[fork + 1..] {
                out.insert(*id);
                if roster.rank(self.nodes[id].signed.header.author) <= losing {
                    break;
                }
            }
        }
        out
    }

    /// A header and everything before it, latest first.
    pub fn ancestors(&self, id: HeaderId) -> impl Iterator<Item = HeaderId> {
        let known = self.nodes.contains_key(&id).then_some(id);
        std::iter::successors(known, |at| self.nodes.get(at)?.signed.header.parent)
    }

    /// Adds a header from anywhere. Adding one twice has no effect.
    ///
    /// Ignores headers from people with no authority in the winning version. Those can never
    /// change which version wins, because removing or demoting someone takes a more senior person,
    /// and that person's work already counts for more. So devices agree whether or not they
    /// have them, and nobody can fill the log after losing their role.
    ///
    /// The exception is a header that someone more senior has built on. See `vouch`.
    pub fn insert(
        &mut self,
        signed: SignedHeader,
        check: &impl SignatureCheck,
    ) -> Result<HeaderId, InsertError> {
        let (id, author) = (signed.header.id(), signed.header.author);
        if self.nodes.contains_key(&id) {
            return Ok(id);
        }
        let parent = self.examine(&signed, check);
        let wanted = self.may_add(author) || self.is_vouched(id, author);
        match parent {
            Err(InsertError::MissingParent(parent)) if self.ignored.contains_key(&parent) => {
                if !signed.is_authentic(check) {
                    return Err(InsertError::BadSignature);
                }
                if !wanted {
                    return Err(self.ignore(id, parent));
                }
                let by = self.vouched.get(&id).copied().unwrap_or(author);
                self.vouch(parent, by);
                Err(InsertError::MissingParent(parent))
            }
            Err(e) => Err(e),
            Ok((parent, _)) if !wanted => Err(self.ignore(id, parent)),
            Ok((parent, roster)) => {
                let admins = self.roster().admins().to_vec();
                self.add(id, parent, signed, roster);
                self.vouched.remove(&id);
                // Someone may have gained authority, so what we ignored could count now.
                if !self.ignored.is_empty() && self.roster().admins() != admins {
                    self.ignored.clear();
                    self.ask_again = true;
                }
                Ok(id)
            }
        }
    }

    /// Adds a header this device chose to keep earlier. It must still be valid.
    pub fn restore(
        &mut self,
        signed: SignedHeader,
        check: &impl SignatureCheck,
    ) -> Result<(), InsertError> {
        let id = signed.header.id();
        if !self.nodes.contains_key(&id) {
            let (parent, roster) = self.examine(&signed, check)?;
            self.add(id, parent, signed, roster);
        }
        Ok(())
    }

    /// Notes a step that we cannot read. If it counts, we must not go on without it.
    ///
    /// Only from people who may change the group, as far as we know.
    pub fn keep_later(
        &mut self,
        step: &Later,
        check: &impl SignatureCheck,
    ) -> Result<(), InsertError> {
        if self.has_later(step.id) {
            return Ok(());
        }
        let parent = step.parent.ok_or(InsertError::WrongCommunity)?;
        match self.nodes.get(&parent) {
            Some(node) if node.roster.rank(step.author) == Rank::NONE => {
                return Err(Denied::NotAdmin.into());
            }
            None if !self.has_later(parent) => return Err(InsertError::MissingParent(parent)),
            _ => {}
        }
        let theirs = self.later.values().filter(|(_, by)| *by == step.author);
        if !self.may_add(step.author) || theirs.count() >= MAX_LATER_EACH {
            return Err(InsertError::Ignored);
        }
        if !step.is_authentic(check) {
            return Err(InsertError::BadSignature);
        }
        self.later.insert(step.id, (parent, step.author));
        self.outcome.take();
        Ok(())
    }

    /// Whether this is a step we keep but cannot read.
    pub fn has_later(&self, id: HeaderId) -> bool {
        self.later.contains_key(&id)
    }

    /// Who changed the group in a way that we cannot follow, if that change counts. It does not if
    /// someone more senior has built on something else since.
    pub fn beyond_us(&self) -> Option<MemberId> {
        self.outcome().beyond_us.first().map(|b| b.author)
    }

    /// Whether a step by this person would count for more than everything we cannot read. Otherwise
    /// an admin could stop the whole group with a step that nobody understands.
    pub fn may_override(&self, id: MemberId) -> bool {
        let mut beyond = self.outcome().beyond_us.iter();
        beyond.all(|b| self.nodes[&b.from].roster.rank(id) < b.rank)
    }

    fn find_beyond(&self, path: &[HeaderId]) -> Vec<Beyond> {
        let mut found = Vec::new();
        if self.later.is_empty() {
            return found;
        }
        let mut after: BTreeMap<HeaderId, Vec<HeaderId>> = BTreeMap::new();
        for (id, (parent, _)) in &self.later {
            after.entry(*parent).or_default().push(*id);
        }
        for (at, from) in path.iter().enumerate() {
            let roster = &self.nodes[from].roster;
            for first in after.get(from).into_iter().flatten() {
                let (mut queue, mut rank) = (vec![*first], Rank::NONE);
                while let Some(id) = queue.pop() {
                    rank = rank.min(roster.rank(self.later[&id].1));
                    queue.extend(after.get(&id).into_iter().flatten());
                }
                // The same rule as in `choose`.
                let ours = path
                    .get(at + 1)
                    .map(|next| (self.most_senior(*from, *next), *next));
                if ours.is_none_or(|ours| (rank, *first) < ours) {
                    let author = self.later[first].1;
                    let from = *from;
                    found.push(Beyond { author, from, rank });
                }
            }
        }
        found
    }

    /// Whether a person's next header would be kept.
    pub fn may_add(&self, author: MemberId) -> bool {
        match self.roster().rank(author) {
            Rank::OWNER => true,
            Rank::NONE => false,
            _ => self.written.get(&author).copied().unwrap_or(0) < MAX_PER_ADMIN,
        }
    }

    /// Whether we were given this header and chose not to keep it.
    pub fn is_ignored(&self, id: HeaderId) -> bool {
        self.ignored.contains_key(&id)
    }

    /// True once after ignored headers may have started to count. Ask other members for them.
    pub fn take_ask_again(&mut self) -> bool {
        std::mem::take(&mut self.ask_again)
    }

    fn ignore(&mut self, id: HeaderId, parent: HeaderId) -> InsertError {
        if self.ignored.len() >= MAX_IGNORED {
            self.ignored.clear();
        }
        self.ignored.insert(id, parent);
        InsertError::Ignored
    }

    /// Notes that `by` built on an ignored header, so it and the ignored ones before it are kept
    /// when they next arrive. Without this, we could never follow `by`'s version.
    fn vouch(&mut self, mut id: HeaderId, by: MemberId) {
        if self.vouched.len() >= MAX_IGNORED {
            self.vouched.clear();
        }
        while let Some(parent) = self.ignored.remove(&id) {
            self.vouched.insert(id, by);
            id = parent;
        }
    }

    /// Only someone who outranks the author can vouch, so nobody can lift their own limit.
    fn is_vouched(&self, id: HeaderId, author: MemberId) -> bool {
        let roster = self.roster();
        self.vouched
            .get(&id)
            .is_some_and(|by| roster.rank(*by) < roster.rank(author))
    }

    /// Checks a header by itself, and returns its parent and the member list after it.
    fn examine(
        &self,
        signed: &SignedHeader,
        check: &impl SignatureCheck,
    ) -> Result<(HeaderId, Roster), InsertError> {
        if !signed.header.supported() {
            return Err(InsertError::Unsupported);
        }
        let parent = signed.header.parent.ok_or(InsertError::WrongCommunity)?;
        let node = self
            .nodes
            .get(&parent)
            .ok_or(InsertError::MissingParent(parent))?;
        let roster = node.roster.apply(&signed.header)?;
        // Checked last because it is the slowest step.
        if !signed.is_authentic(check) {
            return Err(InsertError::BadSignature);
        }
        Ok((parent, roster))
    }

    fn add(&mut self, id: HeaderId, parent: HeaderId, signed: SignedHeader, roster: Roster) {
        let author = signed.header.author;
        *self.written.entry(author).or_default() += 1;
        self.nodes.insert(
            id,
            Node {
                signed,
                roster,
                children: BTreeSet::new(),
                authors: BTreeSet::from([author]),
            },
        );
        if let Some(node) = self.nodes.get_mut(&parent) {
            node.children.insert(id);
        }
        // Once one header lists the author, every header before it already does.
        let mut at = Some(parent);
        while let Some(node) = at.and_then(|id| self.nodes.get_mut(&id)) {
            if !node.authors.insert(author) {
                break;
            }
            at = node.signed.header.parent;
        }
        self.outcome.take();
    }

    fn outcome(&self) -> &Outcome {
        self.outcome.get_or_init(|| {
            let path = self.find_path();
            let carry_over = self.find_carry_over(&path);
            let beyond_us = self.find_beyond(&path);
            Outcome {
                path,
                carry_over,
                beyond_us,
            }
        })
    }

    /// The headers of the winning version, from the first to the latest.
    pub fn winning_path(&self) -> &[HeaderId] {
        &self.outcome().path
    }

    fn find_path(&self) -> Vec<HeaderId> {
        let mut path = vec![self.first];
        let mut at = self.first;
        while let Some(next) = self.choose(at) {
            path.push(next);
            at = next;
        }
        path
    }

    /// The latest header of the winning version.
    pub fn tip(&self) -> HeaderId {
        self.winning_path().last().copied().unwrap_or(self.first)
    }

    /// The current member list.
    pub fn roster(&self) -> &Roster {
        &self.nodes[&self.tip()].roster
    }

    /// Removals and additions made in losing versions that the winning one lacks.
    ///
    /// Only counts work by people who could still do it now, so nobody can use an old-dated
    /// version to have honest admins act for them.
    pub fn carry_over(&self) -> &CarryOver {
        &self.outcome().carry_over
    }

    fn find_carry_over(&self, path: &[HeaderId]) -> CarryOver {
        let winning: BTreeSet<_> = path.iter().copied().collect();
        let roster = &self.nodes[path.last().unwrap_or(&self.first)].roster;
        let mut out = CarryOver::default();
        // A removal in any version beats an addition in another. They can be invited again.
        let mut gone = BTreeSet::new();
        // Removals the winning version has made since. Anyone back after that was invited
        // again, and anyone still gone should stay gone.
        let mut settled = BTreeSet::new();
        // Latest first, so each step sees only the removals after it.
        for id in path.iter().rev() {
            let children = &self.nodes[id].children;
            if children.len() < 2 {
                settled.extend(removals(&self.nodes[id]));
                continue;
            }
            let (mut removed, mut added) = (BTreeSet::new(), BTreeSet::new());
            let mut counts = false;
            for child in children.iter().filter(|c| !winning.contains(c)) {
                for node in self.subtree(*child) {
                    let rank = roster.rank(node.signed.header.author);
                    if rank == Rank::NONE {
                        continue;
                    }
                    counts = true;
                    removed.extend(removals(node).filter(|m| rank < roster.rank(*m)));
                    added.extend(node.signed.header.changes.iter().filter_map(|c| match c {
                        Change::Add(m) => Some(*m),
                        _ => None,
                    }));
                }
            }
            // Some devices lack steps by people without authority, so those must change nothing.
            if !counts {
                settled.extend(removals(&self.nodes[id]));
                continue;
            }
            let absent = |m: &MemberId| !roster.members().contains(m);
            out.add.extend(added.into_iter().filter(absent));
            gone.extend(settled.iter().chain(&removed).copied());
            out.remove.extend(
                removed
                    .into_iter()
                    .filter(|m| !absent(m) && !settled.contains(m)),
            );
            settled.extend(removals(&self.nodes[id]));
        }
        out.add.retain(|m| !gone.contains(m));
        out
    }

    fn subtree(&self, root: HeaderId) -> impl Iterator<Item = &Node> {
        let mut queue = vec![root];
        std::iter::from_fn(move || {
            let node = &self.nodes[&queue.pop()?];
            queue.extend(&node.children);
            Some(node)
        })
    }

    /// Picks between the children of a header: the one whose version contains the most senior
    /// person's work, as ranked before the split.
    ///
    /// Removing or demoting someone takes a person above them, so that work always outweighs
    /// anything the removed or demoted person signs on an older header.
    fn choose(&self, parent: HeaderId) -> Option<HeaderId> {
        let node = &self.nodes[&parent];
        if node.children.len() < 2 {
            return node.children.first().copied();
        }
        node.children
            .iter()
            .copied()
            .min_by_key(|child| (self.most_senior(parent, *child), *child))
    }

    /// The highest rank, as it was at `parent`, of anyone whose work is in this child's version.
    fn most_senior(&self, parent: HeaderId, child: HeaderId) -> Rank {
        let roster = &self.nodes[&parent].roster;
        let authors = self.nodes[&child].authors.iter();
        authors.map(|a| roster.rank(*a)).min().unwrap_or(Rank::NONE)
    }
}

fn removals(node: &Node) -> impl Iterator<Item = MemberId> {
    node.signed.header.changes.iter().filter_map(|c| match c {
        Change::Remove(m) => Some(*m),
        _ => None,
    })
}
