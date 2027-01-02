//! Attacks on the rule that settles group splits.

use std::collections::BTreeSet;

use proptest::prelude::*;
use tetherless_core::log::MAX_LOST_EACH;
use tetherless_core::{
    Change, Channel, ChannelId, Denied, Header, HeaderId, InsertError, Later, Leave, Log,
    MAX_CHANNELS, MemberId, Moved, Rank, Request, SignatureCheck, SignedHeader, Step,
};

/// Stands in for real signatures: the "signature" repeats the key and message.
struct Fake;

impl SignatureCheck for Fake {
    fn verify(&self, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
        signature == [key, message].concat()
    }
}

fn key(n: u8) -> Vec<u8> {
    vec![n; 4]
}

fn id(n: u8) -> MemberId {
    MemberId::from_public_key(&key(n))
}

fn sign(n: u8, header: Header) -> SignedHeader {
    let signature = [key(n), header.signing_bytes()].concat();
    SignedHeader {
        header,
        public_key: key(n),
        signature,
    }
}

/// A member's real request to be added back, or to move.
fn request(n: u8, tip: HeaderId, moved: Option<Moved>) -> Request {
    let keys = [n; 32];
    let signature = [key(n), Request::signing_bytes(tip, &keys, moved)].concat();
    Request {
        tip,
        keys,
        public_key: key(n),
        signature,
    }
}

fn add_back(n: u8, tip: HeaderId) -> Change {
    Change::AddBack(request(n, tip, None))
}

fn stamp(number: u64, copy: u8) -> Moved {
    let copy = [copy; 16];
    Moved {
        number,
        copy,
        stays: false,
    }
}

fn moved(n: u8, tip: HeaderId, number: u64, copy: u8) -> Change {
    let moved = stamp(number, copy);
    Change::Move(request(n, tip, Some(moved)), moved)
}

/// A member's real wish to be taken out.
fn leave(n: u8, community: HeaderId, tip: HeaderId, added: Vec<HeaderId>, asked: &[u8]) -> Leave {
    let mut leave = Leave {
        community,
        tip,
        added,
        requests: asked.iter().map(|keys| [*keys; 32]).collect(),
        public_key: key(n),
        signature: Vec::new(),
    };
    leave.signature = [key(n), leave.signing_bytes()].concat();
    leave
}

const OWNER: u8 = 0;

/// Number 0 is the one that every group has.
fn channel(n: u8) -> ChannelId {
    ChannelId([n; 16])
}

fn set(n: u8, name: &str) -> Change {
    Change::SetChannel(Channel::text(channel(n), name))
}

struct World {
    log: Log,
    all: Vec<SignedHeader>,
    salt: u8,
}

impl World {
    /// Owner 0, admins 1 and 2 in that order, members 3 to 6.
    fn new() -> (Self, HeaderId) {
        let first = sign(OWNER, Header::first(id(OWNER), [0; 32]));
        let mut w = Self {
            log: Log::new(first.clone(), &Fake).unwrap(),
            all: vec![first],
            salt: 0,
        };
        let start = w.log.community();
        let mut changes: Vec<_> = (1..=6).map(|n| Change::Add(id(n))).collect();
        changes.push(Change::SetAdmins(vec![id(1), id(2)]));
        let base = w.by(OWNER, start, changes).unwrap();
        (w, base)
    }

    fn by(
        &mut self,
        n: u8,
        parent: HeaderId,
        changes: Vec<Change>,
    ) -> Result<HeaderId, InsertError> {
        self.salt = self.salt.wrapping_add(1);
        self.with_hash(n, parent, changes, [self.salt; 32])
    }

    fn with_hash(
        &mut self,
        n: u8,
        parent: HeaderId,
        changes: Vec<Change>,
        hash: [u8; 32],
    ) -> Result<HeaderId, InsertError> {
        let signed = sign(n, Header::child(parent, id(n), changes, hash));
        let added = self.log.insert(signed.clone(), &Fake);
        if matches!(added, Ok(_) | Err(InsertError::Ignored)) {
            self.all.push(signed);
        }
        added
    }

    /// Takes out someone who knew everything up to that step when they left.
    fn depart(&self, n: u8, at: HeaderId) -> Change {
        let let_in = self.log.ancestors(at);
        let let_in = let_in.filter(|step| self.log.get(*step).unwrap().header.adds(id(n)));
        let added = let_in.chain(self.log.let_in_by(id(n))).collect();
        Change::Depart(leave(n, self.log.community(), at, added, &[]))
    }

    /// A device that heard the latest news last, so it kept steps that others ignored.
    fn heard_backwards(&self) -> Log {
        let mut log = Log::new(self.all[0].clone(), &Fake).unwrap();
        for _ in 0..10 {
            for step in self.all.iter().rev() {
                let _ = log.insert(step.clone(), &Fake);
            }
        }
        log
    }

    /// Whoever hears what first, the same version wins and leaves the same work to redo.
    fn assert_order_does_not_matter(&self) {
        let other = self.heard_backwards();
        assert_eq!(other.winning_path(), self.log.winning_path());
        assert_eq!(other.carry_over(), self.log.carry_over());
        assert_eq!(other.real_channels(), self.log.real_channels());
    }
}

#[test]
fn higher_rank_wins_and_retrying_does_not_help() {
    let (mut w, base) = World::new();
    let senior = w.by(1, base, vec![Change::Add(id(10))]).unwrap();
    for n in 0..=255 {
        w.with_hash(2, base, vec![Change::Add(id(11))], [n; 32])
            .unwrap();
        assert_eq!(w.log.tip(), senior);
    }
}

#[test]
fn removed_admin_cannot_undo_their_removal() {
    let (mut w, base) = World::new();
    let work = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    let gone = w.by(OWNER, work, vec![Change::Remove(id(1))]).unwrap();
    assert_eq!(w.log.tip(), gone);

    // Admin 1 outranks admin 2, so signs a version dated before admin 2's work,
    // and removes two members for good measure.
    let changes = vec![Change::Remove(id(3)), Change::Remove(id(5))];
    let fake = Header::child(base, id(1), changes.clone(), [200; 32]).id();
    // It is kept, and changes nothing.
    w.with_hash(1, base, changes, [200; 32]).unwrap();
    w.by(1, fake, vec![Change::Add(id(66))]).unwrap();
    w.assert_order_does_not_matter();
    assert_eq!(w.log.tip(), gone);
    assert!(w.log.roster().members().contains(&id(2)));
    assert_eq!(
        *w.log.carry_over(),
        Default::default(),
        "their changes must not be redone"
    );
}

#[test]
fn removed_admin_cannot_replace_their_own_earlier_commit() {
    let (mut w, base) = World::new();
    let work = w
        .with_hash(1, base, vec![Change::Add(id(10))], [255; 32])
        .unwrap();
    let gone = w.by(OWNER, work, vec![Change::Remove(id(1))]).unwrap();
    for n in 0..=254 {
        let kept = w.with_hash(1, base, vec![], [n; 32]).is_ok();
        assert_eq!(kept, usize::from(n) < MAX_LOST_EACH);
        assert_eq!(w.log.tip(), gone);
    }
    w.assert_order_does_not_matter();
}

#[test]
fn removal_on_the_losing_side_is_carried_over_once() {
    let (mut w, base) = World::new();
    w.by(2, base, vec![Change::Remove(id(5)), Change::Add(id(10))])
        .unwrap();
    let won = w.by(1, base, vec![Change::Add(id(11))]).unwrap();
    assert_eq!(w.log.tip(), won);
    let todo = w.log.carry_over().clone();
    assert_eq!(todo.remove, [id(5)].into());
    assert_eq!(todo.add, [id(10)].into());

    let done = w
        .by(1, won, vec![Change::Remove(id(5)), Change::Add(id(10))])
        .unwrap();
    assert_eq!(*w.log.carry_over(), Default::default());
    // Inviting the person back later must stick.
    w.by(1, done, vec![Change::Add(id(5))]).unwrap();
    assert_eq!(*w.log.carry_over(), Default::default());
}

/// Someone left, and came back before everyone knew. One admin takes them out while another gives them
/// new keys, and it must not matter who is more senior.
#[test]
fn whoever_changed_their_mind_stays() {
    for (by, other) in [(1, 2), (2, 1)] {
        let (mut w, base) = World::new();
        let gone = w.by(by, base, vec![w.depart(5, base)]).unwrap();
        let back = w.by(other, base, vec![add_back(5, base)]).unwrap();
        w.assert_order_does_not_matter();
        assert_eq!(w.log.tip(), if by == 1 { gone } else { back });
        let todo = w.log.carry_over().clone();
        assert!(todo.remove.is_empty());
        if by == 1 {
            assert_eq!(todo.add, [id(5)].into());
            let again = w.by(1, gone, vec![Change::Add(id(5))]).unwrap();
            assert_eq!(*w.log.carry_over(), Default::default());
            // Another time, nobody undoes it.
            w.by(1, again, vec![w.depart(5, again)]).unwrap();
            assert_eq!(*w.log.carry_over(), Default::default());
        } else {
            assert!(todo.add.is_empty() && w.log.roster().members().contains(&id(5)));
        }
    }
}

/// Removing someone is not the same, even if they had asked to leave as well.
#[test]
fn someone_who_was_removed_does_not_stay() {
    for (by, other) in [(1, 2), (2, 1)] {
        let (mut w, base) = World::new();
        w.by(by, base, vec![Change::Remove(id(5))]).unwrap();
        w.by(other, base, vec![add_back(5, base)]).unwrap();
        w.assert_order_does_not_matter();
        let todo = w.log.carry_over();
        assert!(todo.add.is_empty());
        assert_eq!(todo.remove.contains(&id(5)), other == 1);
    }
}

