//! What can be done with a profile as a whole: changing its passphrase and deleting it.
//!
//! The power can go between any two lines, so each of these has one moment at which it counts. Before
//! that, nothing has changed. After it, the next start finishes the rest.

use std::{
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    thread::sleep,
    time::Duration,
};

use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};

use crate::{
    DATABASE, Error, FORMAT, KEY, NEW_DATABASE, NEW_KEY, OLDEST,
    backup::COPY,
    connect,
    key::{self, DatabaseKey},
    lock,
    mark::Lock,
    open_or_make, open_with, save_key, sync_folder,
};

/// Its presence means that the profile is being deleted.
const WIPE: &str = "profile.wipe";

/// What it takes to open a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// There is none yet, so they can still choose.
    Choice,
    Nothing,
    Passphrase,
}

/// A profile's folder. No other app can use it while this exists.
pub struct Profile {
    folder: PathBuf,
    only_one: Arc<Lock>,
    waits: bool,
}

/// Goes with an open database. Until it is dropped, the profile cannot be changed, deleted or opened
/// again. Something saved in the meantime would be lost, and message keys could be used twice.
pub struct Held {
    _only_one: Arc<Lock>,
}

impl Profile {
    /// Fails if it is open already.
    pub fn claim(folder: &Path) -> Result<Self, Error> {
        Ok(Self {
            folder: folder.into(),
            only_one: Arc::new(lock(folder, "profile.lock")?),
            waits: true,
        })
    }

    /// Whether someone has made one in this folder, without making anything there.
    pub fn is_in(folder: &Path) -> bool {
        folder.join(KEY).exists() || folder.join(DATABASE).exists()
    }

    /// Makes saves quick, from the making of the profile on. A power cut could then damage it, so the
    /// real app is built without this.
    #[cfg(feature = "test-disk")]
    pub fn never_wait_for_the_disk(mut self) -> Self {
        self.waits = false;
        self
    }

    pub fn needs(&self) -> Result<Needs, Error> {
        finish_wipe(&self.folder)?;
        let key = self.folder.join(KEY);
        if key.try_exists()? {
            return Ok(match key::has_passphrase(&fs::read(key)?)? {
                true => Needs::Passphrase,
                false => Needs::Nothing,
            });
        }
        match self.folder.join(DATABASE).try_exists()? {
            true => Err(Error::BadKey),
            false => Ok(Needs::Choice),
        }
    }

    /// Whether this passphrase, or none, opens it.
    pub fn check(&self, passphrase: Option<&str>) -> Result<(), Error> {
        self.unlock(passphrase).map(drop)
    }

