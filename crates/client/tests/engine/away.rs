//! Messages that wait for someone, what was missed while away, and members who are away for months.

use super::*;

const MINUTE: u64 = 60;

fn is_waiting(p: &Peer, text: &str) -> bool {
    let all = p.engine.messages().unwrap();
    let message = all.iter().find(|m| m.text == text).unwrap();
    message.carried && !message.held
}

/// Time passes for these people, and their apps clean up each day as they do when they are open. They
/// stay in touch, so nobody thinks that their clock is wrong. That happens if it jumps by more than a
/// day, and real seconds pass here too.
fn days_pass(group: &mut [&mut Peer], days: u64) {
    for _ in 0..2 * days {
        for p in group.iter_mut() {
            p.engine.clock_offset += DAY / 2;
            p.engine.expire().unwrap();
        }
    }
}

/// Everyone swaps what they have, and says what they stored.
fn swap(group: &mut [&mut Peer]) {
    sync(group);
    for i in 0..group.len() {
        for j in (0..group.len()).filter(|j| *j != i) {
            let [a, b] = group.get_disjoint_mut([i, j]).unwrap();
            give_addresses(a, b);
            for post in copies(a) {
                let copy = a.engine.carried(post).unwrap().unwrap();
                if let Ok(Some(stored)) = b.engine.receive(copy) {
                    a.confirmed(stored);
                }
            }
        }
    }
}

/// As the app does every few seconds while another member is connected.
fn meet(group: &mut [&mut Peer]) {
    swap(group);
    let all: BTreeSet<MemberId> = group.iter().map(|p| p.id()).collect();
    for p in group.iter_mut() {
        let now = p.engine.now();
        p.engine.compare_clocks(&[now]).unwrap();
        p.engine.heard_someone().unwrap();
        p.engine.expire().unwrap();
        p.engine.send_waiting().unwrap();
        let others = all.iter().copied().filter(|m| *m != p.id()).collect();
        p.engine.note_presence(&others).unwrap();
    }
    swap(group);
}

/// Each post that carries one of our own unconfirmed messages.
fn copies(p: &Peer) -> Vec<PostId> {
    p.engine.unconfirmed_posts().unwrap()
}

#[test]
fn a_message_waits_for_months_until_someone_is_there() {
    for changes_keys in [false, true] {
        let [mut a, mut b, mut c, mut d] = four();
        a.say("is anyone there?");
        // Alice is alone, and the others change the group without her.
        days_pass(&mut [&mut a], 100);
        for p in [&mut b, &mut c, &mut d] {
            p.engine.clock_offset = 100 * DAY;
            p.engine.expire().unwrap();
        }
        if changes_keys {
            b.engine.remove(d.id()).unwrap();
            sync(&mut [&mut b, &mut c]);
        }
        assert!(is_waiting(&a, "is anyone there?"));
        assert!(
            copies(&a).is_empty(),
            "nothing is encrypted again for nobody"
        );
        meet(&mut [&mut a, &mut b, &mut c]);
        for p in [&b, &c] {
            assert_eq!(p.texts(), ["is anyone there?"], "once");
        }
        assert!(!is_waiting(&a, "is anyone there?"), "delivered");
        days_pass(&mut [&mut a, &mut b, &mut c], 10);
        meet(&mut [&mut a, &mut b, &mut c]);
        assert!(copies(&a).is_empty(), "and never sent again");
        assert!(!d.texts().contains(&"is anyone there?".into()) || !changes_keys);
    }
}

/// Otherwise every look would cost everyone another copy.
#[test]
fn a_message_that_others_can_still_get_is_not_encrypted_again() {
    let [mut a, mut b, ..] = four();
    a.say("hello");
    for day in 0..7 {
        let before = copies(&a);
        a.engine.send_waiting().unwrap();
        a.engine.send_waiting().unwrap();
        assert_eq!(copies(&a), before, "on day {day}");
        assert_eq!(before.len(), 1);
        a.engine.clock_offset += DAY - MINUTE;
        a.engine.expire().unwrap();
    }
    days_pass(&mut [&mut a], 1);
    for _ in 0..3 {
        a.engine.send_waiting().unwrap();
        assert_eq!(copies(&a).len(), 1, "one new copy");
    }
    give(&a, &mut b);
    assert_eq!(b.texts(), ["hello"]);
}

