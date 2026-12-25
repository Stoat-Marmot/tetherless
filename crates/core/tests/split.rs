//! Attacks on the rule that settles group splits.

use proptest::prelude::*;
use tetherless_core::{
    Change, Denied, Header, HeaderId, InsertError, Log, MemberId, Rank, SignatureCheck,
    SignedHeader,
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

const OWNER: u8 = 0;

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
        let added = self.log.insert(signed.clone(), &Fake)?;
        self.all.push(signed);
        Ok(added)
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
    // and removes everyone below them for good measure.
    let fake = w
        .by(1, base, vec![Change::Remove(id(2)), Change::Remove(id(3))])
        .unwrap();
    w.by(1, fake, vec![Change::Add(id(66))]).unwrap();
    assert_eq!(w.log.tip(), gone);
    assert!(w.log.roster().members().contains(&id(2)));
    assert_eq!(
        w.log.carry_over(),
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
        w.with_hash(1, base, vec![], [n; 32]).unwrap();
    }
    assert_eq!(w.log.tip(), gone);
}

#[test]
fn removal_on_the_losing_side_is_carried_over_once() {
    let (mut w, base) = World::new();
    w.by(2, base, vec![Change::Remove(id(5)), Change::Add(id(10))])
        .unwrap();
    let won = w.by(1, base, vec![Change::Add(id(11))]).unwrap();
    assert_eq!(w.log.tip(), won);
    let todo = w.log.carry_over();
    assert_eq!(todo.remove, [id(5)].into());
    assert_eq!(todo.add, [id(10)].into());

    let done = w
        .by(1, won, vec![Change::Remove(id(5)), Change::Add(id(10))])
        .unwrap();
    assert_eq!(w.log.carry_over(), Default::default());
    // Inviting the person back later must stick.
    w.by(1, done, vec![Change::Add(id(5))]).unwrap();
    assert_eq!(w.log.carry_over(), Default::default());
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
        w.log.carry_over(),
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
fn removal_stands_after_the_remover_is_removed() {
    let (mut w, base) = World::new();
    let work = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    let second_gone = w.by(1, work, vec![Change::Remove(id(2))]).unwrap();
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
    assert_eq!(w.log.carry_over(), Default::default());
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
    let path = w.log.winning_path();
    assert!(path.contains(&senior));
}

#[test]
fn person_removed_from_a_losing_version_is_not_added_back() {
    let (mut w, base) = World::new();
    let added = w.by(2, base, vec![Change::Add(id(10))]).unwrap();
    w.by(1, added, vec![Change::Remove(id(10))]).unwrap();
    w.by(OWNER, base, vec![]).unwrap();
    assert_eq!(w.log.carry_over(), Default::default());
}

#[test]
fn permissions() {
    let (mut w, base) = World::new();
    let denied = |r| Err(InsertError::Denied(r));
    assert_eq!(w.by(3, base, vec![]), denied(Denied::NotAdmin));
    assert_eq!(w.by(99, base, vec![]), denied(Denied::NotAdmin));
    assert_eq!(
        w.by(1, base, vec![Change::Remove(id(OWNER))]),
        denied(Denied::NotOutranked)
    );
    assert_eq!(
        w.by(2, base, vec![Change::Remove(id(1))]),
        denied(Denied::NotOutranked)
    );
    assert_eq!(
        w.by(1, base, vec![Change::Remove(id(1))]),
        denied(Denied::NotOutranked)
    );
    assert_eq!(
        w.by(1, base, vec![Change::SetAdmins(vec![id(3)])]),
        denied(Denied::NotOwner)
    );
    assert_eq!(
        w.by(1, base, vec![Change::Add(id(3))]),
        denied(Denied::Conflict)
    );
    assert_eq!(
        w.by(1, base, vec![Change::Readd(id(1))]),
        denied(Denied::Conflict)
    );
    let bot = w.by(1, base, vec![Change::AddBot(id(50))]).unwrap();
    assert_eq!(w.log.roster_at(bot).unwrap().rank(id(50)), Rank::NONE);
    assert!(
        !w.log.roster_at(bot).unwrap().members().contains(&id(50)),
        "bots hold no group keys"
    );
    assert_eq!(w.by(50, bot, vec![]), denied(Denied::NotAdmin));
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
    let orphan = sign(
        OWNER,
        Header::child(other.header.id(), id(OWNER), vec![], [0; 32]),
    );
    assert_eq!(
        w.log.insert(orphan, &Fake),
        Err(InsertError::MissingParent(other.header.id()))
    );
}

fn change() -> impl Strategy<Value = Change> {
    let who = (0u8..10).prop_map(id);
    prop_oneof![
        3 => who.clone().prop_map(Change::Add),
        4 => who.clone().prop_map(Change::Remove),
        1 => who.clone().prop_map(Change::Readd),
        2 => prop::collection::vec(who, 0..4).prop_map(Change::SetAdmins),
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
        for (author, parent, changes) in steps {
            // Not every random change is allowed. Those are simply not made.
            if let Ok(new) = w.by(author, *parent.get(&ids), changes) {
                ids.push(new);
            }
        }

        let mut waiting: Vec<_> = w.all[1..].to_vec();
        let mut other = Log::new(w.all[0].clone(), &Fake).unwrap();
        let mut state = seed | 1;
        while !waiting.is_empty() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let next = waiting.swap_remove(state as usize % waiting.len());
            match other.insert(next.clone(), &Fake) {
                Ok(_) => {}
                Err(InsertError::MissingParent(_)) => waiting.push(next),
                Err(e) => prop_assert!(false, "{e}"),
            }
        }
        prop_assert_eq!(other.winning_path(), w.log.winning_path());
        prop_assert_eq!(other.roster(), w.log.roster());
        prop_assert_eq!(other.carry_over(), w.log.carry_over());

        let roster = w.log.roster();
        prop_assert!(roster.members().contains(&roster.owner()));
        prop_assert!(!w.log.carry_over().remove.contains(&roster.owner()));
    }

    /// Network input never panics, and only one encoding of a header is accepted.
    #[test]
    fn decoding_is_strict(bytes in prop::collection::vec(any::<u8>(), 0..300), extra in 1usize..5) {
        if let Some(h) = SignedHeader::decode(&bytes) {
            prop_assert_eq!(h.encode(), bytes);
        }
        let good = sign(1, Header::child(HeaderId([1; 32]), id(1), vec![Change::Add(id(3))], [2; 32]));
        let mut encoded = good.encode();
        prop_assert_eq!(SignedHeader::decode(&encoded), Some(good));
        encoded.extend(vec![0; extra]);
        prop_assert_eq!(SignedHeader::decode(&encoded), None);
    }
}
