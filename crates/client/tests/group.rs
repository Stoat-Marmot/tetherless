//! Steps and messages that are properly encrypted, but do not match what the log says. Only someone
//! who changed their app could make these.

use tetherless_core::{Change, Header, HeaderId, MemberId, Roster};
use tetherless_crypto::{Error, Group, Identity, Mls, Newcomer, Payload, key_package};
use tetherless_store::{MlsStorage, mls_storage, open, rusqlite::Connection};

struct Person {
    db: Connection,
    me: Identity,
    group: Vec<u8>,
    _dir: tempfile::TempDir,
}

impl Person {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            db: open(dir.path(), None).unwrap(),
            me: Identity::generate().unwrap(),
            group: Vec::new(),
            _dir: dir,
        }
    }

    fn id(&self) -> MemberId {
        self.me.id()
    }

    fn mls(&self) -> Mls<MlsStorage<'_>> {
        Mls::new(mls_storage(&self.db)).unwrap()
    }

    fn load(&self) -> Group {
        Group::load(&self.mls(), &self.group).unwrap().unwrap()
    }

    fn newcomer(&self) -> Newcomer {
        let package = key_package(&self.mls(), &self.me).unwrap();
        Newcomer::parse(&self.mls(), &package).unwrap()
    }

    /// Tries something, then puts everything back as it was.
    fn attempt<T>(&self, work: impl FnOnce(&Mls<MlsStorage<'_>>) -> T) -> T {
        self.db.execute_batch("SAVEPOINT attempt").unwrap();
        let result = work(&self.mls());
        let undo = "ROLLBACK TO attempt; RELEASE attempt";
        self.db.execute_batch(undo).unwrap();
        result
    }

    /// `after` is who is left.
    fn step(
        &self,
        parent: HeaderId,
        changes: &[Change],
        who: &[Newcomer],
        after: &[MemberId],
    ) -> (Header, Payload) {
        let after = after.iter().copied().collect();
        let payload = self
            .load()
            .commit(&self.mls(), &self.me, parent, changes, who, &after)
            .unwrap();
        let hash = Payload::hash(&payload.encode());
        (
            Header::child(parent, self.id(), changes.to_vec(), hash),
            payload,
        )
    }
}

/// Alice's group, and the step that lets Bob in.
struct Start {
    alice: Person,
    bob: Person,
    first: Header,
    second: Header,
    welcome: Payload,
    alone: Roster,
    both: Roster,
}

fn start() -> Start {
    let (mut alice, bob) = (Person::new(), Person::new());
    let (group, hash) = Group::create(&alice.mls(), &alice.me).unwrap();
    alice.group = group.id().to_vec();
    let first = Header::first(alice.id(), hash);
    let (second, welcome) = alice.step(
        first.id(),
        &[Change::Add(bob.id())],
        &[bob.newcomer()],
        &[alice.id(), bob.id()],
    );
    let alone = Roster::new(alice.id());
    let both = alone.apply(&second).unwrap();
    Start {
        alice,
        bob,
        first,
        second,
        welcome,
        alone,
        both,
    }
}

impl Start {
    fn bob_joins(&mut self) {
        let joined = Group::join(&self.bob.mls(), &self.welcome, &self.first, &self.both);
        let id = joined.unwrap().id().to_vec();
        self.bob.group = id;
    }
}

#[test]
fn a_newcomer_refuses_a_group_that_is_not_the_one_in_the_log() {
    let mut s = start();
    let other = Header::first(s.alice.id(), start().first.commit);
    for (first, roster) in [(&other, &s.both), (&s.first, &s.alone)] {
        let joined = s
            .bob
            .attempt(|mls| Group::join(mls, &s.welcome, first, roster).map(drop));
        assert_eq!(joined, Err(Error::BadGroupData));
    }
    s.bob_joins();
}

