use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};

use iroh::{RelayMap, test_utils::run_relay_server};
use serde_json::Value;
use tempfile::TempDir;
use tetherless_client::{
    Engine, Event, ForMe, Item, Marks, Needs, Node, Profile, picture,
    show::{mention, short},
};
use tetherless_core::{ChannelId, Header};
use tetherless_crypto::{Invite, Payload};
use tetherless_net::{Net, Relays};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

use crate::again;
use crate::emoji::{self, Emoji, RECENT};
use crate::locked::{ALWAYS, Access, Asks};
use crate::notify::{
    self, Background, Change, Closes, Colours, Count, MOST_DIM, OnX, QUIET, Said, Settings, Shows,
    Step, Unread, Watch, closes,
};
use crate::place::{self, Area, Monitor, Place, Track};
use crate::view::{
    self, Chat, Company, Group, Link,
    MemberChange::{Demote, Promote, Remove},
    PAGE, State, home,
};

const GENERAL: ChannelId = ChannelId::GENERAL;
const SHORT: Duration = Duration::from_millis(500);

fn chat(node: &Node, around: Option<i64>) -> Result<Chat, tetherless_client::Error> {
    crate::view::chat(node, GENERAL, around, 0)
}

async fn open(dir: &TempDir, relays: &RelayMap) -> Node {
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_with(dir.path(), None, marks).unwrap();
    Node::start(engine, Relays::Test(relays.clone()))
        .await
        .unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
        sleep(Duration::from_millis(50)).await;
    }
}

fn texts(node: &Node) -> Vec<String> {
    chat(node, None)
        .unwrap()
        .lines
        .into_iter()
        .map(|l| l.text)
        .collect()
}

fn last_state(node: &Node) -> Option<State> {
    chat(node, None).unwrap().lines.last().unwrap().state
}

#[tokio::test(flavor = "multi_thread")]
async fn two_windows_chat() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let a = open(&at_a, &relays).await;
    let b = open(&at_b, &relays).await;

    let alone = home(&a).unwrap();
    assert!(alone.problem.unwrap().contains("not in a group"));
    assert!(!alone.can_write && alone.people.is_empty());

    until("a relay", || home(&a).unwrap().on_relay).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let invite = a.with(|e| e.create_invite()).unwrap();
    b.join(&invite).await.unwrap();
    let bob = b.with(|e| e.me());
    a.with(|e| e.set_name(bob, "Bo\u{202e}b\n\tB.")).unwrap();
    until("both connected", || {
        let links = |n: &Node| {
            home(n)
                .unwrap()
                .people
                .get(1)
                .map(|p| p.link == Link::Relay)
        };
        links(&a) == Some(true) && links(&b) == Some(true)
    })
    .await;

    let seen = home(&a).unwrap();
    assert!(seen.can_write && seen.problem.is_none());
    let names: Vec<_> = seen.people.iter().map(|p| p.name.trim()).collect();
    assert_eq!(
        names,
        ["You", "Bob  B."],
        "a name cannot turn or shift text"
    );
    assert_eq!(seen.people[0].role, Some("owner"));
    assert_eq!(seen.people[1].role, None);

    a.send("one\u{202e}\u{7}\ntwo\t3").unwrap();
    until("it arrives", || texts(&b) == ["one\ntwo\t3"]).await;
    until("a hears so", || last_state(&a) == Some(State::Reached)).await;
    assert_eq!(last_state(&b), None, "only our own messages have a state");
    b.send("back").unwrap();
    until("the answer", || texts(&a) == ["one\ntwo\t3", "back"]).await;

    // What each has not read. Their own messages are not among that.
    let new = |n: &Node, around| {
        let shown = chat(n, around).unwrap();
        let text = |number| shown.lines.iter().find(|l| l.number == number).unwrap();
        let new = shown.news.as_ref()?;
        assert!(shown.read < new.first);
        Some((text(new.first).text.clone(), new.last, new.below))
    };
    let (_, last, below) = new(&b, None).unwrap();
    assert_eq!(new(&a, None).unwrap().0, "back");
    assert_eq!(
        (new(&b, None).unwrap().0.as_str(), below),
        ("one\ntwo\t3", 0)
    );
    b.with(|e| e.read_up_to(GENERAL, last)).unwrap();
    assert_eq!(new(&b, None), None);
    assert_eq!(chat(&b, None).unwrap().read, last);

    // One window closes, and the other writes meanwhile.
    b.stop().await;
    until("b is gone", || {
        home(&a).unwrap().people[1].link == Link::Off
    })
    .await;
    a.send("while you were out").unwrap();
    assert_eq!(last_state(&a), Some(State::Waiting));
    let b = open(&at_b, &relays).await;
    assert_eq!(texts(&b)[..2], ["one\ntwo\t3", "back"], "history was saved");
    until("the missed message", || texts(&b).len() == 3).await;
    until("a hears so", || last_state(&a) == Some(State::Reached)).await;

    // A clock that is an hour ahead must not make a message look like it came from the future.
    b.with(|e| e.clock_offset = 3600);
    b.send("from the future").unwrap();
    until("it arrives", || texts(&a).len() == 4).await;
    let marked = |n: &Node| -> Vec<bool> {
        let lines = chat(n, None).unwrap().lines;
        lines.iter().map(|l| l.clocks_differ).collect()
    };
    assert_eq!(marked(&a), [false, false, false, true]);
    assert_eq!(
        marked(&b),
        [false; 4],
        "it arrived there when it was written"
    );

    // Removed: the page gets nothing from the group any more.
    a.with(|e| e.remove(bob)).unwrap();
    until("b is told", || !home(&b).unwrap().can_write).await;
    assert!(
        home(&b)
            .unwrap()
            .problem
            .unwrap()
            .contains("no longer in this group")
    );
    assert!(texts(&b).is_empty());
    let out = home(&b).unwrap();
    assert!(out.people.is_empty() && out.deletes_at.is_some());
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_chat_loads_a_page_at_a_time() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    a.with(|e| e.create_community()).unwrap();
    let last = 4 * PAGE;
    for n in 0..=last {
        a.send(&n.to_string()).unwrap();
    }
    // However far up they go, the window never gets the whole chat.
    let mut around = None;
    for (first, length, older, newer) in [
        (3 * PAGE + 1, PAGE, true, false),
        (2 * PAGE + 1, 2 * PAGE, true, false),
        (PAGE + 1, 2 * PAGE + 1, true, true),
        (1, 2 * PAGE + 1, true, true),
        (0, PAGE + 2, false, true),
    ] {
        let shown = chat(&a, around).unwrap();
        assert_eq!(shown.lines[0].text, first.to_string());
        assert_eq!(shown.lines.len(), length);
        assert_eq!((shown.older, shown.newer), (older, newer));
        around = Some(shown.lines[0].number);
    }
    a.stop().await;
}

/// Only part of the chat is in the window, but the button counts all that is new.
#[tokio::test(flavor = "multi_thread")]
async fn new_messages_beyond_what_is_loaded_are_counted() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    a.with(|e| e.create_community()).unwrap();
    for n in 0..PAGE + 5 {
        a.send(&n.to_string()).unwrap();
    }
    a.stop().await;
    // As if someone else had written them.
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute("UPDATE messages SET author = zeroblob(32)", [])
        .unwrap();
    drop(db);
    let a = open(&dir, &relays).await;
    let first = chat(&a, None).unwrap().news.unwrap().first;
    assert_eq!(chat(&a, None).unwrap().news.unwrap().below, 0);
    let shown = chat(&a, Some(first)).unwrap();
    assert_eq!(shown.lines[0].number, first);
    assert_eq!((shown.lines.len(), shown.newer), (PAGE + 1, true));
    assert_eq!(shown.news.unwrap().below, 4);

    // The window has read some, and that could not be saved.
    let ahead = crate::view::chat(&a, ChannelId::GENERAL, Some(first), first + 1).unwrap();
    assert_eq!(
        (ahead.read, ahead.news.unwrap().first),
        (first + 1, first + 2)
    );
    let older = crate::view::chat(&a, ChannelId::GENERAL, None, 0).unwrap();
    assert_eq!(older.news.unwrap().first, first);
    a.stop().await;
}

/// Otherwise people learn to ignore the one warning that matters.
#[tokio::test(flavor = "multi_thread")]
async fn a_warning_is_shown_once_and_goes_away() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    a.with(|e| e.create_community()).unwrap();
    let marks = dir.path().join("marks");
    let mark = std::fs::read_dir(&marks)
        .unwrap()
        .map(|f| f.unwrap().path())
        .find(|p| p.extension().is_none())
        .unwrap();
    // Takes the place of the file that the mark is written to first.
    let in_the_way = mark.with_extension("new");
    for _ in 0..2 {
        assert!(home(&a).unwrap().notices.is_empty());
        std::fs::create_dir(&in_the_way).unwrap();
        a.send("hello").unwrap();
        let notices = home(&a).unwrap().notices;
        assert_eq!(notices.len(), 1);
        assert!(notices[0].starts_with("Nothing can be sent"));
        std::fs::remove_dir(&in_the_way).unwrap();
        until("it works again", || home(&a).unwrap().notices.is_empty()).await;
    }
    a.stop().await;
}

/// Someone else may be changing the group too, and neither would hear of it.
#[tokio::test(flavor = "multi_thread")]
async fn the_group_is_not_changed_while_nobody_is_there() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let make = |node: &Node, name: &str| {
        view::change_group(node, |node| node.with(|e| e.make_channel(name)))
    };
    make(&a, "alone in the group").unwrap();
    assert_eq!(home(&a).unwrap().company, Company::Enough);

    let b = open(&dirs[1], &relays).await;
    let c = open(&dirs[2], &relays).await;
    // The second one gets in while only the inviter is there.
    for (node, stays) in [(&b, false), (&c, true)] {
        let (_, text) = view::invite(&a).unwrap();
        node.join(&Invite::from_text(&text).unwrap()).await.unwrap();
        until("both know each other", || {
            [&a, node]
                .iter()
                .all(|n| home(n).unwrap().company == Company::Enough)
        })
        .await;
        if !stays {
            // So that the one who joins now has to do without them.
            a.with(|e| e.set_admins(vec![b.with(|e| e.me())])).unwrap();
        }
    }
    until("b knows c", || home(&b).unwrap().people.len() == 3).await;
    make(&a, "together").unwrap();
    until("they hear of it", || {
        [&b, &c]
            .iter()
            .all(|n| home(n).unwrap().channels.len() == 3)
    })
    .await;
    c.stop().await;
    b.stop().await;
    until("a is alone", || {
        home(&a).unwrap().company == Company::Nobody
    })
    .await;
    let before = a.with(|e| e.log_tip());
    let refused = make(&a, "too early").unwrap_err();
    assert!(view::why_not(&refused).starts_with("You are not connected to anyone"));
    let cara = home(&a).unwrap().people.pop().unwrap().id;
    let remove = |n: &Node| view::change_member(n, &cara, Remove, false);
    assert!(view::change_group(&a, remove).is_err());
    assert_eq!(a.with(|e| e.log_tip()), before, "nothing was changed");

    // Only after a start, since those they have heard from before have told them what they know.
    a.stop().await;
    let a = open(&dirs[0], &relays).await;
    let c = open(&dirs[2], &relays).await;
    until("no admin yet", || {
        home(&a).unwrap().company == Company::NoAdmin
    })
    .await;
    make(&a, "it may be urgent").unwrap();
    let b = open(&dirs[1], &relays).await;
    until("the admin is there", || {
        home(&a).unwrap().company == Company::Enough
    })
    .await;
    b.stop().await;
    until("b is gone", || a.connected().len() == 1).await;
    assert_eq!(home(&a).unwrap().company, Company::Enough);
    a.stop().await;
    c.stop().await;
}

/// What a person clicks goes through that, and what the app does by itself does not.
#[test]
fn every_button_that_changes_the_group_asks_who_is_there() {
    let main: String = include_str!("main.rs").split_whitespace().collect();
    for name in ["make", "rename", "delete", "restore"] {
        let command = main.split(&format!("asyncfn{name}_channel(")).nth(1);
        let command = command.unwrap().split("asyncfn").next().unwrap();
        assert!(command.contains("view::change_group("), "{name}");
    }
    let member = main.split("asyncfnchange_member(").nth(1).unwrap();
    let member = member.split("asyncfn").next().unwrap();
    assert!(member.contains("view::change_group("));
}

/// A wrong clock can delete things too early, so it must not go unnoticed.
#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_clock_is_noticed() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    let b = open(&dirs[1], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let (_, text) = view::invite(&a).unwrap();
    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("a friend", || home(&a).unwrap().company == Company::Enough).await;
    assert!(home(&a).unwrap().notices.is_empty());
    a.with(|e| e.clock_offset = 3600);
    let bob = b.with(|e| short(e.me()));
    until("a warning that names him", || {
        let notices = home(&a).unwrap().notices;
        notices.len() == 1
            && notices[0].contains(&bob)
            && notices[0].contains("One of the two clocks")
    })
    .await;

    let c = open(&dirs[2], &relays).await;
    let (_, text) = view::invite(&a).unwrap();
    c.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("two friends agree", || {
        let notices = home(&a).unwrap().notices;
        notices.len() == 1 && notices[0].starts_with("Your PC\u{2019}s clock looks wrong")
    })
    .await;
    // It goes as soon as they put it right.
    a.with(|e| e.clock_offset = 0);
    assert!(home(&a).unwrap().notices.is_empty());
    a.stop().await;
    b.stop().await;
    c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_is_said_until_there_is_space() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 2].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    let b = open(&dirs[1], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let (_, text) = view::invite(&a).unwrap();
    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("a friend", || home(&a).unwrap().company == Company::Enough).await;
    assert!(home(&a).unwrap().notices.is_empty());
    a.with(|e| e.limit_space(Some(0))).unwrap();
    for _ in 0..20 {
        b.send(&"x".repeat(4000)).unwrap();
    }
    let said = || {
        let notices = home(&a).unwrap().notices;
        notices.iter().any(|n| n.contains("Is the disk full?"))
    };
    until("a warning", said).await;
    // It goes although nobody sends anything any more.
    b.stop().await;
    a.with(|e| e.limit_space(None)).unwrap();
    until("no warning", || !said()).await;
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn comparing_safety_numbers() {
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e
    });
    a.create_community().unwrap();
    let join = |by: &mut Engine, who: &mut Engine| {
        let invite = by.create_invite().unwrap();
        let package = who.start_join(&invite).unwrap();
        let asked = by.check_join(who.me(), &invite.secret, &package).unwrap();
        by.admit(vec![asked]).unwrap();
        for step in by.steps_missing_from(&who.step_ids().unwrap()).unwrap() {
            who.receive(step).unwrap();
        }
    };
    join(&mut a, &mut b);
    a.set_admins(vec![b.me()]).unwrap();
    for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
        b.receive(step).unwrap();
    }
    join(&mut b, &mut c);
    for step in b.steps_missing_from(&a.step_ids().unwrap()).unwrap() {
        a.receive(step).unwrap();
    }
    let (bob, cara) = (short(b.me()), short(c.me()));
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let person = |node: &Node, id: &str| {
        let people = home(node).unwrap().people;
        people.into_iter().find(|p| p.id == id).unwrap()
    };
    let node = Node::start(b, Relays::Test(relays.clone())).await.unwrap();
    let alice = home(&node).unwrap().people.into_iter().find(|p| !p.you);
    let theirs = alice.unwrap().number;
    node.stop().await;

    let node = Node::start(a, Relays::Test(relays)).await.unwrap();
    assert_eq!(person(&node, &bob).number, theirs, "both see the same");
    let (number, other) = (theirs.unwrap(), person(&node, &cara).number.unwrap());
    assert!(number.len() == 71 && number != other);
    let me = home(&node).unwrap().people.remove(0);
    assert!(me.you && me.number.is_none());
    let check = |id: &str, number: &str, is| view::set_checked(&node, id, number, is);
    assert!(check(&bob, &other, true).is_err(), "not what was compared");
    assert!(check(&me.id, &number, true).is_err());
    assert!(check("nobody", &number, true).is_err());
    assert!(!person(&node, &bob).checked);
    for is in [true, true, false] {
        check(&bob, &number, is).unwrap();
        assert_eq!(person(&node, &bob).checked, is);
        assert!(!person(&node, &cara).checked);
    }
    assert_eq!(person(&node, &bob).invited, [cara]);
    assert!(me.invited.is_empty() || me.invited == [bob]);
    node.stop().await;
}

/// Keys that should be gone but are not must never go unnoticed.
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_clean_up_is_shown() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    open(&dir, &relays).await.stop().await;
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute_batch(
        "INSERT INTO invites VALUES (randomblob(32), 0);
         CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    drop(db);
    let a = open(&dir, &relays).await;
    until("a warning", || !home(&a).unwrap().notices.is_empty()).await;
    let notices = home(&a).unwrap().notices;
    assert_eq!(notices.len(), 1);
    assert!(notices[0].starts_with("Old messages and keys could not be deleted"));
    a.stop().await;
}

