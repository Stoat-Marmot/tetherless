//! Notices when a profile folder has been replaced with an older copy of itself.
//!
//! An old copy would encrypt new messages with keys that were already used. The profile counts
//! what it encrypts, and the same count is kept here, outside the folder. A folder that is behind
//! its mark is an old copy.

use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
};

use crate::Error;

/// Where marks are kept.
#[derive(Clone, Debug)]
pub enum Marks {
    /// The current user's registry, which restoring files does not touch.
    #[cfg(windows)]
    Registry,
    Folder(PathBuf),
}

impl Marks {
    #[cfg(windows)]
    pub fn system() -> Result<Self, Error> {
        Ok(Self::Registry)
    }

    #[cfg(not(windows))]
    pub fn system() -> Result<Self, Error> {
        let home = std::env::home_dir().ok_or(std::io::ErrorKind::NotFound);
        let home = home.map_err(std::io::Error::from)?;
        Ok(Self::Folder(home.join(".local/state/tetherless")))
    }

    /// Finds one profile's mark. The name must not reveal whose profile it is.
    ///
    /// Fails if that profile, or any copy of it, is already open.
    pub fn claim(self, name: &str) -> Result<Mark, Error> {
        let folder = match &self {
            #[cfg(windows)]
            // Not the temporary folder, which can differ between programs and gets cleaned.
            Self::Registry => {
                let local = std::env::var_os("LOCALAPPDATA").ok_or(Error::Mark)?;
                PathBuf::from(local).join("Tetherless")
            }
            Self::Folder(folder) => folder.clone(),
        };
        Ok(Mark {
            _only_one: lock(&folder, &format!("tetherless-{name}.lock"))?,
            marks: self,
            name: name.into(),
        })
    }
}

pub struct Mark {
    marks: Marks,
    name: String,
    _only_one: File,
}

#[cfg(windows)]
fn registry() -> Result<windows_registry::Key, Error> {
    windows_registry::CURRENT_USER
        .create("Software\\Tetherless\\Profiles")
        .map_err(|_| Error::Mark)
}

impl Mark {
    pub fn read(&self) -> Result<Option<u64>, Error> {
        match &self.marks {
            #[cfg(windows)]
            Marks::Registry => {
                const NOT_FOUND: u32 = 0x8007_0002;
                match registry()?.get_u64(&self.name) {
                    Ok(count) => Ok(Some(count)),
                    Err(e) if e.code().0 as u32 == NOT_FOUND => Ok(None),
                    Err(_) => Err(Error::Mark),
                }
            }
            Marks::Folder(folder) => match fs::read(folder.join(&self.name)) {
                Ok(bytes) => {
                    let bytes = bytes.try_into().map_err(|_| Error::Mark)?;
                    Ok(Some(u64::from_le_bytes(bytes)))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
        }
    }

    pub fn write(&self, count: u64) -> Result<(), Error> {
        match &self.marks {
            #[cfg(windows)]
            Marks::Registry => registry()?
                .set_u64(&self.name, count)
                .map_err(|_| Error::Mark),
            Marks::Folder(folder) => {
                // Written beside it and then renamed, so a crash cannot leave half a number.
                let new = folder.join(format!("{}.new", self.name));
                fs::write(&new, count.to_le_bytes())?;
                // Windows only uses this for tests.
                #[cfg(not(windows))]
                File::open(&new)?.sync_all()?;
                fs::rename(new, folder.join(&self.name))?;
                #[cfg(not(windows))]
                File::open(folder)?.sync_all()?;
                Ok(())
            }
        }
    }

    /// For tests that use the real registry.
    #[doc(hidden)]
    pub fn forget(self) -> Result<(), Error> {
        match &self.marks {
            #[cfg(windows)]
            Marks::Registry => registry()?
                .remove_value(&self.name)
                .map_err(|_| Error::Mark),
            Marks::Folder(folder) => Ok(fs::remove_file(folder.join(&self.name))?),
        }
    }
}

/// Held until the file is dropped or the program ends, however it ends.
pub fn lock(folder: &Path, name: &str) -> Result<File, Error> {
    fs::create_dir_all(folder)?;
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(name))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::InUse),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}
