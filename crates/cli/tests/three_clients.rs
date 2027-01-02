//! The M1 finish line, driven by typed commands over a real local relay.

use std::time::{Duration, Instant};

use iroh::{RelayMap, RelayUrl, test_utils::run_relay_server};
use tempfile::TempDir;
use tetherless_client::{Engine, Item, Marks, Node};
use tetherless_core::header::Header;
use tetherless_net::Relays;
use tokio::{
    io::{
        AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
        duplex, split,
    },
    task::JoinHandle,
    time::{sleep, timeout},
};

const WAIT: Duration = Duration::from_secs(60);

/// A client that keeps its folder when stopped, like a real one.
struct Client {
    dir: TempDir,
    relays: RelayMap,
    running: Option<Running>,
}

struct Running {
    task: JoinHandle<()>,
    keys: WriteHalf<DuplexStream>,
    screen: Lines<BufReader<ReadHalf<DuplexStream>>>,
}

impl Client {
    async fn new(relays: &RelayMap) -> (Self, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut client = Self {
            dir,
            relays: relays.clone(),
            running: None,
        };
        let id = client.start().await;
        (client, id)
    }

    /// Waits for a relay, and returns our short ID.
    async fn start(&mut self) -> String {
        let id = self.open().await;
        self.see("Connected to a relay.").await;
        id
    }

    /// Does not wait for a relay, since missed messages can arrive before ours is ready.
    /// Returns our short ID from the greeting.
    async fn open(&mut self) -> String {
        // All of them share one disk here, which real people do not. If each waited for it, ten who join
        // at once could take longer than a join may.
        let engine = Engine::open_without_waiting(
            self.dir.path(),
            None,
            Marks::Folder(self.dir.path().join("marks")),
        )
        .unwrap();
        let node = Node::start(engine, Relays::Test(self.relays.clone()))
            .await
            .unwrap();
        let (ours, theirs) = duplex(1 << 20);
        let task = tokio::spawn(async move {
            let (input, output) = split(theirs);
            tetherless_cli::run(&node, BufReader::new(input), output)
                .await
                .unwrap();
            node.stop().await;
        });
        let (screen, keys) = split(ours);
        let screen = BufReader::new(screen).lines();
        self.running = Some(Running { task, keys, screen });
        let greeting = self.see("You are ").await;
        greeting["You are ".len()..][..16].to_string()
    }

    async fn stop(&mut self) {
        self.type_in("/quit").await;
        self.running.take().unwrap().task.await.unwrap();
    }