/// The buttons, from making a group to coming back after being removed.
#[tokio::test(flavor = "multi_thread")]
async fn inviting_and_joining() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let a = open(&at_a, &relays).await;
    let b = open(&at_b, &relays).await;
    assert_eq!(home(&a).unwrap().group, Group::None);
    assert!(!home(&a).unwrap().can_invite);
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let alone = home(&a).unwrap();
    assert_eq!((alone.group, alone.can_invite), (Group::In, true));
    assert!(alone.invites.is_empty());

    let (first, _) = view::invite(&a).unwrap();
    let (second, text) = view::invite(&a).unwrap();
    assert_ne!(first.id, second.id);
    let listed = home(&a).unwrap().invites;
    assert_eq!(listed, [first.clone(), second.clone()]);
    let all = serde_json::to_string(&home(&a).unwrap()).unwrap();
    assert!(!all.contains(&text), "the page never gets it");
    view::cancel_invite(&a, &first.id).unwrap();
    view::cancel_invite(&a, &first.id).unwrap();
    assert_eq!(home(&a).unwrap().invites, [second]);

    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("a sees them", || home(&a).unwrap().people.len() == 2).await;
    let seen = home(&a).unwrap();
    assert!(seen.invites.is_empty(), "it was used");
    assert_eq!(seen.people[1].invited_by.as_deref(), Some("You"));
    assert!(!seen.people[1].checked);
    let joined = home(&b).unwrap();
    assert_eq!((joined.group, joined.can_invite), (Group::In, false));
    assert_eq!(
        joined.people[0].invited_by,
        Some(joined.people[1].id.clone())
    );
    let refused = view::why_not(&view::invite(&b).unwrap_err());
    assert!(refused.contains("Only the owner and admins"));

    a.send("welcome").unwrap();
    until("it arrives", || texts(&b) == ["welcome"]).await;
    // A removal cancels what is left, and says so until they have seen it.
    view::invite(&a).unwrap();
    let bob = b.with(|e| e.me());
    a.with(|e| e.set_verified(bob, true)).unwrap();
    assert!(home(&a).unwrap().people[1].checked);
    let before = home(&a).unwrap().rolled;
    a.with(|e| e.remove(bob)).unwrap();
    let after = home(&a).unwrap();
    assert_eq!((after.invites.len(), after.cancelled), (0, 1));
    assert_eq!(after.rolled, before + 1);
    a.with(|e| e.saw_cancelled()).unwrap();
    assert_eq!(home(&a).unwrap().cancelled, 0);
    a.send("just before").unwrap();
    until("b is told", || home(&b).unwrap().group == Group::Removed).await;
    let old = notify::unread(&b).unwrap();
    assert!(
        old.newest > 0 && old.last.is_none(),
        "old if they come back"
    );
    assert_eq!(old.count(), 0);
    let (_, text) = view::invite(&a).unwrap();
    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    let back = home(&b).unwrap();
    assert_eq!((back.group, back.deletes_at), (Group::In, None));

    // The same, after they deleted what they had. What the change did to their own invites is of no
    // use to them any more.
    a.with(|e| e.set_admins(vec![bob])).unwrap();
    until("b is an admin", || home(&b).unwrap().can_invite).await;
    view::invite(&b).unwrap();
    a.with(|e| e.remove(bob)).unwrap();
    until("b is told again", || {
        home(&b).unwrap().group == Group::Removed
    })
    .await;
    assert_eq!(b.with(|e| e.cancelled_invites()).unwrap(), 1);
    assert_eq!(home(&b).unwrap().cancelled, 0);
    b.with(|e| e.delete_group()).unwrap();
    assert_eq!(home(&b).unwrap().group, Group::None);
    until("b hangs up", || b.connected().is_empty()).await;
    let (_, text) = view::invite(&a).unwrap();
    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("a sees them again", || home(&a).unwrap().people.len() == 2).await;
    a.send("hello again").unwrap();
    // "just before" may come too. Nobody was there to get it, so it waited for whoever joins.
    until("it arrives", || {
        texts(&b).last().is_some_and(|text| text == "hello again")
    })
    .await;
    a.stop().await;
    b.stop().await;
}

/// Over real connections: a member leaves and comes back, an admin leaves while the owner is away, and one
/// changes their mind before anyone could take them out.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_and_coming_back() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    let b = open(&dirs[1], &relays).await;
    let c = open(&dirs[2], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    assert!(home(&a).unwrap().is_alone);
    for joiner in [&b, &c] {
        let (_, text) = view::invite(&a).unwrap();
        joiner
            .join(&Invite::from_text(&text).unwrap())
            .await
            .unwrap();
    }
    assert!(!home(&a).unwrap().is_alone);
    a.send("before").unwrap();
    until("it arrives", || {
        texts(&b) == ["before"] && texts(&c) == ["before"]
    })
    .await;
    let bob = b.with(|e| e.me());
    a.with(|e| e.set_admins(vec![bob])).unwrap();
    until("b is an admin", || home(&b).unwrap().can_invite).await;

    c.with(|e| e.leave(true)).unwrap();
    let left = home(&c).unwrap();
    assert_eq!(left.group, Group::Left);
    assert!(!left.can_write && left.people.is_empty() && left.channels.len() == 1);
    assert!(c.send("still here?").is_err());
    until("c is out", || {
        home(&a).unwrap().people.len() == 2 && home(&b).unwrap().people.len() == 2
    })
    .await;
    until("c hears that", || {
        home(&c).unwrap().parting.is_some_and(|p| p.told && p.done)
    })
    .await;
    assert_eq!(texts(&c), ["before"], "they kept it");
    assert_eq!(notify::unread(&c).unwrap().count(), 0);

    let (_, text) = view::invite(&a).unwrap();
    c.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    let back = home(&c).unwrap();
    assert_eq!((back.group, back.parting), (Group::In, None));
    until("everyone sees c", || {
        home(&a).unwrap().people.len() == 3 && home(&b).unwrap().people.len() == 3
    })
    .await;
    c.with(|e| e.leave(false)).unwrap();
    assert!(texts(&c).is_empty());
    until("nothing is left", || home(&c).unwrap().group == Group::None).await;
    until("c is out again", || home(&b).unwrap().people.len() == 2).await;

    // Only the owner's app could take an admin out.
    let (_, text) = view::invite(&a).unwrap();
    c.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    let cara = c.with(|e| e.me());
    a.with(|e| e.set_admins(vec![bob, cara])).unwrap();
    until("c is an admin", || home(&c).unwrap().can_invite).await;
    until("b and c meet", || b.connected().contains(&cara)).await;
    a.stop().await;
    b.with(|e| e.leave(true)).unwrap();
    until("c hears that b leaves", || {
        home(&c).unwrap().people.iter().any(|p| p.leaving)
    })
    .await;
    until("b knows", || home(&b).unwrap().parting.unwrap().told).await;
    let parting = home(&b).unwrap().parting.unwrap();
    assert!(!parting.done && parting.by_owner);
    assert!(home(&b).unwrap().problem.unwrap().contains("owner's app"));
    let (_, text) = view::invite(&c).unwrap();
    b.join(&Invite::from_text(&text).unwrap()).await.unwrap();
    until("b is back", || home(&b).unwrap().can_write).await;
    until("c sees that", || {
        home(&c).unwrap().people.iter().all(|p| !p.leaving)
    })
    .await;
    b.send("I stay").unwrap();
    until("it arrives", || texts(&c).contains(&"I stay".into())).await;
    b.stop().await;
    c.stop().await;
}

/// The step from when they were first let in is no reason to close the page for joining either.
#[test]
fn someone_who_deleted_the_chat_and_is_joining_is_not_in_yet() {
    let dirs = [(); 2].map(|()| TempDir::new().unwrap());
    let [mut a, mut b] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e
    });
    a.create_community().unwrap();
    let mut join = |b: &mut Engine| {
        let invite = a.create_invite().unwrap();
        let package = b.start_join(&invite).unwrap();
        let asked = a.check_join(b.me(), &invite.secret, &package).unwrap();
        a.admit(vec![asked]).unwrap();
        let mut seen = Vec::new();
        for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
            b.receive(step).unwrap();
            seen.push(view::is_out(b));
        }
        if b.was_let_in() && a.is_member(b.me()) {
            a.remove(b.me()).unwrap();
            for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
                b.receive(step).unwrap();
            }
        }
        seen
    };
    assert_eq!(join(&mut b), [true, false]);
    b.delete_group().unwrap();
    assert_eq!(join(&mut b), [true, true, true, false]);
}

/// Steps come one at a time. The first ones are from before they were let in, and "removed" would
/// close the page for joining, which stops it.
#[tokio::test(flavor = "multi_thread")]
async fn someone_who_is_joining_does_not_look_removed() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 2].map(|()| TempDir::new().unwrap());
    let [mut a, mut b] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e
    });
    a.create_community().unwrap();
    let invite = a.create_invite().unwrap();
    let package = b.start_join(&invite).unwrap();
    let asked = a.check_join(b.me(), &invite.secret, &package).unwrap();
    a.admit(vec![asked]).unwrap();
    let steps = a.steps_missing_from(&b.step_ids().unwrap()).unwrap();
    assert_eq!(steps.len(), 2);
    let mut seen = Vec::new();
    for step in steps {
        b.receive(step).unwrap();
        let node = Node::start(b, Relays::Test(relays.clone())).await.unwrap();
        let now = home(&node).unwrap();
        seen.push((now.group, now.can_write));
        if now.group == Group::None {
            let refused = node.with(|e| e.create_community()).unwrap_err();
            assert!(view::why_not(&refused).contains("Choose Join a group"));
        }
        node.stop().await;
        let marks = Marks::Folder(dirs[1].path().join("marks"));
        b = Engine::open_with(dirs[1].path(), None, marks).unwrap();
    }
    assert_eq!(seen, [(Group::None, false), (Group::In, true)]);
}

/// Each of these needs something else from them, so no two may read the same.
#[test]
fn every_reason_for_not_joining_says_what_to_do() {
    use tetherless_client::Error;
    let bad = Invite::from_text("tetherless0:half").unwrap_err();
    let newer = Invite::from_text("tetherless1:whatever").unwrap_err();
    let why = |e: Error, on_relay| view::why_not_joined(&e, on_relay);
    let expected = [
        (why(bad.into(), true), "Copy the whole invite"),
        (why(Error::Expired, true), "has expired"),
        (why(newer.into(), true), "both have the newest version"),
        (why(Error::Refused, true), "already used or cancelled"),
        (
            why(Error::NoAnswer, true),
            "open Tetherless, then click Join again",
        ),
        (
            why(Error::NoAnswer, false),
            "Check your internet connection",
        ),
        (why(Error::NotAdmitted, true), "could not let you in yet"),
        (
            why(tetherless_net::Error::UntrustedRelay.into(), true),
            "does not trust",
        ),
        (why(Error::AlreadyInCommunity, true), "a different group"),
    ];
    for (i, (text, words)) in expected.iter().enumerate() {
        assert!(text.contains(words), "{text}");
        assert!(!text.contains("  "), "{text}");
        assert!(expected[..i].iter().all(|(other, _)| other != text));
    }
}

/// Joining can take a minute, and neither Stop nor closing the window may wait for that.
#[tokio::test]
async fn joining_can_be_stopped() {
    let joining = crate::Joining::default();
    let begun = Notify::new();
    let forever = async {
        begun.notify_one();
        std::future::pending::<()>().await;
    };
    let stop = async {
        begun.notified().await;
        joining.stop.notify_waiters();
    };
    let (stopped, ()) = timeout(SHORT, async { tokio::join!(joining.run(forever), stop) })
        .await
        .expect("it waits");
    assert_eq!(stopped, None);
    // It does not remember that, and only one runs at a time.
    assert_eq!(joining.run(async { 1 }).await, Some(1));
    let _one = joining.one.lock().await;
    assert!(timeout(SHORT, joining.run(async {})).await.is_err());

    // Closing needs a real window, so this checks that it stops joining before it waits.
    let code = include_str!("main.rs");
    let (_, close) = code.split_once("\nfn stop(").unwrap();
    let at = |words| close.find(words).unwrap();
    assert!(at("joining.stop.notify_waiters()") < at("state.stage.write()"));
}

/// Windows must not keep it, and the page and the disk never get it.
#[test]
fn an_invite_stays_private() {
    let main: String = include_str!("main.rs").split_whitespace().collect();
    assert!(main.contains("SetExtWindows::exclude_from_monitoring(set)"));
    assert_eq!(main.matches("clipboard.set()").count(), 1);
    let made = view::Made {
        invite: view::Invited {
            id: "ab".into(),
            number: 1,
            expires: 2,
        },
        copied: true,
    };
    assert_eq!(
        serde_json::to_value(&made).unwrap(),
        serde_json::json!({ "id": "ab", "number": 1, "expires": 2, "copied": true })
    );
}

/// Anything more needs thought, so adding it must fail here first.
#[test]
fn the_window_may_do_very_little() {
    let allowed: Value = serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
    assert_eq!(
        allowed["permissions"],
        serde_json::json!([
            "allow-home",
            "allow-make-profile",
            "allow-unlock",
            "allow-start-again",
            "allow-change-passphrase",
            "allow-pick-backup",
            "allow-save-backup",
            "allow-check-backup",
            "allow-restore",
            "allow-use-this-pc",
            "allow-saw-move",
            "allow-messages",
            "allow-saw-late",
            "allow-read-up-to",
            "allow-send",
            "allow-make-channel",
            "allow-rename-channel",
            "allow-delete-channel",
            "allow-restore-channel",
            "allow-mute-channel",
            "allow-saw-missed",
            "allow-still-here",
            "allow-unsent",
            "allow-close",
            "allow-set-my-name",
            "allow-open-picture",
            "allow-set-my-picture",
            "allow-picture",
            "allow-set-nickname",
            "allow-leave-group",
            "allow-delete-kept-chat",
            "allow-delete-group",
            "allow-make-group",
            "allow-invite",
            "allow-copy-invite",
            "allow-forget-invite",
            "allow-cancel-invite",
            "allow-change-member",
            "allow-set-checked",
            "allow-saw-cancelled",
            "allow-join",
            "allow-stop-joining",
            "allow-saved-settings",
            "allow-change-settings",
            "allow-start-with-windows",
            "allow-saved-emoji",
            "allow-open-link",
            "allow-copy-link",
            "allow-using",
            "allow-keep-running",
            "allow-ready",
            "allow-fit",
            "allow-blank",
            "allow-quit",
            "core:event:allow-listen",
            "core:event:allow-unlisten"
        ])
    );
    assert_eq!(allowed["windows"], serde_json::json!(["main"]));
    assert!(allowed.get("remote").is_none());
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1, "no others");

    // Tauri adds files like `tauri.windows.conf.json` to the main settings.
    let files = std::fs::read_dir(env!("CARGO_MANIFEST_DIR")).unwrap();
    let names = files.map(|f| f.unwrap().file_name().into_string().unwrap());
    let settings: Vec<_> = names
        .filter(|n| n.to_lowercase().starts_with("tauri."))
        .collect();
    assert_eq!(settings, ["tauri.conf.json"]);

    let settings: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let app = &settings["app"];
    let security = &app["security"];
    assert_eq!(security["capabilities"], serde_json::json!(["main"]));
    assert_eq!(security["freezePrototype"], true);
    // A window made there would not have what `settings` in `main.rs` sets.
    assert_eq!(app["windows"], serde_json::json!([]));
    assert!(app.get("withGlobalTauri").is_none());
    assert!(
        security
            .get("dangerousDisableAssetCspModification")
            .is_none()
    );
    let csp = security["csp"].as_str().unwrap();
    assert!(csp.starts_with("default-src 'none';"));
    assert!(!csp.contains("unsafe") && !csp.contains('*') && !csp.contains("https:"));
    let outside: Vec<_> = csp
        .split([' ', ';'])
        .filter(|s| s.contains("://"))
        .collect();
    assert_eq!(outside, ["http://ipc.localhost"], "Tauri's own channel");
}

/// What the browser part keeps, and what the person can do with it by accident.
#[test]
fn the_window_keeps_nothing_and_has_no_browser_keys() {
    let settings = crate::settings(None, false);
    assert_eq!(settings.label, "main", "what it may do goes by this name");
    assert!(settings.incognito);
    assert!(!settings.general_autofill_enabled);
    assert_eq!(settings.devtools, Some(false));
    assert!(!settings.browser_accelerator_keys, "F5 loses a draft");
    let options = settings.additional_browser_args.unwrap();
    assert_eq!(options, crate::BROWSER_OPTIONS);
}

/// Tauri cannot say what a window was made with, so this reads the code. Whatever is set after
/// `settings` could switch a protection off.
#[test]
fn nothing_is_changed_after_the_settings() {
    let code = include_str!("main.rs");
    let (_, code) = code.split_once("\nfn window(").unwrap();
    let (code, _) = code.split_once("\n}").unwrap();
    let code: String = code.split_whitespace().collect();
    assert_eq!(
        code,
        "app:&tauri::App,files:PathBuf,settings:&WindowConfig)->tauri::Result<()>{\
         WebviewWindowBuilder::from_config(app,settings)?\
         .data_directory(files)\
         .on_navigation(is_ours)\
         .on_new_window(|_,_|NewWindowResponse::Deny)\
         .build()?;Ok(())"
    );
}