/// Nobody has the keys from when they were alone. Whoever joins can read what is waiting.
#[test]
fn what_someone_wrote_alone_goes_to_the_first_who_joins() {
    let [mut a, mut b] = [1, 2].map(Peer::new);
    a.engine.create_community().unwrap();
    a.say("welcome, whoever you are");
    a.engine.send_waiting().unwrap();
    assert_eq!(copies(&a).len(), 1);
    admit(&mut a, &mut [&mut b]);
    assert!(b.texts().is_empty());
    meet(&mut [&mut a, &mut b]);
    assert_eq!(b.texts(), ["welcome, whoever you are"]);
    assert_eq!(a.texts().len(), 1);
}

#[test]
fn what_waits_in_a_deleted_channel_is_not_sent_until_it_is_back() {
    let [mut a, mut b, ..] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b]);
    say_in(&mut a, plans, "waiting");
    a.engine.clock_offset += 120 * MINUTE;
    a.engine.delete_channel(plans).unwrap();
    days_pass(&mut [&mut a, &mut b], 6);
    // Only the copy is gone by then, not yet the channel.
    a.engine.clock_offset += DAY - 60 * MINUTE;
    a.engine.expire().unwrap();
    assert!(copies(&a).is_empty());
    a.engine.send_waiting().unwrap();
    assert!(copies(&a).is_empty());
    a.engine.restore_channel(plans).unwrap();
    a.engine.expire().unwrap();
    give(&a, &mut b);
    meet(&mut [&mut a, &mut b]);
    let texts = b.engine.messages_in(plans).unwrap();
    assert_eq!(texts.len(), 1);
}

/// Bob's removal of Dave lost. What he wrote after it must not reach Dave, but waits until he is gone.
#[test]
fn a_waiting_message_does_not_reach_someone_its_author_had_removed() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![]).unwrap();
    b.engine.remove(d.id()).unwrap();
    b.say("without Dave");
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c, &d]);
    days_pass(&mut [&mut a, &mut b, &mut c, &mut d], 8);
    meet(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(d.texts().is_empty() && c.texts().is_empty());
    assert!(is_waiting(&b, "without Dave"));
    a.engine.remove(d.id()).unwrap();
    meet(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(c.texts(), ["without Dave"]);
    assert!(d.texts().is_empty());
}

/// Without the note of what was given up, and perhaps without what was sent for a message.
fn as_an_older_version_leaves_it(p: Peer, gone: Option<PostId>) -> Peer {
    let Peer { engine, dir, .. } = p;
    drop(engine);
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute("DELETE FROM meta WHERE name = 'gave_up'", [])
        .unwrap();
    if let Some(post) = gone {
        db.execute("UPDATE posts SET body = NULL WHERE id = ?1", [post.0])
            .unwrap();
    }
    drop(db);
    Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    }
}

/// Years of them would go out at once after the update, and the person was told that they would not.
#[test]
fn what_an_older_version_gave_up_stays_so() {
    let [mut a, mut b, ..] = four();
    a.say("given up");
    days_pass(&mut [&mut a], 8);
    a.say("still being sent");
    let last = a.say_and_find("given up too");
    let offset = a.engine.clock_offset;
    let mut a = as_an_older_version_leaves_it(a, Some(last));
    a.engine.clock_offset = offset;
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    for text in ["given up", "given up too"] {
        assert!(!is_waiting(&a, text));
    }
    assert!(is_waiting(&a, "still being sent"));
    days_pass(&mut [&mut a], 30);
    assert!(
        is_waiting(&a, "still being sent"),
        "this one waits for good"
    );
    a.say("new");
    b.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b]);
    assert_eq!(sorted(b.texts()), ["new", "still being sent"]);
    assert!(!is_waiting(&a, "given up"));
}

/// Someone who was alone for long may have thousands. New messages still get through.
#[test]
fn thousands_of_waiting_messages_go_out_in_turns() {
    let [mut a, mut b, ..] = four();
    // More than it looks at in one go.
    for n in 0..1_050 {
        a.say(&n.to_string());
    }
    a.engine.clock_offset = 8 * DAY;
    b.engine.clock_offset = 8 * DAY;
    a.engine.compare_clocks(&[a.engine.now()]).unwrap();
    a.engine.expire().unwrap();
    assert!(copies(&a).is_empty());
    for expected in [200, 400, 600] {
        a.engine.send_waiting().unwrap();
        assert_eq!(copies(&a).len(), expected);
    }
    // It starts again with those that need nothing now.
    let mut a = a.restart();
    a.engine.clock_offset = 8 * DAY;
    for _ in 0..10 {
        a.engine.send_waiting().unwrap();
    }
    assert_eq!(copies(&a).len(), 1_050, "each of them once");
    give(&a, &mut b);
    assert_eq!(b.texts().len(), 1_050);
}

