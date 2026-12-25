//! The tree of headers, and the rule that picks one version of it.
//!
//! The rule is explained in `docs/decisions/0004-community-log.md`.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    header::{Change, HeaderId, MemberId, SignatureCheck, SignedHeader},
    roster::{Denied, Rank, Roster},
};

/// Most headers kept for one community.
pub const MAX_HEADERS: usize = 100_000;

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
    #[error("the log is full")]
    Full,
}

struct Node {
    signed: SignedHeader,
    /// The member list after this header.
    roster: Roster,
    children: BTreeSet<HeaderId>,
}

/// Every valid header a device knows for one community.
pub struct Log {
    first: HeaderId,
    nodes: BTreeMap<HeaderId, Node>,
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
            signed: first,
            roster,
            children: BTreeSet::new(),
        };
        Ok(Self {
            first: id,
            nodes: BTreeMap::from([(id, node)]),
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

    /// A header and everything before it, latest first.
    pub fn ancestors(&self, id: HeaderId) -> impl Iterator<Item = HeaderId> {
        let known = self.nodes.contains_key(&id).then_some(id);
        std::iter::successors(known, |at| self.nodes.get(at)?.signed.header.parent)
    }

    /// Adds a header from anywhere. Adding one twice has no effect.
    pub fn insert(
        &mut self,
        signed: SignedHeader,
        check: &impl SignatureCheck,
    ) -> Result<HeaderId, InsertError> {
        let id = signed.header.id();
        if self.nodes.contains_key(&id) {
            return Ok(id);
        }
        if !signed.header.supported() {
            return Err(InsertError::Unsupported);
        }
        if self.nodes.len() >= MAX_HEADERS {
            return Err(InsertError::Full);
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
        self.nodes.insert(
            id,
            Node {
                signed,
                roster,
                children: BTreeSet::new(),
            },
        );
        if let Some(node) = self.nodes.get_mut(&parent) {
            node.children.insert(id);
        }
        Ok(id)
    }

    /// The headers of the winning version, from the first to the latest.
    pub fn winning_path(&self) -> Vec<HeaderId> {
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
        self.winning_path().pop().unwrap_or(self.first)
    }

    /// The current member list.
    pub fn roster(&self) -> &Roster {
        &self.nodes[&self.tip()].roster
    }

    /// Valid removals and additions made in losing versions that the winning one lacks.
    pub fn carry_over(&self) -> CarryOver {
        let path = self.winning_path();
        let winning: BTreeSet<_> = path.iter().copied().collect();
        let roster = self.roster();
        let mut out = CarryOver::default();
        for (depth, id) in path.iter().enumerate() {
            let children = &self.nodes[id].children;
            if children.len() < 2 {
                continue;
            }
            let removed = self.removed_in(*id);
            // Removals the winning version has already made. Anyone back since then was invited again.
            let settled: BTreeSet<_> = path[depth + 1..]
                .iter()
                .flat_map(|h| &self.nodes[h].signed.header.changes)
                .filter_map(|c| match c {
                    Change::Remove(m) => Some(*m),
                    _ => None,
                })
                .collect();
            for child in children.iter().filter(|c| !winning.contains(c)) {
                for node in self.subtree(*child) {
                    let header = &node.signed.header;
                    if removed.contains_key(&header.author) {
                        continue;
                    }
                    for change in &header.changes {
                        match change {
                            Change::Remove(m)
                                if roster.members().contains(m) && !settled.contains(m) =>
                            {
                                out.remove.insert(*m);
                            }
                            Change::Add(m)
                                if !roster.members().contains(m) && !removed.contains_key(m) =>
                            {
                                out.add.insert(*m);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        out
    }

    fn author(&self, id: HeaderId) -> MemberId {
        self.nodes[&id].signed.header.author
    }

    fn subtree(&self, root: HeaderId) -> impl Iterator<Item = &Node> {
        let mut queue = vec![root];
        std::iter::from_fn(move || {
            let node = &self.nodes[&queue.pop()?];
            queue.extend(&node.children);
            Some(node)
        })
    }

    /// Picks between the children of a header.
    fn choose(&self, parent: HeaderId) -> Option<HeaderId> {
        let node = &self.nodes[&parent];
        if node.children.len() < 2 {
            return node.children.first().copied();
        }
        let removed = self.removed_in(parent);
        let ruled_out = |child: &HeaderId| {
            removed
                .get(&self.author(*child))
                .is_some_and(|versions| versions.iter().any(|v| v != child))
        };
        let order = |child: &HeaderId| (node.roster.rank(self.author(*child)), *child);
        let best = node
            .children
            .iter()
            .copied()
            .filter(|c| !ruled_out(c))
            .min_by_key(order);
        best.or_else(|| node.children.iter().copied().min_by_key(order))
    }

    /// People removed after `parent`, with the versions their removal appears in.
    ///
    /// Works down from the highest-ranked author, skipping authors who are already removed.
    fn removed_in(&self, parent: HeaderId) -> BTreeMap<MemberId, BTreeSet<HeaderId>> {
        let node = &self.nodes[&parent];
        let mut removals: BTreeSet<(Rank, MemberId, MemberId, HeaderId)> = BTreeSet::new();
        for child in &node.children {
            for below in self.subtree(*child) {
                let header = &below.signed.header;
                for change in &header.changes {
                    if let Change::Remove(target) = change {
                        let rank = node.roster.rank(header.author);
                        removals.insert((rank, header.author, *target, *child));
                    }
                }
            }
        }
        let mut removed: BTreeMap<MemberId, BTreeSet<HeaderId>> = BTreeMap::new();
        for (_, author, target, version) in removals {
            if !removed.contains_key(&author) {
                removed.entry(target).or_default().insert(version);
            }
        }
        removed
    }
}
