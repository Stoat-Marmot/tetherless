//! Where members can be reached after someone was removed, over real connections.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use iroh::{RelayMap, RelayUrl, test_utils::run_relay_server};
use tempfile::TempDir;
use tetherless_client::{Contact, Engine, Event, Marks, Node};
use tetherless_core::MemberId;
use tetherless_net::{Net, Relays, endpoint_id};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

const HOUR: u64 = 60 * 60;
/// An old address answers for five seconds after it is not needed.
const OLD_GONE: Duration = Duration::from_secs(7);

struct App {
    dir: TempDir,
    node: Option<Node>,
    me: MemberId,
}

impl App {
    async fn new(relays: &RelayMap) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Self {
            me: engine(&dir).me(),
            dir,
            node: None,
        };
        app.open(relays).await;
        app
    }

    async fn open(&mut self, relays: &RelayMap) {
        let relays = Relays::Test(relays.clone());
        let node = Node::start(engine(&self.dir), relays).await.unwrap();
        until("online", || node.with(|e| e.is_online())).await;
        self.node = Some(node);
    }

    async fn close(&mut self) {
        self.node.take().unwrap().stop().await;
    }

    fn with<T>(&self, work: impl FnOnce(&mut Engine) -> T) -> T {
        self.node.as_ref().unwrap().with(work)
    }

    fn address(&self) -> [u8; 32] {
        self.with(|e| e.address().unwrap().0)
    }

    fn is_with(&self, others: &[&App]) -> bool {
        let others: BTreeSet<_> = others.iter().map(|o| o.me).collect();
        self.node.as_ref().unwrap().connected() == others
    }

    /// Everything their app ever knew about where someone is.
    fn knows(&self, who: &App) -> Vec<Contact> {
        let all = self.with(|e| e.to_dial()).unwrap();
        let of = all.into_iter().find(|a| a[0].member == who.me);
        of.unwrap_or_default()
    }
}

fn engine(dir: &TempDir) -> Engine {
    let marks = Marks::Folder(dir.path().join("marks"));
    Engine::open_without_waiting(dir.path(), None, marks).unwrap()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
        sleep(Duration::from_millis(50)).await;
    }
}

/// The first is the owner. All are connected.
async fn group<const N: usize>(relays: &RelayMap) -> [App; N] {
    let mut all = vec![App::new(relays).await];
    all[0].with(|e| e.create_community()).unwrap();
    for _ in 1..N {
        let new = App::new(relays).await;
        let invite = all[0].with(|e| e.create_invite()).unwrap();
        new.node.as_ref().unwrap().join(&invite).await.unwrap();
        all.push(new);
    }
    for app in &all {
        let node = app.node.as_ref().unwrap();
        until("connected", || node.connected().len() == N - 1).await;
    }
    all.try_into().ok().unwrap()
}

/// Whether anyone is there. Being answered at all shows that they are online.
async fn answers(net: &Net, at: &Contact) -> bool {
    let connect = net.connect(&at.endpoint, &at.relay);
    timeout(Duration::from_secs(4), connect)
        .await
        .is_ok_and(|link| link.is_ok())
}

