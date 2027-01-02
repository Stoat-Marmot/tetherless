//! Changing a profile's passphrase and deleting a profile, also when the power goes halfway.

use std::{collections::BTreeMap, fs, path::Path};

use tempfile::TempDir;
use tetherless_store::{Error, Needs, Profile, open};

const OLD: Option<&str> = Some("correct horse");
const NEW: Option<&str> = Some("battery staple");
const DATABASE: &str = "profile.db";
const NEW_DATABASE: &str = "profile.db.new";
const KEY: &str = "profile.key";
const NEW_KEY: &str = "profile.key.new";

/// No passphrase only works where the account locks the key.
const NONE: Option<&str> = if cfg!(windows) {
    None
} else {
    Some("instead of none")
};

fn write(folder: &Path, passphrase: Option<&str>, text: &str) {
    let db = open(folder, passphrase).unwrap();
    db.execute("INSERT INTO meta VALUES (?1, x'01')", [text])
        .unwrap();
}

/// Everything saved in there, with the numbers of the rows. Some of our code goes by those.
fn read(folder: &Path, passphrase: Option<&str>) -> Result<Vec<(i64, String)>, Error> {
    let db = open(folder, passphrase)?;
    let mut all = db.prepare("SELECT rowid, name FROM meta ORDER BY rowid")?;
    let all = all.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(all.collect::<Result<_, _>>()?)
}

fn made(passphrase: Option<&str>) -> (TempDir, Vec<(i64, String)>) {
    let dir = TempDir::new().unwrap();
    for text in ["one", "two", "three"] {
        write(dir.path(), passphrase, text);
    }
    let db = open(dir.path(), passphrase).unwrap();
    db.execute("DELETE FROM meta WHERE name = 'two'", [])
        .unwrap();
    drop(db);
    let saved = read(dir.path(), passphrase).unwrap();
    assert_eq!(saved.len(), 2);
    assert_ne!(
        saved[1].0, 2,
        "there is a gap that a plain copy would close"
    );
    (dir, saved)
}

fn change(folder: &Path, from: Option<&str>, to: Option<&str>) -> Result<(), Error> {
    Profile::claim(folder)?.change_passphrase(from, to)
}

type Files = BTreeMap<String, Vec<u8>>;

fn names(folder: &Path) -> Vec<String> {
    let all = fs::read_dir(folder)
        .unwrap()
        .map(|f| f.unwrap().file_name());
    let mut all: Vec<_> = all.map(|name| name.into_string().unwrap()).collect();
    all.sort();
    all
}

/// Without the lock file, which Windows lets nobody read while a profile is claimed.
fn files(folder: &Path) -> Files {
    let all = names(folder)
        .into_iter()
        .filter(|name| name != "profile.lock");
    all.map(|name| (name.clone(), fs::read(folder.join(name)).unwrap()))
        .collect()
}

fn put(files: &Files) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    dir
}

#[test]
fn turning_it_on_changing_it_and_turning_it_off_lose_nothing() {
    let (dir, saved) = made(NONE);
    let at = dir.path();
    let mut before = NONE;
    for next in [OLD, NEW, NONE] {
        let old = files(at);
        change(at, before, next).unwrap();
        assert_eq!(read(at, next).unwrap(), saved);
        assert!(read(at, before).is_err());
        let needs = Profile::claim(at).unwrap().needs().unwrap();
        let wants = next.is_some();
        assert_eq!(needs == Needs::Passphrase, wants);
        assert!(!names(at).iter().any(|name| name.contains("new")));

        // The old key is no use for what is there now, even to someone who knows its passphrase.
        let mut mixed = files(at);
        assert_ne!(mixed[KEY], old[KEY]);
        mixed.insert(KEY.into(), old[KEY].clone());
        let mixed = put(&mixed);
        assert!(matches!(read(mixed.path(), before), Err(Error::Damaged)));
        // Control: together with the old database it still works.
        assert_eq!(read(put(&old).path(), before).unwrap(), saved);
        before = next;
    }
}

#[test]
fn a_wrong_passphrase_changes_nothing() {
    let (dir, saved) = made(OLD);
    let before = files(dir.path());
    for _ in 0..5 {
        assert!(matches!(open(dir.path(), NEW), Err(Error::Locked)));
        assert!(matches!(change(dir.path(), NEW, NEW), Err(Error::Locked)));
        let missing = change(dir.path(), None, NEW);
        assert!(matches!(missing, Err(Error::PassphraseNeeded)));
    }
    let after = files(dir.path());
    assert!(before == after);
    assert_eq!(read(dir.path(), OLD).unwrap(), saved);
}

