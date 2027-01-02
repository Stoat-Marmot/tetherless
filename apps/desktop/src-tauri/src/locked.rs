//! Opening a profile, and the optional passphrase for it. While it is locked, nothing arrives, and
//! the app knows nothing about whose it is.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use serde::Serialize;
use tetherless_client::{Engine, Error, Event, Marks, Needs, Node, Profile};
use tetherless_net::Relays;
use tokio::{
    sync::{Mutex, broadcast::Receiver},
    task::block_in_place,
};

use crate::{App, Stage};

/// Only Windows locks a profile to the person's account.
pub const ALWAYS: bool = cfg!(not(windows));

const SHORTEST: usize = 8;
const TOO_SHORT: &str = "Use at least 8 characters.";
const WRONG: &str = "That passphrase isn't right.";
pub const NOT_OPEN: &str = "Your profile is not open.";
const KEPT: &str = "This profile is in a group already, so it was kept.";
const NOT_ASKED: &str = "This was already done.";

/// What they have to type before their profile is deleted.
const CONFIRM: &str = "DELETE";

/// What the window has to ask before the profile can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Asks {
    /// There is no profile yet, so whether it should have a passphrase.
    Choice,
    Passphrase,
}

/// Where the profile is, and what it takes to open it.
pub struct Access {
    profile: Profile,
    marks: Marks,
    relays: Relays,
    has_passphrase: AtomicBool,
    /// They can only open or delete it one at a time.
    one: Mutex<()>,
}

impl Access {
    pub fn new(profile: Profile, marks: Marks, relays: Relays) -> Self {
        Self {
            profile,
            marks,
            relays,
            has_passphrase: AtomicBool::default(),
            one: Mutex::default(),
        }
    }

    /// Whether the open profile has one.
    pub fn has_passphrase(&self) -> bool {
        self.has_passphrase.load(Relaxed)
    }

    /// Reads the profile, but connects to nobody yet.
    pub fn engine(&self, passphrase: Option<&str>) -> Result<Engine, Error> {
        Engine::open_profile(&self.profile, passphrase, self.marks.clone())
    }

    async fn open(&self, passphrase: Option<&str>) -> Result<Node, Error> {
        // This takes a moment on purpose, so that guessing does too.
        let engine = block_in_place(|| self.engine(passphrase))?;
        self.connect(engine, passphrase.is_some()).await
    }

    async fn connect(&self, engine: Engine, has_passphrase: bool) -> Result<Node, Error> {
        let node = Node::start(engine, self.relays.clone()).await?;
        self.has_passphrase.store(has_passphrase, Relaxed);
        Ok(node)
    }
}

pub fn long_enough(passphrase: Option<&str>) -> Result<(), String> {
    match passphrase {
        Some(p) if p.chars().count() < SHORTEST => Err(TOO_SHORT.into()),
        _ => Ok(()),
    }
}

fn why(e: &Error) -> String {
    match e {
        e if e.is_locked() => WRONG.into(),
        e => e.to_string(),
    }
}

impl App {
    /// Connects a profile that needed nothing from them. Nothing comes back if that failed, or if the
    /// window was closed in the meantime.
    pub async fn start(&self, engine: Engine) -> Option<Receiver<Event>> {
        let access = match &*self.stage.read().await {
            Stage::Starting => self.access.as_ref()?,
            _ => return None,
        };
        match access.connect(engine, false).await {
            Ok(node) => {
                self.show(node, |stage| matches!(stage, Stage::Starting))
                    .await
            }
            Err(e) => {
                let mut stage = self.stage.write().await;
                if let Stage::Starting = *stage {
                    *stage = Stage::Failed(e.to_string());
                }
                None
            }
        }
    }

    /// Opens the profile with what they typed, if that is what they were asked.
    #[cfg(test)]
    pub async fn enter(
        &self,
        asks: Asks,
        passphrase: Option<&str>,
    ) -> Result<Receiver<Event>, String> {
        self.enter_with(asks, passphrase, None).await
    }

