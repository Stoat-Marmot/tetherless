//! Two apps that stay connected to each other, with nobody else to pass things on.

use std::time::{Duration, Instant};

use iroh::{RelayMap, test_utils::run_relay_server};
use tempfile::TempDir;
use tetherless_client::{Contact, Engine, Error, Event, Item, Marks, Node, node::APP_VERSION};
use tetherless_core::{Header, HeaderId, Rank};
use tetherless_crypto::{Identity, Side};
use tetherless_net::{Link, Net, Relays};
use tokio::time::{sleep, timeout};

async fn start(relays: &RelayMap) -> (TempDir, Node) {
    let dir = tempfile::tempdir().unwrap();
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_without_waiting(dir.path(), None, marks).unwrap();
    let node = Node::start(engine, Relays::Test(relays.clone()))
        .await
        .unwrap();
    until("online", || node.with(|e| e.is_online())).await;
    (dir, node)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(20), "never: {what}");
        sleep(Duration::from_millis(50)).await;
    }
}

fn texts(node: &Node) -> Vec<String> {
    let all = node.with(|e| e.messages()).unwrap();
    all.into_iter().map(|m| m.text).collect()
}

/// The first is the owner. All stay connected.
async fn group(relays: &RelayMap, size: usize) -> Vec<(TempDir, Node)> {
    let mut all = vec![start(relays).await];
    all[0].1.with(|e| e.create_community()).unwrap();
    for _ in 1..size {
        let new = start(relays).await;
        let invite = all[0].1.with(|e| e.create_invite()).unwrap();
        new.1.join(&invite).await.unwrap();
        all.push(new);
    }
    for (_, node) in &all {
        until("connected", || node.connected().len() == size - 1).await;
    }
    // Lets the first exchange of lists finish.
    sleep(Duration::from_secs(4)).await;
    all
}

