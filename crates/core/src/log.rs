//! The tree of headers, and the rule that picks one version of it.
//!
//! The rule is explained in `docs/decisions/0004-community-log.md`.

use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use crate::{
    channel::{Channel, ChannelId, MAX_CHANNELS},
    header::{Change, Header, HeaderId, Later, Leave, MemberId, SignatureCheck, SignedHeader},
    roster::{Denied, Rank, Roster},
};

/// Most headers kept from any one admin. The owner has no limit, so can always remove them.
pub const MAX_PER_ADMIN: usize = 2_000;
/// Most ignored headers remembered, in case someone senior turns out to have built on them.
const MAX_IGNORED: usize = 10_000;
/// Most steps from one person that we keep without understanding them. After an update, the rest
/// comes from other members.
const MAX_LATER_EACH: usize = 200;
/// How many steps on losing versions we keep from someone who has lost their authority, if we get them
/// only after that. Once there are this many, none of theirs says anything about channels any more.
pub const MAX_LOST_EACH: usize = 32;
/// Most bytes of such steps from one person, or an admin could fill everyone's disk.
const MAX_LATER_BYTES: usize = 16 * 1024 * 1024;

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
    channels: Vec<Channel>,
    carry_over: CarryOver,
    let_in: LetIn,
    not_made: Removals,
    real_channels: BTreeSet<ChannelId>,
    beyond_us: Vec<Beyond>,
}

/// The steps on losing versions that let each person in or added them back, and have not been undone by
/// a removal or by leaving after that. With the keys they asked with, if they had to ask.
type LetIn = BTreeMap<MemberId, Vec<(HeaderId, Option<[u8; 32]>)>>;

/// The steps on losing versions that removed each person, where that has not been made again since.
type Removals = BTreeMap<MemberId, Vec<HeaderId>>;

/// Steps that count, but that only a newer version of the app understands.
struct Beyond {
    /// Who to name for it.
    author: MemberId,
    /// The step they build on.
    from: HeaderId,
    /// The most senior person who made any of them.
    rank: Rank,
    /// Everyone who made one.
    authors: BTreeSet<MemberId>,
}

/// A step that we cannot read.
struct Unread {
    parent: HeaderId,
    author: MemberId,
    /// With its encrypted half, in bytes.
    size: usize,
}

/// A header that was not kept.
struct Ignored {
    parent: HeaderId,
    author: MemberId,
    /// Nothing can make it right, whoever builds on it.
    wrong: bool,
}

/// Every valid header a device knows for one community.
pub struct Log {
    first: HeaderId,
    nodes: BTreeMap<HeaderId, Node>,
    outcome: OnceCell<Outcome>,
    written: BTreeMap<MemberId, usize>,
    ignored: BTreeMap<HeaderId, Ignored>,
    /// Ignored headers that someone has built on, and who did.
    vouched: BTreeMap<HeaderId, MemberId>,
    ask_again: bool,
    later: BTreeMap<HeaderId, Unread>,
}

