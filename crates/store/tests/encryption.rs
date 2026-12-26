use std::{fs, path::Path};

use tetherless_store::{Error, open};

const SECRET: &str = "a very recognisable secret message";

fn write_secret(dir: &Path, passphrase: Option<&str>) {
    let db = open(dir, passphrase).unwrap();
    db.execute("INSERT INTO meta VALUES ('test', ?1)", [SECRET.as_bytes()])
        .unwrap();
}

fn read_secret(dir: &Path, passphrase: Option<&str>) -> Result<Vec<u8>, Error> {
    let db = open(dir, passphrase)?;
    Ok(
        db.query_row("SELECT value FROM meta WHERE name = 'test'", [], |r| {
            r.get(0)
        })?,
    )
}

fn contains(dir: &Path, needle: &[u8]) -> bool {
    fs::read_dir(dir).unwrap().any(|f| {
        let bytes = fs::read(f.unwrap().path()).unwrap();
        bytes.windows(needle.len()).any(|w| w == needle)
    })
}

#[test]
#[cfg(windows)]
fn files_hide_their_contents() {
    let dir = tempfile::tempdir().unwrap();
    write_secret(dir.path(), None);
    assert_eq!(read_secret(dir.path(), None).unwrap(), SECRET.as_bytes());
    let unexpected = read_secret(dir.path(), Some("typed anyway"));
    assert!(matches!(unexpected, Err(Error::NoPassphrase)));
    assert!(!contains(dir.path(), SECRET.as_bytes()));
    assert!(
        !contains(dir.path(), b"SQLite format 3"),
        "even the file type is hidden"
    );
    assert!(!contains(dir.path(), b"messages"), "table names are hidden");

    // Control: the search does find text in an ordinary file.
    fs::write(dir.path().join("plain"), SECRET).unwrap();
    assert!(contains(dir.path(), SECRET.as_bytes()));
}

#[test]
fn passphrase_is_required_when_set() {
    let dir = tempfile::tempdir().unwrap();
    write_secret(dir.path(), Some("correct horse"));
    assert!(read_secret(dir.path(), Some("correct horse")).is_ok());
    assert!(matches!(
        read_secret(dir.path(), Some("wrong")),
        Err(Error::Locked)
    ));
    assert!(matches!(
        read_secret(dir.path(), None),
        Err(Error::PassphraseNeeded)
    ));
}

#[test]
fn a_lost_key_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    write_secret(dir.path(), Some("p"));
    fs::remove_file(dir.path().join("profile.key")).unwrap();
    assert!(matches!(open(dir.path(), Some("p")), Err(Error::BadKey)));
    assert!(!dir.path().join("profile.key").exists());
}

#[test]
fn a_planted_wal_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write_secret(dir.path(), Some("p"));
    let wal = dir.path().join("profile.db-wal");
    assert!(!wal.exists(), "we never make one");
    fs::write(&wal, b"crafted").unwrap();
    assert!(matches!(
        open(dir.path(), Some("p")),
        Err(Error::UnexpectedWal)
    ));
}

/// Profiles made before some columns existed still open, and gain them.
#[test]
fn a_profile_from_an_older_version_is_updated() {
    let dir = tempfile::tempdir().unwrap();
    let db = tetherless_store::open(dir.path(), None).unwrap();
    db.execute_batch(
        "DROP INDEX posts_by_author;
         ALTER TABLE posts DROP COLUMN author;
         ALTER TABLE answered DROP COLUMN lacking;
         ALTER TABLE requests DROP COLUMN lacking;
         INSERT INTO answered VALUES (x'01', x'02', 3);
         INSERT INTO requests VALUES (x'01', x'02');
         INSERT INTO posts (id, step, received, state) VALUES (x'01', x'02', 3, 1);",
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let db = tetherless_store::open(dir.path(), None).unwrap();
        let old: bool = db
            .query_row("SELECT author IS NULL FROM posts", [], |r| r.get(0))
            .unwrap();
        assert!(old);
        for table in ["answered", "requests"] {
            let lacking = format!("SELECT lacking FROM {table}");
            let lacking: i64 = db.query_row(&lacking, [], |r| r.get(0)).unwrap();
            assert_eq!(lacking, 0, "{table}");
        }
    }
}

/// The power can go while the key is being saved. It only counts once it is complete.
#[test]
fn a_key_that_was_only_half_saved_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("profile.key.new"), b"half").unwrap();
    write_secret(dir.path(), Some("correct horse"));
    assert!(read_secret(dir.path(), Some("correct horse")).is_ok());
    assert!(!dir.path().join("profile.key.new").exists());
}
