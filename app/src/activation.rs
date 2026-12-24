//! Folders the system asks Zerux to open: the `zerux` command, and on macOS a folder dropped on the
//! Dock icon or Finder's Open With. The page opens each as a project once it has loaded the ones it knows.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use crate::{desktop, system};

#[derive(Default)]
pub struct Folders(Mutex<Waiting>);

#[derive(Default)]
struct Waiting {
    page_ready: bool,
    requests: Vec<Value>,
}

/// Opens the folders a copy of the app was started with; `args` begins with the program.
#[cfg(not(target_os = "macos"))]
pub fn open_arguments(app: &AppHandle, args: impl Iterator<Item = String>, cwd: &std::path::Path) {
    let paths = args.skip(1).filter_map(|arg| std::path::absolute(cwd.join(arg)).ok());
    // Without the `.` and the last slash, so a project is not added twice under two names.
    open(app, paths.map(|path| path.components().collect()));
}

pub fn open(app: &AppHandle, paths: impl Iterator<Item = PathBuf>) {
    let requests = paths.filter(|path| path.is_dir()).map(|path| {
        json!({
            "version": 1,
            "requestId": uuid::Uuid::now_v7().to_string(),
            "type": "open-workspace",
            "workspaceRoot": path.to_string_lossy(),
            "platform": system::PLATFORM,
        })
    });
    app.state::<Folders>().0.lock().unwrap().requests.extend(requests);
    desktop::reveal(app);
    send(app);
}

fn send(app: &AppHandle) {
    let requests = {
        let folders = app.state::<Folders>();
        let mut waiting = folders.0.lock().unwrap();
        if waiting.page_ready { std::mem::take(&mut waiting.requests) } else { Vec::new() }
    };
    for request in requests {
        desktop::emit(app, "open-folder", request);
    }
}

/// `bridge.js` says false as a page loads, and the UI says true once it takes requests.
#[tauri::command]
pub fn activation_ready(app: AppHandle, folders: State<Folders>, ready: bool) {
    folders.0.lock().unwrap().page_ready = ready;
    send(&app);
}

/// The UI's answer; only a failure is worth saying.
#[tauri::command]
pub fn activation_complete(app: AppHandle, response: Value) {
    if response["ok"] == true {
        return;
    }
    let mut dialog = app.dialog().message(response["message"].as_str().unwrap_or_default()).title("Could not open the folder").kind(MessageDialogKind::Warning);
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(|_| ());
}
