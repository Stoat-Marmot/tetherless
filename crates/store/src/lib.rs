//! The encrypted database. Everything a profile saves goes through here.

mod key;
mod mark;

use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

use openmls_sqlite_storage::{Codec, SqliteStorageProvider};
use rusqlite::Connection;

pub use mark::{Mark, Marks, lock};
pub use rusqlite;

const DATABASE: &str = "profile.db";
const KEY: &str = "profile.key";
const NEW_KEY: &str = "profile.key.new";
/// We never use write-ahead logging, so this file should not exist.
const WAL: &str = "profile.db-wal";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the profile files could not be read or written")]
    Io(#[from] std::io::Error),
    #[error("the database failed")]
    Database(#[from] rusqlite::Error),
    #[error("the database could not be prepared")]
    Migration,
    #[error("the passphrase is wrong, or this profile belongs to another Windows account")]
    Locked,
    #[error("this profile needs a passphrase")]
    PassphraseNeeded,
    #[error("this profile has no passphrase, so it cannot be opened with one")]
    NoPassphrase,
    #[error("the database key is missing or damaged")]
    BadKey,
    #[error("an unexpected {WAL} file is next to the profile, so it may have been tampered with")]
    UnexpectedWal,
    #[error("the database library was built without encryption")]
    NotEncrypted,
    #[error("this profile, or a copy of it, is already open")]
    InUse,
    #[error("could not check whether this profile is an old copy")]
    Mark,
}

/// Encodes MLS state. JSON because OpenMLS tests its storage format with it.
#[derive(Default)]
pub struct Json;

impl Codec for Json {
    type Error = serde_json::Error;

    fn to_vec<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, Self::Error> {
        serde_json::to_vec(value)
    }

    fn from_slice<T: serde::de::DeserializeOwned>(slice: &[u8]) -> Result<T, Self::Error> {
        serde_json::from_slice(slice)
    }
}

/// MLS storage inside the same database, so both change in one transaction.
pub type MlsStorage<'a> = SqliteStorageProvider<Json, &'a Connection>;

pub fn mls_storage(db: &Connection) -> MlsStorage<'_> {
    SqliteStorageProvider::new(db)
}

/// Throws away unused joining keys, so nobody can add us with one that an old copy already used.
pub fn forget_key_packages(db: &Connection) -> Result<(), Error> {
    db.execute("DELETE FROM openmls_key_packages", [])?;
    Ok(())
}

/// Adds what profiles made by older versions lack.
fn add_columns(db: &Connection) -> Result<(), Error> {
    for (table, column, kind) in [
        ("posts", "author", "BLOB"),
        ("answered", "lacking", "INTEGER NOT NULL DEFAULT 0"),
        ("requests", "lacking", "INTEGER NOT NULL DEFAULT 0"),
        ("contacts", "since", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let missing: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1))
             AND NOT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, column],
            |r| r.get(0),
        )?;
        if missing {
            db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
    }
    Ok(())
}

/// Opens a profile, creating it if the folder has none.
pub fn open(folder: &Path, passphrase: Option<&str>) -> Result<Connection, Error> {
    fs::create_dir_all(folder)?;
    let (database, key_file) = (folder.join(DATABASE), folder.join(KEY));
    let key = if key_file.exists() {
        key::unlock(&fs::read(&key_file)?, passphrase)?
    } else if database.exists() {
        // Never replace a lost key. The existing database would become unreadable.
        return Err(Error::BadKey);
    } else {
        let (key, sealed) = key::create(passphrase)?;
        // The database is saved safely from the start, and is useless without this. So the key must
        // not be lost, or only half saved, if the power goes.
        let new = folder.join(NEW_KEY);
        let mut file = File::create(&new)?;
        file.write_all(&sealed)?;
        file.sync_all()?;
        drop(file);
        fs::rename(new, &key_file)?;
        #[cfg(not(windows))]
        File::open(folder)?.sync_all()?;
        key
    };

    // SQLite before 3.54 can expose leftover memory through a crafted WAL file (CVE-2026-119375).
    // No released openmls_sqlite_storage works with the fixed version yet.
    if folder.join(WAL).try_exists()? {
        return Err(Error::UnexpectedWal);
    }
    let mut db = Connection::open(database)?;
    db.pragma_update(None, "key", key.as_pragma().as_str())?;
    // Plain SQLite ignores the key without complaint, so make sure this is SQLCipher.
    let version: Option<String> = db.query_row("PRAGMA cipher_version", [], |r| r.get(0)).ok();
    if version.is_none_or(|v| v.is_empty()) {
        return Err(Error::NotEncrypted);
    }
    db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|_| Error::Locked)?;
    // Overwrite deleted rows, so used-up message keys do not linger in free pages.
    db.pragma_update(None, "secure_delete", "ON")?;
    // Reuses one journal file, because creating and deleting it for every save is slow.
    db.query_row("PRAGMA journal_mode = TRUNCATE", [], |_| Ok(()))?;
    db.pragma_update(None, "temp_store", "MEMORY")?;
    db.pragma_update(None, "foreign_keys", "ON")?;

    SqliteStorageProvider::<Json, _>::new(&mut db)
        .run_migrations()
        .map_err(|_| Error::Migration)?;
    add_columns(&db)?;
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(db)
}