/// Bob was away for this long. Alice and Carol wrote on the first day and on the last.
fn back_after(days: u64) -> [Peer; 3] {
    let [mut a, mut b, mut c, _d] = four();
    meet(&mut [&mut a, &mut b, &mut c]);
    a.say("before");
    meet(&mut [&mut a, &mut b, &mut c]);
    a.say("while he was away");
    sync(&mut [&mut a, &mut c]);
    let first = copies(&a)[0];
    a.confirmed(first);
    days_pass(&mut [&mut a, &mut c], days);
    c.say("lately");
    sync(&mut [&mut a, &mut c]);
    b.engine.clock_offset = a.engine.clock_offset;
    [a, b, c]
}

fn later(p: &mut Peer, seconds: u64) {
    p.engine.clock_offset += seconds;
}

#[test]
fn someone_who_was_away_is_told_from_when_messages_are_missing() {
    let [mut a, mut b, mut c] = back_after(20);
    meet(&mut [&mut a, &mut b, &mut c]);
    assert_eq!(b.texts(), ["before", "lately"], "the other one is gone");
    assert!(b.engine.missed().unwrap().is_empty(), "it may still come");
    later(&mut b, 2 * MINUTE);
    let lately = b.engine.messages().unwrap()[1].sent;
    assert_eq!(b.engine.missed().unwrap(), [(GENERAL, lately)]);
    for p in [&a, &c] {
        assert!(p.engine.missed().unwrap().is_empty());
    }
    // It stays until they have seen it, also after a restart.
    let offset = b.engine.clock_offset;
    let mut b = b.restart();
    b.engine.clock_offset = offset;
    assert_eq!(b.engine.missed().unwrap().len(), 1);
    b.engine.saw_missed(GENERAL).unwrap();
    assert!(b.engine.missed().unwrap().is_empty());
    later(&mut b, 2 * MINUTE);
    assert!(b.engine.missed().unwrap().is_empty());
}

#[test]
fn nothing_is_said_if_nothing_is_missing() {
    // Everything was still carried.
    let [mut a, mut b, mut c] = back_after(5);
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.texts().len(), 3);
    assert!(b.engine.missed().unwrap().is_empty());

    // Nobody wrote anything meanwhile.
    let [mut a, mut b, ..] = four();
    a.say("before");
    meet(&mut [&mut a, &mut b]);
    days_pass(&mut [&mut a], 20);
    b.engine.clock_offset = a.engine.clock_offset;
    a.say("after");
    meet(&mut [&mut a, &mut b]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.texts(), ["before", "after"]);
    assert!(b.engine.missed().unwrap().is_empty());
}

/// Whoever joined never had what came before. That is not because they were away.
#[test]
fn what_was_sent_before_someone_joined_is_not_missing() {
    let [mut a, mut b, ..] = four();
    a.say("before Eve");
    meet(&mut [&mut a, &mut b]);
    let mut e = Peer::new(5);
    admit(&mut a, &mut [&mut e]);
    b.engine.clock_offset = 2;
    give_steps(&a, &mut b);
    b.say("hello Eve");
    meet(&mut [&mut a, &mut b, &mut e]);
    assert_eq!(e.texts(), ["hello Eve"]);
    days_pass(&mut [&mut a, &mut b], 20);
    e.engine.clock_offset = a.engine.clock_offset;
    a.say("back?");
    meet(&mut [&mut a, &mut b, &mut e]);
    later(&mut e, 2 * MINUTE);
    assert_eq!(e.texts(), ["hello Eve", "back?"]);
    assert!(e.engine.missed().unwrap().is_empty());
}