/// Work from losing versions that `Log::carry_over` says to redo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CarryOver {
    pub remove: BTreeSet<MemberId>,
    pub add: BTreeSet<MemberId>,
    /// At most one for each channel.
    pub channels: Vec<Change>,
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

    /// These headers and everything that follows any of them.
    pub fn since(&self, from: &[HeaderId]) -> BTreeSet<HeaderId> {
        let mut found = BTreeSet::new();
        let mut next: Vec<_> = from.to_vec();
        while let Some(id) = next.pop() {
            if let Some(node) = self.nodes.get(&id)
                && found.insert(id)
            {
                next.extend(&node.children);
            }
        }
        found
    }

    /// How many headers are kept.
    pub fn size(&self) -> usize {
        self.nodes.len()
    }

    /// The headers someone who is not a member now may see.
    ///
    /// Those are any that were added while they belonged, including their own removal, but
    /// nothing after it. If their version lost, they also see as far as the header that beat it,
    /// or they would never know. `will_be_back` is whether they were added on a losing version, and
    /// still want to be in the group.
    pub fn visible_to(&self, peer: MemberId, will_be_back: bool) -> BTreeSet<HeaderId> {
        // They need the winning version before they can ask to be kept.
        if will_be_back {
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
            .filter(|(id, _)| theirs.contains(id))
            .map(|(_, n)| roster.rank(n.signed.header.author))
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
        let parent = self.examine(&signed, check, Roster::apply);
        let wanted = self.may_add(author) || self.is_vouched(id, author);
        match parent {
            Err(InsertError::MissingParent(parent)) if self.ignored.contains_key(&parent) => {
                if !signed.is_authentic(check) {
                    return Err(InsertError::BadSignature);
                }
                Err(self.build_on_ignored(id, parent, author, wanted))
            }
            Err(InsertError::Unsupported | InsertError::Denied(_))
                if signed.header.may_be_kept_unread() =>
            {
                Err(self.refuse(&signed.into(), check))
            }
            // It was allowed until 2026-12-31, so whoever passes it on may have done nothing wrong.
            Err(InsertError::Denied(Denied::NotRemovable | Denied::NotAsked))
                if self.examine(&signed, check, Roster::apply_saved).is_ok() =>
            {
                Err(self.refuse(&signed.into(), check))
            }
            Err(e) => Err(e),
            Ok((parent, _)) if !wanted && !self.has_room_for_lost(author) => {
                Err(self.ignore(id, parent, author))
            }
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
            let (parent, roster) = self.examine(&signed, check, Roster::apply_saved)?;
            self.add(id, parent, signed, roster);
        }
        Ok(())
    }

    /// Notes a step that we cannot read. If it counts, we must not go on without it. `size` is that
    /// of all we would keep of it.
    ///
    /// Only from people who may change the group, as far as we know. A newer version may let others
    /// make some steps, so whoever passes those on has done nothing wrong.
    pub fn keep_later(
        &mut self,
        step: &Later,
        size: usize,
        check: &impl SignatureCheck,
    ) -> Result<(), InsertError> {
        if self.has_later(step.id) {
            return Ok(());
        }
        let parent = step.parent.ok_or(InsertError::WrongCommunity)?;
        let on_ignored = self.ignored.contains_key(&parent);
        let had_a_say = match self.nodes.get(&parent) {
            Some(node) if !node.roster.members().contains(&step.author) => {
                return Err(Denied::NotAdmin.into());
            }
            Some(node) => node.roster.rank(step.author) != Rank::NONE,
            None if on_ignored || self.has_later(parent) => true,
            None => return Err(InsertError::MissingParent(parent)),
        };
        if !step.is_authentic(check) {
            return Err(InsertError::BadSignature);
        }
        let wanted = had_a_say
            && (self.is_vouched(step.id, step.author)
                || self.may_add(step.author) && self.has_room_for(step.author, size));
        if on_ignored {
            return Err(self.build_on_ignored(step.id, parent, step.author, wanted));
        }
        if !wanted {
            return Err(self.ignore(step.id, parent, step.author));
        }
        self.add_later(step, parent, size);
        Ok(())
    }

    /// Notes one this device chose to keep earlier. Its author may have lost their role since, but
    /// someone may have built on it.
    pub fn restore_later(&mut self, step: &Later, size: usize) -> Result<(), InsertError> {
        let parent = step.parent.ok_or(InsertError::WrongCommunity)?;
        if !self.nodes.contains_key(&parent) && !self.has_later(parent) {
            return Err(InsertError::MissingParent(parent));
        }
        if !self.has_later(step.id) {
            self.add_later(step, parent, size);
        }
        Ok(())
    }

    fn add_later(&mut self, step: &Later, parent: HeaderId, size: usize) {
        let author = step.author;
        let unread = Unread {
            parent,
            author,
            size,
        };
        self.later.insert(step.id, unread);
        self.vouched.remove(&step.id);
        self.outcome.take();
    }

    fn has_room_for(&self, author: MemberId, size: usize) -> bool {
        let theirs = || self.later.values().filter(|s| s.author == author);
        theirs().count() < MAX_LATER_EACH
            && theirs().map(|s| s.size).sum::<usize>() + size <= MAX_LATER_BYTES
    }

    /// Makes room for the encrypted half of a step that came without it.
    pub fn grow_later(&mut self, id: HeaderId, by: usize) -> bool {
        let Some(author) = self.later.get(&id).map(|s| s.author) else {
            return false;
        };
        let fits = self.later.values().filter(|s| s.author == author);
        let fits = fits.map(|s| s.size).sum::<usize>() + by <= MAX_LATER_BYTES;
        if fits && let Some(step) = self.later.get_mut(&id) {
            step.size += by;
        }
        fits
    }

    /// Never keeps this step or what builds on it. An older app may offer it again and again, and
    /// has done nothing wrong.
    pub fn refuse(&mut self, step: &Later, check: &impl SignatureCheck) -> InsertError {
        let Some(parent) = step.parent else {
            return InsertError::WrongCommunity;
        };
        if !step.is_authentic(check) {
            return InsertError::BadSignature;
        }
        self.ignore(step.id, parent, step.author);
        if let Some(ignored) = self.ignored.get_mut(&step.id) {
            ignored.wrong = true;
        }
        InsertError::Ignored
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
    pub fn outranks_beyond(&self, id: MemberId) -> bool {
        let mut beyond = self.outcome().beyond_us.iter();
        beyond.all(|b| self.nodes[&b.from].roster.rank(id) < b.rank)
    }

    /// Whether this person may make these changes without knowing what else has changed. That undoes
    /// it, and it may have been a removal. So it takes more than rank: only removing or demoting
    /// someone who did it shows that they mean to.
    pub fn may_override(&self, id: MemberId, changes: &[Change]) -> bool {
        let beyond = &self.outcome().beyond_us;
        let authors = beyond.iter().flat_map(|b| &b.authors);
        let mut authors = authors.filter(|a| self.roster().rank(**a) != Rank::NONE);
        beyond.is_empty()
            || self.outranks_beyond(id) && authors.any(|a| takes_power_from(*a, changes))
    }

    /// Everyone who may have made what keeps us from going on after `at`. An altered app can build on
    /// an honest step so that it counts, so the first author may be innocent.
    pub fn authors_in_the_way(&self, at: HeaderId) -> BTreeSet<MemberId> {
        let author = |id: &HeaderId| self.nodes[id].signed.header.author;
        let path = self.winning_path();
        let mut authors: BTreeSet<_> = match path.iter().position(|id| *id == at) {
            Some(index) => path.get(index + 1).map(author).into_iter().collect(),
            None => {
                let ours: BTreeSet<_> = self.ancestors(at).collect();
                path.iter()
                    .filter(|id| !ours.contains(id))
                    .map(author)
                    .collect()
            }
        };
        let beyond = self.outcome().beyond_us.iter();
        authors.extend(beyond.flat_map(|b| &b.authors));
        authors
    }

    /// Whether the owner's version would win if they built on this header. It always does, unless
    /// they built on another version too, as with an old copy of their profile.
    pub fn owner_would_win_from(&self, at: HeaderId) -> bool {
        let has_owner =
            |parent: &HeaderId, child: &HeaderId| self.most_senior(*parent, *child) == Rank::OWNER;
        let mut child = at;
        for parent in self.ancestors(at).skip(1) {
            let others = self.nodes[&parent].children.iter();
            // The same rule as in `choose`, once ours has the owner's work too.
            if others
                .filter(|c| **c < child)
                .any(|c| has_owner(&parent, c))
            {
                return false;
            }
            child = parent;
        }
        // Theirs may get any hash, so here we cannot know.
        !self.nodes[&at].children.iter().any(|c| has_owner(&at, c))
    }

    /// Where the winning version would leave our path, if we could read everything.
    fn find_beyond(&self, path: &[HeaderId]) -> Vec<Beyond> {
        let mut found = Vec::new();
        if self.later.is_empty() {
            return found;
        }
        let mut after: BTreeMap<HeaderId, Vec<HeaderId>> = BTreeMap::new();
        for (id, step) in &self.later {
            after.entry(step.parent).or_default().push(*id);
        }
        let authors_from = |first: HeaderId| {
            let (mut queue, mut authors) = (vec![first], BTreeSet::new());
            while let Some(id) = queue.pop() {
                authors.insert(self.later[&id].author);
                queue.extend(after.get(&id).into_iter().flatten());
            }
            authors
        };
        // Everyone who made one that builds on this header, or on one after it.
        let mut unread: BTreeMap<HeaderId, BTreeSet<MemberId>> = BTreeMap::new();
        for (from, firsts) in after.iter().filter(|(id, _)| self.nodes.contains_key(id)) {
            let authors: BTreeSet<_> = firsts.iter().flat_map(|id| authors_from(*id)).collect();
            for at in self.ancestors(*from) {
                let all = unread.entry(at).or_default();
                let before = all.len();
                all.extend(&authors);
                // Once one header has them all, so does every header before it.
                if all.len() == before {
                    break;
                }
            }
        }
        for (at, from) in path.iter().enumerate() {
            let node = &self.nodes[from];
            let highest = |authors: &BTreeSet<MemberId>| {
                let ranked = authors.iter().map(|a| (node.roster.rank(*a), *a));
                ranked.min().expect("each step has an author")
            };
            let next = path.get(at + 1);
            // The same rule as in `choose`.
            let ours = next.map(|next| {
                let read = self.most_senior(*from, *next);
                let all = unread.get(next).map_or(read, |a| read.min(highest(a).0));
                (all, *next)
            });
            let unreadable = after.get(from).into_iter().flatten().map(|first| {
                let authors = authors_from(*first);
                (
                    highest(&authors).0,
                    *first,
                    self.later[first].author,
                    authors,
                )
            });
            let others = node.children.iter().filter(|c| Some(*c) != next);
            let others = others.filter_map(|child| {
                let authors = unread.get(child)?.clone();
                let (rank, author) = highest(&authors);
                let rank = rank.min(self.most_senior(*from, *child));
                Some((rank, *child, author, authors))
            });
            for (rank, id, author, authors) in unreadable.chain(others) {
                if ours.is_none_or(|ours| (rank, id) < ours) {
                    let from = *from;
                    found.push(Beyond {
                        author,
                        from,
                        rank,
                        authors,
                    });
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

    /// Whether to keep another step that someone made while they still had authority, which they have
    /// lost since. It cannot win, and nothing in it is done again. But it says what they did with a
    /// channel, and who they let in. A few, since they can go on signing such steps for ever.
    fn has_room_for_lost(&self, author: MemberId) -> bool {
        self.roster().rank(author) == Rank::NONE
            && self.lost_by(author, self.winning_path()) < MAX_LOST_EACH
    }

    /// How many steps by this person we have that are not on this path.
    fn lost_by(&self, author: MemberId, path: &[HeaderId]) -> usize {
        let all = self.written.get(&author).copied().unwrap_or(0);
        let won = path.iter();
        let won = won.filter(|id| self.nodes[id].signed.header.author == author);
        all.saturating_sub(won.count())
    }

    /// Whether we have any use for the encrypted half of this step. Not if its author has lost their
    /// authority and it did not win. Otherwise they could fill everyone's disk with those.
    pub fn wants_half(&self, id: HeaderId) -> bool {
        let author = self.get(id).map(|s| s.header.author);
        let trusted = author.is_some_and(|a| self.roster().rank(a) != Rank::NONE);
        trusted || self.winning_path().contains(&id)
    }

    /// The headers that we chose not to keep, so that nobody sends them again and again. Not all of
    /// them if there are very many.
    pub fn ignored(&self) -> impl Iterator<Item = HeaderId> {
        self.ignored.keys().copied().take(MAX_PER_ADMIN)
    }

    /// Whether we were given this header and chose not to keep it.
    pub fn is_ignored(&self, id: HeaderId) -> bool {
        self.ignored.contains_key(&id)
    }

    /// True once after ignored headers may have started to count. Ask other members for them.
    pub fn take_ask_again(&mut self) -> bool {
        std::mem::take(&mut self.ask_again)
    }

    fn ignore(&mut self, id: HeaderId, parent: HeaderId, author: MemberId) -> InsertError {
        if self.ignored.len() >= MAX_IGNORED {
            self.ignored.clear();
        }
        let wrong = false;
        let step = Ignored {
            parent,
            author,
            wrong,
        };
        self.ignored.insert(id, step);
        InsertError::Ignored
    }

    /// What to answer to a header that builds on one we ignored.
    fn build_on_ignored(
        &mut self,
        id: HeaderId,
        parent: HeaderId,
        author: MemberId,
        wanted: bool,
    ) -> InsertError {
        let by = self.vouched.get(&id).copied().unwrap_or(author);
        if wanted && self.vouch(parent, by) {
            return InsertError::MissingParent(parent);
        }
        self.ignore(id, parent, author)
    }

    /// Notes that `by` built on an ignored header, so it and the ignored ones before it are kept
    /// when they next arrive. Without this, we could never follow `by`'s version.
    ///
    /// Returns false if they would only be ignored again. Asking for them would then never end.
    fn vouch(&mut self, id: HeaderId, by: MemberId) -> bool {
        let rank = self.roster().rank(by);
        let mut ids = Vec::new();
        let mut at = id;
        while let Some(step) = self.ignored.get(&at) {
            if step.wrong || self.roster().rank(step.author) <= rank {
                return false;
            }
            ids.push(at);
            at = step.parent;
        }
        if self.vouched.len() >= MAX_IGNORED {
            self.vouched.clear();
        }
        for id in ids {
            self.ignored.remove(&id);
            self.vouched.insert(id, by);
        }
        true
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
        apply: impl Fn(&Roster, &Header) -> Result<Roster, Denied>,
    ) -> Result<(HeaderId, Roster), InsertError> {
        if !signed.header.supported() {
            return Err(InsertError::Unsupported);
        }
        let parent = signed.header.parent.ok_or(InsertError::WrongCommunity)?;
        let node = self
            .nodes
            .get(&parent)
            .ok_or(InsertError::MissingParent(parent))?;
        let roster = apply(&node.roster, &signed.header)?;
        // Checked last because it is the slowest step.
        if !signed.is_authentic(check) {
            return Err(InsertError::BadSignature);
        }
        self.check_requests(parent, &signed.header.changes, check)?;
        Ok((parent, roster))
    }

    /// Whether everyone added back or taken out after `parent` asked for it, and that was not used yet.
    /// Without this, an admin could lock anyone out by adding them back with keys that they no
    /// longer have.
    pub fn check_requests(
        &self,
        parent: HeaderId,
        changes: &[Change],
        check: &impl SignatureCheck,
    ) -> Result<(), Denied> {
        for change in changes {
            if let Change::Depart(leave) = change {
                // Or an admin could use it again after they came back.
                let fits = leave.community == self.first
                    && self.left_since(parent, leave)
                    && leave.is_authentic(check);
                if !fits {
                    return Err(Denied::NotAsked);
                }
            }
            let Some((request, moved)) = change.request() else {
                continue;
            };
            let member = request.member();
            let mut before = self.ancestors(parent);
            let reached = before.find(|at| *at == request.tip || self.adds(*at, member));
            if reached != Some(request.tip) || !request.is_authentic(moved, check) {
                return Err(Denied::NotAsked);
            }
        }
        Ok(())
    }

    /// Whether they left after they were last let in or added back, going by this step and those before.
    fn left_since(&self, at: HeaderId, leave: &Leave) -> bool {
        let member = leave.member();
        let mut before = self.ancestors(at);
        let last = before.find_map(|id| Some((id, self.get(id)?.header.lets_in(member)?)));
        last.is_none_or(|(id, keys)| leave.is_after(id, keys))
    }

    /// Whether someone still wants to be out of the group. Not once they were let in or added back after
    /// they signed this, also on a version that lost: then they changed their mind.
    pub fn still_leaves(&self, leave: &Leave) -> bool {
        let lost = self.outcome().let_in.get(&leave.member());
        leave.community == self.first
            && self.left_since(self.tip(), leave)
            && lost.is_none_or(|all| all.iter().all(|(id, keys)| leave.is_after(*id, *keys)))
    }

    /// What someone who leaves now has to list: every step that let them in and may count, latest first
    /// on the winning version.
    pub fn let_in_by(&self, member: MemberId) -> Vec<HeaderId> {
        let path = self.winning_path().iter().rev().copied();
        let path = path.filter(|id| self.adds(*id, member));
        let lost = self.outcome().let_in.get(&member);
        let lost = lost.into_iter().flatten().map(|(id, _)| *id);
        let max = Leave::MAX_LISTED;
        path.take(max).chain(lost.take(max)).collect()
    }

    /// What lets someone in although they were removed on a losing version, as when they also left at that
    /// moment. Without it, an admin's app would remove them again at once.
    pub fn forgives(&self, member: MemberId) -> Option<Change> {
        let steps = self.outcome().not_made.get(&member)?;
        let listed = steps.iter().copied().take(Leave::MAX_LISTED).collect();
        Some(Change::Forgive(member, listed))
    }

    /// Whether the group's version has a step that was only allowed before 2026-12-31. We have it from
    /// then, but a new member's app would refuse it, and everything after it.
    pub fn shuts_out_newcomers(&self) -> bool {
        self.winning_path().iter().any(|id| {
            let header = &self.nodes[id].signed.header;
            let before = header.parent.and_then(|p| self.roster_at(p));
            before.is_some_and(|roster| roster.apply(header).is_err())
        })
    }

    /// Whether this step gave a member fresh group keys.
    pub fn adds(&self, id: HeaderId, member: MemberId) -> bool {
        self.get(id).is_some_and(|s| s.header.adds(member))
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
            let (carry_over, let_in, not_made) = self.find_carry_over(&path);
            let real_channels = self.find_real_channels(&path, &carry_over);
            let beyond_us = self.find_beyond(&path);
            let channels = self.find_channels(&path);
            Outcome {
                path,
                channels,
                carry_over,
                let_in,
                not_made,
                real_channels,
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

    /// The channels there are now, in the order they were first made. One that was brought back is where
    /// it was before.
    pub fn channels(&self) -> &[Channel] {
        &self.outcome().channels
    }

    fn find_channels(&self, path: &[HeaderId]) -> Vec<Channel> {
        let mut channels = self.nodes[path.last().unwrap_or(&self.first)]
            .roster
            .channels()
            .to_vec();
        let mut first = BTreeMap::new();
        for id in path {
            for change in &self.nodes[id].signed.header.changes {
                if let Change::SetChannel(made) = change {
                    let next = first.len();
                    first.entry(made.id).or_insert(next);
                }
            }
        }
        // Nobody makes the first one, though it can get another name.
        channels.sort_by_key(|c| (c.id != ChannelId::GENERAL, first.get(&c.id).copied()));
        channels
    }

    /// Every channel that the winning version has or had, those that are about to be made again, and
    /// those whose last change on a losing version was that they were deleted. Any other was only made
    /// on a losing version, and will not be back.
    ///
    /// This goes by what people did, not by whether they still may. Devices agree on it once they have
    /// the same steps. Someone without authority who made `MAX_LOST_EACH` of them does not count, since
    /// each device may have others of theirs.
    pub fn real_channels(&self) -> &BTreeSet<ChannelId> {
        &self.outcome().real_channels
    }

    /// What a channel was called when someone deleted it, also if that was on a losing version.
    pub fn name_when_deleted(&self, id: ChannelId) -> Option<&str> {
        let deletes = |node: &&Node| {
            let changes = &node.signed.header.changes;
            changes.contains(&Change::DeleteChannel(id))
        };
        let before = |node: &Node| node.signed.header.parent.and_then(|p| self.nodes.get(&p));
        let mut names = self.nodes.values().filter(deletes).filter_map(before);
        names.find_map(|node| Some(node.roster.channel(id)?.name.as_str()))
    }

    fn find_real_channels(&self, path: &[HeaderId], again: &CarryOver) -> BTreeSet<ChannelId> {
        let winning: BTreeSet<_> = path.iter().copied().collect();
        let mut real = BTreeSet::from([ChannelId::GENERAL]);
        real.extend(again.channels.iter().filter_map(Change::channel));
        let roster = &self.nodes[path.last().unwrap_or(&self.first)].roster;
        let authors = self.written.keys().copied();
        let too_many = authors
            .filter(|a| roster.rank(*a) == Rank::NONE && self.lost_by(*a, path) >= MAX_LOST_EACH)
            .collect();
        for id in path {
            let node = &self.nodes[id];
            let changes = &node.signed.header.changes;
            real.extend(changes.iter().filter_map(Change::channel));
            for child in node.children.iter().filter(|c| !winning.contains(c)) {
                self.find_deleted(*child, &too_many, &mut real);
            }
        }
        real
    }

    /// Adds the channels that were deleted from here on and not brought back after that. Leaves out what
    /// these people did, and all that was built on it.
    fn find_deleted(
        &self,
        root: HeaderId,
        without: &BTreeSet<MemberId>,
        deleted: &mut BTreeSet<ChannelId>,
    ) {
        // From the last steps up. For each, what is there in the end on any version that follows it.
        let mut there: BTreeMap<HeaderId, BTreeSet<ChannelId>> = BTreeMap::new();
        let mut left_out = BTreeSet::new();
        let mut all = Vec::new();
        for (id, node) in self.subtree(root) {
            let header = &node.signed.header;
            if without.contains(&header.author)
                || header.parent.is_some_and(|p| left_out.contains(&p))
            {
                left_out.insert(id);
            } else {
                all.push((id, node));
            }
        }
        for (id, node) in all.into_iter().rev() {
            let in_the_end = || node.roster.channels().iter().map(|c| c.id).collect();
            let mut after = there.remove(&id).unwrap_or_else(in_the_end);
            for change in &node.signed.header.changes {
                if let Change::DeleteChannel(id) = change
                    && !after.contains(id)
                {
                    deleted.insert(*id);
                }
            }
            let Some(parent) = node.signed.header.parent else {
                continue;
            };
            let other = there.entry(parent).or_default();
            if other.len() < after.len() {
                std::mem::swap(other, &mut after);
            }
            other.append(&mut after);
        }
    }

    fn find_carry_over(&self, path: &[HeaderId]) -> (CarryOver, LetIn, Removals) {
        let winning: BTreeSet<_> = path.iter().copied().collect();
        let roster = &self.nodes[path.last().unwrap_or(&self.first)].roster;
        let mut out = CarryOver::default();
        let mut let_in = LetIn::new();
        let mut not_made = Removals::new();
        // Some devices lack steps by people without authority, so those never count.
        let counts = |id: &HeaderId, node: &Node| {
            winning.contains(id) || roster.rank(node.signed.header.author) != Rank::NONE
        };
        let counted = || self.nodes.iter().filter(|(id, node)| counts(id, node));
        // Removals that someone knew of when they let the person in again.
        let forgiven: BTreeSet<(MemberId, HeaderId)> = counted()
            .flat_map(|(_, node)| &node.signed.header.changes)
            .filter_map(|change| match change {
                Change::Forgive(member, steps) => Some(steps.iter().map(|id| (*member, *id))),
                _ => None,
            })
            .flatten()
            .collect();
        // A removal in any version beats an addition in another. They can be invited again. But not if
        // they had asked for it: then they have changed their mind.
        let mut gone = BTreeSet::new();
        // Removals the winning version has made since. Anyone back after that was invited
        // again, and anyone still gone should stay gone.
        let mut settled = BTreeSet::new();
        // Whom it has let in since.
        let mut arrived = BTreeSet::new();
        // Whom the owner has made or kept an admin since. If they take that away later, an admin's
        // old removal must not come back.
        let mut kept = BTreeSet::new();
        let mut lost: BTreeMap<ChannelId, (Rank, &Change)> = BTreeMap::new();
        let note = |id: &HeaderId,
                    settled: &mut BTreeSet<_>,
                    arrived: &mut BTreeSet<_>,
                    kept: &mut BTreeSet<_>,
                    decided: &mut BTreeSet<_>| {
            settled.extend(removals(&self.nodes[id]));
            arrived.extend(
                self.nodes[id]
                    .signed
                    .header
                    .changes
                    .iter()
                    .filter_map(Change::added),
            );
            decided.extend(
                self.nodes[id]
                    .signed
                    .header
                    .changes
                    .iter()
                    .filter_map(Change::channel),
            );
            for change in &self.nodes[id].signed.header.changes {
                if let Change::SetAdmins(admins) = change {
                    kept.extend(admins.iter().copied());
                }
            }
        };
        // Channels that the winning version has changed since. What it did counts, and that includes
        // making a change from a losing version again.
        let mut decided: BTreeSet<ChannelId> = BTreeSet::new();
        // Latest first, so each step sees only the removals after it.
        for id in path.iter().rev() {
            let children = &self.nodes[id].children;
            if children.len() < 2 {
                note(id, &mut settled, &mut arrived, &mut kept, &mut decided);
                continue;
            }
            let mut removed = BTreeSet::new();
            let was_in = |m: &MemberId| self.nodes[id].roster.members().contains(m);
            let mut counts = false;
            for child in children.iter().filter(|c| !winning.contains(c)) {
                for (at, node) in self.subtree(*child) {
                    let rank = roster.rank(node.signed.header.author);
                    if rank == Rank::NONE {
                        continue;
                    }
                    counts = true;
                    for member in removals(node) {
                        if roster.may_remove(rank, member)
                            && (rank == Rank::OWNER || !kept.contains(&member))
                            && !forgiven.contains(&(member, at))
                        {
                            removed.insert(member);
                            if !settled.contains(&member) {
                                not_made.entry(member).or_default().push(at);
                            }
                        }
                    }
                    for change in &node.signed.header.changes {
                        let Some(member) = change.added() else {
                            continue;
                        };
                        let keys = change.asked_with();
                        // Whoever was let in after this on the winning version can only have left
                        // later than that, so this is no change of mind. An admin could otherwise make
                        // more of these than a request to leave can list.
                        if keys.is_some() || was_in(&member) || !arrived.contains(&member) {
                            let_in.entry(member).or_default().push((at, keys));
                        }
                    }
                }
                for (rank, change) in self.channel_changes(*child, roster) {
                    let channel = change.channel().filter(|c| !decided.contains(c));
                    let Some(channel) = channel else { continue };
                    // The most senior person's, and the same one on every device.
                    let new = (rank, change);
                    lost.entry(channel)
                        .and_modify(|old| {
                            if new.0 < old.0 {
                                *old = new;
                            }
                        })
                        .or_insert(new);
                }
            }
            // Some devices lack steps by people without authority, so those must change nothing.
            if !counts {
                note(id, &mut settled, &mut arrived, &mut kept, &mut decided);
                continue;
            }
            let absent = |m: &MemberId| !roster.members().contains(m);
            gone.extend(settled.iter().chain(&removed).copied());
            out.remove.extend(
                removed
                    .into_iter()
                    .filter(|m| !absent(m) && !settled.contains(m)),
            );
            note(id, &mut settled, &mut arrived, &mut kept, &mut decided);
        }
        // What they had asked for, or been let in by, before they left.
        let (mut steps, mut keys) = (BTreeSet::new(), BTreeSet::new());
        for leave in counted().flat_map(|(_, node)| departures(node)) {
            let member = leave.member();
            steps.extend(leave.added.iter().map(|id| (member, *id)));
            keys.extend(leave.requests.iter().map(|keys| (member, *keys)));
        }
        let_in.retain(|member, all| {
            all.retain(|(step, asked)| {
                !steps.contains(&(*member, *step))
                    && !asked.is_some_and(|asked| keys.contains(&(*member, asked)))
            });
            !all.is_empty() && !gone.contains(member)
        });
        let absent = let_in.keys().filter(|m| !roster.members().contains(m));
        out.add = absent.copied().collect();
        let mut room = MAX_CHANNELS - roster.channels().len();
        out.channels = lost
            .into_values()
            .map(|(_, change)| change)
            .filter(|change| match change {
                Change::SetChannel(new) => match roster.channel(new.id) {
                    Some(old) => old != new,
                    None if room == 0 => false,
                    None => {
                        room -= 1;
                        true
                    }
                },
                Change::DeleteChannel(id) => roster.channel(*id).is_some(),
                _ => false,
            })
            .cloned()
            .collect();
        (out, let_in, not_made)
    }

    /// The last change to each channel on a losing version, by someone who may still make it. If the
    /// version splits further, the most senior person's counts.
    fn channel_changes(&self, child: HeaderId, roster: &Roster) -> Vec<(Rank, &Change)> {
        // With the step, and where on `path` it is.
        let mut found: BTreeMap<ChannelId, (Rank, &Change, usize, HeaderId)> = BTreeMap::new();
        // The steps from `child` to the one we are at. Each version is read to its end before the
        // next, so this never has to be looked up.
        let mut path: Vec<HeaderId> = Vec::new();
        for (id, node) in self.subtree(child) {
            let header = &node.signed.header;
            let above = path.iter().rposition(|id| Some(*id) == header.parent);
            path.truncate(above.map_or(0, |at| at + 1));
            path.push(id);
            let rank = roster.rank(header.author);
            if rank == Rank::NONE {
                continue;
            }
            for change in &header.changes {
                let Some(channel) = change.channel() else {
                    continue;
                };
                let old = found.get(&channel);
                if old.is_none_or(|(before, _, at, step)| {
                    // A later step on the same version, or by someone more senior on another.
                    path.get(*at) == Some(step) || rank < *before
                }) {
                    found.insert(channel, (rank, change, path.len() - 1, id));
                }
            }
        }
        found
            .into_values()
            .map(|(rank, change, ..)| (rank, change))
            .collect()
    }

    fn subtree(&self, root: HeaderId) -> impl Iterator<Item = (HeaderId, &Node)> {
        let mut queue = vec![root];
        std::iter::from_fn(move || {
            // Working out an ID from a step again is slow, and some are read for each step that comes.
            let id = queue.pop()?;
            let node = &self.nodes[&id];
            queue.extend(&node.children);
            Some((id, node))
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

/// Whether these changes remove or demote that person.
pub fn takes_power_from(who: MemberId, changes: &[Change]) -> bool {
    changes.iter().any(|c| match c {
        Change::Remove(m) => *m == who,
        Change::SetAdmins(admins) => !admins.contains(&who),
        _ => false,
    })
}

fn departures(node: &Node) -> impl Iterator<Item = &Leave> {
    node.signed.header.changes.iter().filter_map(|c| match c {
        Change::Depart(leave) => Some(leave),
        _ => None,
    })
}

/// Without those who asked for it.
fn removals(node: &Node) -> impl Iterator<Item = MemberId> {
    node.signed.header.changes.iter().filter_map(|c| match c {
        Change::Remove(m) => Some(*m),
        _ => None,
    })
}