/// Tauri's `is_focused` says no while the page has the keyboard, so nothing would count as read. Only
/// a real window shows that, so this checks that nobody goes back to it.
#[test]
fn windows_says_if_the_window_is_in_use() {
    assert!(!include_str!("main.rs").contains("is_focused"));
    // What the page says about the keyboard is only a hint, and on Windows it is not used.
    let page = include_str!("../../src/App.tsx");
    assert_eq!(page.matches("hasFocus").count(), 1);
    assert!(page.contains("setUsing(away ? null : showing.current, document.hasFocus())"));
}

/// A message that waits behind a slow one is only in the window.
#[test]
fn closing_asks_once_if_something_is_unsent() {
    let closing = crate::Closing::default();
    assert!(closing.now());
    closing.set(true);
    assert!(!closing.now());
    assert!(closing.now(), "or a stuck window could not be closed");
    closing.set(true);
    assert!(!closing.now(), "they kept it open, so it asks again");
    // The X hides the window instead of answering. Hours later, this is a new question.
    closing.forget();
    assert!(!closing.now());
    closing.set(false);
    assert!(closing.now());

    // Only a real window can be closed, so this checks that the answer above is used, and the page
    // is told.
    let code: String = include_str!("main.rs").split_whitespace().collect();
    let used = ".on_window_event(|window,event|{\
                ifletWindowEvent::Moved(_)|WindowEvent::Resized(_)=event{\
                moved(window.app_handle());}\
                letWindowEvent::CloseRequested{api,..}=eventelse{return;};\
                letapp=window.state::<App>();\
                matchapp.closes(){\
                Closes::Quitifapp.closing.now()=>returnsettle_place(window.app_handle()),\
                Closes::Quit=>{let_=window.emit(\"closing\",());}\
                Closes::Tell=>{app.notices.told_x.store(true,Relaxed);\
                let_=window.emit(\"keeping\",());}\
                Closes::Hide=>hide(window.app_handle()),}\
                api.prevent_close();})";
    assert!(code.contains(used));
    let quit = "ifapp.state::<App>().closing.now(){settle_place(app);let_=window.destroy();}\
                else{show(app);let_=app.emit(\"closing\",());}";
    assert!(code.contains(quit), "the menu by the clock asks too");
    let hide = code.split("fnhide(").nth(1).unwrap();
    let hide = hide.split("window.hide()").next().unwrap();
    assert!(hide.contains("state.closing.forget();"));
    assert!(include_str!("../../src/api.ts").contains("listen(\"closing\", work)"));
}

/// Its own web traffic has nowhere to go.
#[test]
fn the_browser_part_cannot_reach_the_web() {
    for option in [
        "--host-resolver-rules=\"MAP * ~NOTFOUND\"",
        "--proxy-server=http://127.0.0.1:9",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-quic",
    ] {
        assert!(crate::BROWSER_OPTIONS.contains(option), "{option}");
    }
}

/// Without these, Microsoft gets crash reports, which can hold messages, and usage reports.
#[test]
fn the_browser_part_sends_no_reports() {
    let options: Vec<_> = crate::BROWSER_OPTIONS.split_whitespace().collect();
    assert!(options.contains(&"--edge-webview-disable-crash-reporting=1"));
    assert!(options.contains(&"--metrics-recording-only"));
}

/// Files the browser part left, with a crash report in them.
fn leave(files: &Path) {
    let reports = files.join(crate::BROWSER_FOLDER);
    std::fs::create_dir_all(&reports).unwrap();
    std::fs::write(reports.join("crash.dmp"), "hello").unwrap();
}

#[test]
fn what_a_crash_left_behind_is_deleted() {
    let dir = TempDir::new().unwrap();
    let before = crate::browser_files(Some(dir.path()));
    leave(&before);
    // The next start is a different program at a later time.
    let ours = dir.path().join(format!("{}0-0", crate::FILES));
    leave(&ours);
    crate::clear(dir.path(), &ours);
    assert!(!before.exists());
    assert!(ours.exists(), "in use");
    crate::delete(&ours);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// Someone may mistype which folder to open.
#[test]
fn nothing_else_in_the_folder_is_deleted() {
    let dir = TempDir::new().unwrap();
    let theirs = ["window", "window.old", "tetherless"].map(String::from);
    let alike = [
        "notes",
        "",
        "1",
        "1-",
        "-1",
        "2026-12-29",
        "1-2-old",
        "1-2 old",
    ];
    let alike = alike.map(|end| format!("{}{end}", crate::FILES));
    for name in theirs.iter().chain(&alike) {
        leave(&dir.path().join(name));
    }
    std::fs::write(dir.path().join(format!("{}1-3", crate::FILES)), "x").unwrap();
    // Named just like ours, but with something of theirs in it.
    let photos = dir.path().join(format!("{}2026-12", crate::FILES));
    std::fs::create_dir(&photos).unwrap();
    std::fs::write(photos.join("photo.jpg"), "x").unwrap();
    let both = dir.path().join(format!("{}2026-11", crate::FILES));
    leave(&both);
    std::fs::write(both.join("photo.jpg"), "x").unwrap();
    let before = std::fs::read_dir(dir.path()).unwrap().count();
    crate::clear(dir.path(), &crate::browser_files(Some(dir.path())));
    let after = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(after, before);
}

/// The browser part looks for a relative folder beside the program, so we would never find it.
#[test]
fn the_profile_folder_is_where_we_were_started() {
    let read = |args: &[&str]| crate::profile(args.iter().map(Into::into));
    let here = std::env::current_dir().unwrap();
    let mine = here.join("mine");
    assert_eq!(read(&["--profile", "mine"]), Some((mine.clone(), false)));
    let started = read(&["--profile", "mine", "--quietly"]);
    assert_eq!(started, Some((mine.clone(), true)), "Windows did that");
    // Windows' list would otherwise get a second line for the same profile.
    let (folder, _) = read(&["--profile", "./mine//"]).unwrap();
    assert_eq!(folder.as_os_str(), mine.as_os_str());
    let files = crate::browser_files(Some(&mine));
    assert!(files.starts_with(here.join("mine")));
    assert_eq!(read(&["--profile"]), None);
    assert_eq!(read(&["--profile", "a", "b"]), None);
    assert_eq!(read(&["--profile", "a", "--quietly", "b"]), None);
    assert_eq!(read(&["--quietly", "a"]), None);
}

/// Closing one deletes its files, and another may have just opened. If the profile is not ours, its
/// folder is left alone.
#[test]
fn no_two_windows_share_files() {
    let dir = TempDir::new().unwrap();
    let first = crate::browser_files(Some(dir.path()));
    std::thread::sleep(Duration::from_millis(5));
    let second = crate::browser_files(Some(dir.path()));
    assert_ne!(first, second);
    leave(&first);
    leave(&second);
    crate::delete(&first);
    assert!(!first.exists() && second.join("EBWebView/crash.dmp").exists());
    assert!(crate::browser_files(None).starts_with(std::env::temp_dir()));
}

#[test]
fn only_our_own_page_can_open() {
    let ours = |url: &str| crate::is_ours(&url.parse().unwrap());
    assert!(ours("http://tauri.localhost/index.html"));
    assert!(ours("tauri://localhost/"));
    for other in [
        "https://example.com/",
        "http://tauri.localhost.example.com/",
        "http://localhost/",
        "file:///C:/x.html",
        "data:text/html,x",
        "about:blank",
    ] {
        assert!(!ours(other), "{other}");
    }
}

#[test]
fn only_links_to_websites_are_opened() {
    let opens = |link: &str| crate::links::checked(link).map(String::from);
    for (link, to) in [
        ("https://example.com/a?b=c#d", "https://example.com/a?b=c#d"),
        ("http://192.168.1.1:8080", "http://192.168.1.1:8080/"),
        ("https://\u{430}pple.com/", "https://xn--pple-43d.com/"),
        (
            "https://example.com/\" & calc \u{202e}",
            "https://example.com/%22%20&%20calc%20%E2%80%AE",
        ),
    ] {
        assert_eq!(opens(link).as_deref(), Some(to));
    }
    let long = format!("https://example.com/{}", "a".repeat(crate::links::LONGEST));
    for link in [
        "",
        "example.com",
        "//example.com/",
        "https://",
        "file:///C:/Windows/System32/calc.exe",
        r"\\example.com\share",
        r"C:\Windows\System32\calc.exe",
        "javascript:alert(1)",
        "ms-settings:about",
        "steam://run/1",
        "tauri://localhost/",
        "data:text/html,x",
        "https://google.com@example.com/",
        "https://:secret@example.com/",
        &long,
    ] {
        assert_eq!(opens(link), None, "{link}");
    }
}

/// Gives everything the other lacks and may have.
fn give(from: &Engine, to: &mut Engine) {
    let steps = from.steps_missing_from(&to.step_ids().unwrap()).unwrap();
    let posts = from.posts_missing_from(&to.post_ids().unwrap()).unwrap();
    for item in steps.into_iter().chain(posts) {
        if from.may_send(to.me(), &item) {
            let _ = to.receive(item);
        }
    }
}

/// They can still read, so the window has to say why nothing else works, and what helps.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_a_newer_version_is_explained() {
    let dir = TempDir::new().unwrap();
    let marks = Marks::Folder(dir.path().join("marks"));
    let mut engine = Engine::open_with(dir.path(), None, marks).unwrap();
    engine.create_community().unwrap();
    let (tip, me) = (engine.log_tip().unwrap(), engine.me());
    let step = Header::child(tip, me, Vec::new(), [7; 32]).newer();
    let signed = engine.identity().sign_header(step).unwrap().encode();
    let payload = None;
    engine.receive(Item::Step { signed, payload }).unwrap();
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let node = Node::start(engine, Relays::Test(relays)).await.unwrap();
    let seen = home(&node).unwrap();
    assert!(!seen.can_invite && !seen.can_write && seen.group == Group::In);
    let problem = seen.problem.unwrap();
    assert!(problem.contains("newer version") && !problem.contains("by itself"));
    node.stop().await;
}

/// The rules are tested in the engine. This is what the window gets to see, and what its buttons do.
#[tokio::test(flavor = "multi_thread")]
async fn missing_messages_and_quiet_members_reach_the_window() {
    const DAY: u64 = 24 * 60 * 60;
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e.listening = true;
        e
    });
    a.create_community().unwrap();
    for e in [&mut b, &mut c] {
        let invite = a.create_invite().unwrap();
        let package = e.start_join(&invite).unwrap();
        let asked = a.check_join(e.me(), &invite.secret, &package).unwrap();
        a.admit(vec![asked]).unwrap();
        give(&a, e);
    }
    a.send("before").unwrap();
    give(&a, &mut b);
    b.heard_someone().unwrap();
    a.send("only for those who were there").unwrap();
    // Someone has it, so it does not wait for Ben.
    let now = Instant::now();
    for post in a.unconfirmed_posts().unwrap() {
        a.confirm(post, now, now).unwrap();
    }
    // The owner is there every day with someone who never gets to Ben, and nobody sees Cara.
    for _ in 0..95 {
        a.clock_offset += DAY;
        a.compare_clocks(&[a.now()]).unwrap();
        a.heard_someone().unwrap();
        a.expire().unwrap();
        a.note_presence(&BTreeSet::from([b.me()])).unwrap();
    }
    a.send("welcome back").unwrap();
    b.clock_offset = a.clock_offset;
    b.compare_clocks(&[a.now()]).unwrap();
    b.heard_someone().unwrap();
    give(&a, &mut b);
    for e in [&mut a, &mut b] {
        e.clock_offset += 120;
    }

    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let relays = || Relays::Test(relays.clone());
    let cara = c.me();
    let [a, b] = [
        Node::start(a, relays()).await.unwrap(),
        Node::start(b, relays()).await.unwrap(),
    ];
    let seen = home(&b).unwrap();
    let first = chat(&b, None).unwrap().lines[1].sent;
    assert_eq!(seen.channels[0].missed, Some(first));
    assert!(seen.quiet.is_empty(), "nobody asks an ordinary member");
    view::saw_missed(&b, &seen.channels[0].id).unwrap();
    assert_eq!(home(&b).unwrap().channels[0].missed, None);

    let quiet = home(&a).unwrap().quiet;
    assert_eq!(quiet.len(), 1);
    assert_eq!(quiet[0].id, short(cara));
    assert_eq!(home(&a).unwrap().channels[0].missed, None);
    view::still_here(&a, &quiet[0].id).unwrap();
    assert!(home(&a).unwrap().quiet.is_empty());
    a.stop().await;
    b.stop().await;
}

/// What each person may do about the others, and that it works. The rules are in `Roster`.
#[tokio::test(flavor = "multi_thread")]
async fn members_can_be_changed_by_those_who_may() {
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let [mut a, mut b, mut c] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e
    });
    a.create_community().unwrap();
    for joiner in [&mut b, &mut c] {
        let invite = a.create_invite().unwrap();
        let package = joiner.start_join(&invite).unwrap();
        let newcomer = a.check_join(joiner.me(), &invite.secret, &package).unwrap();
        a.admit(vec![newcomer]).unwrap();
    }
    a.set_admins(vec![b.me()]).unwrap();
    for other in [&mut b, &mut c] {
        give(&a, other);
    }
    let [alice, bob, cara] = [a.me(), b.me(), c.me()].map(short);
    // Bob's newer app changes something that nobody here understands, once the rest is tried.
    let unusable = |a: &Engine| {
        let payload = vec![0, 0];
        let hash = Payload::hash(&payload);
        let step = Header::child(a.log_tip().unwrap(), b.me(), Vec::new(), hash);
        let signed = b.identity().sign_header(step).unwrap().encode();
        let payload = Some(payload);
        Item::Step { signed, payload }
    };
    let odd = |a: &Engine| {
        let step = Header::child(a.log_tip().unwrap(), b.me(), Vec::new(), [7; 32]).newer();
        let signed = b.identity().sign_header(step).unwrap().encode();
        let payload = None;
        Item::Step { signed, payload }
    };
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let can = |node: &Node, id: &str| {
        let people = home(node).unwrap().people;
        people.into_iter().find(|p| p.id == id).unwrap().can
    };
    let node = Node::start(c, Relays::Test(relays.clone())).await.unwrap();
    for id in [&alice, &bob, &cara] {
        assert_eq!(can(&node, id), [], "an ordinary member can do nothing");
    }
    node.stop().await;

    let node = Node::start(a, Relays::Test(relays.clone())).await.unwrap();
    assert_eq!(can(&node, &alice), []);
    assert_eq!(can(&node, &bob), [Demote, Remove]);
    assert_eq!(can(&node, &cara), [Promote, Remove]);
    // Twice, as with two clicks.
    for _ in 0..2 {
        view::change_member(&node, &cara, Promote, false).unwrap();
    }
    assert_eq!(can(&node, &cara), [Demote, Remove]);
    let roles = |node: &Node| node.with(|e| e.roster().unwrap().admins().to_vec());
    assert_eq!(
        roles(&node).into_iter().map(short).collect::<Vec<_>>(),
        [bob.clone(), cara.clone()]
    );
    for _ in 0..2 {
        view::change_member(&node, &cara, Demote, false).unwrap();
    }

    node.with(|e| e.receive(unusable(e))).unwrap();
    let seen = home(&node).unwrap();
    assert!(seen.problem.unwrap().contains("may be broken"));
    assert_eq!(
        (can(&node, &cara), can(&node, &bob)),
        (vec![], vec![Demote, Remove])
    );
    view::change_member(&node, &bob, Demote, true).unwrap();
    assert!(home(&node).unwrap().can_write);
    view::change_member(&node, &bob, Promote, false).unwrap();

    node.with(|e| e.receive(odd(e))).unwrap();
    let seen = home(&node).unwrap();
    assert!(seen.problem.unwrap().contains("under Members"));
    assert_eq!(can(&node, &cara), [], "that would undo it by accident");
    assert_eq!(can(&node, &bob), [Demote, Remove]);
    let undoes: Vec<_> = seen
        .people
        .iter()
        .filter(|p| p.undoes)
        .map(|p| p.id.clone())
        .collect();
    assert_eq!(undoes, std::slice::from_ref(&bob));
    let unasked = view::change_member(&node, &bob, Remove, false);
    assert!(
        matches!(unasked, Err(tetherless_client::Error::Behind)),
        "it arrived after they read the question"
    );
    for _ in 0..2 {
        view::change_member(&node, &bob, Remove, true).unwrap();
    }
    let seen = home(&node).unwrap();
    assert_eq!((seen.people.len(), seen.problem), (2, None));
    node.stop().await;

    // Bob has not heard of that yet.
    let node = Node::start(b, Relays::Test(relays)).await.unwrap();
    assert_eq!(can(&node, &alice), []);
    assert_eq!(can(&node, &cara), [Remove]);
    let refused = view::change_member(&node, &alice, Remove, false).unwrap_err();
    assert_eq!(
        view::why_not(&refused),
        "Only the owner can remove an admin."
    );
    node.stop().await;
}