    fn unlock(&self, passphrase: Option<&str>) -> Result<DatabaseKey, Error> {
        key::unlock(&fs::read(self.folder.join(KEY))?, passphrase)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub(crate) fn closed(&self) -> Result<(), Error> {
        match Arc::strong_count(&self.only_one) {
            1 => Ok(()),
            _ => Err(Error::InUse),
        }
    }

    /// Opens it, creating it if there is none.
    pub fn open(&self, passphrase: Option<&str>) -> Result<(Connection, Held), Error> {
        self.closed()?;
        let held = Held {
            _only_one: self.only_one.clone(),
        };
        Ok((open_or_make(&self.folder, passphrase, self.waits)?, held))
    }

    /// Sets, changes or takes away the passphrase, and the database key with it. Someone who has an
    /// old key file and knows its passphrase can then only read old copies.
    ///
    /// If this fails, the profile is as it was. If it works, only `new` opens it, and the next `open`
    /// puts the new database in the old one's place.
    pub fn change_passphrase(&self, current: Option<&str>, new: Option<&str>) -> Result<(), Error> {
        self.closed()?;
        let key = self.unlock(current)?;
        let db = open_with(&self.folder, &key, self.waits)?;
        let (key, sealed) = key::create(new)?;
        let changed = copy(&self.folder, &db, &key).and_then(|()| {
            drop(db);
            // It counts from here.
            save_key(&self.folder, &sealed)
        });
        if changed.is_err() {
            forget_unfinished(&self.folder);
        }
        changed
    }

    /// Deletes the profile for good, without needing the passphrase. If this fails or is cut off, the
    /// next start goes on with it.
    ///
    /// Its mark stays. That says nothing about anyone, and without it, an older copy of this profile
    /// could be put back and use message keys twice.
    pub fn wipe(&self) -> Result<(), Error> {
        self.closed()?;
        File::create(self.folder.join(WIPE))?.sync_all()?;
        sync_folder(&self.folder)?;
        finish_wipe(&self.folder)
    }
}

/// Copies the database exactly, page by page, but locked with another key.
pub fn copy(folder: &Path, db: &Connection, key: &DatabaseKey) -> Result<(), Error> {
    forget_unfinished(folder);
    let mut new = connect(folder, NEW_DATABASE, key, true)?;
    // If this is cut off, the whole copy is thrown away.
    new.query_row("PRAGMA journal_mode = OFF", [], |_| Ok(()))?;
    if Backup::new(db, &mut new)?.step(-1)? != StepResult::Done {
        return Err(Error::InUse);
    }
    drop(new);
    check_whole(folder, NEW_DATABASE, key)
}

/// Reads the copy back from the file, since it is about to be the only one.
pub fn check_whole(folder: &Path, name: &str, key: &DatabaseKey) -> Result<(), Error> {
    let new = connect(folder, name, key, false)?;
    let damaged = new.prepare("PRAGMA cipher_integrity_check")?.exists([])?;
    if damaged || !is_whole(&new)? {
        return Err(Error::BadCopy);
    }
    drop(new);
    let file = File::options().write(true).open(folder.join(name))?;
    Ok(file.sync_all()?)
}

/// An empty file also opens, with any key.
fn is_whole(db: &Connection) -> Result<bool, rusqlite::Error> {
    let format: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    // Whoever changed the passphrase may have updated the app before the next start.
    Ok((OLDEST..=FORMAT).contains(&format))
}

/// If the key was changed but the database not yet, puts the new one in place. That also deletes the
/// old one.
pub fn finish_change(folder: &Path, key: &DatabaseKey) -> Result<(), Error> {
    if !folder.join(NEW_DATABASE).try_exists()? {
        return Ok(());
    }
    let new = connect(folder, NEW_DATABASE, key, false)?;
    match is_whole(&new) {
        Ok(true) => {}
        Ok(false) => return Ok(()),
        // Locked with a key that never came to count.
        Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    drop(new);
    // The new key has to be there for good before the old database goes.
    sync_folder(folder)?;
    // SQLite would try to use it to repair the new one.
    remove(folder, &format!("{DATABASE}-journal"))?;
    patiently(|| fs::rename(folder.join(NEW_DATABASE), folder.join(DATABASE)))?;
    sync_folder(folder)
}

/// Deletes what is left of a change that never came to count. The profile works with it there too, so
/// if this fails, the next start tries again.
pub fn forget_unfinished(folder: &Path) {
    for name in [NEW_KEY, NEW_DATABASE] {
        let _ = remove(folder, name);
    }
}

/// Goes on with deleting a profile, if that was begun.
pub fn finish_wipe(folder: &Path) -> Result<(), Error> {
    if !folder.join(WIPE).try_exists()? {
        return Ok(());
    }
    // The keys first. Without them, nobody can read the rest.
    for name in [KEY, NEW_KEY] {
        remove(folder, name)?;
    }
    sync_folder(folder)?;
    for name in [DATABASE, NEW_DATABASE, COPY] {
        for more in ["", "-journal", "-wal", "-shm"] {
            remove(folder, &format!("{name}{more}"))?;
        }
    }
    sync_folder(folder)?;
    remove(folder, WIPE)
}

pub fn remove(folder: &Path, name: &str) -> Result<(), Error> {
    let gone = || match fs::remove_file(folder.join(name)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    };
    Ok(patiently(gone)?)
}

/// On Windows, a virus scanner or a backup can hold a file for a moment.
pub fn patiently(work: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..10 {
        if work().is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    work()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;

    /// The old database is deleted after this, so it must notice.
    #[test]
    fn a_damaged_copy_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        let db = open(at, Some("correct horse")).unwrap();
        let (key, _) = key::create(Some("battery staple")).unwrap();
        copy(at, &db, &key).unwrap();
        check_whole(at, NEW_DATABASE, &key).unwrap();
        let whole = fs::read(at.join(NEW_DATABASE)).unwrap();
        for place in [5000, whole.len() / 2, whole.len() - 1] {
            let mut damaged = whole.clone();
            damaged[place] ^= 1;
            fs::write(at.join(NEW_DATABASE), damaged).unwrap();
            assert!(matches!(
                check_whole(at, NEW_DATABASE, &key),
                Err(Error::BadCopy)
            ));
        }
        fs::write(at.join(NEW_DATABASE), "").unwrap();
        assert!(matches!(
            check_whole(at, NEW_DATABASE, &key),
            Err(Error::BadCopy)
        ));
    }

    #[test]
    fn a_file_that_is_busy_for_a_moment_is_tried_again() {
        let tries = std::cell::Cell::new(0);
        let work = |works_at| {
            tries.set(0);
            patiently(|| {
                tries.set(tries.get() + 1);
                match tries.get() >= works_at {
                    true => Ok(()),
                    false => Err(ErrorKind::PermissionDenied.into()),
                }
            })
        };
        assert!(work(3).is_ok());
        assert_eq!(tries.get(), 3);
        assert!(work(99).is_err(), "not for ever");
    }
}
