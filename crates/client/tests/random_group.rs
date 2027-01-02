//! Random things happen to a small community, then rules that must always hold are checked.
//!
//! Other tests check situations somebody thought of. This one looks for the rest. Real engines
//! are used without a network. A failure prints the shortest list of actions that causes it, and
//! saves its seed beside this file so it is tried again every time.
//!
//! `PROPTEST_CASES` sets how many communities to try.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        LazyLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Instant,
};

use common::Profile;
use proptest::prelude::*;
use tetherless_client::{
    Answered, Engine, Error, ForMe, Item, Message, Stopped, picture, show::mention,
};
use tetherless_core::{Change, ChannelId, Header, HeaderId, MemberId, Rank, SignedHeader, Step};
use tetherless_crypto::Payload;
use tetherless_store::Error as StoreError;

const HOUR: u64 = 60 * 60;

/// A picture for each person. Nobody has to look at them, so any will do.
static FACES: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let icon = include_bytes!("../../../apps/desktop/src-tauri/icons/icon.png");
    let preview = picture::open(icon).unwrap();
    let part = |x| picture::Part { x, y: 0, side: 300 };
    let face = |who: u32| picture::make(&preview, part(who * 8)).unwrap();
    (0..8u32).map(face).collect()
});
const MOST_PEOPLE: usize = 6;
/// Messages expire after 7 days, which is a fair way to lose one. Stay well inside that.
const LONGEST: u64 = 4 * 24 * HOUR;

/// How often each check really compared something, and how often it was excused.
static KEYS_COMPARED: AtomicUsize = AtomicUsize::new(0);
static DELIVERIES_CHECKED: AtomicUsize = AtomicUsize::new(0);
static DELIVERIES_EXCUSED: AtomicUsize = AtomicUsize::new(0);
static INVITED_BACK: AtomicUsize = AtomicUsize::new(0);
static KEPT_CANCELLED: AtomicUsize = AtomicUsize::new(0);
static KEPT_WORKING: AtomicUsize = AtomicUsize::new(0);
static NEW_COMPARED: AtomicUsize = AtomicUsize::new(0);
static SOME_BELOW: AtomicUsize = AtomicUsize::new(0);
static READ_OLDER: AtomicUsize = AtomicUsize::new(0);
static OVERRIDDEN: AtomicUsize = AtomicUsize::new(0);
/// How often an altered app tried to use a request again.
static USED_AGAIN: AtomicUsize = AtomicUsize::new(0);
/// How often a step that nobody can use stopped someone.
static STUCK: AtomicUsize = AtomicUsize::new(0);
static NEVER_TOLD: AtomicUsize = AtomicUsize::new(0);
/// How often someone deleted the chat after a removal, and then got back in.
static STARTED_OVER: AtomicUsize = AtomicUsize::new(0);
/// How often someone left, came back before anyone had taken them out, and did so later.
static LEFT: AtomicUsize = AtomicUsize::new(0);
static CHANGED_THEIR_MIND: AtomicUsize = AtomicUsize::new(0);
static LEFT_AND_BACK: AtomicUsize = AtomicUsize::new(0);
static ADDRESSES_KNOWN: AtomicUsize = AtomicUsize::new(0);
static ADDRESSES_HIDDEN: AtomicUsize = AtomicUsize::new(0);
/// How often a change to a channel worked, and how often a channel had been carried over a split.
static CHANNELS_CHANGED: AtomicUsize = AtomicUsize::new(0);
static CHANNELS_KEPT: AtomicUsize = AtomicUsize::new(0);
/// How often there was something new in a channel other than the first.
static NEW_ELSEWHERE: AtomicUsize = AtomicUsize::new(0);
static MOST_LOOSE_ENDS: AtomicUsize = AtomicUsize::new(0);
/// How often someone saw an answer with the message it answers.
static ANSWERS: AtomicUsize = AtomicUsize::new(0);
/// How often someone was let in on another PC, and how often the group had already let in a later copy.
static MOVED: AtomicUsize = AtomicUsize::new(0);
static REPLACED: AtomicUsize = AtomicUsize::new(0);
/// How often a message that someone had deleted was sent to them again, and stayed gone.
static STAYED_GONE: AtomicUsize = AtomicUsize::new(0);
/// How often someone got a message that had waited until nobody carried it any more.
static WAITED: AtomicUsize = AtomicUsize::new(0);

/// What a message answers, by whom, and whom it names.
type More = (Option<(MemberId, String)>, Option<MemberId>);

/// Numbers pick people, counting round, so every action always means something.
#[derive(Clone, Debug)]
enum Action {
    /// In any of the channels.
    Say(u8),
    /// Someone's clock is wrong by this many days while they write.
    WrongClock(u8, i16),
    /// An altered app writes several messages at once, from any day, that do not say what they
    /// follow. To everyone else they look like messages that were held back.
    Strange(u8, i16, u8),
    /// Two people connect. Some items are lost or arrive in the wrong order.
    Meet(u8, u8, Trouble),
    /// Everyone connects for long enough to sort everything out.
    Settle,
    Invite(u8),
    /// Someone who was removed joins again with the same profile.
    InviteBack(u8, u8),
    /// Someone makes an invite that is not used yet.
    KeepInvite(u8),
    Remove(u8, u8),
    /// Someone leaves, and keeps the chat or not.
    Leave(u8, bool),
    /// Someone who was removed or left deletes what they have.
    Delete(u8),
    SetAdmins(Vec<u8>),
    Repair(u8),
    Restart(u8),
    /// Someone reads up to one of their messages. Then an answer about an older one comes late.
    Read(u8, u8),
    /// Time passes for everyone.
    Wait(u8),
    BackUp(u8),
    /// Puts back the profile folder saved by `BackUp`.
    Restore(u8),
    /// Saves a backup, as the app does.
    SaveBackup(u8),
    /// Loses their PC, and restores that backup on another one.
    NewPc(u8),
    OpenTwice(u8),
    /// The disk refuses to save while something arrives and a message is written.
    FullDisk(u8, u8),
    /// The same, but it fails in the middle of a change instead of at the end.
    NoSpace(u8, u8, u8),
    /// The app crashes just after taking in what someone sent and writing a message.
    Panic(u8, u8),
    /// Someone passes on a message or step they have changed.
    Corrupt(u8, u8, u16, u8),
    /// Someone who used to be an admin signs a step dated from when they were.
    Forge(u8, u8),
    /// An admin gives someone a step that no app here understands, on top of any that they had
    /// authority at. A newer app could do that, and so could an altered one.
    Newer(u8, u8, u8),
    /// An admin with an altered app gives someone a step that nobody can use, from any time they had
    /// authority. It can win over an honest one that everyone has already followed.
    Unusable(u8, u8, u8),
    /// An altered app adds someone back who did not ask, or whose request was used already.
    AddBackUnasked(u8, u8),
    /// Someone makes, renames, deletes or brings back a channel.
    Channel(u8, u8, Make),
    /// Someone's app sends their messages again that nobody can get otherwise.
    SendWaiting(u8),
}

#[derive(Clone, Copy, Debug)]
enum Make {
    New,
    Rename,
    Delete,
    Restore,
}

#[derive(Clone, Debug)]
struct Trouble {
    lose_one_in: u8,
    shuffle: bool,
    seed: u64,
}

const CALM: Trouble = Trouble {
    lose_one_in: 0,
    shuffle: false,
    seed: 0,
};

fn trouble() -> impl Strategy<Value = Trouble> {
    (prop_oneof![Just(0u8), 2u8..6], any::<bool>(), any::<u64>()).prop_map(
        |(lose_one_in, shuffle, seed)| Trouble {
            lose_one_in,
            shuffle,
            seed,
        },
    )
}

/// Around the seven days that make a date wrong, or years.
fn days() -> impl Strategy<Value = i16> {
    prop_oneof![-12i16..12, any::<i16>()]
}

fn action() -> impl Strategy<Value = Action> {
    let who = || 0u8..MOST_PEOPLE as u8;
    prop_oneof![
        8 => who().prop_map(Action::Say),
        2 => (who(), days()).prop_map(|(a, d)| Action::WrongClock(a, d)),
        1 => (who(), days(), 1u8..11).prop_map(|(a, d, n)| Action::Strange(a, d, n)),
        10 => (who(), who(), trouble()).prop_map(|(a, b, t)| Action::Meet(a, b, t)),
        2 => Just(Action::Settle),
        2 => who().prop_map(Action::Invite),
        3 => who().prop_map(Action::Delete),
        2 => (who(), who()).prop_map(|(a, b)| Action::InviteBack(a, b)),
        2 => (who(), who()).prop_map(|(a, b)| Action::Remove(a, b)),
        2 => (who(), any::<bool>()).prop_map(|(a, keep)| Action::Leave(a, keep)),
        2 => who().prop_map(Action::KeepInvite),
        2 => prop::collection::vec(who(), 0..3).prop_map(Action::SetAdmins),
        3 => who().prop_map(Action::Repair),
        2 => who().prop_map(Action::Restart),
        4 => (who(), any::<u8>()).prop_map(|(a, n)| Action::Read(a, n)),
        1 => (1u8..24).prop_map(Action::Wait),
        3 => who().prop_map(Action::BackUp),
        3 => who().prop_map(Action::Restore),
        3 => who().prop_map(Action::SaveBackup),
        3 => who().prop_map(Action::NewPc),
        1 => who().prop_map(Action::OpenTwice),
        2 => (who(), who()).prop_map(|(a, b)| Action::FullDisk(a, b)),
        2 => (who(), who(), 0u8..12).prop_map(|(a, b, n)| Action::NoSpace(a, b, n)),
        2 => (who(), who()).prop_map(|(a, b)| Action::Panic(a, b)),
        2 => (who(), who(), any::<u16>(), 1u8..).prop_map(|(a, b, n, x)| Action::Corrupt(a, b, n, x)),
        2 => (who(), any::<u8>()).prop_map(|(a, n)| Action::Forge(a, n)),
        2 => (who(), who(), any::<u8>()).prop_map(|(a, b, n)| Action::Newer(a, b, n)),
        1 => (who(), who(), any::<u8>()).prop_map(|(a, b, n)| Action::Unusable(a, b, n)),
        1 => (who(), who()).prop_map(|(a, b)| Action::AddBackUnasked(a, b)),
        5 => (who(), any::<u8>(), make()).prop_map(|(a, n, make)| Action::Channel(a, n, make)),
        3 => who().prop_map(Action::SendWaiting),
    ]
}

fn make() -> impl Strategy<Value = Make> {
    prop_oneof![
        3 => Just(Make::New),
        1 => Just(Make::Rename),
        1 => Just(Make::Delete),
        1 => Just(Make::Restore),
    ]
}

