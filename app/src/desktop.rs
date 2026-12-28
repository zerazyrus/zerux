//! What the page may ask of its window and the system: the commands behind `bridge.js`.

use std::path::PathBuf;

use serde::Serialize;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager, Url, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tokio::sync::oneshot;

use crate::system;

/// Media larger than this is not read for the page.
const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;

/// Calls the page's listeners of `channel`.
pub fn emit(app: &AppHandle, channel: &str, payload: impl Serialize) {
    let Some(window) = app.get_webview_window("main") else { return };
    let (Ok(channel), Ok(payload)) = (serde_json::to_string(channel), serde_json::to_string(&payload)) else { return };
    let _ = window.eval(format!("window.__zeruxEmit?.({channel}, {payload})"));
}

pub fn reveal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Whether other devices reach this computer's Zerux, and where.
#[tauri::command]
pub async fn remote_state(server: tauri::State<'_, zerux_server::Server>) -> Result<serde_json::Value, String> {
    Ok(server.remote.state().await)
}

#[tauri::command]
pub async fn remote_set(server: tauri::State<'_, zerux_server::Server>, enabled: bool) -> Result<serde_json::Value, String> {
    server.remote.set(enabled).await
}

/// The way through a server of the user's own.
#[tauri::command]
pub async fn own_server_state(server: tauri::State<'_, zerux_server::Server>) -> Result<serde_json::Value, String> {
    server.own_server.state().await
}

#[tauri::command]
pub async fn own_server_set(server: tauri::State<'_, zerux_server::Server>, enabled: bool, domain: String, address: String) -> Result<serde_json::Value, String> {
    server.own_server.set(enabled, &domain, &address).await
}

/// The user's account, whose computers use each other.
/// Tells the page of every change of the user's account.
pub fn follow_account(app: &AppHandle, server: &zerux_server::Server) {
    let (app, account) = (app.clone(), std::sync::Arc::clone(&server.account));
    let mut changes = account.changes();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            emit(&app, "account", account.state());
        }
    });
}

#[tauri::command]
pub async fn account_state(server: tauri::State<'_, zerux_server::Server>) -> Result<serde_json::Value, String> {
    Ok(server.account.state())
}

#[tauri::command]
pub async fn account_sign_in(server: tauri::State<'_, zerux_server::Server>, address: String) -> Result<serde_json::Value, String> {
    let page = server.account.sign_in(&address)?;
    if !open_external(&page) {
        server.account.cancel_sign_in();
        return Err("The browser could not be opened.".into());
    }
    Ok(server.account.state())
}

#[tauri::command]
pub async fn account_cancel_sign_in(server: tauri::State<'_, zerux_server::Server>) -> Result<serde_json::Value, String> {
    server.account.cancel_sign_in();
    Ok(server.account.state())
}

#[tauri::command]
pub async fn account_sign_out(server: tauri::State<'_, zerux_server::Server>) -> Result<serde_json::Value, String> {
    Ok(server.account.sign_out().await)
}

#[tauri::command]
pub async fn account_set_reachable(server: tauri::State<'_, zerux_server::Server>, reachable: bool) -> Result<serde_json::Value, String> {
    server.account.set_reachable(reachable)
}

#[tauri::command]
pub async fn account_connect(server: tauri::State<'_, zerux_server::Server>, id: String) -> Result<serde_json::Value, String> {
    server.account.connect(&id).await
}

#[tauri::command]
pub async fn account_remove(server: tauri::State<'_, zerux_server::Server>, id: String) -> Result<(), String> {
    server.account.remove(&id).await
}

/// What the page keeps about the other computers it uses.
#[tauri::command]
pub async fn connections_get(server: tauri::State<'_, zerux_server::Server>) -> Result<Option<String>, String> {
    server.connections.get().await
}

#[tauri::command]
pub async fn connections_set(server: tauri::State<'_, zerux_server::Server>, document: String) -> Result<bool, String> {
    server.connections.set(&document).await
}

/// Called from whichever thread the system reports the click on.
pub fn notification_clicked(app: &AppHandle, tag: String) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        reveal(&handle);
        emit(&handle, "notification-click", tag);
    });
}

