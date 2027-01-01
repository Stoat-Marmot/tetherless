//! Opens links from messages in the person's own browser. Our window can never visit them.

use tauri::Url;

/// A whole message fits in this, with three characters for each byte that is not an ordinary letter.
pub const LONGEST: usize = 3 * tetherless_client::engine::MAX_TEXT;

/// Only websites. Windows would also start programs, open files and change settings for other links.
/// A name before an `@` can look like the site it goes to, so those are refused too.
pub fn checked(link: &str) -> Option<Url> {
    let link = Url::parse(link).ok()?;
    let website = matches!(link.scheme(), "http" | "https") && link.has_host();
    let named = !link.username().is_empty() || link.password().is_some();
    (website && !named && link.as_str().len() <= LONGEST).then_some(link)
}

/// Whether Windows could open it. Waits until it has. Always the browser, since Windows would otherwise
/// give some sites to another app that asked for them.
#[cfg(windows)]
pub fn open(link: &Url) -> bool {
    use windows::{
        Foundation::Uri,
        System::{Launcher, LauncherOptions},
        core::HSTRING,
    };
    let try_open = || {
        let how = LauncherOptions::new()?;
        how.SetIgnoreAppUriHandlers(true)?;
        let link = Uri::CreateUri(&HSTRING::from(link.as_str()))?;
        Launcher::LaunchUriWithOptionsAsync(&link, &how)?.join()
    };
    try_open().unwrap_or(false)
}

/// Not built yet.
#[cfg(not(windows))]
pub fn open(_: &Url) -> bool {
    false
}
