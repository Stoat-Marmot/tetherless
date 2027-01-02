//! Backups, and moving to another PC. The page never learns where a file is beyond its name, and cannot
//! choose one itself.

use std::path::PathBuf;

use tauri::{AppHandle, Manager, State, WebviewWindow};
use tetherless_client::Error;
use tetherless_store::Error as StoreError;
use tokio::task::block_in_place;
use zeroize::Zeroizing;

use crate::{App, Stage, enter_with, locked, view};

const PICK_FIRST: &str = "Choose a file first.";
const KIND: &str = "tetherless";

/// What the file is called, unless they choose another name. `day` comes from the page, which knows
/// their time zone.
pub fn file_name(day: &str) -> String {
    let day: String = day
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '-')
        .take(10)
        .collect();
    format!("Tetherless backup {day}.{KIND}")
}

/// Has them choose a file, and returns its name. Nothing if they changed their mind.
#[tauri::command]
pub async fn pick_backup(
    window: WebviewWindow,
    new: bool,
    day: String,
) -> Result<Option<String>, String> {
    let ask = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("Tetherless backup", &[KIND]);
    let picked = match new {
        true => {
            let ask = ask
                .set_title("Save a backup")
                .set_file_name(file_name(&day));
            ask.save_file().await
        }
        false => ask.set_title("Open a backup").pick_file().await,
    };
    let picked = picked.map(|file| file.path().to_path_buf());
    Ok(picked.map(|path| window.state::<App>().pick(path)))
}

/// Saves the backup to the file they chose. With `moves`, this copy then stops.
#[tauri::command]
pub async fn save_backup(
    app: State<'_, App>,
    passphrase: Zeroizing<String>,
    moves: bool,
) -> Result<(), String> {
    app.save_backup(&passphrase, moves).await
}

/// Whether they chose a backup that this passphrase opens, before they are asked anything else.
#[tauri::command]
pub async fn check_backup(
    app: State<'_, App>,
    passphrase: Zeroizing<String>,
) -> Result<(), String> {
    app.check_backup(&passphrase).await
}

/// Makes the profile from the backup they chose, and opens it. `new` is the passphrase for this PC.
#[tauri::command]
pub async fn restore(
    app: AppHandle,
    passphrase: Zeroizing<String>,
    new: Option<Zeroizing<String>>,
) -> Result<(), String> {
    let new = new.as_ref().map(|p| p.as_str());
    locked::long_enough(new)?;
    let from = app.state::<App>().picked().ok_or(PICK_FIRST)?;
    let backup = Some((from.as_path(), passphrase.as_str()));
    enter_with(&app, locked::Asks::Choice, new, backup).await
}

/// They go on with this copy of their profile after all.
#[tauri::command]
pub async fn use_this_pc(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.use_this_copy())).await
}

/// They know now that someone moved.
#[tauri::command]
pub async fn saw_move(app: State<'_, App>, id: String, number: u64) -> Result<(), String> {
    app.with(|node| view::saw_move(node, &id, number)).await
}

/// Why a backup could not be saved or opened.
pub fn why(e: &Error) -> String {
    match e {
        Error::Store(StoreError::WrongBackupPassphrase) => {
            "That isn't the passphrase of this backup.".into()
        }
        Error::Store(StoreError::NotABackup) => "This file is not a Tetherless backup.".into(),
        Error::Store(StoreError::BadBackup) => {
            "This backup is damaged and can't be used. If you have another one, try that.".into()
        }
        Error::Store(StoreError::NewerBackup | StoreError::NewerFormat) => {
            "A newer version of Tetherless made this backup. Update Tetherless, then try again."
                .into()
        }
        Error::Store(StoreError::Io(e)) => format!(
            "The file could not be read or written. Is the disk full, or was the drive taken out? \
             Windows says: {e}"
        ),
        e => view::why_not(e),
    }
}

impl App {
    fn picked(&self) -> Option<PathBuf> {
        crate::lock(&self.picked).clone()
    }

    /// Notes which file they chose, and returns what the page calls it.
    pub fn pick(&self, path: PathBuf) -> String {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        *crate::lock(&self.picked) = Some(path);
        name
    }

    pub async fn check_backup(&self, passphrase: &str) -> Result<(), String> {
        let from = self.picked().ok_or(PICK_FIRST)?;
        self.can_open(&from, passphrase).await
    }

    pub async fn save_backup(&self, passphrase: &str, moves: bool) -> Result<(), String> {
        locked::long_enough(Some(passphrase))?;
        let to = self.picked().ok_or(PICK_FIRST)?;
        // The copy for it is always in the same place.
        let _one = self.saving.lock().await;
        // The profile stays open until this is done.
        let stage = self.stage.read().await;
        let Stage::Open(node) = &*stage else {
            return Err(locked::NOT_OPEN.into());
        };
        // It takes a moment, and longer with many messages.
        let saved = block_in_place(|| {
            if moves {
                // Nothing may come in any more once it is copied.
                return node.with(|e| e.move_away(&to, passphrase));
            }
            let mut backup = node.with(|e| e.start_backup())?;
            // Messages still come in while this writes to a slow drive.
            backup.save(&to, passphrase)?;
            node.with(|e| e.note_backup(&backup))
        });
        saved.map_err(|e| why(&e))
    }
}
