//! What gets slower as a community gets older and busier.
//!
//! Each test times the same jobs on a little data and on much more, on the same machine, so a slow
//! machine does not matter. Set `GROWTH=full` to try the largest sizes, as the nightly run does.

mod common;

use std::{
    hint::black_box,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use common::Profile;
use tetherless_client::{Engine, Error, Item};
use tetherless_core::{ChannelId, MemberId};
use tetherless_store::rusqlite::params;

const GENERAL: ChannelId = ChannelId::GENERAL;

/// The fastest of this many tries counts, since a busy machine can stall any one of them.
const TRIES: usize = 7;
/// Too small to notice, and too small to compare fairly.
const NOISE: Duration = Duration::from_millis(3);

fn full() -> bool {
    std::env::var("GROWTH").is_ok_and(|v| v == "full")
}

struct Peer {
    engine: Engine,
    profile: Profile,
}

fn open(profile: &Profile) -> Engine {
    // Measures our work, not the disk.
    profile.open_without_waiting().unwrap()
}

impl Peer {
    fn new(n: u8) -> Self {
        let profile = Profile::new();
        let mut engine = open(&profile);
        engine
            .set_address([n; 32], "https://relay.example/".into())
            .unwrap();
        Self { engine, profile }
    }

    fn id(&self) -> MemberId {
        self.engine.me()
    }

    /// Sends something, and returns what others would get.
    fn say(&mut self) -> Vec<Item> {
        self.engine.take_outbox();
        self.engine.send("hello").unwrap();
        self.engine.take_outbox()
    }

    /// Changes the admin list, to one of two versions.
    fn change(&mut self, admins: &[MemberId], n: usize) {
        let list = if n.is_multiple_of(2) { admins } else { &[] };
        self.engine.set_admins(list.to_vec()).unwrap();
    }
}

fn take(to: &mut Peer, items: Vec<Item>) {
    for item in items {
        match to.engine.receive(item) {
            Ok(_) | Err(Error::OutOfOrder) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

fn give(from: &Peer, to: &mut Peer) {
    let have = to.engine.step_ids().unwrap();
    take(to, from.engine.steps_missing_from(&have).unwrap());
    let have = to.engine.post_ids().unwrap();
    take(to, from.engine.posts_missing_from(&have).unwrap());
}

/// A community with this many members. The first owns it.
fn community(size: u8) -> Vec<Peer> {
    let mut owner = Peer::new(1);
    owner.engine.create_community().unwrap();
    let mut others: Vec<_> = (2..=size).map(Peer::new).collect();
    let mut waiting = Vec::new();
    for joiner in &mut others {
        let invite = owner.engine.create_invite().unwrap();
        let package = joiner.engine.start_join(&invite).unwrap();
        let id = joiner.id();
        let checked = owner.engine.check_join(id, &invite.secret, &package);
        waiting.push(checked.unwrap());
    }
    owner.engine.admit(waiting).unwrap();
    for joiner in &mut others {
        give(&owner, joiner);
        assert!(joiner.engine.is_current());
        give(joiner, &mut owner);
    }
    others.insert(0, owner);
    others
}

/// Another speed test starting or stopping during a measurement would change it.
fn take_turns() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

type Times = Vec<(&'static str, Duration)>;

fn time<T>(times: &mut Times, job: &'static str, mut work: impl FnMut() -> T) {
    let tries = (0..TRIES).map(|_| {
        let start = Instant::now();
        black_box(work());
        start.elapsed()
    });
    times.push((job, tries.min().unwrap()));
}

/// Checks that no job became more than `times` slower.
fn compare(what: &str, before: &Times, after: &Times, times: u32) {
    for ((job, small), (_, large)) in before.iter().zip(after) {
        println!("{what}, {job}: {small:?} became {large:?}");
        assert!(
            *large < (*small).max(NOISE) * times,
            "{what}, {job}: {small:?} became {large:?}"
        );
    }
}

/// Everyday jobs, done by `a` with help from `b`.
fn everyday(a: &mut Peer, b: &mut Peer) -> Times {
    let mut times = Times::new();
    time(&mut times, "sending", || a.engine.send("hello").unwrap());
    let mut arriving: Vec<_> = (0..TRIES).map(|_| b.say()).collect();
    // In the order they were sent.
    arriving.reverse();
    time(&mut times, "receiving", || take(a, arriving.pop().unwrap()));
    time(&mut times, "showing the last page", || {
        a.engine.page(GENERAL, None, 100, 0).unwrap()
    });
    let first = a
        .engine
        .page(GENERAL, None, usize::MAX, 0)
        .unwrap()
        .messages[0]
        .number;
    time(&mut times, "showing the first page", || {
        a.engine.page(GENERAL, Some(first), 100, 100).unwrap()
    });
    let mut have = a.engine.post_ids().unwrap();
    for _ in 0..3 {
        have.pop_first().unwrap();
    }
    time(&mut times, "finding", || {
        a.engine.posts_missing_from(&have).unwrap()
    });
    time(&mut times, "cleaning up", || a.engine.expire().unwrap());
    times
}

/// Writes old messages straight to the database, since sending this many would take hours.
fn add_history(peer: &Peer, ids: std::ops::Range<u32>, still_carried: bool) {
    let db = tetherless_store::open(&peer.profile.path(), None).unwrap();
    let step = peer.engine.log_tip().unwrap();
    let day = 24 * 60 * 60;
    let received = peer.engine.now() - if still_carried { 0 } else { 60 * day };
    let body = still_carried.then(|| vec![7u8; 3000]);
    db.execute_batch("BEGIN").unwrap();
    for n in ids {
        let mut id = [7; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        db.execute(
            "INSERT INTO posts (id, step, body, received, state, author)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![id, step.0, body, received as i64, peer.id().0],
        )
        .unwrap();
        db.execute(
            "INSERT INTO messages (author, id, sent, text, held, tag, at, turn, arrived, newest)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?3, 0, ?3, 0)",
            params![
                peer.id().0,
                &id[..16],
                received as i64,
                "An ordinary message.",
                id
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO follows (before, tag) VALUES (?1, ?1)",
            params![id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sent (post, message, step) VALUES (?1, ?2, ?3)",
            params![id, [&[1, 0], &id[..], &[7; 27]].concat(), step.0],
        )
        .unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
}

/// Notes that someone could not read these old messages.
fn ask_for_history(peer: &Peer, from: MemberId, ids: std::ops::Range<u32>) {
    let db = tetherless_store::open(&peer.profile.path(), None).unwrap();
    db.execute_batch("BEGIN").unwrap();
    for n in ids {
        let mut id = [7; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        let insert = "INSERT INTO requests (member, post) VALUES (?1, ?2)";
        db.execute(insert, params![from.0, id]).unwrap();
    }
    db.execute_batch("COMMIT").unwrap();
}

#[test]
fn this_weeks_messages_do_not_slow_down_new_ones() {
    let _turn = take_turns();
    let mut group = community(2);
    let [a, b] = &mut group[..] else {
        unreachable!()
    };
    let held = if full() { 45_000 } else { 8_000 };
    add_history(a, 0..held / 8, true);
    let before = everyday(a, b);
    add_history(a, held / 8..held, true);
    let after = everyday(a, b);
    // Finding what a peer lacks reads every ID, so eight times as many may take eight times as
    // long, or a bit more once they no longer fit in memory close to the processor.
    let slower = |(job, _): &(&str, Duration)| ["finding", "cleaning up"].contains(job);
    for (all, times) in [(false, 3), (true, 20)] {
        let pick = |t: &Times| t.iter().copied().filter(|t| slower(t) == all).collect();
        compare("messages this week", &pick(&before), &pick(&after), times);
    }
}

#[test]
fn years_of_history_do_not_slow_down_everyday_use() {
    let _turn = take_turns();
    let mut group = community(2);
    let years = if full() { 1_000_000 } else { 80_000 };
    let mut measure = |ids| {
        add_history(&group[0], ids, false);
        let [a, b] = &mut group[..] else {
            unreachable!()
        };
        let mut times = everyday(a, b);
        a.engine.read_up_to(GENERAL, i64::MAX).unwrap();
        take(a, b.say());
        assert!(a.engine.news(GENERAL, None).unwrap().is_some());
        time(&mut times, "finding what is new", || {
            a.engine.news(GENERAL, None).unwrap()
        });
        let db = tetherless_store::open(&a.profile.path(), None).unwrap();
        time(&mut times, "forgetting deleted channels", || {
            for n in 1..=20u8 {
                db.execute("INSERT INTO channels VALUES (?1, '', 0, x'07')", [[n; 16]])
                    .unwrap();
            }
            a.engine.delete_when_due(true).unwrap();
        });
        drop(db);
        time(&mut times, "listing for a peer", || {
            a.engine.post_ids().unwrap()
        });
        // The first try sends them again, and the others find that it already has.
        time(&mut times, "answering requests", || {
            ask_for_history(a, b.id(), 0..100);
            take(a, b.say());
        });
        // Only one program at a time may have it open.
        let Peer { engine, profile } = group.remove(0);
        drop(engine);
        time(&mut times, "opening", || open(&profile));
        let mut engine = open(&profile);
        engine
            .set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        group.insert(0, Peer { engine, profile });
        times
    };
    let before = measure(0..1_000);
    let after = measure(1_000..years);
    compare("years of history", &before, &after, 3);

    // Someone who has read none of it. This does get slower, so it is here to be compared later.
    let mut times = Times::new();
    let engine = &group[0].engine;
    time(&mut times, "finding what is new", || {
        engine.news_after(GENERAL, 0, None).unwrap()
    });
    let new = engine.news_after(GENERAL, 0, None).unwrap().unwrap();
    assert!(new.last > i64::from(years) / 2, "nearly all of it");
    println!("years of unread messages: {times:?}");
}

/// Someone who is often alone online has many messages that nobody ever confirmed. They stay that way.
#[test]
fn old_unconfirmed_messages_do_not_slow_down_comparing_lists() {
    let _turn = take_turns();
    let mut group = community(2);
    let a = &mut group[0];
    let many = if full() { 400_000 } else { 80_000 };
    let mut measure = |ids| {
        add_history(a, ids, false);
        let db = tetherless_store::open(&a.profile.path(), None).unwrap();
        db.execute("UPDATE messages SET held = 0", []).unwrap();
        let mut times = Times::new();
        time(&mut times, "finding unconfirmed ones", || {
            a.engine.unconfirmed_posts().unwrap()
        });
        // The first try sends some again, and this is then done every few seconds.
        for _ in 0..30 {
            a.engine.send_waiting().unwrap();
        }
        time(&mut times, "looking for those to send again", || {
            a.engine.send_waiting().unwrap()
        });
        times
    };
    let before = measure(0..1_000);
    let after = measure(1_000..many);
    compare("unconfirmed messages", &before, &after, 3);
}

/// The keys of replaced versions of the group are saved together, every time any of them changes.
#[test]
fn many_member_changes_do_not_slow_down_messages() {
    let _turn = take_turns();
    let mut group = community(2);
    let [a, b] = &mut group[..] else {
        unreachable!()
    };
    let admins = [b.id()];
    let many = if full() { 400 } else { 90 };
    let mut done = 0;
    let mut measure = |changes: usize, hours: u64| {
        for peer in [&mut *a, &mut *b] {
            peer.engine.clock_offset = hours * 60 * 60;
            peer.engine.expire().unwrap();
        }
        while done < changes {
            a.change(&admins, done);
            done += 1;
        }
        give(a, b);
        let mut times = everyday(a, b);
        time(&mut times, "changing", || {
            a.change(&admins, done);
            done += 1;
        });
        times
    };
    // Small sizes say little here, since a group starts with no old keys at all.
    let before = measure(30, 0);
    // More keys are kept for an hour, in case messages from before all those changes are on their way.
    let just_then = measure(many, 0);
    compare("member changes, in that hour", &before, &just_then, 4);
    let after = measure(many, 2);
    compare("member changes", &before, &after, 2);
}

#[test]
fn a_full_group_is_not_much_slower_than_a_pair() {
    let _turn = take_turns();
    let measure = |size| {
        let mut group = community(size);
        let [a, b, ..] = &mut group[..] else {
            unreachable!()
        };
        everyday(a, b)
    };
    let (pair, full_group) = (measure(2), measure(12));
    compare("members", &pair, &full_group, 3);
}

/// Messages on a losing version of the group can never be read, and wait up to an hour before we
/// ask for them. Anyone could send thousands.
#[test]
fn messages_waiting_to_be_asked_for_do_not_slow_down_new_ones() {
    let _turn = take_turns();
    let mut group = community(2);
    let [a, b] = &mut group[..] else {
        panic!("two people")
    };
    let before = everyday(a, b);
    let mut db = tetherless_store::open(&a.profile.path(), None).unwrap();
    let tx = db.transaction().unwrap();
    for n in 0..9_000u32 {
        let mut id = [9; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        tx.execute(
            "INSERT INTO posts (id, step, body, received, state) VALUES (?1, ?2, ?3, ?4, 0)",
            params![id, [9u8; 32], vec![9u8; 8_000], a.engine.now() as i64],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(db);
    // Uses up the first request, which would take some of them away.
    a.engine.catch_up().unwrap();
    let mut after = everyday(a, b);
    let mut before = before;
    // Finding what a peer lacks has to read what it sends, and all of this is new to them.
    for times in [&mut before, &mut after] {
        times.retain(|(job, _)| *job == "sending" || *job == "receiving");
    }
    compare("waiting messages", &before, &after, 5);
}

/// Everyone announces their address now and then, and all of those say the same.
#[test]
fn old_announcements_do_not_slow_down_answering() {
    let _turn = take_turns();
    let mut group = community(2);
    let [a, b] = &mut group[..] else {
        unreachable!()
    };
    let mut measure = |ids: std::ops::Range<u32>| {
        let db = tetherless_store::open(&a.profile.path(), None).unwrap();
        let step = a.engine.log_tip().unwrap();
        let announcement: Vec<u8> = db
            .query_row("SELECT message FROM sent LIMIT 1", [], |r| r.get(0))
            .unwrap();
        db.execute_batch("BEGIN").unwrap();
        for n in ids {
            let mut id = [7; 32];
            id[..4].copy_from_slice(&n.to_be_bytes());
            db.execute(
                "INSERT INTO posts (id, step, body, received, state, author)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)",
                params![id, step.0, vec![7u8; 3000], a.engine.now() as i64, a.id().0],
            )
            .unwrap();
            db.execute(
                "INSERT INTO sent (post, message, step) VALUES (?1, ?2, ?3)",
                params![id, announcement, step.0],
            )
            .unwrap();
        }
        db.execute_batch("COMMIT").unwrap();
        let mut times = Times::new();
        time(&mut times, "answering requests", || {
            ask_for_history(a, b.id(), 0..100);
            take(a, b.say());
        });
        times
    };
    let before = measure(0..100);
    // Half of what one person may have carried is for new messages, so more would leave no room.
    let after = measure(100..if full() { 4_000 } else { 1_000 });
    compare("old announcements", &before, &after, 4);
}

/// A member with an altered app can name the same made-up messages again and again.
#[test]
fn many_messages_after_someone_is_back_do_not_slow_down_finding_what_is_missing() {
    let _turn = take_turns();
    let mut group = community(2);
    let [a, b] = &mut group[..] else {
        unreachable!()
    };
    take(a, b.say());
    a.engine.heard_someone().unwrap();
    a.engine.clock_offset += 20 * 24 * 60 * 60;
    a.engine.compare_clocks(&[a.engine.now()]).unwrap();
    a.engine.heard_someone().unwrap();
    let many = if full() { 10_000 } else { 4_000 };
    let mut measure = |ids: std::ops::Range<u32>| {
        add_history(a, ids.clone(), true);
        let db = tetherless_store::open(&a.profile.path(), None).unwrap();
        db.execute_batch("BEGIN").unwrap();
        for n in ids {
            let mut tag = [7; 32];
            tag[..4].copy_from_slice(&n.to_be_bytes());
            for made_up in 200..208u8 {
                let insert = "INSERT INTO follows (before, tag) VALUES (?1, ?2)";
                db.execute(insert, params![[made_up; 32], tag]).unwrap();
            }
        }
        db.execute_batch("COMMIT").unwrap();
        // Another minute, or it would only remember.
        let mut times = Times::new();
        time(&mut times, "finding what is missing", || {
            a.engine.clock_offset += 60;
            let missed = a.engine.missed().unwrap();
            assert_eq!(missed.len(), 1);
        });
        times
    };
    let before = measure(0..many / 8);
    let after = measure(many / 8..many);
    // It reads each of them, so eight times as many may take eight times as long, or a bit more.
    compare("messages since they are back", &before, &after, 20);
}
