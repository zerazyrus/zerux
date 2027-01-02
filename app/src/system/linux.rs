use std::env;
use std::io::{IsTerminal, stdout};
use std::sync::{LazyLock, Mutex};

use gtk::gdk_pixbuf::PixbufLoader;
use gtk::prelude::*;
use gtk::{gdk, gio};
use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{App, AppHandle, WebviewWindow, WebviewWindowBuilder, Wry};

use crate::{cli, command};

/// As the UI names it (`getClientPlatform`).
pub const PLATFORM: &str = "linux";
pub const COMMANDS: &[&str] = &include!("../../commands_linux.rs");
/// Defines `installPlatform` for `bridge.js`. The desktop draws the title bar.
pub const SCRIPT: &str = concat!("const installWindowControls = () => {};\n", include_str!("other.js"));

/// An AppImage replaces itself; a package belongs to the package manager.
pub static INSTALLED: LazyLock<bool> =
    LazyLock::new(|| matches!(bundle_type(), Some(BundleType::AppImage)) && env::var_os("APPIMAGE").is_some());

/// Run from a terminal this is the `zerux` command: it hands the folder to an app of its own, so
/// the terminal is free again. That app has no terminal, and starts.
pub fn prepare() {
    let args = command::args();
    let from_shell = stdout().is_terminal() && !(args.is_empty() && cfg!(debug_assertions));
    if from_shell || args.first().is_some_and(|arg| arg.starts_with('-') || arg == "pms") {
        // An AppImage may run elsewhere than where it was called.
        if let Some(dir) = env::var_os("OWD").filter(|_| env::var_os("APPIMAGE").is_some()) {
            let _ = env::set_current_dir(dir);
        }
        std::process::exit(command::run(&args).into());
    }
}

pub fn dress<'a>(window: WebviewWindowBuilder<'a, Wry, App>) -> WebviewWindowBuilder<'a, Wry, App> {
    window
}

static DRAGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Notes the paths of files dragged over the page, which WebKit receives but does not tell.
pub fn watch(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|view| {
        view.inner().connect_drag_data_received(|_, _, _, _, data, _, _| {
            let uris = data.uris();
            // The drag's other formats come through here too.
            if !uris.is_empty() {
                let paths = uris.iter().filter_map(|uri| gio::File::for_uri(uri).path());
                *DRAGGED.lock().unwrap() = paths.map(|path| path.to_string_lossy().into_owned()).collect();
            }
        });
    })
}

/// The files being dragged over the window.
#[tauri::command]
pub fn dragged_paths() -> Vec<String> {
    DRAGGED.lock().unwrap().clone()
}

/// Fails where the desktop shows no tray icons, as GNOME does without an extension.
pub fn show_tray(app: &AppHandle) -> Result<(), String> {
    let shown = zbus::blocking::Connection::session().and_then(|bus| {
        let host = "org.kde.StatusNotifierWatcher";
        bus.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "NameHasOwner", &host)?
            .body()
            .deserialize::<bool>()
    });
    if !shown.map_err(|error| error.to_string())? {
        return Err("This desktop has no tray".into());
    }
    // The tray library is loaded by name, and its loader panics when it is missing.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::build_tray(app)))
        .map_err(|_| "The tray library is missing".to_string())?
        .map_err(|error| error.to_string())
}

/// Whether the `zerux` command can be put on PATH. A package has it there already.
pub fn has_command() -> bool {
    cli::launcher().is_some()
}

/// The count on the launcher icon, where the desktop draws one.
pub fn badge(window: &WebviewWindow, count: Option<i64>, _image: Option<String>) -> tauri::Result<()> {
    window.set_badge_count(count)
}

pub fn open_url(url: &str) -> bool {
    let context = gio::AppLaunchContext::new();
    // What an AppImage sets up for its own GTK would mislead the browser's.
    for name in ["GDK_BACKEND", "GDK_PIXBUF_MODULE_FILE", "GIO_EXTRA_MODULES", "GSETTINGS_SCHEMA_DIR", "GST_PLUGIN_PATH_1_0", "GST_PLUGIN_SCANNER_1_0", "GST_PLUGIN_SYSTEM_PATH_1_0", "GST_PTP_HELPER_1_0", "GST_REGISTRY_REUSE_PLUGIN_SCANNER", "GTK_DATA_PREFIX", "GTK_EXE_PREFIX", "GTK_IM_MODULE_FILE", "GTK_PATH", "GTK_THEME", "LD_LIBRARY_PATH"] {
        if env::var_os("APPIMAGE").is_some() {
            context.unsetenv(name);
        }
    }
    gio::AppInfo::launch_default_for_uri(url, Some(&context)).is_ok()
}

/// Commands run on the main thread, where GTK's clipboard lives.
pub fn write_clipboard_png(png: &[u8]) -> Result<(), String> {
    let image = PixbufLoader::with_type("png")
        .and_then(|loader| {
            loader.write(png)?;
            loader.close()?;
            Ok(loader.pixbuf())
        })
        .map_err(|error| error.to_string())?
        .ok_or("The image has no pixels")?;
    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_image(&image);
    Ok(())
}
