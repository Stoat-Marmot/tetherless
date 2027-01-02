//! The desktop app. The window asks for a few things by name, and this side does the work.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod again;
mod backup;
mod emoji;
mod links;
mod locked;
mod notify;
mod place;
#[cfg(windows)]
mod popup;
mod startup;
#[cfg(test)]
mod tests;
mod view;

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock,
        atomic::{
            AtomicBool,
            Ordering::{Relaxed, SeqCst},
        },
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, RunEvent, State,
    Theme, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    async_runtime::{self, RwLock},
    image::Image,
    ipc::{InvokeBody, Request, Response},
    menu::{Menu, MenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    utils::config::{Color, WindowConfig},
    webview::NewWindowResponse,
};
use tetherless_client::{Engine, Event, Marks, Needs, Node, Profile, picture};
use tetherless_core::ChannelId;
use tetherless_crypto::Invite;
use tetherless_net::Relays;
use tokio::sync::{
    Notify,
    broadcast::{Receiver, error::RecvError},
};
use zeroize::Zeroizing;

use crate::{
    locked::{Access, Asks},
    notify::{Change, Closes, Colours, Popups, Settings, Watch},
    place::{Area, Monitor, Place, Screen, Track},
};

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
    access: Option<Access>,
    stage: RwLock<Stage>,
    closing: Closing,
    shown: Mutex<Option<Shown>>,
    joining: Joining,
    notices: Notices,
    places: Places,
    /// Where the backup goes that they are saving, or the one they are opening.
    picked: Mutex<Option<PathBuf>>,
    /// They save one backup at a time.
    saving: tokio::sync::Mutex<()>,
    /// The profile's folder, if it is ours.
    profile: Option<PathBuf>,
    /// The page is there, or took too long.
    drawn: AtomicBool,
}

/// How large the window is.
#[derive(Default)]
enum Size {
    /// For the passphrase, before the profile is open. Where it is does not count as its place.
    Small,
    /// It should grow, to this place if it was saved, but it is minimised.
    Grows(Option<Place>),
    /// Windows started the app, so it is only by the clock. This is where it was left.
    Hidden(Option<Place>),
    #[default]
    Whole,
}

/// Where the window is.
#[derive(Default)]
struct Places {
    size: Mutex<Size>,
    /// It moved, or changed its size.
    moved: Notify,
    /// The page shows nothing now, so the window can grow.
    blank: Notify,
    /// They want nothing to move on its own.
    still: AtomicBool,
    track: Mutex<Track>,
}

impl Places {
    fn whole(&self) -> bool {
        matches!(*lock(&self.size), Size::Whole)
    }
}

/// What it takes to tell them about messages while the chat is out of sight.
struct Notices {
    /// Something changed, so look again.
    look: Notify,
    /// The channel that the window shows, unless it shows the settings. The page says so.
    chat: Mutex<Option<ChannelId>>,
    /// The channel they were looking at when that was last checked.
    using: Mutex<Option<ChannelId>>,
    /// Our window's number in Windows.
    #[cfg(windows)]
    window: OnceLock<isize>,
    /// Whether the page has the keyboard. On Windows it can be wrong about that, so only tests use it.
    #[cfg(any(not(windows), test))]
    focus: AtomicBool,
    settings: Mutex<Settings>,
    /// Whether the settings are what was saved.
    loaded: AtomicBool,
    /// One change at a time, or two could undo each other.
    changing: async_runtime::Mutex<()>,
    unread: Mutex<BTreeMap<ChannelId, notify::Count>>,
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
            chat: Mutex::default(),
            using: Mutex::default(),
            #[cfg(windows)]
            window: OnceLock::new(),
            #[cfg(any(not(windows), test))]
            focus: AtomicBool::default(),
            settings: Mutex::new(Settings::UNKNOWN),
            loaded: AtomicBool::default(),
            changing: async_runtime::Mutex::new(()),
            unread: Mutex::default(),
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
        #[cfg(all(windows, not(test)))]
        let front = self
            .window
            .get()
            .is_some_and(|window| tetherless_front::in_front(*window));
        #[cfg(any(not(windows), test))]
        let front = self.focus.load(Relaxed);
        front
    }

    /// The channel they are looking at, in a window that they are using.
    fn using(&self) -> Option<ChannelId> {
        let chat = *lock(&self.chat);
        chat.filter(|_| self.in_front())
    }

    /// The page asks all the time, so only a change is worth looking again.
    fn check_using(&self) {
        let using = self.using();
        if std::mem::replace(&mut *lock(&self.using), using) != using {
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
    settle_place(window.app_handle());
    window.destroy().map_err(|e| e.to_string())
}

#[tauri::command]
async fn home(app: State<'_, App>) -> Result<view::Home, String> {
    let problem = |text: &str| view::Home {
        problem: Some(text.into()),
        ..Default::default()
    };
    let loaded = app.notices.loaded.load(Relaxed);
    let look = loaded.then(|| app.notices.settings().into());
    Ok(match &*app.stage.read().await {
        Stage::Starting => view::Home {
            look,
            opening: true,
            ..problem("Opening your profile…")
        },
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
            home.look = look;
            view::add_counts(&mut home, &lock(&app.notices.unread));
            home.passphrase = view::Passphrase {
                on: app.access.as_ref().is_some_and(Access::has_passphrase),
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
    channel: String,
    around: Option<i64>,
    read: i64,
) -> Result<view::Chat, String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::channel(&channel)
            .and_then(|channel| view::chat(node, channel, around, read))
            .map_err(|e| e.to_string()),
        _ => Ok(view::Chat::default()),
    }
}

/// The person has been told about the messages in a channel that arrived late, up to number `last`.
#[tauri::command]
async fn saw_late(app: State<'_, App>, channel: String, last: i64) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::channel(&channel)
            .and_then(|channel| node.with(|e| e.saw_late(channel, last)))
            .map_err(|e| e.to_string())?,
        _ => return Ok(()),
    }
    app.notices.look.notify_one();
    Ok(())
}

/// The person has read every message in a channel up to number `last`. Nobody else is told.
#[tauri::command]
async fn read_up_to(app: State<'_, App>, channel: String, last: i64) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::channel(&channel)
            .and_then(|channel| node.with(|e| e.read_up_to(channel, last)))
            .map_err(|e| e.to_string())?,
        _ => return Ok(()),
    }
    app.notices.look.notify_one();
    Ok(())
}