/// Its author can send it again, if someone asks.
#[test]
fn what_arrives_after_all_is_no_longer_missing() {
    let [mut a, mut b, mut c] = back_after(20);
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.engine.missed().unwrap().len(), 1);
    // As if it had only waited until now.
    let db = tetherless_store::open(a.dir.path(), None);
    drop(db);
    let Peer { engine, dir, .. } = a;
    let offset = engine.clock_offset;
    drop(engine);
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute("UPDATE messages SET held = 0 WHERE text LIKE 'while%'", [])
        .unwrap();
    drop(db);
    let mut a = Peer {
        started: Instant::now(),
        engine: open(&dir),
        dir,
    };
    a.engine.clock_offset = offset;
    a.engine.send_waiting().unwrap();
    give(&a, &mut b);
    assert_eq!(b.texts().len(), 3);
    later(&mut b, 2 * MINUTE);
    assert!(b.engine.missed().unwrap().is_empty());
}

/// They deleted it with the chat, before they came back to the group.
#[test]
fn what_someone_deleted_is_not_missing() {
    let [mut a, mut b, mut c] = back_after(20);
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.engine.missed().unwrap().len(), 1);
    let theirs = tetherless_store::open(a.dir.path(), None).unwrap();
    let find = "SELECT tag FROM messages WHERE text LIKE 'while%'";
    let tag: [u8; 32] = theirs.query_row(find, [], |r| r.get(0)).unwrap();
    let ours = tetherless_store::open(b.dir.path(), None).unwrap();
    ours.execute("INSERT INTO deleted VALUES (?1)", [tag])
        .unwrap();
    later(&mut b, 2 * MINUTE);
    assert!(b.engine.missed().unwrap().is_empty());
}

/// A long time after they are back, a gap has another cause.
#[test]
fn only_what_comes_soon_after_they_are_back_counts() {
    let [mut a, mut b, mut c] = four()
        .into_iter()
        .take(3)
        .collect::<Vec<_>>()
        .try_into()
        .ok()
        .unwrap();
    meet(&mut [&mut a, &mut b, &mut c]);
    days_pass(&mut [&mut a, &mut c], 20);
    b.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b, &mut c]);
    days_pass(&mut [&mut a, &mut b, &mut c], 2);
    // Bob cannot get the first of these.
    a.say("lost");
    give(&a, &mut c);
    c.engine.clock_offset += 2;
    c.say("names it");
    let names_it = c.engine.unconfirmed_posts().unwrap()[0];
    let item = c.engine.carried(names_it).unwrap().unwrap();
    b.engine.receive(item).unwrap();
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.texts(), ["names it"]);
    assert!(b.engine.missed().unwrap().is_empty());
}

/// Days on which these people are online together.
fn together_for(group: &mut [&mut Peer], days: u64) {
    for _ in 0..days {
        days_pass(group, 1);
        meet(group);
    }
}

#[test]
fn the_owner_and_admins_are_asked_about_someone_who_is_away_for_months() {
    let [mut a, mut b, mut c, d] = with_one_admin();
    together_for(&mut [&mut a, &mut b, &mut c], 89);
    for p in [&a, &b, &c] {
        assert!(p.engine.quiet_members().is_empty(), "not yet");
    }
    a.engine.take_events();
    together_for(&mut [&mut a, &mut b, &mut c], 2);
    assert!(a.engine.take_events().contains(&Event::MembersChanged));
    for p in [&a, &b] {
        assert_eq!(p.engine.quiet_members(), [d.id()]);
    }
    assert!(c.engine.quiet_members().is_empty(), "she could do nothing");
    // Nothing flickers when the connection to the relay is lost for a moment.
    a.engine.listening = false;
    a.engine.note_presence(&[b.id()].into()).unwrap();
    assert_eq!(a.engine.quiet_members(), [d.id()]);
    a.engine.listening = true;
    // Only for the one who says so, and not for good.
    a.engine.still_here(d.id()).unwrap();
    assert!(a.engine.quiet_members().is_empty());
    together_for(&mut [&mut a, &mut b, &mut c], 88);
    assert!(a.engine.quiet_members().is_empty());
    assert_eq!(b.engine.quiet_members(), [d.id()]);
    together_for(&mut [&mut a, &mut b, &mut c], 4);
    assert_eq!(a.engine.quiet_members(), [d.id()]);

    let mut d = d;
    d.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(a.engine.quiet_members().is_empty(), "he is back");
}