/// Dave's app is altered. It keeps every address it was ever given, and tries them all.
#[tokio::test(flavor = "multi_thread")]
async fn someone_removed_cannot_see_who_is_online() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let [mut alice, bob, mut dave] = group(&relays).await;
    let known = [dave.knows(&alice), dave.knows(&bob)].concat();
    assert!(known.len() >= 2);
    let mut events = dave.node.as_ref().unwrap().events();
    let net = Net::start([7; 32], Relays::Test(relays.clone()))
        .await
        .unwrap();
    for at in &known {
        assert!(answers(&net, at).await, "until he is removed");
    }

    // The old address still has its relay while the new one connects.
    let (alice_node, watching) = (alice.node.as_ref().unwrap(), AtomicBool::new(true));
    let watch = || {
        let mut always = true;
        while watching.load(Relaxed) {
            always &= alice_node.on_relay();
            std::thread::sleep(Duration::from_millis(1));
        }
        always
    };
    let had = alice.address();
    let always = tokio::task::block_in_place(|| {
        std::thread::scope(|scope| {
            let watch = scope.spawn(watch);
            alice.with(|e| e.remove(dave.me)).unwrap();
            let started = Instant::now();
            while alice.address() == had || started.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(20));
            }
            watching.store(false, Relaxed);
            watch.join().unwrap()
        })
    });
    assert!(always, "it said that there was no relay");
    until("he is told", || {
        std::iter::from_fn(|| events.try_recv().ok()).any(|e| e == Event::Removed)
    })
    .await;
    until("only each other", || {
        alice.is_with(&[&bob]) && bob.is_with(&[&alice])
    })
    .await;
    assert!(!alice.with(|e| e.is_to_be_told(dave.me)).unwrap());
    for at in &known {
        until_silent(&net, at).await;
    }
    assert_eq!(alice.knows(&bob)[0].endpoint, bob.address());
    assert_eq!(bob.knows(&alice)[0].endpoint, alice.address());
    let since = [dave.knows(&alice), dave.knows(&bob)].concat();
    assert_eq!(since, known, "he heard of no other");

    // Nor after they start again.
    alice.close().await;
    alice.open(&relays).await;
    until("found each other", || alice.is_with(&[&bob])).await;
    for at in &known {
        assert!(!answers(&net, at).await);
    }
    alice.node.as_ref().unwrap().send("private").unwrap();
    until("it arrives", || {
        let texts = bob.with(|e| e.messages()).unwrap();
        texts.iter().any(|m| m.text == "private")
    })
    .await;
    dave.close().await;
}

async fn until_silent(net: &Net, at: &Contact) {
    let started = Instant::now();
    while answers(net, at).await {
        assert!(started.elapsed() < Duration::from_secs(30), "still there");
        sleep(Duration::from_millis(500)).await;
    }
}

/// His app was closed. When it opens, nobody he knows of answers, so Alice's app has to find him. It
/// must not show him where she is now.
#[tokio::test(flavor = "multi_thread")]
async fn someone_removed_while_away_is_told_from_a_throwaway_address() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let [alice, bob, mut dave] = group(&relays).await;
    let secret = dave.with(|e| e.endpoint_secret()).unwrap();
    dave.close().await;
    let had = [alice.address(), bob.address()];
    alice.with(|e| e.remove(dave.me)).unwrap();
    until("they moved", || {
        alice.is_with(&[&bob]) && !had.contains(&alice.address()) && !had.contains(&bob.address())
    })
    .await;

    sleep(OLD_GONE).await;

    // First only what an altered app would see.
    let net = Net::start(secret, Relays::Test(relays.clone()))
        .await
        .unwrap();
    net.address(None).await;
    alice.with(|e| e.clock_offset = HOUR);
    let mut seen = BTreeSet::new();
    while seen.len() < 2 {
        let incoming = timeout(Duration::from_secs(30), net.accept()).await;
        let Ok(link) = incoming.expect("she calls").unwrap().finish().await else {
            continue;
        };
        // They may have been calling him already when he was removed.
        if !had.contains(&link.other_end()) {
            seen.insert(link.other_end());
        }
        drop(link);
        if seen.len() == 1 {
            alice.with(|e| e.clock_offset = 3 * HOUR);
        }
    }
    net.close().await;
    for app in [&alice, &bob] {
        assert!(!seen.contains(&app.address()));
    }
    assert!(alice.with(|e| e.is_to_be_told(dave.me)).unwrap());

    dave.open(&relays).await;
    sleep(Duration::from_secs(1)).await;
    assert!(!dave.with(|e| e.is_removed()), "nobody told him yet");
    alice.with(|e| e.clock_offset = 20 * HOUR);
    until("he is told", || dave.with(|e| e.is_removed())).await;
    until("she knows that", || {
        !alice.with(|e| e.is_to_be_told(dave.me)).unwrap()
    })
    .await;
    until("she hangs up", || alice.is_with(&[&bob])).await;
}

