//! The desktop app. The window asks for a few things by name, and this side does the work.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod again;
mod locked;
mod notify;
#[cfg(windows)]
mod popup;
#[cfg(test)]
mod tests;
mod view;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
    async_runtime::{self, RwLock},
    image::Image,
    menu::{Menu, MenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    utils::config::WindowConfig,
    webview::NewWindowResponse,
};
use tetherless_client::{Engine, Event, Marks, Needs, Node, Profile};
use tetherless_crypto::Invite;
use tetherless_net::Relays;
use tokio::sync::{
    Notify,
    broadcast::{Receiver, error::RecvError},
};
use zeroize::Zeroizing;

use crate::locked::{Asks, Place};
use crate::notify::{Change, Closes, Popups, Settings, Watch};

const NO_PROFILE: &str = "This test version needs to be told which profile to open.";

/// How the name of each folder with the browser part's files starts. The rest is two numbers.
const FILES: &str = "tetherless-window-";
/// What WebView2 calls the only folder it puts in there.
const BROWSER_FOLDER: &str = "EBWebView";

/// The browser part contacts Microsoft by itself, so its web traffic is blocked: no name can be
/// looked up, and anything else goes to a proxy that is not there. Our page comes from inside the
/// app, and the chat has its own connections. `disable-features` is what Tauri sets.
///
/// `disable-crash-reporting` is what WebView2's own `IsCustomCrashReportingEnabled` setting adds, so
/// reports are not sent. They are still written to our folder, see `clear`. `metrics-recording-only`
/// keeps its usage reports from being sent.
///
/// This does not stop everything. Now and then it asks Microsoft for the name and picture of the
/// account that is signed in to Windows. We found no setting that stops that.
const BROWSER_OPTIONS: &str = "--edge-webview-disable-crash-reporting=1 --metrics-recording-only \
    --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
    --disable-background-networking --disable-component-update --disable-quic \
    --host-resolver-rules=\"MAP * ~NOTFOUND\" --proxy-server=http://127.0.0.1:9";

enum Stage {
    Starting,
    /// It waits for them to say how to open the profile. Nothing arrives until then.
    Asks(Asks),
    Failed(String),
    Open(Node),
    Closed,
}

struct App {
    /// `None` if there is no profile that this app can use.
    place: Option<Place>,
    stage: RwLock<Stage>,
    closing: Closing,
    shown: Mutex<Option<Shown>>,
    joining: Joining,
    notices: Notices,
}

/// What it takes to tell them about messages while the chat is out of sight.
struct Notices {
    /// Something changed, so look again.
    look: Notify,
    /// Whether the window shows the chat, and not the settings. The page says so.
    chat: AtomicBool,
    /// Whether they were looking at the chat when that was last checked.
    using: AtomicBool,
    /// Our window's number in Windows.
    #[cfg(windows)]
    window: OnceLock<isize>,
    /// Whether the page has the keyboard. On Windows it can be wrong about that.
    #[cfg(not(windows))]
    focus: AtomicBool,
    settings: Mutex<Settings>,
    /// Whether the settings are what was saved.
    loaded: AtomicBool,
    /// One change at a time, or two could undo each other.
    changing: async_runtime::Mutex<()>,
    unread: AtomicU64,
    /// The page was asked to say that closing keeps the app running.
    told_x: AtomicBool,
    clock: OnceLock<Clock>,
    /// Why the last pop-up could not be shown.
    broken: Mutex<Option<String>>,
    popups: OnceLock<Box<dyn Popups>>,
    /// The app is closing, so nobody would take away another pop-up.
    ended: Mutex<bool>,
}

impl Default for Notices {
    fn default() -> Self {
        Self {
            look: Notify::new(),
            chat: AtomicBool::default(),
            using: AtomicBool::default(),
            #[cfg(windows)]
            window: OnceLock::new(),
            #[cfg(not(windows))]
            focus: AtomicBool::default(),
            settings: Mutex::new(Settings::UNKNOWN),
            loaded: AtomicBool::default(),
            changing: async_runtime::Mutex::new(()),
            unread: AtomicU64::default(),
            told_x: AtomicBool::default(),
            clock: OnceLock::new(),
            broken: Mutex::default(),
            popups: OnceLock::new(),
            ended: Mutex::default(),
        }
    }
}