#[tauri::command]
pub fn window_reveal(app: AppHandle) {
    reveal(&app);
}

#[tauri::command]
pub fn window_drag(window: WebviewWindow) -> tauri::Result<()> {
    window.start_dragging()
}

#[tauri::command]
pub fn window_toggle_maximize(window: WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized()? { window.unmaximize() } else { window.maximize() }
}

#[tauri::command]
pub fn window_fullscreen(window: WebviewWindow) -> tauri::Result<bool> {
    window.is_fullscreen()
}

#[tauri::command]
pub fn window_zoom(window: WebviewWindow, factor: f64) -> tauri::Result<()> {
    window.set_zoom(factor)
}

#[tauri::command]
pub fn window_theme(window: WebviewWindow, theme: &str) -> tauri::Result<()> {
    window.set_theme(match theme {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    })
}

/// The app icon's count; none at 0. `image` is the page's drawing of it, for Windows.
#[tauri::command]
pub fn window_badge(window: WebviewWindow, count: i64, image: Option<String>) -> tauri::Result<()> {
    system::badge(&window, (count > 0).then_some(count), image)
}

fn local(picked: Option<FilePath>) -> Option<PathBuf> {
    picked.and_then(|path| path.into_path().ok())
}

#[tauri::command]
pub async fn pick_folder(window: WebviewWindow, initial_path: Option<PathBuf>) -> Option<PathBuf> {
    let (done, picked) = oneshot::channel();
    let mut dialog = window.dialog().file().set_parent(&window).set_can_create_directories(true);
    if let Some(path) = initial_path {
        dialog = dialog.set_directory(path);
    }
    dialog.pick_folder(move |path| drop(done.send(path)));
    local(picked.await.ok().flatten())
}

#[tauri::command]
pub async fn pick_image(window: WebviewWindow, initial_path: Option<PathBuf>) -> Option<PathBuf> {
    let (done, picked) = oneshot::channel();
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico"]);
    if let Some(path) = initial_path {
        dialog = dialog.set_directory(path);
    }
    dialog.pick_file(move |path| drop(done.send(path)));
    local(picked.await.ok().flatten())
}

/// Web pages, and the editors whose links the UI writes. Anything else could start any app.
fn may_open(url: &Url) -> bool {
    matches!(
        url.scheme(),
        "http" | "https" | "vscode" | "vscode-insiders" | "vscodium" | "cursor" | "windsurf" | "zed" | "jetbrains"
    ) && url.password().is_none()
}

pub fn open_url(url: &Url) -> bool {
    may_open(url) && system::open_url(url.as_str())
}

#[tauri::command(async)]
pub fn open_external(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| open_url(&url))
}

/// Reads media for the page past its cross-origin rules. The reply is laid out as `bridge.js` reads it.
#[tauri::command]
pub async fn read_media(url: Url) -> Result<Response, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Not a web address".into());
    }
    let mut reply = reqwest::get(url).await.map_err(|e| e.to_string())?;
    let status = reply.status().as_u16();
    let mime = reply.headers().get("content-type").and_then(|value| value.to_str().ok()).unwrap_or_default().to_owned();
    let mut out = Vec::with_capacity(4 + mime.len());
    out.extend(status.to_be_bytes());
    out.extend((mime.len() as u16).to_be_bytes());
    out.extend(mime.as_bytes());
    while let Some(chunk) = reply.chunk().await.map_err(|e| e.to_string())? {
        if out.len() + chunk.len() > MAX_MEDIA_BYTES {
            return Err("The file is too large".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Response::new(out))
}

#[tauri::command]
pub fn write_clipboard_png(request: Request<'_>) -> Result<(), String> {
    let InvokeBody::Raw(png) = request.body() else { return Err("Expected image bytes".into()) };
    system::write_clipboard_png(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_editor_links_open() {
        let open = |url: &str| may_open(&Url::parse(url).unwrap());
        assert!(open("https://example.com/a?b=1"));
        assert!(open("vscode://vscode-remote/ssh-remote+box/home/me"));
        for refused in ["file:///Applications/Calculator.app", "javascript:alert(1)", "x-apple.systempreferences:x", "https://me:secret@example.com"] {
            assert!(!open(refused), "{refused}");
        }
    }
}
