//! Windows' own pop-ups. Windows keeps what they say in a file of its own, outside the encrypted
//! profile, so `notify.rs` decides what may be in them.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::{Arc, Mutex},
};

use tetherless_core::ChannelId;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    core::{HSTRING, Result},
};

use crate::notify::{self, Popup};

/// What Windows knows us by.
const APP: &str = "io.github.stoat-marmot.tetherless";
/// There is only one pop-up at a time, and a new one takes its place.
const TAG: &str = "messages";

pub struct Windows {
    app: HSTRING,
    /// Another window may have another profile open, and must keep its own.
    group: HSTRING,
    /// Gets the channel that the pop-up was about.
    clicked: Arc<dyn Fn(Option<ChannelId>) + Send + Sync>,
    /// Windows can only tell us about a click while this exists.
    shown: Mutex<Option<ToastNotification>>,
}

impl Windows {
    /// Tells Windows our name and picture, which an installer would do otherwise. Then removes what a
    /// crash left.
    pub fn new(
        profile: &Path,
        clicked: impl Fn(Option<ChannelId>) + Send + Sync + 'static,
    ) -> Self {
        let mut hash = DefaultHasher::new();
        profile.hash(&mut hash);
        let popups = Self {
            app: APP.into(),
            group: format!("{:016x}", hash.finish()).into(),
            clicked: Arc::new(clicked),
            shown: Mutex::default(),
        };
        let icon = profile.join("icon.png");
        let drawn = std::fs::write(&icon, include_bytes!("../icons/icon.png")).is_ok();
        let key = windows_registry::CURRENT_USER
            .create(format!(r"Software\Classes\AppUserModelId\{APP}"));
        // Without these there is still a pop-up, only with a worse name or no picture.
        if let Ok(key) = key {
            let _ = key.set_string("DisplayName", "Tetherless");
            if let Some(icon) = icon.to_str().filter(|_| drawn) {
                let _ = key.set_string("IconUri", icon);
            }
        }
        notify::Popups::clear(&popups);
        popups
    }

    fn try_show(&self, popup: &Popup) -> Result<()> {
        let page = XmlDocument::new()?;
        page.LoadXml(&HSTRING::from(xml(popup)))?;
        let toast = ToastNotification::CreateToastNotification(&page)?;
        toast.SetTag(&HSTRING::from(TAG))?;
        toast.SetGroup(&self.group)?;
        toast.SetExpiresOnReboot(true)?;
        let (clicked, channel) = (self.clicked.clone(), popup.channel);
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            clicked(channel);
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&self.app)?.Show(&toast)?;
        *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = Some(toast);
        Ok(())
    }
}

impl notify::Popups for Windows {
    fn show(&self, popup: &Popup) -> std::result::Result<(), String> {
        self.try_show(popup).map_err(|e| e.message())
    }

    /// Also takes it out of Windows' list of notifications.
    fn clear(&self) {
        if let Ok(list) = ToastNotificationManager::History() {
            // It fails if there is none.
            let _ = list.RemoveGroupWithId(&self.group, &self.app);
        }
        *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn xml(popup: &Popup) -> String {
    let lines = [&popup.title, &popup.body];
    let lines = lines.into_iter().filter(|line| !line.is_empty());
    let lines: String = lines
        .map(|line| format!("<text>{}</text>", crate::escaped(line)))
        .collect();
    let silent = !popup.sound;
    format!(
        "<toast><visual><binding template=\"ToastGeneric\">{lines}</binding></visual>\
         <audio silent=\"{silent}\"/></toast>"
    )
}
