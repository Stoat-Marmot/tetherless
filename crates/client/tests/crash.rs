//! What happens to message keys when the app stops at the worst moment.

mod common;

use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use common::Profile;
use tetherless_client::{Engine, Error, Item, Marks, Needs, Stopped};

const FOLDER: &str = "TETHERLESS_CRASH_TEST";

/// Not a test by itself. `forced_shutdowns_never_reuse_a_key` runs it as a separate process.
#[test]
fn child_that_sends_until_killed() {
    let Some(folder) = std::env::var_os(FOLDER) else {
        return;
    };
    let folder = Path::new(&folder);
    let marks = Marks::Folder(folder.with_file_name("marks"));
    let mut engine = Engine::open_with(folder, None, marks).unwrap();
    let mut out = std::io::stdout();
    for n in 0..u32::MAX {
        let text = format!("{}-{n}", std::process::id());
        engine.send(&text).unwrap();
        for item in engine.take_outbox() {
            let bytes = postcard::to_allocvec(&item).unwrap();
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            writeln!(out, "SENT {text} {hex}").unwrap();
        }
    }
}

/// A member with one friend, whose app can read anything sent with a key that was not used before.
fn pair() -> (Profile, Engine, Profile, Engine) {
    let (a_dir, b_dir) = (Profile::new(), Profile::new());
    let mut a = a_dir.open().unwrap();
    let mut b = b_dir.open().unwrap();
    a.set_address([1; 32], "https://relay.example/".into())
        .unwrap();
    a.create_community().unwrap();
    let invite = a.create_invite().unwrap();
    let package = b.start_join(&invite).unwrap();
    let asked = a.check_join(b.me(), &invite.secret, &package).unwrap();
    a.admit(vec![asked]).unwrap();
    for item in a.steps_missing_from(&BTreeSet::new()).unwrap() {
        b.receive(item).unwrap();
    }
    assert!(b.is_current());
    (a_dir, a, b_dir, b)
}

/// Kills the app 25 times while it is saving. If a key were used twice, the friend's app could
/// read only the first message that used it.
#[test]
fn forced_shutdowns_never_reuse_a_key() {
    let (a_dir, a, _b_dir, mut b) = pair();
    drop(a);
    let mut sent = BTreeSet::new();
    for round in 0..25u64 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["child_that_sends_until_killed", "--exact", "--nocapture"])
            .env(FOLDER, a_dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut take = |line: String| {
            // Killing it can cut the last line short.
            let Some((_, rest)) = line.split_once("SENT ") else {
                return false;
            };
            let Some((text, hex)) = rest.split_once(' ') else {
                return false;
            };
            let bytes: Option<Vec<u8>> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
                .collect();
            let Some(item) = bytes.and_then(|b| postcard::from_bytes::<Item>(&b).ok()) else {
                return false;
            };
            sent.insert(text.to_string());
            b.receive(item).unwrap();
            true
        };
        while !take(lines.next().expect("the child sent something").unwrap()) {}
        std::thread::sleep(Duration::from_micros(round * 1_370 % 9_000));
        child.kill().unwrap();
        child.wait().unwrap();
        for line in lines.map_while(Result::ok) {
            take(line);
        }
    }
    let read: BTreeSet<_> = b.messages().unwrap().into_iter().map(|m| m.text).collect();
    let lost: Vec<_> = sent.difference(&read).collect();
    assert!(
        lost.is_empty(),
        "{} of {} unreadable: {lost:?}",
        lost.len(),
        sent.len()
    );

    // Messages saved but not yet sent when it was killed still work too.
    let a = a_dir.open().unwrap();
    for item in a.posts_missing_from(&b.post_ids().unwrap()).unwrap() {
        b.receive(item).unwrap();
    }
    assert_eq!(b.messages().unwrap().len(), a.messages().unwrap().len());
    println!("{} messages sent across 25 forced shutdowns", sent.len());
}

/// Otherwise a power cut could damage the profile, or bring back keys that were already used. Most
/// other tests do not wait, so they would not notice.
#[test]
fn the_real_app_waits_for_the_disk() {
    let dir = Profile::new();
    let marks = || Marks::Folder(dir.folder("marks"));
    for when in ["new", "opened again"] {
        let engine = dir.open().unwrap();
        assert!(engine.waits_for_the_disk().unwrap(), "{when}");
    }
    // The window claims the profile first, so it can ask for the passphrase.
    let profile = tetherless_store::Profile::claim(&dir.path()).unwrap();
    let engine = Engine::open_profile(&profile, None, marks()).unwrap();
    assert!(engine.waits_for_the_disk().unwrap(), "claimed first");
    drop((engine, profile));
    // And the check can tell the difference.
    let engine = dir.open_without_waiting().unwrap();
    assert!(!engine.waits_for_the_disk().unwrap());
}

