//! The encrypted database. Everything a profile saves goes through here.

mod backup;
mod key;
mod mark;
mod profile;
mod upgrade;

use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    sync::Once,
};

use openmls_sqlite_storage::{Codec, SqliteStorageProvider};
use rusqlite::{Connection, ErrorCode, OpenFlags};

pub use backup::{Copied, copy_for_backup};
use key::DatabaseKey;
pub use mark::{Mark, Marks, lock};
pub use profile::{Held, Needs, Profile};
pub use rusqlite;

/// Goes up when saved data changes in a way that other versions of the app cannot use.
const FORMAT: i64 = 8;
/// The oldest one we can bring up to date. See `upgrade`.
const OLDEST: i64 = 2;
const DATABASE: &str = "profile.db";
const KEY: &str = "profile.key";
const NEW_KEY: &str = "profile.key.new";
/// The database again, locked with the next key.
const NEW_DATABASE: &str = "profile.db.new";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the profile files could not be read or written")]
    Io(#[from] std::io::Error),
    #[error("the database failed")]
    Database(#[from] rusqlite::Error),
    #[error("this profile could not be brought up to date, so nothing in it was changed")]
    Upgrade,
    #[error("the database could not be prepared")]
    Migration,
    #[error(
        "the passphrase is wrong, or this profile is damaged or belongs to another Windows account"
    )]
    Locked,
    #[error("this profile is damaged, so it cannot be read")]
    Damaged,
    #[error("this profile needs a passphrase")]
    PassphraseNeeded,
    #[error("this profile has no passphrase, so it cannot be opened with one")]
    NoPassphrase,
    #[error("the database key is missing or damaged")]
    BadKey,
    #[error("the newly locked copy could not be read back, so nothing was changed")]
    BadCopy,
    #[error("this file is not a Tetherless backup")]
    NotABackup,
    #[error("this backup was made by a newer version of the app. Update to open it")]
    NewerBackup,
    #[error("that is not the passphrase of this backup")]
    WrongBackupPassphrase,
    #[error("this backup is damaged, so nothing was taken from it")]
    BadBackup,
    #[error("there is a profile here already")]
    NotEmpty,
    #[error("an unexpected -wal file is next to the profile, so it may have been tampered with")]
    UnexpectedWal,
    #[error(
        "this profile was made by an older test version, which can still open it. This version needs a new profile"
    )]
    OldFormat,
    #[error("this profile was made by a newer version of the app. Update to open it")]
    NewerFormat,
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

/// Empties every table except these. What was in them is overwritten. The database goes on numbering
/// messages where it was.
pub fn empty_all_but(db: &Connection, keep: &[&str]) -> Result<(), Error> {
    let find = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                AND name != 'openmls_sqlite_storage_migrations'";
    let mut find = db.prepare(find)?;
    let tables: Vec<String> = find
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for table in tables.iter().filter(|t| !keep.contains(&t.as_str())) {
        db.execute(&format!("DELETE FROM \"{table}\""), [])?;
    }
    Ok(())
}

/// Opens a profile, creating it if the folder has none.
pub fn open(folder: &Path, passphrase: Option<&str>) -> Result<Connection, Error> {
    open_or_make(folder, passphrase, true)
}

fn open_or_make(folder: &Path, passphrase: Option<&str>, waits: bool) -> Result<Connection, Error> {
    fs::create_dir_all(folder)?;
    profile::finish_wipe(folder)?;
    let (database, key_file) = (folder.join(DATABASE), folder.join(KEY));
    let key = if key_file.exists() {
        key::unlock(&fs::read(&key_file)?, passphrase)?
    } else if database.exists() {
        // Never replace a lost key. The existing database would become unreadable.
        return Err(Error::BadKey);
    } else {
        let (key, sealed) = key::create(passphrase)?;
        save_key(folder, &sealed)?;
        sync_folder(folder)?;
        key
    };
    open_with(folder, &key, waits)
}

/// The database is saved safely from the start, and is useless without this. So the key must not be
/// lost, or only half saved, if the power goes.
fn save_key(folder: &Path, sealed: &[u8]) -> Result<(), Error> {
    let new = folder.join(NEW_KEY);
    let mut file = File::create(&new)?;
    file.write_all(sealed)?;
    file.sync_all()?;
    drop(file);
    Ok(profile::patiently(|| fs::rename(&new, folder.join(KEY)))?)
}