/// Bob adds Cara while Alice changes something else, and Alice's version wins. A new invite would
/// be refused, so the window must not tell Cara to get one.
#[tokio::test(flavor = "multi_thread")]
async fn someone_left_out_by_a_split_is_told_to_wait() {
    let dirs = [(); 4].map(|()| TempDir::new().unwrap());
    let [mut a, mut b, mut c, mut d] = dirs.each_ref().map(|dir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.set_address([1; 32], "https://relay.example/".into())
            .unwrap();
        e
    });
    let admit = |inviter: &mut Engine, joiner: &mut Engine| {
        let invite = inviter.create_invite().unwrap();
        let package = joiner.start_join(&invite).unwrap();
        let newcomer = inviter
            .check_join(joiner.me(), &invite.secret, &package)
            .unwrap();
        inviter.admit(vec![newcomer]).unwrap();
        give(inviter, joiner);
    };
    a.create_community().unwrap();
    admit(&mut a, &mut b);
    a.set_admins(vec![b.me()]).unwrap();
    give(&a, &mut b);
    a.set_admins(vec![b.me()]).unwrap();
    admit(&mut b, &mut c);
    assert!(c.is_current());
    // Dave hears of it only after Alice's version, so he was never let in.
    let invite = b.create_invite().unwrap();
    let package = d.start_join(&invite).unwrap();
    let asked = b.check_join(d.me(), &invite.secret, &package).unwrap();
    b.admit(vec![asked]).unwrap();
    give(&a, &mut b);
    give(&b, &mut c);
    // Everything Alice has, and then the step that let him in.
    for step in a.steps_missing_from(&d.step_ids().unwrap()).unwrap() {
        d.receive(step).unwrap();
    }
    give(&b, &mut d);
    assert!(d.roster().is_some() && !d.was_let_in());
    let invite = a.create_invite().unwrap();
    assert!(c.start_join(&invite).is_err());

    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    // Bob is still on the member list, as an admin, but not up to date until Alice's app repairs it.
    assert!(b.is_member(b.me()) && !b.is_current());
    let b = Node::start(b, Relays::Test(relays.clone())).await.unwrap();
    let seen = home(&b).unwrap();
    assert!(!seen.can_invite && !seen.can_write && seen.group == Group::In);
    assert!(seen.problem.unwrap().contains("still catching up"));
    b.stop().await;
    for left_out in [c, d] {
        let node = Node::start(left_out, Relays::Test(relays.clone()))
            .await
            .unwrap();
        let seen = home(&node).unwrap();
        let problem = seen.problem.unwrap();
        assert!(!seen.can_write);
        assert_eq!(seen.group, Group::In, "no button for a new invite");
        assert!(problem.contains("by itself") && !problem.contains("invite"));
        node.stop().await;
    }
}

fn some_in(channel: ChannelId, all: u64) -> BTreeMap<ChannelId, Count> {
    let count = Count {
        all,
        ..Default::default()
    };
    let counts = [(channel, count)].into_iter();
    counts.filter(|(_, n)| n.all > 0).collect()
}

fn said(number: i64) -> Said {
    Said {
        number,
        channel: GENERAL,
        channel_name: "general".into(),
        who: "Mia".into(),
        text: "Anyone on?".into(),
        for_you: None,
    }
}

fn came(count: u64, last: i64) -> Unread {
    Unread {
        counts: some_in(GENERAL, count),
        newest: last,
        last: Some(said(last)),
        for_you: None,
    }
}

fn sum(step: &Step) -> u64 {
    step.counts.values().map(Count::told).sum()
}

#[test]
fn they_are_told_only_while_they_are_not_looking() {
    let (usual, start) = (Settings::default(), Instant::now());
    let mut watch = Watch::default();
    let first = watch.step(&came(3, 3), None, usual, start);
    assert_eq!((sum(&first), first.popup), (3, None), "from before");

    let popup = watch.step(&came(4, 4), None, usual, start).popup.unwrap();
    assert!(popup.sound);
    assert_eq!(popup.title, "4 new messages");
    let same = watch.step(&came(4, 4), None, usual, start);
    assert_eq!((same.popup, same.clear), (None, false), "once each");
    let next = watch.step(&came(5, 5), None, usual, start + SHORT);
    assert!(!next.popup.unwrap().sound, "one sound for a burst");
    let later = watch.step(&came(6, 6), None, usual, start + 2 * QUIET);
    assert!(later.popup.unwrap().sound);

    // They come back. The pop-up goes, and what comes now only counts once they have left again.
    let back = watch.step(&came(6, 6), Some(GENERAL), usual, start);
    assert_eq!((sum(&back), back.clear), (6, true));
    assert_eq!(
        sum(&watch.step(&came(0, 0), Some(GENERAL), usual, start)),
        0
    );
    let looking = watch.step(&came(1, 7), Some(GENERAL), usual, start);
    assert_eq!(looking, Step::default());
    let gone = watch.step(&came(1, 7), None, usual, start);
    assert_eq!((sum(&gone), gone.popup), (1, None), "they saw it come");

    // Reading it elsewhere, or turning them off, also takes the pop-up away.
    assert!(watch.step(&came(2, 8), None, usual, start).popup.is_some());
    let off = Settings { on: false, ..usual };
    let step = watch.step(&came(3, 9), None, off, start);
    assert_eq!((sum(&step), step.popup, step.clear), (3, None, true));
    let on = watch.step(&came(3, 9), None, usual, start);
    assert_eq!(on.popup, None, "nothing old comes back");
    let silent = Settings {
        sound: false,
        ..usual
    };
    let step = watch.step(&came(4, 10), None, silent, start + 2 * QUIET);
    assert!(!step.popup.unwrap().sound);
}

/// While they look at one channel, the others count at once. They can see that, so nothing pops up.
#[test]
fn what_comes_in_another_channel_counts_while_they_look_at_one() {
    let (usual, start) = (Settings::default(), Instant::now());
    let plans = ChannelId([1; 16]);
    let mut watch = Watch::default();
    watch.step(&Unread::default(), Some(GENERAL), usual, start);
    let mut both = came(1, 2);
    both.counts.extend(some_in(plans, 2));
    let step = watch.step(&both, Some(GENERAL), usual, start);
    assert_eq!((step.counts, step.popup), (some_in(plans, 2), None));
    // Now they look at the other one. What they had not read in the first counts again.
    let step = watch.step(&both, Some(plans), usual, start);
    assert_eq!(sum(&step), 3);
    // They leave, and something else comes.
    let mut more = both.clone();
    more.newest = 3;
    more.last = Some(Said {
        channel: plans,
        ..said(3)
    });
    let popup = watch.step(&more, None, usual, start).popup.unwrap();
    assert_eq!(popup.channel, Some(plans), "a click leads there");
}

/// What the page asks for, as it does it.
#[tokio::test(flavor = "multi_thread")]
async fn channels_can_be_changed_from_the_window() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let node = open(&dir, &relays).await;
    assert!(home(&node).unwrap().channels.is_empty());
    node.with(|e| e.create_community()).unwrap();
    let names = |node: &Node| -> Vec<String> {
        let channels = home(node).unwrap().channels.into_iter();
        channels.map(|c| c.name).collect()
    };
    let plans = node.with(|e| e.make_channel("plans")).unwrap();
    let id = view::channel_id(plans);
    assert_eq!(view::channel(&id).unwrap(), plans);
    for bad in ["", "00", &id.to_uppercase()[1..], &format!("{id}0"), "é"] {
        assert!(view::channel(bad).is_err());
    }
    assert_eq!(names(&node), ["general", "plans"]);
    assert!(home(&node).unwrap().can_change_channels);
    node.send_to(plans, "in plans").unwrap();
    let texts = |channel| view::chat(&node, channel, None, 0).unwrap().lines.len();
    assert_eq!((texts(GENERAL), texts(plans)), (0, 1));

    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute("UPDATE messages SET author = zeroblob(32)", [])
        .unwrap();
    let found = notify::unread(&node).unwrap();
    assert_eq!(found.counts, some_in(plans, 1));
    let last = found.last.unwrap();
    assert_eq!((&*last.channel_name, &*last.text), ("plans", "in plans"));

    node.with(|e| e.delete_channel(plans)).unwrap();
    let after = home(&node).unwrap();
    assert_eq!(names(&node), ["general"]);
    assert_eq!(
        (&after.deleted[0].id, &*after.deleted[0].name),
        (&id, "plans")
    );
    assert_eq!(texts(plans), 0);
    assert_eq!(notify::unread(&node).unwrap(), Unread::default());
    let said = |e: Result<_, tetherless_client::Error>| view::why_not(&e.unwrap_err());
    assert_eq!(said(node.send_to(plans, "x")), "This channel was deleted.");
    let taken = said(node.with(|e| e.make_channel("GENERAL")).map(|_| ()));
    assert_eq!(taken, "There is already a channel with this name.");
    let long = said(node.with(|e| e.make_channel(&"x".repeat(33))).map(|_| ()));
    assert!(long.contains("at most 32 characters"), "{long}");
    for n in 0..49 {
        node.with(|e| e.make_channel(&format!("c{n}"))).unwrap();
    }
    let many = said(node.with(|e| e.restore_channel(plans)));
    assert!(many.contains("50 channels at most"), "{many}");
    node.stop().await;
}

/// They hear of what is for them, and nothing else, also once the channel is no longer muted.
#[test]
fn a_muted_channel_only_tells_them_what_is_for_them() {
    let (usual, start) = (Settings::default(), Instant::now());
    let plans = ChannelId([1; 16]);
    let muted = |all, for_you, newest, number| {
        let count = Count {
            all,
            for_you,
            muted: true,
        };
        let mine = (number > 0).then(|| Said {
            channel: plans,
            for_you: Some(ForMe::Names),
            ..said(number)
        });
        Unread {
            counts: [(plans, count)].into(),
            newest,
            last: mine.clone(),
            for_you: mine,
        }
    };
    let mut watch = Watch::default();
    watch.step(&came(0, 0), None, usual, start);
    let quiet = watch.step(&muted(3, 0, 3, 0), None, usual, start);
    assert_eq!((sum(&quiet), quiet.popup), (0, None));
    assert_eq!(quiet.counts[&plans].all, 3, "the list still shows them");
    let step = watch.step(&muted(5, 1, 5, 4), None, usual, start);
    assert_eq!(sum(&step), 1);
    assert_eq!(step.popup.unwrap().title, "Mia mentioned you in # general");
    let step = watch.step(&muted(6, 1, 6, 4), None, usual, start);
    assert_eq!(step.popup, None, "once each");
    // No longer muted. All of that was there before.
    let step = watch.step(&came(6, 6), None, usual, start);
    assert_eq!((sum(&step), step.popup), (6, None));
}

#[test]
fn what_is_for_them_comes_before_what_was_written_after_it() {
    let pops = |shows, how, number, all| {
        let mut watch = Watch::default();
        let settings = Settings {
            shows,
            ..Default::default()
        };
        watch.step(&came(0, 1), None, settings, Instant::now());
        let mut unread = came(all, 4);
        unread.for_you = Some(Said {
            who: "Sam".into(),
            text: "@You, on?".into(),
            for_you: Some(how),
            ..said(number)
        });
        let step = watch.step(&unread, None, settings, Instant::now());
        let popup = step.popup.unwrap();
        (popup.title, popup.body)
    };
    let two = |title: &str, body: &str| (title.to_string(), body.to_string());
    let title = "Sam mentioned you in # general";
    assert_eq!(pops(Shows::Who, ForMe::Names, 4, 1), two(title, ""));
    let several = "3 new messages";
    assert_eq!(pops(Shows::Who, ForMe::Names, 2, 3), two(title, several));
    let replied = "Sam replied to you in # general";
    let text = "@You, on? (3 new)";
    assert_eq!(
        pops(Shows::Message, ForMe::Answers, 2, 3),
        two(replied, text)
    );
    assert_eq!(pops(Shows::Nothing, ForMe::Names, 2, 3), two(several, ""));
    // That one was there before.
    assert_eq!(
        pops(Shows::Who, ForMe::Names, 1, 3),
        two(several, "# general")
    );
}

#[test]
fn who_mentioned_them_stays_while_others_write() {
    let mut watch = Watch::default();
    let usual = Settings::default();
    let start = Instant::now();
    let title = |step: Step| step.popup.map(|p| (p.title, p.body));
    let with = |all, last| Unread {
        for_you: Some(Said {
            who: "Sam".into(),
            for_you: Some(ForMe::Names),
            ..said(2)
        }),
        ..came(all, last)
    };
    watch.step(&came(0, 1), None, usual, start);
    let sam = "Sam mentioned you in # general".to_string();
    let step = watch.step(&with(1, 2), None, usual, start);
    assert_eq!(title(step), Some((sam.clone(), String::new())));
    assert_eq!(title(watch.step(&with(1, 2), None, usual, start)), None);
    let step = watch.step(&with(2, 3), None, usual, start);
    assert_eq!(title(step), Some((sam, "2 new messages".into())));
    // They looked, which took it away, but left that one unread.
    assert!(watch.step(&with(2, 3), Some(GENERAL), usual, start).clear);
    let step = watch.step(&with(3, 4), None, usual, start);
    assert_eq!(
        title(step),
        Some(("3 new messages".into(), "# general".into()))
    );
}

/// With the real engine behind it: what one person means for another reaches their window.
#[tokio::test(flavor = "multi_thread")]
async fn mentions_replies_and_mutes_reach_the_window() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let a = open(&at_a, &relays).await;
    let b = open(&at_b, &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    a.with(|e| e.create_community()).unwrap();
    let plans = a.with(|e| e.make_channel("plans")).unwrap();
    let invite = a.with(|e| e.create_invite()).unwrap();
    b.join(&invite).await.unwrap();
    let (ann, bob) = (a.with(|e| e.me()), b.with(|e| e.me()));
    a.with(|e| e.set_name(bob, "Bob")).unwrap();
    b.with(|e| e.set_name(ann, "Ann")).unwrap();
    until("b has the channel", || {
        home(&b).unwrap().channels.len() == 2
    })
    .await;
    let id = view::channel_id(plans);
    let last = |n: &Node| view::chat(n, plans, None, 0).unwrap().lines.pop();
    let text = |n: &Node| last(n).map(|l| l.text);
    let counts = |n: &Node| {
        let mut home = home(n).unwrap();
        view::add_counts(&mut home, &notify::unread(n).unwrap().counts);
        let channel = home.channels.remove(1);
        (channel.unread, channel.for_you, channel.muted)
    };

    let to_bob = format!("on, {}?", mention(bob));
    view::send(&a, &id, &to_bob, None).unwrap();
    until("the mention", || text(&b).as_ref() == Some(&to_bob)).await;
    let line = last(&b).unwrap();
    assert!(line.for_you && line.answers.is_none());
    let [named] = &line.mentions[..] else {
        panic!("one is named")
    };
    assert_eq!(
        (&*named.code, &*named.name, named.you),
        (&*mention(bob), "You", true)
    );
    let ours = last(&a).unwrap();
    assert_eq!((&*ours.mentions[0].name, ours.for_you), ("Bob", false));
    assert_eq!(counts(&b), (1, 1, false));
    let unread = notify::unread(&b).unwrap();
    let said = unread.for_you.unwrap();
    assert_eq!(
        (&*said.who, &*said.text, said.for_you),
        ("Ann", "on, @You?", Some(ForMe::Names))
    );

    // Muted, what others write is not told, but an answer to them is.
    view::mute(&a, &id, true).unwrap();
    assert_eq!(counts(&a), (0, 0, true));
    b.send_to(plans, "anyone").unwrap();
    until("it comes", || text(&a).as_deref() == Some("anyone")).await;
    let unread = notify::unread(&a).unwrap();
    assert_eq!((unread.count(), counts(&a)), (0, (1, 0, true)));
    assert!(unread.newest > 0 && unread.last.is_none());
    let number = view::chat(&b, plans, None, 0).unwrap().lines[0].number;
    view::send(&b, &id, "yes", Some(number)).unwrap();
    until("the answer", || text(&a).as_deref() == Some("yes")).await;
    let quote = last(&a).unwrap().answers.unwrap();
    assert_eq!((&*quote.name, &*quote.text), ("You", "on, @Bob?"));
    assert_eq!(quote.number, Some(ours.number));
    let unread = notify::unread(&a).unwrap();
    assert_eq!((unread.count(), counts(&a)), (1, (2, 1, true)));
    assert_eq!(unread.last, unread.for_you);
    assert_eq!(unread.last.unwrap().for_you, Some(ForMe::Answers));
    view::mute(&a, &id, false).unwrap();
    assert_eq!(notify::unread(&a).unwrap().count(), 2);
}