async fn asks_and_is_answered(size: usize) {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let all = group(&relays, size).await;
    let (owner, friend) = (&all[0].1, &all[1].1);
    owner.send("missed").unwrap();
    until("arrives", || texts(friend) == ["missed"]).await;
    // As if the friend could not read it, and is about to ask for it.
    let db = tetherless_store::open(all[1].0.path(), None).unwrap();
    db.execute_batch(
        "UPDATE posts SET state = 2, author = NULL
             WHERE author = (SELECT author FROM messages) AND seq = (SELECT max(seq) FROM posts);
         DELETE FROM messages;",
    )
    .unwrap();
    until("asks and gets an answer", || texts(friend) == ["missed"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_is_answered_over_the_only_connection() {
    asks_and_is_answered(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_is_answered_with_a_third_person() {
    asks_and_is_answered(3).await;
}

/// How to reach someone, as they would put it in an invite.
fn contact(node: &Node) -> Contact {
    let invite = node.with(|e| e.create_invite()).unwrap();
    Contact {
        member: invite.inviter,
        endpoint: invite.relay_only_endpoint,
        relay: invite.relay_url,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_can_answer_in_place_of_someone_else() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 3).await;
    let ids: Vec<_> = all.iter().map(|(_, n)| n.with(|e| e.me())).collect();
    all[0].1.with(|e| e.set_admins(vec![ids[2]])).unwrap();
    until("Carol is an admin", || {
        all[2].1.with(|e| e.create_invite()).is_ok()
    })
    .await;

    // Bob leaves, and his address now leads Alice to Carol.
    let wrong = Contact {
        member: ids[1],
        ..contact(&all[2].1)
    };
    let (_dir, bob) = all.remove(1);
    let alice = &all[0].1;
    alice.with(|e| e.save_contact(&wrong)).unwrap();
    bob.stop().await;
    until("Bob is gone", || !alice.connected().contains(&ids[1])).await;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) {
        assert_eq!(alice.connected(), [ids[2]].into(), "that was Carol");
        sleep(Duration::from_millis(5)).await;
    }
}

/// Says hello as an app would. The first number means `Hello`.
async fn say_hello(net: &Net, to: &Contact, me: &Identity, community: HeaderId) -> Link {
    let mut link = net.connect(&to.endpoint, &to.relay).await.unwrap();
    let proof = me.prove_connection(Side::Dialler, &link.channel).unwrap();
    // The last part is what a newer app might say about itself. It is version 7, and something we
    // do not know.
    let about = vec![(0u8, vec![7u8, 0, 0, 0]), (200, vec![1, 2, 3])];
    let hello = (0u8, community, proof, None::<[u8; 32]>, about);
    let hello = postcard::to_allocvec(&hello).unwrap();
    link.writer.write(&hello).await.unwrap();
    link
}

/// Whether anything comes back.
async fn greet(net: &Net, to: &Contact, me: &Identity, community: HeaderId) -> bool {
    let mut link = say_hello(net, to, me, community).await;
    timeout(Duration::from_secs(10), link.reader.read(32 * 1024))
        .await
        .expect("answers or hangs up")
        .is_ok()
}

/// The answer proves who we are, so nobody else may have it. Not even a member who asks about some
/// other group.
#[tokio::test(flavor = "multi_thread")]
async fn only_members_who_name_the_group_are_answered() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let all = group(&relays, 2).await;
    let owner = &all[0].1;
    let to = contact(owner);
    let community = owner.with(|e| e.community()).unwrap();
    let net = Net::start([7; 32], Relays::Test(relays)).await.unwrap();
    let friend = all[1].1.with(|e| e.identity().to_secret_bytes());
    let friend = Identity::from_secret_bytes(&friend).unwrap();
    let stranger = Identity::generate().unwrap();
    assert!(!greet(&net, &to, &stranger, community).await, "a stranger");
    let other = HeaderId([1; 32]);
    assert!(!greet(&net, &to, &friend, other).await, "another group");
    assert!(greet(&net, &to, &friend, community).await, "a member");
}

/// Calling again would replace a working connection over and over.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_is_called_again_while_connected() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let all = group(&relays, 2).await;
    let owner = &all[0].1;
    let (mut before, mut replaced) = (0, 0);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(4) {
        let stats = owner.stats();
        let quality = stats.connections.values().next().expect("connected");
        // A new connection counts its packets from the start again.
        if let Some(q) = quality {
            replaced += u32::from(q.sent < before);
            before = q.sent;
        }
        sleep(Duration::from_millis(20)).await;
    }
    // Once is possible, if both called at the same moment and one of those has just ended.
    assert!(replaced <= 1, "replaced {replaced} times");
}

/// Compares sending a message and waiting for the announcement with sending one and asking the app.
/// The clean-up each second would announce it too, but far later.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaching_someone_is_announced_at_once() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let all = group(&relays, 2).await;
    let owner = &all[0].1;
    let (mut announced, mut asked) = (Vec::new(), Vec::new());
    for _ in 0..9 {
        // Lets out what is left of the round before, so it is not taken for this one.
        owner.with(|_| ());
        let mut events = owner.events();
        let started = Instant::now();
        owner.send("hello").unwrap();
        while timeout(Duration::from_secs(20), events.recv())
            .await
            .expect("announced")
            .unwrap()
            != Event::StatusChanged
        {}
        announced.push(started.elapsed());

        let started = Instant::now();
        owner.send("hello").unwrap();
        // Unlike `with`, asking for these does not send out anything new.
        until("arrives", || owner.stats().messages.waiting == 0).await;
        asked.push(started.elapsed());
        // So that they do not all start at the same point in the second.
        sleep(Duration::from_millis(130)).await;
    }
    announced.sort();
    asked.sort();
    assert!(announced[4] < 3 * asked[4], "{announced:?} {asked:?}");
}

/// The event comes only once, so whoever missed it would never know why something is not shown.
#[tokio::test(flavor = "multi_thread")]
async fn it_says_at_every_start_that_an_update_is_needed() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (dir, node) = start(&relays).await;
    node.with(|e| e.create_community()).unwrap();
    let said = async || {
        let mut output = std::io::Cursor::new(Vec::new());
        tetherless_cli::run(&node, &b"/quit\n"[..], &mut output)
            .await
            .unwrap();
        String::from_utf8(output.into_inner()).unwrap()
    };
    assert!(!said().await.contains("newer version"));
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute(
        "INSERT INTO posts (id, step, received, state, author, newer)
         VALUES (randomblob(32), randomblob(32), 0, 1, ?1, x'02')",
        [node.with(|e| e.me()).0],
    )
    .unwrap();
    for _ in 0..2 {
        let said = said().await;
        assert_eq!(said.matches("sent something").count(), 1, "{said}");
    }
    node.stop().await;
}

