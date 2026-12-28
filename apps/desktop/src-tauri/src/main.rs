//! The desktop app. The window asks for a few things by name, and this side does the work.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(test)]
mod tests;
mod view;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, Url, WebviewUrl, WebviewWindowBuilder,
    async_runtime::{self, RwLock},
    webview::NewWindowResponse,
};
use tetherless_client::{Engine, Event, Node};
use tetherless_net::Relays;
use tokio::sync::broadcast::error::RecvError;

const NO_PROFILE: &str = "This test version needs to be told which profile to open.";
const CLEANUP_FAILED: &str = "Old messages and keys could not be deleted. Is the disk full?";
const CANNOT_SEND: &str = "Nothing can be sent, because this PC could not save it first. Is the \
                           disk full? It keeps trying.";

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
    notices: Mutex<Vec<&'static str>>,
}

impl App {
    fn notices(&self) -> std::sync::MutexGuard<'_, Vec<&'static str>> {
        self.notices.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[tauri::command]
async fn home(app: State<'_, App>) -> Result<view::Home, String> {
    let problem = |text: &str| view::Home {
        problem: Some(text.into()),
        ..Default::default()
    };
    let mut home = match &*app.stage.read().await {
        Stage::Starting => problem("Opening your profile…"),
        Stage::Closed => problem("Closing…"),
        Stage::Failed(why) => problem(&format!("Tetherless could not start: {why}")),
        Stage::Open(node) => view::home(node).map_err(|e| e.to_string())?,
    };
    home.notices.clone_from(&app.notices());
    Ok(home)
}

#[tauri::command]
async fn messages(app: State<'_, App>) -> Result<view::Chat, String> {
    match &*app.stage.read().await {
        Stage::Open(node) => view::chat(node).map_err(|e| e.to_string()),
        _ => Ok(view::Chat::default()),
    }
}

#[tauri::command]
async fn send(app: State<'_, App>, text: String) -> Result<(), String> {
    match &*app.stage.read().await {
        Stage::Open(node) => node.send(&text).map_err(|e| e.to_string()),
        _ => Err("the profile is not open".into()),
    }
}

/// The usual profile is left alone until this app is ready for real use, so there is no default.
fn profile() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    match (args.next()?.to_str()?, args.next(), args.next()) {
        ("--profile", Some(folder), None) => Some(folder.into()),
        _ => None,
    }
}

async fn open(folder: &Path) -> Result<Node, tetherless_client::Error> {
    let engine = Engine::open(folder, None)?;
    Node::start(engine, Relays::Public).await
}

async fn start(app: AppHandle, folder: Option<PathBuf>) {
    let opened = match &folder {
        Some(folder) => open(folder).await.map_err(|e| e.to_string()),
        None => Err(NO_PROFILE.into()),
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
            Ok(Event::CleanupFailed) => state.notices().push(CLEANUP_FAILED),
            Ok(Event::CannotSend) => state.notices().push(CANNOT_SEND),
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

fn window(app: &tauri::App, files: PathBuf) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Tetherless")
        .inner_size(1100.0, 720.0)
        .min_inner_size(640.0, 420.0)
        // The browser part must not keep chats, or what was typed, in files of its own.
        .incognito(true)
        .general_autofill_enabled(false)
        .data_directory(files)
        .additional_browser_args(BROWSER_OPTIONS)
        .devtools(false)
        .on_navigation(is_ours)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()?;
    Ok(())
}

/// Deletes what the browser part left behind if the app crashed or was forced to close. A crash
/// report can hold what was on the screen.
///
/// Another window may be using the same folder. It cannot be renamed then, so nothing in it is lost.
fn clear(files: &Path) {
    let old = files.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    // After a crash, the browser part takes a moment to close.
    for _ in 0..20 {
        if !files.exists() || std::fs::rename(files, &old).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_dir_all(&old);
}

/// Closes the profile properly, then removes the browser part's files.
fn stop(app: &AppHandle, files: &Path) {
    let state = app.state::<App>();
    let last = async_runtime::block_on(async {
        let last = std::mem::replace(&mut *state.stage.write().await, Stage::Closed);
        match last {
            Stage::Open(node) => {
                node.stop().await;
                true
            }
            _ => false,
        }
    });
    // If it never opened, another window may be using the same profile and files.
    for _ in 0..if last { 20 } else { 0 } {
        if std::fs::remove_dir_all(files).is_ok() || !files.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn main() {
    let folder = profile();
    let files = match &folder {
        Some(folder) => folder.join("window"),
        None => std::env::temp_dir().join("tetherless-window"),
    };
    let window_files = files.clone();
    tauri::Builder::default()
        .manage(App {
            stage: RwLock::new(Stage::Starting),
            notices: Mutex::default(),
        })
        .invoke_handler(tauri::generate_handler![home, messages, send])
        .setup(move |app| {
            clear(&window_files);
            window(app, window_files)?;
            async_runtime::spawn(start(app.handle().clone(), folder));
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