    async fn type_in(&mut self, text: &str) {
        let keys = &mut self.running.as_mut().unwrap().keys;
        keys.write_all(format!("{text}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Reads the screen until a line contains `text`.
    async fn see(&mut self, text: &str) -> String {
        let screen = &mut self.running.as_mut().unwrap().screen;
        timeout(WAIT, async {
            loop {
                let line = screen
                    .next_line()
                    .await
                    .unwrap()
                    .expect("client is running");
                if line.contains(text) {
                    return line;
                }
                assert!(!line.starts_with("Error"), "{line}");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never saw {text:?}"))
    }

    /// Repeats a command until its answer satisfies `done`.
    async fn until(&mut self, command: &str, done: impl Fn(&str) -> bool) -> String {
        let started = Instant::now();
        loop {
            let answer = self.ask(command).await;
            if done(&answer) {
                return answer;
            }
            assert!(started.elapsed() < WAIT, "{command} still says:\n{answer}");
            sleep(Duration::from_millis(200)).await;
        }
    }

    /// Everything printed by one command. An unknown command marks where it ends.
    async fn ask(&mut self, command: &str) -> String {
        self.type_in(command).await;
        self.type_in("/end").await;
        let screen = &mut self.running.as_mut().unwrap().screen;
        let mut all = String::new();
        loop {
            let line = timeout(WAIT, screen.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if line.starts_with("Unknown command") {
                return all;
            }
            all += &line;
            all.push('\n');
        }
    }
}

async fn invite(from: &mut Client, to: &mut Client) {
    from.type_in("/invite").await;
    let text = from.see("tetherless0:").await;
    to.type_in(&format!("/join {text}")).await;
    to.see("You are in the group").await;
}

fn online(answer: &str, count: usize) -> bool {
    answer.matches(", connected").count() == count
}

/// With every relay down, people can still read and write. Nothing here may wait for one.
#[tokio::test(flavor = "multi_thread")]
async fn opens_without_a_relay() {
    let nowhere: RelayUrl = "https://127.0.0.1:1".parse().unwrap();
    let mut client = Client {
        dir: tempfile::tempdir().unwrap(),
        relays: RelayMap::from(nowhere),
        running: None,
    };
    let work = async {
        client.open().await;
        client.type_in("/create").await;
        client.see("You are the owner").await;
        client.type_in("written offline").await;
        client.stop().await;
        client.open().await;
        client
            .until("/history", |h| h.contains("written offline (waiting"))
            .await;
        let answer = client.ask("/invite").await;
        assert!(answer.contains("not connected to a relay yet"), "{answer}");
    };
    timeout(Duration::from_secs(15), work).await.unwrap();
}

/// Someone restores an old copy of their profile folder. The app notices, and repairs itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_old_copy_is_added_back() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let ((mut a, _), (mut b, _)) = tokio::join!(Client::new(&map), Client::new(&map));
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    b.type_in("before the copy").await;
    a.see("before the copy").await;
    b.stop().await;
    let saved = ["profile.db", "profile.key"]
        .map(|name| (name, std::fs::read(b.dir.path().join(name)).unwrap()));
    b.open().await;
    b.type_in("after the copy").await;
    a.see("after the copy").await;
    b.stop().await;
    for (name, bytes) in saved {
        std::fs::write(b.dir.path().join(name), bytes).unwrap();
    }

    b.open().await;
    b.see("replaced with an older copy").await;
    b.see("You are in the group").await;
    b.type_in("back again").await;
    a.see("back again").await;
    a.type_in("welcome back").await;
    b.see("welcome back").await;
}

/// Someone who was removed can be invited back with the same profile, and keeps their history.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_person_is_invited_back() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let ((mut a, _), (mut b, b_id)) = tokio::join!(Client::new(&map), Client::new(&map));
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    b.type_in("before leaving").await;
    a.see("before leaving").await;
    a.type_in(&format!("/remove {b_id}")).await;
    b.see("You were removed").await;
    b.type_in("still here?").await;
    b.see("no longer in this group").await;
    invite(&mut a, &mut b).await;
    a.type_in("welcome back").await;
    b.see("welcome back").await;
    b.type_in("thanks").await;
    a.see("thanks").await;
    let history = b.ask("/history").await;
    assert!(history.contains("before leaving"));
}

/// Old data that cannot be deleted, as on a full disk, must not stop the app connecting.
#[tokio::test(flavor = "multi_thread")]
async fn connects_even_if_old_data_cannot_be_deleted() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let (mut a, _) = Client::new(&map).await;
    a.type_in("/create").await;
    a.see("You are the owner").await;
    a.stop().await;
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch(
        "CREATE TRIGGER full BEFORE DELETE ON invites BEGIN SELECT RAISE(ABORT, 'full'); END;
         INSERT INTO invites VALUES (zeroblob(32), 0);",
    )
    .unwrap();
    drop(db);
    a.open().await;
    a.see("could not be deleted").await;
    a.until("/invite", |answer| !answer.contains("not connected"))
        .await;
}

/// The change came while the app ran before, so there is no event to show this time. The owner is
/// also told how to go on without it, and what that undoes.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_a_newer_app_is_explained_at_every_start() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let (mut a, _) = Client::new(&map).await;
    let (mut b, bob) = Client::new(&map).await;
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    a.type_in(&format!("/admins {bob}")).await;
    b.until("/members", |answer| answer.contains("admin")).await;
    a.stop().await;
    b.stop().await;
    let open = |c: &Client| {
        let marks = Marks::Folder(c.dir.path().join("marks"));
        Engine::open_with(c.dir.path(), None, marks).unwrap()
    };
    let (mut alice, bob) = (open(&a), open(&b));
    let step = Header::child(alice.log_tip().unwrap(), bob.me(), Vec::new(), [7; 32]).newer();
    let signed = bob.identity().sign_header(step).unwrap().encode();
    let payload = None;
    alice.receive(Item::Step { signed, payload }).unwrap();
    drop((alice, bob));
    for _ in 0..2 {
        a.open().await;
        let text = a.see("with a newer version").await;
        assert!(text.contains("removing them"), "{text}");
        a.stop().await;
    }
}

/// The window calls nothing new that the terminal has shown. A full disk must not hide the history.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_history_shows_counts_as_read() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let ((mut a, _), (mut b, _)) = tokio::join!(Client::new(&map), Client::new(&map));
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    a.type_in("one").await;
    b.see("one").await;
    let read = |client: &Client| -> bool {
        let db = tetherless_store::open(client.dir.path(), None).unwrap();
        let find = "SELECT value != zeroblob(8) FROM meta WHERE name = 'read'";
        db.query_row(find, [], |r| r.get(0)).unwrap()
    };
    let full = "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.name = 'read'
                BEGIN SELECT RAISE(ABORT, 'full'); END;";
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    db.execute_batch(full).unwrap();
    assert!(b.ask("/history").await.contains("one"));
    assert!(!read(&b));
    db.execute_batch("DROP TRIGGER full").unwrap();
    assert!(b.ask("/history").await.contains("one"));
    assert!(read(&b));
}

/// Messages are remembered for years. Telling each other which ones must not get too big to send,
/// even if they are all from this month.
#[tokio::test(flavor = "multi_thread")]
async fn a_group_with_years_of_messages_still_catches_up() {
    const OLD: u32 = 270_000;
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let ((mut a, _), (mut b, _)) = tokio::join!(Client::new(&map), Client::new(&map));
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    b.stop().await;
    a.stop().await;
    for client in [&a, &b] {
        let db = tetherless_store::open(client.dir.path(), None).unwrap();
        db.execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {OLD})
             INSERT INTO posts (id, step, received, state)
             SELECT CAST(printf('%032d', i) AS BLOB), zeroblob(32), unixepoch(), 1 FROM n"
        ))
        .unwrap();
    }

    a.open().await;
    a.type_in("sent while bob was away").await;
    a.until("/history", |h| h.contains("sent while bob was away"))
        .await;
    b.open().await;
    b.see("sent while bob was away").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn three_clients() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let ((mut a, a_id), (mut b, b_id), (mut c, c_id)) =
        tokio::join!(Client::new(&map), Client::new(&map), Client::new(&map));

    // Join and chat.
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    invite(&mut a, &mut c).await;
    for client in [&mut a, &mut b, &mut c] {
        client.until("/members", |m| online(m, 2)).await;
    }
    a.type_in("hello from alice").await;
    b.see("hello from alice").await;
    c.see("hello from alice").await;
    c.type_in("hello from carol").await;
    a.see("hello from carol").await;
    b.see("hello from carol").await;
    a.until("/history", |h| !h.contains("waiting")).await;

    // Both people see the same safety number.
    let ours = a.ask(&format!("/verify {b_id}")).await;
    let theirs = b.ask(&format!("/verify {a_id}")).await;
    assert_eq!(ours.lines().last().unwrap(), theirs.lines().last().unwrap());

    // Alice's message reaches Carol through Bob, after Alice has gone.
    c.stop().await;
    a.type_in("sent while carol was away").await;
    b.see("sent while carol was away").await;
    a.stop().await;
    assert_eq!(c.open().await, c_id);
    c.see("sent while carol was away").await;

    // Alice makes Bob an admin. Then each changes the group while the other is away.
    a.open().await;
    a.until("/members", |m| online(m, 2)).await;
    a.type_in(&format!("/admins {b_id}")).await;
    a.see("Admins updated").await;
    b.until("/members", |m| m.contains(", admin")).await;
    c.until("/members", |m| m.contains(", admin")).await;
    c.stop().await;
    b.stop().await;
    a.type_in(&format!("/admins {b_id}")).await;
    a.see("Admins updated").await;
    a.type_in("alice, during the split").await;
    a.until("/history", |h| {
        h.contains("alice, during the split (waiting")
    })
    .await;
    a.stop().await;
    b.open().await;
    b.type_in(&format!("/remove {c_id}")).await;
    b.see("Removed").await;
    b.type_in("bob, during the split").await;
    b.until("/history", |h| h.contains("bob, during the split"))
        .await;

    // The split heals: both messages arrive, and Carol's removal is not lost.
    a.open().await;
    a.see("bob, during the split").await;
    b.see("alice, during the split").await;
    for client in [&mut a, &mut b] {
        client
            .until("/members", |m| online(m, 1) && !m.contains(&c_id))
            .await;
    }

    // Carol comes back, learns she was removed, and cannot read anything new.
    c.open().await;
    c.see("You were removed").await;
    a.type_in("carol must not see this").await;
    b.see("carol must not see this").await;
    sleep(Duration::from_secs(3)).await;
    let history = c.ask("/history").await;
    assert!(history.contains("hello from alice"));
    assert!(!history.contains("carol must not see this") && !history.contains("during the split"));

    // Nothing readable was left on disk.
    for client in [a, b, c] {
        let mut client = client;
        client.stop().await;
        for file in std::fs::read_dir(client.dir.path()).unwrap() {
            let file = file.unwrap().path();
            // The lock file is always empty, and cannot be read while the profile is open.
            if file.is_dir() || file.metadata().unwrap().len() == 0 {
                continue;
            }
            let bytes = std::fs::read(file).unwrap();
            for text in ["hello from", "during the split", "must not see"] {
                assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
            }
        }
    }
}

