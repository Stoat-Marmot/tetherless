//! A whole profile in one file, for another PC. It needs only a passphrase, and no Windows account.
//!
//! The file is a copy of the database, locked with a key of its own. In front of it is that key, locked
//! with the passphrase in the same way as that of a profile. A hash of the whole copy is locked in with
//! it, so nothing in a damaged or changed file is ever read as a database.

use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    Error, FORMAT, KEY, NEW_DATABASE, Needs, OLDEST, Profile, connect,
    key::{self, DatabaseKey},
    profile::{check_whole, copy, forget_unfinished, patiently, remove},
    save_key, sync_folder,
};

/// How every backup starts. The last byte goes up if the rest changes.
const START: [u8; 17] = *b"TetherlessBackup\0";
/// The copy while it is being made, or taken out of a file.
pub const COPY: &str = "profile.db.backup";

/// The key, the hash of the copy and its length.
const SECRET: usize = 32 + 32 + 8;
/// What a passphrase locks is this much longer.
const TAG: usize = 16;

fn seal(
    key: &DatabaseKey,
    hash: [u8; 32],
    length: u64,
    passphrase: &str,
) -> Result<Vec<u8>, Error> {
    let mut secret = Zeroizing::new(Vec::with_capacity(SECRET));
    secret.extend(key.bytes());
    secret.extend(hash);
    secret.extend(length.to_le_bytes());
    let (salt, nonce, sealed) = key::seal_backup(&secret, passphrase)?;
    Ok([&START[..], &salt, &nonce, &sealed].concat())
}

/// A backup whose passphrase was right.
struct Opened {
    file: File,
    key: DatabaseKey,
    hash: [u8; 32],
    length: u64,
}

fn open(from: &Path, passphrase: &str) -> Result<Opened, Error> {
    let mut file = File::open(from)?;
    let mut part = |length: usize| {
        let mut bytes = vec![0; length];
        match file.read_exact(&mut bytes) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(Error::NotABackup),
            done => Ok(done.map(|()| bytes)?),
        }
    };
    let start = part(START.len())?;
    let (name, version) = start.split_at(START.len() - 1);
    if name != &START[..START.len() - 1] {
        return Err(Error::NotABackup);
    }
    if version != &START[START.len() - 1..] {
        return Err(Error::NewerBackup);
    }
    let salt: [u8; 16] = part(16)?.try_into().map_err(|_| Error::NotABackup)?;
    let nonce: [u8; 24] = part(24)?.try_into().map_err(|_| Error::NotABackup)?;
    let secret = key::open_backup(&salt, &nonce, &part(SECRET + TAG)?, passphrase)?;
    let (key, rest) = secret.split_first_chunk().ok_or(Error::BadBackup)?;
    let (hash, rest) = rest.split_first_chunk().ok_or(Error::BadBackup)?;
    let length = u64::from_le_bytes(rest.try_into().map_err(|_| Error::BadBackup)?);
    // Before anything is copied, since what is behind it could fill the disk.
    if file.metadata()?.len().checked_sub(file.stream_position()?) != Some(length) {
        return Err(Error::BadBackup);
    }
    Ok(Opened {
        file,
        key: DatabaseKey::from_bytes(*key),
        hash: *hash,
        length,
    })
}

/// Copies what is left of `from`, and says what it was.
fn pour(from: &mut impl Read, mut to: impl Write) -> Result<([u8; 32], u64), Error> {
    let mut hash = Sha256::new();
    let (mut length, mut part) = (0, vec![0; 1024 * 1024]);
    loop {
        match from.read(&mut part)? {
            0 => return Ok((hash.finalize().into(), length)),
            n => {
                hash.update(&part[..n]);
                to.write_all(&part[..n])?;
                length += n as u64;
            }
        }
    }
}

impl Opened {
    /// Copies the database out of it. Fails if a single byte is not what it was.
    fn pour(&mut self, to: impl Write) -> Result<(), Error> {
        // The file may still grow meanwhile.
        let mut rest = (&mut self.file).take(self.length.saturating_add(1));
        match pour(&mut rest, to)? == (self.hash, self.length) {
            true => Ok(()),
            false => Err(Error::BadBackup),
        }
    }
}