/// The two need different advice: get another invite, or ask them to open the app.
#[tokio::test(flavor = "multi_thread")]
async fn someone_who_cannot_join_is_told_why() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_bob_dir, bob) = all.pop().unwrap();
    let (_dir, alice) = all.pop().unwrap();
    let (_eve_dir, eve) = start(&relays).await;

    let cancelled = alice.with(|e| e.create_invite()).unwrap();
    let mark = cancelled.secret.fingerprint();
    alice.with(|e| e.cancel_invite(&mark)).unwrap();
    let answer = eve.join(&cancelled).await;
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");

    // Someone she knows gets further before the invite is looked at.
    let id = bob.with(|e| e.me());
    alice.with(|e| e.remove(id)).unwrap();
    until("Bob knows", || bob.with(|e| !e.is_member(id))).await;
    let answer = bob.join(&cancelled).await;
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");

    let good = alice.with(|e| e.create_invite()).unwrap();
    alice.stop().await;
    let answer = eve.join(&good).await;
    assert!(matches!(answer, Err(Error::NoAnswer)), "{answer:?}");
}

/// Alice's app let Bob in, but the connection ended before his app knew. His invite is used up, and
/// she would refuse him another one, since he is already a member.
#[tokio::test(flavor = "multi_thread")]
async fn joining_can_be_finished_after_the_connection_ended() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let (_a_dir, alice) = start(&relays).await;
    let (_b_dir, bob) = start(&relays).await;
    alice.with(|e| e.create_community()).unwrap();
    let invite = alice.with(|e| e.create_invite()).unwrap();
    let package = bob.with(|e| e.start_join(&invite)).unwrap();
    let id = bob.with(|e| e.me());
    let asked = alice.with(|e| e.check_join(id, &invite.secret, &package));
    alice.with(|e| e.admit(vec![asked.unwrap()])).unwrap();
    assert!(alice.with(|e| e.is_member(id)) && !bob.with(|e| e.is_current()));

    bob.join(&invite).await.unwrap();
    alice.send("hello").unwrap();
    until("it arrives", || texts(&bob) == ["hello"]).await;
}

/// The same, but he finishes with a new invite. Then nobody else may use that one.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_that_finished_a_join_is_used_up() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let (a_dir, alice) = start(&relays).await;
    let (_b_dir, bob) = start(&relays).await;
    let (_e_dir, eve) = start(&relays).await;
    alice.with(|e| e.create_community()).unwrap();
    let first = alice.with(|e| e.create_invite()).unwrap();
    let package = bob.with(|e| e.start_join(&first)).unwrap();
    let id = bob.with(|e| e.me());
    let asked = alice.with(|e| e.check_join(id, &first.secret, &package));
    alice.with(|e| e.admit(vec![asked.unwrap()])).unwrap();

    let second = alice.with(|e| e.create_invite()).unwrap();
    // While that cannot be saved, he has to wait.
    let db = tetherless_store::open(a_dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let answer = bob.join(&second).await;
    assert!(matches!(answer, Err(Error::NotAdmitted)), "{answer:?}");
    db.execute_batch("DROP TRIGGER full;").unwrap();
    bob.join(&second).await.unwrap();
    assert!(alice.with(|e| e.unused_invites()).unwrap().is_empty());
    let answer = eve.join(&second).await;
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");
}

/// Alice's app has just started and Bob's is closed, so it waits before letting Eve in. She does not.
#[tokio::test(flavor = "multi_thread")]
async fn someone_who_stopped_joining_is_not_let_in() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    all.pop().unwrap().1.stop().await;
    let (dir, alice) = all.pop().unwrap();
    let invite = alice.with(|e| e.create_invite()).unwrap();
    let other = alice.with(|e| e.create_invite()).unwrap();
    alice.stop().await;
    let (_e_dir, eve) = start(&relays).await;
    let (_f_dir, frank) = start(&relays).await;
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_with(dir.path(), None, marks).unwrap();
    let alice = Node::start(engine, Relays::Test(relays)).await.unwrap();
    let id = eve.with(|e| e.me());
    let asked = async {
        until("Eve asks", || alice.connected().contains(&id)).await;
        sleep(Duration::from_secs(1)).await;
    };
    tokio::select! {
        done = eve.join(&invite) => panic!("she did not stop: {done:?}"),
        () = asked => {}
    }
    // Once Frank is in, the wait is over.
    frank.join(&other).await.unwrap();
    assert!(!alice.with(|e| e.is_member(id)));
    assert_eq!(alice.with(|e| e.unused_invites()).unwrap().len(), 1);
}