/// Our icon by the clock.
struct Clock {
    icon: TrayIcon,
    /// Turns notifications on or off.
    switch: MenuItem<tauri::Wry>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

impl Notices {
    fn settings(&self) -> Settings {
        *lock(&self.settings)
    }

    /// Whether they are using our window. Always asked again, since nothing says when that ends.
    fn in_front(&self) -> bool {
        #[cfg(windows)]
        let front = self
            .window
            .get()
            .is_some_and(|window| tetherless_front::in_front(*window));
        #[cfg(not(windows))]
        let front = self.focus.load(Relaxed);
        front
    }

    /// Whether they are looking at the chat, in a window that they are using.
    fn using(&self) -> bool {
        self.chat.load(Relaxed) && self.in_front()
    }

    /// The page asks all the time, so only a change is worth looking again.
    fn check_using(&self) {
        let using = self.using();
        if self.using.swap(using, Relaxed) != using {
            self.look.notify_one();
        }
    }

    /// Reads the settings if that has not worked yet.
    fn load(&self, node: &Node) -> Result<(), tetherless_client::Error> {
        if !self.loaded.load(Relaxed) {
            *lock(&self.settings) = Settings::load(node)?;
            self.loaded.store(true, Relaxed);
        }
        Ok(())
    }

    fn show(&self, popup: &notify::Popup) {
        let ended = lock(&self.ended);
        if let Some(popups) = self.popups.get().filter(|_| !*ended) {
            *lock(&self.broken) = popups.show(popup).err();
        }
    }

    fn clear(&self) {
        if let Some(popups) = self.popups.get() {
            popups.clear();
        }
    }

    /// Takes away the last pop-up. No more come after this.
    fn end(&self) {
        *lock(&self.ended) = true;
        self.clear();
    }
}

/// The invite that was just made, until they click Done. Its text never goes to the page or the disk.
struct Shown {
    id: String,
    text: String,
}

/// Only one attempt to join at a time.
#[derive(Default)]
struct Joining {
    one: tokio::sync::Mutex<()>,
    stop: Notify,
}

impl Joining {
    /// `None` if they stopped it, or are closing the window.
    async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut stopped = std::pin::pin!(self.stop.notified());
        // From now on, or it would miss a click that comes before the work begins.
        stopped.as_mut().enable();
        tokio::select! {
            biased;
            () = stopped => None,
            done = async {
                let _one = self.one.lock().await;
                work.await
            } => Some(done),
        }
    }
}

/// Asks before closing if a message they sent has not been taken over from the window yet.
#[derive(Default)]
struct Closing {
    unsent: AtomicBool,
    asked: AtomicBool,
}

impl Closing {
    fn set(&self, unsent: bool) {
        self.unsent.store(unsent, Relaxed);
        self.asked.store(false, Relaxed);
    }

    /// The window is out of sight, so they are not answering. The next time, it asks again.
    fn forget(&self) {
        self.asked.store(false, Relaxed);
    }

    /// Whether to close now. The second time it always does, or a window that does not answer could
    /// never be closed.
    fn now(&self) -> bool {
        !self.unsent.load(Relaxed) || self.asked.swap(true, Relaxed)
    }
}

/// The window says whether it still has messages that they sent.
#[tauri::command]
fn unsent(app: State<'_, App>, any: bool) {
    app.closing.set(any);
}

/// They want to close it anyway.
#[tauri::command]
fn close(window: WebviewWindow) -> Result<(), String> {
    window.destroy().map_err(|e| e.to_string())
}

#[tauri::command]
async fn home(app: State<'_, App>) -> Result<view::Home, String> {
    let problem = |text: &str| view::Home {
        problem: Some(text.into()),
        ..Default::default()
    };
    Ok(match &*app.stage.read().await {
        Stage::Starting => problem("Opening your profile…"),
        Stage::Asks(asks) => view::Home {
            asks: Some(*asks),
            passphrase: view::Passphrase {
                always: locked::ALWAYS,
                ..Default::default()
            },
            ..Default::default()
        },
        Stage::Closed => problem("Closing…"),
        Stage::Failed(why) => problem(&format!("Tetherless could not start: {why}")),
        Stage::Open(node) => {
            let mut home = view::home(node).map_err(|e| e.to_string())?;
            home.unread = app.notices.unread.load(Relaxed);
            home.passphrase = view::Passphrase {
                on: app.place.as_ref().is_some_and(Place::has_passphrase),
                always: locked::ALWAYS,
            };
            if let Some(why) = &*lock(&app.notices.broken) {
                let text = format!("Windows could not show a notification. It says: {why}");
                home.notices.push(text);
            }
            home
        }
    })
}

