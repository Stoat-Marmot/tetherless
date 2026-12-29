//! The desktop app. The window asks for a few things by name, and this side does the work.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(test)]
mod tests;
mod view;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
    async_runtime::{self, RwLock},
    utils::config::WindowConfig,
    webview::NewWindowResponse,
};
use tetherless_client::{Engine, Node};
use tetherless_crypto::Invite;
use tetherless_net::Relays;
use tokio::sync::{Notify, broadcast::error::RecvError};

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
    Failed(String),
    Open(Node),
    Closed,
}

struct App {
    stage: RwLock<Stage>,
    closing: Closing,
    shown: Mutex<Option<Shown>>,
    joining: Joining,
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
        Stage::Closed => problem("Closing…"),
        Stage::Failed(why) => problem(&format!("Tetherless could not start: {why}")),
        Stage::Open(node) => view::home(node).map_err(|e| e.to_string())?,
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
        Stage::Open(node) => node.with(|e| e.saw_late(last)).map_err(|e| e.to_string()),
        _ => Ok(()),
    }
}

/// The person has read every message up to number `last`. Nobody else is told.
#[tauri::command]
async fn read_up_to(app: State<'_, App>, last: i64) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => node.with(|e| e.read_up_to(last)).map_err(|e| e.to_string()),
        _ => Ok(()),
    }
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
        self.shown.lock().unwrap_or_else(|e| e.into_inner())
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

async fn start(app: AppHandle, engine: Result<Engine, String>) {
    let opened = match engine {
        Ok(engine) => {
            let node = Node::start(engine, Relays::Public).await;
            node.map_err(|e| e.to_string())
        }
        Err(why) => Err(why),
    };
    let state = app.state::<App>();
    let mut events = None;
    let mut stage = state.stage.write().await;
    // The window may have been closed in the meantime.
    if let Stage::Starting = *stage {
        *stage = match opened {
            Ok(node) => {
                events = Some(node.events());
                Stage::Open(node)
            }
            Err(why) => Stage::Failed(why),
        };
    }
    drop(stage);
    let _ = app.emit("changed", ());
    let Some(mut events) = events else { return };
    loop {
        match events.recv().await {
            Err(RecvError::Closed) => return,
            // After missing some, the window reads everything again anyway.
            Ok(_) | Err(RecvError::Lagged(_)) => {}
        }
        let _ = app.emit("changed", ());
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
    let engine = match &folder {
        Some(folder) => Engine::open(folder, None).map_err(|e| e.to_string()),
        None => Err(NO_PROFILE.into()),
    };
    let ours = folder.filter(|_| engine.is_ok());
    let files = browser_files(ours.as_deref());
    let window_files = files.clone();
    tauri::Builder::default()
        .manage(App {
            stage: RwLock::new(Stage::Starting),
            closing: Closing::default(),
            shown: Mutex::default(),
            joining: Joining::default(),
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && !window.state::<App>().closing.now()
            {
                api.prevent_close();
                let _ = window.emit("closing", ());
            }
        })
        .invoke_handler(tauri::generate_handler![
            home,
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
            stop_joining
        ])
        .setup(move |app| {
            window(app, window_files.clone())?;
            if let Some(profile) = ours {
                std::thread::spawn(move || clear(&profile, &window_files));
            }
            async_runtime::spawn(start(app.handle().clone(), engine));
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
