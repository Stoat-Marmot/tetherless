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
/// The running copy leaves this one while it closes.
const CLOSING: &str = "tetherless-closing";

/// How often the running copy looks.
pub const EVERY: Duration = Duration::from_millis(200);

/// How long the new copy waits for an answer. Something else may have the profile open.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// How long it waits for one that is closing. That takes up to ten seconds when its connections do not
/// end by themselves.
pub const CLOSES: Duration = Duration::from_secs(12);

/// Opens the profile, or has the copy that has it open show itself. Then this gives nothing. If that
/// one is closing, this opens the profile as soon as it is free. Without `waits`, that copy is left alone:
/// Windows started us, and nobody asked to see anything.
pub fn open<T>(
    profile: &Path,
    waits: Option<(Duration, Duration)>,
    open: impl Fn() -> Result<T, Error>,
) -> Option<Result<T, Error>> {
    let first = open();
    if !is_busy(&first) {
        return Some(first);
    }
    let (patience, closes) = waits?;
    let file = profile.join(ASK);
    // Before it can answer, or Windows would keep its window behind the others.
    #[cfg(windows)]
    if let Some(program) = crate::runs_with(profile) {
        tetherless_front::let_in_front(program);
    }
    let asks = fs::write(&file, "").is_ok();
    let started = Instant::now();
    loop {
        sleep(EVERY / 4);
        if asks && !file.exists() {
            return None;
        }
        let opened = open();
        let closing = profile.join(CLOSING).exists();
        let wait = if closing { closes } else { patience };
        if is_busy(&opened) && started.elapsed() < wait {
            continue;
        }
        // If it is gone after all, it was just answered.
        let answered = asks && fs::remove_file(&file).is_err() && !file.exists();
        return (!answered || !is_busy(&opened)).then_some(opened);
    }
}

fn is_busy<T>(opened: &Result<T, Error>) -> bool {
    matches!(opened, Err(e) if e.in_use())
}

/// Whether this copy is closing. Nobody waits longer for what a crash left behind, since the profile is
/// free then.
pub fn closing(profile: &Path, is: bool) {
    let file = profile.join(CLOSING);
    // Without it, the new copy only gives up sooner.
    let _ = if is {
        fs::write(file, "")
    } else {
        fs::remove_file(file)
    };
}

/// Whether a new copy asked since the last time.
pub fn asked(profile: &Path) -> bool {
    fs::remove_file(profile.join(ASK)).is_ok()
}