#[tauri::command]
async fn messages(
    app: State<'_, App>,
    around: Option<i64>,
    read: i64,
) -> Result<view::Chat, String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::chat(node, around, read).map_err(|e| e.to_string()),
        _ => Ok(view::Chat::default()),
    }
}

/// The person has been told about the messages that arrived late, up to number `last`.
#[tauri::command]
async fn saw_late(app: State<'_, App>, last: i64) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => node.with(|e| e.saw_late(last)).map_err(|e| e.to_string())?,
        _ => return Ok(()),
    }
    app.notices.look.notify_one();
    Ok(())
}

/// The person has read every message up to number `last`. Nobody else is told.
#[tauri::command]
async fn read_up_to(app: State<'_, App>, last: i64) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => node
            .with(|e| e.read_up_to(last))
            .map_err(|e| e.to_string())?,
        _ => return Ok(()),
    }
    app.notices.look.notify_one();
    Ok(())
}

#[tauri::command]
async fn send(app: State<'_, App>, text: String) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => node.send(&text).map_err(|e| e.to_string()),
        _ => Err("the profile is not open".into()),
    }
}

impl App {
    /// Does something with the open profile, and says in plain words if that did not work.
    async fn with<T>(
        &self,
        work: impl FnOnce(&Node) -> Result<T, tetherless_client::Error>,
    ) -> Result<T, String> {
        match &*self.stage.read().await {
            Stage::Open(node) => work(node).map_err(|e| view::why_not(&e)),
            _ => Err("Your profile is not open.".into()),
        }
    }

    fn shown(&self) -> MutexGuard<'_, Option<Shown>> {
        lock(&self.shown)
    }

    /// The text of the invite they are looking at, if it is this one.
    fn text_of(&self, id: &str) -> Option<String> {
        let shown = self.shown();
        let shown = shown.as_ref().filter(|shown| shown.id == id);
        shown.map(|shown| shown.text.clone())
    }

    fn forget(&self, id: &str) {
        self.shown().take_if(|shown| shown.id == id);
    }

    /// Saves the settings with this change. If that fails, nothing changes.
    async fn change(&self, work: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let _one = self.notices.changing.lock().await;
        let changed = self.with(|node| {
            // Or this would replace settings that nobody has seen.
            self.notices.load(node)?;
            let mut settings = self.notices.settings();
            work(&mut settings);
            settings.save(node)?;
            Ok(settings)
        });
        *lock(&self.notices.settings) = changed.await?;
        self.notices.look.notify_one();
        Ok(())
    }

    fn closes(&self) -> Closes {
        // If it is busy, it is open.
        let open = self.stage.try_read();
        let open = open.map_or(true, |stage| matches!(*stage, Stage::Open(_)));
        let icon = self.notices.clock.get().is_some();
        let told = self.notices.told_x.load(Relaxed);
        notify::closes(self.notices.settings(), open, icon, told)
    }
}

/// `None` until the profile is open and they could be read.
#[tauri::command]
async fn saved_settings(app: State<'_, App>) -> Result<Option<Settings>, String> {
    let open = matches!(*app.stage.read().await, Stage::Open(_));
    let known = open && app.notices.loaded.load(Relaxed);
    Ok(known.then(|| app.notices.settings()))
}

#[tauri::command]
async fn change_settings(app: State<'_, App>, change: Change) -> Result<(), String> {
    app.change(|settings| change.make(settings)).await
}

/// Whether they are using our window. `chat` is whether it shows the chat, and `focus` whether the page
/// thinks that it has the keyboard.
#[tauri::command]
fn using(app: State<'_, App>, chat: bool, focus: bool) -> bool {
    app.notices.chat.store(chat, Relaxed);
    #[cfg(windows)]
    let _ = focus;
    #[cfg(not(windows))]
    app.notices.focus.store(focus, Relaxed);
    app.notices.check_using();
    app.notices.in_front()
}

/// They know now that the app keeps running, so the window can go.
#[tauri::command]
async fn keep_running(app: State<'_, App>, window: WebviewWindow) -> Result<(), String> {
    // If it cannot be saved, they are only told again next time.
    let _ = app.change(|settings| settings.knows_x = true).await;
    hide(window.app_handle());
    Ok(())
}