/// On the version that lost, they came back and left again.
#[test]
fn someone_who_left_again_stays_out() {
    let (mut w, base) = World::new();
    w.by(1, base, vec![w.depart(5, base)]).unwrap();
    let back = w.by(2, base, vec![add_back(5, base)]).unwrap();
    assert_eq!(w.log.carry_over().add, [id(5)].into());
    w.by(2, back, vec![w.depart(5, back)]).unwrap();
    assert_eq!(*w.log.carry_over(), Default::default());
    w.assert_order_does_not_matter();
}

/// Each request to be added back counts for one stay only. Leaving makes the earlier ones void, also if a
/// step with one of them turns up later.
#[test]
fn what_they_asked_before_they_left_does_not_bring_them_back() {
    for (asked, comes_back) in [(&[5][..], false), (&[], true)] {
        let (mut w, base) = World::new();
        let left = leave(5, w.log.community(), base, vec![base], asked);
        w.by(1, base, vec![Change::Depart(left.clone())]).unwrap();
        w.by(2, base, vec![add_back(5, base)]).unwrap();
        assert_eq!(w.log.carry_over().add.contains(&id(5)), comes_back);
        assert_eq!(w.log.still_leaves(&left), !comes_back);
        w.assert_order_does_not_matter();
    }
}

/// Otherwise an admin could take someone out and make it look like their own wish.
#[test]
fn nobody_is_said_to_have_left_without_their_word() {
    let (mut w, base) = World::new();
    let group = w.log.community();
    let mut by_an_admin = leave(3, group, base, vec![base], &[]);
    by_an_admin.signature = [key(1), by_an_admin.signing_bytes()].concat();
    let mut more = leave(3, group, base, vec![], &[]);
    more.added.push(base);
    let fakes = [
        ("signed by an admin", by_an_admin),
        ("with more steps than they signed", more),
        (
            "for another group",
            leave(3, HeaderId([9; 32]), base, vec![base], &[]),
        ),
        (
            "from before they were let in",
            leave(3, group, group, vec![], &[]),
        ),
    ];
    for (what, fake) in fakes {
        let gone = w.by(1, base, vec![Change::Depart(fake)]);
        assert_eq!(gone, Err(InsertError::Ignored), "{what}");
    }
    let left = w.depart(3, base);
    let gone = w.by(1, base, vec![left.clone()]).unwrap();
    let back = w.by(1, gone, vec![Change::Add(id(3))]).unwrap();
    assert_eq!(w.by(1, back, vec![left]), Err(InsertError::Ignored), "used");
    w.by(1, back, vec![w.depart(3, back)]).unwrap();
}

/// A removal counts whoever else took them out, on whichever version.
#[test]
fn a_removal_is_made_again_though_they_left() {
    let (mut w, base) = World::new();
    w.by(2, base, vec![Change::Remove(id(5))]).unwrap();
    let gone = w.by(1, base, vec![w.depart(5, base)]).unwrap();
    assert!(w.log.carry_over().add.is_empty());
    // Someone else let them in again without knowing of it.
    let back = w.by(1, gone, vec![Change::Add(id(5))]).unwrap();
    assert_eq!(w.log.carry_over().remove, [id(5)].into());
    w.assert_order_does_not_matter();
    w.by(1, back, vec![Change::Remove(id(5))]).unwrap();
    assert_eq!(*w.log.carry_over(), Default::default());
}

#[test]
fn only_who_may_remove_someone_takes_them_out_when_they_leave() {
    let (mut w, base) = World::new();
    for (by, who) in [(1, 2), (1, OWNER), (3, 4), (2, 1)] {
        assert!(w.by(by, base, vec![w.depart(who, base)]).is_err());
    }
    w.by(OWNER, base, vec![w.depart(1, base)]).unwrap();
}

/// Signs steps on every old header the attacker once had power over, and tries many hashes.
fn attack_everywhere(w: &mut World, attacker: u8, changes: &[Vec<Change>]) {
    let start = w.log.community();
    let old: Vec<HeaderId> = w
        .all
        .iter()
        .map(|s| s.header.id())
        .filter(|h| *h != start)
        .collect();
    for parent in old {
        for change in changes {
            for n in 0..20 {
                let _ = w.with_hash(attacker, parent, change.clone(), [n; 32]);
            }
        }
    }
    w.assert_order_does_not_matter();
}

#[test]
fn demoted_admin_cannot_undo_the_demotion() {
    let (mut w, base) = World::new();
    // His own step is on the winning path, so he can sign a second one beside it.
    let own = w
        .with_hash(1, base, vec![Change::Add(id(10))], [255; 32])
        .unwrap();
    let lower = w.by(2, own, vec![Change::Add(id(11))]).unwrap();
    let demoted = w
        .by(OWNER, lower, vec![Change::SetAdmins(vec![id(2)])])
        .unwrap();
    let evil = [
        vec![],
        vec![Change::Remove(id(2)), Change::Add(id(66))],
        vec![Change::Add(id(66))],
    ];
    attack_everywhere(&mut w, 1, &evil);
    assert_eq!(w.log.tip(), demoted);
    assert_eq!(
        *w.log.carry_over(),
        Default::default(),
        "honest admins must not act for him"
    );
}

#[test]
fn reordered_admin_cannot_use_their_old_rank() {
    let (mut w, base) = World::new();
    let swapped = w
        .by(OWNER, base, vec![Change::SetAdmins(vec![id(2), id(1)])])
        .unwrap();
    attack_everywhere(&mut w, 1, &[vec![Change::Remove(id(2))]]);
    assert_eq!(w.log.tip(), swapped);
    assert!(
        w.log.carry_over().remove.is_empty(),
        "admin 2 now outranks him"
    );
}

#[test]
fn removals_of_several_admins_stand() {
    let (mut w, base) = World::new();
    let work = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    let second_gone = w.by(OWNER, work, vec![Change::Remove(id(2))]).unwrap();
    let first_gone = w
        .by(OWNER, second_gone, vec![Change::Remove(id(1))])
        .unwrap();
    attack_everywhere(
        &mut w,
        2,
        &[
            vec![],
            vec![Change::Add(id(66))],
            vec![Change::Remove(id(3))],
        ],
    );
    attack_everywhere(
        &mut w,
        1,
        &[
            vec![],
            vec![Change::Add(id(66))],
            vec![Change::Remove(id(3))],
        ],
    );
    assert_eq!(w.log.tip(), first_gone);
    assert_eq!(*w.log.carry_over(), Default::default());
}

/// Once someone senior has built on a version, a junior admin cannot replace what came before.
#[test]
fn current_admin_cannot_undo_a_senior_persons_work() {
    let (mut w, base) = World::new();
    let own = w.with_hash(1, base, vec![], [255; 32]).unwrap();
    let senior = w
        .by(
            OWNER,
            own,
            vec![Change::SetAdmins(vec![id(1), id(2), id(3)])],
        )
        .unwrap();
    attack_everywhere(&mut w, 1, &[vec![]]);
    assert!(w.log.winning_path().contains(&senior));
}

#[test]
fn person_removed_from_a_losing_version_is_not_added_back() {
    let (mut w, base) = World::new();
    let added = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    w.by(1, added, vec![Change::Remove(id(10))]).unwrap();
    w.by(OWNER, base, vec![]).unwrap();
    assert_eq!(*w.log.carry_over(), Default::default());
}

#[test]
fn permissions() {
    let (mut w, base) = World::new();
    let denied = |r| Err(InsertError::Denied(r));
    assert_eq!(w.by(3, base, vec![]), denied(Denied::NotAdmin));
    assert_eq!(w.by(99, base, vec![]), denied(Denied::NotAdmin));
    assert_eq!(
        w.by(1, base, vec![Change::Remove(id(OWNER))]),
        denied(Denied::NotRemovable)
    );
    assert_eq!(
        w.by(2, base, vec![Change::Remove(id(1))]),
        denied(Denied::NotRemovable)
    );
    // One bad admin could remove all the others.
    assert_eq!(
        w.by(1, base, vec![Change::Remove(id(2))]),
        Err(InsertError::Ignored)
    );
    assert_eq!(
        w.by(1, base, vec![Change::Remove(id(1))]),
        denied(Denied::NotRemovable)
    );
    assert_eq!(
        w.by(1, base, vec![Change::SetAdmins(vec![id(3)])]),
        denied(Denied::NotOwner)
    );
    assert_eq!(
        w.by(1, base, vec![Change::Add(id(3))]),
        denied(Denied::Conflict)
    );
    for (what, n) in [("themselves", 1), ("not a member", 99)] {
        let back = Header::child(base, id(1), vec![add_back(n, base)], [0; 32]);
        let roster = w.log.roster();
        assert_eq!(roster.apply(&back), Err(Denied::Conflict), "{what}");
        let added = w.by(1, base, back.changes);
        assert_eq!(added, Err(InsertError::Ignored), "{what}");
    }
    for (what, admins) in [
        ("named twice", vec![id(1), id(1)]),
        ("the owner", vec![id(OWNER)]),
        ("not a member", vec![id(99)]),
    ] {
        let set = w.by(OWNER, base, vec![Change::SetAdmins(admins)]);
        assert_eq!(set, denied(Denied::Conflict), "{what}");
    }
    let bot = w.by(1, base, vec![Change::AddBot(id(50))]).unwrap();
    assert_eq!(w.log.roster_at(bot).unwrap().rank(id(50)), Rank::NONE);
    assert!(
        !w.log.roster_at(bot).unwrap().members().contains(&id(50)),
        "bots hold no group keys"
    );
    assert_eq!(w.by(50, bot, vec![]), denied(Denied::NotAdmin));

    // Admins wait for those above them before making a repair.
    let place = |n| w.log.roster().rank(id(n)).position();
    assert_eq!([OWNER, 1, 2, 3].map(place), [0, 1, 2, u32::MAX]);
}