    /// The same, but makes a new profile from a backup, if there is one. It comes with its passphrase.
    /// A profile that was never in a group makes way for it, once the file was found good.
    pub async fn enter_with(
        &self,
        asks: Asks,
        passphrase: Option<&str>,
        backup: Option<(&Path, &str)>,
    ) -> Result<Receiver<Event>, String> {
        let access = self.access.as_ref().ok_or(NOT_OPEN)?;
        // A second click waits here, and is then too late. The window can still be closed.
        let _one = access.one.lock().await;
        if let Some((from, its)) = backup {
            self.can_restore().await?;
            block_in_place(|| access.profile.check_backup(from, its))
                .map_err(|e| crate::backup::why(&e.into()))?;
            self.make_way(access).await?;
        }
        let asked = |stage: &Stage| matches!(stage, Stage::Asks(asked) if *asked == asks);
        if !asked(&*self.stage.read().await) {
            return Err(NOT_ASKED.into());
        }
        // A deletion that was held up can finish now. Then what they typed must not lock a new profile.
        if asks == Asks::Passphrase {
            let needs = block_in_place(|| access.profile.needs()).map_err(|e| why(&e.into()))?;
            if needs == Needs::Choice {
                self.ask_instead(Stage::Asks(Asks::Choice), asked).await;
                return Err("That profile was deleted. You can start again now.".into());
            }
        }
        if let Some((from, its)) = backup {
            block_in_place(|| access.profile.restore(from, its, passphrase))
                .map_err(|e| crate::backup::why(&e.into()))?;
        }
        match access.open(passphrase).await {
            Ok(node) => self.show(node, asked).await.ok_or(NOT_OPEN.into()),
            Err(e) => {
                // It may have been made before something else went wrong. Then it is as they chose.
                match block_in_place(|| access.profile.needs()) {
                    Ok(Needs::Passphrase) => {
                        self.ask_instead(Stage::Asks(Asks::Passphrase), asked).await;
                    }
                    Ok(Needs::Nothing) => {
                        let why = format!("{e}. Close Tetherless and open it again.");
                        self.ask_instead(Stage::Failed(why), asked).await;
                    }
                    Ok(Needs::Choice) | Err(_) => {}
                }
                Err(why(&e))
            }
        }
    }

    async fn ask_instead(&self, next: Stage, wanted: impl Fn(&Stage) -> bool) {
        let mut stage = self.stage.write().await;
        if wanted(&stage) {
            *stage = next;
        }
    }

    /// The window may have been closed in the meantime.
    async fn show(&self, node: Node, wanted: impl Fn(&Stage) -> bool) -> Option<Receiver<Event>> {
        let mut stage = self.stage.write().await;
        if wanted(&stage) {
            return Some(self.show_node(&mut stage, node));
        }
        node.stop().await;
        None
    }

    fn show_node(&self, stage: &mut Stage, node: Node) -> Receiver<Event> {
        let events = node.events();
        // `tell` tries again if this fails.
        let _ = self.notices.load(&node);
        *stage = Stage::Open(node);
        events
    }

    /// Whether this passphrase opens the backup, and a profile can be made from it here. Changes nothing.
    pub async fn can_open(&self, from: &Path, passphrase: &str) -> Result<(), String> {
        let access = self.access.as_ref().ok_or(NOT_OPEN)?;
        let _one = access.one.lock().await;
        self.can_restore().await?;
        block_in_place(|| access.profile.check_backup(from, passphrase))
            .map_err(|e| crate::backup::why(&e.into()))
    }

    /// Only if there is no profile here, or one that was never in a group.
    async fn can_restore(&self) -> Result<(), String> {
        match &*self.stage.read().await {
            Stage::Asks(Asks::Choice) => Ok(()),
            Stage::Open(node) if node.with(|e| e.is_unused()) => Ok(()),
            Stage::Open(_) => Err(KEPT.into()),
            _ => Err(NOT_ASKED.into()),
        }
    }