#[tauri::command]
fn quit(app: AppHandle) {
    leave(&app);
}

/// Takes the window away. The app keeps running.
fn hide(app: &AppHandle) {
    let state = app.state::<App>();
    // Or what comes now would count as read, if the page did not notice.
    let _ = app.emit("hidden", ());
    state.notices.chat.store(false, Relaxed);
    state.notices.check_using();
    state.closing.forget();
    state.notices.told_x.store(false, Relaxed);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

/// Brings the window back, at the chat.
fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    let _ = app.emit("shown", ());
    // The taskbar forgot the count.
    app.state::<App>().notices.look.notify_one();
}

/// They opened the app again, and expect to see it.
fn show_when_asked(app: &AppHandle, profile: &Path) {
    // One that a crash left behind.
    again::asked(profile);
    while !*lock(&app.state::<App>().notices.ended) {
        if again::asked(profile) {
            show(app);
        }
        std::thread::sleep(again::EVERY);
    }
}

/// Ends the app, unless a message is unsent. Then it asks first.
fn leave(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return app.exit(0);
    };
    if app.state::<App>().closing.now() {
        let _ = window.destroy();
    } else {
        show(app);
        let _ = app.emit("closing", ());
    }
}

const TURN_OFF: &str = "Turn notifications off";
const TURN_ON: &str = "Turn notifications on";

/// Puts our icon by the clock.
fn clock(app: &tauri::App) -> tauri::Result<Clock> {
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let switch = item("switch", TURN_OFF)?;
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Open Tetherless")?,
            &switch,
            &item("quit", "Quit")?,
        ],
    )?;
    let mut icon = TrayIconBuilder::with_id("clock")
        .tooltip("Tetherless")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "quit" => leave(app),
            _ => {
                let app = app.clone();
                async_runtime::spawn(async move {
                    let turn = |settings: &mut Settings| settings.on = !settings.on;
                    let _ = app.state::<App>().change(turn).await;
                    // The page may be showing them.
                    let _ = app.emit("changed", ());
                });
            }
        });
    if let Some(picture) = app.default_window_icon() {
        icon = icon.icon(picture.clone());
    }
    Ok(Clock {
        icon: icon.build(app)?,
        switch,
    })
}

/// Shows how many messages are unread, on the taskbar and by the clock.
fn draw_count(app: &AppHandle, count: u64) {
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main") {
        let size = notify::BADGE as u32;
        let picture = (count > 0).then(|| Image::new_owned(notify::badge(count), size, size));
        let _ = window.set_overlay_icon(picture);
    }
    let state = app.state::<App>();
    let Some(clock) = state.notices.clock.get() else {
        return;
    };
    let on = state.notices.settings().on;
    let _ = clock.switch.set_text(if on { TURN_OFF } else { TURN_ON });
    let Some(plain) = app.default_window_icon() else {
        return;
    };
    let picture = match count {
        0 => plain.clone(),
        _ => Image::new_owned(
            notify::with_dot(plain.rgba(), plain.width() as usize),
            plain.width(),
            plain.height(),
        ),
    };
    let _ = clock.icon.set_icon(Some(picture));
}

/// How long to wait when the messages could not be read.
const AGAIN: Duration = Duration::from_secs(1);

/// Tells them about messages for as long as the profile is open.
///
/// `draw` shows how many are unread, and `changed` has the page look again.
async fn tell(app: &App, draw: impl Fn(u64), changed: impl Fn()) {
    let notices = &app.notices;
    let mut watch = Watch::default();
    loop {
        let unread = match &*app.stage.read().await {
            Stage::Open(node) => notices.load(node).and_then(|()| notify::unread(node)),
            _ => return,
        };
        // If it cannot be read now, the window says what is wrong. Nothing else may happen for a long
        // time, so this tries again by itself.
        let Ok(unread) = unread else {
            tokio::time::sleep(AGAIN).await;
            continue;
        };
        let step = watch.step(&unread, notices.using(), notices.settings(), Instant::now());
        if step.clear {
            notices.clear();
        }
        let was_broken = lock(&notices.broken).is_some();
        if let Some(popup) = &step.popup {
            notices.show(popup);
        }
        if step.count == 0 {
            // There is nothing left that they were not told about.
            *lock(&notices.broken) = None;
        }
        let broken = lock(&notices.broken).is_some();
        draw(step.count);
        if notices.unread.swap(step.count, Relaxed) != step.count || broken != was_broken {
            changed();
        }
        if step.popup.is_some() {
            // Many can come at once, after being offline. One pop-up for all is enough.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        notices.look.notified().await;
    }
}

/// So that what someone wrote cannot change what the pop-up is made of, or stop it. XML has no place
/// for some characters, not even when they are escaped.
#[cfg(any(windows, test))]
fn escaped(text: &str) -> String {
    let mut safe = String::new();
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '\u{fffe}' | '\u{ffff}' => {}
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => {}
            _ => safe.push(c),
        }
    }
    safe
}