/// Alice's app answers, so nobody should be told that it is not open.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_cannot_let_anyone_in_says_so() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_b_dir, bob) = all.pop().unwrap();
    let (a_dir, alice) = all.pop().unwrap();
    let (_e_dir, eve) = start(&relays).await;

    let id = bob.with(|e| e.me());
    alice.with(|e| e.set_admins(vec![id])).unwrap();
    let mut invite = None;
    until("Bob is an admin", || {
        invite = bob.with(|e| e.create_invite()).ok();
        invite.is_some()
    })
    .await;
    alice.with(|e| e.set_admins(vec![])).unwrap();
    until("Bob is not", || {
        bob.with(|e| e.is_current() && e.my_rank() == Rank::NONE)
    })
    .await;
    let answer = eve.join(&invite.unwrap()).await;
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");

    // As if the disk were full.
    let invite = alice.with(|e| e.create_invite()).unwrap();
    let db = tetherless_store::open(a_dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON steps BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .unwrap();
    let answer = eve.join(&invite).await;
    assert!(matches!(answer, Err(Error::NotAdmitted)), "{answer:?}");
    db.execute_batch("DROP TRIGGER full;").unwrap();
    eve.join(&invite).await.unwrap();
}

/// They may need to make new ones, whoever removed someone.
#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_says_once_that_invites_were_cancelled() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let (_dir, alice) = start(&relays).await;
    let (_b_dir, bob) = start(&relays).await;
    alice.with(|e| e.create_community()).unwrap();
    let invite = alice.with(|e| e.create_invite()).unwrap();
    bob.join(&invite).await.unwrap();
    alice.with(|e| e.create_invite()).unwrap();
    let id = bob.with(|e| e.me());
    alice.with(|e| e.remove(id)).unwrap();
    for times in [1, 0] {
        let mut output = std::io::Cursor::new(Vec::new());
        tetherless_cli::run(&alice, &b"/quit\n"[..], &mut output)
            .await
            .unwrap();
        let said = String::from_utf8(output.into_inner()).unwrap();
        assert_eq!(said.matches("invites were cancelled (1)").count(), times);
    }
}

/// Alice removes Dave while Carol's app is closed. He gave Carol's invite to someone, who uses it as
/// soon as she is back, and before Alice's app can tell her.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_was_closed_hears_of_a_removal_before_letting_anyone_in() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 3).await;
    let (_d_dir, dave) = all.pop().unwrap();
    let (c_dir, carol) = all.pop().unwrap();
    let (a_dir, alice) = all.pop().unwrap();
    let ids = [&carol, &dave].map(|n| n.with(|e| e.me()));
    alice.with(|e| e.set_admins(vec![ids[0]])).unwrap();
    until("Carol is an admin", || {
        carol.with(|e| e.create_invite()).is_ok()
    })
    .await;
    let invite = carol.with(|e| e.create_invite()).unwrap();
    carol.stop().await;
    alice.with(|e| e.remove(ids[1])).unwrap();
    alice.stop().await;

    let (_e_dir, eve) = start(&relays).await;
    let open = async |dir: &TempDir| {
        let marks = Marks::Folder(dir.path().join("marks"));
        let engine = Engine::open_with(dir.path(), None, marks).unwrap();
        Node::start(engine, Relays::Test(relays.clone()))
            .await
            .unwrap()
    };
    let carol = open(&c_dir).await;
    let (answer, _alice) = tokio::join!(eve.join(&invite), async {
        sleep(Duration::from_secs(2)).await;
        open(&a_dir).await
    });
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");
    assert_eq!(carol.with(|e| e.roster().unwrap().members().len()), 2);
}

