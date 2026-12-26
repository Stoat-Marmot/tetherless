//! Two apps that stay connected to each other, with nobody else to pass things on.

use std::time::{Duration, Instant};

use iroh::{RelayMap, test_utils::run_relay_server};
use tempfile::TempDir;
use tetherless_client::{Engine, Marks, Node};
use tetherless_net::Relays;
use tokio::time::sleep;

async fn start(relays: &RelayMap) -> (TempDir, Node) {
    let dir = tempfile::tempdir().unwrap();
    let marks = Marks::Folder(dir.path().join("marks"));
    let engine = Engine::open_with(dir.path(), None, marks).unwrap();
    engine.never_wait_for_the_disk().unwrap();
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