/// Two copies of the app on one profile would each use the same keys for different messages.
#[test]
fn a_profile_opens_only_once() {
    let (a_dir, a, _b_dir, _b) = pair();
    assert!(a_dir.open().is_err());
    drop(a);
    a_dir.open().unwrap();
}

fn give(from: &Engine, to: &mut Engine) {
    let mut items = from.steps_missing_from(&to.step_ids().unwrap()).unwrap();
    items.extend(from.posts_missing_from(&to.post_ids().unwrap()).unwrap());
    for item in items {
        to.receive(item).unwrap();
    }
}

/// Passes on everything each side lacks, as two connected apps do.
fn meet(a: &mut Engine, b: &mut Engine) {
    for _ in 0..4 {
        give(a, b);
        give(b, a);
    }
}

fn texts(engine: &Engine) -> Vec<String> {
    let all = engine.messages().unwrap();
    all.into_iter().map(|m| m.text).collect()
}

#[test]
fn an_old_copy_cannot_send_until_it_has_fresh_keys() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    b.send("one").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("profile", "old");

    let mut b = b_dir.open().unwrap();
    assert!(!b.is_old_copy(), "an ordinary restart is fine");
    b.send("two").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");

    // The old copy can read, but cannot use a key that "two" already used.
    let mut b = b_dir.open().unwrap();
    assert!(b.is_old_copy());
    assert_eq!(texts(&b), ["one"]);
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    drop(b);

    // Restarting does not help. Meeting an admin does.
    let mut b = b_dir.open().unwrap();
    assert!(b.is_old_copy());
    a.send("hello").unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_old_copy() && a.needs_repair().unwrap());
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    // Taken now, this holds the private keys that the next step is about to use.
    drop(b);
    b_dir.copy("profile", "older");
    let mut b = b_dir.open().unwrap();
    meet(&mut a, &mut b);
    a.repair().unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_current() && !b.is_old_copy());
    b.send("three").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a), ["one", "two", "hello", "three"]);
    drop(b);

    // An old copy of an old copy must not come back with the keys that "three" used.
    b_dir.copy("older", "profile");
    let mut b = b_dir.open().unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_old_copy());
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    // Nobody is added back twice in quick succession, and until then he still cannot send.
    a.repair().unwrap();
    meet(&mut a, &mut b);
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    a.clock_offset += 60;
    b.clock_offset += 60;
    a.repair().unwrap();
    meet(&mut a, &mut b);
    b.send("four").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a), ["one", "two", "hello", "three", "four"]);
    drop(b);
    let b = b_dir.open().unwrap();
    assert!(b.is_current(), "still fine after a restart");
}

/// Windows saves the registry a few seconds late, so a power cut can lose the newest marks. The
/// profile itself was already saved, so it is ahead of its mark, and nothing is wrong with it.
#[test]
fn a_mark_that_is_behind_is_put_right() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    b.send("one").unwrap();
    meet(&mut a, &mut b);
    b_dir.copy("marks", "earlier marks");
    b_dir.copy("profile", "old");
    b.send("two").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("earlier marks", "marks");

    let mut b = b_dir.open().unwrap();
    assert!(!b.is_old_copy());
    b.send("three").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a), ["one", "two", "three"]);
    drop(b);
    // The mark is right again, so a real old copy is noticed.
    b_dir.copy("old", "profile");
    assert!(b_dir.open().unwrap().is_old_copy());
}

/// Being added back can fail half-way too. The app must not then think it has fresh keys.
#[test]
fn an_old_copy_stays_one_if_adding_it_back_fails() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    drop(b);
    b_dir.copy("profile", "old");
    b = b_dir.open().unwrap();
    b.send("one").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");
    b = b_dir.open().unwrap();
    meet(&mut a, &mut b);
    a.repair().unwrap();
    let steps = a.steps_missing_from(&b.step_ids().unwrap()).unwrap();

    // First the disk refuses to save.
    b.never_wait_for_others().unwrap();
    let reader = tetherless_store::open(&b_dir.path(), None).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let count = "SELECT count(*) FROM posts";
    reader.query_row(count, [], |_| Ok(())).unwrap();
    for step in &steps {
        assert!(b.receive(step.clone()).is_err());
    }
    drop(reader);
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));

    // Then the app panics.
    let work = std::panic::AssertUnwindSafe(|| {
        b.panic_after(|b| {
            for step in &steps {
                b.receive(step.clone()).unwrap();
            }
        });
    });
    std::panic::catch_unwind(work).unwrap_err();
    b.recover().unwrap();
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));

    meet(&mut a, &mut b);
    b.send("two").unwrap();
    meet(&mut a, &mut b);
    // Their app no longer knows about the first, and both have the same time, so either may be first.
    let mut texts = texts(&a);
    texts.sort();
    assert_eq!(texts, ["one", "two"]);
}