/// The question would come too late, since an admin's app takes them out by itself.
#[test]
fn nobody_is_asked_about_someone_who_is_leaving() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    together_for(&mut [&mut a, &mut b, &mut c], 91);
    assert_eq!(a.engine.quiet_members(), [d.id()]);
    d.engine.leave(true).unwrap();
    for item in d.engine.leaves_missing_from(&BTreeMap::new()) {
        a.engine.receive(item).unwrap();
    }
    assert!(a.engine.is_member(d.id()) && a.engine.is_leaving(d.id()));
    assert!(a.engine.quiet_members().is_empty());
    a.engine.note_presence(&[b.id()].into()).unwrap();
    assert!(a.engine.quiet_members().is_empty());
}

#[test]
fn someone_who_left_sends_nothing_that_waits() {
    let [_a, _b, _c, mut d] = four();
    d.say("nobody was there");
    d.engine.leave(true).unwrap();
    d.engine.clock_offset = 8 * DAY;
    d.engine.expire().unwrap();
    d.engine.take_outbox();
    d.engine.send_waiting().unwrap();
    d.engine.note_presence(&BTreeSet::new()).unwrap();
    assert!(d.engine.take_outbox().is_empty());
}

/// Only the owner can remove an admin, and nobody the owner.
#[test]
fn nobody_is_asked_about_someone_they_could_not_remove() {
    let [a, mut b, c, mut d] = four();
    together_for(&mut [&mut b, &mut d], 100);
    assert!(b.engine.quiet_members().is_empty());
    let [mut a2, b2, mut c2, _] = four();
    together_for(&mut [&mut a2, &mut c2], 100);
    assert!(a2.engine.quiet_members().contains(&b2.id()));
    drop((a, c));
}

/// Alice and Dave are never online at the same time, and Dave never writes. Carol sees them both.
#[test]
fn someone_who_is_only_online_at_other_times_is_not_asked_about() {
    let [mut a, _b, mut c, mut d] = with_one_admin();
    for _ in 0..100 {
        days_pass(&mut [&mut a, &mut c, &mut d], 1);
        meet(&mut [&mut d, &mut c]);
        meet(&mut [&mut c, &mut a]);
    }
    assert!(!a.engine.quiet_members().contains(&d.id()));
    // His address is signed again once a week, not each time.
    let date = |p: &Peer| p.engine.address_dates().unwrap()[&d.id()];
    let age = a.engine.now() - date(&a);
    assert!(age <= 8 * DAY, "{age}");
    assert_eq!(date(&a), date(&c));
}

#[test]
fn an_address_is_signed_again_once_a_week() {
    let [mut a, mut b, ..] = four();
    let mut dates = BTreeSet::new();
    for _ in 0..28 {
        together_for(&mut [&mut a, &mut b], 1);
        dates.insert(a.engine.address_date().unwrap().unwrap());
        let known = b.engine.address_dates().unwrap()[&a.id()];
        assert_eq!(Some(known), a.engine.address_date().unwrap());
    }
    assert!((4..=5).contains(&dates.len()), "{dates:?}");
    let contact = b.engine.contacts().unwrap();
    let alice = contact.iter().find(|c| c.member == a.id()).unwrap();
    assert_eq!(alice.endpoint, [1; 32], "it is the same address");
    // It is told like any other afterwards.
    let offset = a.engine.clock_offset;
    let mut a = a.restart();
    a.engine.clock_offset = offset;
    a.engine.set_address([1; 32], RELAY.into()).unwrap();
    assert_eq!(a.engine.address_date().unwrap(), dates.last().copied());
}

/// Alice was away herself, so she cannot know. She hears it from the others first.
#[test]
fn whoever_was_away_themselves_is_not_asked_at_once() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    together_for(&mut [&mut a, &mut b, &mut c, &mut d], 5);
    together_for(&mut [&mut b, &mut d], 100);
    a.engine.clock_offset = b.engine.clock_offset;
    // Carol was away just as long, and is the only one Alice meets at first.
    c.engine.clock_offset = b.engine.clock_offset;
    meet(&mut [&mut a, &mut c]);
    assert!(a.engine.quiet_members().is_empty());
    together_for(&mut [&mut a, &mut b, &mut c], 5);
    assert!(a.engine.quiet_members().is_empty(), "Bob knew about Dave");
}