/// Windows keeps what a pop-up says, so it must be exactly what they chose.
#[test]
fn a_popup_says_no_more_than_they_chose() {
    let says = |shows, unread: &Unread| {
        let mut watch = Watch::default();
        let settings = Settings {
            shows,
            ..Default::default()
        };
        watch.step(&came(0, 0), None, settings, Instant::now());
        let step = watch.step(unread, None, settings, Instant::now());
        let popup = step.popup.unwrap();
        (popup.title, popup.body)
    };
    let two = |title: &str, body: &str| (title.to_string(), body.to_string());
    let (one, more) = (came(1, 1), came(3, 3));
    assert_eq!(Settings::default().shows, Shows::Who);
    assert_eq!(says(Shows::Nothing, &one), two("New message", ""));
    assert_eq!(says(Shows::Nothing, &more), two("3 new messages", ""));
    assert_eq!(
        says(Shows::Who, &one),
        two("Mia sent a message", "# general")
    );
    assert_eq!(says(Shows::Who, &more), two("3 new messages", "# general"));
    assert_eq!(
        says(Shows::Message, &one),
        two("Mia in # general", "Anyone on?")
    );
    assert_eq!(
        says(Shows::Message, &more),
        two("Mia in # general", "Anyone on? (3 new)")
    );
    let elsewhere = |others: u8| {
        let counts = (0..=others).flat_map(|n| some_in(ChannelId([n; 16]), 1));
        let last = Said {
            channel_name: "plans".into(),
            ..said(1)
        };
        Unread {
            counts: counts.collect(),
            last: Some(last),
            ..one.clone()
        }
    };
    let who = |others| says(Shows::Who, &elsewhere(others));
    assert_eq!(who(0), two("Mia sent a message", "# plans"));
    let body = "# plans and another channel";
    assert_eq!(who(1), two("2 new messages", body));
    let body = "# plans and 2 other channels";
    assert_eq!(who(2), two("3 new messages", body));
    assert_eq!(says(Shows::Nothing, &elsewhere(2)).1, "");
    let saying = |text: &str| {
        let last = Said {
            text: text.into(),
            ..said(1)
        };
        Unread {
            last: Some(last),
            ..one.clone()
        }
    };
    let long = saying(&"é".repeat(5000));
    assert_eq!(says(Shows::Message, &long).1.chars().count(), 201);
    let invite = saying("here: tetherless0:abc");
    assert_eq!(
        says(Shows::Message, &invite),
        two("Mia sent a message", "# general"),
        "an invite never goes there"
    );
    assert_eq!(crate::escaped("<a b=\"&\">"), "&lt;a b=\"&amp;\"&gt;");
    // XML does not allow these, and one of them would stop the whole pop-up.
    assert_eq!(
        crate::escaped("a\u{ffff}\u{fffe}\u{0}\u{1b}b\t🎉"),
        "ab\t🎉"
    );
}

#[test]
fn closing_never_leaves_a_window_nobody_can_reach() {
    use Closes::{Hide, Quit, Tell};
    let new = Settings::default();
    let knows = Settings {
        knows_x: true,
        ..new
    };
    let quits = Settings {
        on_x: OnX::Quit,
        ..knows
    };
    assert_eq!(closes(new, true, true, false), Tell);
    assert_eq!(closes(new, true, true, true), Hide, "the page is stuck");
    assert_eq!(closes(knows, true, true, false), Hide);
    assert_eq!(closes(quits, true, true, false), Quit);
    assert_eq!(closes(knows, true, false, false), Quit, "no icon");
    assert_eq!(closes(knows, false, true, false), Quit, "no profile");
}