    /// Deletes the open profile, if it was never in a group.
    async fn make_way(&self, access: &Access) -> Result<(), String> {
        self.joining.stop.notify_waiters();
        let mut stage = self.stage.write().await;
        let Stage::Open(node) = &*stage else {
            return Ok(());
        };
        // They may have joined one just now.
        if !node.with(|e| e.is_unused()) {
            return Err(KEPT.into());
        }
        if let Stage::Open(node) = std::mem::replace(&mut *stage, Stage::Starting) {
            node.stop().await;
        }
        match block_in_place(|| access.profile.wipe()) {
            Ok(()) => {
                *stage = Stage::Asks(Asks::Choice);
                Ok(())
            }
            Err(e) => {
                let why = format!(
                    "Not everything could be deleted yet: {e}. Close Tetherless and open it again."
                );
                *stage = Stage::Failed(why.clone());
                Err(why)
            }
        }
    }

    /// Deletes a profile whose passphrase was forgotten.
    pub async fn start_again(&self, typed: &str) -> Result<(), String> {
        if typed != CONFIRM {
            return Err("Type DELETE in capitals to confirm. Nothing was deleted.".into());
        }
        let access = self.access.as_ref().ok_or(NOT_OPEN)?;
        let _one = access.one.lock().await;
        let mut stage = self.stage.write().await;
        if !matches!(*stage, Stage::Asks(Asks::Passphrase)) {
            return Err(NOT_ASKED.into());
        }
        block_in_place(|| access.profile.wipe()).map_err(|e| {
            format!(
                "Not everything could be deleted yet: {e}. Try again, or open Tetherless again."
            )
        })?;
        *stage = Stage::Asks(Asks::Choice);
        Ok(())
    }

    /// Sets, changes or takes away the passphrase of the open profile. The profile closes for that, so
    /// the connections end and come back.
    ///
    /// Everyone who needs the profile waits, also someone who quits. The first thing given back is what
    /// happens from now on, unless nothing was closed or it could not be opened again.
    pub async fn change_passphrase(
        &self,
        current: Option<&str>,
        new: Option<&str>,
    ) -> (Option<Receiver<Event>>, Result<(), String>) {
        if let Err(why) = long_enough(new) {
            return (None, Err(why));
        }
        if new.is_none() && ALWAYS {
            return (None, Err("On this system, a profile needs one.".into()));
        }
        // Joining can take a minute, and would hold this up.
        self.joining.stop.notify_waiters();
        let mut stage = self.stage.write().await;
        let (Stage::Open(_), Some(access)) = (&*stage, &self.access) else {
            return (None, Err(NOT_OPEN.into()));
        };
        // Before anything is closed.
        if let Err(e) = block_in_place(|| access.profile.check(current)) {
            let why = why(&e.into());
            return (None, Err(format!("{why} Nothing was changed.")));
        }
        if let Stage::Open(node) = std::mem::replace(&mut *stage, Stage::Starting) {
            node.stop().await;
        }
        let changed = block_in_place(|| access.profile.change_passphrase(current, new));
        let now = if changed.is_ok() { new } else { current };
        let events = match access.open(now).await {
            Ok(node) => self.show_node(&mut stage, node),
            Err(e) => {
                let which = match changed {
                    Ok(()) => "The change was made",
                    Err(_) => "Nothing was changed",
                };
                let why = format!(
                    "{which}, but your profile could not be opened again: {e}. Close Tetherless and \
                     open it again."
                );
                *stage = Stage::Failed(why.clone());
                return (None, Err(why));
            }
        };
        let changed = changed.map_err(|e| {
            format!("Nothing was changed: {e}. This needs free space for a copy of your messages.")
        });
        (Some(events), changed)
    }
}