/// Nobody told him: Alice's app gave up. He still has everything, but all his addresses are dead.
#[tokio::test(flavor = "multi_thread")]
async fn someone_who_was_never_told_gets_back_with_a_new_invite() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let [alice, bob, mut dave] = group(&relays).await;
    // While all is well, it changes nothing.
    let tip = alice.with(|e| e.log_tip());
    let invite = alice.with(|e| e.create_invite()).unwrap();
    dave.node.as_ref().unwrap().join(&invite).await.unwrap();
    assert_eq!(alice.with(|e| e.log_tip()), tip);

    dave.close().await;
    alice.with(|e| e.remove(dave.me)).unwrap();
    alice.with(|e| e.was_told(dave.me)).unwrap();
    until("they moved", || {
        alice.is_with(&[&bob]) && bob.with(|e| e.old_endpoint_secret()).unwrap().is_none()
    })
    .await;
    sleep(OLD_GONE).await;
    dave.open(&relays).await;
    sleep(Duration::from_secs(3)).await;
    assert!(dave.is_with(&[]) && dave.with(|e| e.is_current()));

    let invite = alice.with(|e| e.create_invite()).unwrap();
    dave.node.as_ref().unwrap().join(&invite).await.unwrap();
    assert_ne!(alice.with(|e| e.log_tip()), tip);
    assert_eq!(alice.with(|e| e.log_tip()), dave.with(|e| e.log_tip()));
    until("all of them", || {
        alice.is_with(&[&bob, &dave]) && bob.is_with(&[&alice, &dave])
    })
    .await;
}

/// Alice and Carol were online without the others, and removed someone. So were Bob and Dave. Then
/// neither pair knows where the other is.
#[tokio::test(flavor = "multi_thread")]
async fn two_halves_that_both_moved_find_each_other() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let [mut alice, mut bob, mut carol, mut dave, mut eve, mut frank] = group(&relays).await;
    alice.with(|e| e.set_admins(vec![bob.me])).unwrap();
    until("Bob is an admin", || {
        bob.with(|e| e.create_invite()).is_ok()
            && [&carol, &dave]
                .iter()
                .all(|p| p.with(|e| e.log_tip()) == alice.with(|e| e.log_tip()))
    })
    .await;
    let had: Vec<_> = [&alice, &bob, &carol, &dave].map(App::address).into();
    let moved = |p: &App| {
        let old = p.with(|e| e.old_endpoint_secret()).unwrap();
        !had.contains(&p.address()) && old.is_none()
    };
    for app in [&mut bob, &mut dave, &mut eve, &mut frank] {
        app.close().await;
    }
    alice.with(|e| e.remove(eve.me)).unwrap();
    until("the first two moved", || moved(&alice) && moved(&carol)).await;
    alice.close().await;
    carol.close().await;
    bob.open(&relays).await;
    dave.open(&relays).await;
    until("Bob and Dave", || bob.is_with(&[&dave])).await;
    bob.with(|e| e.remove(frank.me)).unwrap();
    until("the others moved", || moved(&bob) && moved(&dave)).await;
    sleep(OLD_GONE).await;

    alice.open(&relays).await;
    carol.open(&relays).await;
    until("Alice and Carol", || alice.is_with(&[&carol])).await;
    sleep(Duration::from_secs(5)).await;
    assert!(
        alice.is_with(&[&carol]) && bob.is_with(&[&dave]),
        "two halves"
    );
    alice.with(|e| e.clock_offset = HOUR);
    until("all of them", || {
        [&alice, &bob, &carol, &dave].iter().all(|p| {
            p.node.as_ref().unwrap().connected().len() == 3
                && p.with(|e| e.is_current() && e.roster().unwrap().members().len() == 4)
        })
    })
    .await;
    let all = [&alice, &bob, &carol, &dave];
    until("each knows where the others are", || {
        all.iter().all(|p| {
            let others = all.iter().filter(|q| q.me != p.me);
            others.into_iter().all(|q| {
                let known = p.knows(q);
                known.first().is_some_and(|c| c.endpoint == q.address())
            })
        })
    })
    .await;
    let secret = alice.with(|e| e.endpoint_secret()).unwrap();
    assert_eq!(endpoint_id(&secret), alice.address());
}

