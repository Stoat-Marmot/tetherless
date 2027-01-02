//! Brings profiles from older versions of the app up to date.
//!
//! Each upgrade is one transaction, with the new format number in it. So if the power goes, or the
//! disk is full, the profile is as it was and the older version can still open it.

use rusqlite::{Connection, TransactionBehavior};

use crate::Error;

/// How long a public key and a signature are in the log. There is only one kind so far.
const KEY: usize = 1312;
const SIGNATURE: usize = 2420;

/// Format 3 says how long the header of each step is, and marks messages that we can only show in
/// part.
pub fn from_2(db: &mut Connection) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    change_2(&tx)?;
    Ok(tx.commit()?)
}

/// Format 4 may have steps that add someone back with their request. Nothing else is different, but
/// the older version would call such a profile damaged.
pub fn from_3(db: &Connection) -> Result<(), Error> {
    Ok(db.pragma_update(None, "user_version", 4)?)
}

/// Format 5 says which channel each message is in. Everything from before is in the one that every
/// group has.
pub fn from_4(db: &mut Connection) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    const GENERAL: &str = "channel BLOB NOT NULL DEFAULT x'00000000000000000000000000000000'";
    if has_table(&tx, "messages")? {
        tx.execute_batch(&format!(
            "ALTER TABLE messages ADD COLUMN {GENERAL};
             ALTER TABLE messages ADD COLUMN more BLOB;"
        ))?;
    }
    if has_table(&tx, "follows")? {
        tx.execute_batch(&format!("ALTER TABLE follows ADD COLUMN {GENERAL}"))?;
    }
    // They are made again with the channel in front.
    tx.execute_batch(
        "DROP INDEX IF EXISTS messages_by_place;
         DROP INDEX IF EXISTS messages_newest;
         DROP INDEX IF EXISTS messages_late;",
    )?;
    tx.pragma_update(None, "user_version", 5)?;
    Ok(tx.commit()?)
}

/// Format 6 says which messages are for the person whose profile this is, and shows what the older
/// version could only keep. What that one has read does not count as being for them.
pub fn from_5(db: &mut Connection) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if has_table(&tx, "messages")? {
        tx.execute_batch(
            "ALTER TABLE messages ADD COLUMN for_me INTEGER NOT NULL DEFAULT 0;
             UPDATE messages SET partly = 0 WHERE partly = 1 AND more IS NOT NULL;",
        )?;
    }
    tx.pragma_update(None, "user_version", 6)?;
    Ok(tx.commit()?)
}

/// Format 7 may say that the person left the group. Nothing else is different, but the older version
/// would go on as if they had not.
pub fn from_6(db: &Connection) -> Result<(), Error> {
    Ok(db.pragma_update(None, "user_version", 7)?)
}

/// Format 8 may have steps in which a profile moved to another PC. Nothing else is different, but the
/// older version would call such a profile damaged.
pub fn from_7(db: &Connection) -> Result<(), Error> {
    Ok(db.pragma_update(None, "user_version", 8)?)
}

/// The older version may have been cut off at its very first start, before it made its tables.
fn has_table(tx: &Connection, table: &str) -> Result<bool, Error> {
    let count = "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1";
    Ok(tx.query_row(count, [table], |r| r.get::<_, i64>(0))? > 0)
}

fn change_2(tx: &Connection) -> Result<(), Error> {
    if has_table(tx, "messages")? {
        tx.execute_batch("ALTER TABLE messages ADD COLUMN partly INTEGER NOT NULL DEFAULT 0")?;
    }
    if has_table(tx, "steps")? {
        let numbers: Vec<i64> = tx
            .prepare("SELECT seq FROM steps")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut read = tx.prepare("SELECT signed FROM steps WHERE seq = ?1")?;
        let mut write = tx.prepare("UPDATE steps SET signed = ?2 WHERE seq = ?1")?;
        for number in numbers {
            let old: Vec<u8> = read.query_row([number], |r| r.get(0))?;
            let new = with_length(&old).ok_or(Error::Upgrade)?;
            write.execute((number, new))?;
        }
    }
    Ok(tx.pragma_update(None, "user_version", 3)?)
}