#[test]
fn a_step_must_do_exactly_what_its_header_says() {
    let mut s = start();
    s.bob_joins();
    let (carol, dave) = (Person::new(), Person::new());
    let add = |who: &Person| Change::Add(who.id());
    let tip = s.second.id();
    let (real, payload) = s.alice.step(
        tip,
        &[add(&carol)],
        &[carol.newcomer()],
        &[s.alice.id(), s.bob.id(), carol.id()],
    );
    let after = s.both.apply(&real).unwrap();

    let says = |parent, author, changes| Header::child(parent, author, changes, real.commit);
    let (alice, bob) = (s.alice.id(), s.bob.id());
    let apply = |header: &Header, roster: &Roster| {
        s.bob
            .attempt(|mls| s.bob.load().apply(mls, header, &payload, roster))
    };
    for (what, header) in [
        (
            "another place",
            says(s.first.id(), alice, vec![add(&carol)]),
        ),
        ("another author", says(tip, bob, vec![add(&carol)])),
        ("someone else", says(tip, alice, vec![add(&dave)])),
        ("one more", says(tip, alice, vec![add(&carol), add(&dave)])),
        ("nobody", says(tip, alice, vec![])),
        (
            "a removal",
            says(tip, alice, vec![Change::Remove(carol.id())]),
        ),
        (
            "adding back",
            says(tip, alice, vec![Change::Readd(carol.id())]),
        ),
    ] {
        assert_eq!(apply(&header, &after), Err(Error::BadGroupData), "{what}");
    }
    assert_eq!(apply(&real, &s.both), Err(Error::BadGroupData), "the list");
    assert_eq!(apply(&real, &after), Ok(()));
}

/// Nobody else would accept such a step, so whoever made it would be on their own.
#[test]
fn our_own_step_must_leave_exactly_the_members_in_the_log() {
    let s = start();
    let (carol, tip) = (Person::new(), s.second.id());
    let (alice, bob) = (s.alice.id(), s.bob.id());
    let make = |changes: &[Change], who: &[Newcomer], after: &[MemberId]| {
        let after = after.iter().copied().collect();
        s.alice.attempt(|mls| {
            let mut group = s.alice.load();
            let made = group.commit(mls, &s.alice.me, tip, changes, who, &after);
            made.map(drop)
        })
    };
    let wrong = Err(Error::WrongMembers);
    let out = [Change::Remove(bob)];
    assert_eq!(make(&out, &[], &[alice, bob]), wrong, "Bob kept the keys");
    assert_eq!(make(&out, &[], &[alice]), Ok(()));
    assert_eq!(make(&[], &[], &[alice]), wrong, "someone too many");
    let all = [alice, bob, carol.id()];
    assert_eq!(make(&[], &[], &all), wrong, "someone too few");
    assert_eq!(make(&[], &[], &[alice, bob]), Ok(()));
    let add = |who: &Person| [Change::Add(who.id())];
    let (new, old) = ([carol.newcomer()], [s.bob.newcomer()]);
    assert_eq!(make(&add(&carol), &new, &[alice, bob]), wrong);
    assert_eq!(make(&add(&carol), &new, &all), Ok(()));
    // The log and the encryption differ before the change.
    let gone = [Change::Remove(carol.id())];
    assert_eq!(make(&gone, &[], &[alice, bob]), wrong, "has no keys");
    assert_eq!(make(&add(&s.bob), &old, &[alice, bob]), wrong, "has keys");
}

#[test]
fn a_message_must_be_from_the_step_and_people_it_claims() {
    let mut s = start();
    s.bob_joins();
    let tip = s.second.id();
    let mls = s.alice.mls();
    let sent = s.alice.load().encrypt(&mls, &s.alice.me, tip, b"hello");
    let sent = sent.unwrap();
    let read = |step, roster: &Roster| {
        s.bob
            .attempt(|mls| s.bob.load().decrypt(mls, step, roster, &sent))
    };
    let bad = Err(Error::BadGroupData);
    assert_eq!(read(s.first.id(), &s.both), bad, "another step");
    assert_eq!(read(tip, &Roster::new(s.bob.id())), bad, "not a member");
    assert_eq!(read(tip, &s.both), Ok((s.alice.id(), b"hello".to_vec())));
}