#[test]
fn counts_can_be_drawn() {
    let white = |count| {
        let picture = notify::badge(count);
        assert_eq!(picture.len(), notify::BADGE * notify::BADGE * 4);
        assert_eq!(picture[..4], [0; 4], "a circle, so the corner is empty");
        picture.chunks(4).filter(|dot| *dot == [255; 4]).count()
    };
    assert_eq!(white(1), 8 * 16);
    assert_eq!(white(8), 13 * 16);
    assert_eq!(white(10), (12 + 5) * 9);
    assert_eq!(white(10), white(u64::MAX));
    let plain = vec![9; 64 * 64 * 4];
    let dotted = notify::with_dot(&plain, 64);
    assert_eq!(dotted.len(), plain.len());
    assert!(dotted != plain);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_emoji_and_the_skin_tone_are_kept() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    let used = |node: &Node, one: &str| emoji::change(node, Some(one.into()), None).unwrap();
    let look = |node: &Node| emoji::change(node, None, None).unwrap();
    assert_eq!(look(&a), Emoji::default());
    used(&a, "🍕");
    used(&a, "👍🏽");
    used(&a, "🍕");
    let now = emoji::change(&a, None, Some(3)).unwrap();
    assert_eq!((now.tone, now.recent.join(" ")), (3, "🍕 👍🏽".into()));
    a.stop().await;

    let a = open(&dir, &relays).await;
    assert_eq!(look(&a), now);
    for i in 0..30 {
        used(&a, &format!("{i}"));
    }
    let now = look(&a);
    assert_eq!((now.recent.len(), now.recent[0].as_str()), (RECENT, "29"));
    // None of these is an emoji.
    assert_eq!(used(&a, ""), now);
    assert_eq!(used(&a, &"x".repeat(65)).recent[0], "29");
    assert_eq!(emoji::change(&a, None, Some(6)).unwrap().tone, 0);

    // From a newer version, or damaged.
    let read = |saved: &[u8]| {
        a.with(|e| e.save_emoji(saved)).unwrap();
        look(&a)
    };
    assert_eq!(read(br#"{"tone":2,"more":1}"#).tone, 2);
    assert_eq!(read(b"?"), Emoji::default());
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unread_messages_and_settings_are_kept() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    a.with(|e| e.create_community()).unwrap();
    for text in ["one", "two", "three"] {
        a.send(text).unwrap();
    }
    assert_eq!(notify::unread(&a).unwrap(), Unread::default(), "our own");
    assert_eq!(Settings::load(&a).unwrap(), Settings::default());
    let chosen = Settings {
        sound: false,
        shows: Shows::Nothing,
        on_x: OnX::Quit,
        colours: Colours::Dark,
        background: Background::Plain,
        dim: 40,
        members: false,
        ..Default::default()
    };
    chosen.save(&a).unwrap();
    a.stop().await;
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute("UPDATE messages SET author = zeroblob(32)", [])
        .unwrap();
    db.execute("UPDATE messages SET late = 1 WHERE text = 'three'", [])
        .unwrap();
    drop(db);

    let a = open(&dir, &relays).await;
    assert_eq!(Settings::load(&a).unwrap(), chosen);
    let found = notify::unread(&a).unwrap();
    let last = found.last.as_ref().unwrap();
    assert_eq!((found.count(), last.text.as_str()), (3, "three"));
    a.with(|e| e.read_up_to(GENERAL, found.newest)).unwrap();
    assert_eq!(
        notify::unread(&a).unwrap().count(),
        1,
        "it has its own notice"
    );
    a.with(|e| e.saw_late(GENERAL, found.newest)).unwrap();
    assert_eq!(notify::unread(&a).unwrap(), Unread::default());

    // From a newer version, or damaged. What they may have turned off must not come back.
    let read = |saved: &[u8]| {
        a.with(|e| e.save_settings(saved)).unwrap();
        Settings::load(&a).unwrap()
    };
    let usual = Settings::default();
    assert_eq!(
        read(br#"{"on":false,"more":1}"#),
        Settings { on: false, ..usual }
    );
    let saved = br#"{"on":true,"sound":false,"shows":"code","on_x":"ask","knows_x":true}"#;
    let kept = Settings {
        sound: false,
        shows: Shows::Nothing,
        knows_x: true,
        ..usual
    };
    assert_eq!(read(saved), kept);
    assert_eq!(
        read(br#"{"on":"at night"}"#),
        Settings { on: false, ..usual }
    );
    let odd = br#"{"colours":"red","background":"lake","dim":99,"members":"?"}"#;
    assert_eq!(
        read(odd),
        Settings {
            dim: MOST_DIM,
            ..usual
        }
    );
    assert_eq!(read(b"?"), Settings::UNKNOWN);
    assert_eq!(read(b"[]"), Settings::UNKNOWN);
    a.stop().await;
}

fn app(node: Node) -> crate::App {
    stands_for(None, crate::Stage::Open(node))
}

fn stands_for(access: Option<Access>, stage: crate::Stage) -> crate::App {
    crate::App {
        access,
        stage: crate::RwLock::new(stage),
        closing: Default::default(),
        places: Default::default(),
        shown: Default::default(),
        joining: Default::default(),
        notices: Default::default(),
        picked: Default::default(),
        saving: Default::default(),
        profile: None,
        drawn: Default::default(),
    }
}

/// Changes can come from the page and from the menu by the clock at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn one_change_to_the_settings_does_not_undo_another() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let app = app(open(&dir, &relays).await);
    // Not read yet, so the usual ones must not take the place of what is saved.
    let quiet = Settings {
        on_x: OnX::Quit,
        ..Default::default()
    };
    app.with(|node| quiet.save(node)).await.unwrap();
    let nothing: Change = serde_json::from_str(r#"{"shows":"nothing","knows_x":true}"#).unwrap();
    let silent: Change = serde_json::from_str(r#"{"sound":false}"#).unwrap();
    let (one, two) = tokio::join!(
        app.change(|s| nothing.make(s)),
        app.change(|s| silent.make(s))
    );
    one.unwrap();
    two.unwrap();
    let both = Settings {
        shows: Shows::Nothing,
        sound: false,
        ..quiet
    };
    assert_eq!(
        app.notices.settings(),
        both,
        "and the page cannot set `knows_x`"
    );
    let saved = app.with(Settings::load).await.unwrap();
    assert_eq!(saved, both);
}

/// The menu by the clock has closed by then, so the window has to say it.
#[tokio::test(flavor = "multi_thread")]
async fn notifications_that_cannot_be_turned_off_say_so() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let app = app(open(&dir, &relays).await);
    app.switch().await.unwrap();
    assert!(!app.notices.settings().on);
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON meta WHEN new.name = 'settings'
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    )
    .unwrap();
    let why = app.switch().await.unwrap_err();
    assert!(
        why.starts_with("Notifications could not be turned on: This could not be saved."),
        "{why}"
    );
    assert!(!app.notices.settings().on, "as it was");
    db.execute_batch("DROP TRIGGER full").unwrap();
    app.switch().await.unwrap();
    assert!(app.notices.settings().on);
}

/// The profile is busy, and everything that waits for it holds up all the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_choice_by_the_clock_that_takes_long_says_so() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let app = Arc::new(app(open(&dir, &relays).await));
    // As the app does when it starts.
    app.with(|node| app.notices.load(node)).await.unwrap();
    let (said, heard) = mpsc::channel();
    let limit = Duration::from_millis(200);
    let switch = |said: mpsc::Sender<String>| {
        let what = app.switches_to();
        let working = crate::unless_done_in(limit, move || said.send(crate::slow(what)).unwrap());
        let app = app.clone();
        tokio::spawn(async move {
            app.switch().await.unwrap();
            drop(working);
        })
    };
    let (busy, free) = (app.clone(), Duration::from_secs(1));
    let (started, has_started) = mpsc::channel();
    let holds = std::thread::spawn(move || {
        let stage = busy.stage.blocking_read();
        let crate::Stage::Open(node) = &*stage else {
            panic!("it is open")
        };
        node.with(|_| {
            started.send(()).unwrap();
            std::thread::sleep(free);
        });
    });
    has_started.recv().unwrap();
    let asked = Instant::now();
    let switched = switch(said.clone());
    let why = heard.recv_timeout(free).unwrap();
    assert!(asked.elapsed() < free, "only once it was done");
    assert!(
        why.starts_with("Turning notifications off takes longer"),
        "{why}"
    );
    switched.await.unwrap();
    holds.join().unwrap();
    assert!(!app.notices.settings().on, "it still worked");

    // Usually it is done at once, and then there is nothing to say.
    switch(said).await.unwrap();
    assert!(app.notices.settings().on);
    let nothing = heard.recv_timeout(2 * limit);
    assert!(nothing.is_err(), "{nothing:?}");

    // Only a real menu can be clicked, so this checks that it is used there.
    let code: String = include_str!("main.rs").split_whitespace().collect();
    let used =
        "unless_done_in(LONG,move||{show(&stuck);let_=stuck.emit(\"unswitched\",slow(what));});";
    assert!(code.contains(used));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_says_who_needs_an_update_to_connect() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (a, b) = (open(&at_a, &relays).await, open(&at_b, &relays).await);
    a.with(|e| e.create_community()).unwrap();
    until("on a relay", || a.on_relay() && b.on_relay()).await;
    let invite = a.with(|e| e.create_invite()).unwrap();
    b.join(&invite).await.unwrap();
    until("connected", || a.connected().len() == 1).await;
    assert!(home(&a).unwrap().notices.is_empty());
    let (id, secret) = b.with(|e| (e.me(), e.endpoint_secret().unwrap()));
    a.with(|e| e.set_name(id, "Bob")).unwrap();
    // It comes a moment later, and nobody can be called without it.
    let has_address = || !a.with(|e| e.to_dial()).unwrap().is_empty();
    until("has his address", has_address).await;
    b.stop().await;
    let other = Net::start_other_version(secret, Relays::Test(relays));
    let other = other.await.unwrap();
    let answer = tokio::spawn(async move {
        while let Some(call) = other.accept().await {
            let _ = call.finish().await;
        }
    });
    let says = "You and Bob have versions of Tetherless that cannot connect. One of you needs to \
                update.";
    until("says so", || home(&a).unwrap().notices == [says]).await;
    answer.abort();
}

/// Stands in for Windows.
#[derive(Clone, Default)]
struct Screen(Arc<Mutex<Vec<String>>>);

impl notify::Popups for Screen {
    fn show(&self, popup: &notify::Popup) -> Result<(), String> {
        self.0.lock().unwrap().push(popup.title.clone());
        Ok(())
    }
    fn clear(&self) {
        self.0.lock().unwrap().push("cleared".into());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_pops_up_until_it_is_read() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (a, b) = (open(&at_a, &relays).await, open(&at_b, &relays).await);
    a.with(|e| e.create_community()).unwrap();
    until("on a relay", || a.on_relay() && b.on_relay()).await;
    let invite = a.with(|e| e.create_invite()).unwrap();
    b.join(&invite).await.unwrap();

    let app = Arc::new(app(a));
    let screen = Screen::default();
    let seen = |what: &[&str]| *screen.0.lock().unwrap() == *what;
    assert!(app.notices.popups.set(Box::new(screen.clone())).is_ok());
    // What the taskbar says, and how often the page was told to look.
    let (count, told) = (Arc::new(AtomicU64::new(99)), Arc::new(AtomicU64::new(0)));
    let telling = tokio::spawn({
        let (app, count, told) = (app.clone(), count.clone(), told.clone());
        async move {
            let draw = |now| count.store(now, Relaxed);
            let changed = || {
                told.fetch_add(1, Relaxed);
            };
            crate::tell(&app, draw, changed).await;
        }
    });
    until("the first look", || count.load(Relaxed) == 0).await;

    b.send("hi").unwrap();
    until("the message is there", || {
        // As the app does for every event.
        app.notices.look.notify_one();
        count.load(Relaxed) == 1
    })
    .await;
    assert!(screen.0.lock().unwrap()[0].ends_with(" sent a message"));
    assert_eq!(screen.0.lock().unwrap().len(), 1);
    assert_eq!(told.load(Relaxed), 1);

    // One that Windows could not show does not matter once everything is read.
    *crate::lock(&app.notices.broken) = Some("why".into());
    screen.0.lock().unwrap().clear();
    app.with(|node| node.with(|e| e.read_up_to(GENERAL, i64::MAX)))
        .await
        .unwrap();
    app.notices.look.notify_one();
    until("it is gone", || count.load(Relaxed) == 0).await;
    until("the page knows", || told.load(Relaxed) == 2).await;
    assert!(seen(&["cleared"]));
    assert_eq!(*crate::lock(&app.notices.broken), None);

    // Nobody would take away one that comes while the app closes.
    app.notices.end();
    let late = notify::Popup {
        title: "late".into(),
        body: String::new(),
        sound: false,
        channel: None,
    };
    app.notices.show(&late);
    assert!(seen(&["cleared", "cleared"]));

    let last = std::mem::replace(&mut *app.stage.write().await, crate::Stage::Closed);
    app.notices.look.notify_one();
    timeout(Duration::from_secs(10), telling)
        .await
        .expect("it ends with the profile")
        .unwrap();
    let crate::Stage::Open(a) = last else {
        panic!("it was open")
    };
    a.stop().await;
    b.stop().await;
    // Only a real app can start it.
    assert!(include_str!("main.rs").contains("tell(&teller.state::<App>(), draw, changed).await"));
}

/// They looked at the window for less than the time between two questions of the page, and a message
/// came meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_during_a_short_look_still_counts_afterwards() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (a, b) = (open(&at_a, &relays).await, open(&at_b, &relays).await);
    a.with(|e| e.create_community()).unwrap();
    until("on a relay", || a.on_relay() && b.on_relay()).await;
    let invite = a.with(|e| e.create_invite()).unwrap();
    b.join(&invite).await.unwrap();
    let mut events = a.events();
    let app = Arc::new(app(a));
    let looks = Arc::new(AtomicU64::new(0));
    let count = Arc::new(AtomicU64::new(99));
    let telling = tokio::spawn({
        let (app, looks, count) = (app.clone(), looks.clone(), count.clone());
        let draw = move |now| {
            count.store(now, Relaxed);
            looks.fetch_add(1, Relaxed);
        };
        async move { crate::tell(&app, draw, || {}).await }
    });
    until("the first look", || count.load(Relaxed) == 0).await;
    *crate::lock(&app.notices.chat) = Some(GENERAL);
    app.notices.check_using();
    assert_eq!(*crate::lock(&app.notices.using), None, "not in front yet");

    // The page has not asked since.
    app.notices.focus.store(true, Relaxed);
    b.send("hi").unwrap();
    while !matches!(events.recv().await.unwrap(), Event::Message(_)) {}
    let before = looks.load(Relaxed);
    app.notices.look.notify_one();
    until("it looked", || looks.load(Relaxed) > before).await;
    assert_eq!(count.load(Relaxed), 0, "they are looking at it");
    app.notices.focus.store(false, Relaxed);
    app.notices.check_using();
    until("it counts", || count.load(Relaxed) == 1).await;
    telling.abort();
    b.stop().await;
}

/// Nothing else may happen for a long time, so it has to try again by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_look_is_tried_again() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let node = open(&dir, &relays).await;
    node.with(|e| e.create_community()).unwrap();
    let app = Arc::new(app(node));
    // Opening it again would make the missing table.
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute_batch("ALTER TABLE messages RENAME TO away")
        .unwrap();
    let count = Arc::new(AtomicU64::new(99));
    let telling = tokio::spawn({
        let (app, count) = (app.clone(), count.clone());
        async move { crate::tell(&app, |now| count.store(now, Relaxed), || {}).await }
    });
    sleep(SHORT).await;
    assert_eq!(count.load(Relaxed), 99, "it cannot be read");
    db.execute_batch("ALTER TABLE away RENAME TO messages")
        .unwrap();
    until("it looked again", || count.load(Relaxed) == 0).await;
    telling.abort();
}

/// Opening the app again must bring back a window that the X took away.
#[test]
fn opening_it_again_shows_the_one_that_runs() {
    use tetherless_client::Error;
    let dir = TempDir::new().unwrap();
    let at = dir.path();
    let busy = || Err::<(), _>(Error::from(tetherless_store::Error::InUse));
    let runs = std::thread::scope(|s| {
        let answers = s.spawn(|| {
            let started = Instant::now();
            while !again::asked(at) && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            started.elapsed() < Duration::from_secs(10)
        });
        assert!(again::open(at, Some((Duration::from_secs(20), SHORT)), busy).is_none());
        answers.join().unwrap()
    });
    assert!(runs, "it was asked");

    // Nobody answers, because it closed just then, or because something else has the profile open.
    let tries = Cell::new(0);
    let closed = || {
        tries.set(tries.get() + 1);
        if tries.get() == 1 { busy() } else { Ok(()) }
    };
    assert!(matches!(
        again::open(at, Some((SHORT, SHORT)), closed),
        Some(Ok(()))
    ));
    assert!(
        matches!(again::open(at, Some((SHORT, again::CLOSES)), busy), Some(Err(e)) if e.in_use())
    );
    assert!(!again::asked(at), "it leaves nothing behind");
    // Windows started it, and the running copy must not show up because of that.
    assert!(again::open(at, None, busy).is_none() && !again::asked(at));

    // It was quit a moment ago, and takes longer to close than it may take to answer.
    again::closing(at, true);
    let began = Instant::now();
    let closing = || match began.elapsed() < Duration::from_secs(5) {
        true => busy(),
        false => Ok(()),
    };
    assert!(matches!(
        again::open(at, Some((again::PATIENCE, again::CLOSES)), closing),
        Some(Ok(()))
    ));
    assert!(
        began.elapsed() < Duration::from_secs(7),
        "at once after that"
    );
    assert!(
        !again::asked(at),
        "or the new one would think that it was asked"
    );
    again::closing(at, false);
    assert_eq!(std::fs::read_dir(at).unwrap().count(), 0);

    // It says that it has closed a moment before the profile is free.
    again::closing(at, true);
    let began = Instant::now();
    let nearly = || match began.elapsed().as_millis() {
        0..900 => busy(),
        900..1200 => {
            again::closing(at, false);
            busy()
        }
        _ => Ok(()),
    };
    let waits = Some((Duration::from_millis(800), again::CLOSES));
    assert!(matches!(again::open(at, waits, nearly), Some(Ok(()))));

    // Other problems are not the running copy's.
    let damaged = || Err::<(), _>(Error::Damaged);
    let began = Instant::now();
    assert!(matches!(
        again::open(at, Some((Duration::from_secs(20), SHORT)), damaged),
        Some(Err(Error::Damaged))
    ));
    assert!(began.elapsed() < Duration::from_secs(5));
}

/// The app as it is when it starts with this profile.
fn started(dir: &TempDir, relays: &RelayMap) -> crate::App {
    let profile = Profile::claim(dir.path()).unwrap();
    let stage = match profile.needs().unwrap() {
        Needs::Nothing => crate::Stage::Starting,
        Needs::Choice => crate::Stage::Asks(Asks::Choice),
        Needs::Passphrase => crate::Stage::Asks(Asks::Passphrase),
    };
    let marks = Marks::Folder(dir.path().join("marks"));
    let access = Access::new(profile, marks, Relays::Test(relays.clone()));
    stands_for(Some(access), stage)
}

async fn quit(app: crate::App) {
    if let crate::Stage::Open(node) = app.stage.into_inner() {
        node.stop().await;
    }
}

async fn asks(app: &crate::App) -> Option<Asks> {
    match &*app.stage.read().await {
        crate::Stage::Asks(asks) => Some(*asks),
        _ => None,
    }
}

async fn all_texts(app: &crate::App) -> Vec<String> {
    app.with(|node| Ok(texts(node))).await.unwrap()
}

async fn on_relay(app: &crate::App) {
    let started = Instant::now();
    // An invite needs the address, and the app hears of that a moment after it is connected.
    let ready = |node: &Node| Ok(node.on_relay() && node.with(|e| e.is_online()));
    while !app.with(ready).await.unwrap() {
        assert!(started.elapsed() < Duration::from_secs(60));
        sleep(Duration::from_millis(50)).await;
    }
}

const ONE: Option<&str> = Some("correct horse");
const TWO: Option<&str> = Some("battery staple");

#[tokio::test(flavor = "multi_thread")]
async fn a_passphrase_can_be_chosen_typed_and_changed() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (dir, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let a = started(&dir, &relays);
    assert_eq!(asks(&a).await, Some(Asks::Choice));
    assert!(a.enter(Asks::Passphrase, ONE).await.is_err(), "not asked");
    assert!(crate::locked::long_enough(Some("sevench")).is_err());
    assert!(crate::locked::long_enough(Some("ééééßßßß")).is_ok());
    // Two clicks. The second one must not count as a try.
    let (first, second) = tokio::join!(a.enter(Asks::Choice, ONE), a.enter(Asks::Choice, ONE));
    assert!(first.is_ok());
    assert_eq!(second.err().unwrap(), "This was already done.");
    assert!(a.access.as_ref().unwrap().has_passphrase());

    a.with(|n| n.with(|e| e.create_community())).await.unwrap();
    on_relay(&a).await;
    let invite = a.with(|n| n.with(|e| e.create_invite())).await.unwrap();
    let b = started(&at_b, &relays);
    b.enter(Asks::Choice, TWO).await.unwrap();
    on_relay(&b).await;
    let join = b.stage.read().await;
    let crate::Stage::Open(node) = &*join else {
        panic!("it is open")
    };
    node.join(&invite).await.unwrap();
    drop(join);
    a.with(|n| n.send("before")).await.unwrap();
    // Otherwise "after" may be from the same second, and then either can come first.
    timeout(Duration::from_secs(60), async {
        while all_texts(&b).await.is_empty() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let me = a.with(|n| Ok(n.with(|e| e.me()))).await.unwrap();

    // The current one is wrong or missing, or the new one is too short.
    for (current, new) in [(TWO, TWO), (None, TWO), (ONE, Some("short"))] {
        let (events, changed) = a.change_passphrase(current, new).await;
        assert!(events.is_none() && changed.is_err());
        assert_eq!(a.with(|_| Ok(())).await, Ok(()), "still open");
    }
    let (events, changed) = a.change_passphrase(ONE, TWO).await;
    changed.unwrap();
    let mut events = events.expect("the app hears what happens from now on");
    assert_eq!(all_texts(&a).await, ["before"]);
    assert_eq!(a.with(|n| Ok(n.with(|e| e.me()))).await.unwrap(), me);

    // They find each other again without doing anything.
    b.with(|n| n.send("after")).await.unwrap();
    timeout(Duration::from_secs(60), async {
        while all_texts(&a).await.len() < 2 {
            events.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    a.with(|n| n.send("still works")).await.unwrap();
    timeout(Duration::from_secs(60), async {
        while all_texts(&b).await.len() < 3 {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    quit(a).await;

    let a = started(&dir, &relays);
    assert_eq!(asks(&a).await, Some(Asks::Passphrase));
    assert!(a.with(|_| Ok(())).await.is_err(), "nothing can be read yet");
    for _ in 0..5 {
        let why = a.enter(Asks::Passphrase, ONE).await.err().unwrap();
        assert!(why.contains("isn't right"), "{why}");
    }
    assert_eq!(asks(&a).await, Some(Asks::Passphrase));
    a.enter(Asks::Passphrase, TWO).await.unwrap();
    assert_eq!(all_texts(&a).await, ["before", "after", "still works"]);
    assert!(
        a.start_again("DELETE").await.is_err(),
        "not once it is open"
    );

    let (_, off) = a.change_passphrase(TWO, None).await;
    assert_eq!(off.is_err(), ALWAYS);
    if !ALWAYS {
        assert!(!a.access.as_ref().unwrap().has_passphrase());
        quit(a).await;
        let a = started(&dir, &relays);
        let engine = a.access.as_ref().unwrap().engine(None).unwrap();
        assert!(a.start(engine).await.is_some(), "it opens by itself");
        assert_eq!(all_texts(&a).await.len(), 3);
        let (_, on) = a.change_passphrase(None, ONE).await;
        on.unwrap();
        quit(a).await;
        assert_eq!(asks(&started(&dir, &relays)).await, Some(Asks::Passphrase));
    } else {
        quit(a).await;
    }
    quit(b).await;
}

/// All the way from forgetting it to being back in the group.
#[tokio::test(flavor = "multi_thread")]
async fn someone_who_forgot_it_can_start_again() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (at_a, at_b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (a, b) = (started(&at_a, &relays), started(&at_b, &relays));
    a.enter(Asks::Choice, ONE).await.unwrap();
    b.enter(Asks::Choice, ONE).await.unwrap();
    a.with(|n| n.with(|e| e.create_community())).await.unwrap();
    on_relay(&a).await;
    let join = async |b: &crate::App| {
        on_relay(b).await;
        let invite = a.with(|n| n.with(|e| e.create_invite())).await.unwrap();
        let crate::Stage::Open(node) = &*b.stage.read().await else {
            panic!("it is open")
        };
        node.join(&invite).await.unwrap();
        node.with(|e| e.me())
    };
    let old = join(&b).await;
    b.with(|n| n.send("a secret")).await.unwrap();
    // Copied by hand, before anything was forgotten.
    let copy = TempDir::new().unwrap();
    quit(b).await;
    for name in ["profile.key", "profile.db"] {
        std::fs::copy(at_b.path().join(name), copy.path().join(name)).unwrap();
    }
    let b = started(&at_b, &relays);
    b.enter(Asks::Passphrase, ONE).await.unwrap();
    b.with(|n| n.send("later")).await.unwrap();
    quit(b).await;

    let b = started(&at_b, &relays);
    for typed in ["", "delete", "DELETE "] {
        assert!(b.start_again(typed).await.is_err());
        assert_eq!(asks(&b).await, Some(Asks::Passphrase));
    }
    assert!(at_b.path().join("profile.db").exists());
    b.start_again("DELETE").await.unwrap();
    assert_eq!(asks(&b).await, Some(Asks::Choice));
    assert!(!at_b.path().join("profile.db").exists() && !at_b.path().join("profile.key").exists());

    b.enter(Asks::Choice, TWO).await.unwrap();
    assert!(all_texts(&b).await.is_empty());
    let new = join(&b).await;
    assert_ne!(new, old, "nothing ties them together");
    let people = a.with(|n| Ok(home(n)?.people.len())).await.unwrap();
    assert_eq!(people, 3, "the old one stays until someone removes it");
    quit(b).await;
    quit(a).await;

    // Someone puts the old copy back. It must not use its message keys twice, so it has to be noticed.
    for name in ["profile.key", "profile.db"] {
        std::fs::copy(copy.path().join(name), at_b.path().join(name)).unwrap();
    }
    let b = started(&at_b, &relays);
    b.enter(Asks::Passphrase, ONE).await.unwrap();
    assert!(b.with(|n| Ok(n.with(|e| e.is_old_copy()))).await.unwrap());
    quit(b).await;
}

/// As when the disk is full. Only the old passphrase may open it then, and at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_fails_leaves_the_profile_open() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = started(&dir, &relays);
    a.enter(Asks::Choice, ONE).await.unwrap();
    a.with(|n| n.with(|e| e.create_community())).await.unwrap();
    a.with(|n| n.send("kept")).await.unwrap();
    let in_the_way = dir.path().join("profile.key.new");
    std::fs::create_dir(&in_the_way).unwrap();
    let (events, changed) = a.change_passphrase(ONE, TWO).await;
    assert!(events.is_some());
    let why = changed.unwrap_err();
    assert!(why.starts_with("Nothing was changed"), "{why}");
    assert_eq!(all_texts(&a).await, ["kept"]);
    quit(a).await;
    std::fs::remove_dir(in_the_way).unwrap();
    let a = started(&dir, &relays);
    assert!(a.enter(Asks::Passphrase, TWO).await.is_err());
    a.enter(Asks::Passphrase, ONE).await.unwrap();
    quit(a).await;
}

/// Another program had the database open, so only the key could be deleted at first. Whatever they type
/// then must not become the passphrase of a new profile.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_up_deletion_asks_again_before_making_a_profile() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = started(&dir, &relays);
    a.enter(Asks::Choice, ONE).await.unwrap();
    quit(a).await;
    let a = started(&dir, &relays);
    // A folder cannot be deleted like a file.
    let in_the_way = dir.path().join("profile.db.new");
    std::fs::create_dir(&in_the_way).unwrap();
    let why = a.start_again("DELETE").await.unwrap_err();
    assert!(why.starts_with("Not everything could be deleted"), "{why}");
    assert_eq!(asks(&a).await, Some(Asks::Passphrase));
    assert!(a.enter(Asks::Passphrase, Some("x")).await.is_err());
    std::fs::remove_dir(in_the_way).unwrap();
    let why = a.enter(Asks::Passphrase, Some("x")).await.err().unwrap();
    assert!(why.contains("was deleted"), "{why}");
    assert_eq!(asks(&a).await, Some(Asks::Choice));
    assert!(!dir.path().join("profile.key").exists());
    quit(a).await;
}

/// The key was made, but the database could not be. The next try must fit that key.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_that_was_only_half_made_is_asked_about_as_it_is() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = started(&dir, &relays);
    let in_the_way = dir.path().join("profile.db-wal");
    std::fs::write(&in_the_way, "").unwrap();
    assert!(a.enter(Asks::Choice, ONE).await.is_err());
    assert_eq!(asks(&a).await, Some(Asks::Passphrase));
    std::fs::remove_file(&in_the_way).unwrap();
    a.enter(Asks::Passphrase, ONE).await.unwrap();
    quit(a).await;
    if !ALWAYS {
        let dir = TempDir::new().unwrap();
        let a = started(&dir, &relays);
        std::fs::write(dir.path().join("profile.db-wal"), "").unwrap();
        assert!(a.enter(Asks::Choice, None).await.is_err());
        let stage = a.stage.read().await;
        assert!(matches!(&*stage, crate::Stage::Failed(why) if why.contains("open it again")));
    }
}

fn area(x: i32, y: i32, width: u32, height: u32) -> Area {
    Area {
        x,
        y,
        width,
        height,
    }
}

/// With a taskbar at the bottom.
fn monitor(area: Area, scale: f64) -> Monitor {
    let free = Area {
        height: area.height - 48,
        ..area
    };
    Monitor {
        screen: place::Screen { area, scale },
        free,
    }
}

/// The main one, one on its left that stands upright, and one on its right at another scale.
fn monitors() -> [Monitor; 3] {
    [
        monitor(area(0, 0, 1920, 1080), 1.0),
        monitor(area(-1080, -400, 1080, 1920), 1.0),
        monitor(area(1920, 0, 3840, 2160), 1.5),
    ]
}

fn place(window: Area, on: Monitor) -> Place {
    Place {
        window,
        frame: (20, 50),
        maximised: false,
        screen: on.screen,
    }
}

#[test]
fn the_window_opens_where_it_was_left() {
    let all = monitors();
    for left in [
        place(area(200, 100, 1100, 720), all[0]),
        place(area(-1000, 600, 900, 1100), all[1]),
        place(area(2500, 300, 1650, 1080), all[2]),
        // At the edge, as Windows puts it, and partly over it.
        place(area(-7, 0, 960, 1032), all[0]),
        place(area(1700, 900, 1100, 720), all[0]),
    ] {
        for maximised in [false, true] {
            let left = Place { maximised, ..left };
            assert_eq!(left.fit(&all), Some(left));
            // The order says which one is the main one. That does not matter.
            let mut other = all;
            other.reverse();
            assert_eq!(left.fit(&other), Some(left));
        }
    }
}

#[test]
fn the_window_never_opens_out_of_reach() {
    let all = monitors();
    let inside = |place: Place, m: Monitor| {
        let (w, free) = (place.window, m.free);
        place.screen == m.screen
            && w.x >= free.x
            && w.y >= free.y
            && w.x + w.width as i32 <= free.x + free.width as i32
            && w.y + w.height as i32 <= free.y + free.height as i32
    };
    // Its monitor is gone.
    let left = place(area(-1000, 600, 900, 1100), all[1]);
    let to = left.fit(&all[..1]).unwrap();
    assert!(inside(to, all[0]), "{to:?}");
    assert_eq!(to.window.width, 900);

    // The scale differs, so it keeps the size that they see.
    let left = place(area(2500, 300, 1650, 900), all[2]);
    let to = left.fit(&all[..1]).unwrap();
    assert!(inside(to, all[0]), "{to:?}");
    assert_eq!((to.window.width, to.window.height), (1100, 600));

    // It is still maximised there.
    let left = Place {
        maximised: true,
        ..left
    };
    assert!(left.fit(&all[..1]).unwrap().maximised);

    // The monitor is there, but the title bar is above it, behind the taskbar, or beside it.
    for (x, y) in [(200, -700), (200, 1050), (1900, 100), (-1080, 100)] {
        let left = place(area(x, y, 1100, 720), all[0]);
        let to = left.fit(&all[..1]).unwrap();
        assert!(inside(to, all[0]), "{to:?}");
    }

    // Numbers that make no sense do no harm.
    for window in [
        area(i32::MAX, i32::MAX, u32::MAX, u32::MAX),
        area(i32::MIN, i32::MIN, u32::MAX, 0),
    ] {
        let to = place(window, all[1]).fit(&all[..1]).unwrap();
        assert!(inside(to, all[0]), "{to:?}");
    }
    assert_eq!(left.fit(&[]), None);
}

/// It stays here for a while. What is saved then?
fn stays(track: &mut Track, now: Place, screens: &[place::Screen]) -> Option<Place> {
    track.note(Some(now), None, screens.to_vec());
    track.settle();
    track.take_unsaved()
}

#[test]
fn only_their_own_moves_are_saved() {
    let all = monitors();
    let screens = all.map(|m| m.screen);
    let first = place(area(200, 100, 1100, 720), all[0]);
    let mut track = Track::default();
    track.opened(Some(first), true, true);
    assert_eq!(stays(&mut track, first, &screens), None);

    let left = place(area(-1000, 600, 900, 1100), all[1]);
    assert_eq!(stays(&mut track, left, &screens), Some(left));
    track.not_saved(left);
    assert_eq!(track.take_unsaved(), Some(left), "it tries again");
    assert_eq!(track.take_unsaved(), None);

    // They turn that monitor off, and Windows moves the window, in steps.
    let step = place(area(0, 0, 900, 1100), all[0]);
    track.note(Some(step), None, screens[..1].to_vec());
    assert_eq!(stays(&mut track, first, &screens[..1]), None);
    // Now they move it themselves.
    let next = place(area(300, 100, 1100, 720), all[0]);
    assert_eq!(stays(&mut track, next, &screens[..1]), Some(next));
    // One that failed does not replace a newer one.
    track.note(Some(first), None, screens.to_vec());
    track.settle();
    track.not_saved(next);
    assert_eq!(track.take_unsaved(), Some(first));

    // It opened elsewhere, because its monitor was gone.
    track.opened(Some(first), true, true);
    assert_eq!(stays(&mut track, first, &screens[..1]), None);

    // The very first time, there is nothing better.
    track.opened(Some(first), false, true);
    assert_eq!(track.take_unsaved(), Some(first));
}

/// Some systems say only later where the window opened, or not while it is minimised.
#[test]
fn where_it_opened_is_not_a_move() {
    let all = monitors();
    let screens = all.map(|m| m.screen);
    let wanted = place(area(200, 100, 1100, 720), all[0]);
    let real = place(area(202, 140, 1100, 720), all[0]);
    let mut track = Track::default();
    track.opened(Some(wanted), true, false);
    assert_eq!(stays(&mut track, real, &screens), None);
    assert_eq!(stays(&mut track, wanted, &screens), Some(wanted));

    track.opened(None, false, true);
    assert_eq!(stays(&mut track, real, &screens), Some(real));
    assert_eq!(stays(&mut track, wanted, &screens), Some(wanted));
}

/// They may move it and minimise it at once. And Windows would send a window that fills half a screen
/// back to an older place.
#[test]
fn a_minimised_window_keeps_where_it_was_seen() {
    let all = monitors();
    let screens = all.map(|m| m.screen);
    let start = place(area(200, 100, 1100, 720), all[0]);
    let moved = place(area(-1000, 600, 900, 1100), all[1]);
    let mut track = Track::default();
    track.opened(Some(start), true, true);
    track.note(Some(moved), None, screens.to_vec());
    track.note(None, None, screens.to_vec());
    track.settle();
    assert_eq!(track.take_unsaved(), Some(moved));
    track.note(None, None, screens.to_vec());
    track.settle();
    assert_eq!(track.take_unsaved(), None);
}

/// They may move it and maximise it at once, or drag it to the top of the screen. Only Windows knows
/// what it goes back to then.
#[test]
fn a_maximised_window_remembers_what_it_goes_back_to() {
    let all = monitors();
    let screens = all.map(|m| m.screen);
    let small = place(area(200, 100, 1100, 720), all[0]);
    let maximised = |on: Monitor| Place {
        maximised: true,
        ..place(on.free, on)
    };
    let mut track = Track::default();
    let mut after = |on: Monitor, back: Option<Area>| {
        track.opened(Some(small), true, true);
        // Along the way, and full before Windows says that it is maximised.
        track.note(
            Some(place(area(900, -20, 1100, 720), all[0])),
            None,
            screens.to_vec(),
        );
        let scale = on.screen.scale;
        let full = Place {
            frame: ((20.0 * scale) as u32, (50.0 * scale) as u32),
            ..place(on.free, on)
        };
        track.note(Some(full), None, screens.to_vec());
        track.note(Some(maximised(on)), back, screens.to_vec());
        track.note(None, None, screens.to_vec());
        track.settle();
        let saved = track.take_unsaved().unwrap();
        assert!(saved.maximised);
        assert_eq!(
            saved.screen, on.screen,
            "it must open on the monitor that it fills"
        );
        saved.window
    };
    let outer = area(200, 100, 1120, 770);
    assert_eq!(after(all[0], Some(outer)), small.window);
    assert_eq!(after(all[1], Some(outer)), area(-880, -300, 1100, 720));
    let there = area(-1000, 600, 920, 1150);
    assert_eq!(after(all[1], Some(there)), area(-1000, 600, 900, 1100));
    // The frame is thicker at another scale.
    let there = area(2500, 300, 1680, 1155);
    assert_eq!(after(all[2], Some(there)), area(2500, 300, 1650, 1080));

    // A system that does not say so.
    let moved = place(area(-1000, 600, 900, 1100), all[1]);
    track.opened(Some(small), true, true);
    track.note(Some(moved), None, screens.to_vec());
    let there = stays(&mut track, maximised(all[1]), &screens).unwrap();
    assert_eq!(there.window, moved.window);
    track.opened(Some(small), true, true);
    let there = stays(&mut track, maximised(all[1]), &screens).unwrap();
    assert_eq!(there.window, area(-880, -300, 1100, 720));
    assert_eq!(there.screen, all[1].screen);
}

#[test]
fn a_taskbar_at_the_left_or_top_is_counted() {
    let mut on = monitors()[1];
    let at = area(-1000, 600, 900, 1100);
    assert_eq!(on.with_taskbar(at), at);
    on.free = area(-1020, -360, 1020, 1880);
    assert_eq!(on.with_taskbar(at), area(-940, 640, 900, 1100));
}

#[test]
fn the_place_is_saved_in_the_profile() {
    let dir = TempDir::new().unwrap();
    let open = || {
        let marks = Marks::Folder(dir.path().join("marks"));
        Engine::open_with(dir.path(), None, marks).unwrap()
    };
    let mut engine = open();
    assert_eq!(Place::load(&engine), None);
    let left = Place {
        maximised: true,
        ..place(area(-1000, 600, 900, 1100), monitors()[2])
    };
    left.save(&mut engine).unwrap();
    drop(engine);
    let mut engine = open();
    assert_eq!(Place::load(&engine), Some(left));
    let mut odd = left;
    odd.screen.scale = 0.0;
    odd.save(&mut engine).unwrap();
    assert_eq!(Place::load(&engine), None);
    engine.save_place(b"nonsense").unwrap();
    assert_eq!(Place::load(&engine), None);
}

/// Only a real window can be moved, so this checks that the answers above are used.
#[test]
fn the_window_uses_the_saved_place() {
    let left = place(area(2500, 300, 1650, 1080), monitors()[2]);
    let settings = crate::settings(Some(left), false);
    assert_eq!((settings.width, settings.height), (1100.0, 720.0));
    assert_eq!(settings.y, Some(200.0));
    let left = Place {
        maximised: true,
        ..left
    };
    let settings = crate::settings(Some(left), false);
    assert!(
        !settings.visible && !settings.maximized,
        "or it shows before it is ready"
    );
    let settings = crate::settings(None, false);
    assert_eq!((settings.x, settings.y), (None, None));

    let code = include_str!("main.rs").lines();
    let code = code.filter(|line| !line.trim_start().starts_with("//"));
    let code: String = code.flat_map(str::split_whitespace).collect();
    for used in [
        "letplace=engine.as_ref().and_then(Place::load);\
         letquietly=quietly&&engine.is_some();\
         open_window(app,window_files.clone(),place,asks,quietly)?;",
        "fnmoved(app:&AppHandle){note_place(app);letplaces=&app.state::<App>().places;places.moved.notify_one();",
        "ifletStage::Open(node)=last{\
         lock(&state.places.track).settle();save_place(&state.places,&node);node.stop()",
        "None=>saved.and_then(|place|place.fit(&monitors)),};\
         ifasks.is_some(){*lock(&app.state::<App>().places.size)=Size::Small;}\
         letsettings=WindowConfig{focus:!quietly,..settings(to,asks.is_some())};\
         window(app,files,&settings)?;",
        "(None,_,_)=>placed(&window,to,saved),}cover(app.handle(),true);window.show()}",
        // Windows started it, so nobody sees it until they open it.
        "(None,_,_)ifquietly=>{*lock(&app.state::<App>().places.size)=Size::Hidden(saved);returnOk(());}",
        // The monitors may be others by then.
        "ifletSome(saved)=waits{\
         letto=saved.and_then(|place|place.fit(&monitors(window.app_handle())));\
         ifletSome(to)=to{put(window,to);}placed(window,to,saved);}}",
        // Nobody would see why it did not start.
        "iffailed&&hidden{show(&app);}",
        "ifquietly&&!folder.as_deref().is_some_and(Profile::is_in){return;}",
        "letwaits=(!quietly).then_some((again::PATIENCE,again::CLOSES));again::open(folder,waits,",
        "appear(&window);let_=window.show();",
        ".opened(at.or(saved),saved.is_some(),exact);\
         ifmaximised&&!already{let_=window.maximize();}\
         async_runtime::spawn(follow(app.clone()));}",
        "settle_place(&app);match&*state.stage.read().await{\
         Stage::Starting=>continue,Stage::Open(node)=>save_place(places,node),",
        "Some(on.with_taskbar(Area{",
        "fnclose(window:WebviewWindow)->Result<(),String>{settle_place(window.app_handle());",
    ] {
        assert!(code.contains(used), "{used}");
    }
    assert!(
        !code.contains("cursor_position"),
        "the mouse does not matter"
    );
}

/// It must open in the middle of the main monitor, wherever the mouse is, and grow around its middle.
#[test]
fn the_small_window_is_in_the_middle_and_stays_in_sight() {
    let [main, left, right] = monitors();
    let to = main.middle((480.0, 250.0), None);
    assert_eq!(to.window, area(720, 375, 480, 250));
    let big = right.middle((480.0, 250.0), None).window;
    assert_eq!((big.width, big.height), (720, 375), "at its scale");

    // The real frame, once Windows has made it.
    let to = Place {
        frame: (16, 39),
        ..to
    };
    let to = main.middle((480.0, 250.0), Some(to.frame));
    assert_eq!(to.window, area(712, 371, 480, 250), "with its frame");
    let grown = to.resized((480, 600), &main);
    assert_eq!(grown.window, area(712, 196, 480, 600));
    assert_eq!(grown.resized((480, 250), &main).window, to.window);

    // They moved it to a corner of the one on the left.
    let low = Place {
        window: area(-500, 1200, 480, 250),
        screen: left.screen,
        ..to
    };
    let grown = low.resized((480, 600), &left).window;
    assert_eq!(grown, area(-500, 1520 - 48 - 600 - 39, 480, 600));
    // More than there is room for. The page scrolls then.
    let grown = low.resized((4000, 4000), &left).window;
    assert_eq!(grown, area(-1080, -400, 1080 - 16, 1920 - 48 - 39));
}

/// Only a real window shows this, so it reads the code.
#[test]
fn the_small_window_is_never_the_place_to_go_back_to() {
    let settings = crate::settings(None, true);
    assert!(!settings.resizable && !settings.maximizable && !settings.visible);
    assert_eq!((settings.min_width, settings.min_height), (None, None));

    let code = include_str!("main.rs").lines();
    let code = code.filter(|line| !line.trim_start().starts_with("//"));
    let code: String = code.flat_map(str::split_whitespace).collect();
    for used in [
        "fnnote_place(app:&AppHandle){if!app.state::<App>().places.whole(){return;}",
        "Some(asks)=>monitors.first().map(|m|m.middle(small(asks),None)),",
        "leave_small(app).await;matchentered{",
        "make_blank(app).await;",
        "grow(&handle,true);",
        "letslowly=slowly&&!places.still.load(Relaxed);\
         if!to.is_some_and(|to|slowly&&glide(&window,to)){",
        // Or it is no longer maximised, or Windows never animates it again.
        "elseifto.maximised{not_smaller(window);let_=window.maximize();tetherless_front::maximise(",
        "drop(still);let_=page.show();",
        // Or the keyboard is lost, or taken from another program.
        "ifstate.notices.in_front(){let_=page.set_focus();}there}",
        // Or the X could leave it running where nobody sees that it waits for the passphrase.
        "letopen=open&&self.places.whole();",
        "node.with(|e|Place::load(e))}_=>None,};make_blank(app).await;",
        "ifminimised(&window){return;}",
        "ifminimised(&window){*lock(size)=Size::Grows(saved);return;}",
        "if!matches!(*lock(&app.places.size),Size::Small){return;}",
    ] {
        assert!(code.contains(used), "{used}");
    }
    // It would give up the front, or take it from another program.
    let (_, grow) = code.split_once("fngrow(").unwrap();
    let (grow, _) = grow.split_once("#[tauri::command]").unwrap();
    for never in ["window.hide()", "window.show()", "window.set_focus()"] {
        assert!(!grow.contains(never), "{never}");
    }
}

/// Only that one may come to the front when the app is opened again.
#[test]
fn a_second_copy_knows_which_one_runs() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path();
    assert_eq!(again::runs_with(at), None);
    // A crash left this behind.
    std::fs::write(at.join("tetherless-runs"), "900").unwrap();
    again::runs(at);
    assert_eq!(again::runs_with(at), Some(std::process::id()));
    std::fs::write(at.join("tetherless-runs"), "x").unwrap();
    assert_eq!(again::runs_with(at), None);
    let code: String = include_str!("main.rs").split_whitespace().collect();
    // At once, or another copy opened meanwhile would find an older number.
    let claims = "letprofile=Profile::claim(folder)?;";
    let (_, then) = code.split_once(claims).unwrap();
    let (comment, _) = then.split_once("again::runs(folder);").unwrap();
    assert!(comment.starts_with("//") && !comment.contains(';'));
}

/// Someone who clicks twice opens a second copy, which asks the first one to show its window. That one may
/// not have drawn anything yet.
#[test]
fn opening_it_twice_does_not_show_an_empty_window() {
    let code = include_str!("main.rs").lines();
    let code = code.filter(|line| !line.trim_start().starts_with("//"));
    let code: String = code.flat_map(str::split_whitespace).collect();
    let (_, shows) = code.split_once("fnshow_channel(").unwrap();
    let (shows, _) = shows.split_once("fnto_front(").unwrap();
    // A window that Windows started out of sight was never covered.
    assert!(shows.contains(
        "letdrawn=||app.state::<App>().drawn.load(SeqCst);\
         if!drawn(){cover(app,true);}ifdrawn(){reveal(app);}ifletSome(window)"
    ));
    assert_eq!(shows.matches("reveal(").count(), 1);
    // Whoever is late has to show it, or nobody would.
    for late in [
        "fnready(app:AppHandle){app.state::<App>().drawn.store(true,SeqCst);reveal(&app);}",
        "sleep(DRAWN).await;handle.state::<App>().drawn.store(true,SeqCst);insist(",
    ] {
        assert!(code.contains(late), "{late}");
    }
}

/// Nobody could see the window if Windows refused once and nothing tried again.
#[tokio::test]
async fn it_tries_again_to_show_the_window() {
    let tries = Cell::new(0);
    let works = || {
        tries.set(tries.get() + 1);
        tries.get() == 3
    };
    crate::insist(works, Duration::from_millis(1)).await;
    assert_eq!(tries.get(), 3, "until it works, and no more");
    let code: String = include_str!("main.rs").split_whitespace().collect();
    assert!(code.contains("insist(||reveal(&handle),"));
}

/// Tauri presses Alt if Windows does not let the window come to the front, and its menus press keys for
/// copying and pasting.
#[test]
fn nothing_presses_keys_for_them() {
    let code: String = include_str!("main.rs").split_whitespace().collect();
    assert_eq!(code.matches("window.set_focus()").count(), 1);
    assert!(code.contains("#[cfg(not(windows))]let_=window.set_focus();}"));
    assert!(code.contains("let_=window.unminimize();to_front(&window);"));
    for never in ["PredefinedMenuItem", "fullscreen", "SendInput"] {
        assert!(!code.contains(never), "{never}");
    }
    let again: String = include_str!("again.rs").split_whitespace().collect();
    assert!(again.contains("tetherless_front::let_in_front(program);}letasks=fs::write("));
}

#[test]
fn the_window_grows_evenly() {
    let [main, left, _] = monitors();
    let small = main.middle((480.0, 250.0), Some((16, 39))).outer();
    assert_eq!((small.width, small.height), (496, 289));
    let edges = |at: Area| {
        let (right, bottom) = (at.x + at.width as i32, at.y + at.height as i32);
        [at.x, at.y, right, bottom]
    };
    for to in [
        area(100, 80, 1400, 800),
        area(small.x, small.y, 700, 500),
        // On another monitor.
        area(-900, -300, 800, 1200),
        main.filled((16, 39)),
        left.filled((16, 39)),
    ] {
        assert_eq!(small.towards(to, 0.0), small);
        assert_eq!(small.towards(to, 1.0), to);
        assert_eq!(small.towards(to, 7.0), to, "never further");
        let (first, last) = (edges(small), edges(to));
        let mut before = first;
        for step in 1..=60 {
            let now = edges(small.towards(to, f64::from(step) / 60.0));
            for i in 0..4 {
                let way = (last[i] - first[i]).signum();
                assert!((now[i] - before[i]) * way >= 0, "never back");
                assert!((last[i] - now[i]) * way >= 0, "never outside");
                let most = f64::from((last[i] - first[i]).abs()) / 60.0 * 1.5 + 1.0;
                assert!(f64::from((now[i] - before[i]).abs()) <= most, "no jump");
            }
            before = now;
        }
    }
}

#[test]
fn a_maximised_window_grows_to_all_but_the_taskbar() {
    let mut on = monitors()[0];
    on.free = area(0, 40, 1920, 1040);
    assert_eq!(on.filled((16, 39)), area(-8, 32, 1936, 1056));
    let at = area(300, 200, 800, 600);
    assert_eq!(on.without_taskbar(at), area(300, 160, 800, 600));
    assert_eq!(on.with_taskbar(on.without_taskbar(at)), at);
}

/// Or it flashes in another colour when it opens.
#[test]
fn the_window_starts_in_the_colours_of_the_page() {
    let code = include_str!("main.rs");
    let (_, code) = code.split_once("fn background(").unwrap();
    let (code, _) = code.split_once("\n}").unwrap();
    let style = include_str!("../../src/style.css");
    for (name, small) in [("solid", true), ("sky-0", false)] {
        let start = format!("--{name}: light-dark(");
        let both = style.split_once(&start).unwrap().1;
        let both = both.split_once(");").unwrap().0.split(", ");
        for (dark, colour) in [false, true].into_iter().zip(both) {
            let colour = colour.strip_prefix('#').unwrap();
            let colour: String = match colour.len() {
                3 => colour.chars().flat_map(|c| [c, c]).collect(),
                _ => colour.into(),
            };
            let parts =
                [&colour[..2], &colour[2..4], &colour[4..]].map(|part| format!("0x{part}, "));
            let line = format!("({small}, {dark}) => Color({}0xff)", parts.concat());
            assert!(code.contains(&line), "{line}");
        }
    }
}

/// The page sends the file and the part, and everyone gets the same small picture, also those who
/// come later. What the page gets is drawn again.
#[tokio::test(flavor = "multi_thread")]
async fn pictures_reach_everyone() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    let b = open(&dirs[1], &relays).await;
    let c = open(&dirs[2], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    let draw = |x| {
        let preview = picture::open(include_bytes!("../icons/icon.png")).unwrap();
        let part = view::part(&format!("{x},0,300")).unwrap();
        picture::make(&preview, part).unwrap()
    };
    view::set_my_picture(&b, Some(draw(0))).unwrap();
    a.with(|e| e.create_community()).unwrap();
    let invite = || a.with(|e| e.create_invite()).unwrap();
    b.join(&invite()).await.unwrap();
    let him = b.with(|e| e.me());
    let key = |n: &Node| {
        let people = home(n).unwrap().people;
        people.into_iter().find(|p| p.id == short(him))?.picture
    };
    until("his picture", || key(&a).is_some()).await;
    assert_eq!(key(&a), key(&b));
    let sent = a.with(|e| e.picture(him)).unwrap();
    assert_eq!(sent, Some(draw(0)));
    let shown = view::picture(&a, &short(him)).unwrap();
    assert!(!shown.is_empty() && Some(&shown) != sent.as_ref());
    for nobody in [&*short(a.with(|e| e.me())), "", "x"] {
        assert_eq!(view::picture(&a, nobody).unwrap(), b"");
    }

    let first = key(&a);
    view::set_my_picture(&b, Some(draw(200))).unwrap();
    until("the new one", || key(&a) != first).await;
    drop(b);
    c.join(&invite()).await.unwrap();
    until("his picture, from Ann", || key(&c).is_some()).await;
    assert_eq!(c.with(|e| e.picture(him)).unwrap(), Some(draw(200)));
}

#[test]
fn a_part_has_three_whole_numbers() {
    let part = view::part("1,20,300").unwrap();
    assert_eq!((part.x, part.y, part.side), (1, 20, 300));
    for bad in ["", "1,2", "1,2,3,4", "-1,2,3", "1.5,2,3", "a,b,c"] {
        assert_eq!(view::part(bad), None, "{bad}");
    }
}

/// Names go to whoever is there, and to those who come later. Nicknames go nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn names_reach_everyone_and_look_alikes_are_marked() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dirs = [(); 3].map(|()| TempDir::new().unwrap());
    let a = open(&dirs[0], &relays).await;
    let b = open(&dirs[1], &relays).await;
    let c = open(&dirs[2], &relays).await;
    until("an address", || a.with(|e| e.is_online())).await;
    view::set_my_name(&a, "Ann").unwrap();
    view::set_my_name(&b, "Sam").unwrap();
    a.with(|e| e.create_community()).unwrap();
    assert_eq!(home(&a).unwrap().my_name.as_deref(), Some("Ann"));
    let invite = || a.with(|e| e.create_invite()).unwrap();
    b.join(&invite()).await.unwrap();
    let [me_a, me_b, me_c] = [&a, &b, &c].map(|n| n.with(|e| e.me()));
    let seen = |n: &Node, who| {
        let people = home(n).unwrap().people;
        let found = people.into_iter().find(|p| p.id == short(who));
        found.map(|p| (p.name, p.unclear))
    };
    let is = |name: &str, unclear| Some((name.to_string(), unclear));
    until("both names", || {
        seen(&a, me_b) == is("Sam", false) && seen(&b, me_a) == is("Ann", false)
    })
    .await;
    // Later, while they are connected.
    view::set_my_name(&a, "Anna").unwrap();
    until("the new one", || seen(&b, me_a) == is("Anna", false)).await;
    b.send("hello").unwrap();
    until("it arrives", || texts(&a) == ["hello"]).await;
    let who = || notify::unread(&a).unwrap().last.unwrap().who;
    assert_eq!(who(), "Sam");
    b.stop().await;

    // He is away when someone comes who calls themselves the same in other letters.
    view::set_my_name(&c, "S\u{430}m").unwrap();
    c.join(&invite()).await.unwrap();
    until("the names", || {
        seen(&c, me_b) == is("Sam", true) && seen(&a, me_c) == is("S\u{430}m", true)
    })
    .await;
    assert_eq!(seen(&a, me_b), is("Sam", true));
    assert_eq!(who(), format!("Sam ({})", short(me_b)));
    assert!(chat(&a, None).unwrap().lines[0].unclear);
    for (id, name) in [(me_b, " Real Sam "), (me_c, "Other")] {
        view::set_nickname(&a, &short(id), name).unwrap();
    }
    assert_eq!(seen(&a, me_b), is("Real Sam", false));
    let person = home(&a).unwrap().people.into_iter().find(|p| p.nicknamed);
    assert!(person.unwrap().chosen.is_some());
    assert!(view::set_nickname(&a, &short(me_b), "a\u{202e}b").is_err());
    assert!(view::set_nickname(&a, "nobody", "x").is_err());
    view::set_nickname(&a, &short(me_b), "").unwrap();
    assert_eq!(
        seen(&a, me_b),
        is("Sam", false).map(|(name, _)| (name, true))
    );

    // Once he is out, his name can still be hidden from his messages.
    assert!(home(&a).unwrap().left.is_empty());
    a.with(|e| e.remove(me_b)).unwrap();
    let left = || {
        let left = home(&a).unwrap().left;
        let all = left.into_iter().map(|p| (p.id, p.name, p.nicknamed));
        all.collect::<Vec<_>>()
    };
    assert_eq!(left(), [(short(me_b), "Sam".to_string(), false)]);
    view::set_nickname(&a, &short(me_b), "Bob").unwrap();
    assert_eq!(left(), [(short(me_b), "Bob".to_string(), true)]);
    assert_eq!(chat(&a, None).unwrap().lines[0].name, "Bob");
    a.stop().await;
    c.stop().await;
}

/// A new PC takes over from the old one with the real network between them, and the old one stops.
#[tokio::test(flavor = "multi_thread")]
async fn someone_moves_to_another_pc() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let [at_a, at_b, new] = [(); 3].map(|()| TempDir::new().unwrap());
    let a = started(&at_a, &relays);
    a.enter(Asks::Choice, ONE).await.unwrap();
    a.with(|n| n.with(|e| e.create_community())).await.unwrap();
    on_relay(&a).await;
    let b = started(&at_b, &relays);
    b.enter(Asks::Choice, ONE).await.unwrap();
    on_relay(&b).await;
    let about = async |app: &crate::App| app.with(home).await.unwrap();
    assert!(about(&b).await.unused && !about(&a).await.unused);
    let invite = a.with(|n| n.with(|e| e.create_invite())).await.unwrap();
    if let crate::Stage::Open(node) = &*b.stage.read().await {
        node.join(&invite).await.unwrap();
    }
    a.with(|n| n.send("before")).await.unwrap();
    within("it arrives", async || all_texts(&b).await == ["before"]).await;

    // Nobody could let the owner in again.
    assert!(about(&a).await.needs_admin && !about(&b).await.needs_admin);
    let file = at_a.path().join("moved.tetherless");
    a.pick(file.clone());
    let why = a.save_backup("correct horse", true).await.unwrap_err();
    assert!(why.contains("Make someone an admin"), "{why}");
    assert!(!file.exists());

    assert!(
        b.save_backup("correct horse", false).await.is_err(),
        "none chosen"
    );
    let file = at_b.path().join("b.tetherless");
    assert_eq!(b.pick(file.clone()), "b.tetherless");
    assert!(b.save_backup("short", true).await.is_err());
    assert_eq!(about(&b).await.backed_up, None);
    b.save_backup("correct horse", true).await.unwrap();
    let now = about(&b).await;
    assert_eq!(now.stopped, Some(crate::view::Stopped::Moved));
    assert!(!now.can_write && !now.can_back_up && now.backed_up.is_some());
    assert!(b.with(|n| n.send("no")).await.is_err());
    // It is connected to nobody.
    let links = |n: &Node| Ok(n.connected().len());
    within("they part", async || a.with(links).await == Ok(0)).await;

    let c = started(&new, &relays);
    c.pick(file.clone());
    let why = c.check_backup("wrong horse").await.unwrap_err();
    assert!(why.contains("isn't the passphrase"), "{why}");
    c.check_backup("correct horse").await.unwrap();
    let wrong = Some((file.as_path(), "wrong horse"));
    assert!(c.enter_with(Asks::Choice, TWO, wrong).await.is_err());
    assert_eq!(asks(&c).await, Some(Asks::Choice), "nothing was made");
    let backup = Some((file.as_path(), "correct horse"));
    c.enter_with(Asks::Choice, TWO, backup).await.unwrap();
    assert_eq!(all_texts(&c).await, ["before"]);
    within("they are let in", async || about(&c).await.can_write).await;
    c.with(|n| n.send("from the new one")).await.unwrap();
    within("it arrives", async || all_texts(&a).await.len() == 2).await;
    let moves = about(&a).await.moves;
    assert_eq!(moves.len(), 1);
    let (id, number) = (moves[0].id.clone(), moves[0].number);
    a.with(|n| crate::view::saw_move(n, &id, number))
        .await
        .unwrap();
    assert!(about(&a).await.moves.is_empty());

    // The old one is used again, and only then hears that it was replaced.
    b.with(|n| n.with(|e| e.use_this_copy())).await.unwrap();
    let replaced = Some(crate::view::Stopped::Replaced);
    within("it stops", async || about(&b).await.stopped == replaced).await;
    quit(c).await;

    // They were removed, and put the backup back on yet another PC. An invite gets them in there too.
    a.with(|n| {
        n.with(|e| {
            let who = e.roster().unwrap().members().iter().find(|m| **m != e.me());
            let who = *who.unwrap();
            e.remove(who)
        })
    })
    .await
    .unwrap();
    let again = TempDir::new().unwrap();
    let d = started(&again, &relays);
    d.enter_with(Asks::Choice, TWO, backup).await.unwrap();
    on_relay(&d).await;
    let invite = a.with(|n| n.with(|e| e.create_invite())).await.unwrap();
    if let crate::Stage::Open(node) = &*d.stage.read().await {
        node.join(&invite).await.unwrap();
    }
    assert!(about(&d).await.can_write);
    for app in [a, b, d] {
        quit(app).await;
    }
}

async fn within(what: &str, done: impl AsyncFn() -> bool) {
    let started = Instant::now();
    while !done().await {
        assert!(started.elapsed() < Duration::from_secs(90), "never: {what}");
        sleep(Duration::from_millis(50)).await;
    }
}

/// They clicked through the first question, and only then saw that they can use a backup.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_profile_that_was_never_used_makes_way_for_a_backup() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let [at_a, at_b] = [(); 2].map(|()| TempDir::new().unwrap());
    let who = async |app: &crate::App| app.with(|n| Ok(n.with(|e| e.me()))).await.unwrap();
    let a = started(&at_a, &relays);
    a.enter(Asks::Choice, ONE).await.unwrap();
    a.with(|n| n.with(|e| e.create_community())).await.unwrap();
    let file = at_a.path().join("a.tetherless");
    a.pick(file.clone());
    a.save_backup("correct horse", false).await.unwrap();
    assert!(a.with(home).await.unwrap().backed_up.is_some());

    let b = started(&at_b, &relays);
    b.enter(Asks::Choice, ONE).await.unwrap();
    let before = who(&b).await;
    let damaged = at_b.path().join("damaged.tetherless");
    let mut bytes = std::fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&damaged, bytes).unwrap();
    // Whatever is wrong with the file, the profile here stays.
    for (file, passphrase) in [
        (&file, "wrong horse"),
        (&damaged, "correct horse"),
        (&at_b.path().join("gone"), "correct horse"),
    ] {
        b.pick(file.clone());
        assert!(b.check_backup(passphrase).await.is_err());
        let backup = Some((file.as_path(), passphrase));
        assert!(b.enter_with(Asks::Choice, TWO, backup).await.is_err());
        assert_eq!(who(&b).await, before);
    }
    b.pick(file.clone());
    b.check_backup("correct horse").await.unwrap();
    assert_eq!(who(&b).await, before, "checking changes nothing");
    let backup = Some((file.as_path(), "correct horse"));
    b.enter_with(Asks::Choice, TWO, backup).await.unwrap();
    assert_eq!(who(&b).await, who(&a).await);

    // Not in the place of a profile with a group.
    let why = b.check_backup("correct horse").await.unwrap_err();
    assert!(why.contains("was kept"), "{why}");
    let why = b.enter_with(Asks::Choice, TWO, backup).await.unwrap_err();
    assert!(why.contains("was kept"), "{why}");
    // Nobody can let an owner in who has no admin, so they are not told to wait for that.
    let problem = b.with(home).await.unwrap().problem.unwrap();
    assert!(problem.contains("your group has none"), "{problem}");
    for app in [a, b] {
        quit(app).await;
    }
}

#[test]
fn a_backup_gets_a_safe_name() {
    let name = crate::backup::file_name;
    assert_eq!(
        name("2027-01-02"),
        "Tetherless backup 2027-01-02.tetherless"
    );
    assert_eq!(name("..\\..\\x/1"), "Tetherless backup 1.tetherless");
}