/// Puts the length of the header in front. What was signed stays the same, byte for byte.
fn with_length(signed: &[u8]) -> Option<Vec<u8>> {
    let length = |n: usize| postcard::to_allocvec(&n).ok();
    let (key, signature) = (length(KEY)?, length(SIGNATURE)?);
    let header = signed
        .len()
        .checked_sub(key.len() + KEY + signature.len() + SIGNATURE)?;
    let after = &signed[header..];
    let sound = after.starts_with(&key) && after[key.len() + KEY..].starts_with(&signature);
    let mut new = sound.then(|| length(header))??;
    new.extend(signed);
    Some(new)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use tempfile::TempDir;

    use super::*;
    use crate::{DATABASE, FORMAT, KEY as KEY_FILE, NEW_DATABASE, Profile, connect, key, open};

    const HEADER: [u8; 300] = [5; 300];

    /// As they were: a header, then a key and a signature, each with its length.
    fn old_step() -> Vec<u8> {
        let rest = postcard::to_allocvec(&(vec![1u8; KEY], vec![2u8; SIGNATURE])).unwrap();
        [&HEADER[..], &rest].concat()
    }

    /// Makes a profile what version 2 of the format had.
    fn undo(db: &Connection, step: &[u8]) {
        db.execute("DELETE FROM steps", []).unwrap();
        for id in 0..50 {
            db.execute(
                "INSERT INTO steps (id, signed) VALUES (?1, ?2)",
                ([id; 32], step),
            )
            .unwrap();
        }
        undo_channels(db);
        db.execute_batch(
            "ALTER TABLE messages DROP COLUMN partly; DROP TABLE later_steps;
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }

    /// Makes a profile what version 7 of the format had.
    fn undo_moves(db: &Connection) {
        db.execute_batch("DROP TABLE moves; PRAGMA user_version = 7;")
            .unwrap();
    }

    /// Makes a profile what version 6 of the format had.
    fn undo_leaves(db: &Connection) {
        undo_moves(db);
        db.execute_batch("DROP TABLE leaves; PRAGMA user_version = 6;")
            .unwrap();
    }

    /// Makes a profile what version 5 of the format had.
    fn undo_for_me(db: &Connection) {
        undo_leaves(db);
        db.execute_batch(
            "DROP INDEX messages_for_me; ALTER TABLE messages DROP COLUMN for_me;
             PRAGMA user_version = 5;",
        )
        .unwrap();
    }

    /// Makes a profile what version 4 of the format had.
    fn undo_channels(db: &Connection) {
        undo_for_me(db);
        db.execute_batch(
            "DROP INDEX messages_by_place; DROP INDEX messages_newest; DROP INDEX messages_late;
             DROP INDEX messages_by_channel;
             ALTER TABLE messages DROP COLUMN channel; ALTER TABLE messages DROP COLUMN more;
             ALTER TABLE follows DROP COLUMN channel; DROP TABLE channels;
             CREATE INDEX messages_by_place ON messages (at, turn, sent, tag);
             CREATE INDEX messages_newest ON messages (at, turn, sent, tag) WHERE newest = 1;
             CREATE INDEX messages_late ON messages (at, turn, sent, tag) WHERE late = 1;
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }

    /// What the tables and indexes look like, without the order of the columns.
    fn shape(db: &Connection) -> Vec<(String, String)> {
        db.prepare(
            "SELECT m.name, c.name || c.type || c.\"notnull\" || coalesce(c.dflt_value, '')
             FROM sqlite_master m JOIN pragma_table_info(m.name) c WHERE m.type = 'table'
             UNION ALL SELECT name, sql FROM sqlite_master WHERE type = 'index' AND sql NOT NULL
             ORDER BY 1, 2",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn messages_from_before_channels_are_in_the_first_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path(), Some("p")).unwrap();
        let new = shape(&db);
        undo_channels(&db);
        assert_ne!(shape(&db), new);
        db.execute_batch(
            "INSERT INTO messages (author, id, sent, text, tag, at, turn, arrived)
             VALUES (x'01', x'02', 5, 'kept', x'03', 5, 0, 6);
             INSERT INTO follows VALUES (x'04', x'03');",
        )
        .unwrap();
        drop(db);
        for _ in 0..2 {
            let db = open(dir.path(), Some("p")).unwrap();
            assert_eq!(shape(&db), new);
            let kept = "SELECT text FROM messages JOIN follows USING (tag, channel)
                        WHERE channel = zeroblob(16) AND more IS NULL AND before = x'04'";
            let text: String = db.query_row(kept, [], |r| r.get(0)).unwrap();
            assert_eq!(text, "kept");
        }
    }

    #[test]
    fn answers_and_mentions_that_were_only_kept_are_shown() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path(), Some("p")).unwrap();
        let new = shape(&db);
        undo_for_me(&db);
        assert_ne!(shape(&db), new);
        db.execute_batch(
            "INSERT INTO messages (author, id, sent, text, tag, at, turn, arrived, partly, more)
             VALUES (x'01', x'02', 5, 'read', x'03', 5, 0, 6, 1, x'00'),
                    (x'01', x'03', 5, 'label', x'04', 5, 0, 6, 1, NULL);",
        )
        .unwrap();
        drop(db);
        for _ in 0..2 {
            let db = open(dir.path(), Some("p")).unwrap();
            assert_eq!(shape(&db), new);
            let partly = "SELECT group_concat(text || partly || for_me) FROM messages";
            let found: String = db.query_row(partly, [], |r| r.get(0)).unwrap();
            assert_eq!(found, "read00,label10");
        }
    }

    fn old_profile(step: &[u8]) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        undo(&open(dir.path(), Some("p")).unwrap(), step);
        dir
    }

    fn assert_up_to_date(folder: &Path, passphrase: &str) {
        let new = [&[172, 2][..], &old_step()].concat();
        for _ in 0..2 {
            let db = open(folder, Some(passphrase)).unwrap();
            let format: i64 = db
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(format, FORMAT);
            let count = "SELECT count(*) FROM steps WHERE signed = ?1";
            let right: i64 = db.query_row(count, [&new], |r| r.get(0)).unwrap();
            assert_eq!(right, 50);
            db.execute_batch("SELECT partly FROM messages; SELECT id FROM later_steps")
                .unwrap();
        }
    }

    #[test]
    fn an_older_profile_is_brought_up_to_date() {
        assert_up_to_date(old_profile(&old_step()).path(), "p");
    }

    #[test]
    fn a_profile_of_format_6_has_room_for_those_who_leave() {
        let dir = tempfile::tempdir().unwrap();
        undo_leaves(&open(dir.path(), Some("p")).unwrap());
        for _ in 0..2 {
            let db = open(dir.path(), Some("p")).unwrap();
            let both =
                "SELECT user_version, (SELECT count(*) FROM leaves) FROM pragma_user_version";
            let found: (i64, i64) = db
                .query_row(both, [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(found, (FORMAT, 0));
        }
    }

    #[test]
    fn a_profile_of_format_3_keeps_its_log_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path(), Some("p")).unwrap();
        db.execute(
            "INSERT INTO steps (id, signed) VALUES (?1, ?2)",
            ([1; 32], [2; 9]),
        )
        .unwrap();
        undo_channels(&db);
        db.pragma_update(None, "user_version", 3).unwrap();
        drop(db);
        for _ in 0..2 {
            let db = open(dir.path(), Some("p")).unwrap();
            let count = "SELECT user_version FROM pragma_user_version, steps WHERE signed = ?1";
            let format: i64 = db.query_row(count, [[2; 9]], |r| r.get(0)).unwrap();
            assert_eq!(format, FORMAT);
        }
    }

    #[test]
    fn a_profile_of_format_7_can_note_moves() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(dir.path(), Some("p")).unwrap();
        let new = shape(&db);
        undo_moves(&db);
        drop(db);
        for _ in 0..2 {
            let db = open(dir.path(), Some("p")).unwrap();
            assert_eq!(shape(&db), new);
            let format: i64 = db
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(format, FORMAT);
        }
    }

    /// Part of the change is on the disk already, but the end never came.
    #[test]
    fn an_upgrade_that_was_cut_off_starts_again() {
        let dir = old_profile(&old_step());
        let key = key::unlock(&fs::read(dir.path().join(KEY_FILE)).unwrap(), Some("p")).unwrap();
        let before = fs::read(dir.path().join(DATABASE)).unwrap();
        let mut db = connect(dir.path(), DATABASE, &key, false).unwrap();
        // Writes each page at once, as it would with a large profile.
        db.execute_batch("PRAGMA cache_size = 1; PRAGMA cache_spill = 1")
            .unwrap();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        change_2(&tx).unwrap();
        let cut_off = tempfile::tempdir().unwrap();
        for name in [DATABASE, "profile.db-journal", KEY_FILE] {
            fs::copy(dir.path().join(name), cut_off.path().join(name)).unwrap();
        }
        drop(tx);
        let half = fs::read(cut_off.path().join(DATABASE)).unwrap();
        assert!(half != before, "nothing was written yet");
        assert_up_to_date(cut_off.path(), "p");
    }

    /// The older version must still be able to open it.
    #[test]
    fn an_upgrade_that_fails_changes_nothing() {
        let mut odd = old_step();
        odd[HEADER.len()] ^= 1;
        for step in [odd, vec![1, 2, 3]] {
            let dir = old_profile(&step);
            let before = fs::read(dir.path().join(DATABASE)).unwrap();
            for _ in 0..2 {
                let opened = open(dir.path(), Some("p"));
                assert!(matches!(opened, Err(Error::Upgrade)));
            }
            assert!(before == fs::read(dir.path().join(DATABASE)).unwrap());
        }
    }

    /// It wrote the number of its format first, and then made its tables one by one.
    #[test]
    fn a_profile_that_was_cut_off_at_its_first_start_is_finished() {
        let table = "CREATE TABLE steps (seq INTEGER PRIMARY KEY, id BLOB NOT NULL UNIQUE,
                     signed BLOB NOT NULL, payload BLOB)";
        for tables in ["", table] {
            let dir = tempfile::tempdir().unwrap();
            let (key, sealed) = key::create(Some("p")).unwrap();
            crate::save_key(dir.path(), &sealed).unwrap();
            let db = connect(dir.path(), DATABASE, &key, true).unwrap();
            db.pragma_update(None, "user_version", 2).unwrap();
            db.execute_batch(tables).unwrap();
            drop(db);
            let db = open(dir.path(), Some("p")).unwrap();
            db.execute_batch("SELECT partly FROM messages; SELECT id FROM later_steps")
                .unwrap();
        }
    }

    /// The older version saved the new key, and was closed before the database took its place.
    #[test]
    fn a_passphrase_change_from_before_the_update_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        drop(open(dir.path(), Some("p")).unwrap());
        let profile = Profile::claim(dir.path()).unwrap();
        profile.change_passphrase(Some("p"), Some("new")).unwrap();
        drop(profile);
        let key = fs::read(dir.path().join(KEY_FILE)).unwrap();
        let key = key::unlock(&key, Some("new")).unwrap();
        undo(
            &connect(dir.path(), NEW_DATABASE, &key, false).unwrap(),
            &old_step(),
        );
        assert_up_to_date(dir.path(), "new");
        assert!(!dir.path().join(NEW_DATABASE).exists());
    }
}
