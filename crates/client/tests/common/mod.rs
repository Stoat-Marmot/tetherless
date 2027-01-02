//! Shared by several test programs. Not every one uses all of it.
#![allow(dead_code)]

use std::{fs, path::PathBuf};

use tempfile::TempDir;
use tetherless_client::{Engine, Error, Marks};

/// A profile, its marks, and any copies made of it, each in its own folder.
pub struct Profile(TempDir);

impl Profile {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn path(&self) -> PathBuf {
        self.folder("profile")
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub fn open(&self) -> Result<Engine, Error> {
        self.open_folder("profile")
    }

    /// Marks stay outside the profile, so restoring a copy leaves them alone.
    pub fn open_folder(&self, name: &str) -> Result<Engine, Error> {
        Engine::open_with(
            &self.folder(name),
            None,
            Marks::Folder(self.folder("marks")),
        )
    }

    /// For tests about anything but the disk.
    pub fn open_without_waiting(&self) -> Result<Engine, Error> {
        let marks = Marks::Folder(self.folder("marks"));
        Engine::open_without_waiting(&self.path(), None, marks)
    }

    /// Starts again on another PC, which has only the backup.
    pub fn restore_on_new_pc(&self, backup: &str, passphrase: &str) {
        for folder in ["profile", "marks"] {
            fs::remove_dir_all(self.folder(folder)).unwrap();
        }
        let new = tetherless_client::Profile::claim(&self.path()).unwrap();
        new.restore(&self.folder(backup), passphrase, None).unwrap();
    }

    pub fn copy(&self, from: &str, to: &str) {
        let (from, to) = (self.folder(from), self.folder(to));
        let _ = fs::remove_dir_all(&to);
        fs::create_dir(&to).unwrap();
        for file in fs::read_dir(from).unwrap() {
            let file = file.unwrap();
            // Always empty, and cannot be read while the profile is open.
            if file.file_name() != "profile.lock" {
                fs::copy(file.path(), to.join(file.file_name())).unwrap();
            }
        }
    }
}
