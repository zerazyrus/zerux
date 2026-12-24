//! Self-update from the public release feed (`plugins.updater` in tauri.conf.json), in the states
//! the UI's update pill shows (`DesktopUpdateState`). The feed is checked 15 s after start, then
//! every hour; nothing is downloaded or installed until the user says so. A download is verified
//! against the public key in tauri.conf.json before anything on disk is replaced.
//!
//! `ZERUX_UPDATE_URL` reads the feed from that URL instead, for tests; plain http is allowed for a
//! loopback host only.

use std::sync::Mutex;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::{desktop, notifications};

const FEED_OVERRIDE: &str = "ZERUX_UPDATE_URL";
const FIRST_CHECK: Duration = Duration::from_secs(15);
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_NOTES: usize = 8;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Disabled,
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Downloaded,
    Error,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    enabled: bool,
    status: Status,
    channel: &'static str,
    current_version: String,
    host_arch: &'static str,
    app_arch: &'static str,
    running_under_arm64_translation: bool,
    available_version: Option<String>,
    downloaded_version: Option<String>,
    release_notes: Vec<Value>,
    omitted_release_count: u32,
    download_percent: Option<u8>,
    checked_at: Option<String>,
    message: Option<String>,
    error_context: Option<&'static str>,
    can_retry: bool,
}

impl UpdateState {
    fn new(current: String, enabled: bool) -> Self {
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        UpdateState {
            enabled,
            status: if enabled { Status::Idle } else { Status::Disabled },
            channel: "latest",
            current_version: current,
            host_arch: arch,
            app_arch: arch,
            running_under_arm64_translation: false,
            available_version: None,
            downloaded_version: None,
            release_notes: Vec::new(),
            omitted_release_count: 0,
            download_percent: None,
            checked_at: None,
            message: (!enabled).then(|| "Updates work in the installed app only.".into()),
            error_context: None,
            can_retry: false,
        }
    }

    fn settle(&mut self, status: Status) {
        self.status = status;
        self.download_percent = (status == Status::Downloaded).then_some(100);
        self.message = None;
        self.error_context = None;
        self.can_retry = status == Status::Downloaded;
    }

    fn fail(&mut self, status: Status, context: &'static str, message: String) {
        self.settle(status);
        self.message = Some(message);
        self.error_context = Some(context);
        self.can_retry = true;
    }

    /// A check, a download or an install is running, or a download waits for its restart.
    fn taken(&self) -> bool {
        matches!(self.status, Status::Disabled | Status::Checking | Status::Downloading | Status::Downloaded)
    }
}

pub struct Updates {
    state: Mutex<UpdateState>,
    found: Mutex<Option<Update>>,
    bytes: Mutex<Option<Vec<u8>>>,
}

fn feed_override() -> Option<Url> {
    std::env::var(FEED_OVERRIDE).ok().and_then(|url| Url::parse(&url).ok())
}

fn loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// Lets a loopback `ZERUX_UPDATE_URL` use plain http, which the updater refuses in release builds.
pub fn allow_test_feed(context: &mut tauri::Context) {
    if !feed_override().is_some_and(|url| url.scheme() == "http" && loopback(&url)) {
        return;
    }
    if let Some(Value::Object(updater)) = context.config_mut().plugins.0.get_mut("updater") {
        updater.insert("dangerousInsecureTransportProtocol".into(), true.into());
    }
}

/// The `- ` bullets of a release's notes, as the UI lists them.
fn release_note(version: &str, body: &str, released_at: Option<String>) -> Value {
    let bullets: Vec<&str> = body.lines().filter_map(|line| line.trim().strip_prefix("- ")).collect();
    let mut note = json!({
        "version": version,
        "items": bullets.iter().take(MAX_NOTES).collect::<Vec<_>>(),
        "totalItems": bullets.len(),
    });
    if let Some(at) = released_at {
        note["releasedAt"] = at.into();
    }
    note
}