/// Hanging up would cut an older app off from everything that it does understand.
#[tokio::test(flavor = "multi_thread")]
async fn what_only_a_newer_app_sends_does_not_end_the_connection() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_b_dir, bob) = all.pop().unwrap();
    let (_a_dir, alice) = all.pop().unwrap();
    let id = bob.with(|e| e.me());
    assert_eq!(alice.versions(), [(id, APP_VERSION)].into());
    let to = contact(&alice);
    let community = alice.with(|e| e.community()).unwrap();
    let step = alice.with(|e| e.log_tip()).unwrap();
    let secret = bob.with(|e| e.identity().to_secret_bytes());
    let me = Identity::from_secret_bytes(&secret).unwrap();
    bob.stop().await;
    let net = Net::start([7; 32], Relays::Test(relays)).await.unwrap();

    let large = postcard::to_allocvec(&(6u8, 1u8, step, vec![7u8; 40_000])).unwrap();
    for (what, frame, stays) in [
        ("a new kind of frame", vec![100, 1, 2], true),
        ("a new kind of item", vec![6, 100, 9], true),
        ("a message that is too large", large, true),
        ("an empty frame", vec![], false),
        ("a damaged frame", vec![7, 1], false),
    ] {
        let mut link = say_hello(&net, &to, &me, community).await;
        link.reader.read(32 * 1024).await.unwrap();
        until("it says its version", || {
            alice.versions().get(&id) == Some(&7)
        })
        .await;
        link.writer.write(&frame).await.unwrap();
        let ended = timeout(Duration::from_secs(4), async {
            while link.reader.read(8 << 20).await.is_ok() {}
        });
        assert_eq!(ended.await.is_err(), stays, "{what}");
    }
}

/// Bob's app is older than Alice's, and she changed the group while they were connected. Eve has an
/// old app too, and an invite to that group.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_a_newer_app_reaches_friends_and_newcomers() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_b_dir, bob) = all.pop().unwrap();
    let (_a_dir, alice) = all.pop().unwrap();
    let invite = alice.with(|e| e.create_invite()).unwrap();
    let id = alice.with(|e| e.me());
    // Her app is as old as the others in this test, so she has to be told too.
    alice.with(|e| {
        let step = Header::child(e.log_tip().unwrap(), id, Vec::new(), [7; 32]).newer();
        let signed = e.identity().sign_header(step).unwrap().encode();
        let payload = None;
        e.receive(Item::Step { signed, payload }).unwrap();
    });
    until("Bob hears of it", || {
        bob.with(|e| e.cannot_follow()) == Some(id)
    })
    .await;
    let refused = bob.send("hello").unwrap_err();
    assert!(matches!(refused, Error::NeedsUpdate), "{refused}");
    sleep(Duration::from_secs(2)).await;
    assert_eq!(alice.connected().len(), 1, "still connected");

    let (_e_dir, eve) = start(&relays).await;
    let answer = eve.join(&invite).await;
    assert!(matches!(answer, Err(Error::NeedsUpdate)), "{answer:?}");
    assert_eq!(alice.with(|e| e.unused_invites()).unwrap().len(), 1);
}

/// Bob's app has an update that connects in another way.
#[tokio::test(flavor = "multi_thread")]
async fn a_friend_with_another_version_does_not_just_look_offline() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (dir, bob) = all.pop().unwrap();
    let alice = &all[0].1;
    let (id, secret) = bob.with(|e| (e.me(), e.endpoint_secret().unwrap()));
    assert!(alice.cannot_connect().is_empty());
    let mut events = alice.events();
    bob.stop().await;
    let newer = Net::start_other_version(secret, Relays::Test(relays.clone()));
    let newer = newer.await.unwrap();
    let answers = newer.clone();
    let answering = tokio::spawn(async move {
        while let Some(call) = answers.accept().await {
            let _ = call.finish().await;
        }
    });
    until("says so", || alice.cannot_connect() == [id].into()).await;
    let said = std::iter::from_fn(|| events.try_recv().ok());
    assert_eq!(said.filter(|e| *e == Event::CannotConnect(id)).count(), 1);

    // An invite from them says it too.
    let (_new_dir, new) = start(&relays).await;
    let mut invite = alice.with(|e| e.create_invite()).unwrap();
    invite.relay_only_endpoint = newer.id();
    assert!(matches!(new.join(&invite).await, Err(Error::OtherVersion)));

    // Once both have the same version, it is over.
    answering.abort();
    newer.close().await;
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_without_waiting(dir.path(), None, marks).unwrap();
    let _bob = Node::start(engine, Relays::Test(relays)).await.unwrap();
    until("connected again", || alice.connected().len() == 1).await;
    assert!(alice.cannot_connect().is_empty());
}