/// One person keeps putting back old profiles. Some problems need several of those in a row, which
/// is too rare when anything can happen.
fn careless() -> impl Strategy<Value = Vec<Action>> {
    let calm = Trouble {
        lose_one_in: 0,
        shuffle: false,
        seed: 1,
    };
    let meet = Action::Meet(2, 0, calm);
    // Writes something, then puts back the profile from before it, and tells the owner's app.
    let becomes_old = vec![
        Action::BackUp(2),
        Action::Say(2),
        Action::Restore(2),
        meet.clone(),
    ];
    // The second copy comes too late, unless something in between changes that.
    let used_twice = vec![
        Action::SaveBackup(2),
        Action::NewPc(2),
        Action::Settle,
        Action::NewPc(2),
    ];
    let one = prop_oneof![
        2 => Just(Action::BackUp(2)),
        2 => Just(Action::Restore(2)),
        2 => Just(Action::SaveBackup(2)),
        2 => Just(Action::NewPc(2)),
        2 => Just(Action::Say(2)),
        2 => Just(meet),
        3 => Just(Action::Repair(0)),
        2 => Just(Action::Settle),
        2 => Just(Action::FullDisk(2, 0)),
        2 => (0u8..12).prop_map(|n| Action::NoSpace(2, 0, n)),
        2 => Just(Action::Panic(2, 0)),
        2 => (0u8..2).prop_map(|by| Action::AddBackUnasked(by, 2)),
        2 => action(),
    ];
    prop_oneof![
        1 => Just(becomes_old),
        1 => Just(used_twice),
        5 => one.prop_map(|a| vec![a]),
    ]
}

/// People keep being removed and invited back, which also needs several things in a row.
fn restless() -> impl Strategy<Value = Vec<Action>> {
    let one = prop_oneof![
        3 => (0u8..2, 1u8..4).prop_map(|(by, who)| Action::Remove(by, who)),
        4 => (0u8..2, any::<u8>()).prop_map(|(by, who)| Action::InviteBack(by, who)),
        2 => (0u8..4).prop_map(Action::Delete),
        2 => (1u8..4, any::<bool>()).prop_map(|(who, keep)| Action::Leave(who, keep)),
        2 => (0u8..2).prop_map(Action::KeepInvite),
        3 => (0u8..4).prop_map(Action::Say),
        2 => Just(Action::SetAdmins(vec![1])),
        1 => Just(Action::Settle),
        5 => action(),
    ];
    prop::collection::vec(one, 1..40)
}

fn actions() -> impl Strategy<Value = Vec<Action>> {
    prop_oneof![
        2 => prop::collection::vec(action(), 1..50),
        1 => prop::collection::vec(careless(), 1..25).prop_map(|parts| parts.concat()),
        1 => restless(),
    ]
}

/// What someone deleted.
#[derive(Clone, Default)]
struct Deleted {
    texts: BTreeSet<String>,
    /// The version of the group that they were back in later. They get nothing from before it.
    back: Option<HeaderId>,
}

struct Person {
    /// `None` only while being reopened.
    engine: Option<Engine>,
    profile: Profile,
    backed_up: bool,
    has_backup: bool,
    /// Another copy of their profile took its place, and they have not said that they go on here.
    replaced: bool,
    /// The number of the last message they read in each channel, now, in the saved profile and in the
    /// backup.
    read: [BTreeMap<ChannelId, i64>; 3],
    restored: bool,
    /// The same for whether they deleted the chat.
    deleted: [Option<Deleted>; 3],
    /// Put back an old profile, and has not caught up since.
    stale: bool,
    /// Someone removed them, or whoever added them lost the authority to.
    may_be_gone: bool,
    added_by: usize,
    /// Was removed or demoted at some point.
    lost_authority: bool,
    /// How wrong this person's clock is.
    skew: u64,
}

struct Said {
    text: String,
    author: usize,
    when: usize,
    /// Who was in the group, as far as the author knew.
    audience: BTreeSet<MemberId>,
    /// The version of the group it was written for.
    step: HeaderId,
}

/// An invite that nobody has used.
struct Kept {
    by: usize,
    fingerprint: [u8; 32],
    /// Which removals its maker's app had applied by then.
    removals: BTreeSet<HeaderId>,
    counted: bool,
}

struct World {
    people: Vec<Person>,
    said: Vec<Said>,
    /// By text.
    more: BTreeMap<String, More>,
    /// Channels that nobody has deleted since, and who made each.
    made: BTreeMap<ChannelId, usize>,
    kept: Vec<Kept>,
    /// How often a copy that was replaced was used all the same.
    went_on: usize,
    clock: u64,
    /// Counts actions.
    when: usize,
    /// The last time each author's app counted each person as a member.
    counted: BTreeMap<(usize, MemberId), usize>,
    /// Steps at which each person had authority.
    power: Vec<(usize, HeaderId)>,
    /// Steps that no app understands, and who was given each.
    unread: Vec<(usize, HeaderId)>,
    /// Who made which honest step on top of which.
    steps: BTreeMap<(MemberId, HeaderId), HeaderId>,
    /// Who has made a step that stops others.
    bad: BTreeSet<usize>,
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
            | Error::Removed
            | Error::Left
            | Error::OldCopy
            | Error::Stopped
            | Error::NotAdmin
            | Error::NotMember
            | Error::NeedsUpdate
            | Error::NoChannel
            | Error::Denied(_)
            | Error::Log(_)
    )
}

/// Every message someone has, also in channels that are deleted or that a split left out.
fn everything(engine: &Engine) -> Vec<Message> {
    let channels = engine.every_channel().unwrap();
    let messages = channels.into_iter().map(|c| engine.messages_in(c).unwrap());
    messages.flatten().collect()
}