#[tauri::command]
async fn send(
    app: State<'_, App>,
    channel: String,
    text: String,
    answers: Option<i64>,
) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::send(node, &channel, &text, answers).map_err(|e| e.to_string()),
        _ => Err("the profile is not open".into()),
    }
}

/// Nobody else is told.
#[tauri::command]
async fn mute_channel(app: State<'_, App>, id: String, muted: bool) -> Result<(), String> {
    app.with(|node| view::mute(node, &id, muted)).await?;
    app.notices.look.notify_one();
    Ok(())
}

/// They know that messages from when they were away are missing in a channel.
#[tauri::command]
async fn saw_missed(app: State<'_, App>, id: String) -> Result<(), String> {
    app.with(|node| view::saw_missed(node, &id)).await
}

/// Nobody else is told.
#[tauri::command]
async fn still_here(app: State<'_, App>, id: String) -> Result<(), String> {
    app.with(|node| view::still_here(node, &id)).await
}

/// Returns how the page calls it.
#[tauri::command]
async fn make_channel(app: State<'_, App>, name: String) -> Result<String, String> {
    let make = |node: &Node| node.with(|e| e.make_channel(&name));
    let made = app.with(|node| view::change_group(node, make)).await;
    made.map(view::channel_id)
}

#[tauri::command]
async fn rename_channel(app: State<'_, App>, id: String, name: String) -> Result<(), String> {
    app.with(|node| {
        let id = view::channel(&id)?;
        view::change_group(node, |node| node.with(|e| e.rename_channel(id, &name)))
    })
    .await
}

/// Only after they said yes to it.
#[tauri::command]
async fn delete_channel(app: State<'_, App>, id: String) -> Result<(), String> {
    app.with(|node| {
        let id = view::channel(&id)?;
        view::change_group(node, |node| node.with(|e| e.delete_channel(id)))
    })
    .await
}

#[tauri::command]
async fn restore_channel(app: State<'_, App>, id: String) -> Result<(), String> {
    app.with(|node| {
        let id = view::channel(&id)?;
        view::change_group(node, |node| node.with(|e| e.restore_channel(id)))
    })
    .await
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

    /// What the menu by the clock does now, as it says itself.
    fn switches_to(&self) -> &'static str {
        match self.notices.settings().on {
            true => "off",
            false => "on",
        }
    }

    /// Turns notifications on or off. If that could not be saved, says what did not work.
    async fn switch(&self) -> Result<(), String> {
        let what = self.switches_to();
        let changed = self.change(|settings| settings.on = !settings.on).await;
        changed.map_err(|why| format!("Notifications could not be turned {what}: {why}"))
    }

    fn closes(&self) -> Closes {
        // If it is busy, it is open.
        let open = self.stage.try_read();
        let open = open.map_or(true, |stage| matches!(*stage, Stage::Open(_)));
        // Before that, there is nothing to keep running for.
        let open = open && self.places.whole();
        let icon = self.notices.clock.get().is_some();
        let told = self.notices.told_x.load(Relaxed);
        notify::closes(self.notices.settings(), open, icon, told)
    }
}

#[derive(serde::Serialize)]
struct Saved {
    #[serde(flatten)]
    settings: Settings,
    /// Whether Windows starts the app. It knows that itself, so this is not in the profile. Nothing on
    /// another system.
    starts: Option<bool>,
}

/// `None` until the profile is open and they could be read.
#[tauri::command]
async fn saved_settings(app: State<'_, App>) -> Result<Option<Saved>, String> {
    let open = matches!(*app.stage.read().await, Stage::Open(_));
    let known = open && app.notices.loaded.load(Relaxed);
    #[cfg(windows)]
    let starts = app.profile.as_deref().map(startup::starts);
    #[cfg(not(windows))]
    let starts = None;
    Ok(known.then(|| Saved {
        settings: app.notices.settings(),
        starts,
    }))
}

#[tauri::command]
async fn change_settings(
    app: State<'_, App>,
    window: WebviewWindow,
    change: Change,
) -> Result<(), String> {
    app.change(|settings| change.make(settings)).await?;
    if change.colours.is_some() {
        colour(&window, app.notices.settings().colours, false);
    }
    Ok(())
}

/// Has Windows start the app once they sign in, or not.
#[tauri::command]
async fn start_with_windows(app: State<'_, App>, on: bool) -> Result<(), String> {
    #[cfg(windows)]
    if let Some(profile) = &app.profile {
        return startup::set(profile, on);
    }
    let _ = (&app.profile, on);
    Err("This only works on Windows.".into())
}

/// The title bar and the page both go by this. `small` is whether it is the small window.
fn colour(window: &WebviewWindow, colours: Colours, small: bool) {
    let _ = window.set_theme(match colours {
        Colours::Windows => None,
        Colours::Light => Some(Theme::Light),
        Colours::Dark => Some(Theme::Dark),
    });
    let _ = window.set_background_color(background(window, small));
}