/// A clock that is years ahead for a while must not make anyone look quiet, or there for ever.
#[test]
fn a_wrong_clock_makes_nobody_look_quiet() {
    let [mut a, mut b, mut c, mut d] = with_one_admin();
    together_for(&mut [&mut a, &mut b, &mut c, &mut d], 5);
    let right = a.engine.clock_offset;
    a.engine.clock_offset = right + 400 * DAY;
    let others: BTreeSet<_> = [b.id(), c.id()].into();
    a.engine.heard_someone().unwrap();
    a.engine
        .compare_clocks(&[b.engine.now(), c.engine.now()])
        .unwrap();
    a.engine.expire().unwrap();
    a.engine.note_presence(&others).unwrap();
    assert!(a.engine.quiet_members().is_empty());
    let signed = a.engine.address_date().unwrap().unwrap();
    assert!(signed <= b.engine.now(), "no date from the wrong clock");
    a.engine.clock_offset = right;

    // Dave's clock is a year ahead, and then he is gone.
    d.engine.clock_offset += 365 * DAY;
    d.engine.compare_clocks(&[d.engine.now()]).unwrap();
    d.engine.expire().unwrap();
    d.say("from the future");
    d.engine.note_presence(&others).unwrap();
    sync(&mut [&mut a, &mut b, &mut c, &mut d]);
    together_for(&mut [&mut a, &mut b, &mut c], 85);
    assert!(a.engine.quiet_members().is_empty());
    together_for(&mut [&mut a, &mut b, &mut c], 10);
    assert_eq!(a.engine.quiet_members(), [d.id()]);
}

/// Everyone's clock was a year ahead, so they said that Dave was still part of the group in the future.
#[test]
fn a_date_from_a_wrong_clock_does_not_last() {
    let [mut a, mut b, mut c, d] = with_one_admin();
    together_for(&mut [&mut a, &mut b, &mut c], 5);
    let right = a.engine.clock_offset;
    for p in [&mut a, &mut b, &mut c] {
        p.engine.clock_offset += 400 * DAY;
    }
    together_for(&mut [&mut a, &mut b, &mut c], 5);
    assert_eq!(a.engine.quiet_members(), [d.id()]);
    a.engine.still_here(d.id()).unwrap();
    for p in [&mut a, &mut b, &mut c] {
        p.engine.clock_offset = right;
    }
    together_for(&mut [&mut a, &mut b, &mut c], 80);
    assert!(a.engine.quiet_members().is_empty());
    together_for(&mut [&mut a, &mut b, &mut c], 20);
    assert_eq!(a.engine.quiet_members(), [d.id()]);
}

/// The app was installed and opened ten days before the invite was used.
#[test]
fn someone_new_is_not_welcomed_back() {
    let [mut a, mut b, ..] = four();
    let mut e = Peer::new(9);
    e.engine.expire().unwrap();
    days_pass(&mut [&mut a, &mut b, &mut e], 10);
    a.say("before Eve");
    meet(&mut [&mut a, &mut b]);
    admit(&mut a, &mut [&mut e]);
    let now = e.engine.now();
    e.engine.compare_clocks(&[now]).unwrap();
    e.engine.heard_someone().unwrap();
    give_steps(&a, &mut b);
    a.say("welcome Eve");
    meet(&mut [&mut a, &mut b, &mut e]);
    later(&mut e, 2 * MINUTE);
    assert_eq!(e.texts(), ["welcome Eve"]);
    assert!(
        e.engine.missed().unwrap().is_empty(),
        "{:?}",
        e.engine.missed()
    );
}

/// Eve joined, chatted for 20 minutes, and came back after 20 days. Nobody wrote anything meanwhile.
#[test]
fn what_came_just_before_they_left_counts_as_seen() {
    let [mut a, mut b, ..] = four();
    a.say("before Eve");
    meet(&mut [&mut a, &mut b]);
    let mut e = Peer::new(9);
    e.engine.expire().unwrap();
    admit(&mut a, &mut [&mut e]);
    e.engine.heard_someone().unwrap();
    for p in [&mut a, &mut b, &mut e] {
        later(p, 20 * MINUTE);
    }
    give_steps(&a, &mut b);
    b.say("hello Eve");
    meet(&mut [&mut a, &mut b, &mut e]);
    assert_eq!(e.texts(), ["hello Eve"]);
    later(&mut e, 2 * MINUTE);
    assert!(e.engine.missed().unwrap().is_empty());
    days_pass(&mut [&mut a, &mut b], 20);
    e.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b, &mut e]);
    later(&mut e, 2 * MINUTE);
    assert!(
        e.engine.missed().unwrap().is_empty(),
        "{:?}",
        e.engine.missed()
    );
}