/// Everyone must refuse the same steps, or they would end up with different member lists.
#[test]
fn steps_from_a_newer_version_or_with_too_many_changes_are_refused() {
    let (mut w, base) = World::new();
    let bots = |n: u8| (0..n).map(|n| Change::AddBot(id(n))).collect::<Vec<_>>();
    let many = [bots(255), bots(2)].concat();
    assert_eq!(w.by(1, base, many), Err(InsertError::Unsupported));

    let mut encoded = sign(1, Header::child(base, id(1), vec![], [9; 32])).encode();
    assert_eq!(encoded[1], 0, "the version comes after the length");
    encoded[1] = 5;
    assert_eq!(SignedHeader::decode(&encoded), None);
    assert!(matches!(Step::read(&encoded), Some(Step::Later(_))));
}

/// Someone's work was ignored, and now counts again. Others must be asked for it once.
#[test]
fn ignored_work_is_asked_for_when_its_author_is_an_admin_again() {
    let (mut w, base) = World::new();
    let demoted = w
        .by(OWNER, base, vec![Change::SetAdmins(vec![id(1)])])
        .unwrap();
    assert!(!w.log.take_ask_again(), "nothing was ignored");
    for _ in 0..MAX_LOST_EACH {
        w.by(2, base, vec![]).unwrap();
    }
    assert_eq!(w.by(2, base, vec![]), Err(InsertError::Ignored));
    let next = w.by(OWNER, demoted, vec![Change::Add(id(10))]).unwrap();
    assert!(!w.log.take_ask_again(), "it still does not count");
    let back = vec![Change::SetAdmins(vec![id(1), id(2)])];
    w.by(OWNER, next, back).unwrap();
    assert!(w.log.take_ask_again());
    assert!(!w.log.take_ask_again(), "once");
}