/// Every state that the files can be in while a passphrase is being changed.
#[test]
fn the_power_can_go_at_any_point_of_a_change() {
    let (dir, saved) = made(OLD);
    let before = files(dir.path());
    change(dir.path(), OLD, NEW).unwrap();
    // It counts, but the next start has not come yet.
    let changed = files(dir.path());
    assert!(changed[DATABASE] == before[DATABASE]);
    let (copy, key) = (&changed[NEW_DATABASE], &changed[KEY]);
    let with = |more: &[(&str, &[u8])]| {
        let mut files = before.clone();
        files.extend(more.iter().map(|(n, b)| (n.to_string(), b.to_vec())));
        files
    };

    let not_yet = [
        with(&[(NEW_DATABASE, b"")]),
        with(&[(NEW_DATABASE, &copy[..4096])]),
        with(&[(NEW_DATABASE, &copy[..copy.len() / 2])]),
        with(&[(NEW_DATABASE, copy)]),
        with(&[(NEW_DATABASE, copy), (NEW_KEY, b"")]),
        with(&[(NEW_DATABASE, copy), (NEW_KEY, &key[..key.len() / 2])]),
        with(&[(NEW_DATABASE, copy), (NEW_KEY, key)]),
        with(&[(NEW_KEY, key)]),
    ];
    for (i, files) in not_yet.iter().enumerate() {
        let dir = put(files);
        assert!(read(dir.path(), NEW).is_err(), "{i}");
        assert_eq!(read(dir.path(), OLD).unwrap(), saved, "{i}");
        let left = names(dir.path());
        assert!(
            !left.iter().any(|name| name.contains("new")),
            "{i}: {left:?}"
        );
        // And it can be changed after all.
        change(dir.path(), OLD, NEW).unwrap();
        assert_eq!(read(dir.path(), NEW).unwrap(), saved, "{i}");
    }

    let mut gone = changed.clone();
    gone.remove("profile.db-journal");
    for (i, files) in [changed.clone(), gone].iter().enumerate() {
        let dir = put(files);
        for wrong in [OLD, None] {
            assert!(read(dir.path(), wrong).is_err());
        }
        assert_eq!(read(dir.path(), NEW).unwrap(), saved, "{i}");
        let now = self::files(dir.path());
        assert!(!now.contains_key(NEW_DATABASE));
        assert!(now[DATABASE] != before[DATABASE], "the old one is gone");
    }
}

/// SQLite repairs a database with the journal beside it. One that belongs to the old database would
/// break the new one.
#[test]
fn an_old_journal_is_not_used_for_the_new_database() {
    let (dir, saved) = made(OLD);
    change(dir.path(), OLD, NEW).unwrap();
    let dir = put(&files(dir.path()));
    // As it is while something is being saved.
    let old = put(&files(dir.path()));
    fs::remove_file(old.path().join(NEW_DATABASE)).unwrap();
    let (other, _) = made(OLD);
    let db = open(other.path(), OLD).unwrap();
    db.execute_batch("PRAGMA cache_size = 1; PRAGMA cache_spill = 1; BEGIN IMMEDIATE")
        .unwrap();
    for i in 0..2000 {
        let name = format!("{i}");
        db.execute("INSERT INTO meta VALUES (?1, zeroblob(500))", [name])
            .unwrap();
    }
    let journal = fs::read(other.path().join("profile.db-journal")).unwrap();
    assert!(
        journal.len() > 4096 && journal[..8] != [0; 8],
        "it is in use"
    );
    fs::write(dir.path().join("profile.db-journal"), journal).unwrap();
    assert_eq!(read(dir.path(), NEW).unwrap(), saved);
}

#[test]
fn a_copy_that_was_planted_is_not_used() {
    let (dir, saved) = made(OLD);
    let (other, _) = made(NEW);
    for planted in [
        vec![],
        b"not a database".repeat(999),
        files(other.path())[DATABASE].clone(),
    ] {
        fs::write(dir.path().join(NEW_DATABASE), planted).unwrap();
        assert_eq!(read(dir.path(), OLD).unwrap(), saved);
        assert!(!dir.path().join(NEW_DATABASE).exists());
    }
    fs::write(dir.path().join(NEW_DATABASE), "").unwrap();
    fs::write(dir.path().join("profile.db.new-wal"), "crafted").unwrap();
    assert!(matches!(open(dir.path(), OLD), Err(Error::UnexpectedWal)));
}

/// As when the disk is full.
#[test]
fn a_change_that_cannot_be_saved_changes_nothing() {
    let (dir, saved) = made(OLD);
    let in_the_way = dir.path().join(NEW_KEY);
    fs::create_dir(&in_the_way).unwrap();
    assert!(matches!(change(dir.path(), OLD, NEW), Err(Error::Io(_))));
    assert!(!dir.path().join(NEW_DATABASE).exists());
    assert_eq!(read(dir.path(), OLD).unwrap(), saved);
    fs::remove_dir(in_the_way).unwrap();

    // The copy fails this time. The key must not have changed before that.
    let in_the_way = dir.path().join("profile.db.new-wal");
    fs::write(&in_the_way, "").unwrap();
    let before = files(dir.path());
    let failed = change(dir.path(), OLD, NEW);
    assert!(matches!(failed, Err(Error::UnexpectedWal)));
    assert!(files(dir.path())[KEY] == before[KEY]);
    assert_eq!(read(dir.path(), OLD).unwrap(), saved);
    fs::remove_file(in_the_way).unwrap();
    change(dir.path(), OLD, NEW).unwrap();
    assert_eq!(read(dir.path(), NEW).unwrap(), saved);
}

