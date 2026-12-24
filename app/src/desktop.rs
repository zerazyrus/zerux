//! What the page may ask of its window and the system: the commands behind `bridge.js`.

use std::path::PathBuf;

use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardNameDrag, NSPasteboardTypeFileURL, NSPasteboardTypePNG};
use objc2_foundation::{NSData, NSURL};
use serde::Serialize;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager, Url, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tokio::sync::oneshot;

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

/// The Dock icon's count; none at 0.
#[tauri::command]
pub fn window_badge(window: WebviewWindow, count: i64) -> tauri::Result<()> {
    window.set_badge_count((count > 0).then_some(count))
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
    may_open(url) && std::process::Command::new("open").arg(url.as_str()).status().is_ok_and(|status| status.success())
}

#[tauri::command(async)]
pub fn open_external(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| open_url(&url))
}

/// Opens the one pane the UI sends people to: Privacy & Security, Full Disk Access.
#[tauri::command(async)]
pub fn open_system_settings() -> bool {
    const PANE: &str = "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles";
    std::process::Command::new("open").arg(PANE).status().is_ok_and(|status| status.success())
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
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: a constant of the framework.
    let written = pasteboard.setData_forType(Some(&NSData::with_bytes(png)), unsafe { NSPasteboardTypePNG });
    if written { Ok(()) } else { Err("The clipboard refused the image".into()) }
}

/// Pastes the clipboard's plain text where the cursor is.
#[tauri::command]
pub fn paste_as_text() {
    let Some(main) = MainThreadMarker::new() else { return };
    // SAFETY: WebKit's web view implements this action; without a responder nothing happens.
    unsafe { NSApplication::sharedApplication(main).sendAction_to_from(sel!(pasteAsPlainText:), None, None::<&AnyObject>) };
}

/// The files being dragged over the window.
#[tauri::command]
pub fn dragged_paths() -> Vec<String> {
    // SAFETY: constants of the framework.
    let (drag, file_url) = unsafe { (NSPasteboardNameDrag, NSPasteboardTypeFileURL) };
    let Some(items) = NSPasteboard::pasteboardWithName(drag).pasteboardItems() else { return Vec::new() };
    items
        .iter()
        .filter_map(|item| item.stringForType(file_url))
        .filter_map(|url| NSURL::URLWithString(&url)?.path())
        .map(|path| path.to_string())
        .collect()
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