/// Makes sure that files which were renamed or deleted stay so if the power goes. Windows has no way
/// to ask for this, but keeps such changes in order.
fn sync_folder(folder: &Path) -> Result<(), Error> {
    #[cfg(not(windows))]
    File::open(folder)?.sync_all()?;
    #[cfg(windows)]
    let _ = folder;
    Ok(())
}

/// Opens one database file, but reads nothing from it yet.
fn connect(folder: &Path, name: &str, key: &DatabaseKey, make: bool) -> Result<Connection, Error> {
    // SQLite before 3.54 can expose leftover memory through a crafted WAL file (CVE-2026-119375).
    // No released openmls_sqlite_storage works with the fixed version yet. We never use write-ahead
    // logging, so this file should not exist.
    if folder.join(format!("{name}-wal")).try_exists()? {
        return Err(Error::UnexpectedWal);
    }
    // The first one to open makes SQLite ready, but others may go on before its encryption is. They
    // would then fail, so they wait here.
    static READY: Once = Once::new();
    READY.call_once(|| drop(Connection::open_in_memory()));
    let mut flags = OpenFlags::default();
    flags.set(OpenFlags::SQLITE_OPEN_CREATE, make);
    let db = Connection::open_with_flags(folder.join(name), flags)?;
    db.pragma_update(None, "key", key.as_pragma().as_str())?;
    // Plain SQLite ignores the key without complaint, so make sure this is SQLCipher.
    let version: Option<String> = db.query_row("PRAGMA cipher_version", [], |r| r.get(0)).ok();
    if version.is_none_or(|v| v.is_empty()) {
        return Err(Error::NotEncrypted);
    }
    Ok(db)
}

/// `waits` is whether each save is safely on the disk before we go on. Only tests may do without.
fn open_with(folder: &Path, key: &DatabaseKey, waits: bool) -> Result<Connection, Error> {
    profile::finish_change(folder, key)?;
    let mut db = connect(folder, DATABASE, key, true)?;
    let tables: i64 = db
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
        .map_err(|e| match e.sqlite_error_code() {
            // The key was right, or we would not have it.
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => Error::Damaged,
            _ => e.into(),
        })?;
    // Before anything is changed, so the version that made it can still use it.
    let format: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match format {
        OLDEST..=FORMAT => {}
        0 if tables == 0 => db.pragma_update(None, "user_version", FORMAT)?,
        i64::MIN..OLDEST => return Err(Error::OldFormat),
        _ => return Err(Error::NewerFormat),
    }
    // Before the tables are made, since that saves hundreds of times.
    db.pragma_update(None, "synchronous", if waits { "FULL" } else { "OFF" })?;
    // Overwrite deleted rows, so used-up message keys do not linger in free pages.
    db.pragma_update(None, "secure_delete", "ON")?;
    // Reuses one journal file, because creating and deleting it for every save is slow.
    db.query_row("PRAGMA journal_mode = TRUNCATE", [], |_| Ok(()))?;
    db.pragma_update(None, "temp_store", "MEMORY")?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    if format == OLDEST {
        upgrade::from_2(&mut db)?;
    }
    if format <= 3 && format != 0 {
        upgrade::from_3(&db)?;
    }
    if (OLDEST..=4).contains(&format) {
        upgrade::from_4(&mut db)?;
    }
    if (OLDEST..=5).contains(&format) {
        upgrade::from_5(&mut db)?;
    }
    if (OLDEST..=6).contains(&format) {
        upgrade::from_6(&db)?;
    }
    if (OLDEST..FORMAT).contains(&format) {
        upgrade::from_7(&db)?;
    }

    SqliteStorageProvider::<Json, _>::new(&mut db)
        .run_migrations()
        .map_err(|_| Error::Migration)?;
    db.execute_batch(include_str!("schema.sql"))?;
    profile::forget_unfinished(folder);
    let _ = profile::remove(folder, backup::COPY);
    Ok(db)
}