/// Copies an invite. Windows keeps it out of its clipboard history, and does not send it to Microsoft
/// to share with their other devices.
fn copy_privately(text: String) -> Result<(), arboard::Error> {
    let mut clipboard = arboard::Clipboard::new()?;
    let set = clipboard.set();
    #[cfg(windows)]
    let set = arboard::SetExtWindows::exclude_from_monitoring(set);
    set.text(text)
}

/// Another program may be using the clipboard, so this can fail and work a moment later.
async fn copy(text: String) -> bool {
    let copied = async_runtime::spawn_blocking(|| copy_privately(text)).await;
    matches!(copied, Ok(Ok(())))
}

#[tauri::command]
async fn make_group(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.create_community())).await?;
    Ok(())
}

/// Makes an invite and copies it.
#[tauri::command]
async fn invite(app: State<'_, App>) -> Result<view::Made, String> {
    let (invite, text) = app.with(view::invite).await?;
    *app.shown() = Some(Shown {
        id: invite.id.clone(),
        text: text.clone(),
    });
    Ok(view::Made {
        copied: copy(text).await,
        invite,
    })
}

/// Whether it could be copied.
#[tauri::command]
async fn copy_invite(app: State<'_, App>, id: String) -> Result<bool, String> {
    let text = app.text_of(&id).ok_or("This invite is gone.")?;
    Ok(copy(text).await)
}

/// They clicked Done.
#[tauri::command]
fn forget_invite(app: State<'_, App>, id: String) {
    app.forget(&id);
}

#[tauri::command]
async fn cancel_invite(app: State<'_, App>, id: String) -> Result<(), String> {
    app.with(|node| view::cancel_invite(node, &id)).await?;
    app.forget(&id);
    Ok(())
}

/// They know that their unused invites were cancelled.
#[tauri::command]
async fn saw_cancelled(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.saw_cancelled())).await
}

/// Says whether they are in, which they are not if they stopped it.
#[tauri::command]
async fn join(app: State<'_, App>, text: String) -> Result<bool, String> {
    let work = async {
        match &*app.stage.read().await {
            Stage::Open(node) => {
                let joined = match Invite::from_text(&text) {
                    Ok(invite) => node.join(&invite).await,
                    Err(e) => Err(e.into()),
                };
                joined.map_err(|e| view::why_not_joined(&e, node.on_relay()))
            }
            _ => Err("Your profile is not open.".into()),
        }
    };
    app.joining
        .run(work)
        .await
        .transpose()
        .map(|in_| in_.is_some())
}

#[tauri::command]
fn stop_joining(app: State<'_, App>) {
    app.joining.stop.notify_waiters();
}

/// The usual profile is left alone until this app is ready for real use, so there is no default.
///
/// The browser part would take a relative folder to be beside the program, not where we are.
fn profile(mut args: impl Iterator<Item = OsString>) -> Option<PathBuf> {
    match (args.next()?.to_str()?, args.next(), args.next()) {
        ("--profile", Some(folder), None) => std::path::absolute(folder).ok(),
        _ => None,
    }
}

/// They chose whether a new profile gets a passphrase.
#[tauri::command]
async fn make_profile(app: AppHandle, passphrase: Option<Zeroizing<String>>) -> Result<(), String> {
    let passphrase = passphrase.as_ref().map(|p| p.as_str());
    locked::long_enough(passphrase)?;
    enter(&app, Asks::Choice, passphrase).await
}

/// They typed the passphrase.
#[tauri::command]
async fn unlock(app: AppHandle, passphrase: Zeroizing<String>) -> Result<(), String> {
    enter(&app, Asks::Passphrase, Some(&passphrase)).await
}

/// They forgot the passphrase. Deletes the profile, if they typed what it takes.
#[tauri::command]
async fn start_again(app: State<'_, App>, typed: String) -> Result<(), String> {
    app.start_again(&typed).await
}