/// The request to be added back is lost in a panic, so it has to be made again.
#[test]
fn an_old_copy_asks_again_after_a_panic() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    drop(b);
    b_dir.copy("profile", "old");
    b = b_dir.open().unwrap();
    b.send("one").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");
    b = b_dir.open().unwrap();
    let work = std::panic::AssertUnwindSafe(|| b.panic_after(|_| ()));
    std::panic::catch_unwind(work).unwrap_err();
    b.recover().unwrap();
    let to_send = b.posts_missing_from(&b.post_ids().unwrap()).unwrap();
    assert!(matches!(to_send[..], [Item::Rejoin(_)]), "asks again");
    meet(&mut a, &mut b);
    a.repair().unwrap();
    meet(&mut a, &mut b);
    b.send("two").unwrap();
}

/// The step that adds Bob back needs keys he no longer has. He must still know that after a restart.
#[test]
fn asks_again_after_restarting_with_a_step_it_cannot_use() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    drop(b);
    b_dir.copy("profile", "old");
    b = b_dir.open().unwrap();
    b.send("one").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");
    b = b_dir.open().unwrap();
    meet(&mut a, &mut b);
    a.repair().unwrap();
    drop(b);
    b_dir.copy("old", "profile");
    b = b_dir.open().unwrap();
    for step in a.steps_missing_from(&b.step_ids().unwrap()).unwrap() {
        b.receive(step).unwrap();
    }
    assert!(!b.is_current());
    drop(b);
    b = b_dir.open().unwrap();
    let to_send = b.posts_missing_from(&b.post_ids().unwrap()).unwrap();
    assert!(matches!(to_send[..], [Item::Rejoin(_)]), "asks again");
    meet(&mut a, &mut b);
    a.clock_offset += 60;
    a.repair().unwrap();
    meet(&mut a, &mut b);
    b.send("two").unwrap();
}

/// It cannot ask to be added back without space, but old messages can still be read.
#[test]
fn an_old_copy_opens_on_a_full_disk() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    b.send("one").unwrap();
    drop(b);
    b_dir.copy("profile", "old");
    b = b_dir.open().unwrap();
    b.send("two").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");
    drop(b_dir.open().unwrap());
    // Nobody can write while this is open.
    let writer = tetherless_store::open(&b_dir.path(), None).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let b = b_dir.open().unwrap();
    assert_eq!(texts(&b), ["one"]);
    assert!(b.is_old_copy());
}

/// The owner's changes to the group use keys too, not only messages.
#[test]
fn an_old_copy_cannot_change_the_group() {
    let (a_dir, a, _b_dir, b) = pair();
    let (alice, bob) = (a.me(), b.me());
    drop(a);
    a_dir.copy("profile", "old");
    let mut a = a_dir.open().unwrap();
    a.set_admins(vec![bob]).unwrap();
    // Even if it stopped before sending anything.
    drop(a.take_outbox());
    drop(a);
    a_dir.copy("old", "profile");
    let mut a = a_dir.open().unwrap();
    assert_eq!(a.me(), alice);
    assert!(matches!(a.remove(bob), Err(Error::OldCopy)));
    assert!(matches!(a.create_invite(), Err(Error::OldCopy)));
}

/// A copy in another folder would use the same keys as the original.
#[test]
fn a_copy_does_not_open_beside_the_original() {
    let (a_dir, a, _b_dir, _b) = pair();
    drop(a);
    a_dir.copy("profile", "twin");
    let _a = a_dir.open().unwrap();
    let twin = a_dir.open_folder("twin");
    assert!(matches!(
        twin,
        Err(Error::Store(tetherless_store::Error::InUse))
    ));
}

/// A message that was only in the backup when it was saved is sent from there later.
#[test]
fn an_old_copy_is_noticed_if_only_a_backup_has_what_came_after() {
    let (_a_dir, mut a, b_dir, b) = pair();
    drop(b);
    b_dir.copy("profile", "old");
    let mut b = b_dir.open().unwrap();
    b.send("in the backup").unwrap();
    b.save_backup(&b_dir.folder("backup"), "correct horse")
        .unwrap();
    drop(b);

    b_dir.copy("old", "profile");
    let mut b = b_dir.open().unwrap();
    assert!(b.is_old_copy());
    assert!(matches!(b.send("with the same key"), Err(Error::OldCopy)));
    drop(b);

    b_dir.restore_on_new_pc("backup", "correct horse");
    let mut b = b_dir.open().unwrap();
    for item in b.rejoin_requests() {
        a.receive(item).unwrap();
    }
    assert!(a.needs_repair().unwrap());
    a.repair().unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_current());
    assert_eq!(texts(&a), ["in the backup"]);
    assert!(a.reused_keys.is_empty());
}