/// Dave's clock was a year ahead for one start. He is there every day, but never with Alice.
#[test]
fn a_clock_that_was_ahead_once_does_not_hide_someone() {
    let [mut a, _b, mut c, mut d] = with_one_admin();
    together_for(&mut [&mut a, &mut c, &mut d], 3);
    let right = d.engine.clock_offset;
    d.engine.clock_offset = right + 365 * DAY;
    d.engine.set_address([44; 32], RELAY.into()).unwrap();
    d.engine.clock_offset = right;
    for _ in 0..100 {
        days_pass(&mut [&mut a, &mut c, &mut d], 1);
        meet(&mut [&mut d, &mut c]);
        meet(&mut [&mut c, &mut a]);
    }
    assert!(!a.engine.quiet_members().contains(&d.id()));
}

/// The notice was not closed, and the next long break had nothing missing.
#[test]
fn a_second_time_away_does_not_hide_the_first() {
    let [mut a, mut b, mut c] = back_after(20);
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.engine.missed().unwrap().len(), 1);
    for p in [&mut a, &mut c] {
        later(p, 2 * MINUTE);
    }
    days_pass(&mut [&mut a, &mut c], 8);
    b.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    assert_eq!(b.engine.missed().unwrap().len(), 1);
}

/// Nobody had written in "plans" since before Eve joined, until she was back.
#[test]
fn a_channel_that_was_quiet_since_they_joined_misses_nothing() {
    let [mut a, mut b, ..] = four();
    let plans = a.engine.make_channel("plans").unwrap();
    sync(&mut [&mut a, &mut b]);
    say_in(&mut a, plans, "before Eve");
    meet(&mut [&mut a, &mut b]);
    let mut e = Peer::new(9);
    admit(&mut a, &mut [&mut e]);
    for _ in 0..3 {
        for p in [&mut a, &mut b, &mut e] {
            later(p, 2 * 60 * MINUTE);
        }
        meet(&mut [&mut a, &mut b, &mut e]);
    }
    days_pass(&mut [&mut a, &mut b], 20);
    e.engine.clock_offset = a.engine.clock_offset;
    say_in(&mut a, plans, "after");
    meet(&mut [&mut a, &mut b, &mut e]);
    later(&mut e, 2 * MINUTE);
    assert!(
        e.engine.missed().unwrap().is_empty(),
        "{:?}",
        e.engine.missed()
    );
}

/// It was made while Bob was away, so he cannot have seen anything there.
#[test]
fn what_is_missing_in_a_channel_made_meanwhile_is_noticed() {
    let [mut a, mut b, mut c] = back_after(20);
    let plans = a.engine.make_channel("plans").unwrap();
    say_in(&mut a, plans, "gone");
    give_steps(&a, &mut c);
    meet(&mut [&mut a, &mut c]);
    days_pass(&mut [&mut a, &mut c], 10);
    say_in(&mut a, plans, "still there");
    b.engine.clock_offset = a.engine.clock_offset;
    meet(&mut [&mut a, &mut b, &mut c]);
    later(&mut b, 2 * MINUTE);
    let missed = b.engine.missed().unwrap();
    assert!(missed.iter().any(|(id, _)| *id == plans), "{missed:?}");
}

/// Carol had confirmed it when Bob updated. Then that turned out not to count.
#[test]
fn what_was_delivered_before_an_update_can_still_be_sent_again() {
    let [mut a, mut b, mut c, mut d] = four();
    a.engine.set_admins(vec![]).unwrap();
    b.engine.remove(d.id()).unwrap();
    b.say("without Dave");
    give(&b, &mut c);
    let post = copies(&b)[0];
    b.confirmed(post);
    let mut b = as_an_older_version_leaves_it(b, None);
    b.engine.set_address([2; 32], RELAY.into()).unwrap();
    for _ in 0..3 {
        sync(&mut [&mut a, &mut b, &mut c, &mut d]);
        if a.engine.needs_repair().unwrap() {
            a.engine.repair().unwrap();
        }
    }
    assert_together(&[&a, &b, &c, &d]);
    days_pass(&mut [&mut a, &mut b, &mut c, &mut d], 8);
    meet(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert!(is_waiting(&b, "without Dave") && a.texts().is_empty());
    a.engine.remove(d.id()).unwrap();
    meet(&mut [&mut a, &mut b, &mut c, &mut d]);
    assert_eq!(a.texts(), ["without Dave"]);
}
