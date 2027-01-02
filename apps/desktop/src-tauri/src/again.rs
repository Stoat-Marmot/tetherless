//! Opening the app while it is already running with this profile, perhaps out of sight. The new copy
//! leaves an empty file in the profile's folder, and the running one takes it away and shows its
//! window. Only programs that can already write there can do that, and all they get is a window.

use std::{
    fs,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

use tetherless_client::Error;

const ASK: &str = "tetherless-show";

/// How often the running copy looks.
pub const EVERY: Duration = Duration::from_millis(200);

/// How long the new copy waits. The running one may be closing, and then it never answers.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// Opens the profile, or has the copy that has it open show itself. Then this gives nothing. Without
/// `patience`, that copy is left alone: Windows started us, and nobody asked to see anything.
pub fn open<T>(
    profile: &Path,
    patience: Option<Duration>,
    open: impl Fn() -> Result<T, Error>,
) -> Option<Result<T, Error>> {
    match open() {
        Err(e) if e.in_use() && patience.is_none() => None,
        Err(e) if e.in_use() && patience.is_some_and(|long| ask(profile, long)) => None,
        // It may have closed by now.
        Err(e) if e.in_use() => Some(open()),
        opened => Some(opened),
    }
}

/// Whether the running copy answered.
fn ask(profile: &Path, patience: Duration) -> bool {
    let file = profile.join(ASK);
    if fs::write(&file, "").is_err() {
        return false;
    }
    let started = Instant::now();
    while started.elapsed() < patience {
        if !file.exists() {
            return true;
        }
        sleep(EVERY / 4);
    }
    // If it is gone after all, it was just answered.
    fs::remove_file(&file).is_err() && !file.exists()
}

/// Whether a new copy asked since the last time.
pub fn asked(profile: &Path) -> bool {
    fs::remove_file(profile.join(ASK)).is_ok()
}