/// Turns the passphrase on or off, or changes it.
#[tauri::command]
async fn change_passphrase(
    app: AppHandle,
    current: Option<Zeroizing<String>>,
    new: Option<Zeroizing<String>>,
) -> Result<(), String> {
    let [current, new] = [&current, &new].map(|p| p.as_ref().map(|p| p.as_str()));
    let state = app.state::<App>();
    let (events, changed) = state.change_passphrase(current, new).await;
    if let Some(events) = events {
        async_runtime::spawn(listen(app.clone(), events));
    }
    state.notices.look.notify_one();
    let _ = app.emit("changed", ());
    changed
}

/// Opens the profile, now that they said how.
async fn enter(app: &AppHandle, asks: Asks, passphrase: Option<&str>) -> Result<(), String> {
    match app.state::<App>().enter(asks, passphrase).await {
        Ok(events) => {
            opened(app, events);
            Ok(())
        }
        Err(why) => {
            // It may ask something else now.
            let _ = app.emit("changed", ());
            Err(why)
        }
    }
}

/// The profile is open now, so the window can show it.
fn opened(app: &AppHandle, events: Receiver<Event>) {
    let _ = app.emit("changed", ());
    async_runtime::spawn(listen(app.clone(), events));
    let teller = app.clone();
    async_runtime::spawn(async move {
        let draw = |count| draw_count(&teller, count);
        let changed = || {
            let _ = teller.emit("changed", ());
        };
        tell(&teller.state::<App>(), draw, changed).await;
    });
}

/// Has everything look again when something happens, until this node ends.
async fn listen(app: AppHandle, mut events: Receiver<Event>) {
    loop {
        match events.recv().await {
            Err(RecvError::Closed) => return,
            // After missing some, the window reads everything again anyway.
            Ok(_) | Err(RecvError::Lagged(_)) => {}
        }
        app.state::<App>().notices.look.notify_one();
        let _ = app.emit("changed", ());
    }
}

/// Shows a profile that needed nothing from them.
async fn start(app: AppHandle, engine: Engine) {
    match app.state::<App>().start(engine).await {
        Some(events) => opened(&app, events),
        None => {
            let _ = app.emit("changed", ());
        }
    }
}

fn is_ours(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
}

fn settings() -> WindowConfig {
    WindowConfig {
        label: "main".into(),
        url: WebviewUrl::App("index.html".into()),
        title: "Tetherless".into(),
        width: 1100.0,
        height: 720.0,
        min_width: Some(640.0),
        min_height: Some(420.0),
        // The browser part must not keep chats, or what was typed, in files of its own.
        incognito: true,
        general_autofill_enabled: false,
        additional_browser_args: Some(BROWSER_OPTIONS.into()),
        devtools: Some(false),
        // F5 would lose what was typed. Copying and pasting still work.
        browser_accelerator_keys: false,
        ..Default::default()
    }
}

fn window(app: &tauri::App, files: PathBuf) -> tauri::Result<()> {
    WebviewWindowBuilder::from_config(app, &settings())?
        .data_directory(files)
        .on_navigation(is_ours)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    Ok(())
}

/// Where the browser part keeps its files this time. No two windows share a folder, so closing one
/// cannot harm another. If the profile is not ours to use, they go elsewhere.
fn browser_files(profile: Option<&Path>) -> PathBuf {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let started = since.map_or(0, |d| d.as_millis());
    let parent = profile.map_or_else(std::env::temp_dir, Path::to_path_buf);
    parent.join(format!("{FILES}{}-{started}", std::process::id()))
}

/// Deletes the folder, waiting a moment for the browser part to close.
fn delete(files: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(files).is_ok() || !files.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether the app made this folder. `browser_files` gives out names like this, and WebView2 puts
/// one folder in it and nothing else. A person could have a folder with a name like it, and what is
/// deleted here is gone for good, so anything else stays.
fn is_browser_files(folder: &Path) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let name = folder.file_name().and_then(|name| name.to_str());
    let named = name
        .and_then(|name| name.strip_prefix(FILES)?.split_once('-'))
        .is_some_and(|(program, started)| number(program) && number(started));
    let is_theirs = |entry: std::io::Result<std::fs::DirEntry>| {
        entry.is_ok_and(|e| e.file_name() == BROWSER_FOLDER && e.path().is_dir())
    };
    named && std::fs::read_dir(folder).is_ok_and(|mut inside| inside.all(is_theirs))
}