/// Carol is away and has not heard of Bob's new address, so his app goes back to the old one now and then.
/// The PC that he moves to does that too.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_was_moved_does_not_stay_at_an_address_from_before() {
    let (relays, _url, _server) = run_relay_server().await.unwrap();
    let [alice, bob, mut carol, dave] = group(&relays).await;
    let old = dave.knows(&bob)[0].clone();
    carol.close().await;
    alice.with(|e| e.remove(dave.me)).unwrap();
    until("he moved", || bob.address() != old.endpoint).await;
    let net = Net::start([77; 32], Relays::Test(relays.clone()))
        .await
        .unwrap();
    net.address(None).await;
    until_silent(&net, &old).await;
    // Later than any time at which it can be due, also if it went back once before he moved.
    bob.with(|e| e.clock_offset = 3 * HOUR);
    let started = Instant::now();
    while !answers(&net, &old).await {
        assert!(started.elapsed() < Duration::from_secs(40), "never back");
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bob.backup");
    bob.with(|e| e.move_away(&file, "a long passphrase for this test"))
        .unwrap();
    until_silent(&net, &old).await;
}

/// A way to the relay on this port, where each new connection first waits for `slow` seconds.
async fn slow_relay(port: u16, slow: Arc<AtomicU64>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            let wait = Duration::from_secs(slow.load(Relaxed));
            tokio::spawn(async move {
                sleep(wait).await;
                if let Ok(mut to) = TcpStream::connect(("127.0.0.1", port)).await {
                    let _ = copy_bidirectional(&mut from, &mut to).await;
                }
            });
        }
    });
    here
}

/// Otherwise nobody could reach them meanwhile, and the window says that they are not connected.
#[tokio::test(flavor = "multi_thread")]
async fn the_old_address_answers_until_the_new_one_has_a_relay() {
    let (_relays, url, _server) = run_relay_server().await.unwrap();
    let slow = Arc::new(AtomicU64::new(0));
    let mut at = (*url).clone();
    let port = slow_relay(url.port().unwrap(), slow.clone()).await;
    at.set_port(Some(port)).unwrap();
    let [alice, bob, dave] = group(&RelayMap::from(RelayUrl::from(at))).await;
    let had = [&alice, &bob].map(App::address);
    // Longer than an old address waits for anything else.
    slow.store(9, Relaxed);
    alice.with(|e| e.remove(dave.me)).unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(16) {
        for app in [&alice, &bob] {
            let on = app.node.as_ref().unwrap().on_relay();
            assert!(on, "no relay after {:?}", started.elapsed());
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert!(had[0] != alice.address() && had[1] != bob.address());
}

/// The other PC answers at that address, and a relay can only send people to one of them.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_was_moved_gives_up_its_address_without_waiting_for_a_relay() {
    let (_relays, url, _server) = run_relay_server().await.unwrap();
    let slow = Arc::new(AtomicU64::new(0));
    let mut at = (*url).clone();
    let port = slow_relay(url.port().unwrap(), slow.clone()).await;
    at.set_port(Some(port)).unwrap();
    let [_alice, bob, _dave] = group(&RelayMap::from(RelayUrl::from(at))).await;
    slow.store(60, Relaxed);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bob.backup");
    bob.with(|e| e.move_away(&file, "a long passphrase for this test"))
        .unwrap();
    let started = Instant::now();
    while bob.node.as_ref().unwrap().on_relay() {
        assert!(started.elapsed() < Duration::from_secs(20));
        sleep(Duration::from_millis(50)).await;
    }
}
