//! Starting with Windows. Windows keeps a list of what to start, outside the profile, and this adds us
//! to it or takes us off. It says where the program and the profile are, and nothing else.

use std::ffi::OsStr;
#[cfg(any(windows, test))]
use std::path::Path;

/// Given to a copy that Windows starts by itself. It stays by the clock.
pub const QUIETLY: &str = "--quietly";

/// Windows starts nothing that is longer than this.
#[cfg(any(windows, test))]
const MOST: usize = 260;

/// What Windows is to run, or nothing if it could not.
#[cfg(any(windows, test))]
pub fn command(program: &Path, profile: &Path) -> Option<String> {
    let quoted = |path: &Path| {
        let path = path.to_str().filter(|path| !path.contains('"'))?;
        // A \ just before the " would make it part of the path.
        let more = path.len() - path.trim_end_matches('\\').len();
        Some(format!("\"{path}{}\"", "\\".repeat(more)))
    };
    let (program, profile) = (quoted(program)?, quoted(profile)?);
    let command = format!("{program} --profile {profile} {QUIETLY}");
    (command.encode_utf16().count() <= MOST).then_some(command)
}

pub fn is_quietly(arg: &OsStr) -> bool {
    arg == QUIETLY
}

/// Where Windows keeps the list for this person.
#[cfg(windows)]
const LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where it keeps which of those they turned off in Windows' own settings.
#[cfg(windows)]
const TURNED_OFF: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

#[cfg(windows)]
pub use list::{refresh, set, starts};

#[cfg(windows)]
mod list {
    use std::path::Path;

    use windows_registry::{CURRENT_USER, Key};

    use super::{LIST, TURNED_OFF, command};

    /// Each profile has its own line.
    fn name(profile: &Path) -> String {
        format!("Tetherless {}", profile.display())
    }

    fn ours(profile: &Path) -> Option<String> {
        command(&std::env::current_exe().ok()?, profile)
    }

    /// Whether Windows starts us with this profile.
    pub fn starts(profile: &Path) -> bool {
        is_on(CURRENT_USER, &name(profile))
    }

    pub fn set(profile: &Path, on: bool) -> Result<(), String> {
        let command = match on {
            true => Some(ours(profile).ok_or(
                "Windows cannot start it from there, because the path to the program or the profile \
                 is too long.",
            )?),
            false => None,
        };
        change(CURRENT_USER, &name(profile), command.as_deref())
            .map_err(|why| format!("Windows did not save this. It says: {}", why.message()))
    }

    /// The program may have been moved since.
    pub fn refresh(profile: &Path) {
        let name = name(profile);
        let Some(now) = ours(profile) else { return };
        let saved = CURRENT_USER
            .open(LIST)
            .and_then(|key| key.get_string(&name));
        if saved.is_ok_and(|saved| saved != now) {
            let list = CURRENT_USER.create(LIST);
            let _ = list.and_then(|key| key.set_string(&name, &now));
        }
    }

    pub(super) fn is_on(root: &Key, name: &str) -> bool {
        let listed = root.open(LIST).and_then(|key| key.get_string(name)).is_ok();
        let turned = root.open(TURNED_OFF).and_then(|key| key.get_value(name));
        // An odd first byte is how Windows notes that they turned it off.
        let off = turned.is_ok_and(|value| value.first().is_some_and(|byte| byte % 2 == 1));
        listed && !off
    }

    pub(super) fn change(
        root: &Key,
        name: &str,
        command: Option<&str>,
    ) -> windows_registry::Result<()> {
        let gone = |key: &str| match root.options().read().write().open(key) {
            Ok(key) if key.get_type(name).is_ok() => key.remove_value(name),
            _ => Ok(()),
        };
        // They choose it here now, whatever they chose there before.
        gone(TURNED_OFF)?;
        match command {
            Some(command) => root.create(LIST)?.set_string(name, command),
            None => gone(LIST),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_told_where_everything_is() {
        let told = |program: &str, profile: &str| command(Path::new(program), Path::new(profile));
        assert_eq!(
            told(r"C:\my apps\tetherless.exe", r"D:\my profile").unwrap(),
            r#""C:\my apps\tetherless.exe" --profile "D:\my profile" --quietly"#
        );
        // Otherwise the last quote would belong to the path.
        assert!(
            told("a.exe", r"D:\")
                .unwrap()
                .contains(r#""D:\\" --quietly"#)
        );
        assert_eq!(told("a.exe", &"x".repeat(MOST)), None);
        assert_eq!(told("a.exe", "a\" --other \"b"), None);
        // `profile` reads the same words again.
        assert!(is_quietly(OsStr::new("--quietly")) && !is_quietly(OsStr::new("quietly")));
    }

    /// In a place of its own, so what starts on this PC stays as it is.
    #[cfg(windows)]
    #[test]
    fn it_can_be_turned_on_and_off() {
        use windows_registry::CURRENT_USER;
        let place = format!(r"Software\Tetherless test {}", std::process::id());
        let root = CURRENT_USER.create(&place).unwrap();
        let is_on = || list::is_on(&root, "me");
        assert!(!is_on());
        list::change(&root, "me", None).unwrap();
        list::change(&root, "me", Some("run this")).unwrap();
        assert!(is_on());
        let list = root.open(LIST).unwrap();
        assert_eq!(list.get_string("me").unwrap(), "run this");
        // They turn it off in Windows' own settings, and on again here.
        let off = root.create(TURNED_OFF).unwrap();
        off.set_bytes("me", windows_registry::Type::Bytes, &[3, 0, 0, 0])
            .unwrap();
        assert!(!is_on());
        list::change(&root, "me", Some("run this")).unwrap();
        assert!(is_on());
        list::change(&root, "me", None).unwrap();
        assert!(!is_on());
        assert!(list.get_string("me").is_err() && off.get_type("me").is_err());
        CURRENT_USER.remove_tree(&place).unwrap();
    }
}