const BACKUP: &str = "TETHERLESS_CRASH_TEST_BACKUP";

/// Not a test by itself. The two below run it as a separate process.
#[test]
fn child_that_moves_until_killed() {
    let Some(backup) = std::env::var_os(BACKUP) else {
        return;
    };
    let folder = std::env::var_os(FOLDER).unwrap();
    let (folder, backup) = (Path::new(&folder), Path::new(&backup));
    if backup.exists() && !folder.exists() {
        let new = tetherless_client::Profile::claim(folder).unwrap();
        println!("READY");
        new.restore(backup, "correct horse", None).unwrap();
    } else {
        let marks = Marks::Folder(folder.with_file_name("marks"));
        let mut engine = Engine::open_with(folder, None, marks).unwrap();
        println!("READY");
        engine.move_away(backup, "correct horse").unwrap();
    }
    println!("DONE");
}

/// Returns how long it took from being ready, and whether it got to the end.
fn run_for(time: Duration, folder: &Path, backup: &Path) -> (Duration, bool) {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child_that_moves_until_killed", "--exact", "--nocapture"])
        .env(FOLDER, folder)
        .env(BACKUP, backup)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let (tell, told) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in lines.map_while(Result::ok) {
            let _ = tell.send(line);
        }
    });
    let wait = |word: &str, time: Duration| {
        let until = Instant::now() + time;
        while let Ok(line) = told.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if line.contains(word) {
                return true;
            }
        }
        false
    };
    assert!(wait("READY", Duration::from_secs(60)));
    let start = Instant::now();
    let done = wait("DONE", time);
    let took = start.elapsed();
    let _ = child.kill();
    child.wait().unwrap();
    reader.join().unwrap();
    (took, done)
}

/// Otherwise someone could be locked out on both PCs.
#[test]
fn a_move_that_is_cut_off_leaves_one_that_works() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    a.send("kept").unwrap();
    give(&a, &mut b);
    drop(b);
    let (folder, backup) = (b_dir.path(), b_dir.folder("backup"));
    let (whole, done) = run_for(Duration::from_secs(60), &folder, &backup);
    assert!(done);
    let mut cut_off = 0;
    for part in 0..10u32 {
        let mut b = b_dir.open().unwrap();
        if b.stopped().is_some() {
            b.use_this_copy().unwrap();
        }
        drop(b);
        let _ = std::fs::remove_file(&backup);
        let (_, done) = run_for(whole * part / 9, &folder, &backup);
        cut_off += u32::from(!done);
        let b = b_dir.open().unwrap();
        assert_eq!(texts(&b), ["kept"]);
        match b.stopped() {
            Some(stopped) => assert_eq!(stopped, Stopped::Retired),
            None => assert!(!done),
        }
        // It has its name only once it is whole, and it has that before the old copy stops.
        if b.stopped().is_some() || backup.exists() {
            let new = Profile::new();
            let profile = tetherless_client::Profile::claim(&new.path()).unwrap();
            profile.check_backup(&backup, "correct horse").unwrap();
        }
    }
    assert!(cut_off > 0, "none was cut off");
}

#[test]
fn a_restore_that_is_cut_off_leaves_all_of_it_or_nothing() {
    let (_a_dir, mut a, b_dir, mut b) = pair();
    a.send("kept").unwrap();
    give(&a, &mut b);
    let backup = b_dir.folder("backup");
    b.save_backup(&backup, "correct horse").unwrap();
    drop(b);
    let new = Profile::new();
    let (whole, done) = run_for(Duration::from_secs(60), &new.path(), &backup);
    assert!(done);
    let mut cut_off = 0;
    for part in 0..10u32 {
        let new = Profile::new();
        let (_, done) = run_for(whole * part / 9, &new.path(), &backup);
        cut_off += u32::from(!done);
        let profile = tetherless_client::Profile::claim(&new.path()).unwrap();
        if profile.needs().unwrap() == Needs::Choice {
            assert!(!done);
            profile.restore(&backup, "correct horse", None).unwrap();
        }
        drop(profile);
        let c = new.open().unwrap();
        assert_eq!(texts(&c), ["kept"]);
        assert!(c.is_moving());
    }
    assert!(cut_off > 0, "none was cut off");
}
