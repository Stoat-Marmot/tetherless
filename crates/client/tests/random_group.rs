//! Random things happen to a small community, then rules that must always hold are checked.
//!
//! Other tests check situations somebody thought of. This one looks for the rest. Real engines
//! are used without a network. A failure prints the shortest list of actions that causes it, and
//! saves its seed beside this file so it is tried again every time.
//!
//! `PROPTEST_CASES` sets how many communities to try.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::Profile;
use proptest::prelude::*;
use tetherless_client::{Engine, Error, Item, PostId};
use tetherless_core::{Header, HeaderId, MemberId, Rank, SignedHeader};
use tetherless_crypto::Payload;
use tetherless_store::Error as StoreError;

const HOUR: u64 = 60 * 60;
const MOST_PEOPLE: usize = 6;
/// Messages expire after 7 days, which is a fair way to lose one. Stay well inside that.
const LONGEST: u64 = 4 * 24 * HOUR;

/// Numbers pick people, counting round, so every action always means something.
#[derive(Clone, Debug)]
enum Action {
    Say(u8),
    /// Two people connect. Some items are lost or arrive in the wrong order.
    Meet(u8, u8, Trouble),
    /// Everyone connects for long enough to sort everything out.
    Settle,
    Invite(u8),
    Remove(u8, u8),
    SetAdmins(Vec<u8>),
    Repair(u8),
    Restart(u8),
    /// Time passes for everyone.
    Wait(u8),
    BackUp(u8),
    /// Puts back the profile folder saved by `BackUp`.
    Restore(u8),
    OpenTwice(u8),
    /// The disk refuses to save while something arrives and a message is written.
    FullDisk(u8, u8),
    Panic(u8),
    /// Someone passes on a message or step they have changed.
    Corrupt(u8, u8, u16, u8),
    /// Someone who used to be an admin signs a step dated from when they were.
    Forge(u8, u8),
}

#[derive(Clone, Debug)]
struct Trouble {
    lose_one_in: u8,
    shuffle: bool,
    seed: u64,
}

fn trouble() -> impl Strategy<Value = Trouble> {
    (prop_oneof![Just(0u8), 2u8..6], any::<bool>(), any::<u64>()).prop_map(
        |(lose_one_in, shuffle, seed)| Trouble {
            lose_one_in,
            shuffle,
            seed,
        },
    )
}

fn action() -> impl Strategy<Value = Action> {
    let who = || 0u8..MOST_PEOPLE as u8;
    prop_oneof![
        8 => who().prop_map(Action::Say),
        10 => (who(), who(), trouble()).prop_map(|(a, b, t)| Action::Meet(a, b, t)),
        2 => Just(Action::Settle),
        2 => who().prop_map(Action::Invite),
        2 => (who(), who()).prop_map(|(a, b)| Action::Remove(a, b)),
        2 => prop::collection::vec(who(), 0..3).prop_map(Action::SetAdmins),
        3 => who().prop_map(Action::Repair),
        2 => who().prop_map(Action::Restart),
        1 => (1u8..24).prop_map(Action::Wait),
        3 => who().prop_map(Action::BackUp),
        3 => who().prop_map(Action::Restore),
        1 => who().prop_map(Action::OpenTwice),
        2 => (who(), who()).prop_map(|(a, b)| Action::FullDisk(a, b)),
        1 => who().prop_map(Action::Panic),
        2 => (who(), who(), any::<u16>(), 1u8..).prop_map(|(a, b, n, x)| Action::Corrupt(a, b, n, x)),
        2 => (who(), any::<u8>()).prop_map(|(a, n)| Action::Forge(a, n)),
    ]
}

/// One person keeps putting back old profiles. Some problems need several of those in a row, which
/// is too rare when anything can happen.
fn careless() -> impl Strategy<Value = Action> {
    prop_oneof![
        3 => Just(Action::BackUp(2)),
        3 => Just(Action::Restore(2)),
        2 => Just(Action::Say(2)),
        2 => Just(Action::Settle),
        1 => action(),
    ]
}

