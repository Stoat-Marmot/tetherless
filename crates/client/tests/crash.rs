//! What happens to message keys when the app stops at the worst moment.

use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use tempfile::TempDir;
use tetherless_client::{Engine, Error, Item, Marks};

const FOLDER: &str = "TETHERLESS_CRASH_TEST";

/// Marks go in a folder beside the profile, so copying the profile leaves them alone.
fn open(folder: &Path) -> Result<Engine, Error> {
    let marks = folder.with_extension("marks");
    Engine::open_with(folder, None, Marks::Folder(marks))
}

/// Not a test by itself. `forced_shutdowns_never_reuse_a_key` runs it as a separate process.
#[test]
fn child_that_sends_until_killed() {
    let Some(folder) = std::env::var_os(FOLDER) else {
        return;
    };
    let mut engine = open(Path::new(&folder)).unwrap();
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

/// A folder holding a profile, its marks, and any copies made of it.
struct Profile(TempDir);

impl Profile {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self) -> PathBuf {
        self.0.path().join("profile")
    }

    fn copy(&self, from: &str, to: &str) {
        let (from, to) = (self.0.path().join(from), self.0.path().join(to));
        let _ = fs::remove_dir_all(&to);
        fs::create_dir(&to).unwrap();
        for file in fs::read_dir(from).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
    }
}

/// A member with one friend, whose app can read anything sent with a key that was not used before.
fn pair() -> (Profile, Engine, Profile, Engine) {
    let (a_dir, b_dir) = (Profile::new(), Profile::new());
    let mut a = open(&a_dir.path()).unwrap();
    let mut b = open(&b_dir.path()).unwrap();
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
    let a = open(&a_dir.path()).unwrap();
    for item in a.posts_missing_from(&b.post_ids().unwrap()).unwrap() {
        b.receive(item).unwrap();
    }
    assert_eq!(b.messages().unwrap().len(), a.messages().unwrap().len());
    println!("{} messages sent across 25 forced shutdowns", sent.len());
}

/// Two copies of the app on one profile would each use the same keys for different messages.
#[test]
fn a_profile_opens_only_once() {
    let (a_dir, a, _b_dir, _b) = pair();
    assert!(open(&a_dir.path()).is_err());
    drop(a);
    open(&a_dir.path()).unwrap();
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

    let mut b = open(&b_dir.path()).unwrap();
    assert!(!b.is_old_copy(), "an ordinary restart is fine");
    b.send("two").unwrap();
    meet(&mut a, &mut b);
    drop(b);
    b_dir.copy("old", "profile");

    // The old copy can read, but cannot use a key that "two" already used.
    let mut b = open(&b_dir.path()).unwrap();
    assert!(b.is_old_copy());
    assert_eq!(texts(&b), ["one"]);
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    drop(b);

    // Restarting does not help. Meeting an admin does.
    let mut b = open(&b_dir.path()).unwrap();
    assert!(b.is_old_copy());
    a.send("hello").unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_old_copy() && a.needs_repair().unwrap());
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    // Taken now, this holds the private keys that the next step is about to use.
    drop(b);
    b_dir.copy("profile", "older");
    let mut b = open(&b_dir.path()).unwrap();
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
    let mut b = open(&b_dir.path()).unwrap();
    meet(&mut a, &mut b);
    assert!(b.is_old_copy());
    assert!(matches!(b.send("clash"), Err(Error::OldCopy)));
    a.repair().unwrap();
    meet(&mut a, &mut b);
    b.send("four").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a), ["one", "two", "hello", "three", "four"]);
    drop(b);
    let b = open(&b_dir.path()).unwrap();
    assert!(b.is_current(), "still fine after a restart");
}

/// The owner's changes to the group use keys too, not only messages.
#[test]
fn an_old_copy_cannot_change_the_group() {
    let (a_dir, a, _b_dir, b) = pair();
    let (alice, bob) = (a.me(), b.me());
    drop(a);
    a_dir.copy("profile", "old");
    let mut a = open(&a_dir.path()).unwrap();
    a.set_admins(vec![bob]).unwrap();
    // Even if it stopped before sending anything.
    drop(a.take_outbox());
    drop(a);
    a_dir.copy("old", "profile");
    let mut a = open(&a_dir.path()).unwrap();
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
    let marks = || Marks::Folder(a_dir.path().with_extension("marks"));
    let _a = open(&a_dir.path()).unwrap();
    let twin = Engine::open_with(&a_dir.0.path().join("twin"), None, marks());
    assert!(matches!(
        twin,
        Err(Error::Store(tetherless_store::Error::InUse))
    ));
}
