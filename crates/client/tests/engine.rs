//! Whole communities in one process. Items are passed by hand, so tests can cut the network
//! wherever they like.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use openmls::prelude::{
    BasicCredential, CapabilitiesPolicy, Ciphersuite, CredentialWithKey, Extension, Extensions,
    KeyPackage, KeyPackageIn, Lifetime, MlsMessageOut, OpenMlsProvider as _, ProtocolVersion,
    UnknownExtension, tls_codec::Deserialize as _, tls_codec::Serialize as _,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_traits::signatures::Signer;
use sha2::Digest as _;
use tempfile::TempDir;
use tetherless_client::{
    Answered, Contact, Engine, Error, Event, ForMe, Item, PostId, engine::MAX_TEXT, picture,
    show::mention, stats::Times,
};
use tetherless_core::log::MAX_LOST_EACH;
use tetherless_core::{Change, ChannelId, Denied, Header, HeaderId, MemberId, SignedHeader};
use tetherless_crypto::{
    Address, Group, Invite, Mls, Name, Newcomer, Payload, Picture, Rejoin, key_package,
};
use tetherless_net::endpoint_id;
use tetherless_store::{Marks, rusqlite::params};

#[path = "engine/away.rs"]
mod away;

const GENERAL: ChannelId = ChannelId::GENERAL;
const RELAY: &str = "https://relay.example/";
const DAY: u64 = 24 * 60 * 60;

struct Peer {
    started: Instant,
    engine: Engine,
    dir: TempDir,
}

fn open_offline(dir: &TempDir) -> Engine {
    let marks = Marks::Folder(dir.path().join("marks"));
    // The nightly run does wait, as the real app does.
    if std::env::var("DISK").is_ok_and(|v| v == "real") {
        let engine = Engine::open_with(dir.path(), None, marks).unwrap();
        assert!(engine.waits_for_the_disk().unwrap());
        engine.never_wait_for_others().unwrap();
        return engine;
    }
    // None of these are about losing power, and waiting made them take most of the time on GitHub.
    Engine::open_without_waiting(dir.path(), None, marks).unwrap()
}

/// Has been on a relay for a while, as most of these tests are about later than that.
fn open(dir: &TempDir) -> Engine {
    let mut engine = open_offline(dir);
    engine.listening = true;
    engine
}

impl Peer {
    fn new(n: u8) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = open(&dir);
        engine.set_address([n; 32], RELAY.into()).unwrap();
        Self {
            started: Instant::now(),
            engine,
            dir,
        }
    }

    fn id(&self) -> MemberId {
        self.engine.me()
    }

    fn texts(&self) -> Vec<String> {
        self.engine
            .messages()
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect()
    }

    fn say(&mut self, text: &str) {
        self.engine.send(text).unwrap();
    }

    /// Sends a message, and returns the ID of the post that carries it.
    fn say_and_find(&mut self, text: &str) -> PostId {
        let before = self.engine.post_ids().unwrap();
        self.say(text);
        let after = self.engine.post_ids().unwrap();
        *after.difference(&before).next().unwrap()
    }

    /// Someone connected since the start confirms one of our posts.
    fn confirmed(&mut self, post: PostId) {
        let start = self.started;
        self.engine.confirm(post, Instant::now(), start).unwrap();
    }

    /// How many of our messages are waiting, were confirmed at once, and were confirmed later.
    fn counts(&self) -> (usize, usize, usize) {
        let all = self.engine.confirmations();
        let count = |t: Option<Times>| t.map_or(0, |t| t.count);
        (all.waiting, count(all.at_once), count(all.later))
    }

    /// Restarts as if these people had asked for one of our posts, whatever their apps allow.
    fn restart_with_requests(self, from: &[MemberId], post: PostId) -> Self {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        for member in from {
            let insert = "INSERT INTO requests VALUES (?1, ?2, 1)";
            db.execute(insert, params![member.0, post.0]).unwrap();
        }
        drop(db);
        self.restart()
    }

    fn restart(mut self) -> Self {
        let dir = std::mem::replace(&mut self.dir, tempfile::tempdir().unwrap());
        drop(self);
        Self {
            started: Instant::now(),
            engine: open(&dir),
            dir,
        }
    }
}

/// Gives `to` everything it lacks and may have. Returns what was sent.
fn give(from: &Peer, to: &mut Peer) -> Vec<Item> {
    let mut sent = Vec::new();
    for posts in [false, true] {
        let items = if posts {
            from.engine
                .posts_missing_from(&to.engine.post_ids().unwrap())
        } else {
            from.engine
                .steps_missing_from(&to.engine.step_ids_for(from.id()).unwrap())
        };
        for item in items.unwrap() {
            if from.engine.may_send(to.id(), &item) {
                match to.engine.receive(item.clone()) {
                    Ok(_) | Err(Error::OutOfOrder) => {}
                    Err(e) => panic!("{e}"),
                }
                sent.push(item);
            }
        }
    }
    give_leaves(from, to);
    sent
}

/// Who wants to leave, and that we know it of them.
fn give_leaves(from: &Peer, to: &mut Peer) {
    if from.engine.is_member(to.id()) && to.engine.is_member(from.id()) {
        for item in from.engine.leaves_missing_from(&to.engine.leaves()) {
            let _ = to.engine.receive(item);
        }
        to.engine.others_have_leaves(&from.engine.leaves()).unwrap();
    }
}

fn give_steps(from: &Peer, to: &mut Peer) {
    let have = to.engine.step_ids_for(from.id()).unwrap();
    for step in from.engine.steps_missing_from(&have).unwrap() {
        to.engine.receive(step).unwrap();
    }
}

fn sync(group: &mut [&mut Peer]) {
    // Enough rounds for a request, its answer, and passing both along.
    for _ in 0..4 {
        for i in 0..group.len() {
            for j in 0..group.len() {
                if i != j {
                    let [a, b] = group.get_disjoint_mut([i, j]).unwrap();
                    give(a, b);
                }
            }
        }
    }
}

fn admit(inviter: &mut Peer, joiners: &mut [&mut Peer]) {
    let mut waiting = Vec::new();
    for joiner in joiners.iter_mut() {
        let invite = inviter.engine.create_invite().unwrap();
        let package = joiner.engine.start_join(&invite).unwrap();
        waiting.push(
            inviter
                .engine
                .check_join(joiner.id(), &invite.secret, &package)
                .unwrap(),
        );
    }
    inviter.engine.admit(waiting).unwrap();
    for joiner in joiners {
        give(inviter, joiner);
        assert!(joiner.engine.is_current(), "joined");
    }
}

/// Alice owns the community. Bob and Carol are admins, in that order. Dave is a member.
fn four() -> [Peer; 4] {
    let [mut a, mut b, mut c, mut d] = [1, 2, 3, 4].map(Peer::new);
    a.engine.create_community().unwrap();
    admit(&mut a, &mut [&mut b, &mut c, &mut d]);
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    [a, b, c, d]
}

/// The same, but Carol is an ordinary member, so Bob may remove her.
fn with_one_admin() -> [Peer; 4] {
    let mut all = four();
    let bob = all[1].id();
    all[0].engine.set_admins(vec![bob]).unwrap();
    sync(&mut all.each_mut());
    all
}

fn assert_together(group: &[&Peer]) {
    let first = group[0];
    for p in group {
        assert!(p.engine.is_current(), "caught up");
        assert_eq!(p.engine.roster(), first.engine.roster());
    }
}

fn sorted(mut texts: Vec<String>) -> Vec<String> {
    texts.sort();
    texts
}

#[test]
fn chat_then_remove() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("hello");
    d.say("hi");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    for p in [&a, &b, &c, &d] {
        assert_eq!(sorted(p.texts()), ["hello", "hi"]);
        let known = p.engine.contacts().unwrap();
        assert_eq!(
            known.iter().filter(|k| k.member != p.id()).count(),
            3,
            "knows the others"
        );
    }

    b.engine.remove(d.id()).unwrap();
    b.say("without dave");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c]);
    assert_eq!(c.texts().last().unwrap(), "without dave");
    assert!(
        d.engine.take_events().contains(&Event::Removed),
        "he is told"
    );
    assert!(matches!(d.engine.send("still here?"), Err(Error::Removed)));

    // Even if someone leaks him the ciphertext, he cannot read it.
    for item in a
        .engine
        .posts_missing_from(&d.engine.post_ids().unwrap())
        .unwrap()
    {
        let _ = d.engine.receive(item);
    }
    assert!(!d.texts().contains(&"without dave".to_string()));
}

#[test]
fn message_arrives_after_its_sender_left() {
    let [mut a, mut b, mut c, _d] = four();
    a.say("I am off now");
    give(&a, &mut b);
    drop(a);
    give(&b, &mut c);
    assert_eq!(c.texts(), ["I am off now"]);
}

/// Keys must last a week after a change replaces them, however long they were in use before it.
#[test]
fn a_message_sent_just_before_a_change_is_read_in_a_quiet_group() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    for p in [&mut a, &mut b, &mut c, &mut d] {
        p.engine.clock_offset = 30 * DAY;
        p.engine.expire().unwrap();
    }
    a.say("just before");
    give(&a, &mut b);
    drop(a);
    b.engine.remove(c.id()).unwrap();
    // Dave hears of the change first.
    give(&b, &mut d);
    assert_eq!(d.texts(), ["just before"]);
}

/// Whoever gets into a PC later must not be able to read old messages they recorded.
#[test]
fn replaced_keys_are_deleted_after_a_week() {
    for (days, expected) in [(6, vec!["late"]), (8, vec![])] {
        for restarts in [false, true] {
            let [mut a, mut b, c, mut d] = with_one_admin();
            a.say("late");
            let late = a.engine.posts_missing_from(&Default::default()).unwrap();
            b.engine.remove(c.id()).unwrap();
            for step in b
                .engine
                .steps_missing_from(&d.engine.step_ids().unwrap())
                .unwrap()
            {
                d.engine.receive(step).unwrap();
            }
            d.engine.clock_offset = days * DAY;
            d.engine.expire().unwrap();
            if restarts {
                d = d.restart();
            }
            for post in late {
                d.engine.receive(post).unwrap();
            }
            assert_eq!(d.texts(), expected, "after {days} days");
        }
    }
}

/// The app may have been closed or asleep, so a change also deletes what is too old.
#[test]
fn a_change_deletes_old_keys_too() {
    let [mut a, mut b, c, mut d] = with_one_admin();
    a.say("late");
    let late = a.engine.posts_missing_from(&Default::default()).unwrap();
    b.engine.remove(c.id()).unwrap();
    for days in [0, 8] {
        d.engine.clock_offset = days * DAY;
        let have = d.engine.step_ids().unwrap();
        for step in b.engine.steps_missing_from(&have).unwrap() {
            d.engine.receive(step).unwrap();
        }
        admit(&mut b, &mut [&mut Peer::new(5 + days as u8)]);
    }
    for post in late {
        d.engine.receive(post).unwrap();
    }
    assert!(d.engine.is_member(d.id()) && d.texts().is_empty());
}

/// Whoever is offline during many changes gets those first, and only then the older messages.
#[test]
fn a_message_from_too_many_changes_ago_is_sent_again() {
    for changes in [30, 31] {
        let [mut a, mut b, _c, mut d] = four();
        b.say("early");
        give(&b, &mut a);
        for n in 0..changes {
            let admins = if n % 2 == 0 { vec![b.id()] } else { vec![] };
            a.engine.set_admins(admins).unwrap();
        }
        give(&a, &mut d);
        let kept = changes == 30;
        assert_eq!(d.texts().len(), usize::from(kept), "after {changes}");
        // Only Bob can send it again.
        sync(&mut [&mut a, &mut b, &mut d]);
        assert_eq!(d.texts(), ["early"], "after {changes}");
    }
}

/// Requests are carried for only a week, like any other post, so the app has to ask again.
#[test]
fn a_message_is_asked_for_again_if_its_author_was_away() {
    for days in [9, 20] {
        let [mut a, mut b, _c, mut d] = four();
        b.say("early");
        give(&b, &mut a);
        for n in 0..31 {
            let admins = if n % 2 == 0 { vec![b.id()] } else { vec![] };
            a.engine.set_admins(admins).unwrap();
        }
        // Bob is away.
        for day in 0..=days {
            for p in [&mut a, &mut b, &mut d] {
                p.engine.clock_offset = day * DAY;
            }
            for p in [&mut a, &mut d] {
                p.engine.expire().unwrap();
            }
            sync(&mut [&mut a, &mut d]);
        }
        assert!(d.texts().is_empty(), "only Bob can send it again");
        sync(&mut [&mut a, &mut b, &mut d]);
        assert_eq!(d.texts(), ["early"], "after {days} days");
    }
}

/// The author's app must not say that someone has a message they could not read.
#[test]
fn an_unreadable_message_is_not_confirmed() {
    let [mut a, mut b, _c, mut d] = four();
    b.say("early");
    let post = give(&b, &mut a).pop().unwrap();
    for n in 0..31 {
        let admins = if n % 2 == 0 { vec![b.id()] } else { vec![] };
        a.engine.set_admins(admins).unwrap();
    }
    assert!(a.engine.receive(post.clone()).unwrap().is_some());
    for step in a
        .engine
        .steps_missing_from(&d.engine.step_ids().unwrap())
        .unwrap()
    {
        d.engine.receive(step).unwrap();
    }
    for _ in 0..2 {
        assert_eq!(d.engine.receive(post.clone()).unwrap(), None);
    }
    assert!(d.texts().is_empty());
}

/// A new message can overtake older ones. Only so many keys are kept for those, so the rest have
/// to be sent again.
#[test]
fn a_new_message_may_overtake_many_older_ones() {
    let [mut a, _b, _c, mut d] = four();
    for n in 0..300 {
        a.say(&n.to_string());
    }
    let mut posts = a
        .engine
        .posts_missing_from(&d.engine.post_ids().unwrap())
        .unwrap();
    d.engine.receive(posts.pop().unwrap()).unwrap();
    for post in posts {
        d.engine.receive(post).unwrap();
    }
    assert!(d.texts().len() < 300);
    // The first is asked for at once, and the rest together soon after.
    d.wait(60);
    d.engine.catch_up().unwrap();
    sync(&mut [&mut a, &mut d]);
    assert_eq!(d.texts().len(), 300);
    // Nothing keeps going round.
    let before = a.engine.post_ids().unwrap();
    sync(&mut [&mut a, &mut d]);
    assert_eq!(a.engine.post_ids().unwrap(), before);
}

/// The app must not forget a message it no longer lists, or anyone could send it again for ever.
#[test]
fn old_posts_are_not_listed_but_are_still_known() {
    let [mut a, mut b, _c, _d] = four();
    a.say("long ago");
    let posts = a.engine.posts_missing_from(&Default::default()).unwrap();
    give(&a, &mut b);
    b.engine.clock_offset = 27 * DAY;
    assert!(!b.engine.post_ids().unwrap().is_empty());
    b.engine.clock_offset = 29 * DAY;
    b.engine.expire().unwrap();
    assert!(b.engine.post_ids().unwrap().is_empty());
    b.engine.take_outbox();
    for post in posts {
        b.engine.receive(post).unwrap();
    }
    assert!(b.engine.take_outbox().is_empty(), "passes nothing on");
    assert_eq!(b.texts(), ["long ago"]);
}

/// Several versions of the group are replaced on different days, and each keeps its own week.
#[test]
fn each_version_of_the_group_keeps_its_own_week() {
    const MINUTE: u64 = 60;
    for (seconds, expected) in [
        (7 * DAY - MINUTE, vec!["first", "second"]),
        (7 * DAY + MINUTE, vec!["second"]),
        (10 * DAY - MINUTE, vec!["second"]),
        (10 * DAY + MINUTE, vec![]),
    ] {
        let [mut a, b, _c, mut d] = four();
        for (text, day) in [("first", 0), ("second", 3)] {
            a.say(text);
            d.engine.clock_offset = day * DAY;
            a.engine.set_admins(vec![b.id()]).unwrap();
            let have = d.engine.step_ids().unwrap();
            for step in a.engine.steps_missing_from(&have).unwrap() {
                d.engine.receive(step).unwrap();
            }
        }
        d.engine.clock_offset = seconds;
        d.engine.expire().unwrap();
        give(&a, &mut d);
        assert_eq!(d.texts(), expected, "after {seconds} seconds");
    }
}

/// A profile from before we noted when keys were replaced. It may lose old keys, but must work.
#[test]
fn a_profile_with_no_record_of_replaced_keys_still_works() {
    let [mut a, b, _c, mut d] = four();
    drop(d.engine);
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    db.execute_batch("DROP TABLE epochs; DROP INDEX posts_received")
        .unwrap();
    drop(db);
    d.engine = open(&d.dir);
    d.engine.expire().unwrap();
    a.say("after the update");
    a.engine.remove(b.id()).unwrap();
    a.say("and after a change");
    give(&a, &mut d);
    assert_eq!(d.texts(), ["after the update", "and after a change"]);
}

/// Cleaning up can fail half-way. It must say so, and finish next time.
#[test]
fn an_interrupted_cleanup_is_finished_later() {
    let [mut a, b, _c, mut d] = four();
    a.say("late");
    let late = a.engine.posts_missing_from(&Default::default()).unwrap();
    a.engine.remove(b.id()).unwrap();
    let have = d.engine.step_ids().unwrap();
    for step in a.engine.steps_missing_from(&have).unwrap() {
        d.engine.receive(step).unwrap();
    }
    d.engine.clock_offset = 8 * DAY;
    let other = tetherless_store::open(d.dir.path(), None).unwrap();
    // Lets it forget when the keys were replaced, but not delete them.
    other
        .execute_batch(
            "CREATE TRIGGER stop BEFORE INSERT ON openmls_group_data
             BEGIN SELECT RAISE(ABORT, 'on purpose'); END;
             CREATE TRIGGER stop2 BEFORE UPDATE ON openmls_group_data
             BEGIN SELECT RAISE(ABORT, 'on purpose'); END",
        )
        .unwrap();
    assert!(d.engine.expire().is_err_and(|e| e.is_storage()));
    other
        .execute_batch("DROP TRIGGER stop; DROP TRIGGER stop2")
        .unwrap();
    drop(other);
    d = d.restart();
    d.engine.expire().unwrap();
    for post in late {
        d.engine.receive(post).unwrap();
    }
    assert!(d.texts().is_empty(), "the keys are gone");
}

/// Anyone can ask for any message, but only those who were there may have it.
#[test]
fn a_request_is_answered_once_and_only_for_those_who_could_read_it() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    let post = a.say_and_find("before erin");
    admit(&mut a, &mut [&mut e]);
    a.engine.remove(c.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    let mut a = a.restart();
    let count = a.engine.post_ids().unwrap().len();
    // Erin was not there yet, and Carol has left.
    a = a.restart_with_requests(&[e.id(), c.id()], post);
    assert_eq!(a.engine.post_ids().unwrap().len(), count);
    a = a.restart_with_requests(&[b.id(), d.id()], post);
    assert_eq!(a.engine.post_ids().unwrap().len(), count + 1);
}

/// Shows that the check for reused keys in the random tests can notice one.
#[test]
fn reading_with_a_used_key_is_noticed() {
    let [mut a, mut b, ..] = four();
    let post = a.say_and_find("once");
    let items = give(&a, &mut b);
    assert!(b.engine.reused_keys.is_empty());
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    db.execute("DELETE FROM posts WHERE id = ?1", [post.0])
        .unwrap();
    for item in items {
        b.engine.receive(item).unwrap();
    }
    assert_eq!(b.engine.reused_keys.len(), 1);
    assert_eq!(b.texts(), ["once"]);
}

/// Running out of space while joining must not make the welcome look broken.
#[test]
fn joining_works_after_a_full_disk() {
    let [mut a, ..] = four();
    let mut e = Peer::new(5);
    let invite = a.engine.create_invite().unwrap();
    let package = e.engine.start_join(&invite).unwrap();
    let ready = a.engine.check_join(e.id(), &invite.secret, &package);
    a.engine.admit(vec![ready.unwrap()]).unwrap();
    let mut failures = 0;
    for pages in 0.. {
        e.engine.limit_space(Some(pages)).unwrap();
        let steps = a.engine.steps_missing_from(&e.engine.step_ids().unwrap());
        let failed = |step| e.engine.receive(step).is_err();
        if !steps.unwrap().into_iter().any(failed) {
            break;
        }
        failures += 1;
    }
    assert!(failures > 0, "never ran out");
    e.engine.limit_space(None).unwrap();
    assert!(e.engine.is_current(), "joined");
}

/// Bob outranks Carol, so his version wins. Carol's removal and both sides' messages survive.
#[test]
fn split_heals_without_losing_anything() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert_together(&[&a, &b, &c, &d, &e]);

    let mut f = Peer::new(6);
    admit(&mut b, &mut [&mut f]);
    b.say("from bob's side");
    sync(&mut [&mut a, &mut b, &mut f]);
    a.say("from alice's side");
    sync(&mut [&mut a, &mut b, &mut f]);

    c.engine.remove(e.id()).unwrap();
    c.say("from carol's side");
    sync(&mut [&mut c, &mut d, &mut e]);
    d.say("from dave's side");
    sync(&mut [&mut c, &mut d]);

    // The two halves meet. Repeat as the running app would, admins in rank order.
    for _ in 0..4 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e, &mut f]);
        for admin in [&mut a, &mut b, &mut c] {
            if admin.engine.needs_repair().unwrap() {
                admin.engine.repair().unwrap();
                break;
            }
        }
    }
    assert_together(&[&a, &b, &c, &d, &f]);
    assert!(
        !a.engine.is_member(e.id()),
        "Carol's removal was applied again"
    );
    assert!(!e.engine.is_current());
    let everything = [
        "from alice's side",
        "from bob's side",
        "from carol's side",
        "from dave's side",
    ];
    for p in [&a, &b, &c, &d] {
        assert_eq!(sorted(p.texts()), everything);
    }
    // Frank joined on Bob's side during the split. Messages sent again go to everyone in the
    // group now, so he reads those too. See "Accepted weaknesses" in decision 0004.
    assert_eq!(sorted(f.texts()), everything);
    assert!(!e.texts().contains(&"from alice's side".to_string()));
}

/// An admin who has not heard they were demoted adds someone, then writes. The others ignore that
/// step, so they cannot place the message either.
#[test]
fn a_message_from_a_demoted_admin_still_arrives() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![]).unwrap();
    admit(&mut b, &mut [&mut Peer::new(5)]);
    b.say("unaware");
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c, &d]);
    for p in [&a, &b, &c, &d] {
        assert_eq!(p.texts(), ["unaware"]);
    }
}

/// A demoted admin wrote something for the group without Dave. He is still in it, so it waits.
#[test]
fn a_late_message_does_not_reach_someone_its_author_had_removed() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![]).unwrap();
    b.engine.remove(d.id()).unwrap();
    let post = b.say_and_find("not for dave");
    // Carol is on Bob's side at first, so her copy does not count for long.
    give(&b, &mut c);
    for post in b.engine.post_ids().unwrap() {
        b.confirmed(post);
    }
    assert_eq!(b.counts(), (0, 1, 0));
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c, &d]);
    assert!(d.texts().is_empty());
    assert!(!b.engine.messages().unwrap()[0].held, "still says waiting");
    assert_eq!(b.counts(), (1, 0, 0), "and so does /stats");
    // Carol still has it, but that does not help Alice.
    assert!(!b.engine.unconfirmed_posts().unwrap().contains(&post));
    b.confirmed(post);
    assert!(!b.engine.messages().unwrap()[0].held, "Alice needs it too");

    // Nor if Carol, who could read it, asks for it again.
    let mut b = b.restart_with_requests(&[c.id()], post);
    give(&b, &mut d);
    assert!(d.texts().is_empty());

    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!((a.texts(), c.texts()), (b.texts(), b.texts()));
    assert!(d.texts().is_empty());
}

/// Dave asks for a message on a version of the log that then loses. He must ask again.
#[test]
fn a_request_for_a_message_survives_a_second_split() {
    let [mut a, mut b, mut c, mut d] = four();
    let admins = vec![b.id(), c.id()];
    admit(&mut c, &mut [&mut Peer::new(5)]);
    give(&c, &mut d);
    a.engine.set_admins(admins).unwrap();
    a.say("hi");
    give(&a, &mut b);
    give(&a, &mut d);
    give(&d, &mut b);
    b.engine.repair().unwrap();
    give(&b, &mut d);
    assert!(d.engine.is_current() && d.texts().is_empty());
    // Alice has not seen Bob add Dave back, and now never will. Nobody else needs her message.
    a.engine.set_admins(vec![]).unwrap();
    a.engine.remove(c.id()).unwrap();
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
        // The same person is not added back twice in a row at once.
        for p in [&mut a, &mut b, &mut d] {
            p.wait(60);
            p.engine.catch_up().unwrap();
        }
    }
    assert_together(&[&a, &b, &d]);
    assert_eq!(d.texts(), ["hi"]);
}

/// Carol adds Erin while Bob, who outranks her, removes Dave. Alice hears from Bob first, and must
/// not go on thinking that Erin is a stranger.
#[test]
fn what_someone_may_see_is_worked_out_again() {
    let [mut a, mut b, mut c, d] = four();
    let mut e = Peer::new(5);
    let have = a.engine.step_ids().unwrap();
    b.engine.remove(d.id()).unwrap();
    admit(&mut c, &mut [&mut e]);
    give(&b, &mut a);
    let step = &a.engine.steps_missing_from(&have).unwrap()[0];
    assert!(!a.engine.may_send(e.id(), step));
    give(&c, &mut a);
    assert!(a.engine.may_send(e.id(), step));
}

/// Bob adds Erin before hearing that he was demoted, so nobody else counts her.
#[test]
fn someone_added_by_a_demoted_admin_is_told() {
    let [mut a, mut b, c, mut d] = four();
    let mut e = Peer::new(5);
    a.engine.set_admins(vec![]).unwrap();
    admit(&mut b, &mut [&mut e]);
    a.engine.remove(c.id()).unwrap();
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut d, &mut e]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &d]);
    assert!(!e.engine.is_current() && e.engine.send("anyone?").is_err());
    // She learns why, and nothing that happened later.
    let known = e.engine.step_ids().unwrap();
    let later = a.engine.steps_missing_from(&known).unwrap();
    assert_eq!(later.len(), 2, "removing Carol, and adding Bob back");
}

/// The step that demoted Bob came after one by Carol, whose steps alone do not beat his.
#[test]
fn someone_added_by_a_demoted_admin_is_told_after_other_steps() {
    let [mut a, mut b, mut c, d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    c.engine.remove(d.id()).unwrap();
    give(&c, &mut a);
    a.engine.set_admins(vec![c.id()]).unwrap();
    c.say("not for erin");
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut e]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c]);
    assert!(!e.engine.is_current(), "she is told");
    assert!(e.texts().is_empty());
}

/// Undoing a failed change can fail as well. The profile must still work later, and open again.
#[test]
fn a_disk_that_keeps_failing_does_no_lasting_harm() {
    let [mut a, mut b, c, d] = with_one_admin();
    b.engine.remove(d.id()).unwrap();
    a.engine.limit_space(Some(0)).unwrap();
    a.engine.undo_fails = true;
    let steps = b
        .engine
        .steps_missing_from(&a.engine.step_ids().unwrap())
        .unwrap();
    assert!(a.engine.receive(steps[0].clone()).is_err());
    assert!(a.engine.send("lost").is_err());
    a.engine.undo_fails = false;
    a.engine.limit_space(None).unwrap();
    a.say("works again");
    b.engine.set_address([9; 32], RELAY.into()).unwrap();
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut a);
    let a = a.restart();
    assert_together(&[&a, &b]);
}

/// Otherwise messages just seem to stop coming.
#[test]
fn a_full_disk_while_receiving_is_told_until_something_fits() {
    let [mut a, mut b, ..] = with_one_admin();
    b.say("before");
    give(&b, &mut a);
    assert!(!a.engine.cannot_keep());
    b.say("too much");
    let have = a.engine.post_ids().unwrap();
    let post = b.engine.posts_missing_from(&have).unwrap().remove(0);
    a.engine.limit_space(Some(0)).unwrap();
    // A full page or two may be left.
    while a.engine.receive(post.clone()).is_ok() {
        b.say(&"x".repeat(4000));
        give(&b, &mut a);
    }
    assert!(a.engine.cannot_keep());
    assert!(a.engine.try_to_keep().is_err());
    assert!(a.engine.cannot_keep());
    a.engine.limit_space(None).unwrap();
    // Even if nobody sends anything.
    a.engine.try_to_keep().unwrap();
    assert!(!a.engine.cannot_keep(), "the warning goes away");
    a.engine.limit_space(Some(0)).unwrap();
    while a.engine.receive(post.clone()).is_ok() {
        b.say(&"x".repeat(4000));
        let have = a.engine.post_ids().unwrap();
        for post in b.engine.posts_missing_from(&have).unwrap() {
            let _ = a.engine.receive(post);
        }
        if a.engine.cannot_keep() {
            break;
        }
    }
    assert!(a.engine.cannot_keep());
    a.engine.limit_space(None).unwrap();
    give(&b, &mut a);
    assert!(!a.engine.cannot_keep(), "or once something comes");
    assert_eq!(a.texts(), b.texts());
}

/// A request for a missed message must not be marked as made if the disk was too full to make it.
#[test]
fn requests_are_made_again_after_a_full_disk() {
    let [mut a, mut b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    a.say("hi");
    b.engine.set_address([9; 32], RELAY.into()).unwrap();
    admit(&mut b, &mut [&mut Peer::new(5)]);
    give(&b, &mut c);
    give(&a, &mut c);
    give(&c, &mut a);
    a.engine.repair().unwrap();
    // Fails only once Carol has noted what to ask for and is encrypting the request.
    let disk = tetherless_store::open(c.dir.path(), None).unwrap();
    let tip = a.engine.log_tip().unwrap().0;
    let tip: String = tip.iter().map(|b| format!("{b:02X}")).collect();
    let full = |event| {
        format!(
            "CREATE TRIGGER full_{event} BEFORE {event} ON openmls_group_data
             WHEN EXISTS (SELECT 1 FROM posts WHERE state = 3)
             AND (SELECT hex(value) FROM meta WHERE name = 'position') = '{tip}'
             BEGIN SELECT RAISE(ABORT, 'full'); END;"
        )
    };
    disk.execute_batch(&(full("INSERT") + &full("UPDATE")))
        .unwrap();
    let mut items = a
        .engine
        .steps_missing_from(&c.engine.step_ids().unwrap())
        .unwrap();
    items.extend(
        a.engine
            .posts_missing_from(&c.engine.post_ids().unwrap())
            .unwrap(),
    );
    let failed = items
        .into_iter()
        .filter(|i| c.engine.receive(i.clone()).is_err());
    assert!(failed.count() > 0, "never failed");
    disk.execute_batch("DROP TRIGGER full_INSERT; DROP TRIGGER full_UPDATE")
        .unwrap();
    drop(disk);
    give(&a, &mut c);
    give(&c, &mut a);
    give(&a, &mut c);
    assert_eq!(c.texts(), ["hi"]);
}

/// Running out of space is not the fault of whatever was arriving.
#[test]
fn a_full_disk_does_not_split_the_group() {
    let [mut a, mut b, mut c, mut d] = four();
    b.say("before");
    b.engine.remove(d.id()).unwrap();
    let have = a.engine.step_ids().unwrap();
    let removal = b.engine.steps_missing_from(&have).unwrap().remove(0);
    // Runs out a little later each time, until it all fits.
    let mut failures = 0;
    for pages in 0.. {
        a.engine.limit_space(Some(pages)).unwrap();
        match a.engine.receive(removal.clone()) {
            Ok(_) => break,
            Err(_) => failures += 1,
        }
        assert_eq!(a.engine.step_ids().unwrap(), have);
    }
    assert!(failures > 0, "never ran out");
    a.engine.limit_space(None).unwrap();
    give(&b, &mut a);
    a.engine.remove(c.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b]);
    assert_eq!(a.texts(), ["before"]);
    assert!(!a.engine.needs_repair().unwrap() && !a.engine.is_member(d.id()));
}

/// A message that could not be saved must not stop later ones being saved.
#[test]
fn sending_works_again_after_a_full_disk() {
    let [mut a, mut b, ..] = four();
    let reader = tetherless_store::open(a.dir.path(), None).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let count = "SELECT count(*) FROM posts";
    reader.query_row(count, [], |_| Ok(())).unwrap();
    assert!(a.engine.send("lost").is_err());
    drop(reader);
    a.say("saved");
    let mut a = a.restart();
    sync(&mut [&mut a, &mut b]);
    assert_eq!(
        (a.texts(), b.texts()),
        (vec!["saved".into()], vec!["saved".into()])
    );
}

/// Someone who joined on the losing side is brought across.
#[test]
fn newcomer_on_the_losing_side_is_kept() {
    let [mut a, mut b, mut c, d] = four();
    let mut e = Peer::new(5);
    admit(&mut c, &mut [&mut e]);
    a.engine.remove(d.id()).unwrap();
    assert!(!e.engine.will_be_added_back());
    sync(&mut [&mut a, &mut b, &mut c, &mut e]);
    // Asking for a new invite would be wrong advice, since it is refused.
    assert!(e.engine.will_be_added_back());
    let mut out = d;
    give_steps(&a, &mut out);
    assert!(!out.engine.is_member(out.id()) && !out.engine.will_be_added_back());
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut e]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c, &e]);
    assert!(!e.engine.will_be_added_back());
    e.say("made it");
    sync(&mut [&mut a, &mut b, &mut c, &mut e]);
    assert_eq!(b.texts(), ["made it"]);
}

#[test]
fn ten_people_join_at_once_through_two_admins() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut new: Vec<Peer> = (10..20).map(Peer::new).collect();
    let (first, second) = new.split_at_mut(5);
    // Both admins commit without seeing each other's step.
    admit(&mut b, &mut first.iter_mut().collect::<Vec<_>>());
    admit(&mut c, &mut second.iter_mut().collect::<Vec<_>>());
    for _ in 0..3 {
        let mut all: Vec<&mut Peer> = vec![&mut a, &mut b, &mut c, &mut d];
        all.extend(new.iter_mut());
        sync(&mut all);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    let mut all: Vec<&Peer> = vec![&a, &b, &c, &d];
    all.extend(new.iter());
    assert_together(&all);
    assert_eq!(a.engine.roster().unwrap().members().len(), 14);
}

#[test]
fn invites_work_once_and_expire() {
    let [mut a, ..] = four();
    let (mut e, mut f) = (Peer::new(5), Peer::new(6));
    let invite = a.engine.create_invite().unwrap();
    let e_package = e.engine.start_join(&invite).unwrap();
    let f_package = f.engine.start_join(&invite).unwrap();
    // Frank cannot pass off Erin's key package as his own.
    assert!(
        a.engine
            .check_join(f.id(), &invite.secret, &e_package)
            .is_err()
    );
    // Both ask at the same moment with the same invite: only one gets in.
    let one = a
        .engine
        .check_join(e.id(), &invite.secret, &e_package)
        .unwrap();
    let two = a
        .engine
        .check_join(f.id(), &invite.secret, &f_package)
        .unwrap();
    a.engine.admit(vec![one, two]).unwrap();
    assert!(a.engine.is_member(e.id()) && !a.engine.is_member(f.id()));
    assert!(
        a.engine
            .check_join(f.id(), &invite.secret, &f_package)
            .is_err()
    );

    let late = a.engine.create_invite().unwrap();
    a.engine.clock_offset = 25 * 60 * 60;
    assert!(
        a.engine
            .check_join(f.id(), &late.secret, &f_package)
            .is_err()
    );
}

/// An admin signs a step whose encrypted half is nonsense. Someone senior can replace it.
#[test]
fn unusable_step_from_a_dishonest_admin_is_replaced() {
    let [mut a, mut b, c, mut d] = four();
    let payload = c
        .engine
        .steps_missing_from(&Default::default())
        .unwrap()
        .into_iter()
        .find_map(|i| match i {
            Item::Step { payload, .. } => payload,
            _ => None,
        })
        .unwrap();
    let tip = {
        let Some(Item::Step { signed, .. }) = c
            .engine
            .steps_missing_from(&Default::default())
            .unwrap()
            .pop()
        else {
            panic!()
        };
        SignedHeader::decode(&signed).unwrap().header.id()
    };
    let header = Header::child(
        tip,
        c.id(),
        vec![Change::Remove(d.id())],
        Payload::hash(&payload),
    );
    let signed = c.engine.identity().sign_header(header).unwrap().encode();
    let bad = Item::Step {
        signed,
        payload: Some(payload),
    };
    for p in [&mut a, &mut b, &mut d] {
        p.engine.receive(bad.clone()).unwrap();
        assert!(!p.engine.is_current());
    }
    // The owner removes Carol, which also undoes the bad step. Bob cannot, though he outranks her.
    let denied = b.engine.remove(c.id()).unwrap_err();
    assert!(matches!(denied, Error::Denied(Denied::NotRemovable)));
    a.engine.remove(c.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut d]);
    b.say("sorted");
    sync(&mut [&mut a, &mut b, &mut d]);
    for _ in 0..2 {
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
        sync(&mut [&mut a, &mut b, &mut d]);
    }
    assert_together(&[&a, &b, &d]);
    assert_eq!(d.texts(), ["sorted"]);
}

#[test]
fn everything_survives_a_restart() {
    let [mut a, mut b, ..] = four();
    a.say("before");
    sync(&mut [&mut a, &mut b]);
    let (mut a, mut b) = (a.restart(), b.restart());
    assert_eq!(b.texts(), ["before"]);
    a.say("after");
    b.say("reply");
    sync(&mut [&mut a, &mut b]);
    assert_eq!(sorted(a.texts()), ["after", "before", "reply"]);
    assert_eq!(sorted(b.texts()), ["after", "before", "reply"]);
}

#[test]
fn carried_messages_expire_and_stay_gone() {
    let [mut a, mut b, mut c, _d] = four();
    a.say("old news");
    give(&a, &mut b);
    b.engine.clock_offset = 8 * 24 * 60 * 60;
    b.engine.expire().unwrap();
    assert!(
        b.engine
            .posts_missing_from(&Default::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(b.texts(), ["old news"], "readable history stays");
    // Alice still has the ciphertext, but Bob does not take it back.
    assert!(
        give(&a, &mut b)
            .iter()
            .all(|i| !matches!(i, Item::Post { .. }))
    );
    give(&a, &mut c);
    assert_eq!(c.texts(), ["old news"]);
}

#[test]
fn nothing_readable_is_passed_on_or_stored() {
    let secret = "a very recognisable secret message";
    let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    let [mut a, mut b, ..] = four();
    a.say(secret);
    let sent = give(&a, &mut b);
    assert!(b.texts().contains(&secret.to_string()));
    for item in &sent {
        let (Item::Post { body, .. } | Item::Step { signed: body, .. }) = item else {
            continue;
        };
        assert!(!has(body, secret.as_bytes()) && !has(body, RELAY.as_bytes()));
    }
    assert!(
        sent.iter().any(|i| matches!(i, Item::Post { .. })),
        "something was checked"
    );
    for p in [&a, &b] {
        for file in std::fs::read_dir(p.dir.path()).unwrap() {
            let file = file.unwrap().path();
            // The lock file is always empty, and cannot be read while the profile is open.
            if file.is_dir() || file.metadata().unwrap().len() == 0 {
                continue;
            }
            let bytes = std::fs::read(file).unwrap();
            assert!(!has(&bytes, secret.as_bytes()) && !has(&bytes, RELAY.as_bytes()));
        }
    }
}

#[test]
fn tampered_items_are_refused() {
    let [mut a, mut b, _c, _d] = four();
    a.say("original");
    let Some(Item::Post { step, mut body }) = a
        .engine
        .posts_missing_from(&b.engine.post_ids().unwrap())
        .unwrap()
        .pop()
    else {
        panic!()
    };
    let last = body.len() - 1;
    body[last] ^= 1;
    b.engine.receive(Item::Post { step, body }).unwrap();
    assert!(b.texts().is_empty());
    // The real one still gets through afterwards.
    give(&a, &mut b);
    assert_eq!(b.texts(), ["original"]);

    let Some(Item::Step {
        signed,
        payload: Some(mut p),
    }) = a
        .engine
        .steps_missing_from(&Default::default())
        .unwrap()
        .pop()
    else {
        panic!()
    };
    p[100] ^= 1;
    assert!(
        b.engine
            .receive(Item::Step {
                signed,
                payload: Some(p)
            })
            .is_err()
    );
}

/// Even with a request that is properly signed, a removed member is not let back in.
#[test]
fn removed_member_gets_nothing_and_cannot_rejoin() {
    let [mut a, mut b, _c, mut d] = four();
    a.engine.remove(d.id()).unwrap();
    a.say("secret");
    give(&a, &mut b);
    let steps = a
        .engine
        .steps_missing_from(&d.engine.step_ids().unwrap())
        .unwrap();
    assert!(
        steps.iter().all(|s| a.engine.may_send(d.id(), s)),
        "his own removal"
    );
    assert!(!a.engine.may_post(d.id()) && b.engine.may_post(a.id()));
    for post in a.engine.posts_missing_from(&Default::default()).unwrap() {
        assert!(!a.engine.may_send(d.id(), &post));
    }

    let tip = a.engine.log_tip().unwrap();
    let mls = {
        let mut e = Peer::new(9);
        e.engine
            .start_join(&a.engine.create_invite().unwrap())
            .unwrap()
    };
    let request = d.engine.identity().sign_rejoin(tip, mls).unwrap();
    a.engine.receive(Item::Rejoin(request)).unwrap();
    assert!(!a.engine.needs_repair().unwrap());

    // Nor does he see what happens after he left.
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    let after = a
        .engine
        .steps_missing_from(&b.engine.step_ids().unwrap())
        .unwrap();
    assert_eq!(after.len(), 1);
    assert!(!a.engine.may_send(d.id(), &after[0]));
    let all = a.engine.step_ids().unwrap().len();
    assert_eq!(
        a.engine.step_ids_for(d.id()).unwrap().len(),
        all - 3,
        "not the first two or the last"
    );
    sync(&mut [&mut a, &mut d]);
    assert!(!d.texts().contains(&"secret".to_string()));
}

/// Someone else reading the database file stops SQLite from saving, much like a full disk would.
#[test]
fn a_failed_save_leaves_nothing_half_done() {
    let [mut a, mut b, ..] = four();
    sync(&mut [&mut a, &mut b]);
    a.engine.take_outbox();
    a.say("hello");
    let item = a.engine.take_outbox().remove(0);
    let (_, _) = (b.engine.take_outbox(), b.engine.take_events());

    let other = tetherless_store::open(b.dir.path(), None).unwrap();
    other.execute_batch("BEGIN").unwrap();
    other
        .query_row("SELECT count(*) FROM posts", [], |_| Ok(()))
        .unwrap();
    assert!(b.engine.receive(item.clone()).is_err());
    assert!(b.engine.take_outbox().is_empty() && b.engine.take_events().is_empty());
    assert!(b.texts().is_empty());
    drop(other);

    // The same item works once saving does, and both people can carry on.
    b.engine.receive(item).unwrap();
    assert_eq!(b.texts(), ["hello"]);
    b.say("reply");
    sync(&mut [&mut a, &mut b]);
    assert_eq!(a.texts(), ["hello", "reply"]);
}

/// A few old steps from someone who has been removed are kept, since they may say what became of a
/// channel. The rest are ignored, so they cannot fill anyone's disk.
#[test]
fn most_old_dated_steps_from_a_removed_admin_are_ignored() {
    let [mut a, b, _c, d] = four();
    let old = a.engine.log_tip().unwrap();
    let step = |n: u8| Item::Step {
        signed: b
            .engine
            .identity()
            .sign_header(Header::child(old, b.id(), vec![], [n; 32]))
            .unwrap()
            .encode(),
        payload: None,
    };
    // One arrives while Bob is still an admin, so it is kept. The owner's own work wins.
    a.engine.remove(d.id()).unwrap();
    a.engine.receive(step(0)).unwrap();
    a.engine.remove(b.id()).unwrap();
    a.engine.take_outbox();
    for n in 1..100 {
        a.engine.receive(step(n)).unwrap();
    }
    let passed_on = a.engine.take_outbox();
    let passed_on = passed_on.iter().filter(|i| matches!(i, Item::Step { .. }));
    assert_eq!(passed_on.count(), MAX_LOST_EACH - 1);
    let a = a.restart();
    assert!(a.engine.is_current() && !a.engine.is_member(b.id()));
}

// Limits on junk and storage

/// The most messages one person can have stored in a week.
const SHARE: u32 = 10_000;

/// Changes a post as someone passing it on could. Its key is still found, but it cannot be read.
fn damaged(post: &Item) -> Item {
    let mut post = post.clone();
    let Item::Post { body, .. } = &mut post else {
        panic!("not a post");
    };
    *body.last_mut().unwrap() ^= 1;
    post
}

impl Peer {
    /// Sends a message and returns the post, without giving it to anyone.
    fn write(&mut self, text: &str) -> Item {
        self.engine.take_outbox();
        self.say(text);
        self.engine.take_outbox().remove(0)
    }

    fn wait(&mut self, seconds: u64) {
        self.engine.clock_offset += seconds;
        self.engine.expire().unwrap();
    }

    /// Restarts with this many stored posts that nobody could read, or that `author` wrote.
    fn restart_with_posts(self, count: u32, author: Option<MemberId>) -> Self {
        let mut db = tetherless_store::open(self.dir.path(), None).unwrap();
        let step = self.engine.log_tip().unwrap();
        let tx = db.transaction().unwrap();
        for n in 0..count {
            let mut id = [7; 32];
            id[..4].copy_from_slice(&n.to_be_bytes());
            tx.execute(
                "INSERT INTO posts (id, step, body, received, state) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, step.0, [7u8; 9], self.engine.now() as i64, 3],
            )
            .unwrap();
        }
        if let Some(author) = author {
            tx.execute("UPDATE posts SET author = ?1, state = 1", [author.0])
                .unwrap();
        }
        tx.commit().unwrap();
        drop(db);
        self.restart()
    }
}

/// Someone away for months in a quiet group misses everything that expired in the meantime.
#[test]
fn someone_who_missed_thousands_of_messages_can_read_new_ones() {
    let [mut a, _b, _c, mut d] = four();
    for n in 0..2_100 {
        a.write(&n.to_string());
    }
    let new = a.write("new");
    d.engine.receive(new).unwrap();
    assert_eq!(d.texts(), ["new"]);
    let next = a.write("next");
    d.engine.receive(next).unwrap();
    assert_eq!(d.texts(), ["new", "next"]);
}

/// Looking that far ahead is slow, so fake messages must not make us do it for each one.
#[test]
fn fake_messages_cannot_keep_us_looking_far_ahead() {
    let [mut a, _b, _c, mut d] = four();
    for n in 0..2_100 {
        a.write(&n.to_string());
    }
    let real = a.write("real");
    d.engine.receive(damaged(&real)).unwrap();
    d.engine.receive(real).unwrap();
    assert!(d.texts().is_empty(), "too soon after the fake one");
    d.wait(60);
    d.engine.catch_up().unwrap();
    assert_eq!(d.texts(), ["real"]);
}

/// Whoever fills our storage must not stop everyone else's messages.
#[test]
fn full_storage_does_not_stop_other_messages() {
    let [mut a, _b, _c, d] = four();
    let mut d = d.restart_with_posts(50_000, None);
    let hello = a.write("hello");
    assert!(d.engine.receive(hello).unwrap().is_some());
    assert_eq!(d.texts(), ["hello"]);
    // More junk is neither kept nor passed on.
    d.engine.take_outbox();
    let junk = damaged(&a.write("junk"));
    let had = d.engine.post_ids().unwrap();
    assert!(matches!(d.engine.receive(junk), Err(Error::Full)));
    assert_eq!(d.engine.post_ids().unwrap(), had);
    assert!(d.engine.take_outbox().is_empty());
}

#[test]
fn one_member_cannot_take_more_than_their_share() {
    let [mut a, _b, mut c, d] = four();
    let mut d = d.restart_with_posts(SHARE, Some(c.id()));
    d.engine.take_outbox();
    let extra = c.write("too many");
    assert!(matches!(d.engine.receive(extra.clone()), Err(Error::Full)));
    assert!(d.texts().is_empty() && d.engine.take_outbox().is_empty());
    assert!(!d.engine.take_ask_again(), "there is still no room");
    d.engine.receive(a.write("hello")).unwrap();
    assert_eq!(d.texts(), ["hello"]);
    // It was not used up by refusing it, so it can still arrive when there is room.
    d.wait(8 * DAY);
    assert!(d.engine.take_ask_again(), "asks peers what we lack");
    d.engine.receive(extra).unwrap();
    assert_eq!(sorted(d.texts()), ["hello", "too many"]);
    assert!(d.engine.reused_keys.is_empty());
}

/// Each request is far larger than a piece of junk, and everyone in the group makes one.
#[test]
fn junk_does_not_cause_a_flood_of_requests() {
    let [mut a, _b, _c, mut d] = four();
    d.engine.take_outbox();
    let mut requests = 0;
    for n in 0..40 {
        let junk = damaged(&a.write(&n.to_string()));
        let id = junk.post_id();
        d.engine.receive(junk).unwrap();
        d.engine.catch_up().unwrap();
        requests += d
            .engine
            .take_outbox()
            .iter()
            .filter(|i| i.post_id() != id)
            .count();
        d.wait(1);
    }
    // Three in these 40 seconds, or a few more if the disk is slow.
    assert!((1..=6).contains(&requests), "made {requests} requests");
    // The rest are asked for together, once enough time has passed.
    d.wait(2 * 60 * 60);
    d.engine.catch_up().unwrap();
    assert_eq!(d.engine.take_outbox().len(), 1);
    sync(&mut [&mut a, &mut d]);
    assert_eq!(d.texts().len(), 40, "and all of them are sent again");
}

/// We will never have a step we ignore on purpose, so asking for it again would go on for ever.
#[test]
fn a_message_on_an_ignored_step_does_not_make_us_ask_again() {
    let [mut a, b, _c, _d] = four();
    let old = a.engine.log_tip().unwrap();
    a.engine.remove(b.id()).unwrap();
    let ignored = b
        .engine
        .identity()
        .sign_header(Header::child(old, b.id(), vec![], [1; 32]))
        .unwrap();
    let post = |step| Item::Post {
        step,
        body: vec![1; 9],
    };
    let step = ignored.header.id();
    assert!(matches!(
        a.engine.receive(post(step)),
        Err(Error::OutOfOrder)
    ));
    a.engine
        .receive(Item::Step {
            signed: ignored.encode(),
            payload: None,
        })
        .unwrap();
    assert_eq!(a.engine.receive(post(step)).unwrap(), None);
}

/// A clock that was far ahead must not keep old keys for much longer than a week.
#[test]
fn a_clock_that_was_ahead_does_not_keep_old_keys() {
    let [mut a, mut b, c, mut d] = with_one_admin();
    a.say("late");
    let late = a.engine.posts_missing_from(&Default::default()).unwrap();
    b.engine.remove(c.id()).unwrap();
    d.engine.clock_offset = 365 * DAY;
    let have = d.engine.step_ids().unwrap();
    for step in b.engine.steps_missing_from(&have).unwrap() {
        d.engine.receive(step).unwrap();
    }
    // Now the clock is put right. After a day we believe it.
    d.engine.clock_offset = 0;
    tidy(&mut d);
    days_pass(&mut d, 10);
    for post in late {
        d.engine.receive(post).unwrap();
    }
    assert!(d.texts().is_empty(), "the keys are gone");
}

/// Someone who was removed can be invited back, with the profile they already have.
#[test]
fn a_removed_person_can_be_invited_back() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let invite = a.engine.create_invite().unwrap();
    let package = d.engine.start_join(&invite).unwrap();
    let asked = a.engine.check_join(d.id(), &invite.secret, &package);
    assert!(matches!(asked, Err(Error::BadInvite)), "still a member");
    a.engine.remove(d.id()).unwrap();
    a.say("while away");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!d.engine.is_current());
    let mut other = Peer::new(9);
    other.engine.create_community().unwrap();
    let elsewhere = other.engine.create_invite().unwrap();
    assert!(d.engine.start_join(&elsewhere).is_err(), "one community");

    let package = d.engine.start_join(&invite).unwrap();
    let old = a.engine.check_join(d.id(), &invite.secret, &package);
    assert!(matches!(old, Err(Error::BadInvite)), "from before that");
    let invite = a.engine.create_invite().unwrap();
    let package = d.engine.start_join(&invite).unwrap();
    let mut d = d.restart();
    let asked = a.engine.check_join(d.id(), &invite.secret, &package);
    a.engine.admit(vec![asked.unwrap()]).unwrap();
    d.engine.set_address([4; 32], RELAY.into()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
    a.say("welcome back");
    d.say("thanks");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(sorted(d.texts()), ["before", "thanks", "welcome back"]);
    assert_eq!(a.texts().len(), 4);
    assert!(!a.engine.needs_repair().unwrap());
}

/// Dave wrote something, and was then removed by the owner.
fn one_removed() -> [Peer; 4] {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(d.engine.deletes_at().unwrap(), None);
    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.engine.is_removed());
    [a, b, c, d]
}

/// Whether nothing is left of any group. Looks at every table, so one that is added later counts.
fn is_empty(peer: &Peer) -> bool {
    let db = tetherless_store::open(peer.dir.path(), None).unwrap();
    let find = "SELECT name FROM sqlite_schema WHERE type = 'table'";
    let mut find = db.prepare(find).unwrap();
    let tables = find.query_map([], |r| r.get::<_, String>(0)).unwrap();
    // `deleted` only has hashes, so that what they deleted stays gone if they come back.
    let kept = [
        "meta",
        "deleted",
        "sqlite_sequence",
        "openmls_sqlite_storage_migrations",
    ];
    let mut tables = tables
        .map(Result::unwrap)
        .filter(|t| !kept.contains(&t.as_str()));
    let count = |t: String| -> i64 {
        db.query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))
            .unwrap()
    };
    let group = "SELECT count(*) FROM meta WHERE name IN
                 ('position', 'group', 'joined', 'joining', 'invited', 'removed', 'resend', 'started_at')";
    let group: i64 = db.query_row(group, [], |r| r.get(0)).unwrap();
    tables.all(|t| count(t) == 0) && group == 0
}

#[test]
fn a_removed_persons_chat_is_deleted_after_a_week() {
    let [mut a, _b, _c, mut d] = one_removed();
    let until = d.engine.deletes_at().unwrap().unwrap();
    d.engine.delete_when_due(true).unwrap();
    d.engine.clock_offset += 7 * DAY - 10 * 60;
    // Restarting does not start the week again.
    let mut d = d.restart();
    d.engine.clock_offset = 7 * DAY - 10 * 60;
    assert_eq!(d.engine.deletes_at().unwrap(), Some(until));
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.texts(), ["before"]);
    assert!(!is_empty(&d));

    d.engine.take_events();
    d.engine.clock_offset += 20 * 60;
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.engine.take_events(), [Event::Deleted]);
    assert!(d.texts().is_empty() && is_empty(&d));
    assert!(d.engine.roster().is_none() && d.engine.community().is_none());
    assert!(d.engine.contacts().unwrap().is_empty());

    // Still the same person, who can come back.
    let me = d.id();
    let mut d = d.restart();
    assert_eq!(d.id(), me);
    d.engine.set_address([4; 32], RELAY.into()).unwrap();
    admit(&mut a, &mut [&mut d]);
    a.say("welcome back");
    d.say("thanks");
    sync(&mut [&mut a, &mut d]);
    assert_eq!(sorted(d.texts()), ["thanks", "welcome back"]);
    assert_eq!(sorted(a.texts()), ["before", "thanks", "welcome back"]);
    assert!(d.engine.reused_keys.is_empty() && a.engine.reused_keys.is_empty());
}

#[test]
fn someone_let_back_in_keeps_their_chat() {
    let [mut a, mut b, mut c, mut d] = one_removed();
    (a.engine.clock_offset, d.engine.clock_offset) = (6 * DAY, 6 * DAY);
    admit(&mut a, &mut [&mut d]);
    assert_eq!(d.engine.deletes_at().unwrap(), None);
    assert!(matches!(d.engine.delete_group(), Err(Error::Behind)));
    d.engine.clock_offset += 2 * DAY;
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.texts(), ["before"]);

    // The next removal gets a week of its own.
    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.texts(), ["before"]);
}

/// The owner takes away Bob's role at the moment that he removes Carol.
#[test]
fn an_undone_removal_deletes_nothing() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    c.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut c);
    assert!(c.engine.is_removed());
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!c.engine.is_removed());
    assert_eq!(c.engine.deletes_at().unwrap(), None);
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    c.engine.clock_offset += 8 * DAY;
    c.engine.delete_when_due(true).unwrap();
    assert_eq!(c.texts(), ["before"]);
    assert_together(&[&a, &b, &c, &d]);
}

#[test]
fn a_deleted_chat_leaves_room_for_another_group() {
    let [_a, _b, _c, mut d] = one_removed();
    assert!(d.engine.create_community().is_err());
    let [mut other, mut friend] = [8, 9].map(Peer::new);
    other.engine.create_community().unwrap();
    let elsewhere = other.engine.create_invite().unwrap();
    assert!(d.engine.start_join(&elsewhere).is_err());
    d.engine.delete_group().unwrap();
    assert!(is_empty(&d));
    assert!(d.engine.delete_group().is_err(), "nothing is left");
    admit(&mut other, &mut [&mut d]);
    d.say("hi");
    sync(&mut [&mut other, &mut d]);
    assert_eq!(other.texts(), ["hi"]);

    // Or one of their own.
    other.engine.remove(d.id()).unwrap();
    give(&other, &mut d);
    d.engine.delete_group().unwrap();
    d.engine.create_community().unwrap();
    admit(&mut d, &mut [&mut friend]);
    friend.say("new");
    sync(&mut [&mut d, &mut friend]);
    assert_eq!(d.texts(), ["new"]);
}

/// Lets everyone talk, and the admins do what is asked of them, until nothing is left to do.
fn settle(group: &mut [&mut Peer]) {
    for _ in 0..6 {
        sync(group);
        let mut admins: Vec<_> = group.iter_mut().collect();
        admins.sort_by_key(|p| p.engine.my_rank());
        let waits = |p: &&mut &mut Peer| p.engine.needs_repair().unwrap();
        match admins.into_iter().find(waits) {
            Some(admin) => admin.engine.repair().unwrap(),
            None => return,
        }
    }
    panic!("never settles");
}

fn leave_of(peer: &Peer) -> Item {
    let mut all = peer.engine.leaves_missing_from(&BTreeMap::new());
    assert_eq!(all.len(), 1);
    all.pop().unwrap()
}

#[test]
fn a_member_can_leave_and_keep_the_chat() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.leave(true).unwrap();
    let parting = d.engine.parting().unwrap().unwrap();
    assert!(parting.keep && !parting.told && !parting.done);
    assert!(matches!(d.engine.send("still here"), Err(Error::Left)));
    assert!(!d.engine.is_in() && !d.engine.is_current());
    // From the moment they hear of it, nobody sends them anything or takes it from them.
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.engine.parting().unwrap().unwrap().told);
    a.say("after");
    for p in [&a, &b, &c] {
        assert!(p.engine.is_leaving(d.id()) && p.engine.is_member(d.id()));
        assert!(!p.engine.may_post(d.id()) && !p.engine.shares_with(d.id()));
    }
    for post in a.engine.posts_missing_from(&BTreeSet::new()).unwrap() {
        assert!(!a.engine.may_send(d.id(), &post));
    }
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c]);
    assert!(!a.engine.is_member(d.id()) && a.engine.leaves().is_empty());
    assert_eq!(b.texts(), ["before", "after"]);
    // It is theirs to keep, unlike what someone else took them out of.
    let mut d = d.restart();
    assert!(d.engine.parting().unwrap().unwrap().done);
    d.engine.clock_offset += 100 * DAY;
    d.engine.expire().unwrap();
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.texts(), ["before"]);
    assert_eq!(d.engine.deletes_at().unwrap(), None);
    assert!(d.engine.to_dial().unwrap().is_empty());
    d.engine.delete_kept_chat().unwrap();
    assert!(is_empty(&d) && !d.engine.has_left());
    d.engine.create_community().unwrap();
}

#[test]
fn a_member_can_leave_and_delete_the_chat() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.leave(false).unwrap();
    assert!(d.texts().is_empty(), "at once");
    let mut d = d.restart();
    assert!(d.texts().is_empty() && d.engine.has_left());
    // What others had still to send does not bring it back.
    a.say("after");
    for item in a.engine.posts_missing_from(&BTreeSet::new()).unwrap() {
        assert_eq!(d.engine.receive(item).unwrap(), None);
    }
    assert!(d.texts().is_empty());
    d.engine.delete_when_due(true).unwrap();
    assert!(!is_empty(&d), "the others still have to hear of it");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&d) && !d.engine.has_left());
}

/// They may change their mind about the chat before anyone has heard that they left.
#[test]
fn a_kept_chat_can_be_deleted_before_anyone_heard() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("before");
    give(&a, &mut d);
    d.engine.leave(true).unwrap();
    d.engine.delete_kept_chat().unwrap();
    assert!(d.texts().is_empty() && !is_empty(&d));
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&d));
    assert_together(&[&a, &b, &c]);
}

#[test]
fn the_owner_cannot_leave() {
    let [mut a, ..] = four();
    assert!(matches!(a.engine.leave(true), Err(Error::OwnerStays)));
    assert!(a.engine.is_current());
}

/// Another admin's app may not take them out, as no admin may remove another.
#[test]
fn only_the_owners_app_lets_an_admin_go() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.leave(true).unwrap();
    sync(&mut [&mut b, &mut c, &mut d]);
    assert!(c.engine.is_leaving(b.id()));
    assert!(!c.engine.needs_repair().unwrap() && !d.engine.needs_repair().unwrap());
    c.say("meanwhile");
    // It reaches the owner through the others, after the one who left is gone.
    drop(b);
    settle(&mut [&mut a, &mut c, &mut d]);
    assert_together(&[&a, &c, &d]);
    assert_eq!(a.engine.roster().unwrap().members().len(), 3);
    assert_eq!(a.texts(), ["meanwhile"]);
}

/// Whoever leaves while offline, and the members who hear it, all have to remember it.
#[test]
fn leaving_waits_for_an_admin_however_long_it_takes() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.engine.leave(true).unwrap();
    let mut d = d.restart();
    assert!(!d.engine.parting().unwrap().unwrap().told);
    // Only another ordinary member is there.
    sync(&mut [&mut c, &mut d]);
    assert!(d.engine.parting().unwrap().unwrap().told);
    let id = d.id();
    drop(d);
    let mut c = c.restart();
    assert!(c.engine.is_leaving(id) && !c.engine.needs_repair().unwrap());
    c.engine.clock_offset += 20 * DAY;
    settle(&mut [&mut b, &mut c]);
    assert!(!b.engine.is_member(id));
    settle(&mut [&mut a, &mut b, &mut c]);
    assert_together(&[&a, &b, &c]);
}

/// What they signed once must not take them out again after they came back.
#[test]
fn a_request_to_leave_works_for_one_stay_only() {
    let [mut a, mut b, mut c, mut d] = four();
    d.engine.leave(true).unwrap();
    let old = leave_of(&d);
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    admit(&mut a, &mut [&mut d]);
    assert!(!d.engine.has_left() && d.engine.parting().unwrap().is_none());
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    for p in [&mut a, &mut b, &mut c] {
        p.engine.receive(old.clone()).unwrap();
        assert!(!p.engine.is_leaving(d.id()) && !p.engine.needs_repair().unwrap());
    }
    d.say("back");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(a.texts(), ["back"]);
    // But they can leave again.
    d.engine.leave(true).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c]);
    assert!(!a.engine.is_member(d.id()));
}

/// Nobody can make it look as if someone else wants to go.
#[test]
fn a_request_to_leave_must_be_signed_by_them() {
    let [mut a, _b, mut c, d] = four();
    c.engine.leave(true).unwrap();
    let Item::Leave(signed) = leave_of(&c) else {
        panic!()
    };
    // The same bytes with Dave's key in place of Carol's.
    let mut bytes = postcard::to_allocvec(&signed).unwrap();
    let [carol, dave] = [&c, &d].map(|p| p.engine.identity().public_key().to_vec());
    let at = bytes.windows(carol.len()).position(|w| w == carol).unwrap();
    bytes[at..at + dave.len()].copy_from_slice(&dave);
    let forged: tetherless_core::Leave = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(forged.member(), d.id());
    a.engine.receive(Item::Leave(forged)).unwrap();
    assert!(!a.engine.is_leaving(d.id()) && !a.engine.needs_repair().unwrap());
    // Nor does one for another group count.
    let mut other = Peer::new(8);
    other.engine.create_community().unwrap();
    let foreign = tetherless_core::Leave {
        community: other.engine.community().unwrap(),
        ..signed
    };
    let foreign = d.engine.identity().sign_leave(foreign).unwrap();
    a.engine.receive(Item::Leave(foreign)).unwrap();
    assert!(!a.engine.is_leaving(d.id()));
}

/// The owner changes something at the same moment as an admin's app takes them out, so that step loses.
#[test]
fn someone_who_leaves_during_a_split_is_still_taken_out() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.engine.leave(true).unwrap();
    give(&d, &mut b);
    b.engine.repair().unwrap();
    assert!(!b.engine.is_member(d.id()));
    give(&b, &mut d);
    assert!(d.engine.parting().unwrap().unwrap().done);
    a.engine.make_channel("plans").unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c]);
    assert!(!a.engine.is_member(d.id()));
    assert!(d.engine.parting().unwrap().unwrap().done);
    assert!(d.engine.has_left());
}

/// An admin lets someone in, they leave, and only then does the group hear of a change by the owner that
/// makes the admin's step lose. They must not be brought along.
#[test]
fn someone_on_the_losing_side_who_left_is_not_brought_back() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    a.engine.make_channel("plans").unwrap();
    e.engine.leave(true).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert_together(&[&a, &b, &c, &d]);
    assert!(!a.engine.is_member(e.id()) && e.engine.has_left());
}

/// They left, and nobody has taken them out yet. An invite is then all it takes to stay.
#[test]
fn someone_can_come_back_before_anyone_took_them_out() {
    for keep in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("before");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        d.engine.leave(keep).unwrap();
        let old = leave_of(&d);
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        let invite = a.engine.create_invite().unwrap();
        d.engine.start_join(&invite).unwrap();
        // The network does these two once they are connected.
        d.engine.come_back().unwrap();
        a.engine.expect_back(d.id());
        assert!(!d.engine.has_left() && !a.engine.needs_repair().unwrap());
        let mut d = d.restart();
        for item in d.engine.rejoin_requests() {
            a.engine.receive(item).unwrap();
        }
        a.engine.repair().unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_together(&[&a, &b, &c, &d]);
        for p in [&mut a, &mut b, &mut c] {
            p.engine.receive(old.clone()).unwrap();
            assert!(!p.engine.is_leaving(d.id()));
        }
        d.say("back");
        a.say("welcome");
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        let expected = match keep {
            true => vec!["back", "before", "welcome"],
            false => vec!["back", "welcome"],
        };
        assert_eq!(sorted(d.texts()), expected);
    }
}

/// One admin has only heard that Dave leaves, and takes him out while another lets him come back. He
/// stays, whoever is more senior and whatever arrives first.
#[test]
fn someone_who_came_back_is_not_taken_out_by_another_admin() {
    for senior_takes_them_out in [true, false] {
        for hears_first in [true, false] {
            let [mut a, mut b, mut c, mut d] = four();
            d.engine.leave(true).unwrap();
            let (taker, inviter) = match senior_takes_them_out {
                true => (&mut b, &mut c),
                false => (&mut c, &mut b),
            };
            taker.engine.receive(leave_of(&d)).unwrap();
            taker.engine.repair().unwrap();
            assert!(!taker.engine.is_member(d.id()));
            let invite = inviter.engine.create_invite().unwrap();
            d.engine.start_join(&invite).unwrap();
            d.engine.come_back().unwrap();
            inviter.engine.expect_back(d.id());
            for item in d.engine.rejoin_requests() {
                inviter.engine.receive(item).unwrap();
            }
            if hears_first {
                give_steps(taker, inviter);
                assert!(!inviter.engine.is_member(d.id()));
            }
            inviter.engine.repair().unwrap();
            assert!(inviter.engine.is_member(d.id()));
            give(inviter, &mut d);
            assert!(d.engine.is_current() && !d.engine.has_left());
            settle(&mut [&mut a, &mut b, &mut c, &mut d]);
            assert_together(&[&a, &b, &c, &d]);
            assert!(a.engine.is_member(d.id()) && !a.engine.is_leaving(d.id()));
            d.say("back");
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            assert_eq!(a.texts(), ["back"]);
            // It counted once. The next time they leave, they are out.
            d.engine.leave(false).unwrap();
            settle(&mut [&mut a, &mut b, &mut c, &mut d]);
            assert!(!a.engine.is_member(d.id()) && d.engine.parting().unwrap().unwrap().done);
        }
    }
}

/// An admin who removes them means it, also if they had left and are coming back.
#[test]
fn coming_back_does_not_undo_a_removal() {
    for hears_first in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        d.engine.leave(true).unwrap();
        b.engine.remove(d.id()).unwrap();
        let invite = c.engine.create_invite().unwrap();
        d.engine.start_join(&invite).unwrap();
        d.engine.come_back().unwrap();
        c.engine.expect_back(d.id());
        for item in d.engine.rejoin_requests() {
            c.engine.receive(item).unwrap();
        }
        if hears_first {
            give_steps(&b, &mut c);
        }
        let _ = c.engine.repair();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!([&a, &b, &c].iter().all(|p| !p.engine.is_member(d.id())));
        assert!(d.engine.is_removed());
    }
}

/// What leaving makes void must stay so for everyone, also for an app that joined after they were out.
#[test]
fn a_request_from_before_they_left_lets_nobody_in() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    a.engine.make_channel("plans").unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert!(a.engine.is_member(e.id()));
    e.engine.leave(true).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert!(!a.engine.is_member(e.id()) && !a.engine.may_post(e.id()));
    let mut f = Peer::new(6);
    admit(&mut a, &mut [&mut f]);
    a.engine.set_admins(vec![b.id(), c.id(), f.id()]).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut f]);
    assert!(!f.engine.may_post(e.id()));
    let tip = f.engine.log_tip().unwrap();
    let db = tetherless_store::open(e.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let package = key_package(&mls, e.engine.identity()).unwrap();
    let asks = e.engine.identity().sign_rejoin(tip, package).unwrap();
    f.engine.receive(Item::Rejoin(asks)).unwrap();
    assert!(!f.engine.needs_repair().unwrap());
    settle(&mut [&mut a, &mut b, &mut c, &mut d, &mut f]);
    assert!(!a.engine.is_member(e.id()));
}

/// A split left Erin out, and she leaves before an admin adds her again. Only Bob hears it from her.
#[test]
fn someone_a_split_left_out_can_leave_too() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    a.engine.make_channel("plans").unwrap();
    give_steps(&a, &mut b);
    give(&b, &mut c);
    give(&b, &mut e);
    for item in e.engine.rejoin_requests() {
        c.engine.receive(item).unwrap();
    }
    e.engine.leave(true).unwrap();
    // Her app goes on calling until someone knows, or she would be added again.
    assert!(!e.engine.parting().unwrap().unwrap().done);
    assert!(!e.engine.to_dial().unwrap().is_empty());
    e.engine.delete_kept_chat().unwrap();
    assert!(!is_empty(&e));
    assert!(b.engine.hears_of_leaving(e.id()));
    b.engine.receive(leave_of(&e)).unwrap();
    assert!(b.engine.leaves().contains_key(&e.id()));
    e.engine.others_have_leaves(&b.engine.leaves()).unwrap();
    assert!(e.engine.parting().unwrap().unwrap().done);
    e.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&e));
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(e.id()));
}

/// Nobody waits any more for someone whom a split left out and who then left, so those who shared their
/// address with them move.
#[test]
fn an_address_is_renewed_if_someone_a_split_left_out_leaves() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    sync(&mut [&mut b, &mut c]);
    a.engine.make_channel("plans").unwrap();
    give_steps(&a, &mut c);
    give_steps(&a, &mut b);
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    let before = c.engine.endpoint_secret().unwrap();
    assert!(c.engine.is_current() && c.engine.may_post(e.id()));
    e.engine.leave(true).unwrap();
    c.engine.receive(leave_of(&e)).unwrap();
    assert!(!c.engine.may_post(e.id()));
    assert_ne!(before, c.engine.endpoint_secret().unwrap());
}

/// An admin's app adds Dave back with a request from before he left.
#[test]
fn someone_added_back_just_as_they_left_still_leaves() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.make_channel("one").unwrap();
    give(&b, &mut d);
    a.engine.make_channel("two").unwrap();
    give_steps(&a, &mut d);
    let asked = d.engine.rejoin_requests();
    assert_eq!(asked.len(), 1);
    for item in asked {
        a.engine.receive(item).unwrap();
    }
    d.engine.leave(true).unwrap();
    a.engine.repair().unwrap();
    give_steps(&a, &mut d);
    assert!(d.engine.has_left());
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()) && d.engine.has_left());
}

#[test]
fn someone_can_leave_come_back_and_leave_again_before_an_admin_hears_it() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.engine.leave(true).unwrap();
    sync(&mut [&mut c, &mut d]);
    d.engine.come_back().unwrap();
    for item in d.engine.rejoin_requests() {
        c.engine.receive(item).unwrap();
    }
    d.engine.leave(true).unwrap();
    sync(&mut [&mut c, &mut d]);
    assert!(d.engine.parting().unwrap().unwrap().told);
    settle(&mut [&mut a, &mut b, &mut c]);
    give(&a, &mut d);
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()) && d.engine.has_left());
}

/// Dave deletes the chat as he leaves, and changes his mind. Until he is let in, the others may send him
/// again what he deleted. Its keys were used, and it must not come back either.
#[test]
fn what_they_deleted_does_not_come_back_while_they_wait_to_be_let_in() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(d.texts(), ["before"]);
    let sent = a.engine.posts_missing_from(&BTreeSet::new()).unwrap();
    d.engine.leave(false).unwrap();
    let invite = a.engine.create_invite().unwrap();
    d.engine.start_join(&invite).unwrap();
    d.engine.come_back().unwrap();
    a.engine.expect_back(d.id());
    for item in sent.clone() {
        assert_eq!(d.engine.receive(item).unwrap(), None);
    }
    assert!(d.engine.reused_keys.is_empty() && d.texts().is_empty());
    for item in d.engine.rejoin_requests() {
        a.engine.receive(item).unwrap();
    }
    a.engine.repair().unwrap();
    give(&a, &mut d);
    for item in sent {
        d.engine.receive(item).unwrap();
    }
    a.say("welcome");
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.engine.reused_keys.is_empty());
    assert_eq!(d.texts(), ["welcome"]);
}

/// Bob was out before he got a message that Dave had, and asks for it once he is back. It is sent to
/// everyone, and Dave is back too by then. He deleted it, was in another group, and moved to another PC.
#[test]
fn what_they_deleted_does_not_come_back_if_someone_else_needs_it() {
    for (leaves, moves) in [(false, false), (false, true), (true, false)] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("before");
        give(&a, &mut d);
        assert_eq!(d.texts(), ["before"]);
        a.engine.remove(b.id()).unwrap();
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(b.texts().is_empty());
        admit(&mut a, &mut [&mut b]);
        sync(&mut [&mut a, &mut c, &mut d]);
        if leaves {
            d.engine.leave(false).unwrap();
            assert!(d.texts().is_empty());
            a.engine.receive(leave_of(&d)).unwrap();
            a.engine.repair().unwrap();
        } else {
            a.engine.remove(d.id()).unwrap();
        }
        give(&a, &mut d);
        d.engine.delete_group().unwrap();

        let mut other = Peer::new(8);
        other.engine.create_community().unwrap();
        admit(&mut other, &mut [&mut d]);
        other.engine.remove(d.id()).unwrap();
        give(&other, &mut d);
        d.engine.delete_group().unwrap();
        let mut d = d.restart();
        d.engine.set_address([4; 32], RELAY.into()).unwrap();
        // While he was out. He never had this.
        c.say("meanwhile");
        give(&c, &mut a);
        admit(&mut a, &mut [&mut d]);
        if moves {
            d = moving::to_another_pc(d, 9);
        }
        moving::settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(a.engine.times_sent_to("before", d.id()).unwrap() > 1);
        assert_eq!(sorted(b.texts()), ["before", "meanwhile"]);
        assert!(d.texts().is_empty());
        b.say("welcome");
        moving::settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_eq!(d.texts(), ["welcome"]);
    }
}

/// They came back with an invite and regret it at once. The inviter's app, which was waiting for them, must
/// not go on doing so.
#[test]
fn someone_who_just_came_back_can_leave_at_once() {
    for let_in_first in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        d.engine.leave(true).unwrap();
        a.engine.receive(leave_of(&d)).unwrap();
        let invite = a.engine.create_invite().unwrap();
        d.engine.start_join(&invite).unwrap();
        d.engine.come_back().unwrap();
        a.engine.expect_back(d.id());
        for item in d.engine.rejoin_requests() {
            a.engine.receive(item).unwrap();
        }
        if let_in_first {
            a.engine.repair().unwrap();
            give(&a, &mut d);
            assert!(d.engine.is_current());
        }
        d.engine.leave(true).unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(!a.engine.is_member(d.id()) && d.engine.has_left());
    }
}

/// Dave needs new keys after a split, leaves, and changes his mind. The admin's app still has what he
/// asked before he left, which does not count, and must take the new one.
#[test]
fn a_new_request_replaces_one_from_before_they_left() {
    let [mut a, mut b, mut c, mut d] = four();
    c.engine.make_channel("x").unwrap();
    give(&c, &mut d);
    b.engine.make_channel("y").unwrap();
    settle(&mut [&mut a, &mut b, &mut c]);
    for item in c.engine.rejoin_requests() {
        a.engine.receive(item).unwrap();
    }
    while a.engine.needs_repair().unwrap() {
        a.engine.repair().unwrap();
    }
    settle(&mut [&mut a, &mut b, &mut c]);
    give_steps(&a, &mut d);
    assert!(d.engine.is_stranded().unwrap());
    for item in d.engine.rejoin_requests() {
        a.engine.receive(item).unwrap();
    }
    d.engine.leave(true).unwrap();
    a.engine.receive(leave_of(&d)).unwrap();
    let invite = a.engine.create_invite().unwrap();
    d.engine.start_join(&invite).unwrap();
    d.engine.come_back().unwrap();
    a.engine.expect_back(d.id());
    for item in d.engine.rejoin_requests() {
        a.engine.receive(item).unwrap();
    }
    a.engine.repair().unwrap();
    give(&a, &mut d);
    assert!(d.engine.is_current() && a.engine.is_member(d.id()));
}

/// Carol removes Dave, and then leaves. Whoever takes her out first has to hear of the removal, or it
/// would be lost, since nobody makes it again for someone who is no admin any more.
#[test]
fn what_an_admin_did_just_before_leaving_counts() {
    let [mut a, mut b, mut c, mut d] = four();
    c.engine.remove(d.id()).unwrap();
    c.engine.leave(true).unwrap();
    let early = a.engine.receive(leave_of(&c));
    assert!(matches!(early, Err(Error::OutOfOrder)));
    assert!(!a.engine.needs_repair().unwrap());
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(c.id()) && !a.engine.is_member(d.id()));
}

/// Dave heard that Carol removed him, leaves, and uses an invite from someone who had not heard it.
#[test]
fn leaving_is_no_way_around_a_removal() {
    let [mut a, mut b, mut c, mut d] = four();
    c.engine.remove(d.id()).unwrap();
    d.engine.leave(true).unwrap();
    a.engine.expect_back(d.id());
    b.engine.receive(leave_of(&d)).unwrap();
    b.engine.repair().unwrap();
    d.engine.come_back().unwrap();
    for item in d.engine.rejoin_requests() {
        a.engine.receive(item).unwrap();
    }
    give_steps(&b, &mut a);
    a.engine.repair().unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()));
}

/// The inviter's app closed just after Dave changed his mind, and another admin's app took him out.
#[test]
fn a_return_that_fails_keeps_what_they_chose_for_the_chat() {
    for keep in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("before");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        d.engine.leave(keep).unwrap();
        b.engine.receive(leave_of(&d)).unwrap();
        d.engine.come_back().unwrap();
        b.engine.repair().unwrap();
        give_steps(&b, &mut d);
        d.engine.catch_up().unwrap();
        let parting = d.engine.parting().unwrap().unwrap();
        assert!(parting.done && parting.keep == keep);
        assert_eq!(d.engine.deletes_at().unwrap(), None);
        days_pass(&mut d, 8);
        assert_eq!(is_empty(&d), !keep);
        if keep {
            assert_eq!(d.texts(), ["before"]);
        }
        // A new invite still works.
        give_steps(&b, &mut a);
        a.engine.clock_offset = d.engine.clock_offset;
        admit(&mut a, &mut [&mut d]);
        assert!(d.engine.is_current() && !d.engine.has_left());
    }
}

/// A group that only its owner was ever in, or is in now, was made by mistake or is over.
#[test]
fn an_owner_can_delete_a_group_that_only_they_are_in() {
    let [mut a, mut b] = [1, 2].map(Peer::new);
    a.engine.create_community().unwrap();
    a.say("anyone?");
    assert!(a.engine.is_alone());
    admit(&mut a, &mut [&mut b]);
    assert!(!a.engine.is_alone() && a.engine.delete_group().is_err());
    assert!(!b.engine.is_alone() && b.engine.delete_group().is_err());
    a.engine.remove(b.id()).unwrap();
    a.engine.delete_group().unwrap();
    assert!(is_empty(&a));
    a.engine.create_community().unwrap();
    // Nobody told Bob, and nobody is left who could. He is not held back by a group that is gone.
    let invite = a.engine.create_invite().unwrap();
    assert!(b.engine.is_current() && b.engine.start_join(&invite).is_err());
    b.engine.leave(false).unwrap();
    assert!(!b.engine.parting().unwrap().unwrap().told);
    b.engine.delete_group().unwrap();
    admit(&mut a, &mut [&mut b]);
}

/// Someone who is just using a new invite needs what they have.
#[test]
fn a_chat_is_not_deleted_while_they_come_back() {
    let [mut a, _b, _c, mut d] = one_removed();
    d.engine.clock_offset += 8 * DAY;
    a.engine.clock_offset += 8 * DAY;
    let invite = a.engine.create_invite().unwrap();
    let package = d.engine.start_join(&invite).unwrap();
    d.engine.delete_when_due(true).unwrap();
    let asked = a.engine.check_join(d.id(), &invite.secret, &package);
    a.engine.admit(vec![asked.unwrap()]).unwrap();
    give(&a, &mut d);
    assert!(d.engine.is_current());
    assert_eq!(d.texts(), ["before"]);
}

/// A clock that was far ahead when they were removed must not keep the chat for years.
#[test]
fn a_wrong_clock_does_not_keep_a_removed_persons_chat() {
    let [mut a, mut b, mut c, mut d] = four();
    d.say("before");
    d.engine.clock_offset = 900 * DAY;
    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.clock_offset = 0;
    d.engine.expire().unwrap();
    d.engine.delete_when_due(true).unwrap();
    d.engine.clock_offset = DAY + 60;
    d.engine.expire().unwrap();
    d.engine.delete_when_due(true).unwrap();
    days_pass(&mut d, 6);
    assert_eq!(d.texts(), ["before"]);
    days_pass(&mut d, 2);
    assert!(d.texts().is_empty() && is_empty(&d));
}

#[test]
fn a_chat_that_cannot_be_deleted_is_still_there() {
    let [_a, _b, _c, mut d] = one_removed();
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE DELETE ON messages BEGIN SELECT RAISE(ABORT, 'full'); END",
    )
    .unwrap();
    assert!(d.engine.delete_group().is_err());
    assert!(d.engine.is_removed());
    assert_eq!(d.texts(), ["before"]);
    db.execute_batch("DROP TRIGGER full").unwrap();
    d.engine.delete_group().unwrap();
    assert!(is_empty(&d));
}

/// What the app chose, what it has read and where its window was are not about a group.
#[test]
fn settings_survive_a_deleted_chat() {
    let [_a, _b, _c, mut d] = one_removed();
    d.engine.save_settings(b"quiet").unwrap();
    d.engine.save_place(b"left").unwrap();
    d.engine.save_emoji(b"pizza").unwrap();
    let kept = |peer: &Peer| -> Vec<(String, Vec<u8>)> {
        let db = tetherless_store::open(peer.dir.path(), None).unwrap();
        let mut find = db
            .prepare(
                "SELECT name, value FROM meta WHERE name NOT IN
                 ('position', 'group', 'joined', 'joining', 'invited', 'removed', 'resend',
                  'endpoint', 'told_at', 'emoji', 'moves_noted')
                 ORDER BY name",
            )
            .unwrap();
        let all = find.query_map([], |r| Ok((r.get(0)?, r.get(1)?)));
        all.unwrap().map(Result::unwrap).collect()
    };
    let before = kept(&d);
    let secret = d.engine.endpoint_secret().unwrap();
    let names: Vec<_> = before.iter().map(|(name, _)| name.as_str()).collect();
    for name in ["announced", "encrypted", "identity", "place", "settings"] {
        assert!(names.contains(&name), "{name} is not in {names:?}");
    }
    assert_eq!(d.engine.emoji().unwrap().as_deref(), Some(&b"pizza"[..]));
    d.engine.delete_group().unwrap();
    assert_eq!(kept(&d), before);
    // Which emoji they used says a little about what they wrote.
    assert_eq!(d.engine.emoji().unwrap(), None);
    let new = d.engine.endpoint_secret().unwrap();
    assert_ne!(new, secret, "the old group knows where that was");
    assert_eq!(d.engine.address().unwrap().0, endpoint_id(&new));
}

/// Everything they missed happened while the app was closed.
#[test]
fn a_chat_is_not_deleted_before_hearing_from_the_others() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    c.say("before");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut c);
    let mut c = c.restart();
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut d]);
    c.engine.clock_offset = 8 * DAY;
    c.engine.expire().unwrap();
    c.engine.delete_when_due(false).unwrap();
    assert!(c.engine.is_removed(), "has not heard");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    c.engine.delete_when_due(true).unwrap();
    assert_eq!(c.texts(), ["before"]);
    if a.engine.needs_repair().unwrap() {
        a.engine.repair().unwrap();
    }
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
}

/// Nobody may ever connect again, and it has to go some day.
#[test]
fn a_chat_is_deleted_later_if_nobody_is_heard() {
    let [_a, _b, _c, mut d] = one_removed();
    d.engine.clock_offset += 14 * DAY - 10 * 60;
    d.engine.delete_when_due(false).unwrap();
    assert_eq!(d.texts(), ["before"]);
    d.engine.clock_offset += 20 * 60;
    d.engine.delete_when_due(false).unwrap();
    assert!(is_empty(&d));
}

/// They deleted everything, and only then the removal was undone. So they are a member without keys.
#[test]
fn someone_who_deleted_too_soon_gets_back_in() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.say("old");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let invite = a.engine.create_invite().unwrap();
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut c);
    c.engine.delete_group().unwrap();
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut d]);
    assert!(a.engine.is_member(c.id()));

    c.engine.start_join(&invite).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(c.engine.is_stranded().unwrap());
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
    c.say("back");
    d.say("hello");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(sorted(c.texts()), ["back", "hello"]);
    assert_eq!(sorted(d.texts()), ["back", "hello", "old"]);
}

/// The same, but they are removed again before an admin's app adds them back.
#[test]
fn someone_who_never_got_back_in_can_still_leave() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    let invite = a.engine.create_invite().unwrap();
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut c);
    c.engine.delete_group().unwrap();
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut d]);
    c.engine.start_join(&invite).unwrap();
    give_steps(&a, &mut c);
    a.engine.remove(c.id()).unwrap();
    give_steps(&a, &mut c);
    assert!(!c.engine.is_removed(), "may still be joining");
    let mut c = c.restart();
    assert!(c.engine.is_removed());
    c.engine.clock_offset = 8 * DAY;
    c.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&c));
    c.engine.create_community().unwrap();
}

/// A newer app may have let them back in, in a way that this one cannot read.
#[test]
fn a_chat_is_kept_for_longer_if_we_cannot_follow() {
    let [a, _b, _c, mut d] = one_removed();
    let payload = vec![0, 0, 1];
    let tip = a.engine.log_tip().unwrap();
    let header = Header::child(tip, a.id(), vec![], Payload::hash(&payload));
    let signed = a.engine.identity().sign_header(header.newer()).unwrap();
    d.engine
        .receive(Item::Step {
            signed: signed.encode(),
            payload: Some(payload),
        })
        .unwrap();
    assert!(d.engine.cannot_follow().is_some());
    d.engine.clock_offset += 8 * DAY;
    d.engine.delete_when_due(true).unwrap();
    assert_eq!(d.texts(), ["before"]);
    d.engine.clock_offset += 7 * DAY;
    d.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&d));
}

/// What was deleted must not be sent again by the others, whoever wrote it.
#[test]
fn deleted_messages_do_not_come_back() {
    let [mut a, mut b, mut c, mut d] = four();
    for p in [&mut a, &mut b, &mut c, &mut d] {
        p.say("old");
    }
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    a.engine.remove(d.id()).unwrap();
    a.say("while away");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.delete_group().unwrap();
    admit(&mut a, &mut [&mut d]);
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        for p in [&mut a, &mut b, &mut c, &mut d] {
            p.engine.clock_offset += DAY / 12;
            p.engine.expire().unwrap();
            p.engine.catch_up().unwrap();
        }
    }
    let mut d = d.restart();
    d.engine.set_address([4; 32], RELAY.into()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.texts().is_empty(), "{:?}", d.texts());
    b.say("new");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(d.texts(), ["new"]);
}

/// Each time an admin's app adds someone back, that is a permanent step, and admins have a limit.
#[test]
fn asking_to_be_added_back_repeatedly_does_not_fill_the_log() {
    let [mut a, _b, _c, d] = four();
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let before = a.engine.step_ids().unwrap().len();
    for _ in 0..20 {
        let me = d.engine.identity();
        let package = key_package(&mls, me).unwrap();
        let tip = a.engine.log_tip().unwrap();
        let request = me.sign_rejoin(tip, package).unwrap();
        a.engine.receive(Item::Rejoin(request)).unwrap();
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
        a.engine.clock_offset += 60;
    }
    let made = a.engine.step_ids().unwrap().len() - before;
    assert!((1..=6).contains(&made), "made {made} steps");
    // An honest request still works later.
    a.engine.clock_offset += 2 * DAY;
    assert!(a.engine.needs_repair().unwrap());
}

/// A clock that jumps by more than a day is not believed at once, and real time passes as well.
const ALMOST_A_DAY: u64 = DAY - 10 * 60;

/// Windows often corrects the clock a little. An invite made just before must still work, but one
/// made while the clock was far ahead must not last for longer than two days.
#[test]
fn invites_survive_a_clock_that_is_put_back() {
    let [mut a, ..] = four();
    for ahead in [20 * 60, 365 * DAY] {
        a.engine.clock_offset = ahead;
        let invite = a.engine.create_invite().unwrap();
        let mark = invite.secret.fingerprint();
        for offset in [0, ALMOST_A_DAY] {
            a.engine.clock_offset = offset;
            assert!(a.engine.invite_is_valid(&mark).unwrap());
            a.engine.expire().unwrap();
        }
        a.engine.clock_offset = DAY + 10 * 60;
        assert!(a.engine.invite_is_valid(&mark).unwrap(), "not cut short");
        a.engine.clock_offset = 2 * DAY + 60;
        assert!(!a.engine.invite_is_valid(&mark).unwrap(), "two days later");
    }
}

/// The same for messages, which would fill their author's share for a year.
#[test]
fn a_clock_that_was_ahead_does_not_keep_a_full_share() {
    let [_a, _b, mut c, mut d] = four();
    d.engine.clock_offset = 365 * DAY;
    let mut d = d.restart_with_posts(SHARE, Some(c.id()));
    for offset in [0, ALMOST_A_DAY, 9 * DAY] {
        d.engine.clock_offset = offset;
        d.engine.expire().unwrap();
    }
    d.engine.receive(c.write("hello")).unwrap();
    assert_eq!(d.texts(), ["hello"]);
}

/// A PC with a flat clock battery can start years in the past, until Windows corrects it.
#[test]
fn a_clock_that_is_behind_for_a_while_loses_nothing() {
    let [mut a, b, _c, mut d] = four();
    for p in [&mut a, &mut d] {
        p.engine.clock_offset = 400 * DAY;
    }
    let late = a.write("late");
    a.engine.remove(b.id()).unwrap();
    give_steps(&a, &mut d);
    a.say("nobody has this");
    for p in [&mut a, &mut d] {
        // It happens twice. The second time, the clock then goes back even further.
        for seconds in [
            0,
            60 * 60,
            400 * DAY + 60 * 60,
            2 * DAY,
            60 * 60,
            400 * DAY + 2 * 60 * 60,
        ] {
            p.engine.clock_offset = seconds;
            p.engine.expire().unwrap();
        }
    }
    d.engine.receive(late).unwrap();
    assert_eq!(d.texts(), ["late"], "the old keys are still here");
    give(&a, &mut d);
    assert_eq!(d.texts(), ["late", "nobody has this"]);
}

/// Copies sent again count towards their author's share, so asking for many must not use it up.
#[test]
fn asking_for_old_messages_cannot_silence_their_author() {
    let [mut a, _b, _c, mut d] = four();
    let old = a.say_and_find("old");
    let a = a.restart_with_posts(SHARE / 2, None);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute(
        "UPDATE posts SET author = ?1, state = 1 WHERE author IS NULL",
        [a.id().0],
    )
    .unwrap();
    drop(db);
    let mut a = a.restart_with_requests(&[d.id()], old);
    assert!(
        a.engine.take_outbox().is_empty(),
        "no room to send it again"
    );
    a.engine.catch_up().unwrap();
    assert!(a.engine.take_outbox().is_empty(), "still no room");
    let new = a.write("new");
    d.engine.receive(new).unwrap();
    assert_eq!(d.texts(), ["new"]);
    // It is not forgotten.
    a.wait(8 * DAY);
    for item in a.engine.take_outbox() {
        d.engine.receive(item).unwrap();
    }
    assert_eq!(d.texts(), ["old", "new"]);
}

/// Everything from before someone joined reaches them too, though they can never read it.
#[test]
fn messages_from_before_we_joined_do_not_use_up_other_limits() {
    let [mut a, mut b, _c, _d] = four();
    a.write("before");
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    let before = b.write("before");
    e.engine.take_outbox();
    assert_eq!(e.engine.receive(before.clone()).unwrap(), None);
    assert!(
        matches!(e.engine.take_outbox()[..], [Item::Post { .. }]),
        "passed on, and nothing is asked for"
    );
    // As if there were as many of those as we keep.
    let mut e = e.restart_with_posts(SHARE, None);
    let db = tetherless_store::open(e.dir.path(), None).unwrap();
    db.execute("UPDATE posts SET state = 5 WHERE author IS NULL", [])
        .unwrap();
    drop(db);
    let more = b.write("more");
    assert!(matches!(e.engine.receive(more), Err(Error::Full)));
    let unreadable = damaged(&a.write("junk"));
    e.engine.receive(unreadable).unwrap();
    e.engine.receive(a.write("hello")).unwrap();
    assert_eq!(e.texts(), ["hello"]);
}

/// A message we have but have not read yet must not show as delivered.
#[test]
fn a_message_waiting_to_be_asked_for_is_not_confirmed() {
    let [mut a, mut b, mut c, d] = four();
    b.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    give_steps(&b, &mut a);
    give_steps(&a, &mut c);
    // Uses up the first request, so the next has to wait.
    a.engine.receive(damaged(&c.write("junk"))).unwrap();
    let lost = b.write("from the losing side");
    assert_eq!(a.engine.receive(lost).unwrap(), None);
    assert!(a.texts().is_empty());
}

/// If we read a message some time after it arrived, its author must still find out.
#[test]
fn a_message_that_is_read_late_is_confirmed_then() {
    let [mut a, mut b, _c, mut d] = four();
    for n in 0..2_100 {
        a.write(&n.to_string());
        b.write(&n.to_string());
    }
    let real = a.write("real");
    let id = real.post_id().unwrap();
    d.engine.receive(damaged(&real)).unwrap();
    assert_eq!(d.engine.receive(real.clone()).unwrap(), None);
    d.engine.take_ask_again();
    d.engine.clock_offset += 60;
    d.engine.catch_up().unwrap();
    assert_eq!(d.texts(), ["real"]);
    assert!(d.engine.take_ask_again(), "compares lists again");
    // The author then offers it once more.
    assert!(a.engine.unconfirmed_posts().unwrap().contains(&id));
    assert_eq!(d.engine.receive(real).unwrap(), Some(id));
    a.confirmed(id);
    assert!(!a.engine.unconfirmed_posts().unwrap().contains(&id));
    // Finding one person must not make the next one wait.
    d.engine.receive(b.write("also real")).unwrap();
    assert_eq!(sorted(d.texts()), ["also real", "real"]);
}

/// After a week we can no longer look for it, but its author can send it again.
#[test]
fn a_message_from_far_ahead_is_asked_for_if_it_expires() {
    let [mut a, _b, _c, mut d] = four();
    for n in 0..2_100 {
        a.write(&n.to_string());
    }
    let real = a.write("real");
    d.engine.receive(damaged(&real)).unwrap();
    d.engine.receive(real).unwrap();
    d.engine.take_outbox();
    d.wait(8 * DAY);
    a.engine.take_outbox();
    for request in d.engine.take_outbox() {
        a.engine.receive(request).unwrap();
    }
    for item in a.engine.take_outbox() {
        d.engine.receive(item).unwrap();
    }
    assert_eq!(d.texts(), ["real"]);
}

/// Each comparison makes peers send everything we lack, so it must be worth it.
#[test]
fn a_full_limit_does_not_make_peers_send_it_all_again_every_hour() {
    let [mut a, _b, _c, d] = four();
    let mut d = d.restart_with_posts(SHARE, None);
    assert!(matches!(
        d.engine.receive(damaged(&a.write("junk"))),
        Err(Error::Full)
    ));
    d.engine.take_ask_again();
    for _ in 0..24 {
        d.wait(60 * 60);
        assert!(!d.engine.take_ask_again(), "there is no room yet");
    }
    d.wait(7 * DAY);
    assert!(d.engine.take_ask_again());
    d.wait(60 * 60);
    assert!(!d.engine.take_ask_again(), "once is enough");
}

/// Adds messages that `who` asked us to send again.
fn restart_with_many_requests(a: Peer, count: u32, who: MemberId) -> Peer {
    let mut db = tetherless_store::open(a.dir.path(), None).unwrap();
    let step = a.engine.log_tip().unwrap();
    let tx = db.transaction().unwrap();
    for n in 0..count {
        let mut id = [8; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        // A text message: its version, kind, ID, time, what it follows (nothing) and text.
        let message = [&[1, 0][..], &id[..16], &[1, 0, 2, b'h', b'i']].concat();
        let insert = "INSERT INTO sent VALUES (?1, ?2, ?3)";
        tx.execute(insert, params![id, message, step.0]).unwrap();
        let insert = "INSERT INTO requests VALUES (?1, ?2, 1)";
        tx.execute(insert, params![who.0, id]).unwrap();
    }
    tx.commit().unwrap();
    drop(db);
    a.restart()
}

#[test]
fn someone_who_asks_for_thousands_does_not_hold_up_others() {
    let [mut a, _b, c, mut d] = four();
    let wanted = a.say_and_find("wanted by dave");
    let mut a = restart_with_many_requests(a, 1_000, c.id());
    assert!(a.engine.take_outbox().len() <= 201, "a few at a time");
    let mut a = a.restart_with_requests(&[d.id()], wanted);
    for item in a.engine.take_outbox() {
        d.engine.receive(item).unwrap();
    }
    assert!(d.texts().contains(&"wanted by dave".into()));
    // The rest follows without anything else happening.
    let mut rest = 0;
    for _ in 0..10 {
        a.engine.catch_up().unwrap();
        rest += a.engine.take_outbox().len();
    }
    assert!(rest >= 600, "sent only {rest} more");
}

/// If there is only ever room for one, it must not always be the same person's.
#[test]
fn everyone_gets_a_turn_when_there_is_little_room() {
    let [mut a, b, c, d] = four();
    let wanted = a.say_and_find("wanted by all but carol");
    let a = restart_with_many_requests(a, 1_000, c.id());
    let a = a.restart_with_posts(SHARE / 2, None);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute(
        "UPDATE posts SET author = ?1, state = 1 WHERE author IS NULL",
        [a.id().0],
    )
    .unwrap();
    let mut a = a.restart_with_requests(&[b.id(), d.id()], wanted);
    let left = |who: &Peer| -> i64 {
        db.query_row(
            "SELECT count(*) FROM requests WHERE member = ?1",
            [who.id().0],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!((left(&b), left(&d)), (1, 1));
    for _ in 0..3 {
        // Makes room for one.
        let used: i64 = db
            .query_row(
                "SELECT count(*) FROM posts WHERE author = ?1 AND received > 0",
                [a.id().0],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE posts SET received = 0 WHERE seq IN
             (SELECT seq FROM posts WHERE author = ?1 AND received > 0 ORDER BY seq LIMIT ?2)",
            params![a.id().0, used - i64::from(SHARE / 2) + 1],
        )
        .unwrap();
        a.engine.expire().unwrap();
        assert!(a.engine.take_outbox().len() <= 1);
    }
    assert_eq!((left(&b), left(&d)), (0, 0));
}

/// Nobody can make our list of requests grow without end.
#[test]
fn requests_from_one_person_are_limited() {
    let [a, _b, _c, d] = four();
    let a = restart_with_many_requests(a, 1, d.id());
    let a = a.restart_with_posts(SHARE / 2, None);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute(
        "UPDATE posts SET author = ?1, state = 1 WHERE author IS NULL",
        [a.id().0],
    )
    .unwrap();
    db.execute(
        "INSERT INTO requests SELECT ?1, id, 1 FROM posts WHERE author = ?2 LIMIT ?3",
        params![d.id().0, a.id().0, SHARE / 2],
    )
    .unwrap();
    let count = || -> i64 {
        db.query_row("SELECT count(*) FROM requests", [], |r| r.get(0))
            .unwrap()
    };
    let before = count();
    let mut a = a.restart();
    // Dave has this one, but could not read it.
    let lost = a.write("lost").post_id().unwrap();
    let store = tetherless_store::open(d.dir.path(), None).unwrap();
    store
        .execute(
            "INSERT INTO posts (id, step, received, state) VALUES (?1, ?2, ?3, 2)",
            params![lost.0, d.engine.log_tip().unwrap().0, d.engine.now() as i64],
        )
        .unwrap();
    drop(store);
    let mut d = d.restart();
    let asked = d.engine.take_outbox();
    assert_eq!(asked.len(), 1);
    a.engine.receive(asked[0].clone()).unwrap();
    assert_eq!(count(), before);
    // With room in the list, it is added.
    db.execute("DELETE FROM requests", []).unwrap();
    d.wait(8 * DAY);
    a.engine.receive(d.engine.take_outbox().remove(0)).unwrap();
    assert_eq!(count(), 1);
}

/// Versions before this one stored these like any other post they could not read.
#[test]
fn an_older_profile_does_not_ask_for_messages_from_before_it_joined() {
    let [mut a, mut b, _c, _d] = four();
    let before = b.write("before");
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    e.engine.receive(before).unwrap();
    // Asked for, and about to be asked for again.
    for state in [3, 6] {
        let db = tetherless_store::open(e.dir.path(), None).unwrap();
        let old = "UPDATE posts SET state = ?1 WHERE state = 5";
        assert!(db.execute(old, [state]).unwrap() > 0);
        drop(db);
        e = e.restart();
        let db = tetherless_store::open(e.dir.path(), None).unwrap();
        let left = "SELECT count(*) FROM posts WHERE state IN (3, 6)";
        let left: i64 = db.query_row(left, [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "state {state}");
        drop(db);
        e.engine.take_outbox();
        e.wait(8 * DAY);
        assert!(e.engine.take_outbox().is_empty(), "state {state}");
    }
}

#[test]
fn a_message_written_while_the_clock_is_behind_is_kept() {
    let [mut a, b, _c, mut d] = four();
    for p in [&mut a, &mut d] {
        p.engine.clock_offset = 400 * DAY;
        p.engine.expire().unwrap();
    }
    a.engine.clock_offset = 0;
    a.engine.expire().unwrap();
    a.say("written while behind");
    let late = d.write("sent before the change");
    a.engine.remove(b.id()).unwrap();
    a.engine.take_outbox();
    a.engine.clock_offset = 400 * DAY + 60 * 60;
    a.engine.expire().unwrap();
    a.engine.receive(late).unwrap();
    assert_eq!(a.texts().len(), 2, "the old keys are still here");
    give(&a, &mut d);
    assert!(d.texts().contains(&"written while behind".into()));
}

/// Then years of history would look like this week's, and use up everyone's limit.
#[test]
fn a_long_history_does_not_count_while_the_clock_is_behind() {
    let [_a, _b, mut c, mut d] = four();
    d.engine.clock_offset = 400 * DAY;
    d.engine.expire().unwrap();
    let d = d.restart_with_posts(SHARE, Some(c.id()));
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    db.execute(
        "UPDATE posts SET received = ?1 + seq * 3000, body = NULL",
        [d.engine.now() as i64],
    )
    .unwrap();
    drop(db);
    let mut d = d.restart();
    for days in [0, 2] {
        d.engine.clock_offset = days * DAY;
        d.engine.expire().unwrap();
        d.engine.receive(c.write(&days.to_string())).unwrap();
    }
    assert_eq!(d.texts(), ["0", "2"]);
}

/// A virus scanner or a failing disk can stop a read for a moment. That must not make a good step
/// look broken, since the person could then not chat until they restarted.
#[test]
fn a_failed_read_does_not_break_a_good_step() {
    let tables: Vec<String> = {
        let [a, ..] = four();
        let disk = tetherless_store::open(a.dir.path(), None).unwrap();
        let mut find = disk
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'openmls_%'",
            )
            .unwrap();
        let names = find.query_map([], |r| r.get(0)).unwrap();
        names.collect::<Result<_, _>>().unwrap()
    };
    let mut failures = 0;
    for table in tables {
        let [mut a, mut b, _c, d] = four();
        b.engine.remove(d.id()).unwrap();
        let have = a.engine.step_ids().unwrap();
        let removal = b.engine.steps_missing_from(&have).unwrap().remove(0);
        let disk = tetherless_store::open(a.dir.path(), None).unwrap();
        let rename = |from: &str, to: &str| {
            disk.execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
                .unwrap();
        };
        rename(&table, "hidden");
        if let Err(e) = a.engine.receive(removal) {
            assert!(e.is_storage(), "{table}: {e}");
            failures += 1;
        }
        rename("hidden", &table);
        drop(disk);
        give(&b, &mut a);
        b.say("after");
        give(&b, &mut a);
        assert_eq!(a.texts(), ["after"], "{table}");
    }
    assert!(failures >= 3, "only {failures} reads failed");
}

/// Someone who could not read it asked for it, so the time says little about speed.
#[test]
fn a_message_sent_again_on_request_is_timed_separately() {
    let [mut a, mut b, c, mut d] = with_one_admin();
    b.engine.remove(c.id()).unwrap();
    give(&b, &mut d);
    a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
    a.say("hello");
    let quick = a.say_and_find("read at once");
    a.confirmed(quick);
    heal(&mut [&mut a, &mut d], 240);
    assert_eq!(sorted(d.texts()), ["hello", "read at once"]);
    for post in a.engine.post_ids().unwrap() {
        a.confirmed(post);
    }
    assert_eq!(a.counts(), (0, 1, 1));
}

/// What carries it is dropped after a week, but it is encrypted again once someone is there.
#[test]
fn a_message_that_nobody_has_goes_on_waiting() {
    let [mut a, mut b, ..] = four();
    a.say("nobody was online");
    let state = |p: &Peer| {
        let message = p.engine.messages().unwrap().remove(0);
        (message.held, message.carried)
    };
    let old = std::mem::take(&mut a.engine.clock_offset);
    a.engine.clock_offset = old + 7 * DAY - 60;
    a.engine.expire().unwrap();
    assert_eq!(state(&a), (false, true), "waiting");
    a.engine.clock_offset = old + 7 * DAY + 60;
    a.engine.expire().unwrap();
    assert_eq!(state(&a), (false, true), "still waiting");

    b.say("read by Alice");
    let post = give(&b, &mut a).remove(0).post_id().unwrap();
    b.confirmed(post);
    assert_eq!(state(&b), (true, false), "delivered");
}

/// Nobody hears a request while its author is out of the group, and someone invited back does not
/// ask for what was sent while they were out.
#[test]
fn an_author_who_is_invited_back_is_asked_again() {
    for carol_invites in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        d.say("hi");
        a.engine.remove(c.id()).unwrap();
        give(&a, &mut c);
        admit(&mut a, &mut [&mut c]);
        a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
        give(&d, &mut a);
        a.engine.remove(d.id()).unwrap();
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(c.texts().is_empty(), "sent before Carol was back");
        assert!(!d.engine.is_current());

        let inviter = if carol_invites { &mut c } else { &mut a };
        admit(inviter, &mut [&mut d]);
        for p in [&mut a, &mut b, &mut c, &mut d] {
            p.engine.clock_offset += 60;
            p.engine.catch_up().unwrap();
        }
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_eq!(c.texts(), ["hi"], "Carol invites: {carol_invites}");
    }
}

/// Their app then calls `catch_up` a few times, as it would over this many seconds.
fn later(group: &mut [&mut Peer], seconds: u64) {
    for _ in 0..4 {
        for p in group.iter_mut() {
            p.engine.clock_offset += seconds / 4;
            p.engine.catch_up().unwrap();
        }
        sync(group);
    }
}

/// Sending it again would let whoever was added read it, though nobody needs it.
#[test]
fn a_message_everyone_has_is_not_sent_again_when_someone_is_added() {
    for returning in [false, true] {
        let [mut a, mut b, mut c, mut d] = with_one_admin();
        a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
        // At the same moment, so Bob's change loses, and Dave has to ask for what he said.
        b.engine.remove(c.id()).unwrap();
        b.say("about Carol");
        for _ in 0..3 {
            later(&mut [&mut a, &mut b, &mut d], 240);
            if a.engine.needs_repair().unwrap() {
                a.engine.repair().unwrap();
            }
        }
        later(&mut [&mut a, &mut b, &mut d], 4000);
        assert_eq!((a.texts(), d.texts()), (b.texts(), b.texts()));
        assert!(!a.engine.is_member(c.id()));

        give(&a, &mut c);
        let mut stranger = Peer::new(9);
        let added = if returning { &mut c } else { &mut stranger };
        admit(&mut a, &mut [&mut *added]);
        later(&mut [&mut a, &mut b, &mut d, &mut *added], 4000);
        let needless = b.engine.sent_again_needlessly().unwrap();
        assert!(needless.is_empty(), "back: {returning}");
        assert_eq!(added.texts(), Vec::<String>::new(), "back: {returning}");
    }
}

/// Asking for a copy means it could not be read, so having it is no reason to refuse.
#[test]
fn a_copy_that_could_not_be_read_is_sent_again() {
    let [mut a, mut b, mut c, mut d] = four();
    let first = a.say_and_find("hi");
    let carol = c.id();
    // Restarting answers a request, at a new step each time.
    let ask = |mut a: Peer, n: u8, post: PostId| {
        admit(&mut a, &mut [&mut Peer::new(n)]);
        let before = a.engine.post_ids().unwrap();
        let mut a = a.restart_with_requests(&[carol], post);
        a.engine.set_address([1; 32], RELAY.into()).unwrap();
        a.engine.catch_up().unwrap();
        a.engine.expire().unwrap();
        let after = a.engine.post_ids().unwrap();
        // The address is sent too, in a post of its own.
        let new: Vec<PostId> = after.difference(&before).copied().collect();
        let waiting = a.engine.unconfirmed_posts().unwrap();
        let copy = new.into_iter().find(|id| waiting.contains(id));
        (a, copy)
    };
    let (a, second) = ask(a, 11, first);
    let second = second.expect("sent again");
    let (a, none) = ask(a, 12, first);
    assert_eq!(none, None, "Carol can read the second copy");
    let (mut a, third) = ask(a, 13, second);
    let third = third.expect("she cannot, if she asks for that one");

    // Her keys are replaced after a split, so she cannot read anything sent before that.
    let everyone = &mut [&mut a, &mut b, &mut c, &mut d];
    sync(everyone);
    c.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![c.id(), b.id()]).unwrap();
    for _ in 0..3 {
        later(&mut [&mut a, &mut b, &mut c, &mut d], 240);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert!(c.engine.is_current());
    let (a, fourth) = ask(a, 14, first);
    let fourth = fourth.expect("sent with her new keys");
    let (a, none) = ask(a, 15, first);
    assert_eq!(none, None);

    // Nobody can pass on a copy that has expired.
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    for copy in [second, third, fourth] {
        let expire = "UPDATE posts SET body = NULL WHERE id = ?1";
        db.execute(expire, [copy.0]).unwrap();
    }
    drop(db);
    assert!(ask(a, 16, first).1.is_some(), "the newer copies expired");
}

/// Old junk must not hold up a request for a message someone really missed.
#[test]
fn when_someone_is_back_new_requests_go_first_and_very_old_ones_are_left() {
    let [mut a, _b, _c, mut d] = four();
    a.engine.clock_offset = 100 * DAY;
    a.engine.remove(d.id()).unwrap();
    give(&a, &mut d);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let now = now + 100 * DAY as i64;
    // Asked for before: 3. Could not be read: 2.
    let add = |n: i64, days: i64, state: i64| {
        db.execute(
            "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, ?3)",
            params![
                format!("{n:032}").into_bytes(),
                now - days * DAY as i64,
                state
            ],
        )
        .unwrap();
    };
    db.execute_batch("BEGIN").unwrap();
    add(0, 36, 3);
    (1..=600).for_each(|n| add(n, 34, 3));
    add(601, 0, 2);
    db.execute_batch("COMMIT").unwrap();
    let state = |n: i64| -> i64 {
        db.query_row(
            "SELECT state FROM posts WHERE id = ?1",
            [format!("{n:032}").into_bytes()],
            |r| r.get(0),
        )
        .unwrap()
    };

    admit(&mut a, &mut [&mut Peer::new(9)]);
    assert_eq!(
        (state(600), state(601)),
        (3, 3),
        "a stranger answers nothing"
    );
    db.execute(
        "UPDATE posts SET state = 2 WHERE id = ?1",
        [format!("{:032}", 601).into_bytes()],
    )
    .unwrap();
    a.engine.clock_offset += 60;
    admit(&mut a, &mut [&mut d]);
    assert_eq!(state(601), 3, "asked for first");
    let waiting: i64 = db
        .query_row("SELECT count(*) FROM posts WHERE state = 6", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(waiting, 101, "the rest of the 600");
    assert_eq!(state(0), 3, "given up on");
    a.engine.clock_offset += 60 * 60;
    a.engine.catch_up().unwrap();
    assert_eq!(state(600), 3, "asked for without waiting for a new one");
}

/// Everyone's app stays open until this many days after the start.
fn stay_open(group: &mut [&mut Peer], until: u64) {
    let start = group.iter().map(|p| p.engine.clock_offset).max().unwrap();
    for time in (start..=until * DAY).step_by(6 * 60 * 60) {
        for p in group.iter_mut() {
            p.engine.clock_offset = time;
            p.engine.expire().unwrap();
            p.engine.catch_up().unwrap();
        }
        sync(group);
    }
}

/// Lets a split heal, with the owner adding back whoever needs it.
fn heal(group: &mut [&mut Peer], seconds: u64) {
    for _ in 0..4 {
        later(group, seconds);
        if group[0].engine.needs_repair().unwrap() {
            group[0].engine.repair().unwrap();
        }
    }
    later(group, seconds);
}

/// Dave was away while a message was sent again for Carol, and that copy has expired too.
#[test]
fn a_copy_that_expired_is_no_reason_to_refuse_another() {
    let [mut a, mut b, mut c, mut d] = four();
    b.say("early");
    give(&b, &mut a);
    // Too many changes for the keys of the first copy to be kept.
    for n in 0..32 {
        let admins = [b.id(), c.id()][..1 + n % 2].to_vec();
        a.engine.set_admins(admins).unwrap();
    }
    give(&a, &mut c);
    give(&a, &mut d);
    later(&mut [&mut a, &mut b, &mut c], 4000);
    assert_eq!(c.texts(), ["early"]);
    stay_open(&mut [&mut a, &mut b, &mut c], 9);
    assert!(d.texts().is_empty());
    d.engine.clock_offset = 9 * DAY;
    stay_open(&mut [&mut a, &mut b, &mut c, &mut d], 30);
    assert_eq!(d.texts(), ["early"]);
}

#[test]
fn someone_invited_back_much_later_is_not_sent_what_everyone_has() {
    for days in [1, 8, 20, 33] {
        let [mut a, mut b, mut c, mut d] = with_one_admin();
        a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
        b.engine.remove(c.id()).unwrap();
        b.say("about Carol");
        heal(&mut [&mut a, &mut b, &mut d], 240);
        later(&mut [&mut a, &mut b, &mut d], 4000);
        assert_eq!(d.texts(), ["about Carol"]);
        stay_open(&mut [&mut a, &mut b, &mut d], days);

        c.engine.clock_offset = a.engine.clock_offset;
        give(&a, &mut c);
        admit(&mut a, &mut [&mut c]);
        // Long enough for another weekly request, once the newer copy has expired.
        stay_open(&mut [&mut a, &mut b, &mut c, &mut d], days + 9);
        assert_eq!(c.texts(), Vec::<String>::new(), "after {days} days");
    }
}

/// Erin was only ever a member on the losing side of a split, but still wrote something there.
#[test]
fn an_author_from_the_losing_side_is_asked_when_they_are_added_again() {
    for days in [2, 29] {
        let [mut a, mut b, mut c, mut d] = four();
        let mut e = Peer::new(9);
        admit(&mut c, &mut [&mut e]);
        give(&c, &mut d);
        e.say("hi from Erin");
        give(&e, &mut d);
        a.engine.set_admins(vec![c.id(), b.id()]).unwrap();
        // Erin is away. Carol is repaired before she hears of the message from Dave.
        heal(&mut [&mut a, &mut b, &mut c], 240);
        assert!(c.engine.is_current());
        heal(&mut [&mut a, &mut b, &mut c, &mut d], 4000);
        assert!(c.texts().is_empty() && !a.engine.is_member(e.id()));
        stay_open(&mut [&mut a, &mut b, &mut c, &mut d], days);

        e.engine.clock_offset = a.engine.clock_offset;
        e.engine.expire().unwrap();
        heal(&mut [&mut a, &mut b, &mut c, &mut d, &mut e], 4000);
        assert!(a.engine.is_member(e.id()));
        assert_eq!(c.texts(), ["hi from Erin"], "after {days} days");
    }
}

/// Someone who keeps asking for the newest copy would otherwise get another each time.
#[test]
fn asking_for_the_newest_copy_gives_one_answer_until_the_group_changes() {
    let [mut a, b, ..] = four();
    let first = a.say_and_find("hi");
    let copies = |a: &Peer| -> BTreeSet<PostId> {
        a.engine.unconfirmed_posts().unwrap().into_iter().collect()
    };
    let before = copies(&a);
    let a = a.restart_with_requests(&[b.id()], first);
    let second = *copies(&a).difference(&before).next().expect("sent again");
    let after = copies(&a);
    let a = a.restart_with_requests(&[b.id()], second);
    assert_eq!(copies(&a), after);
}

/// Otherwise anyone could stop us asking for someone else's message.
#[test]
fn only_the_author_can_say_that_a_request_was_answered() {
    for (liar, expected) in [(true, vec!["hi"]), (false, vec![])] {
        let [mut a, mut b, c, mut d] = four();
        let post = a.say_and_find("hi");
        give(&a, &mut b);
        // Too many changes for the keys to be kept.
        for n in 0..32 {
            let admins = [b.id(), c.id()][..1 + n % 2].to_vec();
            a.engine.set_admins(admins).unwrap();
        }
        let author = if liar { b.id() } else { a.id() };
        let db = tetherless_store::open(d.dir.path(), None).unwrap();
        let claim = "INSERT INTO answered (post, author, received) VALUES (?1, ?2, ?3)";
        let now = d.engine.now() as i64;
        db.execute(claim, params![post.0, author.0, now]).unwrap();
        drop(db);
        give(&a, &mut d);
        later(&mut [&mut a, &mut b, &mut d], 4000);
        assert_eq!(d.texts(), expected, "claimed by someone else: {liar}");
    }
}

/// Every member could claim to have answered everything, and a request has to stay small enough.
#[test]
fn a_request_with_many_answers_is_split_and_old_answers_are_forgotten() {
    let [mut a, mut b, ..] = four();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let now = a.engine.now() as i64;
    db.execute_batch("BEGIN").unwrap();
    for n in 0..500 {
        let id = format!("{n:032}").into_bytes();
        let post = "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, 2)";
        db.execute(post, params![id, now]).unwrap();
        for who in 0..3u8 {
            let claim = "INSERT INTO answered VALUES (?1, ?2, ?3, ?4)";
            db.execute(claim, params![id, [who; 32], now, who % 2])
                .unwrap();
        }
    }
    db.execute_batch("COMMIT").unwrap();
    let count = |sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
    let left = || count("SELECT count(*) FROM posts WHERE state = 2");
    let mut before = left();
    for _ in 0..4 {
        a.engine.clock_offset += 60 * 60;
        a.engine.catch_up().unwrap();
        assert!(left() < before, "{before} left");
        before = left();
    }
    assert_eq!(before, 0);
    // Bob takes them all, so none is too large.
    let requests = a.engine.take_outbox();
    assert!(requests.len() >= 4);
    for item in requests {
        b.engine.receive(item).unwrap();
    }

    a.engine.expire().unwrap();
    a.engine.clock_offset = 48 * DAY;
    let now = a.engine.now();
    a.engine.expire().unwrap();
    assert!(a.engine.compare_clocks(&[now]).unwrap(), "it was closed");
    a.engine.expire().unwrap();
    assert_eq!(count("SELECT count(*) FROM answered"), 1500);
    // Each is asked for once more before it is forgotten, which again takes several requests.
    for _ in 0..2 {
        a.engine.clock_offset += ALMOST_A_DAY;
        a.engine.expire().unwrap();
    }
    let kept =
        "SELECT count(*) FROM answered WHERE post NOT IN (SELECT id FROM posts WHERE state = 6)";
    assert_eq!(count(kept), 0);
    for _ in 0..4 {
        a.engine.clock_offset += 60 * 60;
        a.engine.expire().unwrap();
    }
    assert_eq!(count("SELECT count(*) FROM answered"), 0);
}

/// Bob cannot read Dave's request either, and Dave should not wait a week to repeat it.
#[test]
fn a_request_its_author_could_not_read_is_made_again_soon() {
    let [mut a, mut b, mut c, mut d] = four();
    b.say("early");
    give(&b, &mut a);
    give(&b, &mut c);
    let mut change = |to: &mut Peer| {
        // Too many for the keys of what came before to be kept.
        for n in 0..32 {
            let admins = [to.id(), c.id()][..1 + n % 2].to_vec();
            a.engine.set_admins(admins).unwrap();
        }
        give(&a, to);
    };
    change(&mut d);
    assert!(d.texts().is_empty());
    d.engine.clock_offset += 60;
    d.engine.catch_up().unwrap();
    change(&mut b);
    later(&mut [&mut b, &mut d], 4000);
    give(&a, &mut d);
    later(&mut [&mut a, &mut b, &mut c, &mut d], 8000);
    assert_eq!(d.texts(), ["early"]);
}

/// Someone who keeps asking for our old requests makes us repeat them all, junk included.
#[test]
fn repeated_junk_does_not_keep_out_a_message_someone_missed() {
    let [mut a, ..] = four();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let now = a.engine.now() as i64;
    db.execute_batch("BEGIN").unwrap();
    for n in 0..=1000 {
        let id = format!("{n:032}").into_bytes();
        let post = "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, 6)";
        db.execute(post, params![id, now]).unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
    let missed = format!("{:032}", 1000).into_bytes();
    let state = "SELECT state FROM posts WHERE id = ?1";
    // About half fit in each request, so this fails by chance once in a billion runs.
    let asked = (0..30).any(|_| {
        a.engine.clock_offset += 60 * 60;
        a.engine.catch_up().unwrap();
        let again = "UPDATE posts SET state = 6 WHERE state = 3 AND id != ?1";
        db.execute(again, [&missed]).unwrap();
        db.query_row(state, [&missed], |r| r.get::<_, i64>(0))
            .unwrap()
            == 3
    });
    assert!(asked);
}

/// The most posts and the most answers that fit in one request.
#[test]
fn the_largest_request_is_small_enough() {
    let [mut a, mut b, ..] = four();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let now = a.engine.now() as i64;
    db.execute_batch("BEGIN").unwrap();
    for n in 0..500u32 {
        let id = [n.to_be_bytes().to_vec(), vec![255; 28]].concat();
        let post = "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, 2)";
        db.execute(post, params![id, now]).unwrap();
        // On the last ones, since a larger position takes more space.
        for who in 0..if n < 400 { 0 } else { 4u8 } {
            let claim = "INSERT INTO answered VALUES (?1, ?2, ?3, ?4)";
            db.execute(claim, params![id, [who; 32], now, who % 2])
                .unwrap();
        }
    }
    db.execute_batch("COMMIT").unwrap();
    a.engine.take_outbox();
    a.engine.catch_up().unwrap();
    let left = "SELECT count(*) FROM posts WHERE state = 2";
    let left: i64 = db.query_row(left, [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0, "all in one request");
    let mut sent = a.engine.take_outbox();
    assert_eq!(sent.len(), 1);
    b.engine.receive(sent.remove(0)).unwrap();
}

/// Bob names posts that his message replaces, and could make them up.
#[test]
fn one_person_can_only_claim_so_many_answers() {
    for (noted, expected) in [(9_999, 10_000), (10_000, 10_000)] {
        let [mut a, mut b, c, _d] = four();
        let first = b.say_and_find("hi");
        let db = tetherless_store::open(a.dir.path(), None).unwrap();
        db.execute_batch("BEGIN").unwrap();
        for n in 0..noted {
            let claim = "INSERT INTO answered (post, author, received) VALUES (?1, ?2, ?3)";
            let id = format!("{n:032}").into_bytes();
            db.execute(claim, params![id, b.id().0, a.engine.now() as i64])
                .unwrap();
        }
        db.execute_batch("COMMIT").unwrap();
        // Alice only sees the copy that Bob sends when he is asked for the first one.
        let b = b.restart_with_requests(&[c.id()], first);
        let have = std::iter::once(first).chain(a.engine.post_ids().unwrap());
        for item in b.engine.posts_missing_from(&have.collect()).unwrap() {
            a.engine.receive(item).unwrap();
        }
        assert_eq!(a.texts(), ["hi"]);
        let count = "SELECT count(*) FROM answered WHERE author = ?1";
        let count: i64 = db.query_row(count, [b.id().0], |r| r.get(0)).unwrap();
        assert_eq!(count, expected);
    }
}

/// Someone else asks for our old request long after we stopped asking for what it named.
#[test]
fn asking_for_an_old_request_does_not_bring_back_what_we_gave_up_on() {
    for (days, expected) in [(34, 1), (36, 0)] {
        let [mut a, b, ..] = four();
        let id = [9u8; 32];
        let db = tetherless_store::open(a.dir.path(), None).unwrap();
        let post = "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, 2)";
        let received = a.engine.now() as i64 - days * DAY as i64;
        db.execute(post, params![id, received]).unwrap();
        let before = a.engine.post_ids().unwrap();
        a.engine.catch_up().unwrap();
        let after = a.engine.post_ids().unwrap();
        let request = *after.difference(&before).next().expect("asked once");
        db.execute("UPDATE posts SET state = 3 WHERE id = ?1", [id])
            .unwrap();
        drop(db);

        let mut a = a.restart_with_requests(&[b.id()], request);
        a.engine.catch_up().unwrap();
        let sent = a.engine.post_ids().unwrap();
        let requests = sent.difference(&after).count();
        assert_eq!(requests, expected, "after {days} days");
    }
}

/// Dave has read a message, but cannot tell that a copy he cannot read is the same one.
#[test]
fn someone_who_comes_back_does_not_cause_a_copy_for_newcomers() {
    for carol_lies in [false, true] {
        let [mut a, mut b, c, mut d] = with_one_admin();
        b.engine.remove(c.id()).unwrap();
        b.say("about Carol");
        give(&b, &mut d);
        assert_eq!(d.texts(), ["about Carol"]);
        a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
        heal(&mut [&mut a, &mut b], 240);
        let mut e = Peer::new(9);
        admit(&mut a, &mut [&mut e]);
        heal(&mut [&mut a, &mut b, &mut e], 4000);
        assert!(e.texts().is_empty());
        if carol_lies {
            // As if she had said that Dave has not read what these carried.
            let db = tetherless_store::open(d.dir.path(), None).unwrap();
            for post in b.engine.post_ids().unwrap() {
                let lie = "INSERT INTO answered VALUES (?1, ?2, ?3, 1)";
                let now = d.engine.now() as i64;
                db.execute(lie, params![post.0, c.id().0, now]).unwrap();
            }
        }
        let everyone = &mut [&mut a, &mut b, &mut d, &mut e];
        heal(everyone, 4000);
        stay_open(everyone, 16);
        assert_eq!(e.texts(), Vec::<String>::new(), "Carol lies: {carol_lies}");
    }
}

/// Dave missed a message, so he gets it even though Erin, who is new, can then read it too.
#[test]
fn someone_who_missed_a_message_gets_it_though_someone_new_joined() {
    for carol_lies in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        let known = c.say_and_find("from Carol");
        give(&c, &mut d);
        let missed = b.say_and_find("missed");
        give(&b, &mut a);
        give(&b, &mut c);
        // Too many changes for the keys to be kept.
        for n in 0..32 {
            let admins = [b.id(), c.id()][..1 + n % 2].to_vec();
            a.engine.set_admins(admins).unwrap();
        }
        let mut e = Peer::new(9);
        admit(&mut a, &mut [&mut e]);
        if carol_lies {
            // Her app will say that it carried the same as a message that Dave has read.
            let db = tetherless_store::open(c.dir.path(), None).unwrap();
            let lie = "INSERT INTO sent SELECT ?1, message, step FROM sent WHERE post = ?2";
            db.execute(lie, params![missed.0, known.0]).unwrap();
        }
        let everyone = &mut [&mut a, &mut b, &mut c, &mut d, &mut e];
        later(everyone, 240);
        let db = tetherless_store::open(everyone[3].dir.path(), None).unwrap();
        let claims =
            "SELECT count(*) FROM answered WHERE post = ?1 AND author = ?2 AND lacking = 0";
        let claims = |who: MemberId| -> i64 {
            db.query_row(claims, params![missed.0, who.0], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(claims(everyone[2].id()), i64::from(carol_lies));
        later(everyone, 4000);
        let read = everyone[3].texts();
        assert!(read.contains(&"missed".into()), "Carol lies: {carol_lies}");
        assert_eq!(claims(everyone[1].id()), 1, "Bob is not asked again");
    }
}

/// Bob says what else carried a message, once for as long as Dave can still get that.
#[test]
fn what_carried_a_message_is_said_again_only_if_needed() {
    let [mut a, mut b, _c, mut d] = four();
    let dave = d.id();
    let missed = b.say_and_find("missed");
    give(&b, &mut a);
    admit(&mut a, &mut [&mut Peer::new(9)]);
    give(&a, &mut b);
    let ask = |b: Peer, post: PostId| {
        let db = tetherless_store::open(b.dir.path(), None).unwrap();
        let ask = "INSERT INTO requests VALUES (?1, ?2, 0)";
        db.execute(ask, params![dave.0, post.0]).unwrap();
        let before = b.engine.post_ids().unwrap();
        let mut b = b.restart();
        b.engine.catch_up().unwrap();
        let after = b.engine.post_ids().unwrap();
        // What we said, by its kind. The address may be sent as well.
        let kind = "SELECT hex(substr(message, 2, 1)) FROM sent WHERE post = ?1";
        let kind = |id: &PostId| -> String { db.query_row(kind, [id.0], |r| r.get(0)).unwrap() };
        let new: Vec<_> = after.difference(&before).copied().collect();
        assert!(new.iter().all(|id| kind(id) != "00"), "not the text");
        (b, new.into_iter().find(|id| kind(id) == "05"))
    };
    let (b, first) = ask(b, missed);
    first.expect("said");
    let (mut b, none) = ask(b, missed);
    assert_eq!(none, None, "Dave can still get the first");
    // With new keys he cannot.
    give(&a, &mut d);
    a.engine.remove(d.id()).unwrap();
    give(&a, &mut d);
    admit(&mut a, &mut [&mut d]);
    give(&a, &mut b);
    let (b, first) = ask(b, missed);
    let first = first.expect("said for his new keys");
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let expire = "UPDATE posts SET body = NULL WHERE id = ?1";
    db.execute(expire, [first.0]).unwrap();
    drop(db);
    // This time he asks for what Bob said, which he could not read.
    let (_, second) = ask(b, first);
    assert!(second.is_some(), "said again");
}

/// Bob's app says what else carried a message. Only whoever still needs it keeps that, and only
/// so much from one person.
#[test]
fn what_carried_a_message_is_kept_only_by_who_needs_it() {
    for (noted, expected) in [(9_999, 1), (10_000, 0)] {
        let [mut a, mut b, _c, mut d] = four();
        let missed = b.say_and_find("missed");
        give(&b, &mut a);
        let mut e = Peer::new(9);
        admit(&mut a, &mut [&mut e]);
        give(&a, &mut b);
        give_steps(&a, &mut d);
        let db = tetherless_store::open(d.dir.path(), None).unwrap();
        // As if he had asked for it, and Bob had claimed to have sent much else that he lacks.
        let post = "INSERT INTO posts (id, step, received, state) VALUES (?1, zeroblob(32), ?2, 3)";
        let now = d.engine.now() as i64;
        db.execute(post, params![missed.0, now]).unwrap();
        db.execute_batch("BEGIN").unwrap();
        for n in 0..noted {
            let claim = "INSERT INTO answered VALUES (?1, ?2, ?3, 1)";
            let id = format!("{n:032}").into_bytes();
            db.execute(claim, params![id, b.id().0, now]).unwrap();
        }
        db.execute_batch("COMMIT").unwrap();

        let other = tetherless_store::open(b.dir.path(), None).unwrap();
        let ask = "INSERT INTO requests VALUES (?1, ?2, 0)";
        other.execute(ask, params![d.id().0, missed.0]).unwrap();
        drop(other);
        let b = b.restart();
        for (who, expected) in [(&mut a, 0), (&mut e, 0), (&mut d, expected)] {
            // They pass on what Bob said, but not the message itself.
            let have = std::iter::once(missed).chain(who.engine.post_ids().unwrap());
            let items = b.engine.posts_missing_from(&have.collect()).unwrap();
            assert!(!items.is_empty());
            for item in items {
                who.engine.receive(item).unwrap();
            }
            let db = tetherless_store::open(who.dir.path(), None).unwrap();
            let kept = "SELECT count(*) FROM answered WHERE post = ?1 AND lacking = 1";
            let kept: i64 = db.query_row(kept, [missed.0], |r| r.get(0)).unwrap();
            assert_eq!(kept, expected, "with {noted} before");
        }
    }
}

/// Bob says "missed", which Dave will not be able to read, and then Erin joins.
fn one_missed_and_one_new() -> ([Peer; 5], PostId) {
    let [mut a, mut b, c, d] = four();
    let missed = b.say_and_find("missed");
    give(&b, &mut a);
    // Too many changes for the keys to be kept.
    for n in 0..32 {
        let admins = [b.id(), c.id()][..1 + n % 2].to_vec();
        a.engine.set_admins(admins).unwrap();
    }
    let mut e = Peer::new(9);
    admit(&mut a, &mut [&mut e]);
    ([a, b, c, d, e], missed)
}

/// Bob comes back after a month, and Dave is away until Bob has already answered his request.
#[test]
fn an_author_who_comes_back_late_can_still_send_what_someone_missed() {
    for (author, asker) in [(33, 36), (33, 38), (34, 36)] {
        let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
        give(&a, &mut d);
        stay_open(&mut [&mut a, &mut d, &mut e], author - 1);
        b.engine.clock_offset = author * DAY;
        stay_open(&mut [&mut a, &mut b, &mut e], asker);
        d.engine.clock_offset = asker * DAY;
        stay_open(&mut [&mut a, &mut b, &mut d, &mut e], asker + 20);
        assert_eq!(d.texts(), ["missed"], "days {author} and {asker}");
    }
}

/// Bob is only ever online long enough to hear requests and answer them once.
#[test]
fn an_author_who_is_hardly_online_can_still_send_what_someone_missed() {
    let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
    give(&a, &mut d);
    for day in [30, 38, 46] {
        stay_open(&mut [&mut a, &mut d, &mut e], day);
        b.engine.clock_offset = day * DAY;
        b.engine.expire().unwrap();
        give(&a, &mut b);
        b.engine.catch_up().unwrap();
        give(&b, &mut a);
    }
    stay_open(&mut [&mut a, &mut d, &mut e], 48);
    assert_eq!(d.texts(), ["missed"]);
}

/// Carol asks for it first, and what Bob says reaches Dave before the message itself.
#[test]
fn what_carried_a_message_may_arrive_before_it() {
    let ([mut a, mut b, c, mut d, mut e], missed) = one_missed_and_one_new();
    give_steps(&a, &mut b);
    give_steps(&a, &mut d);
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let ask = "INSERT INTO requests VALUES (?1, ?2, 0)";
    db.execute(ask, params![c.id().0, missed.0]).unwrap();
    drop(db);
    let mut b = b.restart();
    b.engine.catch_up().unwrap();
    let have = d.engine.post_ids().unwrap();
    let mut items = b.engine.posts_missing_from(&have).unwrap();
    items.sort_by_key(|item| item.post_id() == Some(missed));
    assert_eq!(items.last().unwrap().post_id(), Some(missed));
    assert!(items.len() > 1);
    for item in items {
        d.engine.receive(item).unwrap();
    }
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 1);
    assert_eq!(d.texts(), ["missed"]);
}

/// Bob can only make Dave say once that he still needs a message, until a week has passed.
#[test]
fn saying_again_what_carried_a_message_does_not_make_us_ask_again() {
    let ([a, mut b, _c, mut d, _e], missed) = one_missed_and_one_new();
    give(&a, &mut b);
    give(&a, &mut d);
    let dave = tetherless_store::open(d.dir.path(), None).unwrap();
    // However long this takes, he has sent each request that he wants to by the end of the hour.
    let requests = |d: &mut Peer| -> i64 {
        d.engine.clock_offset += 60 * 60;
        d.engine.catch_up().unwrap();
        let count = "SELECT count(*) FROM sent
                     WHERE hex(substr(message, 2, 1)) IN ('02', '04') AND instr(message, ?1)";
        dave.query_row(count, [missed.0], |r| r.get(0)).unwrap()
    };
    for expected in [1, 0] {
        // He has asked.
        let asked = "UPDATE posts SET state = 3 WHERE id = ?1";
        dave.execute(asked, [missed.0]).unwrap();
        let before = requests(&mut d);
        let db = tetherless_store::open(b.dir.path(), None).unwrap();
        // As if what Bob said before had expired.
        let expire = "UPDATE posts SET body = NULL WHERE id IN (
                          SELECT post FROM sent WHERE hex(substr(message, 2, 1)) = '05')";
        db.execute(expire, []).unwrap();
        let ask = "INSERT INTO requests VALUES (?1, ?2, 0)";
        db.execute(ask, params![d.id().0, missed.0]).unwrap();
        drop(db);
        b = b.restart();
        b.engine.catch_up().unwrap();
        let have = d.engine.post_ids().unwrap();
        let items = b.engine.posts_missing_from(&have).unwrap();
        assert!(!items.is_empty());
        for item in items {
            d.engine.receive(item).unwrap();
        }
        assert_eq!(requests(&mut d) - before, expected);
    }
}

/// An ordinary request that arrives later does not replace one that says he needs it.
#[test]
fn a_waiting_request_still_says_that_someone_needs_a_message() {
    let ([a, mut b, _c, mut d, _e], missed) = one_missed_and_one_new();
    give(&a, &mut b);
    give(&a, &mut d);
    d.engine.clock_offset += 60;
    d.engine.catch_up().unwrap();
    let dave = tetherless_store::open(d.dir.path(), None).unwrap();
    let request = "SELECT post FROM sent WHERE hex(substr(message, 2, 1)) = '02'";
    let request = PostId(dave.query_row(request, [], |r| r.get(0)).unwrap());
    let mut items = d
        .engine
        .posts_missing_from(&b.engine.post_ids().unwrap())
        .unwrap();
    // Last, since anything that arrives makes Bob answer what is waiting.
    items.sort_by_key(|item| item.post_id() == Some(request));
    let last = items.pop().unwrap();
    assert_eq!(last.post_id(), Some(request));
    for item in items {
        b.engine.receive(item).unwrap();
    }
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let ask = "INSERT INTO requests VALUES (?1, ?2, 1)";
    db.execute(ask, params![d.id().0, missed.0]).unwrap();
    b.engine.receive(last).unwrap();
    b.engine.catch_up().unwrap();
    give(&b, &mut d);
    assert_eq!(d.texts(), ["missed"]);
}

/// Dave cannot read Bob's message. Bob says on day 33 what carried it, and Dave hears that on day
/// 36, after his usual requests have ended. Bob has gone by then.
fn told_late() -> [Peer; 4] {
    let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
    give(&a, &mut d);
    stay_open(&mut [&mut a, &mut d, &mut e], 32);
    b.engine.clock_offset = 33 * DAY;
    stay_open(&mut [&mut a, &mut b, &mut e], 36);
    d.engine.clock_offset = 36 * DAY;
    [a, b, d, e]
}

/// Long enough to forget what Bob said, if it did not ask first.
#[test]
fn someone_away_for_months_still_asks_for_what_they_missed() {
    let [mut a, mut b, mut d, mut e] = told_late();
    stay_open(&mut [&mut a, &mut d, &mut e], 37);
    assert!(d.texts().is_empty());
    stay_open(&mut [&mut a, &mut b, &mut e], 90);
    d.engine.clock_offset = 90 * DAY;
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 110);
    assert_eq!(d.texts(), ["missed"]);
}

/// He may not stay until the next weekly request.
#[test]
fn an_author_invited_back_is_asked_at_once_for_what_they_told_us_about() {
    let [mut a, mut b, mut d, mut e] = told_late();
    a.engine.remove(b.id()).unwrap();
    give(&a, &mut b);
    stay_open(&mut [&mut a, &mut d, &mut e], 37);
    assert!(d.texts().is_empty());
    b.engine.clock_offset = 37 * DAY;
    admit(&mut a, &mut [&mut b]);
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 38);
    assert_eq!(d.texts(), ["missed"]);
}

/// Dave's clock is a year ahead when he hears what Bob said. Bob then misses the first request.
#[test]
fn a_clock_that_was_ahead_does_not_stop_the_weekly_requests() {
    let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
    give(&a, &mut d);
    stay_open(&mut [&mut a, &mut d, &mut e], 29);
    b.engine.clock_offset = 30 * DAY;
    b.engine.expire().unwrap();
    give(&a, &mut b);
    b.engine.catch_up().unwrap();
    give(&b, &mut a);
    a.engine.clock_offset = 30 * DAY;
    d.engine.clock_offset = 395 * DAY;
    give(&a, &mut d);
    d.engine.expire().unwrap();
    d.engine.catch_up().unwrap();
    d.engine.clock_offset = 30 * DAY;
    stay_open(&mut [&mut a, &mut d, &mut e], 40);
    b.engine.clock_offset = 40 * DAY;
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 70);
    assert_eq!(d.texts(), ["missed"]);
}

/// Fills Dave's notes about what Bob has answered.
fn fill_claims(d: &Peer, author: MemberId, count: u32) {
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    let fill = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < ?3)
                INSERT INTO answered SELECT randomblob(32), ?1, ?2, 0 FROM n";
    let values = params![author.0, d.engine.now() as i64, count];
    db.execute(fill, values).unwrap();
}

#[test]
fn many_answers_do_not_crowd_out_a_message_we_still_lack() {
    let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
    fill_claims(&d, b.id(), 10_000);
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 80);
    assert_eq!(d.texts(), ["missed"]);
}

/// Otherwise Dave would say for weeks that he needs it, and Frank would be sent it.
#[test]
fn a_message_we_have_read_is_not_asked_for_even_with_many_answers() {
    let ([mut a, mut b, _c, mut d, mut e], _) = one_missed_and_one_new();
    give(&a, &mut b);
    b.engine.catch_up().unwrap();
    give(&a, &mut d);
    d.engine.clock_offset += 60;
    d.engine.catch_up().unwrap();
    give(&d, &mut b);
    b.engine.catch_up().unwrap();
    give(&b, &mut d);
    assert!(d.texts().is_empty(), "only told what carried it");
    fill_claims(&d, b.id(), 10_000);
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e], 6);
    assert_eq!(d.texts(), ["missed"]);
    let mut f = Peer::new(10);
    f.engine.clock_offset = a.engine.clock_offset;
    admit(&mut a, &mut [&mut f]);
    stay_open(&mut [&mut a, &mut b, &mut d, &mut e, &mut f], 25);
    assert!(f.texts().is_empty());
}

/// Carol could not read Dave's old request, so he makes a new one. It must still include what Bob
/// told him about.
#[test]
fn a_request_made_again_includes_what_we_were_told_about() {
    let [mut a, _b, mut d, mut e] = told_late();
    stay_open(&mut [&mut a, &mut d, &mut e], 37);
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    let sent = || -> i64 {
        db.query_row("SELECT count(*) FROM sent", [], |r| r.get(0))
            .unwrap()
    };
    let before = sent();
    d.engine.clock_offset += 2 * 60 * 60;
    d.engine.expire().unwrap();
    assert_eq!(sent(), before, "nothing to ask for yet");
    db.execute(
        "INSERT INTO requests SELECT ?1, post, 0 FROM sent ORDER BY rowid DESC LIMIT 1",
        [a.id().0],
    )
    .unwrap();
    d.engine.expire().unwrap();
    d.engine.clock_offset += 2 * 60 * 60;
    d.engine.expire().unwrap();
    assert_eq!(sent(), before + 1, "asks again");
}

/// Bob's change loses while he is away. Whoever read his message was on the losing side too.
#[test]
fn a_confirmation_from_the_losing_side_does_not_count_however_late() {
    for days in [6, 8, 60] {
        let [mut a, mut b, mut c, mut d] = four();
        let earlier = b.say_and_find("before the split");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        b.confirmed(earlier);
        a.engine.set_admins(vec![]).unwrap();
        b.engine.remove(d.id()).unwrap();
        let post = b.say_and_find("only Carol saw this");
        give(&b, &mut c);
        b.confirmed(post);
        let held = |p: &Peer| -> Vec<bool> {
            let all = p.engine.messages().unwrap();
            all.iter().map(|m| m.held).collect()
        };
        assert_eq!(held(&b), [true, true]);
        b.engine.take_events();
        for p in [&mut a, &mut b, &mut c, &mut d] {
            p.engine.clock_offset = days * DAY;
            p.engine.expire().unwrap();
        }
        heal(&mut [&mut a, &mut b, &mut d], 4000);
        assert_together(&[&a, &b, &d]);
        assert_eq!(a.texts(), ["before the split"]);
        assert_eq!(held(&b), [true, false], "after {days} days");
        let told = b.engine.take_events().contains(&Event::StatusChanged);
        assert!(told, "the window must not go on saying it arrived");
        assert_eq!(held(&b.restart()), [true, false]);
    }
}

/// Otherwise the window goes on saying it is waiting.
#[test]
fn a_message_reaching_someone_is_announced_once() {
    let [mut a, ..] = four();
    let post = a.say_and_find("hello");
    a.engine.take_events();
    a.confirmed(post);
    assert_eq!(a.engine.take_events(), [Event::StatusChanged]);
    a.confirmed(post);
    assert_eq!(a.engine.take_events(), [], "said already");
}

/// Otherwise the window goes on saying that it is waiting for someone, however often it is sent.
#[test]
fn sending_a_message_again_is_announced() {
    let [mut a, mut b, _c, mut d] = four();
    b.say("early");
    give(&b, &mut a);
    // Too many changes for Dave to read it.
    for n in 0..31 {
        let admins = if n % 2 == 0 { vec![b.id()] } else { vec![] };
        a.engine.set_admins(admins).unwrap();
    }
    // Bob is away.
    for half_day in 0..=18 {
        for p in [&mut a, &mut b, &mut d] {
            p.engine.clock_offset = half_day * DAY / 2;
            p.engine.expire().unwrap();
        }
        sync(&mut [&mut a, &mut d]);
    }
    let carried = |p: &Peer| p.engine.messages().unwrap()[0].carried;
    assert!(carried(&b), "waiting");
    b.engine.take_events();
    sync(&mut [&mut a, &mut b, &mut d]);
    assert_eq!(d.texts(), ["early"]);
    assert!(carried(&b), "being sent again");
    assert!(b.engine.take_events().contains(&Event::StatusChanged));
}

/// Two messages can have the same author, text and time.
#[test]
fn a_message_keeps_its_own_number() {
    let [mut a, mut b, ..] = four();
    a.say("same");
    a.say("same");
    let numbers = |p: &Peer| -> Vec<i64> {
        let all = p.engine.messages().unwrap();
        all.iter().map(|m| m.number).collect()
    };
    let before = numbers(&a);
    assert_ne!(before[0], before[1]);
    b.engine.take_events();
    give(&a, &mut b);
    let events = b.engine.take_events().into_iter();
    let announced: Vec<_> = events
        .filter_map(|e| match e {
            Event::Message(m) => Some(m.number),
            _ => None,
        })
        .collect();
    assert_eq!(announced, numbers(&b));
    give(&b, &mut a);
    let a = a.restart();
    assert_eq!(numbers(&a)[..2], before);
}

/// The inviter's app was closed, so nothing came of it.
#[test]
fn a_join_that_never_started_does_not_stop_us_creating_a_group() {
    let mut a = Peer::new(1);
    a.engine.create_community().unwrap();
    let invite = a.engine.create_invite().unwrap();
    let mut b = Peer::new(2);
    b.engine.start_join(&invite).unwrap();
    b.engine.create_community().unwrap();
}

/// Even if our clock was ahead when we moved to the one before.
#[test]
fn a_new_address_counts_after_the_clock_is_put_right() {
    let [mut a, mut b, ..] = four();
    for (offset, relay) in [
        (400 * DAY, "https://old.example/"),
        (0, "https://new.example/"),
    ] {
        b.engine.clock_offset = offset;
        b.engine.set_address([8; 32], relay.into()).unwrap();
        give(&b, &mut a);
        let known = a.engine.contacts().unwrap();
        assert_eq!(
            known.iter().find(|k| k.member == b.id()).unwrap().relay,
            relay
        );
    }
}

/// An address that arrives late must not replace a newer one.
#[test]
fn an_old_address_does_not_replace_a_newer_one() {
    // They may have moved to another relay, or to another endpoint on the same one.
    for (endpoint, relay) in [
        (9, "https://new.example/"),
        (8, "https://new.example/"),
        (9, "https://old.example/"),
    ] {
        let [mut a, mut b, ..] = four();
        let mut moves_to = |endpoint: u8, relay: &str| {
            let had = b.engine.post_ids().unwrap();
            b.engine.set_address([endpoint; 32], relay.into()).unwrap();
            b.engine.posts_missing_from(&had).unwrap()
        };
        let old = moves_to(8, "https://old.example/");
        let new = moves_to(endpoint, relay);
        for item in new.into_iter().chain(old) {
            a.engine.receive(item).unwrap();
        }
        let known = a.engine.contacts().unwrap();
        let bob = known.iter().find(|k| k.member == b.id()).unwrap();
        assert_eq!((bob.endpoint, &*bob.relay), ([endpoint; 32], relay));
    }
}

/// Bob's removal of Dave lost, so what he wrote after it must wait until Dave is gone. That can be
/// after we stop sending it, but whoever missed it still asks each week.
#[test]
fn a_message_held_back_for_over_a_week_arrives_once_it_is_asked_for() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![d.id(), b.id()]).unwrap();
    b.engine.remove(d.id()).unwrap();
    b.say("not for dave");
    give_steps(&a, &mut c);
    give(&b, &mut c);
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 4000);
    stay_open(&mut [&mut a, &mut b, &mut c, &mut d], 9);
    assert!(a.texts().is_empty() && c.texts().is_empty());
    a.engine.remove(d.id()).unwrap();
    stay_open(&mut [&mut a, &mut b, &mut c, &mut d], 16);
    assert_eq!((a.texts(), c.texts()), (b.texts(), b.texts()));
    assert!(d.texts().is_empty());
}

/// Otherwise it looks as if everyone else is offline.
#[test]
fn we_are_told_once_if_nothing_can_be_sent() {
    let mut a = Peer::new(1);
    a.engine.create_community().unwrap();
    a.engine.take_outbox();
    a.engine.take_events();
    let marks = a.dir.path().join("marks");
    let mut names = std::fs::read_dir(&marks).unwrap();
    let name = names.find_map(|f| {
        let name = f.unwrap().file_name().into_string().unwrap();
        (!name.contains('.')).then_some(name)
    });
    // Takes the place of the file that the mark is written to first.
    let in_the_way = marks.join(format!("{}.new", name.unwrap()));
    for _ in 0..2 {
        std::fs::create_dir(&in_the_way).unwrap();
        a.say("hello");
        assert!(a.engine.take_outbox().is_empty());
        assert_eq!(a.engine.take_events(), [Event::CannotSend]);
        assert!(a.engine.take_outbox().is_empty());
        assert_eq!(a.engine.take_events(), [], "said already");
        assert!(a.engine.cannot_send());
        std::fs::remove_dir(&in_the_way).unwrap();
        assert_eq!(a.engine.take_outbox().len(), 1, "sent after all");
        assert!(!a.engine.cannot_send(), "the warning goes away");
    }
}

// Joining keys that are properly signed, but odd

impl Peer {
    fn signer(&self) -> SignatureKeyPair {
        postcard::from_bytes(&self.engine.identity().to_secret_bytes()).unwrap()
    }

    /// A real joining key, saved in this profile. It counts from and until these days from now, and
    /// is padded with this many bytes.
    fn package(&self, from: i64, until: i64, extra: usize) -> Vec<u8> {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
        let signer = self.signer();
        let who = CredentialWithKey {
            credential: BasicCredential::new(self.id().0.to_vec()).into(),
            signature_key: signer.public().into(),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let day = |n: i64| now.as_secs().checked_add_signed(n * DAY as i64).unwrap();
        let mut builder =
            KeyPackage::builder().key_package_lifetime(Lifetime::init(day(from), day(until)));
        if extra > 0 {
            let junk = Extension::Unknown(0xf0aa, UnknownExtension(vec![0; extra]));
            builder = builder
                .key_package_extensions(Extensions::single(junk).unwrap())
                .capabilities_policy(CapabilitiesPolicy::Widen);
        }
        let suite = Ciphersuite::MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44;
        let bundle = builder.build(suite, &mls, &signer, who).unwrap();
        bundle.key_package().tls_serialize_detached().unwrap()
    }

    /// What someone's app sends to be added back. A member can always sign one.
    fn rejoin(&self, package: Vec<u8>) -> Item {
        let tip = self.engine.log_tip().unwrap();
        Item::Rejoin(self.engine.identity().sign_rejoin(tip, package).unwrap())
    }
}

/// Puts someone else's encryption key in a joining key, and signs it again.
fn with_key_of(package: &[u8], other: &[u8], signer: &SignatureKeyPair) -> Vec<u8> {
    const LEAF: usize = 4 + 2 + 1216;
    const SIGNED: usize = 2 + 2420;
    let sign = |label: &str, content: &[u8]| {
        let label = format!("MLS 1.0 {label}");
        let mut signed = vec![label.len() as u8];
        signed.extend(label.as_bytes());
        // The shortest way to write this length, as MLS requires.
        match content.len() {
            n if n < 16384 => signed.extend((0x4000 | n as u16).to_be_bytes()),
            n => signed.extend((0x8000_0000 | n as u32).to_be_bytes()),
        }
        signed.extend(content);
        let signature = signer.sign(&signed).unwrap();
        [&(0x4000u16 | 2420).to_be_bytes()[..], &signature].concat()
    };
    // It ends with the signature of the leaf, no extensions, and its own signature.
    let mut leaf = package[LEAF..package.len() - SIGNED - 1 - SIGNED].to_vec();
    leaf[2..2 + 1216].copy_from_slice(&other[LEAF + 2..LEAF + 2 + 1216]);
    let leaf_signature = sign("LeafNodeTBS", &leaf);
    let mut out = [&package[..LEAF], &leaf, &leaf_signature, &[0]].concat();
    let signature = sign("KeyPackageTBS", &out);
    out.extend(signature);
    out
}

/// OpenMLS checks everyone's joining key by the PC's clock each time someone joins, and refuses any
/// older than 84 days. The other one is from someone whose clock is ahead of everyone's.
#[test]
fn joining_works_whatever_the_dates_in_joining_keys() {
    for (from, until) in [(-100, -16), (2, 86)] {
        let [mut a, mut b, mut c, mut d] = [1, 2, 3, 4].map(Peer::new);
        a.engine.create_community().unwrap();
        admit(&mut a, &mut [&mut b, &mut c]);
        let invite = a.engine.create_invite().unwrap();
        d.engine.start_join(&invite).unwrap();
        let package = d.package(from, until, 0);
        let asked = a.engine.check_join(d.id(), &invite.secret, &package);
        a.engine.admit(vec![asked.unwrap()]).unwrap();
        // Bob and Carol apply the step, and Dave joins from it.
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_together(&[&a, &b, &c, &d]);

        let mut eve = Peer::new(5);
        admit(&mut a, &mut [&mut eve]);
        let back = b.rejoin(b.package(from, until, 0));
        a.engine.receive(back).unwrap();
        a.engine.repair().unwrap();
        a.say("everyone");
        sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut eve]);
        assert_together(&[&a, &b, &c, &d, &eve]);
        assert_eq!((b.texts(), eve.texts()), (a.texts(), a.texts()));
    }
}

/// The admin's app would answer by itself, with a step too large for anyone else to accept. It
/// would then be alone on that step.
#[test]
fn an_oversized_joining_key_is_refused() {
    let [mut a, mut b, _c, d] = four();
    for extra in [16 * 1024, 5 * 1024 * 1024] {
        let request = d.rejoin(d.package(0, 1, extra));
        a.engine.receive(request).unwrap();
        assert_eq!(a.engine.rejoin_requests(), [], "nor kept or passed on");
        assert!(!a.engine.needs_repair().unwrap());
    }
    a.engine.receive(d.rejoin(vec![0; 8_000_000])).unwrap();
    assert_eq!(a.engine.rejoin_requests(), []);

    let mut eve = Peer::new(5);
    let invite = a.engine.create_invite().unwrap();
    eve.engine.start_join(&invite).unwrap();
    let package = eve.package(0, 1, 5 * 1024 * 1024);
    let asked = a.engine.check_join(eve.id(), &invite.secret, &package);
    assert!(asked.is_err());
    a.say("still here");
    give(&a, &mut b);
    assert_eq!(b.texts(), ["still here"]);
}

/// Dave copies the key in Carol's request, or one that is in use, so that both cannot be added.
#[test]
fn a_copied_joining_key_does_not_hold_up_others() {
    for copies_request in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        let carols = c.package(0, 1, 0);
        let copied = match copies_request {
            true => carols.clone(),
            false => {
                let used = b.package(0, 1, 0);
                a.engine.receive(b.rejoin(used.clone())).unwrap();
                a.engine.repair().unwrap();
                sync(&mut [&mut a, &mut b, &mut c, &mut d]);
                used
            }
        };
        let copied = with_key_of(&d.package(0, 1, 0), &copied, &d.signer());
        let steps = a.engine.step_ids().unwrap().len();
        a.engine.receive(c.rejoin(carols)).unwrap();
        a.engine.receive(d.rejoin(copied)).unwrap();
        let result = a.engine.repair();
        assert_eq!(result.is_ok(), copies_request, "{result:?}");
        assert_eq!(a.engine.step_ids().unwrap().len(), steps + 1);
        assert!(
            !a.engine.needs_repair().unwrap(),
            "does not try each second"
        );
        a.say("hello");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_together(&[&a, &b, &c, &d]);
        assert_eq!(c.texts(), ["hello"]);
    }
}

/// Two people join in the same quarter of a second, one with keys that cannot be used.
#[test]
fn someone_who_joins_with_a_copied_key_does_not_hold_up_others() {
    let [mut a, b, ..] = four();
    let used = b.package(0, 1, 0);
    a.engine.receive(b.rejoin(used.clone())).unwrap();
    a.engine.repair().unwrap();
    let (mut eve, mut finn) = (Peer::new(5), Peer::new(6));
    let mut waiting = Vec::new();
    for (p, copies) in [(&mut eve, true), (&mut finn, false)] {
        let invite = a.engine.create_invite().unwrap();
        let mut package = p.engine.start_join(&invite).unwrap();
        if copies {
            package = with_key_of(&package, &used, &p.signer());
        }
        let asked = a.engine.check_join(p.id(), &invite.secret, &package);
        waiting.push((invite, asked.unwrap()));
    }
    let (invites, waiting): (Vec<_>, Vec<_>) = waiting.into_iter().unzip();
    a.engine.admit(waiting).unwrap_err();
    give(&a, &mut finn);
    assert!(finn.engine.is_current() && !a.engine.is_member(eve.id()));
    let left = |i: usize| {
        let secret = &invites[i].secret;
        a.engine.invite_is_valid(&secret.fingerprint()).unwrap()
    };
    assert!(
        left(0) && !left(1),
        "only the invite that worked is used up"
    );
}

/// The log would say that Dave is gone, but he would have the group's keys.
#[test]
fn a_step_may_not_change_the_same_person_twice() {
    let [mut a, b, _c, d] = four();
    let tip = b.engine.log_tip().unwrap();
    let package = d.package(0, 1, 0);
    let asked = d.engine.identity().sign_rejoin(tip, package.clone());
    let back = Change::AddBack(asked.unwrap().request);
    let changes = vec![back, Change::Remove(d.id())];
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let find = "SELECT value FROM meta WHERE name = 'group'";
    let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
    let mut group = Group::load(&mls, &id).unwrap().unwrap();
    let newcomer = Newcomer::parse(&mls, &package).unwrap();
    let me = b.engine.identity();
    let members = group.members().unwrap();
    let payload = group
        .commit(&mls, me, tip, &changes, &[newcomer], &members)
        .unwrap();
    let hash = Payload::hash(&payload.encode());
    let header = Header::child(tip, b.id(), changes, hash);
    let step = Item::Step {
        signed: me.sign_header(header.clone()).unwrap().encode(),
        payload: Some(payload.encode()),
    };
    assert!(matches!(a.engine.receive(step), Ok(None)));
    assert!(a.engine.is_current() && a.engine.is_member(d.id()));

    // Nor would the keys be accepted, if the log had allowed it.
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let mut group = Group::load(&mls, &id).unwrap().unwrap();
    let without = Header::child(tip, b.id(), vec![Change::Remove(d.id())], hash);
    let without = a.engine.roster().unwrap().apply(&without).unwrap();
    let applied = group.apply(&mls, &header, &payload, &without);
    assert!(matches!(
        applied,
        Err(tetherless_crypto::Error::BadGroupData)
    ));
}

impl Peer {
    /// Encrypts anything at all as a message, whatever this person's app allows.
    fn craft(&self, content: &impl serde::Serialize) -> Item {
        let content = postcard::to_allocvec(content).unwrap();
        self.craft_bytes(&[&[1], &content[..]].concat())
    }

    fn craft_bytes(&self, content: &[u8]) -> Item {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
        let find = "SELECT value FROM meta WHERE name = 'group'";
        let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
        let mut group = Group::load(&mls, &id).unwrap().unwrap();
        let step = self.engine.log_tip().unwrap();
        let me = self.engine.identity();
        let body = group.encrypt(&mls, me, step, content).unwrap();
        Item::Post { step, body }
    }
}

/// Bob's app is altered, and sends what ours never would.
#[test]
fn messages_that_are_too_long_and_strange_addresses_are_ignored() {
    let [mut a, b, ..] = four();
    let relay = |a: &Peer| {
        let known = a.engine.contacts().unwrap();
        let bob = known.into_iter().find(|k| k.member == b.id());
        bob.unwrap().relay
    };
    let text = |n: u8, text: String| {
        (
            0u8,
            [n; 16],
            0u64,
            None::<u64>,
            Vec::<[u8; 32]>::new(),
            text,
        )
    };
    let address = |relay: String| (1u8, [9u8; 32], relay, u64::MAX >> 1);
    a.engine
        .receive(b.craft(&text(1, "x".repeat(MAX_TEXT + 1))))
        .unwrap();
    for bad in [
        "http://relay.example/".into(),
        format!("https://{}/", "x".repeat(256)),
    ] {
        a.engine.receive(b.craft(&address(bad))).unwrap();
    }
    assert!(a.texts().is_empty());
    assert_eq!(relay(&a), RELAY);

    // Control: these are allowed, so the others were refused for the right reason.
    let longest = "x".repeat(MAX_TEXT);
    let good = "https://other.example/".to_string();
    a.engine
        .receive(b.craft(&text(2, longest.clone())))
        .unwrap();
    a.engine.receive(b.craft(&address(good.clone()))).unwrap();
    assert_eq!(a.texts(), [longest]);
    assert_eq!(relay(&a), good);
}

/// Everyone would drop a message that is too long, so its author must be told.
#[test]
fn messages_that_nobody_would_accept_are_not_sent() {
    let [mut a, mut b, ..] = four();
    a.engine.take_outbox();
    for bad in [String::new(), "x".repeat(MAX_TEXT + 1)] {
        assert!(matches!(a.engine.send(&bad), Err(Error::BadLength)));
    }
    assert!(a.engine.take_outbox().is_empty() && a.texts().is_empty());
    let longest = "x".repeat(MAX_TEXT);
    a.say(&longest);
    give(&a, &mut b);
    assert_eq!(b.texts(), [longest]);
}

#[test]
fn nicknames_are_kept_and_never_sent() {
    let [mut a, b, ..] = four();
    assert_eq!(a.engine.name(b.id()).unwrap(), None);
    a.engine.take_outbox();
    a.engine.set_name(b.id(), "Bobby").unwrap();
    assert!(a.engine.take_outbox().is_empty());
    let a = a.restart();
    assert_eq!(a.engine.name(b.id()).unwrap().unwrap(), "Bobby");
}

/// Otherwise our app would keep calling someone who was never in the group.
#[test]
fn only_people_who_were_ever_members_are_called() {
    let [mut a, b, ..] = four();
    let stranger = Contact {
        member: MemberId([9; 32]),
        endpoint: [9; 32],
        relay: RELAY.into(),
    };
    a.engine.save_contact(&stranger).unwrap();
    let known = a.engine.contacts().unwrap();
    assert!(!known.iter().any(|k| k.member == stranger.member));
    assert!(known.iter().any(|k| k.member == b.id()));
}

/// Two people may share a PC. One's marks must not be taken for the other's.
#[test]
fn two_profiles_can_be_open_on_one_pc() {
    let [marks, one, two] = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let open = |dir: &TempDir| {
        Engine::open_with(dir.path(), None, Marks::Folder(marks.path().into())).unwrap()
    };
    let engines = [&one, &two].map(open);
    assert_ne!(engines[0].me(), engines[1].me());
}

/// The owner has heard that Bob changed something, but not what. Changing something else now would
/// undo Bob's step.
#[test]
fn nobody_changes_anything_while_a_step_is_still_arriving() {
    let [mut a, mut b, c, d] = four();
    let had = b.engine.step_ids().unwrap();
    b.engine.remove(d.id()).unwrap();
    let step = b.engine.steps_missing_from(&had).unwrap().remove(0);
    let Item::Step { signed, .. } = step.clone() else {
        panic!()
    };
    let half = Item::Step {
        signed,
        payload: None,
    };
    a.engine.receive(half).unwrap();
    assert!(!a.engine.is_current());
    assert!(matches!(a.engine.remove(c.id()), Err(Error::Behind)));
    a.engine.receive(step).unwrap();
    assert!(a.engine.is_current() && !a.engine.is_member(d.id()));
    a.engine.remove(c.id()).unwrap();
}

/// Carol is stranded. Each request makes new keys, and everyone passes it on.
#[test]
fn someone_stranded_asks_to_be_added_back_once() {
    let [mut a, _b, mut c, d] = four();
    c.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![]).unwrap();
    c.engine.take_outbox();
    give_steps(&a, &mut c);
    assert!(c.engine.is_stranded().unwrap());
    let asked = |c: &mut Peer| {
        let sent = c.engine.take_outbox();
        sent.iter().filter(|i| matches!(i, Item::Rejoin(_))).count()
    };
    assert_eq!(asked(&mut c), 1);
    let post = a.write("hello");
    c.engine.receive(post).unwrap();
    assert_eq!(asked(&mut c), 0, "nothing new to ask");
}

/// Public keys inside the group's key tree, which every member knows.
fn inner_keys(p: &Peer) -> Vec<Vec<u8>> {
    let db = tetherless_store::open(p.dir.path(), None).unwrap();
    let find = "SELECT value FROM meta WHERE name = 'group'";
    let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
    let storage = tetherless_store::mls_storage(&db);
    let group = openmls::group::MlsGroup::load(&storage, &openmls::group::GroupId::from_slice(&id))
        .unwrap()
        .unwrap();
    let tree = group
        .export_ratchet_tree()
        .tls_serialize_detached()
        .unwrap();
    let start = [1, 2, 0x44, 0xc0];
    (0..tree.len() - 1220)
        .filter(|i| tree[*i..*i + 4] == start)
        .map(|i| tree[i + 4..i + 4 + 1216].to_vec())
        .collect()
}

/// Like `four`, but joining one at a time, so everyone's place in the key tree is always the same.
fn four_in_order() -> [Peer; 4] {
    let [mut a, mut b, mut c, mut d] = [1, 2, 3, 4].map(Peer::new);
    a.engine.create_community().unwrap();
    for p in [&mut b, &mut c, &mut d] {
        admit(&mut a, &mut [p]);
    }
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    [a, b, c, d]
}

/// "Try again shortly" is only true for someone who will get back in by themselves.
#[test]
fn we_are_told_why_a_message_cannot_be_sent() {
    let mut nobody = Peer::new(9);
    assert!(matches!(nobody.engine.send("hi"), Err(Error::NotMember)));

    // Carol is stranded by a split, so an admin's app will add her back.
    let [mut a, _b, mut c, d] = four();
    a.engine.set_admins(vec![]).unwrap();
    c.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut c);
    assert!(c.engine.is_stranded().unwrap());
    assert!(matches!(c.engine.send("hi"), Err(Error::Behind)));

    a.engine
        .receive(c.engine.rejoin_requests().remove(0))
        .unwrap();
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut c]);
    c.say("back");
    a.engine.remove(c.id()).unwrap();
    give(&a, &mut c);
    assert!(matches!(c.engine.send("hi"), Err(Error::Removed)));
}

/// Someone new may hear that they were added before the keys arrive. They only have to wait.
#[test]
fn a_newcomer_without_keys_yet_does_not_ask_to_be_added_back() {
    let [mut a, mut b] = [1, 2].map(Peer::new);
    a.engine.create_community().unwrap();
    let invite = a.engine.create_invite().unwrap();
    let package = b.engine.start_join(&invite).unwrap();
    let newcomer = a
        .engine
        .check_join(b.id(), &invite.secret, &package)
        .unwrap();
    a.engine.admit(vec![newcomer]).unwrap();

    let steps = a.engine.steps_missing_from(&BTreeSet::new()).unwrap();
    for step in &steps {
        let Item::Step { signed, .. } = step.clone() else {
            panic!("not a step");
        };
        let payload = None;
        b.engine.receive(Item::Step { signed, payload }).unwrap();
    }
    assert!(b.engine.roster().unwrap().members().contains(&b.id()));
    assert!(!b.engine.is_stranded().unwrap());
    assert!(b.engine.rejoin_requests().is_empty());

    for step in steps {
        b.engine.receive(step).unwrap();
    }
    assert!(b.engine.is_current(), "joined");
}

#[test]
fn a_verified_friend_stays_verified() {
    let [a, b, c, _d] = four();
    let (bob, carol) = (b.id(), c.id());
    let mut a = a;
    assert!(!a.engine.is_verified(bob).unwrap());
    a.engine.set_verified(bob, true).unwrap();
    let mut a = a.restart();
    assert!(a.engine.is_verified(bob).unwrap());
    assert!(!a.engine.is_verified(carol).unwrap(), "only Bob");
    a.engine.set_verified(bob, false).unwrap();
    assert!(!a.restart().engine.is_verified(bob).unwrap());
}

/// Eve, an ordinary member, asks to be added back with a key copied from inside the tree.
#[test]
fn a_key_copied_from_inside_the_group_does_not_stop_people_joining() {
    let mut refused = 0;
    for n in 0..4 {
        let [mut a, mut b, mut c, mut d] = four_in_order();
        let mut e = Peer::new(5);
        admit(&mut c, &mut [&mut e]);
        sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
        let Some(key) = inner_keys(&e).get(n).cloned() else {
            continue;
        };
        // `with_key_of` takes the key from its place in a package.
        let other = [&[0; 4 + 2 + 1216 + 2][..], &key].concat();
        let package = with_key_of(&e.package(0, 1, 0), &other, &e.signer());
        a.engine.receive(e.rejoin(package)).unwrap();
        // Some inner keys are replaced by the same step, so those copies do no harm.
        refused += usize::from(a.engine.repair().is_err());
        a.engine.receive(d.rejoin(d.package(0, 1, 0))).unwrap();
        let _ = a.engine.repair();
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        let mut finn = Peer::new(6);
        admit(&mut a, &mut [&mut finn]);
        sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut finn]);
        assert_together(&[&a, &b, &c, &d, &finn]);
    }
    assert!(refused > 0);
}

/// The same, but an admin's modified app adds Eve without checking.
#[test]
fn a_step_that_adds_a_key_copied_from_inside_the_group_is_refused() {
    let mut refused = 0;
    for n in 0..4 {
        let [mut a, mut b, mut c, mut d] = four_in_order();
        let mut e = Peer::new(5);
        admit(&mut c, &mut [&mut e]);
        sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
        let Some(key) = inner_keys(&e).get(n).cloned() else {
            continue;
        };
        let other = [&[0; 4 + 2 + 1216 + 2][..], &key].concat();
        let package = with_key_of(&e.package(0, 1, 0), &other, &e.signer());

        let tip = b.engine.log_tip().unwrap();
        let db = tetherless_store::open(b.dir.path(), None).unwrap();
        let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
        let find = "SELECT value FROM meta WHERE name = 'group'";
        let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
        let group_id = openmls::group::GroupId::from_slice(&id);
        let mut group = openmls::group::MlsGroup::load(mls.storage(), &group_id)
            .unwrap()
            .unwrap();
        let eve = group
            .members()
            .find(|m| m.credential.serialized_content() == e.id().0)
            .unwrap();
        let package = KeyPackageIn::tls_deserialize_exact(&package)
            .unwrap()
            .validate(mls.crypto(), ProtocolVersion::Mls10)
            .unwrap();
        let (commit, welcome, _) = group
            .commit_builder()
            .force_self_update(true)
            .with_aad(tip.0.to_vec())
            .propose_removals([eve.index])
            .propose_adds([package])
            .load_psks(mls.storage())
            .unwrap()
            .build(mls.rand(), mls.crypto(), &b.signer(), |_| true)
            .unwrap()
            .stage_commit(&mls)
            .unwrap()
            .into_messages();
        let bytes = |m: MlsMessageOut| m.tls_serialize_detached().unwrap();
        let payload = postcard::to_allocvec(&(bytes(commit), welcome.map(bytes))).unwrap();
        let changes = vec![Change::Readd(e.id())];
        let header = Header::child(tip, b.id(), changes, Payload::hash(&payload));

        let db = tetherless_store::open(a.dir.path(), None).unwrap();
        let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
        let mut group = Group::load(&mls, &id).unwrap().unwrap();
        let payload = Payload::decode(&payload).unwrap();
        match group.apply(&mls, &header, &payload, a.engine.roster().unwrap()) {
            Ok(()) => {}
            Err(tetherless_crypto::Error::BadGroupData) => refused += 1,
            Err(e) => panic!("{e}"),
        }
    }
    // Some inner keys are replaced by the same step, so those copies do no harm.
    assert!((1..4).contains(&refused), "{refused}");
}

/// Carol is stranded. Dave hears her request first, and gives the owner his copy before hers.
#[test]
fn someone_whose_copied_request_arrives_second_gets_back_in() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![b.id()]).unwrap();
    c.engine.remove(d.id()).unwrap();
    give(&a, &mut b);
    give(&a, &mut d);
    give_steps(&a, &mut c);
    let mine = c.engine.rejoin_requests();
    let [Item::Rejoin(request)] = &mine[..] else {
        panic!("{}", mine.len())
    };
    let copy = with_key_of(&d.package(0, 1, 0), &request.key_package, &d.signer());
    a.engine.receive(d.rejoin(copy)).unwrap();
    a.engine.receive(mine[0].clone()).unwrap();
    assert_eq!(a.engine.rejoin_requests().len(), 1, "one is a copy");
    a.engine.repair().unwrap();
    // The old request still goes round, and must not replace the newer one.
    a.engine.receive(mine[0].clone()).unwrap();
    heal(&mut [&mut a, &mut b, &mut c], 4000);
    a.engine.receive(mine[0].clone()).unwrap();
    heal(&mut [&mut a, &mut b, &mut c], 4000);
    assert_together(&[&a, &b, &c]);
}

/// Bob moves, puts back his old profile, and is at the older address again.
#[test]
fn the_address_is_right_after_an_old_profile_was_put_back() {
    let [mut a, mut b, mut c, mut d] = four();
    b = {
        let dir = std::mem::replace(&mut b.dir, tempfile::tempdir().unwrap());
        drop(b);
        std::fs::copy(dir.path().join("profile.db"), dir.path().join("old.db")).unwrap();
        Peer {
            started: Instant::now(),
            engine: open(&dir),
            dir,
        }
    };
    b.engine.clock_offset = 100;
    b.engine
        .set_address([2; 32], "https://moved.example/".into())
        .unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    b = {
        let dir = std::mem::replace(&mut b.dir, tempfile::tempdir().unwrap());
        drop(b);
        std::fs::copy(dir.path().join("old.db"), dir.path().join("profile.db")).unwrap();
        Peer {
            started: Instant::now(),
            engine: open(&dir),
            dir,
        }
    };
    b.engine.clock_offset = 200;
    b.engine.set_address([2; 32], RELAY.into()).unwrap();
    assert!(b.engine.is_old_copy());
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        a.engine.repair().unwrap();
    }
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_together(&[&a, &b, &c, &d]);
    let known = a.engine.contacts().unwrap();
    assert_eq!(
        known.iter().find(|k| k.member == b.id()).unwrap().relay,
        RELAY
    );
}

/// Each used to see their own message first.
#[test]
fn two_messages_from_the_same_second_have_one_order() {
    let [mut a, mut b, _c, _d] = four();
    let sent = |p: &Peer| p.engine.messages().unwrap().last().unwrap().sent;
    loop {
        a.say("from a");
        b.say("from b");
        if sent(&a) == sent(&b) {
            break;
        }
        // The second changed in between, so they try again later.
        a.engine.clock_offset += 2;
        b.engine.clock_offset += 2;
    }
    give(&a, &mut b);
    give(&b, &mut a);
    assert_eq!(a.texts(), b.texts());
}

/// Each writes before hearing from the others, with clocks that are wrong. Then they meet in
/// different orders.
#[test]
fn everyone_sees_the_same_order() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.clock_offset = 40 * 60;
    c.engine.clock_offset = 0;
    for (p, name) in [(&mut a, "a"), (&mut b, "b"), (&mut c, "c"), (&mut d, "d")] {
        p.say(&format!("first from {name}"));
        p.say(&format!("second from {name}"));
    }
    give(&a, &mut b);
    b.say("an answer from someone whose clock is ahead");
    give(&d, &mut c);
    give(&b, &mut c);
    c.say("an answer to that, with an earlier time");
    give(&c, &mut a);
    give(&d, &mut a);
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let shown = a.texts();
    for p in [&b, &c, &d] {
        assert_eq!(p.texts(), shown);
    }
    assert_eq!(shown.len(), 10);
    let place = |start: &str| shown.iter().position(|t| t.starts_with(start)).unwrap();
    assert!(place("an answer to that") > place("an answer from"));
    assert_eq!(a.restart().texts(), shown);
}

/// A copy that is sent again must say the same as the first, or some would show it elsewhere.
#[test]
fn a_message_sent_again_keeps_its_place() {
    let [mut a, mut b, _c, mut d] = four();
    // So the time alone would put the answer above the question.
    a.engine.clock_offset = 60 * 60;
    a.say("question");
    give(&a, &mut b);
    let answer = b.say_and_find("answer");
    let first = b.engine.post_ids().unwrap();
    let mut b = b.restart_with_requests(&[d.id()], answer);
    b.engine.catch_up().unwrap();
    let again = b.engine.post_ids().unwrap();
    for id in again.difference(&first) {
        let copy = b.engine.carried(*id).unwrap().unwrap();
        d.engine.receive(copy).unwrap();
    }
    assert_eq!(d.texts(), ["answer"], "only the copy arrived");
    give(&a, &mut d);
    assert_eq!(d.texts(), ["question", "answer"]);
}

/// Someone was offline while they wrote, and it goes above what the others wrote meanwhile.
#[test]
fn a_late_message_is_marked_until_it_is_seen() {
    let [mut a, mut b, ..] = four();
    b.say("written early");
    a.engine.clock_offset = 60 * 60;
    a.say("written later");
    a.engine.clock_offset += 60 * 60;
    give(&b, &mut a);
    assert_eq!(a.texts(), ["written early", "written later"]);
    let all = a.engine.messages().unwrap();
    assert_eq!([all[0].late, all[1].late], [true, false]);
    assert!(all[0].arrived >= all[0].sent + 2 * 60 * 60);
    let late = a.engine.unseen_late(GENERAL).unwrap().unwrap();
    let number = all[0].number;
    assert_eq!((late.count, late.first, late.last), (1, number, number));
    let mut a = a.restart();
    a.engine.saw_late(GENERAL, number).unwrap();
    assert_eq!(a.engine.unseen_late(GENERAL).unwrap(), None);
    assert!(
        a.engine.messages().unwrap()[0].late,
        "still explains itself"
    );
}

/// What is new to Alice: the first and last of it, and how many are below message number `than`.
fn news(p: &Peer, than: Option<i64>) -> Option<(String, String, u64)> {
    let all = p.engine.messages().unwrap();
    let text = |n: i64| all.iter().find(|m| m.number == n).unwrap().text.clone();
    let new = p.engine.news(GENERAL, than).unwrap()?;
    Some((text(new.first), text(new.last), new.below))
}

#[test]
fn what_is_new_goes_by_when_it_arrived() {
    let [mut a, mut b, mut c, _d] = four();
    assert_eq!(news(&a, None), None);
    c.say("written early");
    b.engine.clock_offset = 60 * 60;
    b.say("one");
    a.engine.clock_offset = 60 * 60;
    give(&b, &mut a);
    a.say("my own");
    b.say("two");
    give(&b, &mut a);
    assert_eq!(news(&a, None), Some(("one".into(), "two".into(), 0)));
    let number = |p: &Peer, text: &str| {
        let all = p.engine.messages().unwrap();
        all.iter().find(|m| m.text == text).unwrap().number
    };
    let one = number(&a, "one");
    assert_eq!(news(&a, Some(one)).unwrap().2, 1, "mine does not count");
    assert_eq!(a.engine.news(GENERAL, None).unwrap().unwrap().count, 2);

    // It goes above the rest, has a notice of its own, and must not hide the others.
    a.engine.clock_offset += 60 * 60;
    give(&c, &mut a);
    assert_eq!(a.texts()[0], "written early");
    assert_eq!(news(&a, None), Some(("one".into(), "two".into(), 0)));
    let late = number(&a, "written early");
    a.engine.read_up_to(GENERAL, one).unwrap();
    assert_eq!(news(&a, None), Some(("two".into(), "two".into(), 0)));
    a.engine.read_up_to(GENERAL, late).unwrap();
    assert_eq!(news(&a, None), None);
    assert!(a.engine.unseen_late(GENERAL).unwrap().is_some());

    // Neither an old answer nor a wrong one changes that.
    a.engine.read_up_to(GENERAL, one).unwrap();
    assert_eq!(news(&a, None), None);
    a.engine.read_up_to(GENERAL, i64::MAX).unwrap();
    let mut a = a.restart();
    assert_eq!(news(&a, None), None, "it was saved");
    a.engine.clock_offset = 2 * 60 * 60;
    a.say("mine, above the new one");
    a.engine.clock_offset += 60;
    b.engine.clock_offset = a.engine.clock_offset;
    b.say("three");
    give(&b, &mut a);
    assert_eq!(news(&a, None), Some(("three".into(), "three".into(), 0)));
}

/// A wrong date can put a message at the end at first. Once someone answers, it moves up, perhaps to
/// the very top. The line would follow it there.
#[test]
fn a_message_that_moves_up_is_late_and_not_new() {
    const DAY: u64 = 24 * 60 * 60;
    for (altered, read) in [(true, false), (false, false), (true, true)] {
        let [mut a, mut b, mut c, _d] = four();
        for p in [&mut a, &mut b, &mut c] {
            p.engine.clock_offset = 100 * DAY;
        }
        a.say("old");
        give(&a, &mut b);
        give(&a, &mut c);
        for p in [&mut a, &mut b, &mut c] {
            p.engine.clock_offset += 3 * DAY;
        }
        c.say("read");
        give(&c, &mut a);
        a.engine.read_up_to(GENERAL, i64::MAX).unwrap();
        for p in [&mut a, &mut b, &mut c] {
            p.engine.clock_offset += 60 * 60;
        }
        let ahead = b.engine.now() + 10 * DAY;
        b.engine
            .send_strange(GENERAL, "wrong", ahead, altered)
            .unwrap();
        give(&b, &mut a);
        assert_eq!(news(&a, None).unwrap().0, "wrong", "nobody knows yet");
        if read {
            a.engine.read_up_to(GENERAL, i64::MAX).unwrap();
        }
        give(&b, &mut c);
        c.say("honest");
        give(&c, &mut a);
        assert_ne!(a.texts()[2], "wrong", "it moved");
        let honest = Some(("honest".into(), "honest".into(), 0));
        assert_eq!(news(&a, None), honest);
        // They are told, but not about something they had read.
        assert_eq!(a.engine.unseen_late(GENERAL).unwrap().is_some(), !read);
        let all = a.engine.messages().unwrap();
        let late: Vec<_> = all.iter().filter(|m| m.late).map(|m| &m.text).collect();
        assert_eq!(late, ["wrong"], "and it explains itself");
        // Its author wrote it, so it is no news to them.
        give(&c, &mut b);
        assert_ne!(b.texts().last().unwrap(), "wrong");
        let mine = b.engine.messages().unwrap();
        assert!(!mine.iter().any(|m| m.text == "wrong" && m.late));
        // Whoever's own message shows it, as Cleo's did, sees the same.
        assert!(c.engine.messages().unwrap().iter().any(|m| m.late));
    }
}

/// If the disk is full just then, it must try again, or all that comes until the next start would
/// count as read.
#[test]
fn an_older_profile_opened_with_a_full_disk_still_points_out_what_is_new() {
    let [mut a, mut b, ..] = four();
    b.say("old");
    give(&b, &mut a);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch(
        "DELETE FROM meta WHERE name = 'read';
         CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.name = 'read'
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let mut a = a.restart();
    assert_eq!(news(&a, None), None);
    b.say("new");
    give(&b, &mut a);
    assert_eq!(news(&a, None).unwrap().0, "new");
    assert!(a.engine.catch_up().is_err());
    db.execute_batch("DROP TRIGGER full").unwrap();
    a.engine.catch_up().unwrap();
    let a = a.restart();
    assert_eq!(news(&a, None).unwrap().0, "new");
}

/// Someone who updates must not find years of old messages marked as new.
#[test]
fn everything_in_an_older_profile_counts_as_read() {
    let [mut a, mut b, ..] = four();
    b.say("old");
    give(&b, &mut a);
    assert!(news(&a, None).is_some());
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let forget = "DELETE FROM meta WHERE name = 'read'";
    assert_eq!(db.execute(forget, []).unwrap(), 1);
    drop(db);
    let mut a = a.restart();
    assert_eq!(news(&a, None), None);
    b.say("new");
    give(&b, &mut a);
    assert_eq!(news(&a, None).unwrap().0, "new");
}

/// Bob has a newer app. Alice must not lose what he sends, or tell him that she has it.
#[test]
fn what_only_a_newer_version_understands_is_kept_and_not_confirmed() {
    let [mut a, b, ..] = four();
    let newer = [&[2u8, 0, 9, 9][..], &[1, 200, 1]];
    for (n, content) in newer.into_iter().enumerate() {
        a.engine.take_events();
        let item = b.craft_bytes(content);
        assert_eq!(a.engine.receive(item.clone()).unwrap(), None);
        assert_eq!(a.engine.receive(item).unwrap(), None, "nor the second time");
        let told = a.engine.take_events().contains(&Event::NeedsUpdate(b.id()));
        assert_eq!(told, n == 0, "said once");
        assert_eq!(a.engine.needs_update_for().unwrap(), [b.id()]);
    }
    assert!(a.texts().is_empty());

    // The same app, updated. It understands one of the two now.
    let nothing = (None::<u64>, Vec::<[u8; 32]>::new());
    let text = (1u8, 0u8, [7u8; 16], 5u64, nothing, "a poll");
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let change = "UPDATE posts SET newer = ?1 WHERE seq = (SELECT max(seq) FROM posts)";
    db.execute(change, [postcard::to_allocvec(&text).unwrap()])
        .unwrap();
    let find = "SELECT id FROM posts WHERE seq = (SELECT max(seq) FROM posts)";
    let id = PostId(db.query_row(find, [], |r| r.get(0)).unwrap());
    drop(db);
    let mut a = a.restart();
    assert_eq!(a.texts(), ["a poll"]);
    let item = a.engine.carried(id).unwrap().unwrap();
    assert_eq!(a.engine.receive(item).unwrap(), Some(id), "confirmed now");
    assert_eq!(a.engine.needs_update_for().unwrap(), [b.id()], "the other");
}

/// Nobody's app would write these, so they are not from a newer one either.
#[test]
fn damaged_messages_do_not_ask_for_an_update() {
    let [mut a, b, ..] = four();
    let text = |after: usize| {
        (
            0u8,
            [7u8; 16],
            5u64,
            None::<u64>,
            vec![[1u8; 32]; after],
            "hi",
        )
    };
    let packed = |after| postcard::to_allocvec(&(1u8, text(after))).unwrap();
    let mut left_over = packed(0);
    left_over.push(0);
    for bad in [
        vec![],
        vec![0, 0],
        vec![1],
        vec![1, 0, 3],
        left_over,
        packed(9),
    ] {
        let _ = a.engine.receive(b.craft_bytes(&bad)).unwrap();
    }
    assert!(a.texts().is_empty());
    assert!(a.engine.needs_update_for().unwrap().is_empty());
    a.engine.receive(b.craft_bytes(&packed(8))).unwrap();
    assert_eq!(a.texts(), ["hi"], "control");
}

/// Bob writes one line while he is offline, and then gets everything he missed.
#[test]
fn many_late_messages_are_dealt_with_at_once() {
    let [mut a, mut b, ..] = four();
    for n in 0..5 {
        a.say(&n.to_string());
    }
    b.engine.clock_offset = 60;
    b.say("are you all there?");
    b.engine.clock_offset = 180;
    give(&a, &mut b);
    let all = b.engine.messages().unwrap();
    let late = b.engine.unseen_late(GENERAL).unwrap().unwrap();
    assert_eq!((late.count, late.first), (5, all[0].number));
    // Another comes just before they press the button, so nobody has been told about it.
    a.say("one more");
    give(&a, &mut b);
    b.engine.saw_late(GENERAL, late.last).unwrap();
    let left = b.engine.unseen_late(GENERAL).unwrap().unwrap();
    assert_eq!(left.count, 1);
    assert_ne!(left.first, late.last);
}

/// Carol's clock is ten years ahead for one message. New people must not appear above the chat.
#[test]
fn a_clock_that_was_far_ahead_does_not_spoil_the_order() {
    let [mut a, mut b, mut c, mut d] = four();
    // The first thing she ever writes, so only her invite says when that was.
    c.engine.clock_offset = 3650 * DAY;
    c.say("ten years ahead");
    c.engine.clock_offset = 0;
    let mut e = Peer::new(5);
    for day in 1..=3 {
        for p in [&mut a, &mut b, &mut c, &mut d, &mut e] {
            p.engine.clock_offset = day * DAY;
        }
        give(&c, &mut a);
        a.say(&format!("day {day}"));
        give(&a, &mut b);
    }
    admit(&mut a, &mut [&mut e]);
    e.engine.clock_offset += 60;
    e.say("hi, I just joined");
    give(&e, &mut a);
    let shown = [
        "ten years ahead",
        "day 1",
        "day 2",
        "day 3",
        "hi, I just joined",
    ];
    assert_eq!(a.texts(), shown);
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    for p in [&b, &c, &d] {
        assert_eq!(p.texts(), shown);
    }
}

/// Once the clock is right again, what came while it was ahead must not hide late messages.
#[test]
fn messages_are_late_even_after_the_clock_was_ahead() {
    let [mut a, mut b, mut c, _d] = four();
    c.say("very old");
    a.engine.clock_offset = 365 * DAY;
    b.engine.clock_offset = 60;
    b.say("newer");
    give(&b, &mut a);
    a.engine.expire().unwrap();
    for offset in [60, DAY + 120] {
        a.engine.clock_offset = offset;
        a.engine.expire().unwrap();
    }
    let arrived = a.engine.messages().unwrap()[0].arrived;
    assert!(arrived <= a.engine.now(), "nothing came in the future");
    a.engine.clock_offset += 120;
    give(&c, &mut a);
    assert_eq!(a.texts(), ["very old", "newer"]);
    assert!(a.engine.messages().unwrap()[0].late);
}

impl Peer {
    /// As if an update to the app now understood what it kept last.
    fn now_understands(self, content: &impl serde::Serialize, days_ago: u64) -> Self {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        let content = postcard::to_allocvec(content).unwrap();
        let received = (self.engine.now() - days_ago * DAY) as i64;
        db.execute(
            "UPDATE posts SET newer = ?1, received = ?2
             WHERE seq = (SELECT max(seq) FROM posts WHERE newer IS NOT NULL)",
            params![content, received],
        )
        .unwrap();
        self
    }
}

#[test]
fn what_was_kept_is_read_even_if_the_disk_was_full_at_first() {
    let [mut a, b, ..] = four();
    a.engine.receive(b.craft_bytes(&[2, 0, 9])).unwrap();
    let nothing = (None::<u64>, Vec::<[u8; 32]>::new());
    let a = a.now_understands(&(1u8, 0u8, [7u8; 16], 5u64, nothing, "a poll"), 0);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE UPDATE OF newer ON posts
         BEGIN SELECT raise(ABORT, 'no space'); END",
    )
    .unwrap();
    let mut a = a.restart();
    assert!(a.texts().is_empty());
    assert!(a.engine.catch_up().is_err(), "still full");
    db.execute_batch("DROP TRIGGER full").unwrap();
    a.engine.catch_up().unwrap();
    assert_eq!(a.texts(), ["a poll"]);
    assert!(a.engine.needs_update_for().unwrap().is_empty());
}

/// Whoever updates months late must not send everything that was asked for back then.
#[test]
fn an_old_request_from_a_newer_version_is_not_answered() {
    for (days, answered) in [(1, true), (8, false)] {
        let [mut a, b, ..] = four();
        let post = a.say_and_find("hello");
        a.engine.receive(b.craft_bytes(&[2, 0, 9])).unwrap();
        let request = (1u8, 2u8, vec![post.0]);
        let had = a.engine.post_ids().unwrap();
        let mut a = a.now_understands(&request, days).restart();
        a.engine.catch_up().unwrap();
        let sent = a.engine.post_ids().unwrap() != had;
        assert_eq!(sent, answered, "{days} days");
        assert!(a.engine.needs_update_for().unwrap().is_empty());
    }
}

/// Otherwise one altered app could fill everyone's disk for good.
#[test]
fn only_so_much_from_a_newer_version_is_kept() {
    let [mut a, b, c, _d] = four();
    let large = |n: u16| [&[2, 0][..], &n.to_be_bytes(), &[7; 28_000]].concat();
    let fits = (8 * 1024 * 1024 / 28_004) as u16;
    let mut last = None;
    for n in 0..fits + 2 {
        let item = b.craft_bytes(&large(n));
        last = item.post_id();
        assert_eq!(a.engine.receive(item).unwrap(), None);
    }
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let kept = |who: &Peer| -> i64 {
        let sql = "SELECT count(*) FROM posts WHERE author = ?1 AND length(newer) > 0";
        db.query_row(sql, [who.id().0], |r| r.get(0)).unwrap()
    };
    assert_eq!(kept(&b), i64::from(fits));
    a.engine.receive(c.craft_bytes(&large(0))).unwrap();
    assert_eq!(kept(&c), 1, "someone else still has room");
    // What did not fit is never confirmed, and is asked for again after an update.
    let last = last.unwrap();
    let again = a.engine.carried(last).unwrap().unwrap();
    assert_eq!(a.engine.receive(again).unwrap(), None);
    let state = |id: PostId| -> (i64, bool) {
        let sql = "SELECT state, newer IS NULL FROM posts WHERE id = ?1";
        db.query_row(sql, [id.0], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    };
    assert_eq!(state(last), (1, false));
    let mut a = a.restart();
    a.engine.catch_up().unwrap();
    assert_eq!(state(last), (1, false), "still the same version");
    db.execute(
        "UPDATE meta SET value = x'0101' WHERE name = 'understood'",
        [],
    )
    .unwrap();
    let mut a = a.restart();
    a.engine.catch_up().unwrap();
    assert!(matches!(state(last), (2 | 3, true)), "{:?}", state(last));
}

/// Whether an invite still lets someone in.
fn works(inviter: &Peer, invite: &Invite) -> bool {
    let mark = invite.secret.fingerprint();
    inviter.engine.invite_is_valid(&mark).unwrap()
}

#[test]
fn unused_invites_are_listed_and_can_be_cancelled() {
    let [mut a, ..] = four();
    assert_eq!(a.engine.unused_invites().unwrap(), []);
    let [one, two, three] = [(); 3].map(|()| a.engine.create_invite().unwrap());
    let listed = |a: &Peer| -> Vec<_> {
        let unused = a.engine.unused_invites().unwrap();
        unused.iter().map(|i| (i.fingerprint, i.expires)).collect()
    };
    let as_listed = |i: &Invite| (i.secret.fingerprint(), i.expires);
    assert_eq!(listed(&a), [&one, &two, &three].map(as_listed));
    let numbers: Vec<_> = a.engine.unused_invites().unwrap();
    let numbers: Vec<_> = numbers.iter().map(|i| i.number).collect();
    assert_eq!(numbers, [1, 2, 3]);

    // Someone asks to join, and it is cancelled before they are let in.
    let mut e = Peer::new(5);
    let package = e.engine.start_join(&two).unwrap();
    let asked = a.engine.check_join(e.id(), &two.secret, &package).unwrap();
    a.engine.cancel_invite(&two.secret.fingerprint()).unwrap();
    a.engine.admit(vec![asked]).unwrap();
    assert!(!a.engine.is_member(e.id()));
    let again = a.engine.check_join(e.id(), &two.secret, &package);
    assert!(matches!(again, Err(Error::BadInvite)));
    assert_eq!(listed(&a), [&one, &three].map(as_listed), "only that one");
    assert_eq!(a.engine.cancelled_invites().unwrap(), 0, "they know");

    // Used ones go too, and so do expired ones, even before they are deleted.
    let package = e.engine.start_join(&one).unwrap();
    let asked = a.engine.check_join(e.id(), &one.secret, &package).unwrap();
    a.engine.admit(vec![asked]).unwrap();
    assert_eq!(listed(&a), [as_listed(&three)]);
    a.engine.clock_offset = DAY;
    assert_eq!(listed(&a), []);
}

/// Someone who is removed may still have an invite, and could come back with a new identity.
#[test]
fn removing_someone_cancels_every_invite_from_before_it() {
    let [mut a, mut b, c, mut d] = four();
    let (by_a, by_b) = (
        a.engine.create_invite().unwrap(),
        b.engine.create_invite().unwrap(),
    );
    let second = b.engine.create_invite().unwrap();
    a.engine.remove(d.id()).unwrap();
    assert!(!works(&a, &by_a));
    assert_eq!(a.engine.cancelled_invites().unwrap(), 1);
    assert!(works(&b, &by_b), "Bob has not heard");
    let mut stranger = Peer::new(5);
    let package = stranger.engine.start_join(&by_b).unwrap();
    let asked = b
        .engine
        .check_join(stranger.id(), &by_b.secret, &package)
        .unwrap();

    give(&a, &mut b);
    assert!(!works(&b, &by_b) && !works(&b, &second));
    assert_eq!(b.engine.cancelled_invites().unwrap(), 2);
    b.engine.admit(vec![asked]).unwrap();
    assert!(!b.engine.is_member(stranger.id()), "asked just before");
    let mut b = b.restart();
    b.engine.set_address([2; 32], RELAY.into()).unwrap();
    assert_eq!(b.engine.cancelled_invites().unwrap(), 2, "until they know");
    b.engine.saw_cancelled().unwrap();
    assert_eq!(b.engine.cancelled_invites().unwrap(), 0);

    // One made since then works, also for the person who was removed.
    let after = b.engine.create_invite().unwrap();
    give(&c, &mut b);
    give(&a, &mut b);
    assert!(works(&b, &after));
    give(&a, &mut d);
    admit(&mut b, &mut [&mut d]);
    assert!(works(&b, &after), "letting someone in cancels no other");
    b.engine.set_admins(vec![]).unwrap_err();
    assert_eq!(b.engine.cancelled_invites().unwrap(), 0);
}

/// The change and what it cancels must be saved together.
#[test]
fn invites_stay_if_a_removal_cannot_be_saved() {
    let [mut a, _b, _c, d] = four();
    let invite = a.engine.create_invite().unwrap();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    assert!(a.engine.remove(d.id()).unwrap_err().is_storage());
    assert!(a.engine.is_member(d.id()) && works(&a, &invite));
    db.execute_batch("DROP TRIGGER full").unwrap();
    a.engine.remove(d.id()).unwrap();
    assert!(!works(&a, &invite));
    assert_eq!(a.engine.cancelled_invites().unwrap(), 1);
}

/// An old copy of a profile has invites that were used since, and may not see who was removed.
#[test]
fn being_added_back_cancels_invites() {
    let [mut a, mut b, _c, _d] = four();
    // They change the group at the same moment, and Alice outranks Bob. Nobody is removed, which
    // would cancel it too.
    admit(&mut b, &mut [&mut Peer::new(5)]);
    a.engine.set_admins(vec![b.id()]).unwrap();
    let invite = b.engine.create_invite().unwrap();
    sync(&mut [&mut a, &mut b]);
    assert!(b.engine.is_member(b.id()) && !b.engine.is_current());
    let refused = b.engine.create_invite();
    assert!(
        matches!(refused, Err(Error::Behind)),
        "he is still an admin"
    );
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b]);
    assert_together(&[&a, &b]);
    assert!(!works(&b, &invite));
    assert_eq!(b.engine.cancelled_invites().unwrap(), 1);
}

/// They could not work, and must not start to again if that person is made an admin once more.
#[test]
fn someone_who_is_no_longer_an_admin_has_no_invites() {
    let [mut a, mut b, c, _d] = four();
    let kept = b.engine.create_invite().unwrap();
    a.engine.set_admins(vec![c.id(), b.id()]).unwrap();
    sync(&mut [&mut a, &mut b]);
    assert!(works(&b, &kept), "still an admin");
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b]);
    assert!(!works(&b, &kept));
    assert_eq!(b.engine.cancelled_invites().unwrap(), 1);
}

#[test]
fn everyone_can_see_who_invited_someone() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    for p in [&a, &d, &e] {
        let who = p.engine.inviters();
        assert_eq!(who.get(&e.id()), Some(&b.id()));
        assert_eq!(who.get(&d.id()), Some(&a.id()));
        assert_eq!(who.get(&a.id()), None, "she made the group");
    }
    // Removed, then invited back by someone else.
    a.engine.remove(e.id()).unwrap();
    assert_eq!(a.engine.inviters().get(&e.id()), None);
    sync(&mut [&mut a, &mut e]);
    admit(&mut a, &mut [&mut e]);
    assert_eq!(a.engine.inviters().get(&e.id()), Some(&a.id()));

    // Bob lets Frank in on a version that loses. Alice's app adds him back, but did not invite him.
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    let mut f = Peer::new(6);
    a.engine.set_admins(vec![b.id()]).unwrap();
    admit(&mut b, &mut [&mut f]);
    sync(&mut [&mut a, &mut b, &mut f]);
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b, &mut f]);
    assert!(a.engine.is_member(f.id()));
    assert_eq!(a.engine.inviters().get(&f.id()), None);
    // That could also be on purpose, so it has to show.
    let maybe = a.engine.maybe_invited();
    assert_eq!(maybe.get(&b.id()), Some(&BTreeSet::from([f.id()])));
    assert!(maybe.values().flatten().all(|id| *id == f.id()));
}

#[test]
fn an_expired_invite_is_called_that() {
    let [a, ..] = &mut four();
    let mut e = Peer::new(5);
    let invite = a.engine.create_invite().unwrap();
    e.engine.clock_offset = DAY;
    let refused = e.engine.start_join(&invite);
    assert!(matches!(refused, Err(Error::Expired)));
}

// Changes to the group that only a newer version of the app understands

/// A step that Bob's newer app might make. We know nothing about it but who made it and where it
/// goes.
fn step_from_a_newer_app(by: &Peer, parent: HeaderId, payload: &[u8]) -> (HeaderId, Item) {
    let known = Header::child(parent, by.id(), vec![], Payload::hash(payload));
    let known = postcard::to_allocvec(&known).unwrap();
    let header = [
        &[5],
        &known[1..known.len() - 33],
        &[1, 99, 5],
        &known[known.len() - 32..],
    ]
    .concat();
    let signed = [b"tetherless/header/0\0", &header[..]].concat();
    let id = HeaderId(sha2::Sha256::digest(&signed).into());
    let me = by.engine.identity();
    let signature = by.signer().sign(&signed).unwrap();
    let signed = postcard::to_allocvec(&(header, me.public_key(), signature)).unwrap();
    let payload = Some(payload.to_vec());
    (id, Item::Step { signed, payload })
}

/// Before, the app hung up on whoever sent it, and never said why.
#[test]
fn a_change_from_a_newer_app_is_kept_and_passed_on_and_asks_for_an_update() {
    let [mut a, b, mut c, mut d] = four();
    let tip = b.engine.log_tip().unwrap();
    let (id, step) = step_from_a_newer_app(&b, tip, b"unknown");
    c.engine.take_events();
    c.engine.take_outbox();
    for _ in 0..2 {
        assert_eq!(c.engine.receive(step.clone()).unwrap(), None);
    }
    assert_eq!(
        c.engine.take_events(),
        [Event::CannotFollow(b.id())],
        "once"
    );
    // Someone's message from after it, and a change by an app as old as ours that knows about it.
    let post = Item::Post {
        step: id,
        body: vec![7; 40],
    };
    c.engine.receive(post.clone()).unwrap();
    let after = Header::child(id, b.id(), vec![], Payload::hash(b"more"));
    let after = Item::Step {
        signed: b.engine.identity().sign_header(after).unwrap().encode(),
        payload: Some(b"more".to_vec()),
    };
    c.engine.receive(after).unwrap();

    for restarted in [false, true] {
        if restarted {
            c = c.restart();
        }
        assert!(!c.engine.is_current() && c.engine.is_in());
        assert_eq!(c.engine.cannot_follow(), Some(b.id()));
        assert!(
            !c.engine.is_stranded().unwrap(),
            "waiting to be added back is no use"
        );
        assert!(matches!(c.engine.send("hi"), Err(Error::NeedsUpdate)));
        let removed = c.engine.remove(d.id());
        assert!(
            matches!(removed, Err(Error::NeedsUpdate)),
            "Bob outranks her"
        );
        c.engine.catch_up().unwrap();
        assert!(
            c.engine
                .take_outbox()
                .iter()
                .all(|i| i.post_id().is_none_or(|p| Some(p) == post.post_id()))
        );
    }
    let db = tetherless_store::open(c.dir.path(), None).unwrap();
    let state = "SELECT state FROM posts WHERE id = ?1";
    let state = db.query_row(state, [post.post_id().unwrap().0], |r| r.get::<_, i64>(0));
    assert_eq!(state.unwrap(), 7, "waits for an update, not for its author");

    // Someone who passes it on changed its encrypted half.
    let (other, step) = step_from_a_newer_app(&b, tip, b"another");
    let Item::Step { signed, .. } = step.clone() else {
        unreachable!()
    };
    let payload = Some(b"changed".to_vec());
    let changed = c.engine.receive(Item::Step { signed, payload });
    assert!(matches!(changed, Err(Error::BadItem)));
    // The disk is full just then. What came before still counts, and this can come again.
    db.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON later_steps BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    assert!(c.engine.receive(step.clone()).unwrap_err().is_storage());
    assert_eq!(c.engine.cannot_follow(), Some(b.id()));
    db.execute_batch("DROP TRIGGER full;").unwrap();
    c.engine.receive(step).unwrap();
    assert!(c.engine.step_ids().unwrap().contains(&other));

    give(&c, &mut d);
    assert_eq!(d.engine.cannot_follow(), Some(b.id()));
    assert_eq!(d.engine.step_ids().unwrap(), c.engine.step_ids().unwrap());
    assert_eq!(d.engine.post_ids().unwrap(), c.engine.post_ids().unwrap());

    // Alice outranks him, so he cannot stop her. Her app does nothing about it by itself.
    give(&c, &mut a);
    assert!(matches!(
        a.engine.admit(Vec::new()),
        Err(Error::NeedsUpdate)
    ));
    assert!(!a.engine.needs_repair().unwrap());
    // It may have been a removal, so nothing else that she does may undo it by accident.
    assert!(a.engine.may_undo_newer() && !c.engine.may_undo_newer());
    let other = a.engine.set_admins(vec![b.id(), c.id(), d.id()]);
    assert!(matches!(other, Err(Error::NeedsUpdate)));
    a.engine.remove(b.id()).unwrap();
    assert!(!a.engine.may_undo_newer());
    a.say("sorted");
    sync(&mut [&mut a, &mut c, &mut d]);
    assert_together(&[&a, &c, &d]);
    assert_eq!((c.texts(), d.texts()), (a.texts(), a.texts()));
    assert_eq!(c.engine.cannot_follow(), None);
}

/// As if Dave's app had been older when these came.
#[test]
fn what_came_before_an_update_is_read_after_it() {
    let [mut a, mut b, c, mut d] = four();
    a.say("before");
    give(&a, &mut d);
    a.engine.remove(c.id()).unwrap();
    a.say("after");
    give(&a, &mut b);
    b.engine.set_admins(vec![]).unwrap_err();
    a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
    a.say("last");
    let steps = a
        .engine
        .steps_missing_from(&d.engine.step_ids().unwrap())
        .unwrap();
    let posts = a
        .engine
        .posts_missing_from(&d.engine.post_ids().unwrap())
        .unwrap();
    // One says where she is now.
    assert_eq!((steps.len(), posts.len()), (2, 3));
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    for item in steps.into_iter().chain(posts) {
        let id = item.post_id();
        match item {
            Item::Step { signed, payload } => {
                let id = SignedHeader::decode(&signed).unwrap().header.id();
                let insert = "INSERT INTO later_steps (id, signed, payload) VALUES (?1, ?2, ?3)";
                db.execute(insert, params![id.0, signed, payload]).unwrap();
            }
            Item::Post { step, body } => {
                let insert = "INSERT INTO posts (id, step, body, received, state)
                              VALUES (?1, ?2, ?3, ?4, 7)";
                let now = d.engine.now() as i64;
                db.execute(insert, params![id.unwrap().0, step.0, body, now])
                    .unwrap();
            }
            Item::Rejoin(_)
            | Item::Move(..)
            | Item::Address(_)
            | Item::Name(_)
            | Item::Leave(_)
            | Item::Picture(_) => unreachable!(),
        }
    }
    drop(db);
    let mut d = d.restart();
    assert_eq!(d.texts(), ["before", "after", "last"]);
    d.say("thanks");
    sync(&mut [&mut a, &mut d]);
    assert_together(&[&a, &d]);
    assert_eq!(a.texts(), d.texts());
    let db = tetherless_store::open(d.dir.path(), None).unwrap();
    let left =
        "SELECT (SELECT count(*) FROM later_steps) + (SELECT count(*) FROM posts WHERE state = 7)";
    assert_eq!(db.query_row(left, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

/// An admin's altered app sent nonsense that claimed to be from a newer version. Once this app is
/// that version, it can tell. Nobody may lose their profile over it.
#[test]
fn nonsense_that_was_kept_for_an_update_does_not_stop_the_profile_opening() {
    let [mut a, b, c, _d] = four();
    let tip = b.engine.log_tip().unwrap();
    let (_, step) = step_from_a_newer_app(&b, tip, b"unknown");
    let Item::Step { signed, payload } = step.clone() else {
        unreachable!()
    };
    let mut readable = signed.clone();
    let (_, rest) = postcard::take_from_bytes::<usize>(&signed).unwrap();
    let version = signed.len() - rest.len();
    // As if version 1 had been the one we understand all along.
    readable[version] = 0;
    let forbidden = Header::child(tip, b.id(), vec![Change::Remove(a.id())], [1; 32]);
    let forbidden = b.engine.identity().sign_header(forbidden).unwrap().encode();
    let db = tetherless_store::open(c.dir.path(), None).unwrap();
    for (n, signed) in [readable, vec![], forbidden].iter().enumerate() {
        let insert = "INSERT INTO later_steps (id, signed, payload) VALUES (?1, ?2, ?3)";
        db.execute(insert, params![[n as u8; 32], signed, payload])
            .unwrap();
    }
    drop(db);
    let mut c = c.restart();
    assert!(c.engine.is_current());
    let db = tetherless_store::open(c.dir.path(), None).unwrap();
    let left = "SELECT count(*) FROM later_steps";
    assert_eq!(db.query_row(left, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    c.say("fine");
    give(&c, &mut a);
    assert_eq!(a.texts(), ["fine"]);
}

/// The owner removed Bob after his newer app had made two changes. Someone new gets all of it.
#[test]
fn changes_that_no_longer_count_are_not_asked_for_again_and_again() {
    let [mut a, b, _c, d] = four();
    let tip = b.engine.log_tip().unwrap();
    let (one, first) = step_from_a_newer_app(&b, tip, b"one");
    let (_, second) = step_from_a_newer_app(&b, one, b"two");
    // An ordinary member's too, such as leaving, in case a later version has that.
    let (_, leave) = step_from_a_newer_app(&d, tip, b"leave");
    for step in [first, second, leave] {
        assert_eq!(a.engine.receive(step).unwrap(), None);
    }
    a.engine.remove(b.id()).unwrap();
    let mut a = a.restart();
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    assert!(a.engine.is_current());
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    let have = e.engine.step_ids().unwrap();
    let missing = a.engine.steps_missing_from(&have).unwrap();
    assert_eq!(missing.len(), 2);
    for step in missing {
        assert_eq!(e.engine.receive(step).unwrap(), None, "or it asks again");
    }
    let body = vec![7; 40];
    assert_eq!(
        e.engine.receive(Item::Post { step: one, body }).unwrap(),
        None
    );
    assert!(e.engine.is_current());
}

/// Bob's change beat Carol's, but the owner's newer app has built on Carol's.
#[test]
fn a_newer_change_on_the_losing_side_of_a_split_stops_us_too() {
    let [a, mut b, mut c, d] = four();
    c.engine.remove(d.id()).unwrap();
    let losing = c.engine.log_tip().unwrap();
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    let (_, step) = step_from_a_newer_app(&a, losing, b"owner");
    give(&c, &mut b);
    assert_ne!(b.engine.log_tip().unwrap(), losing);
    b.engine.take_events();
    b.engine.receive(step.clone()).unwrap();
    assert_eq!(b.engine.take_events(), [Event::CannotFollow(a.id())]);
    let mut b = b.restart();
    assert_eq!(b.engine.cannot_follow(), Some(a.id()));
    assert!(matches!(b.engine.send("lost"), Err(Error::NeedsUpdate)));
}

/// Only the encrypted halves are large, and those count too.
#[test]
fn one_admin_cannot_fill_the_disk_with_changes_that_nobody_understands() {
    let [mut a, b, mut c, _d] = four();
    let tip = b.engine.log_tip().unwrap();
    let kept = |p: &Peer| {
        let db = tetherless_store::open(p.dir.path(), None).unwrap();
        let sizes = "SELECT sum(length(signed) + coalesce(length(payload), 0)) FROM later_steps";
        db.query_row(sizes, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    for restarted in [false, true] {
        for n in 0..6 {
            let payload = vec![n + 6 * u8::from(restarted); 4 << 20];
            let (_, step) = step_from_a_newer_app(&b, tip, &payload);
            c.engine.receive(step.clone()).unwrap();
            // The same, but the encrypted half only comes the second time.
            let Item::Step { signed, .. } = step.clone() else {
                unreachable!()
            };
            let payload = None;
            a.engine.receive(Item::Step { signed, payload }).unwrap();
            a.engine.receive(step).unwrap();
        }
        for p in [&a, &c] {
            assert!((12 << 20..=16 << 20).contains(&kept(p)), "{}", kept(p));
        }
        (a, c) = (a.restart(), c.restart());
    }
}

/// Bob removes Dave just as the owner makes Dave an admin. Only the owner may remove an admin, so
/// nobody's app may do that for Bob afterwards.
#[test]
fn someone_who_was_just_made_an_admin_is_not_removed_by_another() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    b.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 240);
    assert_together(&[&a, &b, &c, &d]);
    assert_eq!(a.engine.roster().unwrap().admins(), [b.id(), d.id()]);
}

/// Nobody can join it, but they should hear that an update helps, and be able to join after it.
#[test]
fn a_group_made_by_a_newer_app_asks_for_an_update() {
    let mut a = Peer::new(1);
    let mut b = Peer::new(2);
    a.engine.create_community().unwrap();
    let mut invite = a.engine.create_invite().unwrap();
    let header = [&[5, 0][..], &a.id().0, &[1, 99, 5], &Payload::hash(b"new")].concat();
    let signed = [b"tetherless/header/0\0", &header[..]].concat();
    invite.community = HeaderId(sha2::Sha256::digest(&signed).into());
    let signature = a.signer().sign(&signed).unwrap();
    let me = a.engine.identity();
    let signed = postcard::to_allocvec(&(header, me.public_key(), signature)).unwrap();
    b.engine.start_join(&invite).unwrap();
    assert!(!b.engine.cannot_join_yet());
    let payload = Some(b"new".to_vec());
    let first = b.engine.receive(Item::Step { signed, payload });
    assert!(matches!(first, Err(Error::NeedsUpdate)));
    assert!(b.engine.cannot_join_yet());
    // They join another group instead.
    let mut c = Peer::new(3);
    c.engine.create_community().unwrap();
    admit(&mut c, &mut [&mut b]);
    assert!(b.engine.is_in() && !b.engine.cannot_join_yet());
}

/// A newer app may allow more. Hanging up would lose everything else it has.
#[test]
fn a_message_that_is_too_large_for_us_is_only_skipped() {
    let [mut a, b, ..] = four();
    let step = b.engine.log_tip().unwrap();
    let body = vec![7; 33_000];
    let large = a.engine.receive(Item::Post { step, body });
    assert!(matches!(large, Err(Error::TooLarge)));
}

/// What a newer app puts in front of a new kind of message, so that ours can show something.
#[test]
fn a_new_kind_of_message_has_a_place_in_the_chat_before_an_update() {
    let [mut a, mut b, mut c, _d] = four();
    b.say("one");
    let id = [7u8; 16];
    let now = b.engine.now();
    let nothing = || (None::<u64>, Vec::<[u8; 32]>::new());
    let content = |label: Option<(u64, &str)>, kind: u8| {
        let label = label.map(|(sent, text)| (id, sent, nothing(), text.to_string()));
        let mut bytes = vec![1, kind];
        bytes.extend(postcard::to_allocvec(&label).unwrap());
        bytes.extend([200, 200, 1, 2, 3]);
        bytes
    };
    let shown = "Poll: where do we eat?";
    let poll = b.craft_bytes(&content(Some((now + 5, shown)), 60));
    let request = b.craft_bytes(&content(None, 61));
    // The same poll again, as after a split.
    let again = b.craft_bytes(&content(Some((now + 5, shown)), 62));
    let long = "x".repeat(MAX_TEXT + 1);
    let too_long = b.craft_bytes(&content(Some((now, &long)), 60));
    b.engine.clock_offset = 60;
    b.say("two");
    give(&b, &mut a);
    a.engine.take_events();
    for item in [poll, request, again, too_long] {
        let kept = a.engine.receive(item).unwrap();
        assert_eq!(kept, None, "never confirmed, since we cannot read it");
    }
    let events = a.engine.take_events();
    let told = events
        .iter()
        .filter(|e| matches!(e, Event::Message(m) if m.partly));
    assert_eq!(told.count(), 1, "{events:?}");
    let mut a = a.restart();
    let all = a.engine.messages().unwrap();
    let all: Vec<_> = all.iter().map(|m| (&*m.text, m.partly)).collect();
    assert_eq!(all, [("one", false), (shown, true), ("two", false)]);
    assert_eq!(a.engine.needs_update_for().unwrap(), [b.id()]);
    // What we write next comes after it for everyone.
    a.say("pizza");
    give(&a, &mut c);
    assert_eq!(c.texts().last().unwrap(), "pizza");
}

/// Makes the profile what version 2 of the format had. `upgrade.rs` turns that into ours.
fn as_in_format_2(profile: &std::path::Path) {
    let db = tetherless_store::open(profile, None).unwrap();
    let steps: Vec<(i64, Vec<u8>)> = db
        .prepare("SELECT seq, signed FROM steps")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for (seq, signed) in steps {
        let (length, rest) = postcard::take_from_bytes::<usize>(&signed).unwrap();
        assert_eq!(rest.len() - length, 3736);
        db.execute(
            "UPDATE steps SET signed = ?2 WHERE seq = ?1",
            params![seq, rest],
        )
        .unwrap();
    }
    db.execute_batch(
        "DROP INDEX messages_by_place; DROP INDEX messages_newest; DROP INDEX messages_late;
         DROP INDEX messages_for_me; DROP INDEX messages_by_channel; DROP TABLE channels; DROP TABLE later_steps;
         ALTER TABLE messages DROP COLUMN channel; ALTER TABLE messages DROP COLUMN more;
         ALTER TABLE messages DROP COLUMN partly; ALTER TABLE follows DROP COLUMN channel;
         ALTER TABLE messages DROP COLUMN for_me;
         PRAGMA user_version = 2;",
    )
    .unwrap();
}

/// Everyone keeps their group and history, and can go on with it.
#[test]
fn a_profile_from_the_version_before_is_brought_up_to_date() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("hello");
    d.say("hi");
    a.engine.remove(c.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut d]);
    give(&a, &mut c);
    let (steps, before) = (a.engine.step_ids().unwrap(), a.texts());
    for p in [&a, &d] {
        as_in_format_2(p.dir.path());
    }
    let (mut a, mut d) = (a.restart(), d.restart());
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    assert_eq!((a.engine.step_ids().unwrap(), a.texts()), (steps, before));
    a.say("still here");
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    sync(&mut [&mut a, &mut b, &mut d, &mut e]);
    e.say("new here");
    sync(&mut [&mut a, &mut b, &mut d, &mut e]);
    assert_together(&[&a, &b, &d, &e]);
    assert_eq!((b.texts(), d.texts()), (a.texts(), a.texts()));
}

// Channels

/// What each channel is called, with what is in it.
fn channels(p: &Peer) -> Vec<(String, Vec<String>)> {
    let channels = p.engine.channels().iter();
    let texts = |id| p.engine.messages_in(id).unwrap().into_iter();
    channels
        .map(|c| (c.name.clone(), texts(c.id).map(|m| m.text).collect()))
        .collect()
}

fn names(p: &Peer) -> Vec<String> {
    channels(p).into_iter().map(|(name, _)| name).collect()
}

fn say_in(p: &mut Peer, channel: ChannelId, text: &str) {
    p.engine.send_to(channel, text, Instant::now()).unwrap();
}

#[test]
fn each_channel_has_its_own_messages_and_its_own_new_ones() {
    let [mut a, mut b, mut c, mut d] = four();
    a.say("hello");
    let plans = b.engine.make_channel(" plans ").unwrap();
    say_in(&mut b, plans, "one");
    say_in(&mut b, plans, "two");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    say_in(&mut d, plans, "three");
    d.say("hi");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let text = |all: &[&str]| all.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    for p in [&a, &b, &c, &d] {
        assert_eq!(
            channels(p),
            [
                ("general".to_string(), text(&["hello", "hi"])),
                ("plans".to_string(), text(&["one", "two", "three"])),
            ]
        );
    }
    let events = c.engine.take_events().into_iter();
    let told: Vec<_> = events
        .filter_map(|e| match e {
            Event::Message(m) => Some((m.channel == plans, m.text)),
            _ => None,
        })
        .collect();
    assert_eq!(told.len(), 5);
    assert!(told.contains(&(true, "three".into())) && told.contains(&(false, "hi".into())));

    let count = |p: &Peer, channel| p.engine.news(channel, None).unwrap().map_or(0, |n| n.count);
    assert_eq!((count(&c, GENERAL), count(&c, plans)), (2, 3));
    let second = c.engine.messages_in(plans).unwrap()[1].number;
    c.engine.read_up_to(plans, second).unwrap();
    let mut c = c.restart();
    assert_eq!((count(&c, GENERAL), count(&c, plans)), (2, 1));
    c.engine.read_up_to(GENERAL, i64::MAX).unwrap();
    assert_eq!((count(&c, GENERAL), count(&c, plans)), (0, 1));
    // Someone writes to one channel while offline. The other one has nothing late in it.
    c.engine.set_address([3; 32], RELAY.into()).unwrap();
    c.engine.clock_offset = 10;
    say_in(&mut c, plans, "from the train");
    d.engine.clock_offset = 600;
    say_in(&mut d, plans, "later");
    d.engine.clock_offset = 1200;
    give(&c, &mut d);
    assert_eq!(d.engine.unseen_late(plans).unwrap().unwrap().count, 1);
    assert_eq!(d.engine.unseen_late(GENERAL).unwrap(), None);
    d.engine.saw_late(GENERAL, i64::MAX).unwrap();
    assert!(d.engine.unseen_late(plans).unwrap().is_some());
    d.engine.saw_late(plans, i64::MAX).unwrap();
    assert_eq!(d.engine.unseen_late(plans).unwrap(), None);
}

/// The ticks, sending again and `/stats` go by how a saved message starts, which is different here.
#[test]
fn messages_in_a_channel_are_confirmed_and_sent_again_like_any_other() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let before = a.engine.post_ids().unwrap();
    say_in(&mut a, plans, "hello");
    let post = *a
        .engine
        .post_ids()
        .unwrap()
        .difference(&before)
        .next()
        .unwrap();
    assert_eq!(a.engine.unconfirmed_posts().unwrap(), [post]);
    let state = |p: &Peer| {
        let all = p.engine.messages_in(plans).unwrap();
        (all[0].held, all[0].carried)
    };
    assert_eq!(state(&a), (false, true));
    a.confirmed(post);
    assert_eq!((state(&a).0, a.counts().0), (true, 0));
    assert!(a.engine.unconfirmed_posts().unwrap().is_empty());
    // So that what he writes goes below it, even in the same second.
    give(&a, &mut b);

    // Alice removes Dave while Bob, a lower admin, adds Eve and writes. His side loses.
    let mut e = Peer::new(5);
    admit(&mut b, &mut [&mut e]);
    say_in(&mut b, plans, "on the losing side");
    give(&b, &mut e);
    let post = b.engine.unconfirmed_posts().unwrap()[0];
    b.confirmed(post);
    a.engine.remove(d.id()).unwrap();
    heal(&mut [&mut a, &mut b, &mut c], 240);
    let last = |p: &Peer| p.engine.messages_in(plans).unwrap().pop().unwrap();
    assert!(!last(&b).held, "whoever confirmed it was on that side too");
    assert_eq!(
        c.engine.messages_in(plans).unwrap().len(),
        2,
        "sent again once"
    );
    assert_eq!(last(&c).text, "on the losing side");
}

#[test]
fn only_the_owner_and_admins_change_channels() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = b.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let denied = |r: Result<(), Error>| assert!(matches!(r, Err(Error::Denied(_))), "{r:?}");
    denied(d.engine.make_channel("mine").map(|_| ()));
    denied(d.engine.rename_channel(plans, "mine"));
    denied(d.engine.delete_channel(plans));
    for name in ["", "  ", "a\nb", "\u{202e}snalp", &"x".repeat(33)] {
        denied(a.engine.make_channel(name).map(|_| ()));
    }
    denied(a.engine.delete_channel(GENERAL));
    for name in ["Plans", "general"] {
        let taken = a.engine.make_channel(name);
        assert!(matches!(taken, Err(Error::NameTaken)));
    }
    let taken = a.engine.rename_channel(GENERAL, "plans");
    assert!(matches!(taken, Err(Error::NameTaken)));
    // The app draws a # itself.
    let taken = a.engine.make_channel(" ##general ");
    assert!(matches!(taken, Err(Error::NameTaken)));
    c.engine.rename_channel(plans, "Plans").unwrap();
    a.engine.rename_channel(GENERAL, "lobby").unwrap();
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 240);
    assert_together(&[&a, &b, &c, &d]);
    // They did it at once, so Carol's is done again after hers.
    assert_eq!(names(&d), ["lobby", "Plans"]);
}

/// The owner's change wins, whoever hears of it first. What an admin did elsewhere is not lost.
#[test]
fn channels_changed_on_both_sides_of_a_split() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    let games = a.engine.make_channel("games").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    b.engine.rename_channel(plans, "bobs").unwrap();
    let films = b.engine.make_channel("films").unwrap();
    say_in(&mut b, films, "in films");
    b.engine.delete_channel(games).unwrap();
    a.engine.rename_channel(plans, "alices").unwrap();
    give(&a, &mut c);
    give(&b, &mut c);
    give(&a, &mut d);
    assert_eq!(names(&c), ["general", "alices", "games"]);
    // For now there is no such channel, so nobody is told of what is in it.
    say_in(&mut d, plans, "still here");
    let events = d.engine.take_events().into_iter();
    let shown = events.filter(|e| matches!(e, Event::Message(_)));
    assert_eq!(shown.count(), 0);
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 240);
    assert!(!b.engine.needs_repair().unwrap());
    assert_together(&[&a, &b, &c, &d]);
    for p in [&a, &b, &c, &d] {
        assert_eq!(names(p), ["general", "alices", "films"]);
        assert_eq!(p.engine.messages_in(films).unwrap().len(), 1);
        let deleted = p.engine.deleted_channels().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!((deleted[0].id, &*deleted[0].name), (games, "games"));
    }
}

#[test]
fn a_deleted_channel_can_come_back_for_a_week() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    say_in(&mut d, plans, "secret plan");
    d.say("in general");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    c.engine.read_up_to(plans, i64::MAX).unwrap();
    let start = a.engine.now();
    b.engine.delete_channel(plans).unwrap();
    d.engine.take_events();
    // Carol has not heard of it yet.
    say_in(&mut c, plans, "me too");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let events = d.engine.take_events();
    let shown = events.iter().any(|e| matches!(e, Event::Message(_)));
    assert!(!shown, "told about a message in a deleted channel");
    for p in [&mut a, &mut b, &mut c, &mut d] {
        assert_eq!(names(p), ["general"]);
        assert!(p.engine.has_something_to_delete());
        let deleted = p.engine.deleted_channels().unwrap();
        assert_eq!((deleted.len(), &*deleted[0].name), (1, "plans"));
        assert!(deleted[0].until.abs_diff(start + 7 * DAY) < 10 * 60);
        let sent = p.engine.send_to(plans, "hello?", Instant::now());
        assert!(matches!(sent, Err(Error::NoChannel)));
    }
    let denied = d.engine.restore_channel(plans);
    assert!(matches!(denied, Err(Error::Denied(_))));
    // Someone took its name.
    let other = a.engine.make_channel("Plans").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let taken = a.engine.restore_channel(plans);
    assert!(matches!(taken, Err(Error::NameTaken)));
    a.engine.delete_channel(other).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);

    for p in [&mut a, &mut b, &mut c, &mut d] {
        // On a slow disk, all this can take minutes.
        p.engine.clock_offset = 7 * DAY - 10 * 60;
        p.engine.expire().unwrap();
        p.engine.delete_when_due(true).unwrap();
    }
    c.engine.restore_channel(plans).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    for p in [&a, &b, &c, &d] {
        assert_eq!(names(p), ["general", "plans"]);
        let texts = p.engine.messages_in(plans).unwrap();
        assert_eq!(texts.len(), 2, "with its messages");
        assert!(matches!(p.engine.deleted_channels().unwrap().as_slice(), [c] if c.id == other));
    }
    assert_eq!(c.engine.news(plans, None).unwrap(), None, "still read");
    let again = c.engine.restore_channel(plans);
    assert!(matches!(again, Err(Error::NoChannel)));
}

#[test]
fn a_deleted_channels_messages_are_gone_after_a_week() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    let games = a.engine.make_channel("games").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    say_in(&mut a, plans, "secret plan one");
    a.say("in general");
    say_in(&mut a, games, "in games");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    say_in(&mut b, plans, "secret plan two");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    a.engine.read_up_to(plans, i64::MAX).unwrap();
    // Something that only a newer app can show, with its label.
    let label = Some((
        [9u8; 16],
        5u64,
        None::<u64>,
        Vec::<[u8; 32]>::new(),
        "secret poll",
    ));
    let mut poll = vec![1u8, 60];
    poll.extend(postcard::to_allocvec(&(label, plans.0, 1u8)).unwrap());
    let poll = b.craft_bytes(&poll);
    a.engine.receive(poll).unwrap();
    assert_eq!(a.engine.messages_in(plans).unwrap().len(), 3);
    a.engine.delete_channel(plans).unwrap();

    a.engine.clock_offset = 7 * DAY + 60;
    a.engine.delete_when_due(false).unwrap();
    assert_eq!(a.engine.deleted_channels().unwrap().len(), 1, "not heard");
    a.engine.take_events();
    a.engine.delete_when_due(true).unwrap();
    assert!(a.engine.take_events().contains(&Event::MembersChanged));
    assert!(a.engine.deleted_channels().unwrap().is_empty());
    assert!(!a.engine.has_something_to_delete());
    assert!(a.engine.needs_update_for().unwrap().is_empty());
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    let left = "SELECT (SELECT count(*) FROM sent WHERE instr(message, CAST('secret' AS BLOB)))
                     + (SELECT count(*) FROM messages WHERE instr(text, 'secret'))
                     + (SELECT count(*) FROM posts WHERE newer NOT NULL)
                     + (SELECT count(*) FROM meta WHERE name LIKE 'read:%')";
    assert_eq!(count(left), 0);
    let kept = "SELECT count(*) FROM sent WHERE instr(message, CAST('in g' AS BLOB))";
    assert_eq!(count(kept), 2, "the other channels");
    drop(db);
    assert_eq!(names(&a), ["general", "games"]);
    assert_eq!(a.texts(), ["in general"]);

    // Someone who was away for long still has it, and brings it back.
    let gone = a.engine.restore_channel(plans);
    assert!(matches!(gone, Err(Error::NoChannel)));
    let have = b.engine.step_ids().unwrap();
    for step in a.engine.steps_missing_from(&have).unwrap() {
        b.engine.receive(step).unwrap();
    }
    b.engine.restore_channel(plans).unwrap();
    give_steps(&b, &mut a);
    assert_eq!(names(&a), ["general", "games", "plans"]);
    assert!(a.engine.messages_in(plans).unwrap().is_empty());
    assert_eq!(b.engine.messages_in(plans).unwrap().len(), 2);
}

/// Otherwise a wrong clock would keep them for years.
#[test]
fn a_clock_that_was_ahead_does_not_keep_a_deleted_channel() {
    let [mut a, ..] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    say_in(&mut a, plans, "hello");
    a.engine.clock_offset = 900 * DAY;
    a.engine.delete_channel(plans).unwrap();
    a.engine.clock_offset = 0;
    a.engine.expire().unwrap();
    a.engine.clock_offset = DAY + 60;
    a.engine.expire().unwrap();
    for (days, left) in [(6, 1), (2, 0)] {
        days_pass(&mut a, days);
        assert_eq!(a.engine.messages_in(plans).unwrap().len(), left);
    }
}

/// Someone new sees what is there now, not what was deleted long before they came.
#[test]
fn someone_new_does_not_see_channels_from_before() {
    let [mut a, mut b, mut c, mut d] = four();
    let old = a.engine.make_channel("old").unwrap();
    say_in(&mut a, old, "before");
    a.engine.delete_channel(old).unwrap();
    let plans = a.engine.make_channel("plans").unwrap();
    say_in(&mut a, plans, "before too");
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    say_in(&mut a, plans, "after");
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert!(e.engine.deleted_channels().unwrap().is_empty());
    let text = |t: &str| vec![t.to_string()];
    let expected = [
        ("general".to_string(), vec![]),
        ("plans".into(), text("after")),
    ];
    assert_eq!(channels(&e), expected);
}

fn answer_in(p: &mut Peer, channel: ChannelId, text: &str, to: &str) {
    let all = p.engine.messages_in(channel).unwrap();
    let to = all.iter().find(|m| m.text == to).unwrap().number;
    let now = Instant::now();
    p.engine.answer(channel, text, Some(to), now).unwrap();
}

/// What someone sees of the last message in a channel: what it answers, and how it is for them.
fn last_more(p: &Peer, channel: ChannelId) -> (Option<String>, Option<ForMe>) {
    let last = p.engine.messages_in(channel).unwrap().pop().unwrap();
    assert!(!last.partly);
    let answers = last.answers.map(|a| match a {
        Answered::Missing => "missing".into(),
        Answered::Here { text, .. } => text,
    });
    (answers, last.for_me)
}

#[test]
fn people_see_what_a_message_answers_and_whom_it_names() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    for channel in [ChannelId::GENERAL, plans] {
        say_in(&mut a, channel, "who is coming?");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        b.engine.take_events();
        a.engine.take_events();
        let text = format!("me, and {}?", mention(c.id()));
        answer_in(&mut b, channel, &text, "who is coming?");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        let question = Some("who is coming?".to_string());
        assert_eq!(
            last_more(&a, channel),
            (question.clone(), Some(ForMe::Answers))
        );
        assert_eq!(
            last_more(&c, channel),
            (question.clone(), Some(ForMe::Names))
        );
        assert_eq!(
            last_more(&b, channel),
            (question.clone(), None),
            "their own"
        );
        assert_eq!(last_more(&d, channel), (question, None));
        let all = a.engine.messages_in(channel).unwrap();
        assert_eq!(all[1].mentions, [c.id()]);
        assert!(
            matches!(all[1].answers, Some(Answered::Here { number, author, .. })
            if (number, author) == (all[0].number, a.id()))
        );
        // What is shown when it comes is the same as later.
        let events = a.engine.take_events();
        assert!(events.contains(&Event::Message(all[1].clone())));

        // It counts until it is read.
        let count = |p: &Peer| p.engine.count_for_me(channel).unwrap();
        assert_eq!(count(&a), Some((all[1].number, 1)));
        assert_eq!((count(&b), count(&d)), (None, None));
        a.engine.read_up_to(channel, i64::MAX).unwrap();
        assert_eq!(count(&a), None);
    }
    // The same after a restart.
    let before = a.engine.messages_in(plans).unwrap();
    let mut a = a.restart();
    assert_eq!(a.engine.messages_in(plans).unwrap(), before);
    // Only what is in the same channel can be answered.
    let other = Some(a.engine.messages().unwrap()[0].number);
    for (channel, to) in [(plans, other), (plans, Some(9999))] {
        let sent = a.engine.answer(channel, "x", to, Instant::now());
        assert!(matches!(sent, Err(Error::NoMessage)));
    }

    // Someone new does not have what it answers, and is not told what that was.
    let mut e = Peer::new(5);
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    admit(&mut a, &mut [&mut e]);
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    answer_in(&mut b, plans, "see above", "who is coming?");
    sync(&mut [&mut a, &mut b, &mut c, &mut d, &mut e]);
    assert_eq!(last_more(&e, plans), (Some("missing".into()), None));
    assert_eq!(last_more(&a, plans).1, Some(ForMe::Answers));
}

/// Otherwise an altered app could call someone to a message that does not say why.
#[test]
fn someone_is_only_named_if_the_text_says_so() {
    let [mut a, mut b, ..] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    give(&a, &mut b);
    let text = format!("hi {}", mention(a.id()));
    for (text, named, is) in [
        ("hi", vec![a.id()], None),
        (&*text, vec![], None),
        (&*text, vec![a.id(), b.id(), a.id()], Some(ForMe::Names)),
    ] {
        b.engine.send_with_more(plans, text, None, named).unwrap();
        for item in b.engine.take_outbox() {
            a.engine.receive(item).unwrap();
        }
        // They can be from the same second, and then the last to come is not always at the end.
        let messages = a.engine.messages_in(plans).unwrap();
        let last = messages.iter().max_by_key(|m| m.number).unwrap();
        assert_eq!((&*last.text, last.for_me), (text, is));
        assert_eq!(last.mentions, Vec::from_iter(is.map(|_| a.id())));
    }
    assert_eq!(a.engine.count_for_me(plans).unwrap().unwrap().1, 1);
}

/// An altered app could say that it answers something in another channel.
#[test]
fn only_what_is_in_the_same_channel_is_quoted() {
    let [mut a, mut b, ..] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    a.say("in general");
    give(&a, &mut b);
    let other = b.engine.last_tag(ChannelId::GENERAL).unwrap();
    assert!(other.is_some());
    b.engine
        .send_with_more(plans, "see", other, vec![])
        .unwrap();
    give(&b, &mut a);
    assert_eq!(last_more(&a, plans), (Some("missing".into()), None));
}

/// It is above others then, and has a notice of its own until they have been told.
#[test]
fn a_late_message_for_someone_counts_until_they_are_told() {
    let [mut a, mut b, mut c, _d] = four();
    say_in(&mut b, ChannelId::GENERAL, &mention(a.id()));
    a.engine.clock_offset = 600;
    c.engine.clock_offset = 600;
    c.say("later");
    give(&c, &mut a);
    a.engine.clock_offset = 1200;
    a.engine.read_up_to(ChannelId::GENERAL, i64::MAX).unwrap();
    give(&b, &mut a);
    let late = a.engine.unseen_late(ChannelId::GENERAL).unwrap().unwrap();
    let count = |p: &Peer| p.engine.count_for_me(ChannelId::GENERAL).unwrap();
    assert_eq!(count(&a), Some((late.last, 1)));
    a.engine.saw_late(ChannelId::GENERAL, late.last).unwrap();
    assert_eq!(count(&a), None);
}

/// A mute is about one channel of one group, and nobody else hears of it.
#[test]
fn a_mute_goes_with_its_channel_and_its_group() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    give(&a, &mut d);
    let muted = |p: &Peer| [ChannelId::GENERAL, plans].map(|c| p.engine.is_muted(c).unwrap());
    d.engine.mute(plans, true).unwrap();
    d.engine.mute(plans, true).unwrap();
    assert_eq!(muted(&d), [false, true]);
    d.engine.mute(ChannelId::GENERAL, true).unwrap();
    d.engine.mute(plans, false).unwrap();
    let mut d = d.restart();
    assert_eq!(muted(&d), [true, false]);
    assert!(d.engine.take_outbox().is_empty());
    let nowhere = d.engine.mute(ChannelId([7; 16]), true);
    assert!(matches!(nowhere, Err(Error::NoChannel)));

    // It is still muted if the channel comes back, but not once that is gone for good.
    a.engine.mute(plans, true).unwrap();
    a.engine.delete_channel(plans).unwrap();
    a.engine.restore_channel(plans).unwrap();
    assert_eq!(muted(&a), [false, true]);
    a.engine.delete_channel(plans).unwrap();
    a.engine.clock_offset = 7 * DAY + 60;
    a.engine.delete_when_due(true).unwrap();
    assert_eq!(muted(&a), [false, false]);
    a.engine.clock_offset = 0;

    a.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    d.engine.delete_group().unwrap();
    assert_eq!(muted(&d), [false, false], "the next group has one too");
}

/// What someone wrote in a channel, as an app that did not know channels saved it.
/// Alice has "one", "two" and "three", and only the label of "two".
fn from_before_channels() -> (Peer, ChannelId) {
    let [mut a, mut b, ..] = four();
    a.say("one");
    let plans = a.engine.make_channel("plans").unwrap();
    say_in(&mut a, plans, "zero");
    give(&a, &mut b);
    let (zero, _) = said_in(&b, plans)[0];
    let before = b.engine.post_ids().unwrap();
    b.engine
        .answer(plans, "two", Some(zero), Instant::now())
        .unwrap();
    let post = *b
        .engine
        .post_ids()
        .unwrap()
        .difference(&before)
        .next()
        .unwrap();
    give(&b, &mut a);
    a.say("three");
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let find = "SELECT message FROM sent WHERE post = ?1";
    let plain: Vec<u8> = db.query_row(find, [post.0], |r| r.get(0)).unwrap();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    // It shows only the label, in the only place it has.
    db.execute(
        "UPDATE posts SET newer = ?2 WHERE id = ?1",
        params![post.0, plain],
    )
    .unwrap();
    // The channel was not part of its tag.
    let (_, rest) = postcard::take_from_bytes::<Label>(&plain[3..]).unwrap();
    let old = sha2::Sha256::new_with_prefix(b"tetherless/message/0\0")
        .chain_update(b.id().0)
        .chain_update(&plain[3..plain.len() - rest.len()])
        .finalize();
    db.execute(
        "UPDATE messages SET partly = 1, more = NULL, channel = zeroblob(16), tag = ?1
         WHERE text = 'two'",
        params![&old[..]],
    )
    .unwrap();
    // An app from before this was noted.
    db.execute("DELETE FROM real_channels", []).unwrap();
    (a, plans)
}

#[test]
fn an_update_puts_messages_in_the_right_channel() {
    let (a, plans) = from_before_channels();
    let a = a.restart();
    assert_eq!(a.texts(), ["one", "three"]);
    let two = a.engine.messages_in(plans).unwrap();
    assert_eq!(words_in(&a, plans), ["zero", "two"]);
    assert_eq!((two[1].partly, two[1].late), (false, false));
    assert_eq!(two[1].for_me, Some(ForMe::Answers));
    assert!(a.engine.needs_update_for().unwrap().is_empty());
}

/// The update gives it another tag, and it is still the message that they deleted.
#[test]
fn a_label_that_was_deleted_before_an_update_stays_gone() {
    let (a, plans) = from_before_channels();
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch(
        "INSERT INTO deleted SELECT tag FROM messages WHERE text = 'two';
         DELETE FROM messages WHERE text = 'two';",
    )
    .unwrap();
    drop(db);
    let a = a.restart();
    assert_eq!(a.texts(), ["one", "three"]);
    assert_eq!(words_in(&a, plans), ["zero"]);
}

/// The ID stands for where a message was said. An altered app cannot show one message in different
/// channels to different people.
#[test]
fn a_message_cannot_be_in_two_channels() {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    let games = a.engine.make_channel("games").unwrap();
    for p in [&mut b, &mut c, &mut d] {
        give(&a, p);
    }
    let before = b.engine.post_ids().unwrap();
    say_in(&mut b, plans, "hello");
    let post = *b
        .engine
        .post_ids()
        .unwrap()
        .difference(&before)
        .next()
        .unwrap();
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let find = "SELECT message FROM sent WHERE post = ?1";
    let plain: Vec<u8> = db.query_row(find, [post.0], |r| r.get(0)).unwrap();
    drop(db);
    let at = plain.windows(16).position(|w| w == plans.0).unwrap();
    let mut moved = plain.clone();
    moved[at..at + 16].copy_from_slice(&games.0);
    c.engine.receive(b.craft_bytes(&moved)).unwrap();
    assert!(c.engine.messages_in(games).unwrap().is_empty());
    c.engine.receive(b.craft_bytes(&plain)).unwrap();
    assert_eq!(c.engine.messages_in(plans).unwrap().len(), 1, "control");

    // The same text as the old kind of message, which is always in the first channel. They are two
    // messages for everyone, whichever comes first.
    let (text, _) = postcard::take_from_bytes::<Label>(&plain[3..]).unwrap();
    let first = [vec![1u8, 0], postcard::to_allocvec(&text).unwrap()].concat();
    let (plain, first) = (b.craft_bytes(&plain), b.craft_bytes(&first));
    c.engine.receive(first.clone()).unwrap();
    d.engine.receive(first).unwrap();
    d.engine.receive(plain).unwrap();
    for p in [&c, &d] {
        assert_eq!(p.texts(), ["hello"]);
        assert_eq!(p.engine.messages_in(plans).unwrap().len(), 1);
    }
}

/// What each message has for apps that do not know its kind.
type Label = ([u8; 16], u64, Option<u64>, Vec<[u8; 32]>, String);

/// It is no different from writing in the first channel, and everyone sees it there.
#[test]
fn a_made_up_channel_is_shown_in_the_first_one() {
    let [mut a, b, _c, mut d] = four();
    let label: Label = ([1; 16], 5, None, Vec::new(), "x".into());
    let rest = postcard::to_allocvec(&(Some(label), [7u8; 16])).unwrap();
    let post = b.craft_bytes(&[vec![1u8, 60], rest].concat());
    for p in [&mut a, &mut d] {
        p.engine.receive(post.clone()).unwrap();
        assert_eq!(p.engine.every_channel().unwrap(), [GENERAL]);
        assert_eq!(p.texts(), ["x"]);
    }
}

/// Each costs one small message, and has to be deleted again later.
#[test]
fn one_member_cannot_bring_back_deleted_channels_without_end() {
    let [mut a, mut b, mut c, _d] = four();
    let mut old = Vec::new();
    for n in 0..61 {
        old.push(a.engine.make_channel(&format!("old {n}")).unwrap());
        a.engine.delete_channel(old[n]).unwrap();
    }
    a.engine.clock_offset = 8 * DAY;
    a.engine.delete_when_due(true).unwrap();
    assert_eq!(a.engine.every_channel().unwrap(), [GENERAL]);
    for p in [&mut b, &mut c] {
        give_steps(&a, p);
    }
    let mut write_in = |by: &mut Peer, n: usize| {
        let label: Label = ([n as u8; 16], 5, None, Vec::new(), "x".into());
        // A kind that we do not know, so nothing else about it is checked.
        let rest = postcard::to_allocvec(&(Some(label), old[n].0)).unwrap();
        let post = by.craft_bytes(&[vec![1u8, 60], rest].concat());
        a.engine.receive(post).unwrap();
        a.engine.every_channel().unwrap().len()
    };
    let most = (0..60).map(|n| write_in(&mut b, n)).max().unwrap();
    assert_eq!(most, 51, "with the first one");
    assert_eq!(write_in(&mut c, 60), 52, "the others still can");
    a.engine.clock_offset = 16 * DAY;
    a.engine.delete_when_due(true).unwrap();
    assert_eq!(a.engine.every_channel().unwrap(), [GENERAL]);
}

/// Signs a step as an altered app would, without following it.
fn altered_step(
    by: &Peer,
    tip: HeaderId,
    changes: Vec<Change>,
    package: Option<&[u8]>,
) -> (HeaderId, Item) {
    let db = tetherless_store::open(by.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let find = "SELECT value FROM meta WHERE name = 'group'";
    let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
    db.execute_batch("BEGIN").unwrap();
    let mut group = Group::load(&mls, &id).unwrap().unwrap();
    let newcomers: Vec<_> = package
        .map(|p| Newcomer::parse(&mls, p).unwrap())
        .into_iter()
        .collect();
    let me = by.engine.identity();
    // It makes the encrypted half without showing it the request, as that would have to fit.
    let done: Vec<_> = changes
        .iter()
        .map(|c| c.added_back().map_or(c.clone(), Change::Readd))
        .collect();
    let mut members = group.members().unwrap();
    for change in &done {
        if let Change::Add(id) = change {
            members.insert(*id);
        } else if let Some(id) = change.taken_out() {
            members.remove(&id);
        }
    }
    let payload = group.commit(&mls, me, tip, &done, &newcomers, &members);
    let payload = payload.unwrap().encode();
    db.execute_batch("ROLLBACK").unwrap();
    let header = Header::child(tip, by.id(), changes, Payload::hash(&payload));
    let id = header.id();
    let signed = me.sign_header(header).unwrap().encode();
    let payload = Some(payload);
    (id, Item::Step { signed, payload })
}

/// Everyone follows Bob's first step, and then his second one wins. Only he has the keys for that.
#[test]
fn an_admin_who_signs_two_steps_cannot_keep_the_owner_from_removing_them() {
    for (newer, demote) in [(false, false), (false, true), (true, false), (true, true)] {
        let [mut a, b, mut c, mut d] = four();
        let tip = b.engine.log_tip().unwrap();
        let mut two = [0; 2].map(|_| altered_step(&b, tip, vec![], None));
        two.sort_by_key(|(id, _)| *id);
        let [(low, wins), (_, loses)] = two;
        for item in [loses, wins] {
            for p in [&mut a, &mut c, &mut d] {
                p.engine.receive(item.clone()).unwrap();
            }
        }
        if newer {
            let (_, item) = step_from_a_newer_app(&b, low, b"odd");
            for p in [&mut a, &mut c, &mut d] {
                p.engine.receive(item.clone()).unwrap();
            }
        }
        assert!(!a.engine.is_current());
        assert_eq!(a.engine.held_up_by(), BTreeSet::from([b.id()]));
        assert!(c.engine.held_up_by().is_empty(), "only the owner may");
        let other = a.engine.remove(d.id());
        assert!(other.is_err(), "only what helps, as it undoes something");
        assert!(!a.engine.needs_repair().unwrap(), "never by itself");

        match demote {
            true => a.engine.set_admins(vec![c.id()]).unwrap(),
            false => a.engine.remove(b.id()).unwrap(),
        }
        heal(&mut [&mut a, &mut c, &mut d], 240);
        assert_together(&[&a, &c, &d]);
        assert!(a.engine.held_up_by().is_empty());
        assert_eq!(a.engine.is_member(b.id()), demote);
    }
}

/// Keys that work once, and that this person's own app no longer has.
fn used_keys(of: &Peer) -> Vec<u8> {
    let gone = TempDir::new().unwrap();
    let db = tetherless_store::open(gone.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    key_package(&mls, of.engine.identity()).unwrap()
}

/// Bob adds someone back who never asked, with keys that lock them out.
#[test]
fn an_admin_cannot_lock_anyone_out_by_adding_them_back() {
    let mut all = four();
    let bob = 1;
    for victim in [0, 2, 3] {
        let id = all[victim].id();
        let tip = all[bob].engine.log_tip().unwrap();
        let used = used_keys(&all[victim]);
        let by_bob = all[bob].engine.identity().sign_rejoin(tip, used.clone());
        let mut forged = by_bob.unwrap().request;
        forged.public_key = all[victim].engine.identity().public_key().to_vec();
        for change in [Change::Readd(id), Change::AddBack(forged)] {
            let (step, item) = altered_step(&all[bob], tip, vec![change], Some(&used));
            for p in &mut all {
                // Whoever passes it on is not cut off.
                assert!(matches!(p.engine.receive(item.clone()), Ok(None)));
                assert!(p.engine.is_current() && p.engine.log_tip() == Some(tip));
                assert!(!p.engine.step_ids().unwrap().contains(&step));
            }
        }
    }
    all[3].say("still here");
    sync(&mut all.each_mut());
    assert_together(&all.each_ref());
    assert_eq!(all[0].texts(), ["still here"]);
}

/// An app from before added Carol back without her request. Nobody new could follow that, so they
/// would be listed as a member and never get in.
#[test]
fn nobody_is_invited_to_a_group_that_newcomers_cannot_follow() {
    let [mut a, b, mut c, _d] = four();
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    let before = a.engine.create_invite().unwrap();
    let tip = b.engine.log_tip().unwrap();
    let package = c.package(0, 1, 0);
    let (id, item) = altered_step(&b, tip, vec![Change::Readd(c.id())], Some(&package));
    let Item::Step { signed, payload } = item else {
        unreachable!()
    };
    for p in [&a, &c] {
        let db = tetherless_store::open(p.dir.path(), None).unwrap();
        let insert = "INSERT INTO steps (id, signed, payload) VALUES (?1, ?2, ?3)";
        db.execute(insert, params![id.0, signed, payload]).unwrap();
    }
    (a, c) = (a.restart(), c.restart());
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    // They can still use it.
    for p in [&mut a, &mut c] {
        p.engine.recover().unwrap();
        assert_eq!(p.engine.log_tip(), Some(id));
    }
    a.say("still here");
    give(&a, &mut c);
    assert_together(&[&a, &c]);
    assert_eq!(c.texts(), ["still here"]);

    assert!(matches!(a.engine.create_invite(), Err(Error::OldGroup)));
    let mut e = Peer::new(5);
    let package = e.engine.start_join(&before).unwrap();
    let asked = a.engine.check_join(e.id(), &before.secret, &package);
    assert!(matches!(asked, Err(Error::BadInvite)));
}

/// Carol really asked once. Bob uses that again later, when her keys no longer work.
#[test]
fn a_request_to_be_added_back_works_only_once() {
    let mut all = four();
    let package = all[2].package(0, 1, 0);
    let item = all[2].rejoin(package.clone());
    let Item::Rejoin(asked) = item.clone() else {
        unreachable!()
    };
    all[1].engine.receive(item).unwrap();
    all[1].engine.repair().unwrap();
    sync(&mut all.each_mut());
    assert_together(&all.each_ref());
    let tip = all[1].engine.log_tip().unwrap();
    let again = vec![Change::AddBack(asked.request)];
    let (step, item) = altered_step(&all[1], tip, again, Some(&package));
    for p in &mut all {
        assert!(matches!(p.engine.receive(item.clone()), Ok(None)));
        assert!(p.engine.is_current());
        assert!(!p.engine.step_ids().unwrap().contains(&step));
    }
}

/// Bob shows a real request, but gives Carol keys that lock her out. Nobody follows that, so all he
/// can do is stop the group, until the owner acts.
#[test]
fn whoever_is_added_back_gets_the_keys_they_asked_with() {
    let [mut a, b, mut c, mut d] = four();
    let Item::Rejoin(asked) = c.rejoin(c.package(0, 1, 0)) else {
        unreachable!()
    };
    let tip = b.engine.log_tip().unwrap();
    let back = vec![Change::AddBack(asked.request)];
    let used = used_keys(&c);
    // An honest app does not even make such a step.
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
    let find = "SELECT value FROM meta WHERE name = 'group'";
    let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
    let mut group = Group::load(&mls, &id).unwrap().unwrap();
    let newcomer = Newcomer::parse(&mls, &used).unwrap();
    let made = group.commit(
        &mls,
        a.engine.identity(),
        tip,
        &back,
        &[newcomer],
        &group.members().unwrap(),
    );
    assert!(matches!(made, Err(tetherless_crypto::Error::BadGroupData)));

    let (_, item) = altered_step(&b, tip, back, Some(&used));
    for p in [&mut a, &mut c, &mut d] {
        p.engine.receive(item.clone()).unwrap();
        assert!(!p.engine.is_current());
    }
    assert_eq!(a.engine.held_up_by(), BTreeSet::from([b.id()]));
    a.engine.remove(b.id()).unwrap();
    heal(&mut [&mut a, &mut c, &mut d], 240);
    assert_together(&[&a, &c, &d]);
}

/// Each brings a signed request, so they do not all fit in one step.
#[test]
fn many_people_can_be_added_back_at_once() {
    let mut a = Peer::new(1);
    a.engine.create_community().unwrap();
    let mut others: Vec<_> = (2..20).map(Peer::new).collect();
    admit(&mut a, &mut others.iter_mut().collect::<Vec<_>>());
    let steps = a.engine.step_ids().unwrap().len();
    for p in &others {
        a.engine.receive(p.rejoin(p.package(0, 1, 0))).unwrap();
    }
    a.engine.repair().unwrap();
    assert!(!a.engine.needs_repair().unwrap());
    assert_eq!(a.engine.step_ids().unwrap().len(), steps + 3);
    a.say("hello");
    for p in &mut others {
        give(&a, p);
        assert!(p.engine.is_current());
        assert_eq!(p.texts(), ["hello"]);
    }
}

#[test]
fn taking_away_an_admin_role_later_does_not_remove_them() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    b.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![b.id(), d.id()]).unwrap();
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 240);
    later(&mut [&mut a, &mut b, &mut c, &mut d], 60 * DAY);
    a.engine.set_admins(vec![b.id()]).unwrap();
    heal(&mut [&mut a, &mut b, &mut c, &mut d], 240);
    assert_together(&[&a, &b, &c, &d]);
    assert!(a.engine.is_member(d.id()));
}

/// It was allowed before. Whoever passes it on must not be cut off.
#[test]
fn an_old_removal_of_an_admin_is_ignored_without_blame() {
    let [mut a, b, mut c, _d] = four();
    let tip = b.engine.log_tip().unwrap();
    let carol = c.id();
    let (_, item) = altered_step(&b, tip, vec![Change::Remove(carol)], None);
    for p in [&mut a, &mut c] {
        assert!(matches!(p.engine.receive(item.clone()), Ok(None)));
        assert!(p.engine.is_current() && p.engine.is_member(carol));
    }
}

/// An altered app adds someone back who really asked, but the encrypted keys for them are nonsense.
fn spoiled_return(by: &Peer, asked: Rejoin) -> Item {
    let tip = by.engine.log_tip().unwrap();
    let back = vec![Change::AddBack(asked.request)];
    let (_, item) = altered_step(by, tip, back.clone(), Some(&asked.key_package));
    let Item::Step { payload, .. } = item else {
        unreachable!()
    };
    let (commit, _): (Vec<u8>, Option<Vec<u8>>) = postcard::from_bytes(&payload.unwrap()).unwrap();
    let payload = postcard::to_allocvec(&(commit, Some(vec![0u8; 9]))).unwrap();
    let header = Header::child(tip, by.id(), back, Payload::hash(&payload));
    let signed = by.engine.identity().sign_header(header).unwrap().encode();
    let payload = Some(payload);
    Item::Step { signed, payload }
}

/// An accepted weakness. Bob waits until Carol changes something, and makes a change of his own from
/// the same step, so that she really asks. Then he adds her back, but the encrypted keys for her are
/// nonsense, which nobody else can see. The owner lets her back in.
#[test]
fn an_admin_who_splits_someone_off_can_only_keep_them_out_until_the_owner_acts() {
    let [mut a, mut b, mut c, mut d] = four();
    let (mut e, mut f) = (Peer::new(5), Peer::new(6));
    admit(&mut c, &mut [&mut e]);
    admit(&mut b, &mut [&mut f]);
    for p in [&mut a, &mut c, &mut d] {
        give(&b, p);
    }
    assert!(c.engine.is_stranded().unwrap() && a.engine.is_current());
    let mut asked = c.engine.rejoin_requests();
    let Some(Item::Rejoin(asked)) = asked.pop() else {
        panic!("did not ask");
    };
    let item = spoiled_return(&b, asked);
    for p in [&mut a, &mut c, &mut d] {
        p.engine.receive(item.clone()).unwrap();
    }
    assert!(!c.engine.is_current() && a.engine.is_current() && d.engine.is_current());
    a.engine.remove(b.id()).unwrap();
    heal(&mut [&mut a, &mut c, &mut d], 240);
    assert_together(&[&a, &c, &d]);
}

/// The same, but the owner is the one who asked.
#[test]
fn an_admin_who_spoils_the_return_of_the_owner_can_still_be_removed() {
    let [mut a, b, mut c, mut d] = four();
    let Item::Rejoin(asked) = a.rejoin(a.package(0, 1, 0)) else {
        unreachable!()
    };
    let item = spoiled_return(&b, asked);
    for p in [&mut a, &mut c, &mut d] {
        p.engine.receive(item.clone()).unwrap();
    }
    assert!(!a.engine.is_current() && c.engine.is_current());
    a.engine.remove(b.id()).unwrap();
    heal(&mut [&mut a, &mut c, &mut d], 240);
    assert_together(&[&a, &c, &d]);
}

/// Carol's honest step lost to Bob's. He builds on hers, so that it wins after all and she seems to
/// be in the way.
#[test]
fn an_admin_cannot_hide_behind_another() {
    for kind in ["unusable", "incomplete", "newer"] {
        let [mut a, b, c, mut d] = four();
        let tip = b.engine.log_tip().unwrap();
        let (carols, honest) = altered_step(&c, tip, vec![], None);
        let mut tries = std::iter::repeat_with(|| altered_step(&b, tip, vec![], None));
        let (_, bobs) = tries.find(|(id, _)| *id > carols).unwrap();
        for p in [&mut a, &mut d] {
            p.engine.receive(bobs.clone()).unwrap();
            p.engine.receive(honest.clone()).unwrap();
            assert!(p.engine.is_current(), "Bob outranks Carol");
        }
        let bad = vec![0, 0];
        let item = match kind {
            "newer" => {
                // Carol has a newer app too, and Bob builds on what she did with it.
                let (hers, first) = step_from_a_newer_app(&c, carols, b"hers");
                for p in [&mut a, &mut d] {
                    p.engine.receive(first.clone()).unwrap();
                }
                step_from_a_newer_app(&b, hers, b"odd").1
            }
            _ => {
                let header = Header::child(carols, b.id(), vec![], Payload::hash(&bad));
                let signed = b.engine.identity().sign_header(header).unwrap().encode();
                let payload = (kind == "unusable").then_some(bad);
                Item::Step { signed, payload }
            }
        };
        for p in [&mut a, &mut d] {
            p.engine.receive(item.clone()).unwrap();
        }
        assert!(!a.engine.is_current(), "{kind}");
        let both = BTreeSet::from([b.id(), c.id()]);
        assert_eq!(a.engine.held_up_by(), both, "{kind}");
        a.engine.remove(b.id()).unwrap();
        heal(&mut [&mut a, &mut d], 240);
        assert_together(&[&a, &d]);
        assert!(a.engine.is_member(c.id()) && !a.engine.is_member(b.id()));
    }
}

/// Passes on what they know of each other's addresses, as a connection does.
fn give_addresses(from: &mut Peer, to: &mut Peer) {
    let have = to.engine.address_dates().unwrap();
    if have.get(&from.id()).copied() == from.engine.address_date().unwrap() {
        from.engine.knows_our_address(to.id()).unwrap();
    }
    for item in from.engine.addresses_missing_from(&have).unwrap() {
        if from.engine.may_send(to.id(), &item) {
            to.engine.receive(item).unwrap();
        }
    }
}

/// Only what `to` would try first.
fn calls(from: &Peer, to: &Peer) -> Option<[u8; 32]> {
    let all = from.engine.to_dial().unwrap();
    let mut all = all.iter().filter(|a| a[0].member == to.id());
    all.next().map(|a| a[0].endpoint)
}

fn endpoint(p: &Peer) -> [u8; 32] {
    p.engine.address().unwrap().0
}

/// Someone who was removed could otherwise see for ever when each of them is online.
#[test]
fn everyone_moves_to_a_new_address_after_a_removal() {
    let [mut a, mut b, mut c, mut d] = four();
    let before = [&a, &b, &c].map(endpoint);
    a.engine.set_admins(vec![b.id(), c.id(), d.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!([&a, &b, &c].map(endpoint), before, "nobody was removed");
    let invite = b.engine.create_invite().unwrap().secret.fingerprint();
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!b.engine.invite_is_valid(&invite).unwrap(), "leads nowhere");
    assert_eq!(b.engine.cancelled_invites().unwrap(), 1);
    let demoted = [&a, &b, &c].map(endpoint);
    assert_ne!(demoted, before, "Dave may have let someone in");
    let before = demoted;

    b.engine.remove(d.id()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.engine.is_removed());
    let after = [&a, &b, &c].map(endpoint);
    for (n, p) in [&a, &b, &c].into_iter().enumerate() {
        assert_ne!(after[n], before[n]);
        let secret = p.engine.endpoint_secret().unwrap();
        assert_eq!(after[n], endpoint_id(&secret));
        assert!(p.engine.old_endpoint_secret().unwrap().is_some());
        assert_eq!(calls(p, &d), None, "that would show him the new one");
        assert_eq!(calls(&d, p), Some(before[n]), "he only knows the old one");
    }
    for (p, q) in [(&a, &b), (&b, &c), (&c, &a)] {
        assert_eq!(calls(p, q), Some(endpoint(q)));
        assert_eq!(calls(q, p), Some(endpoint(p)));
    }
    // The old one goes once a member has the new one, and it does not change again.
    give_addresses(&mut a, &mut b);
    give_addresses(&mut a, &mut b);
    assert!(a.engine.old_endpoint_secret().unwrap().is_none());
    a.engine.set_admins(vec![c.id(), b.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let a = a.restart();
    assert_eq!(a.engine.endpoint_secret().unwrap().len(), 32);
    let secret = a.engine.endpoint_secret().unwrap();
    assert_eq!(endpoint_id(&secret), after[0]);
}

/// Carol was away, and only Bob is there to tell her. What he says must be from Alice, and he must not
/// tell anyone who might tell Dave.
#[test]
fn addresses_are_passed_on_by_others() {
    let [mut a, mut b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    a.engine.take_outbox();
    give(&a, &mut b);
    give_addresses(&mut a, &mut b);
    let latest = endpoint(&a);
    let item = |p: &Peer, whose: &Peer| {
        let mut have = p.engine.address_dates().unwrap();
        have.remove(&whose.id());
        let mut all = p.engine.addresses_missing_from(&have).unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    };
    let real = item(&b, &a);
    assert!(b.engine.may_send(c.id(), &real) && !b.engine.may_send(d.id(), &real));

    // She does not know yet that Dave is out, and would pass it on to him.
    c.engine.receive(real.clone()).unwrap();
    assert_ne!(calls(&c, &a), Some(latest));
    give_steps(&b, &mut c);
    let Item::Address(signed) = &real else {
        unreachable!()
    };
    let changed = |change: &dyn Fn(&mut Address)| {
        let mut signed = signed.clone();
        change(&mut signed.address);
        Item::Address(signed)
    };
    let sign = |by: &Peer, change: &dyn Fn(&mut Address)| {
        let mut address = signed.address.clone();
        change(&mut address);
        Item::Address(by.engine.identity().sign_address(address).unwrap())
    };
    for (what, bad) in [
        ("another endpoint", changed(&|a| a.endpoint = [9; 32])),
        ("a later date", changed(&|a| a.since += 1)),
        ("by someone who is out", sign(&d, &|_| {})),
        ("no such step", sign(&a, &|a| a.step = HeaderId([9; 32]))),
        (
            "no relay",
            sign(&a, &|a| a.relay = "http://1.2.3.4/".into()),
        ),
        ("too long", sign(&a, &|a| a.relay += &"x".repeat(300))),
        ("a date that is none", sign(&a, &|a| a.since = u64::MAX)),
    ] {
        let _ = c.engine.receive(bad);
        assert_ne!(calls(&c, &a), Some(latest), "{what}");
        assert!(!c.engine.address_dates().unwrap().contains_key(&d.id()));
        assert_ne!(calls(&c, &a), Some([9; 32]), "{what}");
    }
    c.engine.take_outbox();
    c.engine.receive(real.clone()).unwrap();
    assert_eq!(calls(&c, &a), Some(latest));
    assert_eq!(
        c.engine.take_outbox(),
        std::slice::from_ref(&real),
        "and passes it on"
    );
    c.engine.receive(real.clone()).unwrap();
    assert!(c.engine.take_outbox().is_empty(), "only once");
    let older = sign(&a, &|a| (a.since, a.endpoint) = (a.since - 1, [7; 32]));
    c.engine.receive(older).unwrap();
    assert_eq!(calls(&c, &a), Some(latest));
}

/// What Bob signed names a step that lost, so those who have only the winning one cannot use it.
#[test]
fn an_address_is_signed_again_after_a_split() {
    let [mut a, mut b, c, d] = four();
    admit(&mut b, &mut [&mut Peer::new(5)]);
    let moved = "https://other.example/";
    b.engine.set_address(endpoint(&b), moved.into()).unwrap();
    let signed = b.engine.address_date().unwrap().unwrap();
    a.engine.set_admins(vec![b.id(), c.id(), d.id()]).unwrap();
    sync(&mut [&mut a, &mut b]);
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b]);
    assert_together(&[&a, &b]);
    assert!(b.engine.address_date().unwrap().unwrap() > signed);
    give_addresses(&mut b, &mut a);
    assert_eq!(
        a.engine.address_dates().unwrap().get(&b.id()).copied(),
        b.engine.address_date().unwrap()
    );
}

/// Bob's clock was ahead, and then he put back an old copy of his profile, which forgot that.
#[test]
fn an_address_counts_although_a_later_one_was_forgotten() {
    let [mut a, mut b, ..] = four();
    b = b.restart();
    let row = |p: &Peer| {
        let db = tetherless_store::open(p.dir.path(), None).unwrap();
        let old: Vec<u8> = db
            .query_row("SELECT value FROM meta WHERE name = 'announced'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let signed: Vec<u8> = db
            .query_row(
                "SELECT record FROM signed_addresses WHERE member = ?1",
                [p.id().0],
                |r| r.get(0),
            )
            .unwrap();
        (old, signed)
    };
    let (announced, signed) = row(&b);
    b.engine.clock_offset = 400 * DAY;
    b.engine
        .set_address([8; 32], "https://ahead.example/".into())
        .unwrap();
    give_addresses(&mut b, &mut a);
    assert_eq!(calls(&a, &b), Some([8; 32]));
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let since = "UPDATE meta SET value = ?1 WHERE name = 'announced'";
    db.execute(since, [announced]).unwrap();
    let first = b.engine.address_dates().unwrap()[&b.id()];
    db.execute(
        "UPDATE signed_addresses SET record = ?1, since = ?2 WHERE member = ?3",
        params![signed, first as i64 - 400 * DAY as i64, b.id().0],
    )
    .unwrap();
    drop(db);
    b.engine.clock_offset = 0;
    b.engine.set_address([9; 32], RELAY.into()).unwrap();
    give_addresses(&mut b, &mut a);
    assert_eq!(calls(&a, &b), Some([8; 32]), "that looks later");
    give_addresses(&mut a, &mut b);
    give_addresses(&mut b, &mut a);
    assert_eq!(calls(&a, &b), Some([9; 32]));
}

/// Bob removed Dave and moved, but that lost. While he waits to be added back, Dave is a member again
/// and his app may call him. Then the removal is made once more, and nobody else is new.
#[test]
fn an_address_shown_while_waiting_to_be_added_back_is_not_kept() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.remove(d.id()).unwrap();
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    give(&a, &mut b);
    assert!(!b.engine.is_current() && b.engine.is_member(d.id()));
    let shown = endpoint(&b);
    assert_eq!(calls(&b, &d), Some([4; 32]), "from there");
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert!(b.engine.is_current() && !b.engine.is_member(d.id()));
    assert_ne!(endpoint(&b), shown);
}

/// A profile from before this kept no list of who knows its address.
#[test]
fn an_older_profile_changes_its_address_only_if_someone_was_removed() {
    for removed in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        if removed {
            a.engine.remove(d.id()).unwrap();
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        }
        let db = tetherless_store::open(a.dir.path(), None).unwrap();
        db.execute_batch(
            "DROP TABLE knows_address; DROP TABLE not_heard; DROP TABLE to_tell;
             DROP TABLE addresses; DROP TABLE signed_addresses;
             DELETE FROM meta WHERE name IN ('told_at', 'old_endpoint');",
        )
        .unwrap();
        drop(db);
        let secret = |p: &Peer| {
            let db = tetherless_store::open(p.dir.path(), None).unwrap();
            let find = "SELECT value FROM meta WHERE name = 'endpoint'";
            db.query_row(find, [], |r| r.get::<_, Vec<u8>>(0)).unwrap()
        };
        let before = secret(&a);
        let a = a.restart();
        let after = secret(&a);
        assert_eq!(after != before, removed);
        let old = a.engine.old_endpoint_secret().unwrap();
        assert_eq!(old.map(Vec::from), removed.then_some(before));
        let a = a.restart();
        assert_eq!(secret(&a), after, "only once");
    }
}

/// Someone may have joined after the copy was made, or learned the address in some way that it does
/// not say, so it counts everyone who was ever removed.
#[test]
fn an_old_copy_does_not_go_back_to_an_address_someone_removed_knows() {
    for joined_later in [false, true] {
        let [mut a, mut b, mut c] = [1, 2, 3].map(Peer::new);
        a.engine.create_community().unwrap();
        admit(&mut a, &mut [&mut b]);
        if !joined_later {
            admit(&mut a, &mut [&mut c]);
            a.engine.remove(c.id()).unwrap();
            sync(&mut [&mut a, &mut b]);
        }
        let copy = tempfile::tempdir().unwrap();
        let copy_to = |from: &TempDir, to: &TempDir| {
            for file in std::fs::read_dir(from.path()).unwrap() {
                let file = file.unwrap();
                if file.file_type().unwrap().is_file() {
                    std::fs::copy(file.path(), to.path().join(file.file_name())).unwrap();
                }
            }
        };
        b = b.restart();
        let known = b.engine.endpoint_secret().unwrap();
        let dir = std::mem::replace(&mut b.dir, tempfile::tempdir().unwrap());
        drop(b);
        copy_to(&dir, &copy);
        b = Peer {
            started: Instant::now(),
            engine: open(&dir),
            dir,
        };
        if joined_later {
            admit(&mut a, &mut [&mut c]);
            sync(&mut [&mut a, &mut b, &mut c]);
            a.engine.remove(c.id()).unwrap();
            sync(&mut [&mut a, &mut b]);
            assert_ne!(b.engine.endpoint_secret().unwrap(), known);
        }
        b.say("used a key");
        give(&b, &mut a);

        let dir = std::mem::replace(&mut b.dir, tempfile::tempdir().unwrap());
        drop(b);
        copy_to(&copy, &dir);
        b = Peer {
            started: Instant::now(),
            engine: open(&dir),
            dir,
        };
        assert_eq!(b.engine.endpoint_secret().unwrap(), known);
        assert!(b.engine.is_old_copy());
        b.engine.take_outbox();
        for _ in 0..3 {
            sync(&mut [&mut a, &mut b]);
            for item in b.engine.rejoin_requests() {
                a.engine.receive(item).unwrap();
            }
            if a.engine.needs_repair().unwrap() {
                a.engine.repair().unwrap();
            }
        }
        assert!(b.engine.is_current());
        assert_ne!(b.engine.endpoint_secret().unwrap(), known);
    }
}

/// Each time shows them that we are online, so there are only a few.
#[test]
fn someone_removed_is_told_a_few_times_at_most() {
    let [mut a, mut b, _c, d] = four();
    a.engine.remove(d.id()).unwrap();
    give(&a, &mut b);
    assert!(a.engine.is_to_be_told(d.id()).unwrap());
    assert!(!b.engine.is_to_be_told(d.id()).unwrap(), "Alice does it");
    assert_eq!(a.engine.next_to_tell().unwrap(), None, "not at once");
    // His PC is off for five days. He sees nothing of that, so it does not count.
    let mut tries = Vec::new();
    for minute in 0..5 * 24 * 60 {
        a.engine.clock_offset = minute * 60;
        if a.engine.next_to_tell().unwrap().is_some() {
            tries.push(minute);
        }
    }
    let waits: BTreeSet<_> = tries.windows(2).map(|t| t[1] - t[0]).collect();
    assert!(waits.iter().all(|w| (4..=9).contains(w)), "{waits:?}");
    assert!(a.engine.is_to_be_told(d.id()).unwrap());

    let mut a = a.restart();
    let mut times = Vec::new();
    for minute in 5 * 24 * 60..7 * 24 * 60 {
        a.engine.clock_offset = minute * 60;
        if let Some(at) = a.engine.next_to_tell().unwrap() {
            assert_eq!((at[0].member, at[0].endpoint), (d.id(), [4; 32]));
            assert_eq!(at.len(), 1);
            a.engine.reached(d.id()).unwrap();
            times.push(minute);
        }
    }
    assert_eq!(times.len(), 20);
    let waits: BTreeSet<_> = times.windows(2).map(|t| t[1] - t[0]).collect();
    assert!(waits.iter().all(|w| (45..=76).contains(w)), "{waits:?}");
    assert!(waits.len() > 3, "random: {waits:?}");
    assert!(!a.engine.is_to_be_told(d.id()).unwrap());

    // Not if they know, are back, or it was two weeks ago.
    for end in 0..3 {
        let [mut a, _b, _c, mut d] = four();
        a.engine.remove(d.id()).unwrap();
        match end {
            0 => a.engine.was_told(d.id()).unwrap(),
            1 => {
                give(&a, &mut d);
                admit(&mut a, &mut [&mut d]);
            }
            _ => a.engine.clock_offset = 14 * DAY + 60,
        }
        a.engine.clock_offset += 3600;
        assert_eq!(a.engine.next_to_tell().unwrap(), None);
        assert!(!a.engine.is_to_be_told(d.id()).unwrap());
    }
}

/// Alice and Bob were never online together while both changed, so each knows only where the other
/// was. Without this they would never meet again.
#[test]
fn members_who_missed_each_others_change_can_still_meet() {
    let [mut a, _b, mut c, d] = four();
    let old = a.engine.endpoint_secret().unwrap();
    a.engine.remove(d.id()).unwrap();
    give(&a, &mut c);
    give_addresses(&mut a, &mut c);
    give_addresses(&mut a, &mut c);
    assert!(a.engine.old_endpoint_secret().unwrap().is_none());
    let back = |a: &mut Peer, minutes: std::ops::Range<u64>| {
        let mut times = Vec::new();
        for minute in minutes {
            a.engine.clock_offset = minute * 60;
            if let Some(secret) = a.engine.time_to_go_back().unwrap() {
                assert_eq!(secret, old);
                times.push(minute);
            }
        }
        times
    };
    let times = back(&mut a, 0..24 * 60);
    assert!((1..=11).contains(&times[0]), "{times:?}");
    assert!((12..=24).contains(&times.len()), "{times:?}");
    let late = 30 * 24 * 60 + 5;
    assert!(back(&mut a, late..late + 300).is_empty(), "not for ever");
    a.engine.clock_offset = 0;

    let [mut a, b, c, d] = four();
    a.engine.remove(d.id()).unwrap();
    assert_eq!(a.engine.time_to_go_back().unwrap(), None);
    for other in [&b, &c] {
        a.engine.knows_our_address(other.id()).unwrap();
    }
    a.engine.clock_offset = 3600;
    assert_eq!(a.engine.time_to_go_back().unwrap(), None, "all have it");
}

/// He moved often, and may have gone back to an old copy of his profile since.
#[test]
fn someone_removed_is_called_at_their_latest_address_each_time() {
    let [mut a, _b, _c, mut d] = four();
    for n in 5..10 {
        d.engine.clock_offset += 60;
        d.engine.set_address([n; 32], RELAY.into()).unwrap();
        give_addresses(&mut d, &mut a);
    }
    a.engine.remove(d.id()).unwrap();
    let mut earlier = BTreeSet::new();
    for minute in 0..120 {
        a.engine.clock_offset = minute * 60;
        if let Some(at) = a.engine.next_to_tell().unwrap() {
            assert_eq!((at.len(), at[0].endpoint), (2, [9; 32]));
            earlier.insert(at[1].endpoint);
        }
    }
    assert_eq!(earlier, [4, 5, 6, 7, 8].map(|n| [n; 32]).into());
}

/// Everyone moved while his app was closed, and whoever removed him never opened theirs again. Any
/// admin can let him back in.
#[test]
fn someone_who_was_never_told_can_use_a_new_invite() {
    let [mut a, _b, _c, mut d] = four();
    d.engine.send("before").unwrap();
    a.engine.remove(d.id()).unwrap();
    assert!(d.engine.is_current(), "he does not know");
    admit(&mut a, &mut [&mut d]);
    assert!(d.engine.is_current() && !d.engine.is_removed());
    assert_eq!(d.engine.log_tip(), a.engine.log_tip());
    assert!(
        d.engine
            .messages()
            .unwrap()
            .iter()
            .any(|m| m.text == "before")
    );
    d.engine.send("back").unwrap();
    give(&d, &mut a);
    assert!(
        a.engine
            .messages()
            .unwrap()
            .iter()
            .any(|m| m.text == "back")
    );

    // One for another group still does not work, and a needless one changes nothing.
    let mut other = Peer::new(9);
    other.engine.create_community().unwrap();
    let invite = other.engine.create_invite().unwrap();
    let refused = d.engine.start_join(&invite);
    assert!(matches!(refused, Err(Error::AlreadyInCommunity)));
    let tip = d.engine.log_tip();
    d.engine
        .start_join(&a.engine.create_invite().unwrap())
        .unwrap();
    let d = d.restart();
    assert!(d.engine.is_current() && d.engine.log_tip() == tip);
}

/// Bob lets Nina in while the owner takes away his admin role. She is not in the group then, though
/// nobody removed her, and she only knows where everyone was before.
#[test]
fn someone_let_in_by_a_demoted_admin_is_told() {
    let [mut a, mut b, mut c, mut d] = four();
    let mut n = Peer::new(5);
    admit(&mut b, &mut [&mut n]);
    give(&n, &mut b);
    a.engine.set_admins(vec![c.id()]).unwrap();
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert!(b.engine.is_current() && !b.engine.is_member(n.id()));
    assert_eq!(calls(&n, &b), Some([2; 32]));
    assert_ne!(endpoint(&b), [2; 32]);
    for other in [&a, &c, &d] {
        assert!(!other.engine.is_to_be_told(n.id()).unwrap());
    }
    assert!(b.engine.is_to_be_told(n.id()).unwrap());
    b.engine.clock_offset = 120;
    let at = b.engine.next_to_tell().unwrap().unwrap();
    assert_eq!((at[0].member, at[0].endpoint), (n.id(), [5; 32]));
    assert!(!n.engine.is_removed());
    give_steps(&b, &mut n);
    assert!(n.engine.is_removed());
}

/// A copy of Bob's profile runs on a second PC. Each picks its own new address after a removal, and
/// each hears of the other's.
#[test]
fn two_copies_of_a_profile_do_not_correct_each_other_for_ever() {
    let [mut a, mut b, _c, d] = four();
    b = b.restart();
    let dir = std::mem::replace(&mut b.dir, tempfile::tempdir().unwrap());
    drop(b);
    let other = tempfile::tempdir().unwrap();
    for file in std::fs::read_dir(dir.path()).unwrap() {
        let file = file.unwrap();
        if file.file_type().unwrap().is_file() {
            std::fs::copy(file.path(), other.path().join(file.file_name())).unwrap();
        }
    }
    let [mut b, mut b2] = [dir, other].map(|dir| Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    });
    for p in [&mut b, &mut b2] {
        p.engine.set_address([2; 32], RELAY.into()).unwrap();
    }
    a.engine.remove(d.id()).unwrap();
    b2.engine.clock_offset = 5;
    for p in [&mut b, &mut b2] {
        give_steps(&a, p);
        assert!(p.engine.is_current());
    }
    let rounds = |a: &mut Peer, b: &mut Peer, b2: &mut Peer| {
        for round in 0..100 {
            let mut said = b.engine.take_outbox();
            said.extend(b2.engine.take_outbox());
            for item in said {
                let _ = a.engine.receive(item);
            }
            let said = a.engine.take_outbox();
            if said.is_empty() {
                return round;
            }
            for item in said {
                let _ = b.engine.receive(item.clone());
                let _ = b2.engine.receive(item);
            }
        }
        panic!("it never ends");
    };
    assert!(rounds(&mut a, &mut b, &mut b2) < 12);
    // Later there may be a good reason again.
    b.engine.clock_offset = 3600;
    b2.engine.clock_offset = 3605;
    give_addresses(&mut a, &mut b);
    assert!(rounds(&mut a, &mut b, &mut b2) < 12);
}

/// An altered app says that it moved, over and over. Everyone would keep and pass on each.
#[test]
fn one_member_cannot_move_without_end() {
    let [mut a, mut b, ..] = four();
    a.engine.take_outbox();
    let mut passed_on = 0;
    let mut move_often = |a: &mut Peer, times: u32| {
        for _ in 0..times {
            b.engine.clock_offset += 1;
            let n = b.engine.clock_offset.to_le_bytes();
            let mut to = [7; 32];
            to[..8].copy_from_slice(&n);
            b.engine.set_address(to, RELAY.into()).unwrap();
            for item in b.engine.take_outbox() {
                if matches!(item, Item::Address(_)) {
                    a.engine.receive(item).unwrap();
                }
            }
            passed_on += a.engine.take_outbox().len();
        }
        passed_on
    };
    assert_eq!(move_often(&mut a, 150), 120);
    a.engine.clock_offset = 3700;
    assert_eq!(move_often(&mut a, 10), 130);
}

/// Passes on what they know of everyone's names, as a connection does.
fn give_names(from: &Peer, to: &mut Peer) {
    let have = to.engine.name_dates().unwrap();
    for item in from.engine.names_missing_from(&have).unwrap() {
        if from.engine.may_send(to.id(), &item) {
            to.engine.receive(item).unwrap();
        }
    }
}

fn chosen(p: &Peer, who: &Peer) -> Option<String> {
    p.engine.chosen_names().unwrap().remove(&who.id())
}

/// Dave hears of Bob's name from Alice, and nobody who is out hears of it.
#[test]
fn names_are_passed_on_by_others() {
    let [mut a, mut b, mut c] = [1, 2, 3].map(Peer::new);
    a.engine.create_community().unwrap();
    // Before he is in a group.
    b.engine.set_my_name(" Ben ").unwrap();
    admit(&mut a, &mut [&mut b]);
    give_names(&b, &mut a);
    assert_eq!(chosen(&a, &b).as_deref(), Some("Ben"));
    assert!(a.engine.take_events().contains(&Event::MembersChanged));
    admit(&mut a, &mut [&mut c]);
    give_names(&a, &mut c);
    assert_eq!(chosen(&c, &b).as_deref(), Some("Ben"), "he was away");

    b.engine.take_outbox();
    b.engine.set_my_name("Bob").unwrap();
    b.engine.set_my_name("Bob").unwrap();
    let sent = b.engine.take_outbox();
    let [item @ Item::Name(_)] = &sent[..] else {
        panic!("{sent:?}")
    };
    a.engine.take_outbox();
    a.engine.receive(item.clone()).unwrap();
    assert_eq!(a.engine.take_outbox(), sent, "passed on once");
    a.engine.receive(item.clone()).unwrap();
    assert!(a.engine.take_outbox().is_empty());
    give_names(&c, &mut a);
    assert_eq!(
        chosen(&a, &b).as_deref(),
        Some("Bob"),
        "the older one is ignored"
    );

    // His old messages keep his name, and he hears of no new ones.
    a.engine.remove(b.id()).unwrap();
    a.engine.set_my_name("Ann").unwrap();
    let have = BTreeMap::new();
    for item in a.engine.names_missing_from(&have).unwrap() {
        assert!(!a.engine.may_send(b.id(), &item));
    }
    assert_eq!(a.engine.name_dates().unwrap().len(), 1);
    assert_eq!(chosen(&a, &b).as_deref(), Some("Bob"));
    for bad in ["", " ", "...", "a\u{202e}b", &"x".repeat(33)] {
        assert!(matches!(a.engine.set_my_name(bad), Err(Error::BadName)));
    }
    assert_eq!(a.engine.my_name().unwrap().as_deref(), Some("Ann"));
}

#[test]
fn nobody_can_make_up_a_name_for_someone_else() {
    let [mut a, b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut c);
    let community = a.engine.community().unwrap();
    let real = Name {
        community,
        text: "Bob".into(),
        since: 5,
        step: a.engine.log_tip().unwrap(),
    };
    let sign = |by: &Peer, change: &dyn Fn(&mut Name)| {
        let mut name = real.clone();
        change(&mut name);
        by.engine.identity().sign_name(name).unwrap()
    };
    let mut altered = sign(&b, &|_| {});
    altered.name.text = "Eve".into();
    let mut later = sign(&b, &|_| {});
    later.name.since += 1;
    for (what, bad) in [
        ("another name", altered),
        ("another date", later),
        ("someone who is out", sign(&d, &|_| {})),
        (
            "another group",
            sign(&b, &|n| n.community = HeaderId([9; 32])),
        ),
        ("turned text", sign(&b, &|n| n.text = "a\u{202e}b".into())),
        ("a long one", sign(&b, &|n| n.text = "x".repeat(33))),
        ("no such step", sign(&b, &|n| n.step = HeaderId([9; 32]))),
        ("no such date", sign(&b, &|n| n.since = u64::MAX)),
    ] {
        c.engine.take_outbox();
        c.engine.receive(Item::Name(bad)).unwrap();
        assert!(c.engine.chosen_names().unwrap().is_empty(), "{what}");
        assert!(c.engine.take_outbox().is_empty(), "{what}");
    }
    c.engine.receive(Item::Name(sign(&b, &|_| {}))).unwrap();
    assert_eq!(chosen(&c, &b).as_deref(), Some("Bob"));
}

/// Bob put back an old copy of his profile, which forgot the name he chose since. Later he leaves for
/// another group, and is still called that.
#[test]
fn a_name_outlives_an_old_copy_and_the_group() {
    let [mut a, mut b, ..] = four();
    b.engine.set_my_name("Old").unwrap();
    let old = b.engine.names_missing_from(&BTreeMap::new()).unwrap();
    b.engine.clock_offset = 400 * DAY;
    b.engine.set_my_name("New").unwrap();
    give_names(&b, &mut a);
    let before = (b.engine.my_name().unwrap(), b.engine.name_dates().unwrap());
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    db.execute_batch("DELETE FROM meta WHERE name = 'my_name'; DELETE FROM signed_names;")
        .unwrap();
    drop(db);
    b.engine.receive(old[0].clone()).unwrap();
    assert_eq!(b.engine.my_name().unwrap().as_deref(), Some("Old"));
    give_names(&a, &mut b);
    assert_eq!(
        (b.engine.my_name().unwrap(), b.engine.name_dates().unwrap()),
        before
    );
    // Although his clock is right again.
    b.engine.clock_offset = 0;
    b.engine.set_my_name("Newer").unwrap();
    give_names(&b, &mut a);
    assert_eq!(chosen(&a, &b).as_deref(), Some("Newer"));

    a.engine.remove(b.id()).unwrap();
    give_steps(&a, &mut b);
    b.engine.delete_group().unwrap();
    assert!(b.engine.chosen_names().unwrap().is_empty());
    let mut other = Peer::new(9);
    other.engine.create_community().unwrap();
    admit(&mut other, &mut [&mut b]);
    give_names(&b, &mut other);
    assert_eq!(chosen(&other, &b).as_deref(), Some("Newer"));
}

/// Everyone keeps and passes on each.
#[test]
fn one_member_cannot_change_their_name_without_end() {
    let [mut a, mut b, ..] = four();
    let mut rename = |a: &mut Peer, times: u32| {
        for n in 0..times {
            b.engine.set_my_name(&format!("Bob {n}")).unwrap();
            give_names(&b, a);
        }
        chosen(a, &b).unwrap()
    };
    assert_eq!(rename(&mut a, 40), "Bob 29");
    a.engine.clock_offset = 3700;
    assert_eq!(rename(&mut a, 1), "Bob 0");
}

/// Carol does not know yet that Dave is out, and would pass it on to him.
#[test]
fn a_name_waits_until_it_is_known_who_was_removed() {
    let [mut a, mut b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut b);
    b.engine.set_my_name("Secret").unwrap();
    c.engine.take_outbox();
    give_names(&b, &mut c);
    assert_eq!(chosen(&c, &b), None);
    assert!(c.engine.take_outbox().is_empty());
    give_steps(&b, &mut c);
    give_names(&b, &mut c);
    assert_eq!(chosen(&c, &b).as_deref(), Some("Secret"));
}

/// Bob chose it on a version of the group that lost, which the others never use.
#[test]
fn a_name_from_a_version_that_lost_is_signed_again() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.remove(d.id()).unwrap();
    b.engine.set_my_name("Ben").unwrap();
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    give_names(&b, &mut a);
    assert_eq!(chosen(&a, &b), None);
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert!(b.engine.is_current());
    give_names(&b, &mut a);
    assert_eq!(chosen(&a, &b).as_deref(), Some("Ben"));
}

/// A picture of one shade, as `picture::make` returns it.
fn drawn(shade: u8) -> Vec<u8> {
    let dots = image::RgbImage::from_pixel(300, 300, image::Rgb([shade; 3]));
    let mut file = std::io::Cursor::new(Vec::new());
    dots.write_to(&mut file, image::ImageFormat::Png).unwrap();
    let whole = picture::Part {
        x: 0,
        y: 0,
        side: 300,
    };
    picture::make(&picture::open(file.get_ref()).unwrap(), whole).unwrap()
}

/// Passes on what they know of everyone's pictures, as a connection does.
fn give_pictures(from: &Peer, to: &mut Peer) {
    let have = to.engine.picture_dates().unwrap();
    for member in from.engine.pictures_missing_from(&have).unwrap() {
        let item = from.engine.signed_picture(member).unwrap().unwrap();
        if from.engine.may_send(to.id(), &item) {
            to.engine.receive(item).unwrap();
        }
    }
}

fn seen(p: &Peer, who: &Peer) -> Option<Vec<u8>> {
    let image = p.engine.picture(who.id()).unwrap();
    let listed = p.engine.pictured().unwrap().contains_key(&who.id());
    assert_eq!(image.is_some(), listed);
    image
}

/// Carol hears of Bob's picture from Alice, also that he took it away. Nobody who is out does.
#[test]
fn pictures_are_passed_on_by_others() {
    let [mut a, mut b, mut c] = [1, 2, 3].map(Peer::new);
    let (dark, light) = (drawn(0), drawn(200));
    a.engine.create_community().unwrap();
    // Before he is in a group.
    b.engine.set_my_picture(Some(dark.clone())).unwrap();
    admit(&mut a, &mut [&mut b]);
    give_pictures(&b, &mut a);
    assert_eq!(seen(&a, &b).as_ref(), Some(&dark));
    assert!(a.engine.take_events().contains(&Event::MembersChanged));
    admit(&mut a, &mut [&mut c]);
    give_pictures(&a, &mut c);
    assert_eq!(seen(&c, &b).as_ref(), Some(&dark), "he was away");

    b.engine.take_outbox();
    b.engine.take_events();
    b.engine.set_my_picture(Some(light.clone())).unwrap();
    assert!(b.engine.take_events().contains(&Event::MembersChanged));
    b.engine.set_my_picture(Some(light.clone())).unwrap();
    let sent = b.engine.take_outbox();
    let [item @ Item::Picture(_)] = &sent[..] else {
        panic!("{} items", sent.len())
    };
    a.engine.take_outbox();
    a.engine.receive(item.clone()).unwrap();
    assert!(a.engine.take_outbox() == sent, "passed on once");
    a.engine.receive(item.clone()).unwrap();
    assert!(a.engine.take_outbox().is_empty());
    give_pictures(&c, &mut a);
    assert_eq!(
        seen(&a, &b).as_ref(),
        Some(&light),
        "the older one is ignored"
    );

    b.engine.set_my_picture(None).unwrap();
    assert_eq!(b.engine.my_picture().unwrap(), None);
    give_pictures(&b, &mut a);
    give_pictures(&a, &mut c);
    assert_eq!((seen(&a, &b), seen(&c, &b)), (None, None));
    b.engine.set_my_picture(Some(dark.clone())).unwrap();
    give_pictures(&b, &mut a);

    // His old messages keep his picture, and he hears of no new ones.
    a.engine.remove(b.id()).unwrap();
    a.engine.set_my_picture(Some(light)).unwrap();
    let item = a.engine.signed_picture(a.id()).unwrap().unwrap();
    assert!(!a.engine.may_send(b.id(), &item));
    assert_eq!(a.engine.picture_dates().unwrap().len(), 1);
    assert_eq!(seen(&a, &b).as_ref(), Some(&dark));
    for bad in [Vec::new(), b"GIF89a".to_vec(), vec![0; 70_000]] {
        let refused = a.engine.set_my_picture(Some(bad));
        assert!(matches!(refused, Err(Error::BadPicture)));
    }
}

#[test]
fn nobody_can_send_a_wrong_picture_or_one_for_someone_else() {
    let [mut a, b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut c);
    let real = Picture {
        community: a.engine.community().unwrap(),
        image: drawn(0),
        since: 5,
        step: a.engine.log_tip().unwrap(),
    };
    let sign = |by: &Peer, change: &dyn Fn(&mut Picture)| {
        let mut picture = real.clone();
        change(&mut picture);
        by.engine.identity().sign_picture(picture).unwrap()
    };
    let mut altered = sign(&b, &|_| {});
    altered.picture.image = drawn(200);
    let mut removed = sign(&b, &|_| {});
    removed.picture.image.clear();
    let mut later = sign(&b, &|_| {});
    later.picture.since += 1;
    for (what, bad) in [
        ("another picture", altered),
        ("no picture", removed),
        ("another date", later),
        ("someone who is out", sign(&d, &|_| {})),
        (
            "another group",
            sign(&b, &|p| p.community = HeaderId([9; 32])),
        ),
        ("not a picture", sign(&b, &|p| p.image = b"hello".to_vec())),
        ("half of one", sign(&b, &|p| p.image.truncate(300))),
        ("a large one", sign(&b, &|p| p.image.resize(65_537, 0))),
        ("no such step", sign(&b, &|p| p.step = HeaderId([9; 32]))),
        ("no such date", sign(&b, &|p| p.since = u64::MAX)),
    ] {
        c.engine.take_outbox();
        c.engine.receive(Item::Picture(bad)).unwrap();
        assert!(c.engine.picture_dates().unwrap().is_empty(), "{what}");
        assert!(c.engine.take_outbox().is_empty(), "{what}");
    }
    let good = sign(&b, &|_| {});
    c.engine.receive(Item::Picture(good)).unwrap();
    assert_eq!(seen(&c, &b), Some(real.image));
}

/// Everyone keeps and passes on each, and they are large.
#[test]
fn one_member_cannot_change_their_picture_without_end() {
    let [mut a, mut b, ..] = four();
    let shades = [drawn(0), drawn(200)];
    let mut change = |a: &mut Peer, times: usize| {
        a.engine.take_outbox();
        for n in 0..times {
            b.engine
                .set_my_picture(Some(shades[n % 2].clone()))
                .unwrap();
            give_pictures(&b, a);
        }
        a.engine.take_outbox().len()
    };
    assert_eq!(change(&mut a, 15), 10);
    // His last one is not lost, also if they stay connected.
    b.engine.set_my_picture(None).unwrap();
    give_pictures(&b, &mut a);
    a.engine.take_ask_again();
    a.engine.clock_offset = 3000;
    a.engine.catch_up().unwrap();
    assert!(seen(&a, &b).is_some() && !a.engine.take_ask_again());
    a.engine.clock_offset = 3700;
    a.engine.catch_up().unwrap();
    assert!(a.engine.take_ask_again());
    give_pictures(&b, &mut a);
    assert_eq!(seen(&a, &b), None);
    a.engine.catch_up().unwrap();
    assert!(!a.engine.take_ask_again(), "only once");
}

/// Bob keeps his own for his next group.
#[test]
fn someone_who_leaves_gets_no_more_pictures() {
    let [mut a, mut b, ..] = four();
    for (p, shade) in [(&mut a, 0), (&mut b, 200)] {
        p.engine.set_my_picture(Some(drawn(shade))).unwrap();
    }
    give_pictures(&a, &mut b);
    give_pictures(&b, &mut a);
    let theirs = a.engine.signed_picture(a.id()).unwrap().unwrap();
    assert!(a.engine.may_send(b.id(), &theirs));

    b.engine.leave(false).unwrap();
    assert!(b.engine.pictured().unwrap().is_empty());
    b.engine.receive(theirs.clone()).unwrap();
    assert!(b.engine.pictured().unwrap().is_empty());
    assert_eq!(b.engine.my_picture().unwrap(), Some(drawn(200)));
    for item in b.engine.take_outbox() {
        assert!(!matches!(item, Item::Picture(_)) || !b.engine.may_send(a.id(), &item));
        if matches!(item, Item::Leave(_)) {
            a.engine.receive(item).unwrap();
        }
    }
    assert!(!a.engine.may_send(b.id(), &theirs));
    assert!(seen(&a, &b).is_some(), "his old messages still show it");
}

/// Carol does not know yet that Dave is out, and would pass it on to him.
#[test]
fn a_picture_waits_until_it_is_known_who_was_removed() {
    let [mut a, mut b, mut c, d] = four();
    a.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut b);
    b.engine.set_my_picture(Some(drawn(0))).unwrap();
    give_pictures(&b, &mut c);
    assert_eq!(seen(&c, &b), None);
    give_steps(&b, &mut c);
    give_pictures(&b, &mut c);
    assert!(seen(&c, &b).is_some());
}

/// Bob chose it on a version of the group that lost, which the others never use.
#[test]
fn a_picture_from_a_version_that_lost_is_signed_again() {
    let [mut a, mut b, mut c, mut d] = four();
    b.engine.remove(d.id()).unwrap();
    b.engine.set_my_picture(Some(drawn(0))).unwrap();
    give_steps(&b, &mut c);
    give_pictures(&b, &mut c);
    assert!(seen(&c, &b).is_some());
    a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
    give_pictures(&b, &mut a);
    assert_eq!(seen(&a, &b), None);
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert!(b.engine.is_current());
    // Carol had the first one already, and has to take the new one to pass it on.
    give_pictures(&b, &mut c);
    give_pictures(&c, &mut a);
    assert!(seen(&a, &b).is_some());
}

/// Everything that a clock could delete: a message nobody has, a deleted channel, and old keys.
fn with_things_to_lose() -> ([Peer; 4], ChannelId, Item) {
    let [mut a, mut b, mut c, mut d] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    a.engine.send_to(plans, "in plans", Instant::now()).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let late = b.write("late");
    a.engine.delete_channel(plans).unwrap();
    sync(&mut [&mut a, &mut c, &mut d]);
    a.say("nobody has this");
    a.engine.expire().unwrap();
    ([a, b, c, d], plans, late)
}

/// What is left of that: the message to pass on, the channel, and whether the old keys still work.
fn what_is_left(a: &mut Peer, d: &mut Peer, plans: ChannelId, late: Item) -> [bool; 3] {
    a.engine.receive(late).unwrap();
    let read = a.texts().contains(&"late".into());
    give(a, d);
    [
        d.texts().contains(&"nobody has this".into()),
        !a.engine.messages_in(plans).unwrap().is_empty(),
        read,
    ]
}

/// The app runs for that long. In steps of half a day, for the same reason as `ALMOST_A_DAY`.
fn days_pass(p: &mut Peer, days: u64) {
    for _ in 0..2 * days {
        p.engine.clock_offset += DAY / 2;
        tidy(p);
    }
}

fn tidy(p: &mut Peer) {
    p.engine.expire().unwrap();
    p.engine.delete_when_due(true).unwrap();
}

/// Someone sets the wrong month, or a bad time server does.
#[test]
fn a_clock_that_jumps_ahead_deletes_nothing() {
    for (deny, restarts) in [(false, false), (false, true), (true, false), (true, true)] {
        let ([mut a, _b, c, mut d], plans, late) = with_things_to_lose();
        // If others say that it is wrong, it has a week to be put right. Otherwise a day.
        let hours = if deny { [0, 30, 6 * 24] } else { [0, 1, 23] };
        for hours in hours {
            a.engine.clock_offset = 21 * DAY + hours * 60 * 60;
            if deny {
                let right = a.engine.now() - a.engine.clock_offset;
                let wrong = a.engine.now();
                // Half of them are not enough.
                assert!(!a.engine.compare_clocks(&[right, wrong]).unwrap());
            }
            tidy(&mut a);
            // A change to the group deletes old keys as well.
            let admins = vec![c.id()];
            let admins = if hours == 0 { vec![] } else { admins };
            a.engine.set_admins(admins).unwrap();
            if restarts {
                a = a.restart();
            }
        }
        a.engine.clock_offset = 2 * 60 * 60;
        tidy(&mut a);
        assert_eq!(what_is_left(&mut a, &mut d, plans, late), [true; 3]);
    }
}

/// The app was closed for weeks, so the clock is right.
#[test]
fn what_is_old_goes_once_the_clock_is_believed() {
    for (agree, more) in [(true, 0), (false, 2), (false, 6)] {
        let ([mut a, _b, _c, mut d], plans, late) = with_things_to_lose();
        a.engine.clock_offset = 21 * DAY;
        tidy(&mut a);
        assert_eq!(a.engine.messages_in(plans).unwrap().len(), 1);
        let now = a.engine.now();
        if agree {
            // One of them has the wrong time.
            assert!(a.engine.compare_clocks(&[now + 60, now - 60, 5]).unwrap());
            assert!(!a.engine.compare_clocks(&[now]).unwrap(), "only once");
        } else if more > 2 {
            a.engine.compare_clocks(&[now - 21 * DAY]).unwrap();
        }
        days_pass(&mut a, more - u64::from(more > 0));
        if more > 0 {
            assert_eq!(a.engine.messages_in(plans).unwrap().len(), 1);
            days_pass(&mut a, 1);
        }
        tidy(&mut a);
        assert_eq!(what_is_left(&mut a, &mut d, plans, late), [false; 3]);
    }
}

/// How the app is used: each start, then whatever it does once it has been online for 10 minutes. It may
/// be closed before the next hourly cleaning.
fn open_briefly(mut p: Peer, days: u64, theirs: impl Fn(u64) -> Vec<u64>) -> Peer {
    let clock = p.engine.clock_offset;
    p = p.restart();
    p.engine.listening = false;
    p.engine.clock_offset = clock + days * DAY;
    tidy(&mut p);
    let clocks = theirs(p.engine.now());
    assert!(!p.engine.compare_clocks(&clocks).unwrap() || !clocks.is_empty());
    p.engine.listening = true;
    if p.engine.compare_clocks(&clocks).unwrap() {
        tidy(&mut p);
    }
    if clocks.is_empty() {
        p.engine.heard_nothing().unwrap();
    }
    p
}

/// Nobody is there to say what time it is, and for someone who was removed nobody ever will be.
#[test]
fn someone_who_opens_the_app_briefly_or_seldom_still_has_old_things_deleted() {
    for days in [1, 2, 3, 7] {
        let ([mut a, ..], plans, _) = with_things_to_lose();
        let mut d = one_removed().into_iter().next_back().unwrap();
        tidy(&mut d);
        let mut told = None;
        let times = 15 / days + 4;
        for time in 1..=times {
            a = open_briefly(a, days, |_| vec![]);
            d = open_briefly(d, days, |_| vec![]);
            if told.is_none() && a.engine.heard_nobody().unwrap() {
                told = Some(time * days);
            }
        }
        assert!(a.engine.messages_in(plans).unwrap().is_empty(), "{days}");
        assert!(is_empty(&d), "{days}");
        // A week by a clock that is believed, which takes every third time. Once a day, that is each
        // time, unless it is a second too far ahead for that.
        let week = match days {
            1 => 7..=9,
            _ => {
                let day = 7u64.next_multiple_of(3 * days);
                day..=day
            }
        };
        assert!(week.contains(&told.unwrap()), "{days}: {told:?}");
    }
}

/// The clock was a year ahead, and is right now. All friends agree, whenever the app is open.
#[test]
fn a_clock_that_was_put_right_is_believed_by_someone_who_opens_the_app_seldom() {
    for days in [1, 2, 7] {
        let ([mut a, ..], plans, _) = with_things_to_lose();
        a.engine.clock_offset = 365 * DAY;
        let now = a.engine.now();
        a.engine.compare_clocks(&[now]).unwrap();
        a.engine.expire().unwrap();
        a.engine.restore_channel(plans).unwrap();
        a.engine.delete_channel(plans).unwrap();
        a.engine.clock_offset = 0;
        for _ in 0..(8 / days + 4) {
            a = open_briefly(a, days, |now| vec![now; 3]);
        }
        assert!(a.engine.messages_in(plans).unwrap().is_empty(), "{days}");
    }
}

/// Or a clock that is put right in two steps, or wrong twice, would count as having been right for weeks.
#[test]
fn a_clock_that_jumps_again_has_to_wait_again() {
    let ([mut a, _b, _c, mut d], plans, late) = with_things_to_lose();
    for days in [2, 23, 60] {
        a.engine.clock_offset = days * DAY;
        let right = a.engine.now() - a.engine.clock_offset;
        assert!(!a.engine.compare_clocks(&[right; 3]).unwrap());
        tidy(&mut a);
        a.engine.clock_offset += 60 * 60;
        tidy(&mut a);
    }
    a.engine.clock_offset = 2 * 60 * 60;
    tidy(&mut a);
    assert_eq!(what_is_left(&mut a, &mut d, plans, late), [true; 3]);
}

/// From one wrong time to another that is still far ahead. That is no sign of being right now.
#[test]
fn a_clock_that_goes_back_but_is_still_ahead_has_to_wait_as_long() {
    for disputed in [false, true] {
        let ([mut a, _b, _c, mut d], plans, late) = with_things_to_lose();
        a.engine.clock_offset = 400 * DAY;
        if disputed {
            let right = a.engine.now() - a.engine.clock_offset;
            assert!(!a.engine.compare_clocks(&[right; 3]).unwrap());
        }
        a.say("from the future");
        a.engine.clock_offset = 390 * DAY;
        for _ in 0..if disputed { 6 } else { 2 } {
            tidy(&mut a);
            a.engine.clock_offset += DAY;
        }
        let left = a.engine.messages_in(plans).unwrap().len();
        assert!(left > 0, "{disputed}");
        if !disputed {
            a.engine.clock_offset = 0;
            assert_eq!(what_is_left(&mut a, &mut d, plans, late), [true; 3]);
        }
    }
}

/// It was open for a minute yesterday, and has just started. Nobody had the time to say that the
/// clock is wrong.
#[test]
fn a_clock_is_not_believed_before_anyone_could_say_that_it_is_wrong() {
    let ([mut a, _b, _c, mut d], plans, late) = with_things_to_lose();
    for hours in [0, 25, 50] {
        a = a.restart();
        a.engine.listening = false;
        a.engine.clock_offset = 21 * DAY + hours * 60 * 60;
        tidy(&mut a);
    }
    a.engine.clock_offset = 2 * 60 * 60;
    tidy(&mut a);
    assert_eq!(what_is_left(&mut a, &mut d, plans, late), [true; 3]);
}

/// The clock was years behind when she removed Dave.
#[test]
fn someone_removed_while_the_clock_was_behind_is_told() {
    let [mut a, _b, _c, d] = four();
    a.engine.clock_offset = 400 * DAY;
    tidy(&mut a);
    a.engine.clock_offset = 0;
    a.engine.remove(d.id()).unwrap();
    a.engine.clock_offset = 400 * DAY;
    a.engine.next_to_tell().unwrap();
    assert!(a.engine.is_to_be_told(d.id()).unwrap());
}

#[test]
fn a_clock_that_jumps_ahead_keeps_a_removed_persons_chat() {
    let [_a, _b, _c, mut d] = one_removed();
    tidy(&mut d);
    d.engine.clock_offset = 60 * DAY;
    tidy(&mut d);
    assert_eq!(d.texts(), ["before"]);
    d.engine.clock_offset = DAY;
    tidy(&mut d);
    d.engine.clock_offset = 8 * DAY;
    let now = d.engine.now();
    d.engine.compare_clocks(&[now]).unwrap();
    tidy(&mut d);
    assert!(is_empty(&d));
}

/// Or they would never be told.
#[test]
fn a_clock_that_jumps_ahead_does_not_forget_whom_to_tell() {
    let [mut a, _b, _c, d] = four();
    tidy(&mut a);
    a.engine.remove(d.id()).unwrap();
    a.engine.clock_offset = 40 * DAY;
    tidy(&mut a);
    a.engine.next_to_tell().unwrap();
    assert!(a.engine.is_to_be_told(d.id()).unwrap());
    // Removed while it is ahead, and then it is put right.
    let [mut a, _b, _c, d] = four();
    tidy(&mut a);
    a.engine.clock_offset = 40 * DAY;
    a.engine.remove(d.id()).unwrap();
    a.engine.clock_offset = 0;
    assert!(a.engine.next_to_tell().unwrap().is_some(), "not in weeks");
}

/// With the clock years behind for days, everything would be dated anew, and then be far too old once
/// it is right.
#[test]
fn a_clock_that_others_say_is_behind_changes_no_dates() {
    let [mut a, _b, _c, mut d] = four();
    a.engine.clock_offset = 400 * DAY;
    tidy(&mut a);
    a.say("nobody has this");
    for days in 0..6 {
        a.engine.clock_offset = days * DAY;
        tidy(&mut a);
        let right = a.engine.now() + 400 * DAY;
        assert!(!a.engine.compare_clocks(&[right]).unwrap());
    }
    a.engine.clock_offset = 405 * DAY;
    tidy(&mut a);
    let now = a.engine.now();
    assert!(a.engine.compare_clocks(&[now]).unwrap());
    tidy(&mut a);
    give(&a, &mut d);
    assert_eq!(d.texts(), ["nobody has this"]);
}

/// Three quiet days are usual, for example while friends are on holiday. A week has to be a real one.
#[test]
fn a_clock_that_jumps_does_not_say_that_someone_was_removed() {
    let [mut a, ..] = four();
    a.engine.heard_someone().unwrap();
    for _ in 0..3 {
        a.engine.clock_offset += DAY;
        tidy(&mut a);
        a.engine.heard_nothing().unwrap();
    }
    a.engine.clock_offset += 365 * DAY;
    a.engine.compare_clocks(&[]).unwrap();
    assert!(!a.engine.heard_nobody().unwrap());
}

/// Dave was removed, and whoever did it never reached him.
#[test]
fn someone_who_hears_nobody_for_a_week_is_told_why_that_may_be() {
    let [mut a, _b, _c, mut d] = four();
    d.engine.expire().unwrap();
    let alone_for = |p: &mut Peer, days: u64| {
        for _ in 0..days {
            days_pass(p, 1);
            p.engine.heard_nothing().unwrap();
        }
        p.engine.heard_nobody().unwrap()
    };
    assert!(!alone_for(&mut d, 6));
    assert!(alone_for(&mut d, 2));
    let mut d = d.restart();
    d.engine.clock_offset = 8 * DAY;
    d.engine.expire().unwrap();
    assert!(d.engine.heard_nobody().unwrap());
    d.engine.heard_someone().unwrap();
    assert!(!d.engine.heard_nobody().unwrap());
    // The app was closed during a holiday, or the clock jumped.
    for days in [20, 50] {
        d.engine.clock_offset = days * DAY;
        d.engine.expire().unwrap();
        d.engine.heard_nothing().unwrap();
        assert!(!d.engine.heard_nobody().unwrap());
    }
    // Someone was there while it was ahead, and then it was put right.
    d.engine.heard_someone().unwrap();
    d.engine.clock_offset = 8 * DAY;
    assert!(alone_for(&mut d, 9));
    // Someone was there while it was far behind. That is not a year ago.
    let quiet = d.engine.clock_offset;
    d.engine.expire().unwrap();
    d.engine.clock_offset = 0;
    d.engine.heard_someone().unwrap();
    d.engine.clock_offset = quiet;
    assert!(!alone_for(&mut d, 4));
    assert!(alone_for(&mut d, 4));
    // Once they know that they are out, that says it all.
    a.engine.remove(d.id()).unwrap();
    give_steps(&a, &mut d);
    assert!(d.engine.is_removed() && !d.engine.heard_nobody().unwrap());
    // Nobody else is in this group.
    let mut alone = Peer::new(9);
    alone.engine.create_community().unwrap();
    alone.engine.expire().unwrap();
    assert!(!alone_for(&mut alone, 20));
}

fn said_in(p: &Peer, channel: ChannelId) -> Vec<(i64, String)> {
    let all = p.engine.messages_in(channel).unwrap().into_iter();
    all.map(|m| (m.number, m.text)).collect()
}

fn words_in(p: &Peer, channel: ChannelId) -> Vec<String> {
    said_in(p, channel).into_iter().map(|(_, t)| t).collect()
}

/// Bob makes a channel at the moment that Alice demotes him. Carol follows him for a while, so both
/// write in it.
#[test]
fn what_was_written_in_a_lost_channel_is_shown_in_the_first_one() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    c.say("earlier");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    let plans = b.engine.make_channel("plans").unwrap();
    b.engine.send_to(plans, "one", Instant::now()).unwrap();
    give(&b, &mut c);
    c.engine.send_to(plans, "two", Instant::now()).unwrap();
    give(&c, &mut b);
    b.engine.send_to(plans, "three", Instant::now()).unwrap();
    give(&b, &mut c);
    let numbers: Vec<i64> = said_in(&c, plans).iter().map(|(n, _)| *n).collect();
    a.engine.set_admins(vec![]).unwrap();
    a.say("meanwhile");
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    for _ in 0..3 {
        for p in [&mut a, &mut b, &mut c, &mut d] {
            p.wait(60 * 60);
            p.engine.catch_up().unwrap();
            if p.engine.needs_repair().unwrap() {
                p.engine.repair().unwrap();
            }
        }
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    }
    assert_together(&[&a, &b, &c, &d]);
    let all = words_in(&a, GENERAL);
    let mine: Vec<_> = all
        .iter()
        .filter(|t| ["one", "two", "three"].contains(&t.as_str()))
        .collect();
    assert_eq!(mine, ["one", "two", "three"], "in order");
    assert_eq!(all.len(), 5);
    for p in [&a, &b, &c, &d] {
        assert_eq!(words_in(p, GENERAL), all);
        assert_eq!(words_in(p, plans), [""; 0]);
    }
    let same = said_in(&c, GENERAL);
    assert!(numbers.iter().all(|n| same.iter().any(|(m, _)| m == n)));
    // Carol had not read what Bob wrote, and is told.
    let late = c.engine.unseen_late(GENERAL).unwrap().unwrap();
    assert!(late.count >= 2, "{late:?}");

    // Weeks later, they are still there.
    for p in [&mut a, &mut b, &mut c, &mut d] {
        for _ in 0..30 {
            p.wait(DAY / 2);
            p.engine.delete_when_due(true).unwrap();
        }
        assert_eq!(words_in(p, GENERAL), all);
    }
    // An answer in the first channel finds them.
    let (one, _) = said_in(&a, GENERAL)
        .into_iter()
        .find(|m| m.1 == "one")
        .unwrap();
    a.engine
        .answer(GENERAL, "yes", Some(one), Instant::now())
        .unwrap();
}

/// Carol had read "one" when it moved, and Bob's answer to her comes only after that.
#[test]
fn what_moves_is_new_only_if_it_was_and_still_says_whom_it_answers() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    let plans = b.engine.make_channel("plans").unwrap();
    b.engine.send_to(plans, "one", Instant::now()).unwrap();
    give(&b, &mut c);
    let (last, _) = said_in(&c, plans)[0];
    c.engine.read_up_to(plans, last).unwrap();
    c.engine.send_to(plans, "two", Instant::now()).unwrap();
    give(&c, &mut b);
    let (two, _) = said_in(&b, plans).pop().unwrap();
    b.engine
        .answer(plans, "three", Some(two), Instant::now())
        .unwrap();
    a.engine.set_admins(vec![]).unwrap();
    give_steps(&a, &mut c);
    assert_eq!(words_in(&c, GENERAL), ["one", "two"]);
    assert!(c.engine.news(GENERAL, None).unwrap().is_none());
    assert!(c.engine.unseen_late(GENERAL).unwrap().is_none());
    for _ in 0..3 {
        heal(&mut [&mut a, &mut b, &mut c, &mut d], 4000);
    }
    let all = c.engine.messages_in(GENERAL).unwrap();
    let three = all.iter().find(|m| m.text == "three").unwrap();
    assert_eq!(three.for_me, Some(ForMe::Answers));
}

/// A step that Bob signed on top of an old one, with an encrypted half of about this size.
fn old_dated(by: &Peer, old: HeaderId, changes: Vec<Change>, size: usize) -> Item {
    // That many bytes, and no welcome.
    let payload = postcard::to_allocvec(&(vec![0u8; size], 0u8)).unwrap();
    let header = Header::child(old, by.id(), changes, Payload::hash(&payload));
    Item::Step {
        signed: by.engine.identity().sign_header(header).unwrap().encode(),
        payload: Some(payload),
    }
}

fn bytes_of(items: &[Item]) -> usize {
    let size = |i: &Item| match i {
        Item::Step { signed, payload } => signed.len() + payload.as_ref().map_or(0, Vec::len),
        _ => 0,
    };
    items.iter().map(size).sum()
}

/// A removed admin sends each person other old-dated steps. Those must not fill anyone's disk, nor go
/// back and forth each time two people compare what they have.
#[test]
fn old_steps_of_a_removed_admin_are_small_and_not_sent_again_and_again() {
    let [mut a, b, mut c, _d] = four();
    let old = a.engine.log_tip().unwrap();
    a.engine.remove(b.id()).unwrap();
    give_steps(&a, &mut c);
    for p in [&mut a, &mut c] {
        for n in 0..40 {
            // Another size makes another step.
            let size = 1000 + n + p.id().0[0] as usize * 50;
            let item = old_dated(&b, old, vec![], size);
            p.engine.receive(item.clone()).unwrap();
            // Nor if the other half comes later.
            p.engine.receive(item).unwrap();
        }
        let kept = p.engine.steps_missing_from(&BTreeSet::from([old])).unwrap();
        let half = |i: &&Item| {
            matches!(i, Item::Step { signed, payload: Some(_) }
            if SignedHeader::decode(signed).unwrap().header.author == b.id())
        };
        assert_eq!(kept.iter().filter(half).count(), 0);
    }
    for round in 0..3 {
        let sent = bytes_of(&give(&a, &mut c)) + bytes_of(&give(&c, &mut a));
        assert!(round == 0 || sent == 0, "{round}: {sent}");
    }
    let (a, c) = (a.restart(), c.restart());
    assert!(a.engine.is_current() && c.engine.is_current());
}

/// The owner removed Bob, and on another version built on his work, as after putting back an old copy
/// of their profile. If that version wins, the other half of his step is needed after all.
#[test]
fn the_other_half_is_asked_for_once_it_is_needed() {
    let [mut a, b, mut c, _d] = four();
    let old = a.engine.log_tip().unwrap();
    a.engine.remove(b.id()).unwrap();
    give_steps(&a, &mut c);
    let removed = c.engine.log_tip().unwrap();
    // Between two versions by the same person, the one with the lower ID wins.
    // Usually a few tries are enough, but now and then the other ID is very low.
    let by_bob = (0..10_000).map(|n| old_dated(&b, old, vec![], 1000 + n));
    let id_of = |i: &Item| match i {
        Item::Step { signed, .. } => SignedHeader::decode(signed).unwrap().header.id(),
        _ => unreachable!(),
    };
    let by_bob = by_bob.into_iter().find(|i| id_of(i) < removed).unwrap();
    c.engine.receive(by_bob.clone()).unwrap();
    assert_eq!(c.engine.log_tip(), Some(removed));
    assert!(c.engine.step_ids().unwrap().contains(&id_of(&by_bob)));
    c.engine.take_ask_again();

    let on_top = old_dated(&a, id_of(&by_bob), vec![], 10);
    c.engine.receive(on_top.clone()).unwrap();
    assert_eq!(c.engine.log_tip(), Some(id_of(&on_top)));
    assert!(c.engine.take_ask_again());
    assert!(!c.engine.step_ids().unwrap().contains(&id_of(&by_bob)));
    c.engine.receive(by_bob.clone()).unwrap();
    assert!(c.engine.step_ids().unwrap().contains(&id_of(&by_bob)));
}

/// Carol hears late that a lost channel had been deleted. Its messages go back into hiding, and have to
/// be deleted in time although nothing else changes in the group.
#[test]
fn what_is_hidden_late_is_deleted_too() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    let plans = b.engine.make_channel("plans").unwrap();
    let made = b.engine.log_tip().unwrap();
    b.engine.send_to(plans, "secret", Instant::now()).unwrap();
    a.engine.set_admins(vec![]).unwrap();
    give_steps(&a, &mut c);
    for _ in 0..3 {
        heal(&mut [&mut a, &mut b, &mut c, &mut d], 4000);
    }
    let tip = c.engine.log_tip();
    assert_eq!(c.texts(), ["secret"]);
    let delete = old_dated(&b, made, vec![Change::DeleteChannel(plans)], 10);
    c.engine.receive(delete).unwrap();
    assert_eq!((c.engine.log_tip(), c.texts()), (tip, vec![]));
    assert!(c.engine.has_something_to_delete());
    for _ in 0..16 {
        c.engine.clock_offset += DAY;
        tidy(&mut c);
    }
    assert!(c.engine.messages_in(plans).unwrap().is_empty());
}

/// Bob signs an old-dated step that adds Dave, who has been there since.
#[test]
fn a_demoted_admin_cannot_hide_who_invited_someone() {
    let [mut a, mut b] = [1, 2].map(Peer::new);
    a.engine.create_community().unwrap();
    admit(&mut a, &mut [&mut b]);
    a.engine.set_admins(vec![b.id()]).unwrap();
    give_steps(&a, &mut b);
    let old = a.engine.log_tip().unwrap();
    let mut d = Peer::new(4);
    admit(&mut a, &mut [&mut d]);
    a.engine.set_admins(vec![]).unwrap();
    let item = old_dated(&b, old, vec![Change::Add(d.id())], 10);
    let had = a.engine.step_ids().unwrap().len();
    a.engine.receive(item).unwrap();
    assert_eq!(a.engine.step_ids().unwrap().len(), had + 1, "it is kept");
    assert_eq!(a.engine.inviters().get(&d.id()), Some(&a.id()));
}

/// Carol deleted Bob's channel just before the owner demotes both, and may have brought it back. Dave
/// hears of the demotion first, and what was written in the channel before he hears what became of it.
#[test]
fn a_channel_deleted_by_someone_demoted_then_is_the_same_for_everyone() {
    for (returns, shown) in [(false, vec![]), (true, vec!["secret"])] {
        for late in [false, true] {
            let [mut a, mut b, mut c, mut d] = four();
            a.engine.set_admins(vec![b.id(), c.id()]).unwrap();
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            let plans = b.engine.make_channel("plans").unwrap();
            b.engine.send_to(plans, "secret", Instant::now()).unwrap();
            give(&b, &mut c);
            c.engine.delete_channel(plans).unwrap();
            if returns {
                if late {
                    give_steps(&c, &mut d);
                }
                c.engine.restore_channel(plans).unwrap();
            }
            if late {
                a.engine.rename_channel(GENERAL, "hall").unwrap();
                give_steps(&c, &mut a);
            }
            a.engine.set_admins(vec![]).unwrap();
            give_steps(&a, &mut d);
            for _ in 0..3 {
                heal(&mut [&mut a, &mut b, &mut c, &mut d], 4000);
            }
            for p in [&a, &b, &c, &d] {
                assert_eq!(p.texts(), shown, "{returns} {late}");
            }
            if returns {
                continue;
            }
            // The owner never followed the version on which it was made and deleted. They can bring it
            // back all the same, by its name.
            assert_eq!(words_in(&a, plans), ["secret"]);
            let deleted = a.engine.deleted_channels().unwrap();
            let names: Vec<_> = deleted.iter().map(|c| (c.id, &*c.name)).collect();
            assert_eq!(names, [(plans, "plans")], "{late}");
            a.engine.restore_channel(plans).unwrap();
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            for p in [&a, &b, &c, &d] {
                assert_eq!(words_in(p, plans), ["secret"], "{late}");
            }
        }
    }
}

/// Or an update could not show it any more.
#[test]
fn what_a_newer_app_wrote_in_a_lost_channel_is_kept_for_the_update() {
    let [mut a, mut b, mut c, _d] = with_one_admin();
    let plans = b.engine.make_channel("plans").unwrap();
    give_steps(&b, &mut c);
    let label: Label = ([1; 16], 5, None, Vec::new(), "x".into());
    let rest = postcard::to_allocvec(&(Some(label), plans.0)).unwrap();
    let post = b.craft_bytes(&[vec![1u8, 60], rest].concat());
    c.engine.receive(post).unwrap();
    a.engine.set_admins(vec![]).unwrap();
    give_steps(&a, &mut c);
    days_pass(&mut c, 20);
    assert_eq!(c.texts(), ["x"]);
    let db = tetherless_store::open(c.dir.path(), None).unwrap();
    let kept = "SELECT count(*) FROM posts WHERE newer IS NOT NULL";
    let kept: i64 = db.query_row(kept, [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 1);
}

/// Bob is an admin again, so the channel is made after all, and has its messages back.
#[test]
fn a_lost_channel_that_is_made_again_gets_its_messages_back() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    let plans = b.engine.make_channel("plans").unwrap();
    b.engine.send_to(plans, "one", Instant::now()).unwrap();
    give(&b, &mut c);
    a.engine.set_admins(vec![]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(words_in(&c, GENERAL), ["one"]);
    a.engine.set_admins(vec![b.id()]).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    a.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    for p in [&a, &b, &c, &d] {
        assert_eq!(p.engine.channels().len(), 2);
        assert_eq!(words_in(p, GENERAL), [""; 0]);
        assert_eq!(words_in(p, plans), ["one"]);
    }
}

/// Closes the profile, and puts a file in its place or copies it first.
fn reopen(peer: Peer, from: &str, to: &str) -> Peer {
    let Peer { engine, dir, .. } = peer;
    drop(engine);
    std::fs::copy(dir.path().join(from), dir.path().join(to)).unwrap();
    Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    }
}

/// His clock was ahead when he chose a name, and then he put back his old profile.
#[test]
fn a_name_chosen_after_an_old_copy_was_put_back_stays() {
    for (chooses, expected) in [(Some("Ben"), "Ben"), (None, "Mistake")] {
        let [mut a, mut b, mut c, mut d] = four();
        b.engine.set_my_name("Old").unwrap();
        b = reopen(b, "profile.db", "old.db");
        b.engine.clock_offset = 400 * DAY;
        b.engine.set_my_name("Mistake").unwrap();
        b.engine.send("hello").unwrap();
        b.engine.take_outbox();
        give_names(&b, &mut a);
        give_names(&b, &mut c);

        b = reopen(b, "old.db", "profile.db");
        assert!(b.engine.is_old_copy());
        if let Some(name) = chooses {
            b.engine.set_my_name(name).unwrap();
        }
        // Not forgotten when the app is closed, or once he can send again.
        b = reopen(b, "profile.db", "same.db");
        for _ in 0..3 {
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            a.engine.repair().unwrap();
        }
        assert!(!b.engine.is_old_copy());
        give_names(&a, &mut b);
        assert_eq!(b.engine.my_name().unwrap().as_deref(), Some(expected));
        for other in [&mut a, &mut c] {
            give_names(&b, other);
            assert_eq!(chosen(other, &b).as_deref(), Some(expected));
        }

        // He sent nothing after this copy, so nobody can tell that it is old. What he chose since is
        // still the latest.
        b = reopen(b, "profile.db", "later.db");
        b.engine.clock_offset = 900 * DAY;
        b.engine.set_my_name("Robert").unwrap();
        give_names(&b, &mut a);
        b = reopen(b, "later.db", "profile.db");
        assert!(!b.engine.is_old_copy());
        give_names(&a, &mut b);
        assert_eq!(b.engine.my_name().unwrap().as_deref(), Some("Robert"));
    }
}

/// He put back his old profile, and the picture he chose since comes back from the others, unless he
/// chose again. It also goes with him to another group.
#[test]
fn a_picture_outlives_an_old_copy_and_the_group() {
    let [old, lost, new] = [0, 100, 200].map(drawn);
    for (chooses, expected) in [(Some(&new), Some(&new)), (None, Some(&lost))] {
        let [mut a, mut b, mut c, mut d] = four();
        b.engine.set_my_picture(Some(old.clone())).unwrap();
        b = reopen(b, "profile.db", "old.db");
        // His clock was ahead then.
        b.engine.clock_offset = 400 * DAY;
        b.engine.set_my_picture(Some(lost.clone())).unwrap();
        b.engine.send("hello").unwrap();
        b.engine.take_outbox();
        give_pictures(&b, &mut a);

        b = reopen(b, "old.db", "profile.db");
        assert!(b.engine.is_old_copy());
        if let Some(image) = chooses {
            b.engine.set_my_picture(Some(image.clone())).unwrap();
        }
        for _ in 0..3 {
            sync(&mut [&mut a, &mut b, &mut c, &mut d]);
            a.engine.repair().unwrap();
        }
        assert!(!b.engine.is_old_copy());
        give_pictures(&a, &mut b);
        assert_eq!(b.engine.my_picture().unwrap().as_ref(), expected);
        give_pictures(&b, &mut a);
        assert_eq!(seen(&a, &b).as_ref(), expected);

        // He chose another one on a second PC after all that, so this one takes it.
        let since = b.engine.now() + 1000 * DAY;
        let later = their_picture(&a, &b, drawn(50), since);
        b.engine.receive(later).unwrap();
        assert_eq!(b.engine.my_picture().unwrap(), Some(drawn(50)));
        let expected = Some(&drawn(50));
        a.engine.remove(b.id()).unwrap();
        give_steps(&a, &mut b);
        b.engine.delete_group().unwrap();
        assert!(b.engine.pictured().unwrap().is_empty());
        let mut other = Peer::new(9);
        other.engine.create_community().unwrap();
        admit(&mut other, &mut [&mut b]);
        give_pictures(&b, &mut other);
        assert_eq!(seen(&other, &b).as_ref(), expected);
    }
}

/// What another copy of Bob's profile would send.
fn their_picture(a: &Peer, b: &Peer, image: Vec<u8>, since: u64) -> Item {
    let picture = Picture {
        community: a.engine.community().unwrap(),
        image,
        since,
        step: b.engine.log_tip().unwrap(),
    };
    Item::Picture(b.engine.identity().sign_picture(picture).unwrap())
}

/// Also if the one he chose has not been signed for this group yet.
#[test]
fn an_older_picture_of_our_own_changes_nothing() {
    let [a, mut b, ..] = four();
    b.engine.set_my_picture(Some(drawn(0))).unwrap();
    let older = their_picture(&a, &b, drawn(200), 1);
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    db.execute("DELETE FROM signed_pictures", []).unwrap();
    drop(db);
    b.engine.receive(older).unwrap();
    assert_eq!(b.engine.my_picture().unwrap(), Some(drawn(0)));
}

/// Like the names below.
#[test]
fn two_copies_of_one_profile_agree_on_a_picture_in_the_end() {
    let [mut a, mut b, ..] = four();
    b = reopen(b, "profile.db", "old.db");
    b.engine.send("hello").unwrap();
    b.engine.take_outbox();
    b = reopen(b, "old.db", "profile.db");
    let (ours, theirs) = (drawn(0), drawn(200));
    b.engine.set_my_picture(Some(ours.clone())).unwrap();
    let mut kept = 0;
    for n in 1..10 {
        let since = b.engine.now() + n * 500 * DAY;
        let item = their_picture(&a, &b, theirs.clone(), since);
        b.engine.receive(item).unwrap();
        kept += u32::from(b.engine.my_picture().unwrap().as_ref() == Some(&ours));
    }
    assert_eq!(kept, 3);
    give_pictures(&b, &mut a);
    assert_eq!(seen(&a, &b), Some(theirs));
}

/// This copy does not know of the picture he wants to take away.
#[test]
fn a_picture_can_be_taken_away_from_an_old_copy() {
    let [mut a, mut b, mut c, mut d] = four();
    b = reopen(b, "profile.db", "old.db");
    // His clock was ahead then.
    b.engine.clock_offset = 400 * DAY;
    b.engine.set_my_picture(Some(drawn(0))).unwrap();
    b.engine.send("hello").unwrap();
    b.engine.take_outbox();
    give_pictures(&b, &mut a);
    b = reopen(b, "old.db", "profile.db");
    assert!(b.engine.is_old_copy());
    b.engine.set_my_picture(None).unwrap();
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        a.engine.repair().unwrap();
    }
    give_pictures(&a, &mut b);
    give_pictures(&b, &mut a);
    assert_eq!(b.engine.my_picture().unwrap(), None);
    assert_eq!(seen(&a, &b), None);
}

/// Both would otherwise answer each other for ever.
#[test]
fn two_copies_of_one_profile_agree_on_a_name_in_the_end() {
    let [mut a, mut b, ..] = four();
    b = reopen(b, "profile.db", "old.db");
    b.engine.send("hello").unwrap();
    b.engine.take_outbox();
    b = reopen(b, "old.db", "profile.db");
    b.engine.set_my_name("Ben").unwrap();
    let theirs = |b: &Peer, since| {
        let name = Name {
            community: a.engine.community().unwrap(),
            text: "Other".into(),
            since,
            step: b.engine.log_tip().unwrap(),
        };
        Item::Name(b.engine.identity().sign_name(name).unwrap())
    };
    let mut kept = 0;
    for n in 1..10 {
        let item = theirs(&b, b.engine.now() + n * 500 * DAY);
        b.engine.receive(item).unwrap();
        kept += u32::from(b.engine.my_name().unwrap().as_deref() == Some("Ben"));
    }
    assert_eq!(kept, 3);
    give_names(&b, &mut a);
    assert_eq!(chosen(&a, &b).as_deref(), Some("Other"));
}

#[test]
fn those_who_left_are_known_by_their_messages() {
    let [mut a, mut b, mut c, d] = four();
    for p in [&mut b, &mut c] {
        p.engine.send("hello").unwrap();
        p.engine.send("hello again").unwrap();
        give(p, &mut a);
    }
    a.engine.send("hi").unwrap();
    assert!(a.engine.people_who_left().unwrap().is_empty());
    for id in [b.id(), d.id()] {
        a.engine.remove(id).unwrap();
    }
    assert_eq!(a.engine.people_who_left().unwrap(), [b.id()]);

    // Dave wrote nothing, but it says that he invited Eve.
    let [mut a, _, _, mut d] = four();
    a.engine.set_admins(vec![d.id()]).unwrap();
    give_steps(&a, &mut d);
    let mut e = Peer::new(9);
    admit(&mut d, &mut [&mut e]);
    give_steps(&d, &mut a);
    a.engine.remove(d.id()).unwrap();
    assert!(a.engine.is_member(e.id()));
    assert_eq!(a.engine.people_who_left().unwrap(), [d.id()]);
}

/// Also if they say the next time that they keep the chat. There is none to keep by then.
#[test]
fn a_chat_deleted_on_leaving_stays_deleted_if_they_leave_twice() {
    for new_invite in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("before");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        let sent = a.engine.posts_missing_from(&BTreeSet::new()).unwrap();
        d.engine.leave(false).unwrap();
        d.engine.come_back().unwrap();
        d.engine.leave(true).unwrap();
        assert!(!d.engine.parting().unwrap().unwrap().keep);
        if new_invite {
            settle(&mut [&mut a, &mut b, &mut c, &mut d]);
            assert!(!a.engine.is_member(d.id()));
            admit(&mut a, &mut [&mut d]);
        } else {
            let invite = a.engine.create_invite().unwrap();
            d.engine.start_join(&invite).unwrap();
            d.engine.come_back().unwrap();
            a.engine.expect_back(d.id());
            for item in sent {
                d.engine.receive(item).unwrap();
            }
            for item in d.engine.rejoin_requests() {
                a.engine.receive(item).unwrap();
            }
            a.engine.repair().unwrap();
            give(&a, &mut d);
        }
        for _ in 0..5 {
            settle(&mut [&mut a, &mut b, &mut c, &mut d]);
            later(&mut [&mut a, &mut b, &mut c, &mut d], 120);
        }
        assert!(d.engine.is_current());
        assert!(d.engine.reused_keys.is_empty());
        assert!(d.texts().is_empty(), "{new_invite}");
        a.say("after");
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert_eq!(d.texts(), ["after"]);
    }
}

/// It may be from after they were let in, so they have to ask for that step.
#[test]
fn a_message_from_an_unknown_step_is_asked_for_while_they_come_back() {
    let [mut a, _b, _c, mut d] = four();
    d.engine.leave(false).unwrap();
    d.engine.come_back().unwrap();
    a.engine.make_channel("plans").unwrap();
    a.say("new");
    let posts = a.engine.posts_missing_from(&BTreeSet::new()).unwrap();
    let tip = a.engine.log_tip().unwrap();
    let new = |item: &Item| matches!(item, Item::Post { step, .. } if *step == tip);
    let post = posts.into_iter().find(new).unwrap();
    assert!(matches!(d.engine.receive(post), Err(Error::OutOfOrder)));
}

/// Someone with an altered app can sign two requests to leave that each list something else.
#[test]
fn two_requests_to_leave_by_one_person_do_not_go_round_for_ever() {
    let [mut a, _b, mut c, d] = four();
    let tip = d.engine.log_tip().unwrap();
    let added: Vec<_> = a.engine.step_ids().unwrap().into_iter().collect();
    let make = |asked: &[u8]| {
        let leave = tetherless_core::Leave {
            community: a.engine.community().unwrap(),
            tip,
            added: added.clone(),
            requests: asked.iter().map(|n| [*n; 32]).collect(),
            public_key: vec![],
            signature: vec![],
        };
        d.engine.identity().sign_leave(leave).unwrap()
    };
    let all = [make(&[1]), make(&[2]), make(&[1, 3]), make(&[4, 4, 4])];
    a.engine.take_outbox();
    c.engine.take_outbox();
    for pair in [[0, 1], [1, 2], [2, 3], [3, 0]] {
        a.engine.receive(Item::Leave(all[pair[0]].clone())).unwrap();
        c.engine.receive(Item::Leave(all[pair[1]].clone())).unwrap();
        for _ in 0..3 {
            let (from_a, from_c) = (a.engine.take_outbox(), c.engine.take_outbox());
            for item in from_a {
                c.engine.receive(item).unwrap();
            }
            for item in from_c {
                a.engine.receive(item).unwrap();
            }
        }
        assert!(a.engine.take_outbox().is_empty() && c.engine.take_outbox().is_empty());
        assert_eq!(a.engine.leaves(), c.engine.leaves());
    }
    assert!(a.engine.has_leave(&all[2]), "the one that names most");
}

/// Everyone knew of the removal when they were invited back, so that was on purpose.
#[test]
fn someone_removed_just_as_they_left_can_be_invited_back() {
    let [mut a, mut b, mut c, mut d] = four();
    d.engine.leave(true).unwrap();
    b.engine.receive(leave_of(&d)).unwrap();
    c.engine.remove(d.id()).unwrap();
    b.engine.repair().unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()) && !a.engine.needs_repair().unwrap());
    admit(&mut a, &mut [&mut d]);
    assert!(!a.engine.needs_repair().unwrap(), "removed again at once");
    for _ in 0..3 {
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    }
    for peer in [&a, &b, &c, &d] {
        assert!(peer.engine.is_member(d.id()));
    }
    assert!(d.engine.is_current() && !d.engine.has_left());
    // It counts for what happened before, and not for a new removal.
    c.engine.remove(d.id()).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(!a.engine.is_member(d.id()));
}

/// The app closes before the step that lets them in comes. They chose to come back all the same.
#[test]
fn someone_who_left_is_let_in_though_their_app_was_closed_meanwhile() {
    for keep in [true, false] {
        let [mut a, mut b, mut c, mut d] = four();
        d.engine.leave(keep).unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(!d.engine.is_member(d.id()));
        let invite = a.engine.create_invite().unwrap();
        let package = d.engine.start_join(&invite).unwrap();
        let asked = a.engine.check_join(d.id(), &invite.secret, &package);
        a.engine.admit(vec![asked.unwrap()]).unwrap();
        d = d.restart();
        d.engine.delete_when_due(true).unwrap();
        give(&a, &mut d);
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(a.engine.is_member(d.id()) && d.engine.is_current());
        assert!(!d.engine.has_left());
        // That was for this time only.
        d.engine.leave(keep).unwrap();
        settle(&mut [&mut a, &mut b, &mut c, &mut d]);
        assert!(!a.engine.is_member(d.id()));
    }
}

/// What they chose to delete does not wait for ever for an invite that led to nothing.
#[test]
fn what_is_left_is_deleted_if_an_invite_led_to_nothing() {
    let [mut a, mut b, mut c, mut d] = four();
    d.engine.leave(false).unwrap();
    settle(&mut [&mut a, &mut b, &mut c, &mut d]);
    let invite = a.engine.create_invite().unwrap();
    d.engine.start_join(&invite).unwrap();
    d = d.restart();
    d.engine.delete_when_due(true).unwrap();
    assert!(!is_empty(&d));
    d.engine.clock_offset += DAY + 1;
    d.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&d));
}

/// Nobody who is there got the request by itself, only the step that took them out, which then lost.
#[test]
fn a_request_to_leave_counts_if_only_a_lost_step_has_it() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    d.engine.leave(false).unwrap();
    b.engine.receive(leave_of(&d)).unwrap();
    b.engine.repair().unwrap();
    give_steps(&b, &mut c);
    give_steps(&b, &mut d);
    d.engine.delete_when_due(true).unwrap();
    assert!(is_empty(&d));
    a.engine.make_channel("x").unwrap();
    c = c.restart();
    give_steps(&a, &mut c);
    assert!(c.engine.is_leaving(d.id()));
    settle(&mut [&mut a, &mut c]);
    assert!(!a.engine.is_member(d.id()) && !c.engine.is_member(d.id()));
}

#[path = "engine/moving.rs"]
mod moving;

impl Peer {
    /// Changes who has the group's keys without telling the log, as a fault in the app might.
    fn change_only_the_keys(&self, change: Change, package: Option<&[u8]>) {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        let mls = Mls::new(tetherless_store::mls_storage(&db)).unwrap();
        let find = "SELECT value FROM meta WHERE name = 'group'";
        let id: Vec<u8> = db.query_row(find, [], |r| r.get(0)).unwrap();
        let mut group = Group::load(&mls, &id).unwrap().unwrap();
        let newcomers: Vec<_> = package
            .map(|p| Newcomer::parse(&mls, p).unwrap())
            .into_iter()
            .collect();
        let mut members = group.members().unwrap();
        match change {
            Change::Add(id) => members.insert(id),
            Change::Remove(id) => members.remove(&id),
            _ => unreachable!(),
        };
        let (me, tip) = (self.engine.identity(), self.engine.log_tip().unwrap());
        let made = group.commit(&mls, me, tip, &[change], &newcomers, &members);
        made.unwrap();
    }
}

fn is_wrong_members<T>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(e) if e.is_wrong_members())
}

/// The keys of a group, kept aside so that a made-up fault can be undone.
const KEYS: [&str; 5] = [
    "openmls_encryption_keys",
    "openmls_epoch_keys_pairs",
    "openmls_group_data",
    "openmls_own_leaf_nodes",
    "openmls_proposals",
];

impl Peer {
    /// As it does after any change that was refused.
    fn read_the_keys_again(&mut self) {
        self.engine.remove(MemberId([9; 32])).unwrap_err();
        assert!(!self.engine.keys_match_members().unwrap());
        assert!(!self.engine.has_wrong_keys());
    }

    /// Makes the next change go wrong. What is on the disk stays right.
    fn break_the_next_change(&mut self, change: Change, package: Option<&[u8]>) {
        let db = tetherless_store::open(self.dir.path(), None).unwrap();
        for table in KEYS {
            let copy = format!("CREATE TEMP TABLE kept_{table} AS SELECT * FROM main.{table}");
            db.execute_batch(&copy).unwrap();
        }
        self.change_only_the_keys(change, package);
        self.read_the_keys_again();
        for table in KEYS {
            let back = format!(
                "DELETE FROM main.{table}; INSERT INTO main.{table} SELECT * FROM kept_{table}"
            );
            db.execute_batch(&back).unwrap();
        }
    }
}

/// Otherwise the window would say that Dave is gone, or has joined, when he is not. Everyone else
/// refuses such a step, so we would also be left on our own.
#[test]
fn a_change_of_ours_that_leaves_the_wrong_people_with_keys_is_stopped() {
    let [mut a, _b, c, d] = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    let invite = a.engine.create_invite().unwrap();
    let mut new = Peer::new(6);
    let asked = new.engine.start_join(&invite).unwrap();
    let asked = a
        .engine
        .check_join(new.id(), &invite.secret, &asked)
        .unwrap();
    let secret = invite.secret.fingerprint();
    let state = |p: &Peer| {
        let e = &p.engine;
        (e.step_ids().unwrap(), e.log_tip(), e.roster().cloned())
    };
    type Try<'a> = Box<dyn Fn(&mut Engine) -> Result<(), Error> + 'a>;
    let changes: [Try; 4] = [
        Box::new(|e| e.make_channel("games").map(drop)),
        Box::new(|e| e.admit(vec![asked.clone()])),
        Box::new(|e| e.set_admins(vec![])),
        Box::new(|e| e.remove(d.id())),
    ];
    for change in changes {
        for extra in [false, true] {
            a.engine.take_outbox();
            let before = state(&a);
            match extra {
                true => a.break_the_next_change(Change::Add(stranger.id()), Some(&package)),
                false => a.break_the_next_change(Change::Remove(c.id()), None),
            }
            a.engine.take_events();
            let warned = a.engine.wrong_members();
            assert!(is_wrong_members(&change(&mut a.engine)));
            assert!(a.engine.wrong_members() && !a.engine.has_wrong_keys());
            assert!(a.engine.take_outbox().is_empty(), "nobody hears of it");
            let said: &[_] = if warned { &[] } else { &[Event::WrongMembers] };
            assert_eq!(a.engine.take_events(), said, "said once");
            assert!(state(&a) == before);
            a = a.restart();
            a.engine.set_address([1; 32], RELAY.into()).unwrap();
            assert!(state(&a) == before, "nor is it saved");
            let used = a.engine.is_member(new.id());
            assert!(used || a.engine.invite_is_valid(&secret).unwrap());
        }
        change(&mut a.engine).unwrap();
        assert!(state(&a).0.len() > 2 && !a.engine.wrong_members());
    }
}

/// Each try costs a little work, and the app would make one every second.
#[test]
fn a_repair_that_leaves_the_wrong_people_with_keys_waits() {
    let [mut a, _b, c, mut d] = with_one_admin();
    d.engine.leave(true).unwrap();
    give(&d, &mut a);
    assert!(a.engine.needs_repair().unwrap());
    for wait in [60, 120] {
        a.break_the_next_change(Change::Remove(c.id()), None);
        assert!(is_wrong_members(&a.engine.repair()));
        a.engine.clock_offset += wait - 10;
        assert!(!a.engine.needs_repair().unwrap());
        a.engine.clock_offset += 11;
        assert!(a.engine.needs_repair().unwrap());
    }
    a.engine.repair().unwrap();
    assert!(!a.engine.is_member(d.id()) && !a.engine.wrong_members());
}

#[test]
fn a_change_by_someone_else_clears_the_notice_once_it_is_saved() {
    let [mut a, mut b, c, _d] = with_one_admin();
    a.break_the_next_change(Change::Remove(c.id()), None);
    assert!(is_wrong_members(&a.engine.set_admins(vec![])));
    b.engine.make_channel("games").unwrap();
    let steps = b.engine.steps_missing_from(&a.engine.step_ids().unwrap());
    let step = steps.unwrap().remove(0);
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let full =
        "CREATE TRIGGER full BEFORE INSERT ON channels BEGIN SELECT RAISE(ABORT, 'full'); END";
    db.execute_batch(full).unwrap();
    assert!(a.engine.receive(step.clone()).is_err());
    assert!(a.engine.wrong_members(), "nothing has changed yet");
    db.execute_batch("DROP TRIGGER full").unwrap();
    a.engine.receive(step).unwrap();
    assert_eq!(a.engine.channels().len(), 2);
    assert!(!a.engine.wrong_members());
}

#[test]
fn a_new_group_does_not_show_the_notice_of_the_one_before() {
    let (mut a, stranger) = (Peer::new(1), Peer::new(5));
    a.engine.create_community().unwrap();
    let package = stranger.package(0, 1, 0);
    a.break_the_next_change(Change::Add(stranger.id()), Some(&package));
    assert!(is_wrong_members(&a.engine.make_channel("games").map(drop)));
    assert!(a.engine.wrong_members());
    a.engine.delete_group().unwrap();
    a.engine.create_community().unwrap();
    assert!(!a.engine.wrong_members());
    a.engine.make_channel("games").unwrap();
}

/// Nobody else has the fault, or they would not have accepted the last change.
#[test]
fn whoever_has_the_wrong_keys_gets_new_ones_by_themselves() {
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    // The owner, an admin and an ordinary member, when the app opens and while it runs.
    for (who, running) in [(0, false), (1, false), (3, false), (0, true), (1, true)] {
        let mut all = with_one_admin();
        all[who].say("before");
        sync(&mut all.each_mut());
        let (role, cara) = (all[who].engine.my_rank(), all[2].id());
        all[who].change_only_the_keys(Change::Add(stranger.id()), Some(&package));
        if running {
            let p = &mut all[who];
            p.engine.take_events();
            p.read_the_keys_again();
            assert!(is_wrong_members(&p.engine.make_channel("games").map(drop)));
            let said = [Event::WrongMembers, Event::WrongKeys];
            assert_eq!(p.engine.take_events(), said);
        } else {
            let p = std::mem::replace(&mut all[who], Peer::new(7));
            all[who] = p.restart();
        }
        let p = &mut all[who];
        assert!(p.engine.has_wrong_keys() && !p.engine.is_current());
        assert!(!p.engine.nobody_could_add_us_back());
        assert!(matches!(p.engine.send("lost"), Err(Error::WrongKeys)));
        let changed = p.engine.remove(cara);
        assert!(matches!(changed, Err(Error::WrongKeys)));
        assert!(!all[who].engine.needs_repair().unwrap());

        // It stays like that after a restart, until someone who can help is there.
        let p = std::mem::replace(&mut all[who], Peer::new(7));
        all[who] = p.restart();
        let p = &mut all[who];
        p.engine
            .set_address([who as u8 + 1; 32], RELAY.into())
            .unwrap();
        assert!(p.engine.has_wrong_keys());
        assert!(p.texts().contains(&"before".into()), "it can still read");

        // Bob is an admin, so he can also help the owner.
        sync(&mut all.each_mut());
        all[usize::from(who == 0)].engine.repair().unwrap();
        sync(&mut all.each_mut());
        assert_together(&all.each_ref());
        let p = &mut all[who];
        assert!(!p.engine.has_wrong_keys() && !p.engine.wrong_members());
        assert!(p.engine.keys_match_members().unwrap());
        assert_eq!(p.engine.my_rank(), role);
        p.say("after");
        if role != tetherless_core::Rank::NONE {
            p.engine.make_channel("games").unwrap();
        }
        sync(&mut all.each_mut());
        for p in &all {
            assert!(!p.engine.is_member(stranger.id()));
            assert!(p.texts().contains(&"after".into()));
        }
        // Nor does it look like an older copy from now on.
        let p = std::mem::replace(&mut all[who], Peer::new(7));
        let p = p.restart();
        assert!(!p.engine.is_old_copy() && p.engine.is_current());
    }
}

/// Alice's app has found that it has the wrong keys, and Bob can help.
fn with_wrong_keys() -> [Peer; 4] {
    let mut all = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    let a = &mut all[0];
    a.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
    a.read_the_keys_again();
    assert!(is_wrong_members(&a.engine.make_channel("games").map(drop)));
    assert!(a.engine.has_wrong_keys());
    all
}

/// Otherwise it would go on sending what nobody can read until the next start.
#[test]
fn wrong_keys_are_still_found_after_a_full_disk_at_the_start() {
    let [a, ..] = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    a.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let full = "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.name = 'wrong_keys'
                BEGIN SELECT RAISE(ABORT, 'full'); END";
    db.execute_batch(full).unwrap();
    let mut a = a.restart();
    assert!(!a.engine.has_wrong_keys());
    assert!(a.engine.catch_up().is_err());
    db.execute_batch("DROP TRIGGER full").unwrap();
    a.engine.catch_up().unwrap();
    assert!(a.engine.has_wrong_keys());
}

/// What is written outside the profile.
fn marks(p: &Peer) -> Vec<Vec<u8>> {
    let files = std::fs::read_dir(p.dir.path().join("marks")).unwrap();
    files
        .filter_map(|f| std::fs::read(f.unwrap().path()).ok())
        .collect()
}

/// An older copy of the profile, put back before the repair, would use their keys again.
#[test]
fn messages_from_before_wrong_keys_were_found_are_counted_before_they_go_out() {
    let [mut a, ..] = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    a.engine.take_outbox();
    let before = marks(&a);
    a.say("one");
    a.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
    a.read_the_keys_again();
    a.engine.make_channel("games").unwrap_err();
    assert!(a.engine.has_wrong_keys());
    assert_eq!(marks(&a), before);
    assert!(!a.engine.take_outbox().is_empty());
    assert_ne!(marks(&a), before);
}

/// The repair is over, so nothing later may be blamed on it.
#[test]
fn a_profile_that_moved_after_a_repair_does_not_say_that_its_keys_are_wrong() {
    let [mut a, mut b, mut c, mut d] = with_wrong_keys();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    b.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(a.engine.is_current());
    let file = a.dir.path().join("moved.tetherless");
    a.engine.move_away(&file, "a long passphrase").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let profile = tetherless_client::Profile::claim(dir.path()).unwrap();
    profile.restore(&file, "a long passphrase", None).unwrap();
    drop(profile);
    let mut new = Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    };
    new.engine.set_address([42; 32], RELAY.into()).unwrap();
    for _ in 0..3 {
        later(&mut [&mut b, &mut c, &mut d, &mut new], 4000);
        b.engine.repair().unwrap();
    }
    assert!(new.engine.is_current());
    a.engine.clock_offset = b.engine.clock_offset;
    sync(&mut [&mut a, &mut b]);
    while a.engine.stopped().is_some() {
        a.engine.use_this_copy().unwrap();
    }
    assert!(a.engine.is_old_copy() && !a.engine.has_wrong_keys());
    assert!(matches!(a.engine.send("x"), Err(Error::OldCopy)));
}

#[test]
fn a_copy_that_is_used_again_looks_at_its_keys_first() {
    let [mut a, _b, _c, mut d] = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    let file = d.dir.path().join("moved.tetherless");
    d.engine.move_away(&file, "a long passphrase").unwrap();
    d.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
    let mut d = d.restart();
    assert!(!d.engine.has_wrong_keys());
    d.engine.use_this_copy().unwrap();
    assert!(d.engine.has_wrong_keys() && !d.engine.may_start_over());
    d.engine.set_address([4; 32], RELAY.into()).unwrap();
    for _ in 0..3 {
        later(&mut [&mut a, &mut d], 4000);
        a.engine.repair().unwrap();
    }
    sync(&mut [&mut a, &mut d]);
    assert!(d.engine.is_current() && !d.engine.has_wrong_keys());
}

/// The admin's app does nothing for the group any more, and only the owner's could take them out.
#[test]
fn an_owner_with_the_wrong_keys_does_not_wait_for_an_admin_who_left() {
    let [mut a, mut b, ..] = with_wrong_keys();
    assert!(a.engine.may_start_over() && !a.engine.is_stuck());
    b.engine.leave(true).unwrap();
    sync(&mut [&mut a, &mut b]);
    assert!(a.engine.is_leaving(b.id()) && a.engine.is_stuck());
    a.engine.delete_group().unwrap();
    a.engine.create_community().unwrap();
}

/// They may have lost their PC, and the app cannot know.
#[test]
fn an_owner_with_the_wrong_keys_may_give_up_waiting_but_not_once_they_are_repaired() {
    let [mut a, ..] = with_wrong_keys();
    a.engine.delete_group().unwrap();
    a.engine.create_community().unwrap();
    assert!(a.engine.is_current());

    let [mut a, mut b, ..] = with_wrong_keys();
    sync(&mut [&mut a, &mut b]);
    b.engine.repair().unwrap();
    sync(&mut [&mut a, &mut b]);
    assert!(!a.engine.may_start_over());
    assert!(matches!(a.engine.delete_group(), Err(Error::Behind)));
}

/// Without this there would be no way out at all.
#[test]
fn an_owner_with_the_wrong_keys_can_start_over_if_nobody_can_help() {
    for friend in [false, true] {
        let [mut a, mut b] = [1, 2].map(Peer::new);
        let stranger = Peer::new(5);
        a.engine.create_community().unwrap();
        if friend {
            admit(&mut a, &mut [&mut b]);
        }
        let package = stranger.package(0, 1, 0);
        a.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
        a = a.restart();
        a.engine.set_address([1; 32], RELAY.into()).unwrap();
        assert!(a.engine.is_stuck());
        a.engine.delete_group().unwrap();
        assert!(!a.engine.is_stuck() && !a.engine.is_old_copy());
        a = a.restart();
        assert!(!a.engine.is_old_copy());
        a.engine.set_address([1; 32], RELAY.into()).unwrap();
        a.engine.create_community().unwrap();
        if friend {
            b.engine.leave(false).unwrap();
            b.engine.delete_group().unwrap();
        }
        admit(&mut a, &mut [&mut b]);
        a.say("here again");
        sync(&mut [&mut a, &mut b]);
        assert_eq!(b.texts(), ["here again"]);
        a = a.restart();
        assert!(a.engine.is_current() && !a.engine.is_old_copy());
    }
}

/// Puts a backup on another PC, which takes the place of the copy that it came from.
fn put_back_elsewhere(file: &std::path::Path, helpers: &mut [&mut Peer]) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let profile = tetherless_client::Profile::claim(dir.path()).unwrap();
    profile.restore(file, "a long passphrase", None).unwrap();
    drop(profile);
    let mut new = Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    };
    new.engine.set_address([42; 32], RELAY.into()).unwrap();
    for _ in 0..3 {
        let mut all: Vec<&mut Peer> = helpers.iter_mut().map(|p| &mut **p).collect();
        all.push(&mut new);
        later(&mut all, 4000);
        helpers[0].engine.repair().unwrap();
    }
    assert!(new.engine.is_current());
    new
}

/// The group goes on from the other PC, so nothing is wrong with it here.
#[test]
fn a_replaced_copy_with_the_wrong_keys_says_only_that_it_was_replaced() {
    let [mut a, mut b, ..] = with_one_admin();
    let stranger = Peer::new(5);
    let package = stranger.package(0, 1, 0);
    let file = a.dir.path().join("backup.tetherless");
    a.engine.save_backup(&file, "a long passphrase").unwrap();
    a.change_only_the_keys(Change::Add(stranger.id()), Some(&package));
    a.read_the_keys_again();
    assert!(is_wrong_members(&a.engine.make_channel("games").map(drop)));
    assert!(a.engine.may_start_over());
    let _new = put_back_elsewhere(&file, &mut [&mut b]);
    a.engine.clock_offset = b.engine.clock_offset;
    give_steps(&b, &mut a);
    assert!(a.engine.stopped().is_some());
    assert!(!a.engine.has_wrong_keys() && !a.engine.may_start_over() && !a.engine.is_stuck());
    assert!(a.engine.delete_group().is_err());
}

/// An older copy of the profile would otherwise not be recognised, and use its key again.
#[test]
fn a_message_from_just_before_a_copy_is_used_again_is_counted_before_it_goes_out() {
    let [mut a, _b, _c, mut d] = with_one_admin();
    let file = d.dir.path().join("backup.tetherless");
    d.engine.save_backup(&file, "a long passphrase").unwrap();
    let _new = put_back_elsewhere(&file, &mut [&mut a]);
    d.engine.take_outbox();
    let before = marks(&d);
    for n in 0..5 {
        d.engine.send(&format!("just before {n}")).unwrap();
    }
    d.engine.clock_offset = a.engine.clock_offset;
    give_steps(&a, &mut d);
    assert!(d.engine.stopped().is_some());
    d.engine.use_this_copy().unwrap();
    let out = d.engine.take_outbox();
    assert!(!out.iter().any(|i| matches!(i, Item::Post { .. })));
    // They can also ask for it.
    let asked = d.engine.posts_missing_from(&a.engine.post_ids().unwrap());
    let posts = asked.unwrap().into_iter();
    let posts = posts.filter(|i| matches!(i, Item::Post { .. }));
    assert_eq!(posts.count(), 5);
    assert_ne!(marks(&d), before);

    // The restart must not put the count ahead of where the new keys begin.
    let mut d = d.restart();
    d.engine.set_address([4; 32], RELAY.into()).unwrap();
    for _ in 0..3 {
        later(&mut [&mut a, &mut d], 4000);
        a.engine.repair().unwrap();
    }
    sync(&mut [&mut a, &mut d]);
    assert!(d.engine.is_current());
    d.engine.send("back").unwrap();
    assert!(!d.engine.take_outbox().is_empty() && !d.engine.cannot_send());
    let d = d.restart();
    assert!(d.engine.is_current() && !d.engine.is_old_copy());
}

/// Nobody could let them in on the other PC.
#[test]
fn an_owner_whose_only_admin_is_leaving_cannot_move() {
    let [mut a, mut b, ..] = with_one_admin();
    b.engine.leave(true).unwrap();
    sync(&mut [&mut a, &mut b]);
    let file = a.dir.path().join("moved.tetherless");
    let moved = a.engine.move_away(&file, "a long passphrase");
    assert!(matches!(moved, Err(Error::NoAdmin)));
    assert!(a.engine.stopped().is_none() && !file.exists());
}