impl World {
    /// An owner, an admin and a member.
    fn new() -> Self {
        let mut world = Self {
            people: Vec::new(),
            said: Vec::new(),
            more: BTreeMap::new(),
            made: BTreeMap::new(),
            kept: Vec::new(),
            went_on: 0,
            clock: 0,
            when: 0,
            counted: BTreeMap::new(),
            power: Vec::new(),
            unread: Vec::new(),
            steps: BTreeMap::new(),
            bad: BTreeSet::new(),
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
            has_backup: false,
            read: Default::default(),
            restored: false,
            replaced: false,
            deleted: Default::default(),
            stale: false,
            may_be_gone: false,
            added_by: 0,
            lost_authority: false,
            skew: [0, HOUR, 5 * HOUR][who % 3],
        });
        self.open(who);
        self.at(who).set_my_name(&format!("Person {who}")).unwrap();
        let face = FACES[who % FACES.len()].clone();
        self.at(who).set_my_picture(Some(face)).unwrap();
        who
    }

    fn open(&mut self, who: usize) {
        let engine = self.people[who].profile.open_without_waiting().unwrap();
        self.people[who].engine = Some(engine);
        self.set_clock(who);
        self.at(who).listening = true;
        self.at(who).expire().unwrap();
        let secret = self.at(who).endpoint_secret().unwrap();
        let endpoint = tetherless_net::endpoint_id(&secret);
        self.at(who)
            .set_address(endpoint, "https://relay.example/".into())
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
        self.people[new].added_by = by;
        self.people[new].may_be_gone = self.people[by].lost_authority;
        let package = self.at(new).start_join(&invite).unwrap();
        let id = self.see(new).me();
        let asked = self.see(by).check_join(id, &invite.secret, &package);
        self.at(by).admit(vec![asked.unwrap()]).unwrap();
        self.pass(by, new, None);
        assert!(self.see(new).is_current(), "a new person can chat at once");
    }

    fn invite_back(&mut self, by: usize, who: u8) {
        // Only someone the inviter knows was removed. Picking anyone would rarely find one.
        let gone = |p: &usize| {
            let (engine, id) = (self.see(by), self.see(*p).me());
            engine.was_ever_member(id) && (!engine.is_member(id) || engine.is_leaving(id))
        };
        let gone: Vec<_> = (0..self.people.len()).filter(gone).collect();
        if gone.is_empty() {
            return;
        }
        let who = gone[who as usize % gone.len()];
        let id = self.see(who).me();
        let Ok(invite) = self.at(by).create_invite() else {
            return;
        };
        // They may not know that they were removed, or have been let back in by someone else.
        let thought_so = self.see(who).is_current();
        self.people[who].replaced = false;
        let package = match self.at(who).start_join(&invite) {
            Ok(package) => package,
            Err(e) => return assert!(matches!(e, Error::AlreadyInCommunity), "{e}"),
        };
        let (left, before) = (self.see(who).has_left(), self.see(who).log_tip());
        // As soon as they are connected.
        self.at(who).come_back().unwrap();
        if self.see(by).is_member(id) {
            self.at(by).expect_back(id);
        }
        // They have to connect to use an invite, and find out what happened.
        self.pass(by, who, None);
        NEVER_TOLD.fetch_add((thought_so && !self.see(who).is_member(id)).into(), Relaxed);
        // Nobody had taken them out, so they only need new keys.
        if self.see(by).is_member(id) && left && self.see(by).is_current() {
            self.pass(by, who, None);
            self.pass(who, by, None);
            if self.see(by).my_rank() != Rank::NONE && self.at(by).repair().is_ok() {
                self.pass(by, who, None);
                let same = self.see(who).log_tip() == self.see(by).log_tip();
                let back = self.see(who).is_current() && same && self.see(who).log_tip() != before;
                CHANGED_THEIR_MIND.fetch_add(back.into(), Relaxed);
            }
            return;
        }
        // The inviter may not have heard that they were removed.
        let Ok(asked) = self.see(by).check_join(id, &invite.secret, &package) else {
            return;
        };
        match self.at(by).admit(vec![asked]) {
            Ok(()) => {
                self.people[who].added_by = by;
                self.people[who].may_be_gone |= self.people[by].lost_authority;
                self.pass(by, who, None);
                // If the inviter has not heard about a change that outranks theirs, the invite is on
                // the losing side of a split, and does not count. They may also know of a change by a
                // newer version that the inviter does not. Then they are in, but need an update.
                // On another PC than before, they also have to wait until the group says that this one counts.
                let same = self.see(who).log_tip() == self.see(by).log_tip();
                let is_in = self.see(who).is_in() || self.see(who).is_moving();
                assert!(is_in || !same, "back in the group");
                let back = self.see(who).is_current();
                INVITED_BACK.fetch_add(back.into(), Relaxed);
                LEFT_AND_BACK.fetch_add((back && left).into(), Relaxed);
            }
            Err(e) => assert!(is_refusal(&e), "{e}"),
        }
    }

    /// `to` gets what it lacks and may have, as over a real connection. True if anything was new.
    fn pass(&mut self, from: usize, to: usize, trouble: Option<&Trouble>) -> bool {
        // A copy that was replaced is not connected to anyone.
        if [from, to].iter().any(|p| self.see(*p).stopped().is_some()) {
            return false;
        }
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
                let have = self.see(to).step_ids_for(them).unwrap();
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
        new | self.pass_addresses(from, to, trouble)
    }

    fn pass_addresses(&mut self, from: usize, to: usize, trouble: Option<&Trouble>) -> bool {
        let (them, me) = (self.see(from).me(), self.see(to).me());
        // Also someone whom a split left out has to say that they leave.
        if !self.see(from).hears_of_leaving(me) || !self.see(to).hears_of_leaving(them) {
            return false;
        }
        let mut state = trouble.map_or(1, |t| t.seed);
        let lose_one_in = trouble.map_or(0, |t| t.lose_one_in);
        let shuffled = trouble.is_some_and(|t| t.shuffle);
        let mut leaves = self.see(from).leaves_missing_from(&self.see(to).leaves());
        leaves.retain(|_| lose_one_in == 0 || !next(&mut state).is_multiple_of(lose_one_in.into()));
        for item in leaves {
            assert!(self.see(from).may_send(me, &item));
            match self.at(to).receive(item) {
                Ok(_) => {}
                // The latest step they knew was lost on the way, or came before the one it builds on.
                // It is asked for again.
                Err(Error::OutOfOrder) if lose_one_in > 0 || shuffled => {}
                Err(e) => panic!("{e}"),
            }
        }
        let have = self.see(from).leaves();
        self.at(to).others_have_leaves(&have).unwrap();
        if !self.see(from).shares_with(me) || !self.see(to).shares_with(them) {
            return !self.at(to).take_outbox().is_empty();
        }
        let have = self.see(to).address_dates().unwrap();
        if have.get(&them).copied() == self.see(from).address_date().unwrap() {
            self.at(from).knows_our_address(me).unwrap();
        }
        let mut items = self.see(from).addresses_missing_from(&have).unwrap();
        let names = self.see(to).name_dates().unwrap();
        items.extend(self.see(from).names_missing_from(&names).unwrap());
        let pictures = self.see(to).picture_dates().unwrap();
        for who in self.see(from).pictures_missing_from(&pictures).unwrap() {
            items.extend(self.see(from).signed_picture(who).unwrap());
        }
        if let Some(t) = trouble.filter(|t| t.lose_one_in > 0) {
            let mut state = t.seed;
            items.retain(|_| !next(&mut state).is_multiple_of(t.lose_one_in.into()));
        }
        for item in items {
            assert!(self.see(from).may_send(me, &item));
            self.at(to).receive(item).unwrap();
        }
        !self.at(to).take_outbox().is_empty()
    }

    /// Two different steps by one person on top of the same step would use one key twice.
    fn note_step(&mut self, item: &Item) {
        let Item::Step { signed, .. } = item else {
            return;
        };
        let Some(SignedHeader { header, .. }) = SignedHeader::decode(signed) else {
            assert!(matches!(Step::read(signed), Some(Step::Later(_))));
            return;
        };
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

    /// One of the channels that someone has, a different one each time.
    fn channel(&self, who: usize) -> ChannelId {
        let channels = self.see(who).channels();
        match channels.len() {
            0 => ChannelId::GENERAL,
            n => channels[self.when % n].id,
        }
    }

    fn say(&mut self, who: usize) {
        let text = format!("{who} at {}", self.when);
        let channel = self.channel(who);
        // Some answer the last message there, and some name someone.
        let engine = self.see(who);
        let last = match self.when % 3 {
            0 => engine.messages_in(channel).unwrap().pop(),
            _ => None,
        };
        let members = engine.roster().map(|r| r.members().iter().copied());
        let members: Vec<_> = members.into_iter().flatten().collect();
        let named = match self.when % 2 {
            0 => members.get(self.when / 2 % members.len().max(1)).copied(),
            _ => None,
        };
        let text = named.map_or(text.clone(), |id| format!("{text} {}", mention(id)));
        let to = last.as_ref().map(|m| m.number);
        match self.at(who).answer(channel, &text, to, Instant::now()) {
            Ok(()) => {
                // Before it sends, the app may hear that they are not in the group after all.
                let roster = self.see(who).roster().unwrap();
                let named = named.filter(|id| roster.members().contains(id));
                let more = (last.map(|m| (m.author, m.text)), named);
                self.more.insert(text.clone(), more);
                self.remember(who, text);
            }
            Err(e) => assert!(is_refusal(&e), "{e}"),
        }
    }

    /// Everyone sees what a message answers as they have it themselves, and whom it names.
    fn check_more(&self, engine: &Engine, all: &[Message]) {
        let me = engine.me();
        for m in all {
            let (answers, named) = self.more.get(&m.text).cloned().unwrap_or_default();
            assert_eq!(m.mentions, Vec::from_iter(named));
            let have = |text: &str| all.iter().any(|other| other.text == text);
            match (&m.answers, &answers) {
                (None, None) => {}
                (Some(Answered::Missing), Some((_, text))) => assert!(!have(text)),
                (Some(Answered::Here { author, text, .. }), Some(said)) => {
                    assert_eq!((*author, text), (said.0, &said.1));
                    ANSWERS.fetch_add(1, Relaxed);
                }
                other => panic!("{other:?}"),
            }
            // Ours may have come only after the answer, if we put back an old profile.
            let to_us = answers.is_some_and(|(author, text)| author == me && have(&text));
            match m.for_me {
                _ if m.author == me => assert_eq!(m.for_me, None),
                Some(ForMe::Answers) => assert!(to_us),
                Some(ForMe::Names) => assert_eq!(named, Some(me)),
                None => assert!(named != Some(me)),
            }
        }
    }

    fn say_strangely(&mut self, who: usize, days: i16, altered: Option<u8>) {
        for n in 0..altered.unwrap_or(1) {
            let text = format!("{who} at {}, strange {n}", self.when);
            let sent = self
                .see(who)
                .now()
                .saturating_add_signed(i64::from(days) * 24 * 3600);
            let channel = self.channel(who);
            match self
                .at(who)
                .send_strange(channel, &text, sent, altered.is_some())
            {
                Ok(()) => self.remember(who, text),
                Err(e) => assert!(is_refusal(&e), "{e}"),
            }
        }
        let loose = self.see(who).loose_ends().unwrap();
        MOST_LOOSE_ENDS.fetch_max(loose, Relaxed);
    }

    fn remember(&mut self, who: usize, text: String) {
        let engine = self.see(who);
        let audience = engine.roster().unwrap().members().clone();
        let step = engine.log_tip().unwrap();
        self.said.push(Said {
            text,
            author: who,
            when: self.when,
            audience,
            step,
        });
    }

    fn act(&mut self, action: Action) {
        self.when += 1;
        match action {
            Action::Say(p) => self.say(self.person(p)),
            Action::WrongClock(p, days) => self.say_strangely(self.person(p), days, None),
            Action::Strange(p, days, n) => self.say_strangely(self.person(p), days, Some(n)),
            Action::Meet(p, q, trouble) => {
                let (p, q) = (self.person(p), self.person(q));
                if p != q {
                    self.pass(p, q, Some(&trouble));
                    self.pass(q, p, Some(&trouble));
                }
            }
            Action::Settle => self.settle(),
            Action::Invite(p) => self.invite(self.person(p)),
            Action::InviteBack(p, q) => self.invite_back(self.person(p), q),
            Action::KeepInvite(p) => {
                let by = self.person(p);
                match self.at(by).create_invite() {
                    Ok(invite) => {
                        let removals = self.removals(by);
                        self.kept.push(Kept {
                            by,
                            fingerprint: invite.secret.fingerprint(),
                            removals,
                            counted: false,
                        });
                    }
                    Err(e) => assert!(is_refusal(&e), "{e}"),
                }
            }
            Action::Remove(p, q) => {
                let (p, q) = (self.person(p), self.person(q));
                let id = self.see(q).me();
                let is_admin = |e: &Engine| e.roster().is_some_and(|r| r.admins().contains(&id));
                let admin = is_admin(self.see(p));
                match self.at(p).remove(id) {
                    Ok(()) => {
                        assert!(p == 0 || !admin, "an admin removed another");
                        self.people[q].may_be_gone = true;
                        self.lose_authority(q);
                    }
                    Err(e) => assert!(is_refusal(&e), "{e}"),
                }
            }
            Action::Delete(p) => {
                // Hardly anyone was removed, so take the next one who was.
                let gone = (0..self.people.len()).map(|n| self.person(p.wrapping_add(n as u8)));
                let gone = gone.collect::<Vec<_>>().into_iter();
                let out = |w: &Self, p: usize| w.see(p).is_removed() || w.see(p).has_left();
                let mut gone = gone.filter(|p| out(self, *p));
                if let Some(p) = gone.next() {
                    let texts = everything(self.see(p));
                    let result = match self.see(p).has_left() {
                        true => self.at(p).delete_kept_chat(),
                        false => self.at(p).delete_group(),
                    };
                    self.at(p).take_events();
                    match result {
                        Ok(()) => self.note_deleted(p, texts),
                        // Their removal could not be saved, and undoing that had failed too. So it
                        // first finds out that it does not know of one yet, and keeps the chat.
                        Err(Error::Behind) => assert!(!out(self, p), "it should be deleted"),
                        Err(e) => panic!("{e}"),
                    }
                }
            }
            Action::Leave(p, keep) => {
                let p = self.person(p);
                let (texts, had) = (everything(self.see(p)), self.see(p).has_left());
                match self.at(p).leave(keep) {
                    Ok(()) if had => {}
                    Ok(()) => {
                        LEFT.fetch_add(1, Relaxed);
                        self.people[p].may_be_gone = true;
                        self.lose_authority(p);
                        if !keep {
                            self.note_deleted(p, texts);
                        }
                    }
                    Err(Error::OwnerStays) => assert_eq!(p, 0),
                    Err(e) => assert!(is_refusal(&e), "{e}"),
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
                match self.at(0).set_admins(admins.clone()) {
                    Ok(()) => {
                        for p in 1..self.people.len() {
                            if !admins.contains(&self.see(p).me()) {
                                self.lose_authority(p);
                            }
                        }
                    }
                    Err(e) => assert!(is_refusal(&e), "{e}"),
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
            Action::Read(p, n) => {
                let p = self.person(p);
                let channel = self.channel(p);
                let mut numbers = self.see(p).messages_in(channel).unwrap();
                numbers.sort_by_key(|m| m.number);
                if !numbers.is_empty() {
                    let n = n as usize % numbers.len();
                    for last in [numbers[n].number, numbers[n / 2].number] {
                        self.at(p).read_up_to(channel, last).unwrap();
                        let read = self.people[p].read[0].entry(channel).or_default();
                        READ_OLDER.fetch_add((last < *read).into(), Relaxed);
                        *read = last.max(*read);
                    }
                }
            }
            Action::Wait(hours) => {
                self.clock = (self.clock + u64::from(hours) * HOUR).min(LONGEST);
                for p in 0..self.people.len() {
                    self.set_clock(p);
                }
            }
            Action::SendWaiting(p) => self.send_waiting(self.person(p)),
            Action::BackUp(p) => {
                let p = self.person(p);
                self.people[p].profile.copy("profile", "saved");
                self.people[p].backed_up = true;
                self.people[p].read[1] = self.people[p].read[0].clone();
                self.people[p].deleted[1] = self.people[p].deleted[0].clone();
            }
            Action::Restore(p) => {
                let p = self.person(p);
                if self.people[p].backed_up {
                    self.people[p].engine = None;
                    self.people[p].profile.copy("saved", "profile");
                    self.people[p].restored = true;
                    self.people[p].replaced = false;
                    self.people[p].read[0] = self.people[p].read[1].clone();
                    self.people[p].deleted[0] = self.people[p].deleted[1].clone();
                    self.people[p].stale = true;
                    self.open(p);
                }
            }
            Action::SaveBackup(p) => {
                let p = self.person(p);
                let to = self.people[p].profile.folder("backup");
                match self.at(p).save_backup(&to, "correct horse") {
                    Ok(()) => {
                        let person = &mut self.people[p];
                        person.has_backup = true;
                        person.read[2] = person.read[0].clone();
                        person.deleted[2] = person.deleted[0].clone();
                    }
                    Err(e) => assert!(is_refusal(&e), "{e}"),
                }
            }
            Action::NewPc(p) => {
                let p = self.person(p);
                let person = &mut self.people[p];
                if person.has_backup {
                    person.engine = None;
                    person.profile.restore_on_new_pc("backup", "correct horse");
                    // An owner whom the group stops cannot always go on, so they use each only once.
                    person.has_backup = p != 0;
                    // That was on the old PC.
                    person.backed_up = false;
                    person.restored = true;
                    person.replaced = false;
                    person.read[0] = person.read[2].clone();
                    person.deleted[0] = person.deleted[2].clone();
                    person.stale = true;
                    self.open(p);
                    assert!(self.see(p).is_moving() && self.see(p).is_old_copy());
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
            Action::NoSpace(p, q, n) => self.no_space(self.person(p), self.person(q), n),
            Action::Panic(p, q) => {
                let (p, q) = (self.person(p), self.person(q));
                let text = format!("lost in a panic at {}", self.when);
                let items = self.waiting(q, p);
                let was_old = self.see(p).is_old_copy();
                let engine = self.at(p);
                let work = std::panic::AssertUnwindSafe(|| {
                    engine.panic_after(|engine| {
                        for item in items {
                            let _ = engine.receive(item);
                        }
                        let _ = engine.send(&text);
                    });
                });
                assert!(std::panic::catch_unwind(work).is_err());
                self.at(p).recover().unwrap();
                assert_eq!(self.see(p).is_old_copy(), was_old, "nothing was saved");
            }
            Action::Corrupt(p, q, n, x) => self.corrupt(self.person(p), self.person(q), n, x),
            Action::Forge(p, n) => self.forge(self.person(p), n),
            Action::Newer(p, q, n) => self.newer(self.person(p), self.person(q), n),
            Action::Unusable(p, q, n) => self.unusable(self.person(p), self.person(q), n),
            Action::AddBackUnasked(p, q) => self.add_back(self.person(p), self.person(q)),
            Action::Channel(p, n, make) => self.change_channel(self.person(p), n, make),
        }
        self.look();
    }

    /// Someone has just deleted the chat, which was this.
    fn note_deleted(&mut self, p: usize, texts: Vec<Message>) {
        assert!(everything(self.see(p)).is_empty());
        let mut texts: BTreeSet<_> = texts.into_iter().map(|m| m.text).collect();
        self.people[p].read[0].retain(|c, _| *c == ChannelId::GENERAL);
        let before = self.people[p].deleted[0].take().unwrap_or_default();
        texts.extend(before.texts);
        self.people[p].deleted[0] = Some(Deleted { texts, back: None });
    }

    fn change_channel(&mut self, p: usize, n: u8, make: Make) {
        let name = format!("channel {}", self.when);
        let live: Vec<_> = self.see(p).channels().iter().map(|c| c.id).collect();
        let deleted = self.see(p).deleted_channels().unwrap();
        let pick = |all: &[ChannelId]| all.get(n as usize % all.len().max(1)).copied();
        let engine = self.at(p);
        let (id, result) = match make {
            Make::New => match engine.make_channel(&name) {
                Ok(id) => (id, Ok(())),
                Err(e) => (ChannelId::GENERAL, Err(e)),
            },
            Make::Rename => {
                let Some(id) = pick(&live) else { return };
                (id, engine.rename_channel(id, &name))
            }
            Make::Delete => {
                let Some(id) = pick(live.get(1..).unwrap_or_default()) else {
                    return;
                };
                (id, engine.delete_channel(id))
            }
            Make::Restore => {
                let deleted: Vec<_> = deleted.iter().map(|c| c.id).collect();
                let Some(id) = pick(&deleted) else { return };
                (id, engine.restore_channel(id))
            }
        };
        if let Err(e) = result {
            return assert!(is_refusal(&e), "{e}");
        }
        CHANNELS_CHANGED.fetch_add(1, Relaxed);
        match make {
            Make::New => {
                self.made.insert(id, p);
            }
            // Which of two changes at once counts depends on who made them.
            Make::Delete => {
                self.made.remove(&id);
            }
            Make::Rename | Make::Restore => {}
        }
    }

    /// People they add without others knowing do not count from now on.
    fn lose_authority(&mut self, who: usize) {
        self.people[who].lost_authority = true;
        for p in &mut self.people {
            p.may_be_gone |= p.added_by == who;
        }
    }

    /// Everything `from` would send `to`.
    fn waiting(&self, from: usize, to: usize) -> Vec<Item> {
        let (from, to) = (self.see(from), self.see(to));
        let mut items = from.steps_missing_from(&to.step_ids().unwrap()).unwrap();
        if to.may_post(from.me()) {
            items.extend(from.posts_missing_from(&to.post_ids().unwrap()).unwrap());
        }
        items.retain(|item| from.may_send(to.me(), item));
        items
    }

    /// Small changes may still fit, so anything can work or fail. Undoing sometimes fails too.
    fn no_space(&mut self, p: usize, q: usize, pages: u8) {
        let items = self.waiting(q, p);
        self.see(p).limit_space(Some(pages.into())).unwrap();
        self.at(p).undo_fails = pages.is_multiple_of(3);
        for item in items {
            self.note_step(&item);
            match self.at(p).receive(item) {
                Ok(_) | Err(Error::OutOfOrder) => {}
                Err(e) => assert!(e.is_storage(), "{e}"),
            }
        }
        let text = format!("{p} short of space at {}", self.when);
        match self.at(p).send(&text) {
            Ok(()) => self.remember(p, text),
            Err(e) => assert!(e.is_storage() || is_refusal(&e), "{e}"),
        }
        self.at(p).undo_fails = false;
        self.see(p).limit_space(None).unwrap();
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
        let was_old = self.see(p).is_old_copy();
        for item in steps {
            if self.see(q).may_send(me, &item) {
                self.note_step(&item);
                let _ = self.at(p).receive(item);
            }
        }
        let text = format!("lost on a full disk at {}", self.when);
        assert!(self.at(p).send(&text).is_err());
        drop(reader);
        assert_eq!(self.see(p).is_old_copy(), was_old, "nothing was saved");
        assert_eq!(self.see(p).messages().unwrap(), messages);
        assert_eq!(self.see(p).step_ids().unwrap().len(), had);
        assert!(self.at(p).take_outbox().is_empty(), "sent but not saved");
        self.at(p).take_events();
    }

    fn corrupt(&mut self, p: usize, q: usize, n: u16, x: u8) {
        let mut items = self.see(p).posts_missing_from(&BTreeSet::new()).unwrap();
        items.extend(self.see(p).steps_missing_from(&BTreeSet::new()).unwrap());
        // They may have deleted everything.
        if items.is_empty() {
            return;
        }
        let mut item = items.swap_remove(n as usize % items.len());
        let bytes = match &mut item {
            Item::Post { body, .. } => body,
            Item::Step { signed, payload } if n.is_multiple_of(2) => {
                payload.as_mut().unwrap_or(signed)
            }
            Item::Step { signed, .. } => signed,
            Item::Rejoin(request) | Item::Move(request, _) => &mut request.key_package,
            Item::Address(_) | Item::Name(_) | Item::Leave(_) | Item::Picture(_) => {
                unreachable!("not in either list")
            }
        };
        let at = n as usize * 31 % bytes.len();
        bytes[at] ^= x;
        self.fake.extend(item.post_id().map(|id| id.0));
        let _ = self.at(q).receive(item);
    }

    fn newer(&mut self, p: usize, to: usize, n: u8) {
        let old: Vec<_> = self.power.iter().filter(|(who, _)| *who == p).collect();
        // The owner's would count for good.
        if old.is_empty() || p == 0 || p == to {
            return;
        }
        let (_, mut parent) = *old[n as usize % old.len()];
        // Sometimes builds on an earlier one, by anyone.
        let known = self.unread.iter().rev().find(|(who, _)| *who == to);
        if n % 2 == 1
            && let Some((_, last)) = known
        {
            parent = *last;
        }
        let payload = vec![0, 0, n];
        let header = Header::child(parent, self.see(p).me(), vec![], Payload::hash(&payload));
        let signed = self.see(p).identity().sign_header(header.newer()).unwrap();
        self.unread.push((to, signed.header.id()));
        self.bad.insert(p);
        let engine = self.at(to);
        engine.take_outbox();
        let could = engine.is_current();
        match engine.receive(Item::Step {
            signed: signed.encode(),
            payload: Some(payload),
        }) {
            Ok(None) | Err(Error::OutOfOrder) => {}
            other => panic!("{other:?}"),
        }
        let stopped = engine.cannot_follow().is_some();
        assert!(!could || engine.is_current() != stopped);
        engine.take_events();
    }

    fn unusable(&mut self, p: usize, to: usize, n: u8) {
        let old: Vec<_> = self.power.iter().filter(|(who, _)| *who == p).collect();
        // Nobody could undo the owner's.
        if old.is_empty() || p == 0 || p == to {
            return;
        }
        // Often the latest, as older ones rarely count.
        let at = if n % 2 == 1 {
            old.len() - 1
        } else {
            n as usize % old.len()
        };
        let (_, mut parent) = *old[at];
        // Or on an honest step by anyone, which may then win after all.
        if n.is_multiple_of(3) && !self.steps.is_empty() {
            parent = *self
                .steps
                .values()
                .nth(n as usize % self.steps.len())
                .unwrap();
        }
        self.bad.insert(p);
        let payload = vec![0, 0];
        let header = Header::child(parent, self.see(p).me(), vec![], Payload::hash(&payload));
        let signed = self.see(p).identity().sign_header(header).unwrap();
        self.fake.insert(signed.header.id().0);
        let engine = self.at(to);
        engine.take_outbox();
        let could = engine.is_current();
        let _ = engine.receive(Item::Step {
            signed: signed.encode(),
            payload: Some(payload),
        });
        STUCK.fetch_add((could && !engine.is_current()).into(), Relaxed);
        engine.take_events();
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
            // First finishes undoing a change that it could not save.
            engine.take_outbox();
            let powerless = engine
                .roster()
                .is_none_or(|r| r.rank(signed.header.author) == Rank::NONE);
            let had = engine.step_ids().unwrap().len();
            let state = |e: &Engine| (e.log_tip(), e.roster().cloned(), e.needs_repair().unwrap());
            let before = state(engine);
            if powerless {
                let _ = engine.receive(Item::Step {
                    signed: signed.encode(),
                    payload: Some(payload.clone()),
                });
                let has = engine.step_ids().unwrap().len();
                let after = state(engine);
                assert_eq!(
                    after, before,
                    "a step from someone without authority counted"
                );
                let may_keep = before.0.is_some() && has == had + 1;
                assert!(has == had || may_keep, "kept a step without a group");
            }
        }
    }

    fn add_back(&mut self, p: usize, victim: usize) {
        let (engine, id) = (self.see(p), self.see(victim).me());
        let Some(tip) = engine.log_tip().filter(|_| p != victim) else {
            return;
        };
        let history = self.history(p);
        let mut changes = history.iter().flat_map(|h| &h.changes);
        let used = changes.find(|c| c.added_back() == Some(id)).cloned();
        USED_AGAIN.fetch_add(used.is_some().into(), Relaxed);
        let change = used.unwrap_or_else(|| {
            let mut forged = engine.identity().sign_rejoin(tip, vec![1]).unwrap();
            forged.request.public_key = self.see(victim).identity().public_key().to_vec();
            Change::AddBack(forged.request)
        });
        let payload = vec![0, 0];
        let header = Header::child(tip, engine.me(), vec![change], Payload::hash(&payload));
        let signed = engine.identity().sign_header(header).unwrap();
        for q in 0..self.people.len() {
            let engine = self.at(q);
            // First finishes undoing a change that it could not save.
            engine.take_outbox();
            let current = engine.is_current();
            let _ = engine.receive(Item::Step {
                signed: signed.encode(),
                payload: Some(payload.clone()),
            });
            let kept = engine.step_ids().unwrap().contains(&signed.header.id());
            assert!(!kept, "someone was added back without asking");
            assert_eq!(engine.is_current(), current);
        }
    }

    /// The version of the group that someone's app is on, latest first.
    fn history(&self, who: usize) -> Vec<Header> {
        let engine = self.see(who);
        let steps = engine.steps_missing_from(&BTreeSet::new()).unwrap();
        let headers = steps.iter().filter_map(|item| match item {
            Item::Step { signed, .. } => SignedHeader::decode(signed).map(|s| s.header),
            _ => None,
        });
        let mut headers: BTreeMap<_, _> = headers.map(|h| (h.id(), h)).collect();
        let mut history = Vec::new();
        let mut at = engine.log_tip();
        while let Some(header) = at.and_then(|id| headers.remove(&id)) {
            at = header.parent;
            history.push(header);
        }
        history
    }

    fn removals(&self, who: usize) -> BTreeSet<HeaderId> {
        let removes = |c: &Change| matches!(c, Change::Remove(_));
        let history = self.history(who).into_iter();
        let removals = history.filter(|h| h.changes.iter().any(removes));
        removals.map(|h| h.id()).collect()
    }

    /// A copy that was replaced must never ask to take over again, unless its person wants that. The
    /// group may still go back to it, if the version that let the other one in loses.
    fn check_replaced(&mut self) {
        for p in 0..self.people.len() {
            let engine = self.see(p);
            let (stopped, moving) = (engine.stopped().is_some(), engine.is_moving());
            assert!(
                !self.people[p].replaced || !moving || !engine.is_member(engine.me()),
                "{p} takes over without being asked"
            );
            // If the step that says so could not be saved, and undoing that failed too, the app finds out
            // that it does not know of it yet, and hears it again later.
            let saved = engine.step_ids().unwrap();
            let is_saved = engine.log_tip().is_none_or(|tip| saved.contains(&tip));
            self.people[p].replaced |= stopped && is_saved;
        }
    }

    /// Whoever was removed may have an invite from before it. Only an app that is in step with the
    /// group can let anyone in, so only there it matters.
    fn check_kept(&mut self) {
        for n in 0..self.kept.len() {
            let kept = &self.kept[n];
            let engine = self.see(kept.by);
            if !engine.is_current() {
                continue;
            }
            let works = engine.invite_is_valid(&kept.fingerprint).unwrap();
            let since = !self.removals(kept.by).is_subset(&kept.removals);
            assert!(!(works && since), "an invite outlived a removal");
            KEPT_WORKING.fetch_add(works.into(), Relaxed);
            if since && !kept.counted {
                KEPT_CANCELLED.fetch_add(1, Relaxed);
                self.kept[n].counted = true;
            }
        }
    }

    /// Checked after every action.
    fn look(&mut self) {
        self.check_kept();
        self.check_replaced();
        // What each set of messages looked like to the first person who had exactly those.
        let mut orders = BTreeMap::new();
        for who in 0..self.people.len() {
            let engine = self.see(who);
            assert!(engine.keys_match_members().unwrap(), "keys match members");
            if engine.is_current() {
                KEYS_COMPARED.fetch_add(1, Relaxed);
            }
            if engine.is_old_copy() {
                assert!(
                    self.people[who].restored,
                    "{who} never put back an old profile"
                );
            }
            let caught_up = engine.is_current();
            let tip = engine.log_tip().filter(|_| caught_up);
            self.people[who].stale &= !caught_up;
            if let Some(deleted) = &mut self.people[who].deleted[0]
                && deleted.back.is_none()
                && tip.is_some()
            {
                deleted.back = tip;
                STARTED_OVER.fetch_add(1, Relaxed);
            }
            let engine = self.see(who);
            let used: Vec<_> = engine.reused_keys.difference(&self.fake).collect();
            assert!(used.is_empty(), "a key was used twice");
            for channel in engine.every_channel().unwrap() {
                let texts = engine.messages_in(channel).unwrap();
                let read = self.people[who].read[0].get(&channel).copied().unwrap_or(0);
                let unread = texts
                    .iter()
                    .filter(|m| m.number > read && m.author != engine.me() && !m.late);
                let unread: Vec<_> = unread.map(|m| m.number).collect();
                let news = engine.news(channel, None).unwrap();
                let told = news.map(|n| (n.first, n.last));
                let expected = unread.iter().max().map(|last| (unread[0], *last));
                assert_eq!(told, expected, "{who} is told the wrong ones are new");
                let count = engine.count_news(channel).unwrap();
                assert_eq!(count, news.map(|n| (n.last, n.count)), "{who} counts them");
                NEW_COMPARED.fetch_add(told.is_some().into(), Relaxed);
                let first = channel == ChannelId::GENERAL;
                NEW_ELSEWHERE.fetch_add((told.is_some() && !first).into(), Relaxed);
                // Below a message in the middle, as when they have scrolled up.
                if let Some(m) = texts.get(texts.len() / 2) {
                    let below = texts[texts.len() / 2 + 1..].iter();
                    let below = below.filter(|m| unread.contains(&m.number)).count() as u64;
                    let news = engine.news(channel, Some(m.number)).unwrap();
                    assert_eq!(news.map_or(0, |n| n.below), below, "{who} has more below");
                    SOME_BELOW
                        .fetch_add((below > 0 && below < unread.len() as u64).into(), Relaxed);
                }
                let once: BTreeSet<_> = texts.iter().map(|m| &m.text).collect();
                let order: Vec<_> = texts.iter().map(|m| m.text.clone()).collect();
                let same = once.iter().map(|t| t.to_string()).collect::<Vec<_>>();
                let seen = orders
                    .entry((channel, same))
                    .or_insert_with(|| order.clone());
                assert_eq!(*seen, order, "the same messages in another order");
            }
            let texts = everything(engine);
            self.check_more(engine, &texts);
            let once: BTreeSet<_> = texts.iter().map(|m| &m.text).collect();
            assert_eq!(once.len(), texts.len(), "a message was shown twice");
            let deleted = self.people[who].deleted[0].as_ref();
            for text in once {
                let gone = deleted.is_some_and(|d| d.texts.contains(text));
                assert!(!gone, "{who} got {text:?} back after deleting it");
                assert!(!text.starts_with("lost"), "{who} has a message that failed");
            }
            let (Some(roster), Some(tip)) = (engine.roster(), engine.log_tip()) else {
                continue;
            };
            let (members, rank) = (roster.members().clone(), engine.my_rank());
            let moved = engine.is_current() && roster.moved(engine.me()).is_some();
            MOVED.fetch_add(moved.into(), Relaxed);
            for id in members {
                self.counted.insert((who, id), self.when);
            }
            if rank != Rank::NONE && self.power.last() != Some(&(who, tip)) {
                self.power.push((who, tip));
            }
        }
    }

    /// Nobody can go on after a step that no app understands or can use, until the owner does.
    fn owner_overrides(&mut self) -> bool {
        let bad: Vec<_> = self.bad.iter().map(|p| self.see(*p).me()).collect();
        let owner = self.at(0);
        let blocked = owner.held_up_by();
        // Everyone else has sorted it out by now, so one of those must be behind it. Demoting them
        // has to help.
        let guilty = blocked.iter().copied().find(|who| bad.contains(who));
        assert!(
            blocked.is_empty() || guilty.is_some(),
            "an innocent is blamed"
        );
        let Some(who) = guilty.or(owner.cannot_follow()) else {
            return false;
        };
        let admins = owner.roster().unwrap().admins().to_vec();
        // Any change by the owner may replace a step that nobody can use.
        if owner.cannot_follow().is_some() {
            let changed = owner.set_admins(admins.clone());
            assert!(changed.is_err(), "undid something without meaning to");
        }
        let others = admins.iter().copied().filter(|a| *a != who).collect();
        let done = owner.set_admins(others);
        if done.is_ok() {
            owner.set_admins(admins).unwrap();
        }
        // With an old copy of their profile, they first need an admin who can still add them back.
        let waits = !owner.is_in() || matches!(done, Err(Error::OldCopy));
        assert!(done.is_ok() || waits, "the owner is stuck: {done:?}");
        OVERRIDDEN.fetch_add(done.is_ok().into(), Relaxed);
        done.is_ok()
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
            if busy || self.go_on() || self.time_helps() {
                continue;
            }
            let needs = |p: &usize| self.see(*p).needs_repair().unwrap();
            let mut admins: Vec<_> = (0..self.people.len()).filter(needs).collect();
            admins.sort_by_key(|p| self.see(*p).my_rank());
            match admins.first() {
                Some(p) => self.at(*p).repair().unwrap(),
                None if self.owner_overrides() || self.hear_again() => {}
                None => return,
            }
        }
        panic!("the group never settles");
    }

    fn send_waiting(&mut self, who: usize) {
        if let Err(e) = self.at(who).send_waiting() {
            assert!(is_refusal(&e), "{e}");
        }
        self.at(who).take_outbox();
    }

    /// Nobody is online at the same time for so long that nobody carries any message any more. Nobody
    /// has confirmed one here, so everyone in the group gets them all when they are back.
    fn check_waiting(&mut self) {
        for _ in 0..12 {
            self.clock += 24 * HOUR;
            for p in 0..self.people.len() {
                self.set_clock(p);
                self.at(p).expire().unwrap();
            }
        }
        self.settle();
        let had: Vec<_> = (0..self.people.len())
            .map(|p| everything(self.see(p)))
            .map(|all| all.into_iter().map(|m| m.text).collect::<BTreeSet<_>>())
            .collect();
        for p in 0..self.people.len() {
            self.send_waiting(p);
        }
        self.settle();
        if !self.can_repair() {
            return;
        }
        let headers = self.headers();
        for said in &self.said {
            let author = self.see(said.author);
            let channels: BTreeSet<_> = author.channels().iter().map(|c| c.id).collect();
            let own = everything(author).into_iter().find(|m| m.text == said.text);
            let there = own.is_some_and(|m| channels.contains(&m.channel));
            let waits = headers.contains_key(&said.step) && self.waits(said, &headers);
            if !author.is_current() || !there || waits {
                continue;
            }
            for (p, had) in had.iter().enumerate() {
                if p == said.author || !self.see(p).is_current() {
                    continue;
                }
                let all = everything(self.see(p));
                let times = all.iter().filter(|m| m.text == said.text).count();
                // What they had and deleted stays gone. What they never had still comes.
                let deleted = self.people[p].deleted[0].as_ref();
                let gone = deleted.is_some_and(|d| d.texts.contains(&said.text));
                let expected = usize::from(!gone);
                assert_eq!(times, expected, "{p} has {:?} {times} times", said.text);
                WAITED.fetch_add((times > 0 && !had.contains(&said.text)).into(), Relaxed);
            }
        }
    }

    /// Everyone whose copy was replaced uses it all the same.
    fn go_on(&mut self) -> bool {
        let stopped = |p: &usize| self.see(*p).stopped().is_some();
        let Some(p) = (0..self.people.len()).find(stopped) else {
            return false;
        };
        REPLACED.fetch_add(1, Relaxed);
        self.went_on += 1;
        self.people[p].stale = true;
        self.people[p].replaced = false;
        match self.at(p).use_this_copy() {
            Ok(()) => true,
            Err(e) => panic!("{p} is stopped for good: {e}"),
        }
    }

    /// Someone deleted everything before their removal was undone. Any invite lets them hear of it.
    fn hear_again(&mut self) -> bool {
        let listed = |p: &usize| self.see(0).is_member(self.see(*p).me());
        let mut people = 0..self.people.len();
        let lost = people.find(|p| self.see(*p).roster().is_none() && listed(p));
        let (Some(p), Ok(invite)) = (lost, self.at(0).create_invite()) else {
            return false;
        };
        if self.see(p).community().is_some() {
            return false;
        }
        self.people[p].replaced = false;
        self.at(p).start_join(&invite).unwrap();
        true
    }

    /// Some things are put off for a while. Lets an hour pass if anyone is waiting for that.
    fn time_helps(&mut self) -> bool {
        self.clock += HOUR;
        let mut busy = false;
        for p in 0..self.people.len() {
            let before = self.see(p).needs_repair().unwrap();
            self.set_clock(p);
            self.at(p).catch_up().unwrap();
            busy |= !self.at(p).take_outbox().is_empty();
            busy |= self.see(p).needs_repair().unwrap() && !before;
        }
        if !busy {
            self.clock -= HOUR;
            for p in 0..self.people.len() {
                self.set_clock(p);
            }
        }
        busy
    }

    /// Whether the group still has someone who was not in it when this was written, though nobody has
    /// added them since. Then the author had seen them removed, and that removal lost.
    fn waits(&self, said: &Said, headers: &BTreeMap<HeaderId, Header>) -> bool {
        let back = |from| std::iter::successors(Some(from), |id| headers[id].parent);
        let before: BTreeSet<_> = back(said.step).collect();
        let first = self.see(0);
        let since = back(first.log_tip().unwrap()).take_while(|id| !before.contains(id));
        let added: Vec<_> = since.flat_map(|id| headers[&id].changes.clone()).collect();
        let mut now = first.roster().unwrap().members().iter();
        now.any(|m| !said.audience.contains(m) && !added.contains(&Change::Add(*m)))
    }

    /// Every step that anyone has.
    fn headers(&self) -> BTreeMap<HeaderId, Header> {
        let mut headers = BTreeMap::new();
        for engine in self.people.iter().flat_map(|p| &p.engine) {
            for item in engine.steps_missing_from(&BTreeSet::new()).unwrap() {
                if let Item::Step { signed, .. } = item {
                    let known = SignedHeader::decode(&signed);
                    headers.extend(known.map(|s| (s.header.id(), s.header)));
                }
            }
        }
        headers
    }

    /// Whether someone put back an old profile, or was removed and deleted the chat. If they had just let
    /// someone in, nobody else may ever have heard of that person. A new invite gets them in.
    fn anyone_forgot(&self) -> bool {
        let mut people = self.people.iter();
        people.any(|p| p.restored || p.deleted[0].is_some())
    }

    /// Whether someone's app has the step that last let another person in. It may still know that person
    /// from before it.
    fn has_heard_of(&self, who: usize, other: usize) -> bool {
        let (engine, id) = (self.see(who), self.see(other).me());
        let history = self.history(other);
        match history.iter().find(|h| h.adds(id)) {
            Some(let_in) => engine.step_ids().unwrap().contains(&let_in.id()),
            None => engine.was_ever_member(id),
        }
    }

    /// Whether anyone is left who can add back those that a split left out.
    fn can_repair(&self) -> bool {
        let mut everyone = (0..self.people.len()).map(|p| self.see(p));
        everyone.any(|e| e.is_current() && e.my_rank() != Rank::NONE)
    }

    /// Everyone in the group can find everyone else, and nobody who is out of it can.
    fn check_addresses(&self) {
        let all: Vec<_> = (0..self.people.len()).map(|p| self.see(p)).collect();
        let forgotten = self.anyone_forgot();
        for (j, q) in all.iter().enumerate().filter(|(_, q)| q.is_current()) {
            let (latest, _) = q.address().unwrap();
            for (i, p) in all.iter().enumerate().filter(|(_, p)| p.me() != q.me()) {
                if !q.is_member(p.me()) {
                    let known = p.contacts().unwrap();
                    let known = known.iter().any(|c| c.endpoint == *latest);
                    // Nobody has a record of them if whoever added them forgot it.
                    let unheard = forgotten && !self.has_heard_of(j, i);
                    // Nobody removed them, so they still count as someone who will be back.
                    let waits = !self.people[i].may_be_gone && !self.can_repair();
                    assert!(
                        !known || unheard || waits,
                        "someone who is out knows where a member is"
                    );
                    ADDRESSES_HIDDEN.fetch_add(1, Relaxed);
                } else if p.is_current() {
                    // The same the other way round. `check` looks at whoever this leaves behind.
                    if forgotten && !self.has_heard_of(i, j) {
                        continue;
                    }
                    let dials = p.to_dial().unwrap();
                    let mut dials = dials.iter().filter(|a| a[0].member == q.me());
                    let found = dials.next().is_some_and(|a| a[0].endpoint == *latest);
                    assert!(found, "a member does not know where another one is");
                    ADDRESSES_KNOWN.fetch_add(1, Relaxed);
                    let names = p.chosen_names().unwrap();
                    assert_eq!(names.get(&q.me()), Some(&format!("Person {j}")));
                    let face = p.picture(q.me()).unwrap();
                    assert!(face.as_ref() == Some(&FACES[j % FACES.len()]));
                }
            }
            let mut dials = q.to_dial().unwrap().into_iter().flatten();
            assert!(
                dials.all(|c| q.is_member(c.member)),
                "calls someone who is out"
            );
        }
    }

    /// A split must not lose a channel, or bring back one that was deleted.
    fn check_channels(&self) {
        let roster = self.see(0).roster().unwrap();
        for p in &self.people {
            let engine = p.engine.as_ref().unwrap();
            let deleted = engine.deleted_channels().unwrap();
            let live = |id| engine.channels().iter().any(|c| c.id == id);
            // What was written in a channel that is not there, and that nobody deleted, is elsewhere.
            for id in engine.every_channel().unwrap() {
                let known = live(id) || deleted.iter().any(|c| c.id == id);
                let empty = engine.messages_in(id).unwrap().is_empty();
                assert!(
                    known || empty,
                    "what was written in a lost channel is hidden"
                );
            }
            assert!(deleted.iter().all(|c| !live(c.id)), "both there and gone");
        }
        // Whoever heard what first, they find each message in the same place.
        let mut place = BTreeMap::new();
        for p in &self.people {
            let engine = p.engine.as_ref().unwrap();
            if !engine.is_current() || !roster.members().contains(&engine.me()) {
                continue;
            }
            for channel in engine.every_channel().unwrap() {
                for message in engine.messages_in(channel).unwrap() {
                    let key = (message.author, message.sent, message.text);
                    let first = *place.entry(key).or_insert(channel);
                    assert_eq!(first, channel, "a message is in two places");
                }
            }
        }
        for (id, by) in &self.made {
            let maker = &self.people[*by];
            let forgot = maker.lost_authority || self.anyone_forgot() || !self.can_repair();
            let there = roster.channel(*id).is_some();
            assert!(there || forgot, "a channel that {by} made is gone");
            CHANNELS_KEPT.fetch_add(there.into(), Relaxed);
        }
    }

    fn check(&self) {
        let everyone = || (0..self.people.len()).map(|p| (p, self.see(p)));
        let (_, first) = everyone().next().unwrap();
        let (tip, roster) = (first.log_tip(), first.roster().unwrap());
        let anyone_restored = self.people.iter().any(|p| p.restored);
        let can_repair = self.can_repair();
        if !can_repair {
            // Fair only if an admin put back an old profile. See "Known weaknesses" in the threat
            // model. Any other admins can then be stuck on the losing side of a split.
            let excused =
                everyone().any(|(p, e)| roster.rank(e.me()) != Rank::NONE && self.people[p].stale);
            assert!(excused && anyone_restored, "every admin is stuck");
        }
        for (p, engine) in everyone() {
            // They deleted the chat, and the only one who could invite them put back an old profile from
            // before their removal.
            if engine.community().is_none() && !can_repair {
                continue;
            }
            if roster.members().contains(&engine.me()) {
                assert_eq!(engine.log_tip(), tip, "{p} disagrees about the group");
                assert!(
                    engine.is_current() || !can_repair,
                    "{p} is a member but cannot chat"
                );
            } else {
                // If the admin who added them forgot it, nobody has a record of it.
                let unknown = everyone().all(|(q, _)| q == p || !self.has_heard_of(q, p));
                let told = !engine.is_current() || unknown && self.anyone_forgot();
                assert!(told, "{p} still thinks they are a member");
                // Someone added on the losing side of a split needs an admin to add them again.
                assert!(
                    self.people[p].may_be_gone || !can_repair,
                    "nobody removed {p}"
                );
            }
        }
        for (p, engine) in everyone() {
            let needless = engine.sent_again_needlessly().unwrap();
            assert!(
                needless.is_empty(),
                "{p} sent {needless:?} again for nobody"
            );
        }
        self.check_addresses();
        self.check_channels();
        let headers = self.headers();
        for said in &self.said {
            let kept = everything(self.see(said.author));
            let restored = self.people[said.author].restored;
            let has_own = kept.iter().any(|m| m.text == said.text);
            // Someone who put back an old profile may have lost their own messages with it.
            let deleted = self.people[said.author].deleted[0].is_some();
            let lost = restored || deleted;
            assert!(has_own || lost, "the author lost {:?}", said.text);
            let author_can_help =
                can_repair && roster.members().contains(&self.see(said.author).me()) && has_own;
            let waits = headers.contains_key(&said.step) && self.waits(said, &headers);
            for (p, engine) in everyone() {
                let me = engine.me();
                let has = everything(engine).iter().any(|m| m.text == said.text);
                let entitled = said.audience.contains(&me);
                let began = self.people[p].deleted[0].as_ref();
                let gone = began.is_some_and(|d| d.texts.contains(&said.text));
                if gone && self.see(said.author).times_sent_to(&said.text, me).unwrap() > 1 {
                    STAYED_GONE.fetch_add(1, Relaxed);
                }
                if entitled && p != said.author && roster.members().contains(&me) {
                    if has {
                        DELIVERIES_CHECKED.fetch_add(1, Relaxed);
                    } else {
                        DELIVERIES_EXCUSED.fetch_add(1, Relaxed);
                        // Those who deleted everything are like someone new.
                        let before = began.is_some_and(|d| {
                            let mut path = std::iter::successors(Some(said.step), |id| {
                                headers.get(id).and_then(|h| h.parent)
                            });
                            path.all(|id| Some(id) != d.back)
                        });
                        let fair = !author_can_help || waits || before || gone;
                        assert!(fair, "{p} never got {:?}", said.text);
                    }
                }
                let counted = self.counted.get(&(said.author, me));
                if has && !entitled {
                    let later = counted.is_some_and(|when| *when >= said.when);
                    let sent = self.see(said.author).times_sent_to(&said.text, me);
                    let sent_again = sent.unwrap() > 0;
                    // An old profile has no record of what was sent again after it was saved.
                    assert!(
                        later && (sent_again || lost),
                        "{p} read {:?} while not a member",
                        said.text
                    );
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

    fn the_rules_hold(actions in actions()) {
        let mut world = World::new();
        for action in actions {
            world.act(action);
        }
        world.settle();
        world.check();
        world.check_waiting();
    }
}

/// It is still in memory after saving it and undoing that both failed. Nothing may be deleted for it.
#[test]
fn a_removal_that_could_not_be_saved_deletes_nothing() {
    let mut world = World::new();
    for action in [
        Action::Say(2),
        Action::Remove(1, 2),
        Action::NoSpace(2, 1, 0),
    ] {
        world.act(action);
    }
    assert!(world.see(2).is_removed());
    world.act(Action::Delete(2));
    assert!(!world.see(2).is_removed());
    assert_eq!(everything(world.see(2)).len(), 1);
    world.settle();
    world.check();
}

/// The owner never followed that side, but can bring it back all the same.
#[test]
fn a_channel_made_and_deleted_on_a_losing_side_stays_deleted() {
    let mut world = World::new();
    for action in [
        Action::Remove(0, 2),
        Action::Channel(1, 0, Make::New),
        Action::Say(1),
        Action::Channel(1, 1, Make::Delete),
    ] {
        world.act(action);
    }
    world.settle();
    world.check();
    for p in [0, 1] {
        let engine = world.see(p);
        assert_eq!(engine.channels().len(), 1);
        assert!(engine.messages_in(ChannelId::GENERAL).unwrap().is_empty());
    }
    let listed = [0, 1].map(|p| world.see(p).deleted_channels().unwrap().len());
    assert_eq!(listed, [1, 1]);
}

/// To its author, they may be the first who can read it. Nobody confirms anything in these tests.
#[test]
fn a_deleted_message_stays_gone_if_nobody_confirmed_it() {
    let mut world = World::new();
    for action in [
        Action::Say(0),
        Action::Remove(1, 2),
        Action::Settle,
        Action::Delete(0),
        Action::InviteBack(0, 0),
    ] {
        world.act(action);
    }
    world.settle();
    world.check();
    assert_eq!(everything(world.see(2)).len(), 0);
    world.check_waiting();
    let (text, id) = (&world.said[0].text, world.see(2).me());
    assert!(world.see(0).times_sent_to(text, id).unwrap() > 1);
    assert_eq!(everything(world.see(2)).len(), 0);
}

#[test]
fn the_rules_hold_whatever_happens() {
    // A short run may never happen to read an older message, so always do that once.
    let mut world = World::new();
    for _ in 0..3 {
        world.act(Action::Say(0));
    }
    world.act(Action::Read(0, 2));
    assert_eq!(READ_OLDER.load(Relaxed), 1);
    // Nor to use another channel.
    world.act(Action::Channel(0, 0, Make::New));
    for _ in 0..2 {
        world.act(Action::Say(0));
    }
    world.act(Action::Meet(0, 1, CALM));
    // Nor to have more messages at the end of the chat than one can name.
    world.act(Action::Strange(0, 0, 10));
    // Nor to get a step that nobody understands while it counts.
    world.act(Action::Newer(1, 2, 0));
    world.settle();
    // Nor to get one that nobody can use.
    world.act(Action::Unusable(1, 2, 1));
    world.settle();
    // Nor to use a request to be added back again. An old profile makes that request.
    for action in [Action::BackUp(2), Action::Say(2), Action::Settle] {
        world.act(action);
    }
    world.act(Action::Restore(2));
    world.settle();
    world.act(Action::AddBackUnasked(1, 2));
    assert_eq!(USED_AGAIN.load(Relaxed), 1);
    // Nor to restore one backup twice.
    world.act(Action::SaveBackup(2));
    for _ in 0..2 {
        world.act(Action::NewPc(2));
        world.settle();
        assert!(world.see(2).is_current());
    }
    // Other tests add to `REPLACED` at the same time.
    assert_eq!(world.went_on, 1);
    // Nor to remove someone while there is an invite.
    world.act(Action::KeepInvite(1));
    world.act(Action::Remove(0, 2));
    world.settle();
    world.check();
    // Nor to be shown an address in a version that loses, and be removed again after it.
    let mut other = World::new();
    for action in [
        Action::SetAdmins(vec![1]),
        Action::Remove(1, 2),
        Action::Meet(1, 2, CALM),
    ] {
        other.act(action);
    }
    other.settle();
    other.check();
    // Nor to use an invite without knowing that they were removed.
    let mut other = World::new();
    other.act(Action::Remove(0, 2));
    assert!(other.see(2).is_current(), "nobody told them");
    other.act(Action::InviteBack(0, 0));
    other.settle();
    other.check();
    // Nor to come back after deleting the chat.
    world.act(Action::Delete(2));
    world.act(Action::InviteBack(0, 0));
    world.settle();
    world.check();
    // Nor to leave, and come back before anyone took them out and after it.
    for waits in [false, true] {
        let mut other = World::new();
        other.act(Action::Leave(2, true));
        other.act(Action::Meet(0, 2, CALM));
        if waits {
            other.settle();
            assert!(!other.see(0).is_member(other.see(2).me()));
        }
        other.act(Action::InviteBack(0, 0));
        assert!(other.see(2).is_current());
        // Also if they leave again at once.
        if waits {
            other.act(Action::Leave(2, false));
        }
        other.settle();
        other.check();
    }
    the_rules_hold();
    let [keys, checked, excused] =
        [&KEYS_COMPARED, &DELIVERIES_CHECKED, &DELIVERIES_EXCUSED].map(|n| n.load(Relaxed));
    let back = INVITED_BACK.load(Relaxed);
    println!(
        "{keys} key checks, {checked} messages delivered, {excused} excused, {back} invited back"
    );
    // Otherwise a pass would say very little.
    assert!(keys > 0 && checked > 0, "too little was checked");
    let waited = WAITED.load(Relaxed);
    println!("{waited} messages delivered that nobody had carried any more");
    assert!(waited > 0, "no message ever waited for long");
    let new = NEW_COMPARED.load(Relaxed);
    let [below, older] = [&SOME_BELOW, &READ_OLDER].map(|n| n.load(Relaxed));
    println!("{new} times something was new, {below} partly below, {older} older ones read");
    assert!(new > 0 && below > 0 && older > 0, "too little was new");
    let [cancelled, working] = [&KEPT_CANCELLED, &KEPT_WORKING].map(|n| n.load(Relaxed));
    println!("{cancelled} unused invites cancelled, {working} checks that found one working");
    assert!(cancelled > 0 && working > 0, "too few invites were kept");
    let overridden = OVERRIDDEN.load(Relaxed);
    println!("{overridden} steps that nobody understood were overridden");
    assert!(overridden > 0, "no step from a newer app ever counted");
    let again = USED_AGAIN.load(Relaxed);
    println!("{again} times an altered app used a request again");
    assert!(again > 0, "none ever did");
    let stuck = STUCK.load(Relaxed);
    println!("{stuck} times a step that nobody can use stopped someone");
    assert!(stuck > 0, "none ever did");
    let untold = NEVER_TOLD.load(Relaxed);
    println!("{untold} times someone used an invite without knowing that they were out");
    assert!(untold > 0, "none ever did");
    let over = STARTED_OVER.load(Relaxed);
    println!("{over} times someone came back after deleting the chat");
    assert!(over > 0, "nobody ever did");
    let [left, stayed, back] =
        [&LEFT, &CHANGED_THEIR_MIND, &LEFT_AND_BACK].map(|n| n.load(Relaxed));
    println!("{left} people left, {stayed} came back before they were out and {back} after");
    assert!(left > 0 && stayed > 0 && back > 0, "nobody ever did");
    let [known, hidden] = [&ADDRESSES_KNOWN, &ADDRESSES_HIDDEN].map(|n| n.load(Relaxed));
    println!("{known} addresses known to members, {hidden} hidden from others");
    assert!(known > 0 && hidden > 0, "too few addresses were compared");
    let [changed, kept, elsewhere] =
        [&CHANNELS_CHANGED, &CHANNELS_KEPT, &NEW_ELSEWHERE].map(|n| n.load(Relaxed));
    println!("{changed} changes to channels, {kept} there at the end, {elsewhere} with news");
    assert!(changed > 0 && kept > 0 && elsewhere > 0, "too few channels");
    let loose = MOST_LOOSE_ENDS.load(Relaxed);
    println!("at most {loose} loose ends");
    let gone = STAYED_GONE.load(Relaxed);
    println!("{gone} deleted messages stayed gone though they were sent again");
    let answers = ANSWERS.load(Relaxed);
    println!("{answers} answers seen with what they answer");
    assert!(answers > 0, "nobody saw one");
    let [moved, replaced] = [&MOVED, &REPLACED].map(|n| n.load(Relaxed));
    println!("{moved} moves to another PC, {replaced} copies replaced");
    assert!(moved > 0 && replaced > 0, "nobody moved");
    // Only a long run has enough messages for the proportion to mean anything.
    assert!(
        checked + excused < 400 || checked > excused * 2,
        "too many were excused"
    );
    assert!(loose > 8, "never more than one message can name");
    assert!(
        checked + excused < 400 || older > 1,
        "the random ones never read an older message"
    );
}

/// The owner puts back an old profile just as the only other admin adds someone on the losing side
/// of a split. Nobody can then add anyone, as "Known weaknesses" in the threat model says.
#[test]
fn a_newcomer_waits_if_every_admin_is_stuck() {
    let mut world = World::new();
    world.act(Action::Invite(0));
    world.act(Action::BackUp(0));
    world.act(Action::Say(0));
    // The owner's app sends the message, so its key is used. The admin does not get it.
    assert!(!world.waiting(0, 1).is_empty());
    world.act(Action::Restore(0));
    world.act(Action::Invite(1));
    world.settle();
    assert!(!world.see(0).is_current() && !world.see(1).is_current());
    assert!(!world.see(4).is_current(), "the newcomer knows");
    world.check();
}

/// An admin removes someone and adds a newcomer, while the owner makes the removed person an admin.
/// The owner's change wins, so what the newcomer wrote waits until that person is really gone.
#[test]
fn a_newcomers_message_waits_for_someone_removed_before_they_joined() {
    let mut world = World::new();
    world.act(Action::Remove(1, 2));
    world.act(Action::Invite(1));
    world.act(Action::SetAdmins(vec![2, 1]));
    world.act(Action::Say(3));
    let has = |world: &World, p| {
        let messages = world.see(p).messages().unwrap();
        messages.iter().any(|m| m.text.starts_with("3 at 4"))
    };
    world.settle();
    world.check();
    assert!(world.see(2).is_current());
    assert!(!has(&world, 0) && !has(&world, 2));
    world.act(Action::Remove(0, 2));
    world.settle();
    world.check();
    assert!(has(&world, 0), "it is late, not lost");
    assert!(!has(&world, 2));
}

/// The same, but the removed person is invited back before the newcomer hears anything. They count
/// as new then, so there is nothing left to wait for.
#[test]
fn a_newcomers_message_does_not_wait_for_someone_who_was_invited_back() {
    let mut world = World::new();
    world.act(Action::Remove(1, 2));
    world.act(Action::Invite(1));
    world.act(Action::SetAdmins(vec![2, 1]));
    world.act(Action::Say(3));
    world.act(Action::Remove(0, 2));
    world.act(Action::InviteBack(0, 0));
    assert!(world.see(2).is_current());
    world.settle();
    let headers = world.headers();
    assert!(!world.waits(&world.said[0], &headers));
    world.check();
    let messages = world.see(0).messages().unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.text.starts_with("3 at 4"))
            .count(),
        1
    );
}

/// Someone heard of a change by a newer version, and is removed and invited back by an admin's app that did
/// not. They are in the group, but it can be that they need an update first.
#[test]
fn someone_who_needs_an_update_can_be_invited_back() {
    // Which of two changes by the same person wins depends on their hashes.
    for _ in 0..8 {
        let mut world = World::new();
        world.act(Action::Newer(1, 2, 0));
        world.act(Action::Remove(1, 2));
        world.act(Action::InviteBack(1, 0));
        world.settle();
        world.check();
    }
}

/// An admin makes a channel before hearing that the owner removed them. What someone wrote on that losing
/// side is sent again to everyone, also to the admin, who has deleted the chat and is back by then. It
/// stays gone for the admin, like what was written before the split.
#[test]
fn a_deleted_message_stays_gone_after_a_split() {
    let mut world = World::new();
    world.act(Action::Say(2));
    world.settle();
    world.act(Action::Remove(0, 1));
    world.act(Action::Channel(1, 0, Make::New));
    world.act(Action::Meet(1, 2, CALM));
    world.act(Action::Say(2));
    world.act(Action::Meet(2, 1, CALM));
    let has = |world: &World, who, text: &str| {
        let all = everything(world.see(who));
        all.iter().any(|m| m.text == text)
    };
    let [before, after] = [0, 1].map(|n| world.said[n].text.clone());
    assert!(has(&world, 1, &before) && has(&world, 1, &after));
    world.act(Action::Meet(0, 1, CALM));
    world.act(Action::Delete(1));
    assert!(!has(&world, 1, &before) && !has(&world, 1, &after));
    world.act(Action::InviteBack(0, 0));
    world.settle();
    world.check();
    let id = world.see(1).me();
    assert!(world.see(2).times_sent_to(&after, id).unwrap() > 1);
    assert!(has(&world, 0, &before) && has(&world, 0, &after));
    assert!(!has(&world, 1, &before) && !has(&world, 1, &after));
}

/// Bob is out when Alice writes, and Carol leaves before anyone confirms it. Once Bob is back, he is the
/// only one there. He counts as new, so what still waits goes to him, as it would to anyone who joins.
#[test]
fn a_message_goes_to_whoever_is_there_if_nobody_it_was_for_is_left() {
    let mut world = World::new();
    for action in [
        Action::Remove(0, 1),
        Action::Leave(2, true),
        Action::Say(0),
        Action::InviteBack(0, 0),
        Action::Settle,
    ] {
        world.act(action);
    }
    assert!(everything(world.see(1)).is_empty());
    world.act(Action::SendWaiting(0));
    world.settle();
    world.check();
    assert_eq!(everything(world.see(1)).len(), 1);
}

/// Bob was out before he got the message, and asks for it once he is back. By then Carol is back too, and
/// it is sent to everyone. She had it and deleted it.
#[test]
fn a_deleted_message_stays_gone_if_someone_else_still_needs_it() {
    let mut world = World::new();
    for action in [
        Action::Say(0),
        Action::Meet(0, 2, CALM),
        Action::Remove(0, 1),
        Action::Settle,
        Action::InviteBack(0, 0),
        Action::Remove(0, 2),
        Action::Meet(0, 2, CALM),
        Action::Delete(2),
        Action::InviteBack(0, 0),
    ] {
        world.act(action);
    }
    assert!((1..3).all(|p| everything(world.see(p)).is_empty()));
    world.settle();
    world.check();
    let (text, id) = (&world.said[0].text, world.see(2).me());
    assert!(world.see(0).times_sent_to(text, id).unwrap() > 1);
    assert_eq!([1, 2].map(|p| everything(world.see(p)).len()), [1, 0]);
}

/// The owner and an admin both remove someone, and the admin invites them back before hearing from
/// the owner. The owner's change wins, so they stay out until they are invited again.
#[test]
fn an_invite_does_not_undo_a_removal_by_someone_who_outranks_the_inviter() {
    let calm = Trouble {
        lose_one_in: 0,
        shuffle: false,
        seed: 0,
    };
    let mut world = World::new();
    world.act(Action::Remove(0, 2));
    world.act(Action::Remove(1, 2));
    world.act(Action::Meet(0, 2, calm));
    world.act(Action::InviteBack(1, 0));
    let id = world.see(2).me();
    assert!(!world.see(2).is_current());
    world.settle();
    world.check();
    assert!((0..3).all(|p| !world.see(p).is_member(id)));
    world.act(Action::InviteBack(0, 0));
    world.settle();
    world.check();
    assert!((0..3).all(|p| world.see(p).is_member(id) && world.see(p).is_current()));
}

/// Someone is invited back, and may then read a message that was sent again for somebody else. They
/// put back an older profile, which loses it, so they ask. That shows it to nobody new.
#[test]
fn a_copy_lost_with_an_old_profile_is_sent_once_more() {
    let mut world = World::new();
    world.act(Action::BackUp(2));
    // At the same moment, so the admin's app cannot read what the owner says next.
    world.act(Action::Remove(0, 2));
    world.act(Action::Remove(1, 2));
    world.act(Action::Say(0));
    let text = world.said[0].text.clone();
    world.act(Action::InviteBack(0, 0));
    world.act(Action::Remove(0, 1));
    world.act(Action::Restore(2));
    world.act(Action::InviteBack(0, 0));
    world.settle();
    world.check();
    let messages = world.see(2).messages().unwrap();
    assert!(messages.iter().any(|m| m.text == text));
}

/// An admin's app is told that they are not one any more, but cannot save that or undo it. It then
/// goes back to what it had saved, so to that app they are still an admin.
#[test]
fn a_change_that_could_not_be_saved_does_not_count() {
    let calm = Trouble {
        lose_one_in: 0,
        shuffle: false,
        seed: 0,
    };
    let mut world = World::new();
    world.act(Action::SetAdmins(vec![]));
    world.act(Action::Meet(2, 0, calm));
    let had = world.see(1).step_ids().unwrap();
    world.act(Action::NoSpace(1, 2, 0));
    assert_eq!(world.see(1).step_ids().unwrap(), had, "nothing was saved");
    assert!(world.see(1).roster().unwrap().admins().is_empty());
    world.act(Action::Forge(1, 0));
    world.settle();
    world.check();
}

/// An admin invites someone back who the owner had removed, is removed at that moment, and deletes the
/// chat. The others keep the admin's step once they see it, from either of them, and so can tell that
/// person.
#[test]
fn someone_let_in_by_an_admin_who_forgot_it_is_still_told() {
    for meets in [false, true] {
        let mut world = World::new();
        world.act(Action::Remove(0, 2));
        world.settle();
        world.act(Action::InviteBack(1, 0));
        world.act(Action::Remove(0, 1));
        if meets {
            world.act(Action::Meet(1, 0, CALM));
        }
        world.act(Action::Delete(1));
        world.settle();
        assert!(!world.see(2).is_current(), "nobody told them");
        assert!(world.has_heard_of(0, 2));
        world.check();
        world.act(Action::InviteBack(0, 1));
        world.settle();
        world.check();
        let id = world.see(2).me();
        assert!(world.see(0).is_member(id) && world.see(2).is_current());
    }
}

/// An admin makes a channel, writes in it and deletes it, while the owner lets someone in. The owner's step
/// wins, so the others never followed the one that made it. They can read what was written all the same.
#[test]
fn a_channel_that_was_deleted_before_others_heard_of_it_can_be_brought_back() {
    let mut world = World::new();
    world.act(Action::Channel(1, 0, Make::New));
    // An odd number picks the second channel.
    world.when = 2;
    world.act(Action::Say(1));
    let made = world.see(1).channels()[1].clone();
    assert_eq!(world.see(1).messages_in(made.id).unwrap().len(), 1);
    world.act(Action::Invite(0));
    world.act(Action::Channel(1, 0, Make::Delete));
    world.settle();
    world.check();
    for p in [0, 1] {
        assert_eq!(world.see(p).messages_in(made.id).unwrap().len(), 1);
        let deleted = world.see(p).deleted_channels().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!((deleted[0].id, &deleted[0].name), (made.id, &made.name));
    }
    world.at(0).restore_channel(made.id).unwrap();
    world.settle();
    world.check();
    for p in [0, 1, 2] {
        assert!(world.see(p).channels().iter().any(|c| c.id == made.id));
    }
}

/// They hear of the removal only when they use the invite, on a new PC.
#[test]
fn someone_removed_who_puts_back_a_backup_can_use_an_invite() {
    let mut world = World::new();
    for action in [
        Action::Remove(0, 2),
        Action::SaveBackup(2),
        Action::NewPc(2),
        Action::InviteBack(0, 2),
    ] {
        world.act(action);
    }
    assert!(world.see(0).is_member(world.see(2).me()));
    world.settle();
    world.check();
    assert!(world.see(2).is_in());
}

/// A copy hears that another one counts while the disk is full, and cannot even undo that. So it does not
/// know of it any more, and goes on waiting to be let in until it hears it again.
#[test]
fn a_copy_that_could_not_save_that_it_was_replaced_hears_it_again() {
    let mut world = World::new();
    for action in [
        Action::SaveBackup(2),
        Action::NewPc(2),
        Action::Settle,
        Action::NewPc(2),
        Action::Settle,
        Action::SaveBackup(2),
        Action::NewPc(2),
        Action::Settle,
        Action::NewPc(2),
        // Without this, there is room for it.
        Action::Panic(2, 0),
        Action::NoSpace(2, 0, 0),
    ] {
        world.act(action);
    }
    assert_eq!(world.see(2).stopped(), Some(Stopped::Replaced));
    world.act(Action::Say(2));
    assert!(world.see(2).is_moving());
    world.act(Action::Meet(0, 2, CALM));
    assert_eq!(world.see(2).stopped(), Some(Stopped::Replaced));
    world.settle();
    world.check();
}

/// The step is lost on the way, or comes before the one it builds on. Only the request to leave, which
/// names it, arrives.
#[test]
fn a_request_to_leave_can_come_before_the_step_that_it_names() {
    for (seed, shuffle) in (1..20).flat_map(|seed| [(seed, false), (seed, true)]) {
        let mut world = World::new();
        world.act(Action::SetAdmins(vec![1]));
        world.settle();
        world.act(Action::Channel(1, 0, Make::New));
        world.act(Action::Channel(1, 0, Make::New));
        world.act(Action::Leave(1, false));
        let trouble = Trouble {
            lose_one_in: if shuffle { 0 } else { 2 },
            shuffle,
            seed,
        };
        world.act(Action::Meet(2, 1, trouble));
        world.settle();
        world.check();
        let id = world.see(1).me();
        assert!(!world.see(0).is_member(id));
        assert_eq!(world.see(0).channels().len(), 3);
    }
}

/// Nor does a removal that could not be saved count, so the chat must not be deleted because of it.
#[test]
fn a_chat_is_not_deleted_for_a_removal_that_could_not_be_saved() {
    let mut world = World::new();
    world.act(Action::Meet(1, 2, CALM));
    world.act(Action::Remove(0, 2));
    // Too little room for the step, and undoing it fails as well.
    world.act(Action::NoSpace(2, 0, 3));
    assert!(world.see(2).is_removed(), "it thinks so until then");
    world.act(Action::Delete(2));
    assert!(!world.see(2).is_removed() && world.see(2).community().is_some());
    world.settle();
    world.check();
    assert!(world.see(2).is_removed());
}