/// Nobody else ever had the keys from then, so it has to be encrypted again once someone is there.
#[tokio::test(flavor = "multi_thread")]
async fn what_someone_wrote_alone_reaches_the_first_who_joins() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let (_dir, owner) = start(&relays).await;
    owner.with(|e| e.create_community()).unwrap();
    owner.send("anyone here?").unwrap();
    let (_friend_dir, friend) = start(&relays).await;
    let invite = owner.with(|e| e.create_invite()).unwrap();
    friend.join(&invite).await.unwrap();
    until("it arrives", || texts(&friend) == ["anyone here?"]).await;
    until("confirmed", || owner.stats().messages.waiting == 0).await;
    sleep(Duration::from_secs(6)).await;
    assert_eq!(texts(&friend).len(), 1);
    assert!(owner.with(|e| e.messages()).unwrap()[0].held);
}

/// That is how friends know that someone was there, without being online at the same time.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_stays_open_says_each_week_that_it_is_there() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let all = group(&relays, 2).await;
    let id = all[1].1.with(|e| e.me());
    let before = all[0].1.with(|e| e.address_dates()).unwrap()[&id];
    let eight_days = 8 * 24 * 60 * 60;
    let (mut dirs, mut later) = (Vec::new(), Vec::new());
    for (dir, node) in all {
        node.stop().await;
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut engine = Engine::open_without_waiting(dir.path(), None, marks).unwrap();
        engine.clock_offset = eight_days;
        let node = Node::start(engine, Relays::Test(relays.clone()));
        later.push(node.await.unwrap());
        dirs.push(dir);
    }
    until("a later date arrives", || {
        later[0].with(|e| e.address_dates()).unwrap()[&id] >= before + eight_days
    })
    .await;
}

async fn reopen(relays: &RelayMap, dir: &TempDir) -> Node {
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_without_waiting(dir.path(), None, marks).unwrap();
    let relays = Relays::Test(relays.clone());
    Node::start(engine, relays).await.unwrap()
}

fn sent(node: &Node) -> u64 {
    let all = node.stats().connections;
    all.values().flatten().map(|q| q.sent).sum()
}

/// Dave leaves, which Carol hears, and changes his mind while only she is there. She is no admin, so all
/// she can do is pass on that he stays. The two must not go on telling each other for ever either.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_changed_their_mind_is_heard_by_those_who_know_they_left() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 3).await;
    let (d_dir, dave) = all.pop().unwrap();
    let (_c_dir, carol) = all.pop().unwrap();
    let (a_dir, alice) = all.pop().unwrap();
    let id = dave.with(|e| e.me());
    alice.stop().await;
    dave.with(|e| e.leave(true)).unwrap();
    until("Carol knows", || carol.with(|e| e.is_leaving(id))).await;
    until("he knows that", || {
        dave.with(|e| e.parting().unwrap().unwrap().told)
    })
    .await;
    dave.stop().await;
    let marks = Marks::Folder(d_dir.path().join("marks"));
    let mut engine = Engine::open_without_waiting(d_dir.path(), None, marks).unwrap();
    engine.come_back().unwrap();
    drop(engine);
    let dave = reopen(&relays, &d_dir).await;
    until("she has his request", || {
        carol.with(|e| !e.rejoin_requests().is_empty())
    })
    .await;
    sleep(Duration::from_secs(3)).await;
    let before = sent(&carol);
    sleep(Duration::from_secs(5)).await;
    let more = sent(&carol) - before;
    assert!(more < 100, "{more} packets for nothing");
    dave.stop().await;
    let alice = reopen(&relays, &a_dir).await;
    until("the owner hears both", || {
        alice
            .with(|e| !e.rejoin_requests().is_empty() || e.log_tip() != carol.with(|c| c.log_tip()))
    })
    .await;
    sleep(Duration::from_secs(5)).await;
    assert!(alice.with(|e| e.is_member(id)));
}