/// Saves the emoji they just used or the skin tone they picked, if any, and returns what is saved then.
#[tauri::command]
async fn saved_emoji(
    app: State<'_, App>,
    used: Option<String>,
    tone: Option<u8>,
) -> Result<emoji::Emoji, String> {
    app.with(|node| emoji::change(node, used, tone)).await
}

/// Whether they are using our window. `chat` is the channel it shows, if any, and `focus` whether the
/// page thinks that it has the keyboard.
#[tauri::command]
fn using(app: State<'_, App>, chat: Option<String>, focus: bool) -> bool {
    *lock(&app.notices.chat) = chat.and_then(|id| view::channel(&id).ok());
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
    *lock(&state.notices.chat) = None;
    state.notices.check_using();
    state.closing.forget();
    state.notices.told_x.store(false, Relaxed);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

/// Brings the window back, at the chat.
fn show(app: &AppHandle) {
    show_channel(app, None);
}

/// Without a channel, it shows the one they were in.
fn show_channel(app: &AppHandle, channel: Option<ChannelId>) {
    // Or they would see it empty. Whoever sets this shows it then. That can happen between these two, so
    // this looks again once it is covered.
    let drawn = || app.state::<App>().drawn.load(SeqCst);
    if !drawn() {
        cover(app, true);
    }
    if drawn() {
        reveal(app);
    }
    if let Some(window) = app.get_webview_window("main") {
        appear(&window);
        let _ = window.show();
        let _ = window.unminimize();
        to_front(&window);
    }
    let _ = app.emit("shown", channel.map(view::channel_id));
    // The taskbar forgot the count.
    app.state::<App>().notices.look.notify_one();
}

/// Never `set_focus` on Windows: if it is refused, it presses the Alt key for them, and another program
/// may have the keyboard then.
fn to_front(window: &WebviewWindow) {
    #[cfg(windows)]
    if let Ok(handle) = window.hwnd() {
        let handle = handle.0 as isize;
        // In turn, since showing it happens there too.
        let _ = window.run_on_main_thread(move || {
            tetherless_front::bring_to_front(handle);
        });
    }
    #[cfg(not(windows))]
    let _ = window.set_focus();
}

/// Puts the window in its place, if Windows started the app and it was never shown.
fn appear(window: &WebviewWindow) {
    let places = &window.state::<App>().places;
    let waits = {
        let mut size = lock(&places.size);
        match *size {
            Size::Hidden(saved) => {
                *size = Size::Whole;
                Some(saved)
            }
            _ => None,
        }
    };
    if let Some(saved) = waits {
        // The monitors may not have been on yet when Windows started, or have changed since.
        let to = saved.and_then(|place| place.fit(&monitors(window.app_handle())));
        if let Some(to) = to {
            put(window, to);
        }
        placed(window, to, saved);
    }
}

/// They opened the app again, and expect to see it.
fn show_when_asked(app: &AppHandle, profile: &Path) {
    // Those that a crash left behind.
    again::asked(profile);
    again::closing(profile, false);
    while !*lock(&app.state::<App>().notices.ended) {
        // Once it is gone, the app is closing. Then the new copy has to open one itself.
        if app.get_webview_window("main").is_some() && again::asked(profile) {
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
        settle_place(app);
        let _ = window.destroy();
    } else {
        show(app);
        let _ = app.emit("closing", ());
    }
}

/// How long something that they clicked may take before we say that we are still at it.
const LONG: Duration = Duration::from_secs(5);

/// Does `late` if what this returns is still there after `limit`.
///
/// On a thread of its own. Whatever waits for a busy profile holds up the others, also timers.
fn unless_done_in(limit: Duration, late: impl FnOnce() + Send + 'static) -> mpsc::Sender<()> {
    let (working, done) = mpsc::channel();
    std::thread::spawn(move || {
        if done.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
            late();
        }
    });
    working
}

const TURN_OFF: &str = "Turn notifications off";
const TURN_ON: &str = "Turn notifications on";

fn slow(what: &str) -> String {
    format!(
        "Turning notifications {what} takes longer than usual, because the app is busy. \
         Settings shows whether it worked."
    )
}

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
                let what = app.state::<App>().switches_to();
                let stuck = app.clone();
                let working = unless_done_in(LONG, move || {
                    show(&stuck);
                    let _ = stuck.emit("unswitched", slow(what));
                });
                async_runtime::spawn(async move {
                    let failed = app.state::<App>().switch().await.err();
                    drop(working);
                    // The page may be showing them.
                    let _ = app.emit("changed", ());
                    if let Some(why) = failed {
                        // There is no other place to say it, and the menu has closed.
                        show(&app);
                        let _ = app.emit("unswitched", why);
                    }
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
        // Noted, or `check_using` would not see that they left if it never saw them come.
        let using = notices.using();
        *lock(&notices.using) = using;
        let step = watch.step(&unread, using, notices.settings(), Instant::now());
        if step.clear {
            notices.clear();
        }
        let was_broken = lock(&notices.broken).is_some();
        if let Some(popup) = &step.popup {
            notices.show(popup);
        }
        let count = step.counts.values().map(notify::Count::told).sum();
        if count == 0 {
            // There is nothing left that they were not told about.
            *lock(&notices.broken) = None;
        }
        let broken = lock(&notices.broken).is_some();
        draw(count);
        let before = std::mem::replace(&mut *lock(&notices.unread), step.counts.clone());
        if before != step.counts || broken != was_broken {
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

/// The page has this from a message, which anyone in the group can write.
#[tauri::command]
async fn open_link(url: String) -> Result<(), String> {
    let link = links::checked(&url).ok_or("Tetherless only opens links to websites.")?;
    let opened = async_runtime::spawn_blocking(move || links::open(&link)).await;
    if !matches!(opened, Ok(true)) {
        return Err("Windows could not open this link. You can copy it with a right-click.".into());
    }
    Ok(())
}

#[tauri::command]
async fn copy_link(url: String) -> Result<(), String> {
    let link = links::checked(&url).ok_or("Tetherless only copies links to websites.")?;
    if !copy(link.into()).await {
        return Err(
            "The link could not be copied. Another program may be using the clipboard.".into(),
        );
    }
    Ok(())
}

/// Everyone in the group is told, now or once they join one.
#[tauri::command]
async fn set_my_name(app: State<'_, App>, name: String) -> Result<(), String> {
    app.with(|node| view::set_my_name(node, &name)).await
}

/// Reads a file they chose for their picture, and returns it smaller, to choose a part of.
#[tauri::command]
async fn open_picture(request: Request<'_>) -> Result<Response, String> {
    let file = bytes(&request)?;
    let opened = async_runtime::spawn_blocking(move || picture::open(&file)).await;
    let opened = opened.map_err(|_| view::why_not(&tetherless_client::Error::BadPicture))?;
    opened.map(Response::new).map_err(|e| view::why_not(&e))
}

/// Takes what `open_picture` returned, with the part they chose as `part: x,y,side`, or nothing to
/// take their picture away. Everyone in the group is told, now or once they join one.
#[tauri::command]
async fn set_my_picture(app: State<'_, App>, request: Request<'_>) -> Result<(), String> {
    let preview = bytes(&request)?;
    let image = match preview.is_empty() {
        true => None,
        false => {
            let part = request.headers().get("part").and_then(|p| p.to_str().ok());
            let part = part.and_then(view::part).ok_or("No part was chosen.")?;
            Some(picture::make(&preview, part).map_err(|e| view::why_not(&e))?)
        }
    };
    app.with(|node| view::set_my_picture(node, image)).await
}

/// Someone's picture, or nothing if they have none.
#[tauri::command]
async fn picture(app: State<'_, App>, id: String) -> Result<Response, String> {
    let found = app.with(|node| view::picture(node, &id)).await;
    found.map(Response::new)
}

/// What the page sent as it is, and not as text.
fn bytes(request: &Request<'_>) -> Result<Vec<u8>, String> {
    match request.body() {
        InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        InvokeBody::Json(_) => Err("The picture could not be read.".into()),
    }
}

/// Nobody else is told.
#[tauri::command]
async fn set_nickname(app: State<'_, App>, id: String, name: String) -> Result<(), String> {
    app.with(|node| view::set_nickname(node, &id, &name)).await
}

#[tauri::command]
async fn make_group(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.create_community())).await?;
    Ok(())
}

/// Leaves the group, after they said yes to it.
#[tauri::command]
async fn leave_group(app: State<'_, App>, keep: bool) -> Result<(), String> {
    app.with(|node| node.with(|e| e.leave(keep))).await?;
    app.notices.look.notify_one();
    Ok(())
}

/// Deletes the chat that they kept when they left.
#[tauri::command]
async fn delete_kept_chat(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.delete_kept_chat())).await
}