/// Whether this passphrase opens it, and it is whole.
fn check_file(from: &Path, passphrase: &str) -> Result<(), Error> {
    open(from, passphrase)?.pour(std::io::sink())
}

/// Where a file is made before it takes its real name.
fn unfinished(to: &Path) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// A copy of an open profile, next to it, that still has to be written to a file.
pub struct Copied {
    folder: PathBuf,
    /// Kept open, so that it stays this copy even if another one is made.
    file: Option<File>,
    key: DatabaseKey,
}

impl Drop for Copied {
    fn drop(&mut self) {
        self.file = None;
        // It is locked with a key that only the backup has, so it does no harm if it stays for now.
        let _ = remove(&self.folder, COPY);
    }
}

/// Copies an open profile for a backup. `leave_out` takes away what must not be in there.
pub fn copy_for_backup<E: From<Error>>(
    db: &Connection,
    leave_out: impl FnOnce(&Connection) -> Result<(), E>,
) -> Result<Copied, E> {
    let folder = db.path().map(Path::new).and_then(Path::parent);
    let folder = folder.ok_or(Error::BadCopy)?.to_owned();
    remove(&folder, COPY)?;
    let mut copied = Copied {
        folder,
        file: None,
        key: DatabaseKey::new()?,
    };
    let Copied { folder, key, .. } = &copied;
    let mut new = connect(folder, COPY, key, true)?;
    let prepare = |new: &mut Connection| {
        // If this is cut off, the whole copy is thrown away.
        new.query_row("PRAGMA journal_mode = OFF", [], |_| Ok(()))?;
        new.pragma_update(None, "secure_delete", "ON")?;
        match Backup::new(db, new)?.step(-1)? {
            StepResult::Done => Ok(()),
            _ => Err(Error::InUse),
        }
    };
    prepare(&mut new)?;
    leave_out(&new)?;
    drop(new);
    check_whole(folder, COPY, key)?;
    copied.file = Some(File::open(folder.join(COPY)).map_err(Error::from)?);
    Ok(copied)
}

impl Copied {
    /// Writes it to a file that needs only `passphrase`.
    ///
    /// The file only gets its name once it was read back and found whole. If this fails, whatever had
    /// that name before is still there.
    pub fn save(&mut self, to: &Path, passphrase: &str) -> Result<(), Error> {
        let part = unfinished(to);
        let saved = self.write(&part, to, passphrase);
        if saved.is_err() {
            let _ = fs::remove_file(&part);
        }
        saved
    }

    fn write(&mut self, part: &Path, to: &Path, passphrase: &str) -> Result<(), Error> {
        let copy = self.file.as_mut().ok_or(Error::BadCopy)?;
        copy.rewind()?;
        let (hash, length) = pour(copy, std::io::sink())?;
        copy.rewind()?;
        let mut file = File::create(part)?;
        file.write_all(&seal(&self.key, hash, length, passphrase)?)?;
        pour(copy, &mut file)?;
        file.sync_all()?;
        drop(file);
        check_file(part, passphrase).map_err(|_| Error::BadCopy)?;
        patiently(|| fs::rename(part, to))?;
        match to.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => sync_folder(folder),
            _ => Ok(()),
        }
    }
}

impl Profile {
    /// Whether this passphrase opens it, and this version can use all of it. Changes nothing.
    pub fn check_backup(&self, from: &Path, passphrase: &str) -> Result<(), Error> {
        let folder = self.folder();
        fs::create_dir_all(folder)?;
        remove(folder, COPY)?;
        let done = unpack(folder, from, passphrase).map(drop);
        let _ = remove(folder, COPY);
        done
    }