fn actions() -> impl Strategy<Value = Vec<Action>> {
    prop_oneof![
        3 => prop::collection::vec(action(), 1..50),
        1 => prop::collection::vec(careless(), 1..25),
    ]
}

struct Person {
    /// `None` only while being reopened.
    engine: Option<Engine>,
    profile: Profile,
    backed_up: bool,
    restored: bool,
    /// How wrong this person's clock is.
    skew: u64,
}

struct Said {
    text: String,
    author: usize,
    when: usize,
    /// Who was in the group, as far as the author knew.
    audience: BTreeSet<MemberId>,
}

struct World {
    people: Vec<Person>,
    said: Vec<Said>,
    clock: u64,
    /// Counts actions.
    when: usize,
    /// The last time each author's app counted each person as a member.
    counted: BTreeMap<(usize, MemberId), usize>,
    /// Steps at which each person had authority.
    power: Vec<(usize, HeaderId)>,
    /// Who made which honest step on top of which.
    steps: BTreeMap<(MemberId, HeaderId), HeaderId>,
    /// Items made by `Corrupt` and `Forge`.
    fake: BTreeSet<[u8; 32]>,
}

fn next(state: &mut u64) -> u64 {
    *state |= 1;
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// Errors an honest person may cause because they are behind or lack permission.
fn is_refusal(e: &Error) -> bool {
    matches!(
        e,
        Error::Behind
            | Error::OldCopy
            | Error::NotAdmin
            | Error::NotMember
            | Error::Denied(_)
            | Error::Log(_)
    )
}

impl World {
    /// An owner, an admin and a member.
    fn new() -> Self {
        let mut world = Self {
            people: Vec::new(),
            said: Vec::new(),
            clock: 0,
            when: 0,
            counted: BTreeMap::new(),
            power: Vec::new(),
            steps: BTreeMap::new(),
            fake: BTreeSet::new(),
        };
        world.arrive();
        world.at(0).create_community().unwrap();
        world.invite(0);
        world.invite(0);
        let second = world.people[1].engine.as_ref().unwrap().me();
        world.at(0).set_admins(vec![second]).unwrap();
        for other in [1, 2] {
            world.pass(0, other, None);
        }
        world.look();
        world
    }

    fn at(&mut self, who: usize) -> &mut Engine {
        self.people[who].engine.as_mut().unwrap()
    }

    fn see(&self, who: usize) -> &Engine {
        self.people[who].engine.as_ref().unwrap()
    }

    fn person(&self, n: u8) -> usize {
        n as usize % self.people.len()
    }

    fn arrive(&mut self) -> usize {
        let who = self.people.len();
        self.people.push(Person {
            engine: None,
            profile: Profile::new(),
            backed_up: false,
            restored: false,
            skew: [0, HOUR, 5 * HOUR][who % 3],
        });
        self.open(who);
        who
    }

    fn open(&mut self, who: usize) {
        let engine = self.people[who].profile.open().unwrap();
        engine.never_wait_for_the_disk().unwrap();
        self.people[who].engine = Some(engine);
        self.set_clock(who);
        self.at(who).expire().unwrap();
        self.at(who)
            .set_address([who as u8 + 1; 32], "https://relay.example/".into())
            .unwrap();
    }

    fn set_clock(&mut self, who: usize) {
        let now = self.clock + self.people[who].skew;
        self.at(who).clock_offset = now;
    }

    fn invite(&mut self, by: usize) {
        if self.people.len() == MOST_PEOPLE {
            return;
        }
        let invite = match self.at(by).create_invite() {
            Ok(invite) => invite,
            Err(e) => return assert!(is_refusal(&e), "{e}"),
        };
        let new = self.arrive();
        let package = self.at(new).start_join(&invite).unwrap();
        let id = self.see(new).me();
        let asked = self.see(by).check_join(id, &invite.secret, &package);
        self.at(by).admit(vec![asked.unwrap()]).unwrap();
        self.pass(by, new, None);
        assert!(self.see(new).is_current(), "a new person can chat at once");
    }

    /// `to` gets what it lacks and may have, as over a real connection. True if anything was new.
    fn pass(&mut self, from: usize, to: usize, trouble: Option<&Trouble>) -> bool {
        let (them, me) = (self.see(from).me(), self.see(to).me());
        let mut state = trouble.map_or(1, |t| t.seed);
        let mut new = false;
        for posts in [false, true] {
            let mut items = if posts {
                if !self.see(to).may_post(them) {
                    break;
                }
                let have = self.see(to).post_ids().unwrap();
                self.see(from).posts_missing_from(&have).unwrap()
            } else {
                let have = self.see(to).step_ids().unwrap();
                self.see(from).steps_missing_from(&have).unwrap()
            };
            items.retain(|item| self.see(from).may_send(me, item));
            if let Some(t) = trouble {
                if t.lose_one_in > 0 {
                    items.retain(|_| !next(&mut state).is_multiple_of(t.lose_one_in.into()));
                }
                if t.shuffle {
                    for i in (1..items.len()).rev() {
                        items.swap(i, next(&mut state) as usize % (i + 1));
                    }
                }
            }
            for item in items {
                self.note_step(&item);
                match self.at(to).receive(item) {
                    Ok(_) | Err(Error::OutOfOrder) => {}
                    Err(e) => panic!("an honest item was refused: {e}"),
                }
            }
            let engine = self.at(to);
            new |= !engine.take_outbox().is_empty();
            engine.take_events();
        }
        new
    }

    /// Two different steps by one person on top of the same step would use one key twice.
    fn note_step(&mut self, item: &Item) {
        let Item::Step { signed, .. } = item else {
            return;
        };
        let header = SignedHeader::decode(signed).unwrap().header;
        let (id, Some(parent)) = (header.id(), header.parent) else {
            return;
        };
        if !self.fake.contains(&id.0) {
            let first = *self.steps.entry((header.author, parent)).or_insert(id);
            assert_eq!(
                first, id,
                "one person changed the group twice from one place"
            );
        }
    }

    fn say(&mut self, who: usize) {
        let text = format!("{who} at {}", self.when);
        match self.at(who).send(&text) {
            Ok(()) => {
                let engine = self.see(who);
                self.said.push(Said {
                    text,
                    author: who,
                    when: self.when,
                    audience: engine.roster().unwrap().members().clone(),
                });
            }
            Err(e) => assert!(is_refusal(&e), "{e}"),
        }
    }

    fn act(&mut self, action: Action) {
        self.when += 1;
        match action {
            Action::Say(p) => self.say(self.person(p)),
            Action::Meet(p, q, trouble) => {
                let (p, q) = (self.person(p), self.person(q));
                if p != q {
                    self.pass(p, q, Some(&trouble));
                    self.pass(q, p, Some(&trouble));
                }
            }
            Action::Settle => self.settle(),
            Action::Invite(p) => self.invite(self.person(p)),
            Action::Remove(p, q) => {
                let (p, id) = (self.person(p), self.see(self.person(q)).me());
                if let Err(e) = self.at(p).remove(id) {
                    assert!(is_refusal(&e), "{e}");
                }
            }
            Action::SetAdmins(who) => {
                let mut admins = Vec::new();
                for p in who {
                    let id = self.see(self.person(p)).me();
                    if !admins.contains(&id) {
                        admins.push(id);
                    }
                }
                if let Err(e) = self.at(0).set_admins(admins) {
                    assert!(is_refusal(&e), "{e}");
                }
            }
            Action::Repair(p) => {
                let p = self.person(p);
                if let Err(e) = self.at(p).repair() {
                    assert!(is_refusal(&e), "{e}");
                }
            }
            Action::Restart(p) => {
                let p = self.person(p);
                self.people[p].engine = None;
                self.open(p);
            }
            Action::Wait(hours) => {
                self.clock = (self.clock + u64::from(hours) * HOUR).min(LONGEST);
                for p in 0..self.people.len() {
                    self.set_clock(p);
                }
            }
            Action::BackUp(p) => {
                let p = self.person(p);
                self.people[p].profile.copy("profile", "saved");
                self.people[p].backed_up = true;
            }
            Action::Restore(p) => {
                let p = self.person(p);
                if self.people[p].backed_up {
                    self.people[p].engine = None;
                    self.people[p].profile.copy("saved", "profile");
                    self.people[p].restored = true;
                    self.open(p);
                }
            }
            Action::OpenTwice(p) => {
                let profile = &self.people[self.person(p)].profile;
                profile.copy("profile", "twin");
                for folder in ["profile", "twin"] {
                    let second = profile.open_folder(folder);
                    assert!(
                        matches!(second, Err(Error::Store(StoreError::InUse))),
                        "the {folder} opened while it was already open"
                    );
                }
            }
            Action::FullDisk(p, q) => self.full_disk(self.person(p), self.person(q)),
            Action::Panic(p) => {
                let p = self.person(p);
                let text = format!("lost in a panic at {}", self.when);
                let engine = self.at(p);
                let work = std::panic::AssertUnwindSafe(|| engine.panic_after_sending(&text));
                if std::panic::catch_unwind(work).is_err() {
                    self.at(p).recover().unwrap();
                }
            }
            Action::Corrupt(p, q, n, x) => self.corrupt(self.person(p), self.person(q), n, x),
            Action::Forge(p, n) => self.forge(self.person(p), n),
        }
        self.look();
    }

    fn full_disk(&mut self, p: usize, q: usize) {
        let have = self.see(p).step_ids().unwrap();
        let (steps, had) = (self.see(q).steps_missing_from(&have).unwrap(), have.len());
        self.at(p).take_outbox();
        // Nobody can save while someone else is part-way through reading.
        let reader = tetherless_store::open(&self.people[p].profile.path(), None).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let count = "SELECT count(*) FROM posts";
        reader.query_row(count, [], |_| Ok(())).unwrap();
        let (messages, me) = (self.see(p).messages().unwrap(), self.see(p).me());
        for item in steps {
            if self.see(q).may_send(me, &item) {
                self.note_step(&item);
                let _ = self.at(p).receive(item);
            }
        }
        let text = format!("lost on a full disk at {}", self.when);
        assert!(self.at(p).send(&text).is_err());
        drop(reader);
        assert_eq!(self.see(p).messages().unwrap(), messages);
        assert_eq!(self.see(p).step_ids().unwrap().len(), had);
        assert!(self.at(p).take_outbox().is_empty(), "sent but not saved");
        self.at(p).take_events();
    }

    fn corrupt(&mut self, p: usize, q: usize, n: u16, x: u8) {
        let mut items = self.see(p).posts_missing_from(&BTreeSet::new()).unwrap();
        items.extend(self.see(p).steps_missing_from(&BTreeSet::new()).unwrap());
        let mut item = items.swap_remove(n as usize % items.len());
        let bytes = match &mut item {
            Item::Post { body, .. } => body,
            Item::Step { signed, payload } if n.is_multiple_of(2) => {
                payload.as_mut().unwrap_or(signed)
            }
            Item::Step { signed, .. } => signed,
            Item::Rejoin(request) => &mut request.key_package,
        };
        let at = n as usize * 31 % bytes.len();
        bytes[at] ^= x;
        if let Ok(Some(PostId(id))) = self.at(q).receive(item) {
            self.fake.insert(id);
        }
    }

    fn forge(&mut self, p: usize, n: u8) {
        let old: Vec<_> = self.power.iter().filter(|(who, _)| *who == p).collect();
        if old.is_empty() {
            return;
        }
        let (_, parent) = *old[n as usize % old.len()];
        // Nonsense that is the right shape: an empty commit and no welcome.
        let payload = vec![0, 0];
        let header = Header::child(parent, self.see(p).me(), vec![], Payload::hash(&payload));
        let signed = self.see(p).identity().sign_header(header).unwrap();
        self.fake.insert(signed.header.id().0);
        for q in 0..self.people.len() {
            let engine = self.at(q);
            let powerless = engine
                .roster()
                .is_none_or(|r| r.rank(signed.header.author) == Rank::NONE);
            let had = engine.step_ids().unwrap().len();
            if powerless {
                let _ = engine.receive(Item::Step {
                    signed: signed.encode(),
                    payload: Some(payload.clone()),
                });
                let has = engine.step_ids().unwrap().len();
                assert_eq!(has, had, "kept a step from someone without authority");
            }
        }
    }

    /// Checked after every action.
    fn look(&mut self) {
        for who in 0..self.people.len() {
            let engine = self.see(who);
            assert!(engine.keys_match_members().unwrap(), "keys match members");
            let used: Vec<_> = engine.reused_keys.difference(&self.fake).collect();
            assert!(used.is_empty(), "a key was used twice");
            let texts: Vec<_> = engine.messages().unwrap();
            let once: BTreeSet<_> = texts.iter().map(|m| &m.text).collect();
            assert_eq!(once.len(), texts.len(), "a message was shown twice");
            for text in once {
                assert!(!text.starts_with("lost"), "{who} has a message that failed");
            }
            let (Some(roster), Some(tip)) = (engine.roster(), engine.log_tip()) else {
                continue;
            };
            let (members, rank) = (roster.members().clone(), engine.my_rank());
            for id in members {
                self.counted.insert((who, id), self.when);
            }
            if rank != Rank::NONE && self.power.last() != Some(&(who, tip)) {
                self.power.push((who, tip));
            }
        }
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.when += 1;
            let mut busy = false;
            for p in 0..self.people.len() {
                for q in 0..self.people.len() {
                    busy |= p != q && self.pass(p, q, None);
                }
            }
            self.look();
            if busy {
                continue;
            }
            let needs = |p: &usize| self.see(*p).needs_repair().unwrap();
            let mut admins: Vec<_> = (0..self.people.len()).filter(needs).collect();
            admins.sort_by_key(|p| self.see(*p).my_rank());
            match admins.first() {
                Some(p) => self.at(*p).repair().unwrap(),
                None => return,
            }
        }
        panic!("the group never settles");
    }

    fn check(&self) {
        let everyone = || (0..self.people.len()).map(|p| (p, self.see(p)));
        let (_, first) = everyone().next().unwrap();
        let (tip, roster) = (first.log_tip(), first.roster().unwrap());
        let can_repair = everyone().any(|(_, e)| e.is_current() && e.my_rank() != Rank::NONE);
        if !can_repair {
            // Fair only if an admin put back an old profile. See "Known weaknesses" in the threat
            // model. Any other admins can then be stuck on the losing side of a split.
            let excused = everyone()
                .any(|(p, e)| roster.rank(e.me()) != Rank::NONE && self.people[p].restored);
            assert!(excused, "every admin is stuck");
            return;
        }
        for (p, engine) in everyone() {
            if roster.members().contains(&engine.me()) {
                assert_eq!(engine.log_tip(), tip, "{p} disagrees about the group");
                assert!(engine.is_current(), "{p} is a member but cannot chat");
            }
        }
        for said in &self.said {
            let kept = self.see(said.author).messages().unwrap();
            // Someone who put back an old profile may have lost their own messages with it.
            let author_can_help = roster.members().contains(&self.see(said.author).me())
                && kept.iter().any(|m| m.text == said.text);
            for (p, engine) in everyone() {
                let me = engine.me();
                let has = engine
                    .messages()
                    .unwrap()
                    .iter()
                    .any(|m| m.text == said.text);
                let entitled = said.audience.contains(&me);
                if entitled && author_can_help && roster.members().contains(&me) {
                    assert!(has, "{p} never got {:?}", said.text);
                }
                let counted = self.counted.get(&(said.author, me));
                if has && !entitled {
                    let later = counted.is_some_and(|when| *when >= said.when);
                    assert!(later, "{p} read {:?} while not a member", said.text);
                }
            }
        }
    }
}

fn config() -> ProptestConfig {
    let mut config = ProptestConfig {
        max_shrink_iters: 200,
        ..ProptestConfig::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = 16;
    }
    config
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn the_rules_hold_whatever_happens(actions in actions()) {
        let mut world = World::new();
        for action in actions {
            world.act(action);
        }
        world.settle();
        world.check();
    }
}