/// Nobody else can use one that was cancelled, and for someone who left it is no different. They have
/// still left after trying.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_invite_does_not_undo_leaving() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_d_dir, dave) = all.pop().unwrap();
    let (_a_dir, alice) = all.pop().unwrap();
    let id = dave.with(|e| e.me());
    let invite = alice.with(|e| e.create_invite()).unwrap();
    let mark = invite.secret.fingerprint();
    alice.with(|e| e.cancel_invite(&mark)).unwrap();
    dave.with(|e| e.leave(true)).unwrap();
    let answer = dave.join(&invite).await;
    assert!(matches!(answer, Err(Error::Refused)), "{answer:?}");
    assert!(dave.with(|e| e.has_left()));
    until("out", || !alice.with(|e| e.is_member(id))).await;
    assert!(dave.with(|e| e.has_left()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invite_answered_by_someone_else_does_not_undo_leaving() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 2).await;
    let (_d_dir, dave) = all.pop().unwrap();
    let (_a_dir, alice) = all.pop().unwrap();
    let mut invite = alice.with(|e| e.create_invite()).unwrap();
    alice.stop().await;
    let (_o_dir, other) = start(&relays).await;
    other.with(|e| e.create_community()).unwrap();
    invite.relay_only_endpoint = contact(&other).endpoint;
    dave.with(|e| e.leave(true)).unwrap();
    assert!(dave.join(&invite).await.is_err());
    assert!(dave.with(|e| e.has_left()));
}

/// Dave deleted the chat, so the rest goes as soon as he is out. Alice's app has to hear first that he
/// knows, or it would go on calling him for days.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_left_and_deleted_the_chat_need_not_be_told_again() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let mut all = group(&relays, 3).await;
    let (_a_dir, alice) = all.remove(0);
    for (_, node) in &all {
        let id = node.with(|e| e.me());
        node.with(|e| e.leave(false)).unwrap();
        until("out", || !alice.with(|e| e.is_member(id))).await;
        until("everything is deleted", || {
            node.with(|e| e.community().is_none())
        })
        .await;
        assert!(!alice.with(|e| e.is_to_be_told(id)).unwrap());
    }
}

/// The inviter is a friend who is connected already, and takes a moment to answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_invite_from_a_friend_who_is_connected_does_not_undo_leaving() {
    for wait in [0, 400] {
        let (relays, _url, _server) = run_relay_server().await.unwrap();
        let mut all = group(&relays, 3).await;
        let (_d_dir, dave) = all.pop().unwrap();
        let (_c_dir, carol) = all.pop().unwrap();
        let (_a_dir, alice) = all.pop().unwrap();
        let carol = std::sync::Arc::new(carol);
        let id = dave.with(|e| e.me());
        // Carol may invite, but only the owner can take out an admin.
        let (c, d) = (carol.with(|e| e.me()), id);
        alice.with(|e| e.set_admins(vec![d, c])).unwrap();
        until("admins", || {
            carol.with(|e| e.my_rank()) != tetherless_core::Rank::NONE
                && dave.with(|e| e.my_rank()) != tetherless_core::Rank::NONE
        })
        .await;
        let invite = carol.with(|e| e.create_invite()).unwrap();
        let mark = invite.secret.fingerprint();
        carol.with(|e| e.cancel_invite(&mark)).unwrap();
        alice.stop().await;
        dave.with(|e| e.leave(true)).unwrap();
        until("Carol knows", || carol.with(|e| e.is_leaving(id))).await;
        let busy = carol.clone();
        let slow = std::thread::spawn(move || {
            busy.with(|_| std::thread::sleep(Duration::from_millis(wait)))
        });
        sleep(Duration::from_millis(20)).await;
        let answer = dave.join(&invite).await;
        slow.join().unwrap();
        assert!(matches!(answer, Err(Error::Refused)), "{wait}: {answer:?}");
        assert!(dave.with(|e| e.has_left()), "wait {wait}");
    }
}
