//! What Windows and Linux share where they part from macOS (`macos.rs`, same interface): a tray
//! icon in place of the Dock and the menu bar, and folders that come as arguments.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod os;

use std::path::Path;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Builder, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder, Wry};
use zerux_server::Server;

use crate::{activation, desktop, updater};
pub use os::*;

/// Defines `installPlatform` for `bridge.js`.
pub const SCRIPT: &str = include_str!("other.js");
const TRAY: &str = "zerux";

pub fn configure(builder: Builder<Wry>) -> Builder<Wry> {
    builder
}

/// There is no in-app browser here to give the agents.
pub fn serve(_app: &AppHandle, _server: &Server) {}

pub fn dress<'a>(window: WebviewWindowBuilder<'a, Wry, App>) -> WebviewWindowBuilder<'a, Wry, App> {
    window
}

pub fn opened(window: &WebviewWindow) -> tauri::Result<()> {
    let app = window.app_handle();
    os::watch(window)?;
    if let Err(error) = os::show_tray(app) {
        eprintln!("[tray] {error}; closing the window quits");
    }
    let args = std::env::args_os().map(|arg| arg.to_string_lossy().into_owned());
    activation::open_arguments(app, args, &std::env::current_dir().unwrap_or_default());
    Ok(())
}

/// Whether a closed window can come back; the tray icon brings it.
pub fn stays_open(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY).is_some()
}

/// Another copy was started, and quit in favour of this one.
pub fn started_again(app: &AppHandle, args: Vec<String>, cwd: &Path) {
    activation::open_arguments(app, args.into_iter(), cwd);
}

pub fn on_run(_app: &AppHandle, _event: RunEvent) {}

/// The page reads its locale and languages itself.
pub fn locale() -> Option<String> {
    None
}

pub fn languages() -> Option<Vec<String>> {
    None
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Open Zerux")?,
            &item("check-for-updates", "Check for Updates…")?,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", "Quit Zerux")?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .tooltip("Zerux")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => desktop::reveal(app),
            "check-for-updates" => {
                desktop::reveal(app);
                updater::check_from_menu(app);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                desktop::reveal(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Text for the markup notifications are written in.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[tauri::command]
pub fn window_toggle_fullscreen(window: WebviewWindow) -> tauri::Result<()> {
    window.set_fullscreen(!window.is_fullscreen()?)
}

/// `other.js` decides when; it knows the "Quit shortcut" setting.
#[tauri::command]
pub fn quit(app: AppHandle) {
    app.exit(0);
}
