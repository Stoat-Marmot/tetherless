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

    /// Removals and additions made in losing versions that the winning one lacks.
    ///
    /// Only counts work by people who could still do it now, so nobody can use an old-dated
    /// version to have honest admins act for them.
    pub fn carry_over(&self) -> CarryOver {
        let path = self.winning_path();
        let winning: BTreeSet<_> = path.iter().copied().collect();
        let roster = self.roster();
        let mut out = CarryOver::default();
        // A removal in any version beats an addition in another. They can be invited again.
        let mut gone = BTreeSet::new();
        for (depth, id) in path.iter().enumerate() {
            let children = &self.nodes[id].children;
            if children.len() < 2 {
                continue;
            }
            // Removals the winning version has made since. Anyone back after that was invited
            // again, and anyone still gone should stay gone.
            let settled: BTreeSet<_> = path[depth + 1..]
                .iter()
                .flat_map(|h| removals(&self.nodes[h]))
                .collect();
            let (mut removed, mut added) = (BTreeSet::new(), BTreeSet::new());
            for child in children.iter().filter(|c| !winning.contains(c)) {
                for node in self.subtree(*child) {
                    let rank = roster.rank(node.signed.header.author);
                    if rank == Rank::NONE {
                        continue;
                    }
                    removed.extend(removals(node).filter(|m| rank < roster.rank(*m)));
                    added.extend(node.signed.header.changes.iter().filter_map(|c| match c {
                        Change::Add(m) => Some(*m),
                        _ => None,
                    }));
                }
            }
            let absent = |m: &MemberId| !roster.members().contains(m);
            out.add.extend(added.into_iter().filter(absent));
            gone.extend(settled.iter().chain(&removed).copied());
            out.remove.extend(
                removed
                    .into_iter()
                    .filter(|m| !absent(m) && !settled.contains(m)),
            );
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
        let most_senior = |child: HeaderId| {
            self.subtree(child)
                .map(|n| node.roster.rank(n.signed.header.author))
                .min()
        };
        node.children
            .iter()
            .copied()
            .min_by_key(|child| (most_senior(*child), *child))
    }
}

fn removals(node: &Node) -> impl Iterator<Item = MemberId> {
    node.signed.header.changes.iter().filter_map(|c| match c {
        Change::Remove(m) => Some(*m),
        _ => None,
    })
}