/// Deletes what is left of a group that they were removed from or left, or one that only they are in.
#[tauri::command]
async fn delete_group(app: State<'_, App>) -> Result<(), String> {
    app.with(|node| node.with(|e| e.delete_group())).await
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

/// Removes someone from the group, makes them an admin, or takes that away. The page has asked first.
#[tauri::command]
async fn change_member(
    app: State<'_, App>,
    id: String,
    change: view::MemberChange,
    undoes: bool,
) -> Result<(), String> {
    let work = |node: &Node| view::change_member(node, &id, change, undoes);
    app.with(|node| view::change_group(node, work)).await
}

/// They compared the safety number with someone, or take that back. Nobody else is told.
#[tauri::command]
async fn set_checked(
    app: State<'_, App>,
    id: String,
    number: String,
    checked: bool,
) -> Result<(), String> {
    app.with(|node| view::set_checked(node, &id, &number, checked))
        .await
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
///
/// Also says whether Windows started it by itself.
fn profile(mut args: impl Iterator<Item = OsString>) -> Option<(PathBuf, bool)> {
    let first = args.next()?;
    let (folder, more) = (args.next()?, args.next());
    let quietly = more.as_deref().is_some_and(startup::is_quietly);
    if first != "--profile" || more.is_some() && !quietly || args.next().is_some() {
        return None;
    }
    // Without a \ at the end, so that each folder has only one name.
    let folder = std::path::absolute(folder).ok()?.components().collect();
    Some((folder, quietly))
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
    enter_with(app, asks, passphrase, None).await
}

/// The same, but a new profile is made from a backup, if there is one. It comes with its passphrase.
async fn enter_with(
    app: &AppHandle,
    asks: Asks,
    passphrase: Option<&str>,
    backup: Option<(&Path, &str)>,
) -> Result<(), String> {
    let entered = app
        .state::<App>()
        .enter_with(asks, passphrase, backup)
        .await;
    // First, or the chat shows in the small window.
    leave_small(app).await;
    match entered {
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
    #[cfg(windows)]
    if let Some(profile) = &app.state::<App>().profile {
        startup::refresh(profile);
    }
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
    let state = app.state::<App>();
    match state.start(engine).await {
        Some(events) => opened(&app, events),
        None => {
            let _ = app.emit("changed", ());
            // Out of sight, nobody would hear that it could not start.
            let failed = matches!(*state.stage.read().await, Stage::Failed(_));
            let hidden = matches!(*lock(&state.places.size), Size::Hidden(_));
            if failed && hidden {
                show(&app);
            }
        }
    }
}

fn is_ours(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
}

fn settings(to: Option<Place>, small: bool) -> WindowConfig {
    // Tauri wants these at a scale of 1.
    let part = |part: fn(Area) -> f64| to.map(|to| part(to.window) / to.screen.scale);
    WindowConfig {
        label: "main".into(),
        url: WebviewUrl::App("index.html".into()),
        title: "Tetherless".into(),
        x: part(|a| a.x.into()),
        y: part(|a| a.y.into()),
        width: part(|a| a.width.into()).unwrap_or(USUAL.0),
        height: part(|a| a.height.into()).unwrap_or(USUAL.1),
        // Or it shows in the wrong colour, and before it is in its place.
        visible: false,
        min_width: (!small).then_some(SMALLEST.0),
        min_height: (!small).then_some(SMALLEST.1),
        resizable: !small,
        maximizable: !small,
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

/// The size of a window that was never moved, at a scale of 1.
const USUAL: (f64, f64) = (1100.0, 720.0);
/// They cannot make it smaller than this.
const SMALLEST: (f64, f64) = (640.0, 420.0);

/// About the size for each question. The page says how much it really needs.
fn small(asks: Asks) -> (f64, f64) {
    match asks {
        Asks::Choice => (480.0, 362.0),
        Asks::Passphrase => (480.0, 243.0),
    }
}

/// A monitor, as Tauri describes it.
fn monitor(from: &tauri::Monitor) -> Monitor {
    let area = |at: &PhysicalPosition<i32>, size: &PhysicalSize<u32>| Area {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
    };
    let free = from.work_area();
    Monitor {
        screen: Screen {
            area: area(from.position(), from.size()),
            scale: from.scale_factor(),
        },
        free: area(&free.position, &free.size),
    }
}

/// Where the window is now, unless it is minimised. Then it is nowhere.
fn place_of(window: &WebviewWindow) -> Option<Place> {
    if window.is_minimized().ok()? {
        return None;
    }
    let (at, size) = (window.outer_position().ok()?, window.inner_size().ok()?);
    let outer = window.outer_size().ok()?;
    Some(Place {
        window: Area {
            x: at.x,
            y: at.y,
            width: size.width,
            height: size.height,
        },
        frame: (
            outer.width.saturating_sub(size.width),
            outer.height.saturating_sub(size.height),
        ),
        maximised: window.is_maximized().ok()?,
        screen: monitor(&window.current_monitor().ok()??).screen,
    })
}

/// What a maximised window goes back to. Only Windows says so.
#[cfg(windows)]
fn back_of(window: &WebviewWindow) -> Option<Area> {
    if !window.is_maximized().ok()? {
        return None;
    }
    let state = window.state::<App>();
    let back = tetherless_front::goes_back_to(*state.notices.window.get()?)?;
    let on = monitor(&window.current_monitor().ok()??);
    Some(on.with_taskbar(Area {
        x: back.left,
        y: back.top,
        width: back.right.abs_diff(back.left),
        height: back.bottom.abs_diff(back.top),
    }))
}

#[cfg(not(windows))]
fn back_of(_window: &WebviewWindow) -> Option<Area> {
    None
}

/// Notes where the window is for now.
fn note_place(app: &AppHandle) {
    if !app.state::<App>().places.whole() {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Ok(monitors) = window.available_monitors() else {
        return;
    };
    let screens = monitors.iter().map(|m| monitor(m).screen).collect();
    let (now, back) = (place_of(&window), back_of(&window));
    lock(&app.state::<App>().places.track).note(now, back, screens);
}

/// It moved, changed its size, or came back after it was minimised.
fn moved(app: &AppHandle) {
    note_place(app);
    let places = &app.state::<App>().places;
    places.moved.notify_one();
    let waits = matches!(*lock(&places.size), Size::Grows(_));
    if waits {
        grow(app, false);
    }
}

/// They leave the window here. This does not save it.
fn settle_place(app: &AppHandle) {
    note_place(app);
    lock(&app.state::<App>().places.track).settle();
}

/// How long the window must stay where it is before that is saved.
const SETTLED: Duration = Duration::from_secs(1);

/// Saves where the window is each time they have moved it. The PC may shut down without warning.
async fn follow(app: AppHandle) {
    let state = app.state::<App>();
    let places = &state.places;
    loop {
        while tokio::time::timeout(SETTLED, places.moved.notified())
            .await
            .is_ok()
        {}
        settle_place(&app);
        match &*state.stage.read().await {
            Stage::Starting => continue,
            Stage::Open(node) => save_place(places, node),
            // A profile that was never used is being replaced with a backup.
            Stage::Asks(_) => {}
            _ => return,
        }
        places.moved.notified().await;
    }
}

/// If it cannot be saved, the window opens where it did before. That is not worth a warning.
fn save_place(places: &Places, node: &Node) {
    let unsaved = lock(&places.track).take_unsaved();
    if let Some(place) = unsaved
        && node.with(|e| place.save(e)).is_err()
    {
        lock(&places.track).not_saved(place);
    }
}

/// The monitors, the main one first.
fn monitors(app: &AppHandle) -> Vec<Monitor> {
    let main = app.primary_monitor().ok().flatten();
    let all = app.available_monitors().unwrap_or_default();
    main.iter().chain(&all).map(monitor).collect()
}

/// How long the page may take to draw the chat before they see the window without it. It gives up waiting
/// for the chat before this.
const DRAWN: Duration = Duration::from_millis(1500);

/// Opens the window where they left it, wherever the mouse is. If it has to ask something first, it is
/// small and in the middle of the main monitor: only an open profile says where it was left. Nobody sees
/// it until `reveal`. With `quietly`, it stays hidden.
fn open_window(
    app: &tauri::App,
    files: PathBuf,
    saved: Option<Place>,
    asks: Option<Asks>,
    quietly: bool,
) -> tauri::Result<()> {
    let monitors = monitors(app.handle());
    let to = match asks {
        Some(asks) => monitors.first().map(|m| m.middle(small(asks), None)),
        None => saved.and_then(|place| place.fit(&monitors)),
    };
    if asks.is_some() {
        *lock(&app.state::<App>().places.size) = Size::Small;
    }
    let settings = WindowConfig {
        // Or what they type elsewhere would go to a chat that they cannot see. `show_channel` asks for it.
        focus: !quietly,
        ..settings(to, asks.is_some())
    };
    window(app, files, &settings)?;
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    let notices = &app.state::<App>().notices;
    if notices.loaded.load(Relaxed) {
        colour(&window, notices.settings().colours, asks.is_some());
    } else {
        let _ = window.set_background_color(background(&window, asks.is_some()));
    }
    if let Some(to) = to {
        put(&window, to);
    }
    match (asks, monitors.first(), place_of(&window)) {
        (Some(asks), Some(main), Some(now)) => {
            put(&window, main.middle(small(asks), Some(now.frame)));
        }
        (Some(_), _, _) => {}
        (None, _, _) if quietly => {
            // Windows tells us too little about a hidden window to follow it.
            *lock(&app.state::<App>().places.size) = Size::Hidden(saved);
            return Ok(());
        }
        (None, _, _) => placed(&window, to, saved),
    }
    cover(app.handle(), true);
    // Never `set_focus`: they may be using another window by now.
    window.show()
}

/// The page is there, or takes too long. Nothing happens if they see the window already. Gives whether
/// it can be seen now, or is gone.
fn reveal(app: &AppHandle) -> bool {
    cover(app, false)
}

/// Tries again until it works. Windows should never refuse to show the window, but nobody could see it
/// then.
async fn insist(works: impl Fn() -> bool, every: Duration) {
    for _ in 0..60 {
        if works() {
            return;
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(windows)]
fn cover(app: &AppHandle, is: bool) -> bool {
    match app.get_webview_window("main").map(|w| w.hwnd()) {
        Some(Ok(window)) => tetherless_front::cover(window.0 as isize, is),
        _ => true,
    }
}

#[cfg(not(windows))]
fn cover(_app: &AppHandle, _is: bool) -> bool {
    true
}

/// The page has drawn the chat, or what it has to ask. Before that, they would see an empty window.
#[tauri::command]
fn ready(app: AppHandle) {
    app.state::<App>().drawn.store(true, SeqCst);
    reveal(&app);
}

/// What the window shows until the page is there. The page starts with the same colour, see `style.css`.
fn background(window: &WebviewWindow, small: bool) -> Option<Color> {
    let dark = matches!(window.theme(), Ok(Theme::Dark));
    Some(match (small, dark) {
        (true, false) => Color(0xff, 0xff, 0xff, 0xff),
        (true, true) => Color(0x11, 0x0b, 0x26, 0xff),
        (false, false) => Color(0x2f, 0x9b, 0xe8, 0xff),
        (false, true) => Color(0x1b, 0x0f, 0x4d, 0xff),
    })
}

/// Tauri takes the place of a new window without saying which monitor's scale it is for, so it can be a
/// little off. Moving it to another scale changes its size, so this checks both again.
fn put(window: &WebviewWindow, to: Place) {
    let at = PhysicalPosition::new(to.window.x, to.window.y);
    let size = PhysicalSize::new(to.window.width, to.window.height);
    for _ in 0..2 {
        if window.outer_position().is_ok_and(|now| now != at) {
            let _ = window.set_position(at);
        }
        if window.inner_size().is_ok_and(|now| now != size) {
            let _ = window.set_size(size);
        }
    }
}

/// The window was put here, and is followed from now on.
fn placed(window: &WebviewWindow, to: Option<Place>, saved: Option<Place>) {
    let app = window.app_handle();
    let maximised = to.is_some_and(|to| to.maximised);
    // Before it is maximised, so it knows what to go back to. Only Windows says at once where the
    // window is, so elsewhere this starts with where it should be.
    let exact = cfg!(windows);
    let now = place_of(window);
    // Then it is not where it goes back to.
    let already = now.is_some_and(|now| now.maximised);
    let now = now
        .filter(|_| !already)
        .map(|now| Place { maximised, ..now });
    let at = if exact { now.or(to) } else { to.or(now) };
    lock(&app.state::<App>().places.track).opened(at.or(saved), saved.is_some(), exact);
    if maximised && !already {
        let _ = window.maximize();
    }
    async_runtime::spawn(follow(app.clone()));
}

/// Where the small window grows to.
fn grows_to(window: &WebviewWindow, saved: Option<Place>) -> Option<Place> {
    if let Some(place) = saved {
        return place.fit(&monitors(window.app_handle()));
    }
    let on = window.current_monitor().ok().flatten()?;
    let frame = place_of(window).map(|now| now.frame);
    Some(monitor(&on).middle(USUAL, frame))
}

/// Has the page show nothing but its plain colour, before the window grows.
async fn make_blank(app: &AppHandle) {
    let places = &app.state::<App>().places;
    let _ = app.emit("growing", ());
    // It does not answer while it is minimised.
    let _ = tokio::time::timeout(Duration::from_millis(250), places.blank.notified()).await;
}

/// The page shows nothing now.
#[tauri::command]
fn blank(app: State<'_, App>, still: bool) {
    app.places.still.store(still, Relaxed);
    app.places.blank.notify_one();
}

/// Once nothing is asked any more, the small window becomes the whole one.
async fn leave_small(app: &AppHandle) {
    let state = app.state::<App>();
    let saved = match &*state.stage.read().await {
        Stage::Asks(_) | Stage::Closed => return,
        Stage::Open(node) => {
            // Before it grows, or it would change its colours after that.
            if state.notices.load(node).is_ok()
                && let Some(window) = app.get_webview_window("main")
            {
                colour(&window, state.notices.settings().colours, true);
            }
            node.with(|e| Place::load(e))
        }
        _ => None,
    };
    make_blank(app).await;
    {
        // Not twice, if they clicked twice.
        let mut size = lock(&state.places.size);
        if !matches!(*size, Size::Small) {
            return;
        }
        *size = Size::Grows(saved);
    }
    let (done, grown) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    // All in one go there, so nobody sees it halfway.
    let asked = app.run_on_main_thread(move || {
        grow(&handle, true);
        let _ = done.send(());
    });
    if asked.is_ok() {
        let _ = grown.await;
    }
}

/// Moves it to where they left it. It is never hidden or shown for that, so it stays in front if they
/// waited for it, and behind if they are using another window by now.
fn grow(app: &AppHandle, slowly: bool) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    // Then this comes again once it is not.
    if minimised(&window) {
        return;
    }
    let places = &app.state::<App>().places;
    let size = &places.size;
    let saved = match &*lock(size) {
        Size::Grows(saved) => *saved,
        _ => return,
    };
    // Or each step would start this again.
    *lock(size) = Size::Small;
    let to = grows_to(&window, saved);
    let _ = window.set_resizable(true);
    let _ = window.set_maximizable(true);
    let slowly = slowly && !places.still.load(Relaxed);
    if !to.is_some_and(|to| slowly && glide(&window, to)) {
        // Some ways to minimise it do not wait until it has grown.
        if minimised(&window) {
            *lock(size) = Size::Grows(saved);
            return;
        }
        if let Some(to) = to {
            put(&window, to);
        }
        not_smaller(&window);
    }
    *lock(size) = Size::Whole;
    placed(&window, to, saved);
}

/// How long the window takes to grow.
#[cfg(windows)]
const GROWS: Duration = Duration::from_millis(250);

/// Grows as evenly as the monitor can show, and says whether it got there. The browser part is too slow
/// for that and leaves black edges, so it is not shown meanwhile. The window has the same colour.
#[cfg(windows)]
fn glide(window: &WebviewWindow, to: Place) -> bool {
    let state = window.state::<App>();
    let Some(&handle) = state.notices.window.get() else {
        return false;
    };
    let on = monitors(window.app_handle());
    let on = on.iter().find(|on| on.screen == to.screen);
    let (Some(from), Some(on)) = (place_of(window), on) else {
        return false;
    };
    // Its size would change on the way.
    if from.screen.scale != to.screen.scale {
        return false;
    }
    let frame = from.frame;
    let (start, back) = (from.outer(), Place { frame, ..to }.outer());
    let end = if to.maximised { on.filled(frame) } else { back };
    let page: &tauri::Webview = window.as_ref();
    let _ = page.hide();
    let still = tetherless_front::Still::new(handle);
    let began = Instant::now();
    loop {
        // By the time, not by the step, so it is as smooth as the monitor is fast.
        let part = began.elapsed().as_secs_f64() / GROWS.as_secs_f64();
        if minimised(window)
            || !tetherless_front::put(handle, start.towards(end, part).into())
            || part >= 1.0
        {
            break;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    let there = if minimised(window) {
        false
    } else if to.maximised {
        // This ends being maximised, so it comes first.
        not_smaller(window);
        // It is as large already, so nothing moves. Only then can it learn what to go back to, or it goes
        // there first.
        let _ = window.maximize();
        tetherless_front::maximise(handle, on.without_taskbar(back).into())
            && back_of(window) == Some(back)
    } else {
        not_smaller(window);
        place_of(window).is_some_and(|now| now.window == to.window)
    };
    drop(still);
    let _ = page.show();
    // Hiding it took the keyboard away from it.
    if state.notices.in_front() {
        let _ = page.set_focus();
    }
    there
}

#[cfg(not(windows))]
fn glide(_window: &WebviewWindow, _to: Place) -> bool {
    false
}

#[cfg(windows)]
impl From<Area> for tetherless_front::Back {
    fn from(at: Area) -> Self {
        Self {
            left: at.x,
            top: at.y,
            right: at.x.saturating_add_unsigned(at.width),
            bottom: at.y.saturating_add_unsigned(at.height),
        }
    }
}

fn minimised(window: &WebviewWindow) -> bool {
    window.is_minimized().unwrap_or(false)
}

/// The whole window cannot become smaller than this.
fn not_smaller(window: &WebviewWindow) {
    let _ = window.set_min_size(Some(LogicalSize::new(SMALLEST.0, SMALLEST.1)));
}

/// How much room the page needs for what it asks, in real pixels. Its middle stays where it is.
#[tauri::command]
fn fit(app: State<'_, App>, window: WebviewWindow, width: u32, height: u32) {
    if !matches!(*lock(&app.places.size), Size::Small) {
        return;
    }
    let on = window.current_monitor().ok().flatten();
    if let (Some(now), Some(on)) = (place_of(&window), on) {
        put(&window, now.resized((width, height), &monitor(&on)));
    }
}

fn window(app: &tauri::App, files: PathBuf, settings: &WindowConfig) -> tauri::Result<()> {
    WebviewWindowBuilder::from_config(app, settings)?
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
            // The PC may be shutting down, right after they moved it.
            lock(&state.places.track).settle();
            save_place(&state.places, &node);
            node.stop().await;
        }
    });
    delete(files);
}

fn main() {
    let (folder, quietly) = profile(std::env::args_os().skip(1)).unzip();
    let quietly = quietly.unwrap_or_default();
    // Windows still starts it after the profile was deleted. There is nobody to ask for a new one.
    if quietly && !folder.as_deref().is_some_and(Profile::is_in) {
        return;
    }
    let claim = |folder: &PathBuf| {
        let waits = (!quietly).then_some((again::PATIENCE, again::CLOSES));
        again::open(folder, waits, || {
            let profile = Profile::claim(folder)?;
            // Before it takes its time to open, since another copy may ask by then.
            again::runs(folder);
            let needs = profile.needs()?;
            let access = Access::new(profile, Marks::system()?, Relays::Public);
            Ok(match needs {
                Needs::Nothing => {
                    let engine = access.engine(None)?;
                    (access, Stage::Starting, Some(engine))
                }
                Needs::Choice => (access, Stage::Asks(Asks::Choice), None),
                Needs::Passphrase => (access, Stage::Asks(Asks::Passphrase), None),
            })
        })
    };
    let (access, stage, engine) = match folder.as_ref().map(claim) {
        Some(None) => return,
        Some(Some(Ok((access, stage, engine)))) => (Some(access), stage, engine),
        Some(Some(Err(why))) => (None, Stage::Failed(why.to_string()), None),
        None => (None, Stage::Failed(NO_PROFILE.into()), None),
    };
    let asks = match stage {
        Stage::Asks(asks) => Some(asks),
        _ => None,
    };
    let ours = folder.filter(|_| access.is_some());
    let notices = Notices::default();
    // So that the window has its colours from the start.
    if let Some(settings) = engine.as_ref().and_then(|e| Settings::of(e).ok()) {
        *lock(&notices.settings) = settings;
        notices.loaded.store(true, Relaxed);
    }
    let files = browser_files(ours.as_deref());
    let window_files = files.clone();
    let closes = ours.clone();
    tauri::Builder::default()
        .manage(App {
            access,
            stage: RwLock::new(stage),
            closing: Closing::default(),
            shown: Mutex::default(),
            joining: Joining::default(),
            notices,
            places: Places::default(),
            picked: Mutex::default(),
            saving: tokio::sync::Mutex::default(),
            profile: ours.clone(),
            drawn: AtomicBool::new(false),
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Moved(_) | WindowEvent::Resized(_) = event {
                moved(window.app_handle());
            }
            let WindowEvent::CloseRequested { api, .. } = event else {
                return;
            };
            let app = window.state::<App>();
            match app.closes() {
                Closes::Quit if app.closing.now() => return settle_place(window.app_handle()),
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
            backup::pick_backup,
            backup::save_backup,
            backup::check_backup,
            backup::restore,
            backup::use_this_pc,
            backup::saw_move,
            messages,
            saw_late,
            read_up_to,
            send,
            make_channel,
            rename_channel,
            delete_channel,
            restore_channel,
            mute_channel,
            saw_missed,
            still_here,
            unsent,
            close,
            set_my_name,
            open_picture,
            set_my_picture,
            picture,
            set_nickname,
            leave_group,
            delete_kept_chat,
            delete_group,
            make_group,
            invite,
            copy_invite,
            forget_invite,
            cancel_invite,
            change_member,
            set_checked,
            saw_cancelled,
            join,
            stop_joining,
            saved_settings,
            change_settings,
            start_with_windows,
            saved_emoji,
            open_link,
            copy_link,
            using,
            keep_running,
            ready,
            fit,
            blank,
            quit
        ])
        .setup(move |app| {
            let place = engine.as_ref().and_then(Place::load);
            let quietly = quietly && engine.is_some();
            open_window(app, window_files.clone(), place, asks, quietly)?;
            let notices = &app.state::<App>().notices;
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = notices.window.set(window.hwnd()?.0 as isize);
            }
            // Without the icon, closing the window ends the app.
            match clock(app) {
                Ok(icon) => {
                    let _ = notices.clock.set(icon);
                }
                // There would be no other way to reach it.
                Err(_) if quietly => show(app.handle()),
                Err(_) => {}
            }
            #[cfg(windows)]
            if let Some(profile) = &ours {
                let handle = app.handle().clone();
                let popups = popup::Windows::new(profile, move |at| show_channel(&handle, at));
                let _ = notices.popups.set(Box::new(popups));
            }
            if let Some(profile) = ours {
                let handle = app.handle().clone();
                let folder = profile.clone();
                std::thread::spawn(move || show_when_asked(&handle, &folder));
                std::thread::spawn(move || clear(&profile, &window_files));
            }
            let handle = app.handle().clone();
            async_runtime::spawn(async move {
                tokio::time::sleep(DRAWN).await;
                handle.state::<App>().drawn.store(true, SeqCst);
                insist(|| reveal(&handle), Duration::from_secs(1)).await;
            });
            if let Some(engine) = engine {
                async_runtime::spawn(start(app.handle().clone(), engine));
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the window can be made")
        .run(move |app, event| {
            if let RunEvent::Exit = event {
                if let Some(profile) = &closes {
                    again::closing(profile, true);
                }
                stop(app, &files);
                if let Some(profile) = &closes {
                    again::closing(profile, false);
                }
            }
        });
}