/// Deletes what the browser part left behind if the app crashed or was forced to close. A crash
/// report can hold what was on the screen.
///
/// Only for whoever has the profile open, since nobody else can be using these folders then.
fn clear(profile: &Path, ours: &Path) {
    for entry in std::fs::read_dir(profile).into_iter().flatten().flatten() {
        let folder = entry.file_type().is_ok_and(|t| t.is_dir());
        if folder && entry.path() != ours && is_browser_files(&entry.path()) {
            delete(&entry.path());
        }
    }
}

/// Closes the profile properly, then removes the browser part's files.
fn stop(app: &AppHandle, files: &Path) {
    let state = app.state::<App>();
    // Or it would wait for up to a minute.
    state.joining.stop.notify_waiters();
    state.notices.end();
    async_runtime::block_on(async {
        let last = std::mem::replace(&mut *state.stage.write().await, Stage::Closed);
        if let Stage::Open(node) = last {
            node.stop().await;
        }
    });
    delete(files);
}

fn main() {
    let folder = profile(std::env::args_os().skip(1));
    let claim = |folder: &PathBuf| {
        again::open(folder, again::PATIENCE, || {
            let profile = Profile::claim(folder)?;
            let needs = profile.needs()?;
            let place = Place::new(profile, Marks::system()?, Relays::Public);
            Ok(match needs {
                Needs::Nothing => {
                    let engine = place.engine(None)?;
                    (place, Stage::Starting, Some(engine))
                }
                Needs::Choice => (place, Stage::Asks(Asks::Choice), None),
                Needs::Passphrase => (place, Stage::Asks(Asks::Passphrase), None),
            })
        })
    };
    let (place, stage, engine) = match folder.as_ref().map(claim) {
        Some(None) => return,
        Some(Some(Ok((place, stage, engine)))) => (Some(place), stage, engine),
        Some(Some(Err(why))) => (None, Stage::Failed(why.to_string()), None),
        None => (None, Stage::Failed(NO_PROFILE.into()), None),
    };
    let ours = folder.filter(|_| place.is_some());
    let files = browser_files(ours.as_deref());
    let window_files = files.clone();
    tauri::Builder::default()
        .manage(App {
            place,
            stage: RwLock::new(stage),
            closing: Closing::default(),
            shown: Mutex::default(),
            joining: Joining::default(),
            notices: Notices::default(),
        })
        .on_window_event(|window, event| {
            let WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            let app = window.state::<App>();
            match app.closes() {
                Closes::Quit if app.closing.now() => return,
                Closes::Quit => {
                    let _ = window.emit("closing", ());
                }
                Closes::Tell => {
                    app.notices.told_x.store(true, Relaxed);
                    let _ = window.emit("keeping", ());
                }
                Closes::Hide => hide(window.app_handle()),
            }
            api.prevent_close();
        })
        .invoke_handler(tauri::generate_handler![
            home,
            make_profile,
            unlock,
            start_again,
            change_passphrase,
            messages,
            saw_late,
            read_up_to,
            send,
            unsent,
            close,
            make_group,
            invite,
            copy_invite,
            forget_invite,
            cancel_invite,
            saw_cancelled,
            join,
            stop_joining,
            saved_settings,
            change_settings,
            using,
            keep_running,
            quit
        ])
        .setup(move |app| {
            window(app, window_files.clone())?;
            let notices = &app.state::<App>().notices;
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = notices.window.set(window.hwnd()?.0 as isize);
            }
            // Without the icon, closing the window ends the app.
            if let Ok(icon) = clock(app) {
                let _ = notices.clock.set(icon);
            }
            #[cfg(windows)]
            if let Some(profile) = &ours {
                let handle = app.handle().clone();
                let popups = popup::Windows::new(profile, move || show(&handle));
                let _ = notices.popups.set(Box::new(popups));
            }
            if let Some(profile) = ours {
                let handle = app.handle().clone();
                let folder = profile.clone();
                std::thread::spawn(move || show_when_asked(&handle, &folder));
                std::thread::spawn(move || clear(&profile, &window_files));
            }
            if let Some(engine) = engine {
                async_runtime::spawn(start(app.handle().clone(), engine));
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the window can be made")
        .run(move |app, event| {
            if let RunEvent::Exit = event {
                stop(app, &files);
            }
        });
}