/// From `/stats`: messages waiting, confirmed at once, and confirmed later.
fn counts(stats: &str) -> [usize; 3] {
    ["not confirmed yet", "confirmed by", "more confirmed"].map(|what| {
        let line = stats.lines().find(|l| {
            let words = l.trim_start_matches(|c: char| c == ' ' || c.is_ascii_digit());
            words.starts_with(what)
        });
        line.map_or(0, |l| l.split_whitespace().next().unwrap().parse().unwrap())
    })
}

/// Only for this session, and nothing that says where anyone is.
#[tokio::test(flavor = "multi_thread")]
async fn stats_show_delays_and_confirmations() {
    let (map, url, _relay) = run_relay_server().await.unwrap();
    let ((mut a, _), (mut b, b_id)) = tokio::join!(Client::new(&map), Client::new(&map));
    a.type_in("/create").await;
    a.see("You are the owner").await;
    let nobody = a.ask("/stats").await;
    assert!(nobody.contains("  nobody\n"), "{nobody}");
    assert!(nobody.contains("0 not confirmed yet"), "{nobody}");

    invite(&mut a, &mut b).await;
    a.until("/members", |m| online(m, 1)).await;
    for n in 0..5 {
        a.type_in(&format!("number {n}")).await;
        b.see(&format!("number {n}")).await;
    }
    // The first may have been confirmed over the connection that replaces the one for joining.
    let done = |s: &str| {
        let [waiting, at_once, later] = counts(s);
        waiting == 0 && at_once > 0 && at_once + later == 5
    };
    let stats = a.until("/stats", done).await;
    let [_, at_once, later] = counts(&stats);
    assert!(stats.contains(&format!("{b_id}: relay, ")), "{stats}");
    assert!(!stats.contains("number"), "{stats}");
    let host = url.host_str().unwrap();
    assert!(!stats.contains(host) && !stats.contains("127.0.0.1"));
    // Bob received five messages, but wrote none.
    let theirs = b.ask("/stats").await;
    assert_eq!(counts(&theirs), [0; 3], "{theirs}");

    // How long Bob was away must not count as a slow message.
    b.stop().await;
    a.until("/members", |m| online(m, 0)).await;
    a.type_in("while bob was away").await;
    a.until("/stats", |s| counts(s)[0] == 1).await;
    b.open().await;
    b.see("while bob was away").await;
    let stats = a.until("/stats", |s| counts(s)[0] == 0).await;
    assert_eq!(counts(&stats), [0, at_once, later + 1], "{stats}");

    a.stop().await;
    a.open().await;
    let stats = a.ask("/stats").await;
    assert_eq!(counts(&stats), [0; 3], "forgotten: {stats}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_people_join_at_once() {
    let (map, _, _relay) = run_relay_server().await.unwrap();
    let (mut owner, _) = Client::new(&map).await;
    owner.type_in("/create").await;
    owner.see("You are the owner").await;
    let mut joining = tokio::task::JoinSet::new();
    for _ in 0..10 {
        owner.type_in("/invite").await;
        let text = owner.see("tetherless0:").await;
        let map = map.clone();
        joining.spawn(async move {
            let (mut client, _) = Client::new(&map).await;
            client.type_in(&format!("/join {text}")).await;
            client.see("You are in the group").await;
            client
        });
    }
    let mut people = joining.join_all().await;
    owner.until("/members", |m| online(m, 10)).await;
    owner.type_in("welcome everyone").await;
    for person in &mut people {
        person.see("welcome everyone").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_keys_are_explained_once_at_every_start() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (mut a, _) = Client::new(&relays).await;
    a.type_in("/create").await;
    a.see("You are the owner").await;
    a.stop().await;
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    let wrong = "INSERT INTO meta SELECT 'old_copy', value FROM meta WHERE name = 'encrypted';
                 INSERT INTO meta VALUES ('wrong_keys', x'01')";
    db.execute_batch(wrong).unwrap();
    drop(db);
    for _ in 0..2 {
        a.open().await;
        a.type_in("/help").await;
        let mut said = 0;
        let screen = &mut a.running.as_mut().unwrap().screen;
        while let Ok(Ok(Some(line))) = timeout(Duration::from_secs(2), screen.next_line()).await {
            said += usize::from(line.contains("keys do not match the member list"));
            assert!(!line.contains("older copy"));
        }
        assert_eq!(said, 1);
        a.stop().await;
    }
    // Without the fault, it is an older copy, and the owner has no admin.
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch("DELETE FROM meta WHERE name = 'wrong_keys'")
        .unwrap();
    drop(db);
    a.open().await;
    let line = a.see("older copy").await;
    assert!(line.contains("no admin who is staying") && !line.contains("by itself"));
    a.stop().await;

    // It moved away meanwhile, so nobody gives this copy new keys.
    let db = tetherless_store::open(a.dir.path(), None).unwrap();
    db.execute_batch("INSERT INTO meta VALUES ('retired', x'')")
        .unwrap();
    drop(db);
    a.open().await;
    a.type_in("/help").await;
    let mut moved = 0;
    let screen = &mut a.running.as_mut().unwrap().screen;
    while let Ok(Ok(Some(line))) = timeout(Duration::from_secs(2), screen.next_line()).await {
        moved += usize::from(line.contains("moved to another PC"));
        assert!(!line.contains("by itself"), "{line}");
    }
    assert_eq!(moved, 1);
    a.stop().await;
}

/// Only an invite brings them back.
#[tokio::test(flavor = "multi_thread")]
async fn someone_removed_is_not_told_that_an_old_copy_is_added_back() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (mut a, _) = Client::new(&relays).await;
    let (mut b, b_id) = Client::new(&relays).await;
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    a.type_in(&format!("/remove {b_id}")).await;
    b.see("You were removed").await;
    b.stop().await;
    let db = tetherless_store::open(b.dir.path(), None).unwrap();
    let old =
        "INSERT OR REPLACE INTO meta SELECT 'old_copy', value FROM meta WHERE name = 'encrypted'";
    db.execute_batch(old).unwrap();
    drop(db);
    b.open().await;
    let start = b.ask("/help").await;
    assert!(!start.contains("by itself"), "{start}");
    b.stop().await;
    a.stop().await;
}

/// They deleted the profile, for example after forgetting a passphrase, and this PC keeps its count.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_restored_on_the_same_pc_is_let_in() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let (mut a, _) = Client::new(&relays).await;
    let (mut b, _) = Client::new(&relays).await;
    a.type_in("/create").await;
    a.see("You are the owner").await;
    invite(&mut a, &mut b).await;
    b.stop().await;
    let marks = b.dir.path().join("marks");
    let file = b.dir.path().join("b.tetherless");
    let mut engine =
        Engine::open_without_waiting(b.dir.path(), None, Marks::Folder(marks.clone())).unwrap();
    engine.save_backup(&file, "a long passphrase").unwrap();
    drop(engine);
    let dir = tempfile::tempdir().unwrap();
    let profile = tetherless_client::Profile::claim(dir.path()).unwrap();
    profile.restore(&file, "a long passphrase", None).unwrap();
    drop(profile);
    std::fs::rename(marks, dir.path().join("marks")).unwrap();
    b.dir = dir;
    b.open().await;
    b.until("here again", |answer| !answer.contains("Error"))
        .await;
    a.see("here again").await;
    a.stop().await;
    b.stop().await;
}