/// Otherwise an admin could wait until the owner can no longer remove them.
#[test]
fn the_owner_has_no_limit() {
    let (mut w, base) = World::new();
    for n in 0..=tetherless_core::log::MAX_PER_ADMIN as u32 {
        let mut hash = [9; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        w.with_hash(OWNER, base, vec![], hash).unwrap();
    }
}

#[test]
fn forged_or_foreign_headers_are_rejected() {
    let (mut w, base) = World::new();
    // Member 3 claims to be admin 1.
    let claimed = Header::child(base, id(1), vec![], [9; 32]);
    let mut forged = sign(3, claimed.clone());
    assert_eq!(
        w.log.insert(forged.clone(), &Fake),
        Err(InsertError::BadSignature)
    );
    forged.public_key = key(1);
    assert_eq!(w.log.insert(forged, &Fake), Err(InsertError::BadSignature));
    let mut changed = sign(1, claimed);
    changed.header.commit = [8; 32];
    assert_eq!(w.log.insert(changed, &Fake), Err(InsertError::BadSignature));

    let other = sign(OWNER, Header::first(id(OWNER), [7; 32]));
    assert_eq!(
        w.log.insert(other.clone(), &Fake),
        Err(InsertError::WrongCommunity)
    );
    // Even from someone with no authority. They may have been given some in what we lack.
    let orphan = Header::child(other.header.id(), id(3), vec![], [0; 32]);
    assert_eq!(
        w.log.insert(sign(3, orphan), &Fake),
        Err(InsertError::MissingParent(other.header.id()))
    );
    let orphan = sign(
        OWNER,
        Header::child(other.header.id(), id(OWNER), vec![], [0; 32]),
    );
    assert_eq!(
        w.log.insert(orphan, &Fake),
        Err(InsertError::MissingParent(other.header.id()))
    );
}

/// The log has limited room. Someone without authority must not be able to use it up.
#[test]
fn removed_admin_cannot_fill_the_log() {
    let (mut w, base) = World::new();
    let gone = w.by(OWNER, base, vec![Change::Remove(id(1))]).unwrap();
    for n in 0..3000u32 {
        let mut hash = [9; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        let kept = w.with_hash(1, base, vec![], hash).is_ok();
        assert_eq!(kept, (n as usize) < MAX_LOST_EACH);
    }
    assert_eq!(w.log.iter().count(), 3 + MAX_LOST_EACH);
    w.by(OWNER, gone, vec![Change::Remove(id(2))]).unwrap();
}

/// An admin who is still trusted has a limit too, and using it up affects nobody else.
#[test]
fn one_admin_cannot_use_up_everyones_room() {
    let (mut w, base) = World::new();
    let mut added = 0;
    for n in 0..3000u32 {
        let mut hash = [9; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        added += usize::from(w.with_hash(2, base, vec![], hash).is_ok());
    }
    assert_eq!(added, tetherless_core::log::MAX_PER_ADMIN);
    let next = w.by(1, base, vec![Change::Add(id(10))]).unwrap();
    let gone = w.by(OWNER, next, vec![Change::Remove(id(2))]).unwrap();
    assert_eq!(w.log.tip(), gone);
    w.assert_order_does_not_matter();
}

/// The owner removes admin 2, as from an old copy of their profile, since what they did after `other`
/// wins. Between two versions by the same person, the lower hash does.
fn removal_that_loses_to(other: HeaderId, base: HeaderId) -> SignedHeader {
    let removal = |n| Header::child(base, id(OWNER), vec![Change::Remove(id(2))], [n; 32]);
    let losing = (0..=255).map(removal).find(|h| h.id() > other);
    sign(OWNER, losing.unwrap())
}

/// Bob is removed on one side of a split. On the other, the owner has built on his work, so that
/// side wins. A device that heard about the removal first must still end up there.
#[test]
fn ignored_work_is_accepted_once_someone_senior_builds_on_it() {
    let (mut w, base) = World::new();
    let one = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    let two = w.by(2, one, vec![Change::Add(id(11))]).unwrap();
    let owner = w.by(OWNER, two, vec![Change::Add(id(12))]).unwrap();
    let removal = removal_that_loses_to(one, base);

    let mut other = Log::new(w.all[0].clone(), &Fake).unwrap();
    other.insert(w.all[1].clone(), &Fake).unwrap();
    other.insert(removal, &Fake).unwrap();
    for n in 0..MAX_LOST_EACH as u8 {
        let old = sign(2, Header::child(base, id(2), vec![], [100 + n; 32]));
        other.insert(old, &Fake).unwrap();
    }
    assert!(
        other.insert(w.all[2].clone(), &Fake).is_err(),
        "Bob was removed"
    );
    for _ in 0..3 {
        for step in &w.all[2..] {
            let _ = other.insert(step.clone(), &Fake);
        }
    }
    assert_eq!(other.tip(), owner);
}

/// Only some devices hold a removed admin's old steps, so those must not affect what gets redone.
#[test]
fn ignored_work_does_not_change_what_is_redone() {
    let (mut w, base) = World::new();
    let gone = w.by(OWNER, base, vec![Change::Remove(id(2))]).unwrap();
    let added = w.by(OWNER, gone, vec![Change::Add(id(10))]).unwrap();
    let removed = w.by(OWNER, added, vec![Change::Remove(id(10))]).unwrap();
    // A split: admin 1 invites them again while the owner does something else.
    w.by(1, removed, vec![Change::Add(id(10))]).unwrap();
    w.by(OWNER, removed, vec![Change::Add(id(11))]).unwrap();
    w.by(2, base, vec![]).unwrap();
    assert_eq!(w.log.carry_over().add, [id(10)].into());
    w.assert_order_does_not_matter();
}

/// Otherwise an admin could add someone back with keys that they no longer have, and so lock them
/// out.
#[test]
fn nobody_is_added_back_without_a_new_request_from_them() {
    let (mut w, base) = World::new();
    let start = w.log.community();
    let one = w.by(OWNER, base, vec![]).unwrap();
    let elsewhere = w.by(1, base, vec![]).unwrap();
    let mut by_an_admin = request(3, one, None);
    by_an_admin.signature = [key(1), Request::signing_bytes(one, &[3; 32], None)].concat();
    let mut other_keys = request(3, one, None);
    other_keys.keys = [9; 32];
    let mut other_step = request(3, base, None);
    other_step.tip = one;
    let fakes = [
        ("signed by an admin", by_an_admin),
        ("with other keys", other_keys),
        ("moved to another step", other_step),
        ("from before they joined", request(3, start, None)),
        ("from another version", request(3, elsewhere, None)),
        ("from nowhere", request(3, HeaderId([9; 32]), None)),
    ];
    // Not a fault in whoever passes it on, since a later version may allow more.
    for by in [OWNER, 1] {
        for (what, fake) in fakes.clone() {
            let added = w.by(by, one, vec![Change::AddBack(fake)]);
            assert_eq!(added, Err(InsertError::Ignored), "{what}");
        }
    }
    assert_eq!(w.log.tip(), one);

    // It may name an earlier step, as nobody waits while they are away.
    let two = w.by(1, one, vec![add_back(3, base)]).unwrap();
    for tip in [base, one] {
        let again = w.by(1, two, vec![add_back(3, tip)]);
        assert_eq!(again, Err(InsertError::Ignored), "used, or from before");
    }
    let three = w.by(1, two, vec![add_back(3, two)]).unwrap();
    // One request says nothing about anyone else.
    let both = vec![add_back(4, three), add_back(3, two)];
    assert_eq!(w.by(1, three, both), Err(InsertError::Ignored));
    // Nor may it be mixed with a removal, which could leave them with the group's keys.
    let twice = vec![add_back(3, three), Change::Remove(id(3))];
    assert_eq!(w.by(OWNER, three, twice), Err(InsertError::Ignored));
    let gone = w.by(OWNER, three, vec![Change::Remove(id(3))]).unwrap();
    let back = w.by(OWNER, gone, vec![Change::Add(id(3))]).unwrap();
    let old = w.by(1, back, vec![add_back(3, three)]);
    assert_eq!(old, Err(InsertError::Ignored), "from before they left");
    assert_eq!(w.log.tip(), back);
}

/// Every group from before may have such a step. It must still open, but nobody may add one.
#[test]
fn someone_added_back_before_requests_were_kept_is_only_accepted_from_our_own_profile() {
    let (mut w, base) = World::new();
    let header = Header::child(base, id(1), vec![Change::Readd(id(3))], [7; 32]);
    let old = sign(1, header);
    assert!(matches!(Step::read(&old.encode()), Some(Step::Known(_))));
    let mut ours = w.heard_backwards();
    ours.restore(old.clone(), &Fake).unwrap();
    assert_eq!(ours.tip(), old.header.id());
    assert!(ours.shuts_out_newcomers() && !w.log.shuts_out_newcomers());
    // Whoever passes it on may have done nothing wrong.
    assert_eq!(w.log.insert(old, &Fake), Err(InsertError::Ignored));
    assert_eq!(w.log.tip(), base);
}

/// An app from before must be able to tell that it cannot follow this step, and only this one.
#[test]
fn only_a_step_with_a_newer_change_needs_the_newer_version() {
    let (mut w, base) = World::new();
    let plain = Header::child(base, id(1), vec![Change::Add(id(9))], [1; 32]);
    let adds_back = Header::child(base, id(1), vec![add_back(3, base)], [1; 32]);
    for (header, newer) in [(plain.clone(), false), (adds_back, true)] {
        let seen = Step::read_as(&sign(1, header).encode(), 0).unwrap();
        assert_eq!(matches!(seen, Step::Later(_)), newer);
    }
    let departs = Header::child(base, id(1), vec![w.depart(3, base)], [1; 32]);
    for (newest, newer) in [(2, true), (3, false)] {
        let seen = Step::read_as(&sign(1, departs.clone()).encode(), newest).unwrap();
        assert_eq!(matches!(seen, Step::Later(_)), newer);
    }
    // One step must not have two names.
    let mut bytes = postcard::to_allocvec(&plain).unwrap();
    bytes[0] = 1;
    let header: Header = postcard::from_bytes(&bytes).unwrap();
    let other = w.log.insert(sign(1, header), &Fake);
    assert_eq!(other, Err(InsertError::Ignored));
}

fn change() -> impl Strategy<Value = Change> {
    let who = (0u8..10).prop_map(id);
    prop_oneof![
        3 => who.clone().prop_map(Change::Add),
        4 => who.clone().prop_map(Change::Remove),
        // What it lists is filled in later.
        3 => (1u8..7).prop_map(|n| Change::Depart(leave(n, HeaderId([0; 32]), HeaderId([0; 32]), vec![], &[]))),
        // The step it names is filled in later.
        2 => (1u8..7).prop_map(|n| add_back(n, HeaderId([0; 32]))),
        2 => (1u8..7, 1u64..3, any::<u8>())
            .prop_map(|(n, number, copy)| moved(n, HeaderId([0; 32]), number, copy)),
        2 => prop::collection::vec(who, 0..4).prop_map(Change::SetAdmins),
        2 => (0u8..4, 0u8..3).prop_map(|(n, name)| set(n, &format!("name {name}"))),
        1 => (0u8..4).prop_map(|n| Change::DeleteChannel(channel(n))),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    /// Random histories full of splits: every device ends up with the same answer.
    #[test]
    fn arrival_order_never_matters(
        steps in prop::collection::vec((0u8..5, any::<prop::sample::Index>(), prop::collection::vec(change(), 0..3)), 1..40),
        seed in any::<u64>(),
    ) {
        let (mut w, base) = World::new();
        let mut ids = vec![base];
        for (author, parent, mut changes) in steps {
            let parent = *parent.get(&ids);
            for change in &mut changes {
                if let Change::Depart(left) = change {
                    let n = left.public_key[0];
                    *change = w.depart(n, if n % 2 == 0 { parent } else { base });
                }
                let (asked, moved) = match change {
                    Change::AddBack(asked) => (asked, None),
                    Change::Move(asked, moved) => (asked, Some(*moved)),
                    _ => continue,
                };
                // Fresh, or from the start, so that it may have been used already.
                let n = asked.keys[0];
                *asked = request(n, if n % 2 == 0 { parent } else { base }, moved);
            }
            // Not every random change is allowed. Those are simply not made.
            if let Ok(new) = w.by(author, parent, changes) {
                ids.push(new);
            }
        }

        // Whenever this log says so, offer it everything again, as other members would.
        while w.log.take_ask_again() {
            for step in &w.all {
                let _ = w.log.insert(step.clone(), &Fake);
            }
        }

        // Refused for good, without blame.
        let refused = |header: &Header| {
            let parent = header.parent.unwrap();
            let before = w.log.roster_at(parent).unwrap();
            // It might have come from a newer version.
            let newer = header.changes.iter().any(|c| {
                let of_channel = matches!(c, Change::SetChannel(_) | Change::DeleteChannel(_));
                of_channel || c.request().is_some() || matches!(c, Change::Depart(_))
            });
            let unasked = w.log.check_requests(parent, &header.changes, &Fake).is_err();
            // Or it was allowed in an older one.
            let removes_admin = header.changes.iter().any(|c| match c {
                Change::Remove(m) => before.rank(*m) != Rank::NONE,
                _ => false,
            });
            newer && (unasked || before.apply(header).is_err())
                || removes_admin && before.rank(header.author) != Rank::OWNER
        };
        let mut waiting: Vec<_> = w.all[1..].to_vec();
        let mut other = Log::new(w.all[0].clone(), &Fake).unwrap();
        let mut state = seed | 1;
        // Ignored steps are offered again for a while, as they are when devices reconnect.
        let mut tries = 0;
        while !waiting.is_empty() && tries < 3000 {
            tries += 1;
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let next = waiting.swap_remove(state as usize % waiting.len());
            match other.insert(next.clone(), &Fake) {
                Ok(_) => {}
                Err(InsertError::Ignored) if refused(&next.header) => {}
                Err(InsertError::MissingParent(_) | InsertError::Ignored) => waiting.push(next),
                Err(e) => prop_assert!(false, "{e}"),
            }
        }
        for left in waiting {
            let powerless = w.log.roster().rank(left.header.author) == Rank::NONE;
            prop_assert!(powerless, "nothing else is ignored");
        }
        prop_assert_eq!(other.winning_path(), w.log.winning_path());
        prop_assert_eq!(other.roster(), w.log.roster());
        prop_assert_eq!(other.carry_over(), w.log.carry_over());
        prop_assert_eq!(other.real_channels(), w.log.real_channels());

        let roster = w.log.roster();
        prop_assert!(roster.members().contains(&roster.owner()));
        prop_assert!(!w.log.carry_over().remove.contains(&roster.owner()));
        prop_assert_eq!(roster.channels()[0].id, ChannelId::GENERAL);

        // Making the lost changes to channels leaves nothing to do, so admins never go on for ever.
        let again = w.log.carry_over().channels.clone();
        if !again.is_empty() {
            let tip = w.log.tip();
            for change in &again {
                let wanted = match change {
                    Change::SetChannel(new) => Some(new),
                    _ => None,
                };
                let now = w.log.roster().channel(change.channel().unwrap());
                prop_assert_ne!(now, wanted);
            }
            w.by(OWNER, tip, again).unwrap();
            prop_assert!(w.log.carry_over().channels.is_empty());
        }
    }

    /// Network input never panics, and only one encoding of a header is accepted.
    #[test]
    fn decoding_is_strict(bytes in prop::collection::vec(any::<u8>(), 0..300), extra in 1usize..5) {
        if let Some(h) = SignedHeader::decode(&bytes) {
            prop_assert_eq!(h.encode(), &bytes[..]);
        }
        let good = sign(1, Header::child(HeaderId([1; 32]), id(1), vec![Change::Add(id(3))], [2; 32]));
        let mut encoded = good.encode();
        // The number of changes, written in two bytes where one is enough. After the length.
        const COUNT: usize = 2 + 1 + 1 + 32 + 32;
        prop_assert_eq!(encoded[COUNT], 1);
        let mut longer = [&encoded[..COUNT], &[0x81, 0], &encoded[COUNT + 1..]].concat();
        prop_assert_eq!(Step::read(&longer), None);
        // With the right length too, so only the odd number is left to refuse.
        longer[0] += 1;
        prop_assert_eq!(Step::read(&longer), None);
        prop_assert_eq!(SignedHeader::decode(&encoded), Some(good));
        encoded.extend(vec![0; extra]);
        prop_assert_eq!(SignedHeader::decode(&encoded), None);
    }
}

/// A step with a kind of change that we have never heard of. The rest is as the format promises.
fn from_a_newer_version(n: u8, parent: HeaderId, salt: u8) -> Later {
    let mut header = vec![5];
    header.extend(postcard::to_allocvec(&(Some(parent), id(n))).unwrap());
    header.extend([1, 200, 7, 7, 7]);
    header.extend([salt; 32]);
    let signed = [b"tetherless/header/0\0", &header[..]].concat();
    let signature = [key(n), signed].concat();
    let bytes = postcard::to_allocvec(&(header, key(n), signature)).unwrap();
    let Some(Step::Later(later)) = Step::read(&bytes) else {
        panic!("not read");
    };
    assert_eq!((later.parent, later.author), (Some(parent), id(n)));
    assert_eq!(later.commit, [salt; 32]);
    assert!(SignedHeader::decode(&bytes).is_none());
    later
}

/// Whoever goes on without it would split from those who have it. But no admin may stop someone
/// more senior that way.
#[test]
fn a_step_from_a_newer_version_counts_until_someone_senior_builds_on_another() {
    let (mut w, base) = World::new();
    let step = from_a_newer_version(1, base, 1);
    w.log.keep_later(&step, 9, &Fake).unwrap();
    assert_eq!(w.log.beyond_us(), Some(id(1)));
    assert_eq!(w.log.tip(), base, "we stay where we were");
    assert_eq!(
        [OWNER, 1, 2, 3].map(|n| w.log.outranks_beyond(id(n))),
        [true, false, false, false]
    );
    // It may have been a removal, so only doing something about Bob himself may undo it.
    let admins = |list: &[u8]| Change::SetAdmins(list.iter().map(|n| id(*n)).collect());
    let may = [
        Change::Remove(id(1)),
        admins(&[2]),
        Change::Remove(id(3)),
        Change::Add(id(9)),
        admins(&[2, 1]),
    ]
    .map(|c| w.log.may_override(id(OWNER), &[c]));
    assert_eq!(may, [true, true, false, false, false]);
    assert!(!w.log.may_override(id(2), &[Change::Remove(id(1))]));
    // What Carol does would lose to it.
    w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    assert_eq!(w.log.beyond_us(), Some(id(1)));
    // The owner builds on Carol's.
    w.by(OWNER, w.log.tip(), vec![Change::Remove(id(1))])
        .unwrap();
    assert_eq!(w.log.beyond_us(), None);
    assert!(w.log.may_override(id(2), &[]));
}

/// Someone senior may have built on it, so it counts for as much as they do.
#[test]
fn a_step_from_a_newer_version_is_worth_what_was_built_on_it() {
    let (mut w, base) = World::new();
    let first = from_a_newer_version(2, base, 1);
    let next = from_a_newer_version(OWNER, first.id, 2);
    let missing = InsertError::MissingParent(first.id);
    assert_eq!(w.log.keep_later(&next, 9, &Fake), Err(missing));
    w.log.keep_later(&first, 9, &Fake).unwrap();
    assert!(w.log.outranks_beyond(id(1)));
    w.log.keep_later(&next, 9, &Fake).unwrap();
    assert!(!w.log.outranks_beyond(id(1)) && !w.log.outranks_beyond(id(OWNER)));
    w.by(1, base, vec![]).unwrap();
    assert_eq!(w.log.beyond_us(), Some(id(2)), "Bob's own does not beat it");
}

#[test]
fn steps_from_a_newer_version_are_only_kept_from_admins_and_only_so_many() {
    let (mut w, base) = World::new();
    let stranger = from_a_newer_version(50, base, 1);
    let kept = w.log.keep_later(&stranger, 9, &Fake);
    assert_eq!(kept, Err(InsertError::Denied(Denied::NotAdmin)));

    struct Forged;
    impl SignatureCheck for Forged {
        fn verify(&self, _: &[u8], _: &[u8], _: &[u8]) -> bool {
            false
        }
    }
    let step = from_a_newer_version(1, base, 1);
    let kept = w.log.keep_later(&step, 9, &Forged);
    assert_eq!(kept, Err(InsertError::BadSignature));

    for n in 0..=255 {
        let step = from_a_newer_version(1, base, n);
        let expected = if n < 200 {
            Ok(())
        } else {
            Err(InsertError::Ignored)
        };
        assert_eq!(w.log.keep_later(&step, 9, &Fake), expected, "{n}");
        // What follows one that did not fit does not fit either, even from someone else who could
        // not have it kept. Asking for it again would never end.
        if n >= 200 {
            for by in [1, 2] {
                let next = from_a_newer_version(by, step.id, n);
                let kept = w.log.keep_later(&next, 9, &Fake);
                assert_eq!(kept, Err(InsertError::Ignored), "{n}");
            }
        }
    }

    // Bytes count as well as steps, also those that come after the step itself.
    let mib = 1024 * 1024;
    let [one, two, three] = [1, 2, 3].map(|n| from_a_newer_version(2, base, n));
    assert_eq!(w.log.keep_later(&one, 9 * mib, &Fake), Ok(()));
    let full = w.log.keep_later(&two, 8 * mib, &Fake);
    assert_eq!(full, Err(InsertError::Ignored));
    assert_eq!(w.log.keep_later(&three, 5 * mib, &Fake), Ok(()));
    assert!(!w.log.grow_later(three.id, 3 * mib));
    assert!(w.log.grow_later(three.id, 2 * mib));
    assert!(!w.log.grow_later(three.id, 1));
}

/// A later version may let members make some steps, such as leaving. Whoever passes one on must not
/// be hung up on, and nobody should be asked for it again.
#[test]
fn a_members_step_from_a_newer_version_is_ignored() {
    let (mut w, base) = World::new();
    let step = from_a_newer_version(3, base, 1);
    let next = from_a_newer_version(3, step.id, 2);
    for step in [&step, &next, &step] {
        let kept = w.log.keep_later(step, 9, &Fake);
        assert_eq!(kept, Err(InsertError::Ignored));
        assert!(w.log.is_ignored(step.id));
    }
    assert_eq!(w.log.beyond_us(), None);
}

/// Bob made two, and then the owner demoted him. Someone new gets the owner's step first.
#[test]
fn what_follows_an_ignored_step_from_a_newer_version_is_ignored_too() {
    let (mut w, base) = World::new();
    w.by(OWNER, base, vec![Change::SetAdmins(vec![id(2)])])
        .unwrap();
    let one = from_a_newer_version(1, base, 1);
    let two = from_a_newer_version(1, one.id, 2);
    for step in [&one, &two, &one, &two] {
        let kept = w.log.keep_later(step, 9, &Fake);
        assert_eq!(kept, Err(InsertError::Ignored));
    }
    // One that we can read, on top of it.
    let known = w.by(1, two.id, vec![]);
    assert_eq!(known, Err(InsertError::Ignored));
}

/// Two people changed the group at once, and the owner only knew of the change that lost here. In
/// every order, everyone must see that the owner's step counts.
#[test]
fn a_step_from_a_newer_version_counts_on_the_losing_side_of_a_split_too() {
    for gone in [false, true] {
        let (mut first, base) = World::new();
        let losing = first.by(2, base, vec![Change::Add(id(10))]).unwrap();
        let losing = first.log.get(losing).unwrap().clone();
        let winning = match gone {
            // Then Carol's is ignored at first, if it comes after this.
            true => removal_that_loses_to(losing.header.id(), base),
            false => {
                let add = vec![Change::Add(id(11))];
                sign(1, Header::child(base, id(1), add, [70; 32]))
            }
        };
        let later = from_a_newer_version(OWNER, losing.header.id(), 1);
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let (mut w, _) = World::new();
            // What does not fit yet comes again, as it does from other members.
            for _ in 0..3 {
                for which in order {
                    let _ = match which {
                        0 => w.log.insert(losing.clone(), &Fake).map(drop),
                        1 => w.log.insert(winning.clone(), &Fake).map(drop),
                        _ => w.log.keep_later(&later, 9, &Fake),
                    };
                }
            }
            assert_eq!(w.log.tip(), winning.header.id());
            assert_eq!(w.log.beyond_us(), Some(id(OWNER)), "{gone} {order:?}");
            assert!(!w.log.outranks_beyond(id(OWNER)));
        }
    }
}

/// The same with someone less senior than whoever made the winning step.
#[test]
fn a_step_from_a_newer_version_on_the_losing_side_may_still_lose() {
    let (mut w, base) = World::new();
    let losing = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    w.by(1, base, vec![Change::Add(id(11))]).unwrap();
    let later = from_a_newer_version(2, losing, 1);
    w.log.keep_later(&later, 9, &Fake).unwrap();
    assert_eq!(w.log.beyond_us(), None);
}

/// An older app could not tell that these are wrong, so it kept them and offers them to everyone.
#[test]
fn wrong_steps_that_an_older_app_kept_are_ignored_for_good() {
    let (mut w, base) = World::new();
    // From here on it is as if we had been updated.
    let mut header = vec![5];
    header.extend(postcard::to_allocvec(&(Some(base), id(1))).unwrap());
    header.extend([1, 200, 7, 7, 7]);
    header.extend([5; 32]);
    let signed = [b"tetherless/header/0\0", &header[..]].concat();
    let sealed = (header, key(1), [key(1), signed].concat());
    let bytes = postcard::to_allocvec(&sealed).unwrap();
    assert!(matches!(Step::read(&bytes), Some(Step::Later(_))));
    let Some(Step::Wrong(junk)) = Step::read_as(&bytes, 5) else {
        panic!("not wrong");
    };
    assert_eq!(w.log.refuse(&junk, &Fake), InsertError::Ignored);
    // Not even the owner can make it right by building on it. Asking for it would never end.
    for _ in 0..2 {
        assert_eq!(w.by(OWNER, junk.id, vec![]), Err(InsertError::Ignored));
        assert_eq!(w.log.refuse(&junk, &Fake), InsertError::Ignored);
    }
    // Readable, but not allowed.
    let theft = Header::child(base, id(1), vec![Change::Remove(id(OWNER))], [6; 32]);
    let theft = sign(1, theft.newer());
    let known = Step::read_as(&theft.encode(), 5);
    assert_eq!(known, Some(Step::Known(theft.clone())));
    assert_eq!(w.log.insert(theft, &Fake), Err(InsertError::Ignored));
    assert_eq!(w.log.tip(), base);
}

/// The upgrade puts the length of the header in front, which is three bytes for one this long. A
/// step that was just small enough before must still be read after it.
#[test]
fn the_largest_step_of_the_version_before_still_fits() {
    let sized = |extra: usize| {
        let mut signed = sign(1, Header::child(HeaderId([1; 32]), id(1), vec![], [9; 32]));
        let changes = (0..200).map(|_| Change::SetAdmins(vec![id(1); 9]));
        signed.header.changes = changes.collect();
        let rest = 64 * 1024 - signed.encode().len();
        // Its own length takes one byte more than it did.
        signed.signature.extend(vec![0; rest - 1 + extra]);
        signed
    };
    let largest = sized(3);
    assert_eq!(largest.encode().len(), 64 * 1024 + 3);
    assert_eq!(SignedHeader::decode(&largest.encode()), Some(largest));
    assert_eq!(SignedHeader::decode(&sized(4).encode()), None);
}

/// Until 2026-12-31, an admin could remove those below them. A profile that already holds such a
/// step must still open, but nobody may bring in another.
#[test]
fn a_group_where_an_admin_removed_another_still_opens() {
    let (w, base) = World::new();
    let removal = Header::child(base, id(1), vec![Change::Remove(id(2))], [9; 32]);
    let removal = sign(1, removal);
    let steps = [&w.all[..], std::slice::from_ref(&removal)].concat();
    let mut log = Log::new(steps[0].clone(), &Fake).unwrap();
    for step in &steps[1..] {
        log.restore(step.clone(), &Fake).unwrap();
    }
    assert_eq!(log.tip(), removal.header.id());
    assert!(log.shuts_out_newcomers() && !w.log.shuts_out_newcomers());
    assert!(!log.roster().members().contains(&id(2)));

    let mut log = Log::new(steps[0].clone(), &Fake).unwrap();
    log.insert(steps[1].clone(), &Fake).unwrap();
    let denied = InsertError::Denied(Denied::NotRemovable);
    assert_eq!(log.insert(removal, &Fake), Err(InsertError::Ignored));
    // Never the owner, or an admin above them.
    for (by, who) in [(1, OWNER), (2, 1)] {
        let step = Header::child(base, id(by), vec![Change::Remove(id(who))], [9; 32]);
        assert_eq!(log.restore(sign(by, step), &Fake), Err(denied));
    }
}

/// Someone becomes an admin while another admin removes them. The owner's decision stands.
#[test]
fn a_removal_is_not_redone_once_the_owner_made_them_an_admin() {
    let admins = |list: &[u8]| Change::SetAdmins(list.iter().map(|n| id(*n)).collect());
    for (list, redone) in [(&[1, 2, 3][..], false), (&[3, 1], false), (&[1], true)] {
        let (mut w, base) = World::new();
        w.by(1, base, vec![Change::Remove(id(3))]).unwrap();
        let won = w.by(OWNER, base, vec![admins(list)]).unwrap();
        assert_eq!(w.log.tip(), won);
        assert_eq!(w.log.carry_over().remove.contains(&id(3)), redone);
        w.assert_order_does_not_matter();
    }
}

/// Otherwise the owner's decision would only be put off, and an admin could plan for it.
#[test]
fn a_removal_is_not_redone_once_an_admin_is_demoted_again() {
    let admins = |list: &[u8]| Change::SetAdmins(list.iter().map(|n| id(*n)).collect());
    let (mut w, base) = World::new();
    w.by(1, base, vec![Change::Remove(id(3))]).unwrap();
    let won = w.by(OWNER, base, vec![admins(&[1, 3])]).unwrap();
    let next = w.by(OWNER, won, vec![Change::Add(id(60))]).unwrap();
    w.by(OWNER, next, vec![admins(&[1])]).unwrap();
    assert!(!w.log.carry_over().remove.contains(&id(3)));
}

/// With an old copy of the profile, the owner can have built on both versions. The prediction has to
/// match what then happens.
#[test]
fn whether_the_owner_would_win_is_known_before() {
    let mut seen = BTreeSet::new();
    for more in 60..80 {
        let (mut w, base) = World::new();
        let one = w.by(1, base, vec![Change::Add(id(more))]).unwrap();
        let two = w.by(1, base, vec![Change::Add(id(more + 40))]).unwrap();
        for at in [base, one, two] {
            assert!(w.log.owner_would_win_from(at));
        }
        let owners = w.by(OWNER, one, vec![]).unwrap();
        assert!(w.log.owner_would_win_from(owners));
        for at in [base, one] {
            assert!(!w.log.owner_would_win_from(at), "it depends on the hash");
        }
        let later = w.by(1, two, vec![]).unwrap();
        let wins = w.log.owner_would_win_from(later);
        let new = w.by(OWNER, later, vec![]).unwrap();
        assert_eq!(w.log.tip() == new, wins);
        seen.insert(wins);
    }
    assert_eq!(seen.len(), 2, "it went both ways");
}

/// With an old copy of the profile, the owner removed an admin on the version that lost. Naming the
/// admins again on the other one must not undo that.
#[test]
fn a_removal_by_the_owner_is_redone_even_if_they_named_the_admins_since() {
    let admins = |list: &[u8]| Change::SetAdmins(list.iter().map(|n| id(*n)).collect());
    let mut lost = 0;
    for more in 60..80 {
        let (mut w, base) = World::new();
        let removal = vec![Change::Remove(id(2)), Change::Add(id(more + 40))];
        let removal = w.by(OWNER, base, removal).unwrap();
        let named = vec![admins(&[1, 2]), Change::Add(id(more))];
        let named = w.by(OWNER, base, named).unwrap();
        // The lower hash wins, so sometimes this one does.
        if w.log.tip() == named {
            lost += 1;
            assert!(w.log.carry_over().remove.contains(&id(2)));
        } else {
            assert_eq!(w.log.tip(), removal);
        }
    }
    assert!(lost > 0);
}

fn names(log: &Log) -> Vec<&str> {
    let channels = log.roster().channels().iter();
    channels.map(|c| c.name.as_str()).collect()
}

#[test]
fn admins_make_rename_and_delete_channels_and_members_do_not() {
    let (mut w, base) = World::new();
    assert_eq!(names(&w.log), ["general"]);
    let two = w.by(2, base, vec![set(1, "plans"), set(2, "games")]);
    let renamed = w.by(1, two.unwrap(), vec![set(1, "ideas"), set(0, "lobby")]);
    assert_eq!(names(&w.log), ["lobby", "ideas", "games"]);
    let gone = w.by(
        OWNER,
        renamed.unwrap(),
        vec![Change::DeleteChannel(channel(1))],
    );
    let gone = gone.unwrap();
    assert_eq!(names(&w.log), ["lobby", "games"]);
    let back = w.by(1, gone, vec![set(1, "ideas")]).unwrap();
    assert_eq!(names(&w.log), ["lobby", "games", "ideas"]);

    let roster = w.log.roster().clone();
    let refused = |by, changes| {
        roster
            .apply(&Header::child(back, id(by), changes, [0; 32]))
            .unwrap_err()
    };
    let delete = |n| Change::DeleteChannel(channel(n));
    assert_eq!(refused(3, vec![set(4, "mine")]), Denied::NotAdmin);
    assert_eq!(refused(3, vec![delete(1)]), Denied::NotAdmin);
    assert_eq!(refused(OWNER, vec![delete(0)]), Denied::Conflict);
    assert_eq!(refused(OWNER, vec![delete(9)]), Denied::Conflict);
    assert_eq!(
        refused(1, vec![set(1, "ideas")]),
        Denied::Conflict,
        "nothing new"
    );
    assert_eq!(
        refused(1, vec![set(5, "a"), delete(5)]),
        Denied::Conflict,
        "one change each"
    );
    for name in ["", " a", "a\nb", "\u{202e}abc"] {
        assert_eq!(refused(1, vec![set(5, name)]), Denied::BadChannelName);
    }
    let many = |n| {
        (10..10 + n)
            .map(|n| set(n as u8, "more"))
            .collect::<Vec<_>>()
    };
    let room = MAX_CHANNELS - 3;
    assert_eq!(refused(1, many(room + 1)), Denied::TooManyChannels);
    w.by(1, back, many(room)).unwrap();
}

/// An app from before there were channels cannot follow such a step, but can follow all others.
#[test]
fn only_a_change_to_a_channel_needs_the_newest_version() {
    for (change, newer) in [
        (set(1, "plans"), true),
        (Change::DeleteChannel(channel(1)), true),
        (add_back(3, HeaderId([0; 32])), false),
        (Change::Add(id(9)), false),
    ] {
        let header = Header::child(HeaderId([0; 32]), id(1), vec![change], [1; 32]);
        let seen = Step::read_as(&sign(1, header).encode(), 1).unwrap();
        assert_eq!(matches!(seen, Step::Later(_)), newer);
    }
}

/// The same for a profile that moved to another PC.
#[test]
fn only_a_move_needs_the_newest_version() {
    let (w, base) = World::new();
    for (change, newer) in [
        (moved(3, base, 1, 7), true),
        (w.depart(3, base), false),
        (set(1, "plans"), false),
        (add_back(3, base), false),
    ] {
        let header = Header::child(base, id(1), vec![change], [1; 32]);
        let seen = Step::read_as(&sign(1, header).encode(), 3).unwrap();
        assert_eq!(matches!(seen, Step::Later(_)), newer);
    }
}

/// Otherwise two copies of one profile could both count, or an older one could come back.
#[test]
fn only_one_copy_of_a_profile_counts() {
    let (mut w, base) = World::new();
    let copy = |w: &World| w.log.roster().moved(id(3)).map(|m| (m.number, m.copy[0]));
    // An app that does not know of moves would pass these on, so nobody is blamed for it.
    let already = Err(InsertError::Ignored);
    assert_eq!(copy(&w), None);
    let late = Header::child(base, id(1), vec![moved(3, base, 2, 7)], [1; 32]);
    assert_eq!(w.log.roster().apply(&late), Err(Denied::AlreadyMoved));
    // It has to be the next one.
    assert_eq!(w.by(1, base, vec![moved(3, base, 2, 7)]), already);
    assert_eq!(w.by(1, base, vec![moved(3, base, 0, 7)]), already);
    let twice = vec![moved(3, base, 1, 7), moved(3, base, 1, 8)];
    assert_eq!(w.by(1, base, twice), already);
    let first = w.by(1, base, vec![moved(3, base, 1, 7)]).unwrap();
    assert_eq!(copy(&w), Some((1, 7)));
    // Another copy from the same backup comes too late, though it asks anew.
    assert_eq!(w.by(1, first, vec![moved(3, first, 1, 8)]), already);
    // Nobody can move their own profile, or that of someone who did not ask for just this.
    let own = w.by(3, first, vec![moved(3, first, 2, 8)]);
    assert!(own.is_err());
    let Change::Move(request, _) = moved(3, first, 2, 8) else {
        unreachable!()
    };
    for altered in [
        Change::Move(request.clone(), stamp(2, 9)),
        Change::AddBack(request),
    ] {
        let forged = w.by(1, first, vec![altered]);
        assert_eq!(forged, Err(InsertError::Ignored));
    }
    // It is remembered after they are gone, since the old copy may still be somewhere.
    let gone = w.by(OWNER, first, vec![Change::Remove(id(3))]).unwrap();
    let back = w.by(OWNER, gone, vec![Change::Add(id(3))]).unwrap();
    assert_eq!(copy(&w), Some((1, 7)));
    w.by(1, back, vec![moved(3, back, 2, 8)]).unwrap();
    assert_eq!(copy(&w), Some((2, 8)));
    w.assert_order_does_not_matter();
}

/// Someone saved their profile to move, and then stayed. Whoever has that file must not be able to use
/// what it asked for before.
#[test]
fn a_copy_that_stays_uses_up_the_number() {
    let (mut w, base) = World::new();
    let stays = |n: u8, tip, number, copy| {
        let moved = Moved {
            stays: true,
            ..stamp(number, copy)
        };
        Change::Move(request(n, tip, Some(moved)), moved)
    };
    let already = Err(InsertError::Ignored);
    // The owner says so themselves, and an admin does it for someone else.
    assert_eq!(stays(OWNER, base, 1, 7).added_back(), None);
    let own = w.by(OWNER, base, vec![stays(OWNER, base, 1, 7)]).unwrap();
    let theirs = w.by(1, own, vec![stays(3, own, 1, 8)]).unwrap();
    let copy = |w: &World, n| w.log.roster().moved(id(n)).map(|m| m.copy[0]);
    assert_eq!((copy(&w, OWNER), copy(&w, 3)), (Some(7), Some(8)));
    for late in [moved(OWNER, base, 1, 9), moved(3, base, 1, 9)] {
        assert_eq!(w.by(1, theirs, vec![late]), already);
    }
    // It must be the next number here too, and someone with no such power cannot write it.
    assert_eq!(
        w.by(OWNER, theirs, vec![stays(OWNER, theirs, 1, 7)]),
        already
    );
    assert!(w.by(3, theirs, vec![stays(3, theirs, 2, 8)]).is_err());
    // What they asked for cannot be turned into a move that takes their place.
    let Change::Move(request, moved) = stays(3, theirs, 2, 8) else {
        unreachable!()
    };
    let moved = Moved {
        stays: false,
        ..moved
    };
    let forged = Change::Move(request, moved);
    assert_eq!(w.by(1, theirs, vec![forged]), already);
    w.assert_order_does_not_matter();
}

/// Two admins each let in another copy at the same moment.
#[test]
fn a_split_settles_which_copy_counts() {
    let (mut w, base) = World::new();
    w.by(2, base, vec![moved(3, base, 1, 8)]).unwrap();
    w.by(1, base, vec![moved(3, base, 1, 7)]).unwrap();
    let moved = w.log.roster().moved(id(3)).unwrap();
    assert_eq!((moved.number, moved.copy[0]), (1, 7));
    w.assert_order_does_not_matter();
}

/// The owner and an admin change channels at the same moment.
#[test]
fn the_owners_change_to_a_channel_stands_and_other_work_on_channels_is_kept() {
    let (mut w, base) = World::new();
    let start = vec![set(1, "one"), set(2, "two"), set(3, "three")];
    let base = w.by(OWNER, base, start).unwrap();
    let theirs = vec![
        set(1, "admin"),
        set(2, "renamed"),
        Change::DeleteChannel(channel(3)),
    ];
    let theirs = w.by(1, base, theirs).unwrap();
    w.by(1, theirs, vec![set(4, "new")]).unwrap();
    let mine = w.by(OWNER, base, vec![set(1, "owner")]).unwrap();
    assert_eq!(names(&w.log), ["general", "owner", "two", "three"]);
    let again = w.log.carry_over().channels.clone();
    let wanted = [
        set(2, "renamed"),
        Change::DeleteChannel(channel(3)),
        set(4, "new"),
    ];
    assert_eq!(again, wanted);
    w.assert_order_does_not_matter();

    let done = w.by(1, mine, again).unwrap();
    assert_eq!(names(&w.log), ["general", "owner", "renamed", "new"]);
    assert_eq!(w.log.carry_over().channels, []);
    // What anyone does later is not undone by the old change.
    w.by(
        OWNER,
        done,
        vec![set(2, "again"), Change::DeleteChannel(channel(4))],
    )
    .unwrap();
    assert_eq!(w.log.carry_over().channels, []);
    w.assert_order_does_not_matter();
}

/// The owner deleted it while an admin renamed it, and the other way round.
#[test]
fn a_channel_that_the_owner_deleted_or_kept_stays_so() {
    let delete = || Change::DeleteChannel(channel(1));
    for (owner, admin, left) in [(delete(), set(1, "b"), 1), (set(1, "b"), delete(), 2)] {
        let (mut w, base) = World::new();
        let base = w.by(OWNER, base, vec![set(1, "a")]).unwrap();
        w.by(1, base, vec![admin]).unwrap();
        w.by(OWNER, base, vec![owner]).unwrap();
        assert_eq!(names(&w.log).len(), left);
        assert_eq!(w.log.carry_over().channels, []);
    }
}

#[test]
fn changes_to_channels_by_a_demoted_admin_are_not_kept() {
    let (mut w, base) = World::new();
    w.by(1, base, vec![set(1, "theirs")]).unwrap();
    assert!(w.log.real_channels().contains(&channel(1)));
    let demoted = w
        .by(OWNER, base, vec![Change::SetAdmins(vec![id(2)])])
        .unwrap();
    assert_eq!(w.log.carry_over().channels, []);
    assert_eq!(*w.log.real_channels(), [ChannelId::GENERAL].into());
    w.assert_order_does_not_matter();
    // An admin again, so it is made again.
    let back = vec![Change::SetAdmins(vec![id(1), id(2)])];
    let back = w.by(OWNER, demoted, back).unwrap();
    assert_eq!(w.log.carry_over().channels, [set(1, "theirs")]);
    assert!(w.log.real_channels().contains(&channel(1)));
    w.by(OWNER, back, vec![set(1, "theirs")]).unwrap();
    assert!(w.log.real_channels().contains(&channel(1)));
}

/// What was written in one that is not real is shown elsewhere. Not if it was deleted on purpose.
#[test]
fn a_channel_is_real_if_it_was_ever_there_for_everyone() {
    let (mut w, base) = World::new();
    let base = w.by(OWNER, base, vec![set(1, "a")]).unwrap();
    let theirs = vec![set(0, "lobby"), set(1, "b"), set(2, "c"), set(3, "d")];
    let theirs = w.by(1, base, theirs).unwrap();
    w.by(2, theirs, vec![Change::DeleteChannel(channel(3))])
        .unwrap();
    let demoted = vec![Change::SetAdmins(vec![id(2)])];
    let demoted = w.by(OWNER, base, demoted).unwrap();
    let real = [0, 1, 3].map(channel).into();
    assert_eq!(*w.log.real_channels(), real);
    w.assert_order_does_not_matter();
    w.by(OWNER, demoted, vec![Change::DeleteChannel(channel(1))])
        .unwrap();
    assert_eq!(*w.log.real_channels(), real);
}

/// Two admins make, delete and bring back a channel just as the owner demotes both. Whoever hears of that
/// first gets what they did only afterwards, and must come to the same answer.
#[test]
fn what_demoted_admins_last_did_with_a_channel_counts_for_everyone() {
    let gone = || vec![Change::DeleteChannel(channel(1))];
    let there = || vec![set(1, "a")];
    for (last, real) in [
        (vec![], false),
        (vec![gone()], true),
        (vec![gone(), vec![], there()], false),
        (vec![gone(), there(), vec![], gone(), vec![]], true),
    ] {
        let (mut w, base) = World::new();
        let demoted = sign(
            OWNER,
            Header::child(base, id(OWNER), vec![Change::SetAdmins(vec![])], [99; 32]),
        );
        let mut first = Log::new(w.all[0].clone(), &Fake).unwrap();
        first.insert(w.all[1].clone(), &Fake).unwrap();
        first.insert(demoted.clone(), &Fake).unwrap();
        let mut at = w.by(1, base, there()).unwrap();
        for (n, changes) in last.into_iter().enumerate() {
            at = w.by(1 + n as u8 % 2, at, changes).unwrap();
        }
        // At the same moment, so this says nothing about what the other did.
        w.by(2, base, vec![set(2, "b")]).unwrap();
        for step in &w.all {
            first.insert(step.clone(), &Fake).unwrap();
        }
        w.log.insert(demoted, &Fake).unwrap();
        for log in [&w.log, &first] {
            assert_eq!(log.real_channels().contains(&channel(1)), real);
            assert!(!log.real_channels().contains(&channel(2)));
            assert_eq!(log.carry_over(), &Default::default());
        }
    }
}

/// An altered app gives each person other steps, with more than anyone keeps in all. One of them has the
/// one that deletes a channel, the other does not.
#[test]
fn a_demoted_admin_cannot_make_others_disagree_about_a_channel() {
    for before in [false, true] {
        let (mut w, base) = World::new();
        let made = w.by(1, base, vec![set(1, "a")]).unwrap();
        let demoted = sign(
            OWNER,
            Header::child(base, id(OWNER), vec![Change::SetAdmins(vec![])], [99; 32]),
        );
        let mut logs = [0, 1].map(|_| {
            let mut log = Log::new(w.all[0].clone(), &Fake).unwrap();
            for step in &w.all[1..] {
                log.insert(step.clone(), &Fake).unwrap();
            }
            log
        });
        let delete = vec![Change::DeleteChannel(channel(1))];
        let delete = sign(2, Header::child(made, id(2), delete, [98; 32]));
        if before {
            logs[0].insert(delete.clone(), &Fake).unwrap();
        }
        for (i, log) in logs.iter_mut().enumerate() {
            log.insert(demoted.clone(), &Fake).unwrap();
            if i == 0 && !before {
                log.insert(delete.clone(), &Fake).unwrap();
            }
            assert_eq!(log.real_channels().contains(&channel(1)), i == 0);
        }
        // A step of their own on top of each. What was built on theirs counts no more than that.
        let theirs = |i: u8, n: u8| {
            sign(
                2,
                Header::child(made, id(2), vec![], [n, i].repeat(16).try_into().unwrap()),
            )
        };
        for (i, log) in logs.iter_mut().enumerate() {
            for n in 0..40 {
                let _ = log.insert(theirs(i as u8, n), &Fake);
            }
            assert!(log.ignored().count() >= 8);
            assert!(!log.real_channels().contains(&channel(1)), "{before} {i}");
        }
    }
}

/// Two admins each filled the group with channels. There is only room for some of the lost ones, and
/// asking for the others again and again would be of no use.
#[test]
fn lost_channels_are_kept_only_while_there_is_room() {
    let (mut w, base) = World::new();
    let make = |from: u8, count: u8| {
        (from..from + count)
            .map(|n| set(n, "x"))
            .collect::<Vec<_>>()
    };
    w.by(2, base, make(100, 40)).unwrap();
    let won = w.by(1, base, make(1, 45)).unwrap();
    let again = w.log.carry_over().channels.clone();
    assert_eq!(again.len(), MAX_CHANNELS - 46);
    assert_eq!(w.log.real_channels().len(), MAX_CHANNELS);
    w.by(1, won, again).unwrap();
    assert_eq!(w.log.roster().channels().len(), MAX_CHANNELS);
    assert_eq!(w.log.carry_over().channels, []);
}

/// Every step that comes makes us look at the losing version again. Once, that worked out the ID of
/// each step there for each channel it changed, so 1,000 steps took minutes.
#[test]
fn full_steps_on_a_lost_version_are_not_much_slower() {
    let time = |each: u8| {
        let (mut w, tip) = World::new();
        let base = w.by(OWNER, tip, (1..50).map(|n| set(n, "x")).collect());
        let mut at = base.unwrap();
        w.by(OWNER, at, vec![Change::Add(id(200))]).unwrap();
        let start = std::time::Instant::now();
        for n in 0..150 {
            // The same amount to sign and check.
            let changes = (1..=49).map(|c| match c <= each {
                true => set(c, &format!("name {n}")),
                false => Change::Add(id(c + 60)),
            });
            let changes = changes.filter(|c| n == 0 || !matches!(c, Change::Add(_)));
            at = w.by(1, at, changes.collect()).unwrap();
            std::hint::black_box(w.log.carry_over());
        }
        start.elapsed()
    };
    let (one, many) = (time(1), time(49));
    assert!(many < one * 40, "{one:?} and {many:?}");
}

/// The lost version went on after it, with someone more junior, and also split again.
#[test]
fn the_last_change_to_a_channel_on_a_lost_version_counts() {
    let (mut w, base) = World::new();
    let one = w.by(1, base, vec![set(1, "first")]).unwrap();
    let two = w.by(2, one, vec![set(1, "second")]).unwrap();
    w.by(2, two, vec![set(2, "junior")]).unwrap();
    w.by(1, two, vec![set(2, "senior")]).unwrap();
    w.by(OWNER, base, vec![Change::Add(id(9))]).unwrap();
    let again = &w.log.carry_over().channels;
    assert_eq!(*again, [set(1, "second"), set(2, "senior")]);
    w.assert_order_does_not_matter();
}

/// An admin who lost the split had let the same people in and out many times. Each of those who left must
/// not make everyone go through all of it again.
#[test]
fn many_who_left_on_a_losing_version_cost_no_more_than_many_who_were_removed() {
    let time = |left: bool| {
        let (mut w, base) = World::new();
        let won = w.by(1, base, vec![Change::Add(id(11))]).unwrap();
        let mut at = base;
        for step in 0..300 {
            let change = |n: u8| match (step % 2 == 0, left) {
                (true, _) => Change::Add(id(n)),
                (_, false) => Change::Remove(id(n)),
                _ => Change::Depart(leave(n, w.log.community(), at, vec![at], &[])),
            };
            let changes = (20..120).map(change).collect();
            let signed = sign(
                2,
                Header::child(at, id(2), changes, [(step % 251) as u8; 32]),
            );
            at = signed.header.id();
            w.log.restore(signed, &Fake).unwrap();
        }
        let started = std::time::Instant::now();
        assert_eq!(w.log.tip(), won);
        assert!(w.log.carry_over().add.is_empty());
        started.elapsed()
    };
    let (removed, left) = (time(false), time(true));
    assert!(left < 10 * removed, "{left:?} and {removed:?}");
}

/// An admin can add someone again and again on a step from before they joined. None of that is a change of
/// mind, however many there are.
#[test]
fn an_admin_cannot_keep_someone_from_leaving() {
    let (mut w, base) = World::new();
    let seven = w.by(OWNER, base, vec![Change::Add(id(7))]).unwrap();
    for _ in 0..=Leave::MAX_LISTED {
        w.by(2, base, vec![Change::Add(id(7))]).unwrap();
    }
    assert_eq!(w.log.tip(), seven);
    let left = leave(7, w.log.community(), seven, w.log.let_in_by(id(7)), &[]);
    assert!(left.is_authentic(&Fake));
    assert!(w.log.still_leaves(&left));
    w.by(2, base, vec![Change::Add(id(7))]).unwrap();
    assert!(w.log.still_leaves(&left), "nor one that comes later");
}

#[test]
fn only_a_removal_that_was_known_is_forgiven() {
    let (mut w, base) = World::new();
    let first = w.by(OWNER, base, vec![Change::Add(id(7))]).unwrap();
    let removed = w.by(2, first, vec![Change::Remove(id(7))]).unwrap();
    let out = w.by(OWNER, first, vec![w.depart(7, first)]).unwrap();
    let forgive = w.log.forgives(id(7)).unwrap();
    assert_eq!(forgive, Change::Forgive(id(7), vec![removed]));
    for wrong in [
        vec![forgive.clone()],
        vec![forgive.clone(), Change::Add(id(8))],
        vec![forgive.clone(), forgive.clone(), Change::Add(id(7))],
        vec![Change::Forgive(id(7), vec![]), Change::Add(id(7))],
        vec![
            Change::Forgive(id(7), vec![removed; 33]),
            Change::Add(id(7)),
        ],
    ] {
        assert!(w.by(OWNER, out, wrong).is_err());
    }
    w.by(OWNER, out, vec![Change::Add(id(7)), forgive]).unwrap();
    assert!(w.log.roster().members().contains(&id(7)));
    assert!(w.log.carry_over().remove.is_empty());
    assert!(w.log.forgives(id(7)).is_none());
    // Another one from that moment, which nobody knew of.
    w.by(2, first, vec![Change::Remove(id(7)), set(1, "x")])
        .unwrap();
    assert!(w.log.carry_over().remove.contains(&id(7)));
}