/// They might delete it if they thought that they forgot the passphrase.
#[test]
fn a_damaged_profile_is_not_a_wrong_passphrase() {
    let (dir, _) = made(OLD);
    let mut broken = files(dir.path());
    broken.get_mut(DATABASE).unwrap()[..64].fill(7);
    let broken = put(&broken);
    assert!(matches!(open(broken.path(), OLD), Err(Error::Damaged)));
    assert!(matches!(open(broken.path(), NEW), Err(Error::Locked)));
}

/// Two copies of the app, or something still saving, would lose what the other one writes.
#[test]
fn nothing_can_be_changed_while_it_is_open() {
    let (dir, saved) = made(OLD);
    let profile = Profile::claim(dir.path()).unwrap();
    assert!(matches!(Profile::claim(dir.path()), Err(Error::InUse)));
    let (db, held) = profile.open(OLD).unwrap();
    profile.check(OLD).unwrap();
    assert!(matches!(profile.check(NEW), Err(Error::Locked)));
    assert!(matches!(profile.open(OLD), Err(Error::InUse)));
    assert!(matches!(
        profile.change_passphrase(OLD, NEW),
        Err(Error::InUse)
    ));
    assert!(matches!(profile.wipe(), Err(Error::InUse)));
    drop((db, held));
    profile.change_passphrase(OLD, NEW).unwrap();
    drop(profile.open(NEW).unwrap());
    drop(profile);
    assert_eq!(read(dir.path(), NEW).unwrap(), saved);
}

#[test]
fn deleting_it_leaves_nothing_that_can_be_read() {
    let (dir, _) = made(OLD);
    let at = dir.path();
    fs::write(at.join("theirs.txt"), "a file of their own").unwrap();
    let copy = files(at);
    // Left over from a change, which another program kept us from deleting.
    fs::write(at.join(NEW_DATABASE), &copy[DATABASE]).unwrap();
    fs::write(at.join(NEW_KEY), &copy[KEY]).unwrap();

    let profile = Profile::claim(at).unwrap();
    assert_eq!(profile.needs().unwrap(), Needs::Passphrase);
    profile.wipe().unwrap();
    assert_eq!(names(at), ["profile.lock", "theirs.txt"]);
    assert_eq!(fs::metadata(at.join("profile.lock")).unwrap().len(), 0);
    assert_eq!(profile.needs().unwrap(), Needs::Choice);

    // A new one has nothing to do with it, and cannot read what is left of the old one.
    drop(profile.open(OLD).unwrap());
    drop(profile);
    assert_eq!(read(at, OLD).unwrap(), []);
    let mut mixed = files(at);
    mixed.insert(DATABASE.into(), copy[DATABASE].clone());
    assert!(matches!(open(put(&mixed).path(), OLD), Err(Error::Damaged)));
}

#[test]
fn deleting_it_goes_on_after_the_power_went() {
    let (dir, _) = made(OLD);
    let mut left = files(dir.path());
    left.insert("profile.wipe".into(), vec![]);
    left.insert(NEW_DATABASE.into(), vec![1]);
    let order = [KEY, DATABASE, "profile.db-journal", NEW_DATABASE];
    for gone in 0..=order.len() {
        let mut files = left.clone();
        for name in &order[..gone] {
            files.remove(*name);
        }
        let dir = put(&files);
        let profile = Profile::claim(dir.path()).unwrap();
        assert_eq!(profile.needs().unwrap(), Needs::Choice, "{gone}");
        assert_eq!(names(dir.path()), ["profile.lock"], "{gone}");
        drop(profile);
        // The text version does not ask what is needed first.
        assert_eq!(read(put(&files).path(), NEW).unwrap(), [], "{gone}");
    }
}

#[test]
fn it_says_what_opening_needs() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("not here");
    assert!(!Profile::is_in(&missing) && !missing.exists());
    let profile = Profile::claim(dir.path()).unwrap();
    assert_eq!(profile.needs().unwrap(), Needs::Choice);
    assert!(!Profile::is_in(dir.path()));
    drop(profile.open(OLD).unwrap());
    assert!(Profile::is_in(dir.path()));
    assert_eq!(profile.needs().unwrap(), Needs::Passphrase);
    fs::remove_file(dir.path().join(KEY)).unwrap();
    assert!(matches!(profile.needs(), Err(Error::BadKey)), "not new");
    #[cfg(windows)]
    {
        let dir = TempDir::new().unwrap();
        let profile = Profile::claim(dir.path()).unwrap();
        drop(profile.open(None).unwrap());
        assert_eq!(profile.needs().unwrap(), Needs::Nothing);
    }
}
