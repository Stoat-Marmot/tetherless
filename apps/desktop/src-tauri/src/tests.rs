use std::time::{Duration, Instant};

use iroh::{RelayMap, test_utils::run_relay_server};
use tempfile::TempDir;
use tetherless_client::{Engine, Marks, Node};
use tetherless_net::Relays;
use tokio::time::sleep;

use crate::view::{Link, State, chat, home};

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
    chat(node)
        .unwrap()
        .lines
        .into_iter()
        .map(|l| l.text)
        .collect()
}

fn last_state(node: &Node) -> Option<State> {
    chat(node).unwrap().lines.last().unwrap().state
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
    a.with(|e| e.set_name(bob, "Bo\u{202e}b\n")).unwrap();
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
    assert_eq!(names, ["You", "Bob"], "a name cannot turn text around");
    assert_eq!(seen.people[0].role, Some("owner"));
    assert_eq!(seen.people[1].role, None);

    a.send("one\u{202e}\u{7}\ntwo").unwrap();
    until("it arrives", || texts(&b) == ["one\ntwo"]).await;
    until("a hears so", || last_state(&a) == Some(State::Reached)).await;
    assert_eq!(last_state(&b), None, "only our own messages have a state");
    b.send("back").unwrap();
    until("the answer", || texts(&a) == ["one\ntwo", "back"]).await;

    // One window closes, and the other writes meanwhile.
    b.stop().await;
    until("b is gone", || {
        home(&a).unwrap().people[1].link == Link::Off
    })
    .await;
    a.send("while you were out").unwrap();
    assert_eq!(last_state(&a), Some(State::Waiting));
    let b = open(&at_b, &relays).await;
    assert_eq!(texts(&b)[..2], ["one\ntwo", "back"], "history was saved");
    until("the missed message", || texts(&b).len() == 3).await;
    until("a hears so", || last_state(&a) == Some(State::Reached)).await;

    // Removed: they can still read, but the box to write in goes away.
    a.with(|e| e.remove(bob)).unwrap();
    until("b is told", || !home(&b).unwrap().can_write).await;
    assert!(
        home(&b)
            .unwrap()
            .problem
            .unwrap()
            .contains("no longer in this group")
    );
    assert_eq!(texts(&b).len(), 3);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_chat_shows_its_end() {
    let (relays, _url, _relay) = run_relay_server().await.unwrap();
    let dir = TempDir::new().unwrap();
    let a = open(&dir, &relays).await;
    a.with(|e| e.create_community()).unwrap();
    let last = crate::view::MAX_LINES + 2;
    for n in 0..=last {
        a.send(&n.to_string()).unwrap();
    }
    let shown = chat(&a).unwrap();
    assert_eq!(shown.lines.len(), crate::view::MAX_LINES);
    assert_eq!(shown.older, 3);
    assert_eq!(shown.lines[0].text, "3");
    assert_eq!(shown.lines.last().unwrap().text, last.to_string());
    a.stop().await;
}

/// Anything more needs thought, so adding it must fail here first.
#[test]
fn the_window_may_do_very_little() {
    let allowed = include_str!("../capabilities/main.json");
    let (_, list) = allowed.split_once("\"permissions\": [").unwrap();
    let (list, rest) = list.split_once(']').unwrap();
    let list: Vec<_> = list
        .split(',')
        .map(|p| p.trim().trim_matches('"'))
        .collect();
    assert_eq!(
        list,
        [
            "allow-home",
            "allow-messages",
            "allow-send",
            "core:event:allow-listen",
            "core:event:allow-unlisten"
        ]
    );
    assert!(!rest.contains("remote"));

    let settings = include_str!("../tauri.conf.json");
    let (_, csp) = settings.split_once("\"csp\": \"").unwrap();
    let (csp, _) = csp.split_once('"').unwrap();
    assert!(csp.starts_with("default-src 'none';"));
    assert!(!csp.contains("unsafe") && !csp.contains('*') && !csp.contains("https:"));
    let outside: Vec<_> = csp
        .split([' ', ';'])
        .filter(|s| s.contains("://"))
        .collect();
    assert_eq!(outside, ["http://ipc.localhost"], "Tauri's own channel");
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