fn change(app: &AppHandle, edit: impl FnOnce(&mut UpdateState)) -> UpdateState {
    let updates = app.state::<Updates>();
    let mut state = updates.state.lock().unwrap();
    edit(&mut state);
    let now = state.clone();
    drop(state);
    desktop::emit(app, "update", &now);
    now
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn start(app: &AppHandle) {
    let enabled = *notifications::IN_BUNDLE;
    app.manage(Updates {
        state: Mutex::new(UpdateState::new(app.package_info().version.to_string(), enabled)),
        found: Mutex::default(),
        bytes: Mutex::default(),
    });
    if !enabled {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            check(&app, false).await;
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

async fn fetch(app: &AppHandle) -> Result<Option<Update>, String> {
    let mut builder = app.updater_builder();
    if let Some(url) = feed_override() {
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    builder.build().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())
}

/// Reads the feed. False when it could not. An unasked check that fails is only logged: being
/// offline is no news.
async fn check(app: &AppHandle, asked: bool) -> bool {
    let before = {
        let updates = app.state::<Updates>();
        let mut state = updates.state.lock().unwrap();
        if state.taken() {
            return state.status == Status::Downloaded;
        }
        let before = state.clone();
        state.settle(Status::Checking);
        before
    };
    change(app, |_| {});
    match fetch(app).await {
        Ok(found) => {
            change(app, |state| {
                state.checked_at = Some(now());
                state.available_version = found.as_ref().map(|update| update.version.clone());
                state.release_notes = found
                    .iter()
                    .map(|update| {
                        let at = update.date.and_then(|date| chrono::DateTime::from_timestamp(date.unix_timestamp(), 0));
                        let at = at.map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true));
                        release_note(&update.version, update.body.as_deref().unwrap_or_default(), at)
                    })
                    .collect();
                state.settle(if found.is_some() { Status::Available } else { Status::UpToDate });
            });
            *app.state::<Updates>().found.lock().unwrap() = found;
            true
        }
        Err(error) => {
            eprintln!("[update] check failed: {error}");
            change(app, |state| {
                *state = before;
                if asked {
                    let status = if state.available_version.is_some() { Status::Available } else { Status::Error };
                    state.checked_at = Some(now());
                    state.fail(status, "check", error);
                }
            });
            false
        }
    }
}

async fn download(app: &AppHandle) -> bool {
    let Some(update) = app.state::<Updates>().found.lock().unwrap().clone() else { return false };
    {
        let updates = app.state::<Updates>();
        let mut state = updates.state.lock().unwrap();
        if state.taken() {
            return false;
        }
        state.settle(Status::Downloading);
        state.download_percent = Some(0);
    }
    change(app, |_| {});
    let (mut done, mut shown) = (0u64, 0u8);
    let bytes = update
        .download(
            |chunk, total| {
                done += chunk as u64;
                let percent = total.map_or(0, |total| (done * 100 / total.max(1)).min(100) as u8);
                if percent > shown {
                    shown = percent;
                    change(app, |state| state.download_percent = Some(percent));
                }
            },
            || {},
        )
        .await;
    match bytes {
        Ok(bytes) => {
            *app.state::<Updates>().bytes.lock().unwrap() = Some(bytes);
            change(app, |state| {
                state.downloaded_version = Some(update.version.clone());
                state.settle(Status::Downloaded);
            });
            true
        }
        Err(error) => {
            eprintln!("[update] download failed: {error}");
            change(app, |state| state.fail(Status::Available, "download", error.to_string()));
            false
        }
    }
}

/// Replaces the app bundle and starts the new version. Returns only when that failed.
async fn install(app: &AppHandle) {
    let updates = app.state::<Updates>();
    let update = updates.found.lock().unwrap().clone();
    let Some((update, bytes)) = update.zip(updates.bytes.lock().unwrap().take()) else { return };
    let (result, bytes) = tauri::async_runtime::spawn_blocking(move || (update.install(&bytes), bytes)).await.expect("install");
    match result {
        Ok(()) => app.restart(),
        Err(error) => {
            eprintln!("[update] install failed: {error}");
            *updates.bytes.lock().unwrap() = Some(bytes);
            change(app, |state| state.fail(Status::Downloaded, "install", error.to_string()));
        }
    }
}

fn snapshot(app: &AppHandle) -> UpdateState {
    app.state::<Updates>().state.lock().unwrap().clone()
}

#[tauri::command]
pub fn update_state(app: AppHandle) -> UpdateState {
    snapshot(&app)
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> Value {
    let checked = check(&app, true).await;
    json!({ "checked": checked, "state": snapshot(&app) })
}

#[tauri::command]
pub async fn update_download(app: AppHandle) -> Value {
    let done = download(&app).await;
    json!({ "accepted": done, "completed": done, "state": snapshot(&app) })
}

#[tauri::command]
pub async fn update_install(app: AppHandle, expected_version: Option<String>) -> Value {
    let ready = snapshot(&app).downloaded_version;
    if ready.is_some() && (expected_version.is_none() || expected_version == ready) {
        install(&app).await;
    }
    json!({ "accepted": false, "completed": false, "state": snapshot(&app) })
}

/// "Check for Updates…": says the result in a dialog, and offers the next step.
pub fn check_from_menu(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        check(&app, true).await;
        let state = snapshot(&app);
        let version = state.available_version.clone().unwrap_or_default();
        let (title, message, next) = match state.status {
            Status::Available if state.error_context.is_none() => {
                ("Update available", format!("Zerux {version} is available. You're running {}.", state.current_version), Some("Download"))
            }
            Status::Downloaded => (
                "Update ready",
                format!("Zerux {version} is ready to install. Zerux will restart, and running tasks will be interrupted."),
                Some("Restart"),
            ),
            Status::Downloading => ("Update downloading", format!("Zerux {version} is already downloading."), None),
            Status::UpToDate => ("You're up to date!", format!("Zerux {} is the newest version.", state.current_version), None),
            Status::Disabled => ("Updates unavailable", state.message.unwrap_or_default(), None),
            _ => ("Update check failed", state.message.unwrap_or_else(|| "Try again later.".into()), None),
        };
        let kind = if state.error_context.is_some() { MessageDialogKind::Warning } else { MessageDialogKind::Info };
        let mut dialog = app.dialog().message(message).title(title).kind(kind);
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.parent(&window);
        }
        if let Some(next) = next {
            dialog = dialog.buttons(MessageDialogButtons::OkCancelCustom(next.into(), "Later".into()));
        }
        let (answer, answered) = tokio::sync::oneshot::channel();
        dialog.show(move |yes| {
            let _ = answer.send(yes);
        });
        if next.is_some() && answered.await.unwrap_or(false) {
            if state.status == Status::Downloaded {
                install(&app).await;
            } else {
                download(&app).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_feeds_may_use_http() {
        assert!(loopback(&Url::parse("http://127.0.0.1:8000/latest.json").unwrap()));
        assert!(!loopback(&Url::parse("http://127.0.0.1.example.com/latest.json").unwrap()));
    }

    #[test]
    fn notes_keep_their_bullets_and_count_the_rest() {
        let body = (1..=10).map(|n| format!("- item {n}\n")).collect::<String>() + "footer";
        let note = release_note("1.2.3", &body, None);
        assert_eq!(note["items"].as_array().unwrap().len(), MAX_NOTES);
        assert_eq!((note["totalItems"].as_u64(), note.get("releasedAt")), (Some(10), None));
    }
}