    /// Makes this profile from a backup. `new` is the passphrase it has from now on, if any.
    ///
    /// Only works if there is no profile yet. If it fails or is cut off, there still is none.
    pub fn restore(&self, from: &Path, passphrase: &str, new: Option<&str>) -> Result<(), Error> {
        self.closed()?;
        if self.needs()? != Needs::Choice {
            return Err(Error::NotEmpty);
        }
        let folder = self.folder();
        fs::create_dir_all(folder)?;
        remove(folder, COPY)?;
        let done = take_out(folder, from, passphrase, new);
        let _ = remove(folder, COPY);
        if done.is_err() {
            forget_unfinished(folder);
        }
        done
    }
}

/// Copies the database out of a backup, and opens that copy.
fn unpack(folder: &Path, from: &Path, passphrase: &str) -> Result<Connection, Error> {
    let mut backup = open(from, passphrase)?;
    backup.pour(File::create(folder.join(COPY))?)?;
    let db = connect(folder, COPY, &backup.key, false)?;
    let format: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match format {
        OLDEST..=FORMAT => Ok(db),
        i64::MIN..OLDEST => Err(Error::OldFormat),
        _ => Err(Error::NewerFormat),
    }
}

fn take_out(folder: &Path, from: &Path, passphrase: &str, new: Option<&str>) -> Result<(), Error> {
    let db = unpack(folder, from, passphrase)?;
    // Or someone with the file and its passphrase could also open this profile.
    let (key, sealed) = key::create(new)?;
    copy(folder, &db, &key)?;
    drop(db);
    debug_assert!(!folder.join(KEY).exists() && folder.join(NEW_DATABASE).exists());
    // It counts from here. The next `open` puts the database in its place.
    save_key(folder, &sealed)?;
    sync_folder(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DATABASE, open as open_profile};

    const PASSPHRASE: &str = "correct horse";

    fn profile(text: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let db = open_profile(dir.path(), Some("p")).unwrap();
        let put = "INSERT INTO meta VALUES ('text', ?1), ('secret', x'01')";
        db.execute(put, [text.as_bytes()]).unwrap();
        dir
    }

    fn save(from: &Path, to: &Path) -> Result<(), Error> {
        let db = open_profile(from, Some("p")).unwrap();
        save_backup(&db, to, PASSPHRASE, |db| {
            db.execute("DELETE FROM meta WHERE name = 'secret'", [])?;
            Ok::<_, Error>(())
        })
    }

    fn save_backup<E: From<Error>>(
        db: &Connection,
        to: &Path,
        passphrase: &str,
        leave_out: impl FnOnce(&Connection) -> Result<(), E>,
    ) -> Result<(), E> {
        Ok(copy_for_backup(db, leave_out)?.save(to, passphrase)?)
    }

    fn text(folder: &Path, passphrase: &str) -> (String, i64) {
        let db = open_profile(folder, Some(passphrase)).unwrap();
        let read =
            "SELECT CAST(value AS TEXT), (SELECT count(*) FROM meta) FROM meta WHERE name = 'text'";
        db.query_row(read, [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
    }

    fn files(folder: &Path) -> Vec<String> {
        let names = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = names
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_backup_opens_elsewhere_and_without_what_was_left_out() {
        let (from, out, to) = (
            profile("hello"),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let file = out.path().join("mine.backup");
        save(from.path(), &file).unwrap();
        assert_eq!(files(out.path()), ["mine.backup"]);
        assert!(!from.path().join(COPY).exists());

        let profile = Profile::claim(to.path()).unwrap();
        profile.check_backup(&file, PASSPHRASE).unwrap();
        assert_eq!(profile.needs().unwrap(), Needs::Choice);
        profile.restore(&file, PASSPHRASE, Some("new one")).unwrap();
        // The power may go before it is opened.
        assert_eq!(profile.needs().unwrap(), Needs::Passphrase);
        assert_eq!(text(to.path(), "new one"), ("hello".into(), 1));
        assert!(!to.path().join(COPY).exists() && !to.path().join(NEW_DATABASE).exists());
        assert!(matches!(
            open_profile(to.path(), Some(PASSPHRASE)),
            Err(Error::Locked)
        ));
        // The one it was made from is as it was.
        assert_eq!(text(from.path(), "p"), ("hello".into(), 2));
        // Never in the place of a profile.
        let again = profile.restore(&file, PASSPHRASE, None);
        assert!(matches!(again, Err(Error::NotEmpty)));
    }

    #[test]
    fn nothing_readable_is_in_the_file() {
        let (from, out) = (profile("find these words"), tempfile::tempdir().unwrap());
        let file = out.path().join("b");
        save(from.path(), &file).unwrap();
        let bytes = fs::read(&file).unwrap();
        for words in [&b"find these words"[..], b"SQLite format", b"CREATE TABLE"] {
            assert!(!bytes.windows(words.len()).any(|w| w == words));
        }
        // Two backups with the same passphrase share no key.
        let second = out.path().join("c");
        save(from.path(), &second).unwrap();
        let second = fs::read(&second).unwrap();
        assert_ne!(bytes[START.len()..][..40], second[START.len()..][..40]);
        assert_ne!(
            bytes[START.len() + 40 + SECRET + TAG..][..64],
            second[START.len() + 40 + SECRET + TAG..][..64]
        );
    }

    #[test]
    fn a_wrong_passphrase_or_a_damaged_file_leaves_no_profile() {
        let (from, out) = (profile("hello"), tempfile::tempdir().unwrap());
        let file = out.path().join("b");
        save(from.path(), &file).unwrap();
        let whole = fs::read(&file).unwrap();
        let to = tempfile::tempdir().unwrap();
        let profile = Profile::claim(to.path()).unwrap();
        let refused = |bytes: &[u8], passphrase: &str| {
            fs::write(&file, bytes).unwrap();
            let why = profile.restore(&file, passphrase, None).unwrap_err();
            let check = profile.check_backup(&file, passphrase).unwrap_err();
            assert_eq!(why.to_string(), check.to_string());
            assert_eq!(profile.needs().unwrap(), Needs::Choice);
            let left = files(to.path());
            assert_eq!(left, ["profile.lock"]);
            why
        };
        assert!(matches!(
            refused(&whole, "wrong"),
            Error::WrongBackupPassphrase
        ));
        let flipped = |place: usize| {
            let mut bytes = whole.clone();
            bytes[place] ^= 1;
            bytes
        };
        let secret = START.len() + 40;
        for place in [
            START.len(),
            START.len() + 20,
            secret,
            secret + SECRET + TAG - 1,
        ] {
            // Nobody can tell these from a wrong passphrase.
            assert!(matches!(
                refused(&flipped(place), PASSPHRASE),
                Error::WrongBackupPassphrase
            ));
        }
        for place in [secret + SECRET + TAG, whole.len() / 2, whole.len() - 1] {
            assert!(matches!(
                refused(&flipped(place), PASSPHRASE),
                Error::BadBackup
            ));
        }
        let longer = [&whole[..], &[0]].concat();
        assert!(matches!(refused(&longer, PASSPHRASE), Error::BadBackup));
        // Or a file with much behind it could fill the disk before it is refused.
        fs::write(&file, &longer).unwrap();
        assert!(matches!(open(&file, PASSPHRASE), Err(Error::BadBackup)));
        assert!(matches!(
            refused(&whole[..whole.len() - 1], PASSPHRASE),
            Error::BadBackup
        ));
        for short in [0, 5, START.len(), secret + 3] {
            assert!(matches!(
                refused(&whole[..short], PASSPHRASE),
                Error::NotABackup
            ));
        }
        assert!(matches!(
            refused(&flipped(0), PASSPHRASE),
            Error::NotABackup
        ));
        assert!(matches!(
            refused(&flipped(START.len() - 1), PASSPHRASE),
            Error::NewerBackup
        ));
    }

    /// The copy is complete before the file is written, which can take long on a slow drive.
    #[test]
    fn what_comes_while_the_file_is_written_is_not_in_it() {
        let (from, out, to) = (
            profile("before"),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let file = out.path().join("b");
        let db = open_profile(from.path(), Some("p")).unwrap();
        let mut copied = copy_for_backup(&db, |_| Ok::<_, Error>(())).unwrap();
        db.execute(
            "UPDATE meta SET value = x'6166746572' WHERE name = 'text'",
            [],
        )
        .unwrap();
        copied.save(&file, PASSPHRASE).unwrap();
        drop(copied);
        assert!(!from.path().join(COPY).exists());
        let profile = Profile::claim(to.path()).unwrap();
        profile.restore(&file, PASSPHRASE, Some("new")).unwrap();
        assert_eq!(text(to.path(), "new").0, "before");
    }

    #[test]
    fn a_backup_from_a_newer_version_says_so_before_it_is_used() {
        let (from, out, to) = (
            profile("hello"),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let file = out.path().join("b");
        let db = open_profile(from.path(), Some("p")).unwrap();
        let profile = Profile::claim(to.path()).unwrap();
        for (format, newer) in [(FORMAT + 1, true), (OLDEST - 1, false)] {
            let mut copied = copy_for_backup(&db, |_| Ok::<_, Error>(())).unwrap();
            let other = connect(from.path(), COPY, &copied.key, false).unwrap();
            other.pragma_update(None, "user_version", format).unwrap();
            drop(other);
            copied.save(&file, PASSPHRASE).unwrap();
            let checked = profile.check_backup(&file, PASSPHRASE).unwrap_err();
            let restored = profile.restore(&file, PASSPHRASE, None).unwrap_err();
            for why in [checked, restored] {
                assert_eq!(matches!(why, Error::NewerFormat), newer, "{why}");
                assert_eq!(matches!(why, Error::OldFormat), !newer, "{why}");
            }
            assert_eq!(files(to.path()), ["profile.lock"]);
        }
    }

    /// The disk may be full, or the stick was pulled out.
    #[test]
    fn a_backup_that_fails_keeps_the_last_one() {
        let (from, out) = (profile("hello"), tempfile::tempdir().unwrap());
        let file = out.path().join("b");
        save(from.path(), &file).unwrap();
        let before = fs::read(&file).unwrap();
        let db = open_profile(from.path(), Some("p")).unwrap();
        let failed = save_backup(&db, &file, PASSPHRASE, |_| Err(Error::Mark));
        assert!(matches!(failed, Err(Error::Mark)));
        // Something is in the way.
        fs::create_dir(out.path().join("b.part")).unwrap();
        let failed = save_backup(&db, &file, PASSPHRASE, |_| Ok::<_, Error>(()));
        assert!(matches!(failed, Err(Error::Io(_))));
        assert!(before == fs::read(&file).unwrap());
        assert!(!from.path().join(COPY).exists());
        let nowhere = out.path().join("gone").join("b");
        assert!(save_backup(&db, &nowhere, PASSPHRASE, |_| Ok::<_, Error>(())).is_err());
    }

    #[test]
    fn a_restore_that_is_cut_off_starts_again() {
        let (from, out, to) = (
            profile("hello"),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        let file = out.path().join("b");
        save(from.path(), &file).unwrap();
        // All of it was there, except for the key that makes it count.
        let profile = Profile::claim(to.path()).unwrap();
        profile.restore(&file, PASSPHRASE, Some("first")).unwrap();
        fs::remove_file(to.path().join(KEY)).unwrap();
        fs::write(to.path().join(COPY), "half").unwrap();
        assert_eq!(profile.needs().unwrap(), Needs::Choice);
        profile.restore(&file, PASSPHRASE, Some("second")).unwrap();
        assert_eq!(text(to.path(), "second").0, "hello");

        // They start with a new profile instead.
        let to = tempfile::tempdir().unwrap();
        let profile = Profile::claim(to.path()).unwrap();
        profile.restore(&file, PASSPHRASE, Some("first")).unwrap();
        fs::remove_file(to.path().join(KEY)).unwrap();
        fs::write(to.path().join(COPY), "half").unwrap();
        drop(open_profile(to.path(), Some("fresh")).unwrap());
        let left = [DATABASE, "profile.db-journal", KEY, "profile.lock"];
        assert_eq!(files(to.path()), left);
    }
}
