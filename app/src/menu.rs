//! The menu bar, and what ⌘Q does.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::menu::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, State};

use crate::{desktop, updater};

/// How long ⌘Q is held to quit, and how close two presses are to count as double.
const HOLD: Duration = Duration::from_millis(1200);
const DOUBLE_PRESS: Duration = Duration::from_millis(500);
/// The page answers `quit-request` well within this; when it does not, it hangs and ⌘Q just quits.
const PAGE_ANSWERS: Duration = Duration::from_millis(500);
const KEY_POLL: Duration = Duration::from_millis(25);

pub fn build(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, text: &str, keys: Option<&str>| MenuItem::with_id(app, id, text, true, keys);
    let line = || PredefinedMenuItem::separator(app);
    let about = AboutMetadata { name: Some("Zerux".into()), version: Some(app.package_info().version.to_string()), ..Default::default() };
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "Zerux",
                true,
                &[
                    &PredefinedMenuItem::about(app, None, Some(about))?,
                    &item("check-for-updates", "Check for Updates…", None)?,
                    &line()?,
                    &item("open-settings", "Settings…", Some("CmdOrCtrl+,"))?,
                    &line()?,
                    &PredefinedMenuItem::services(app, None)?,
                    &line()?,
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::hide_others(app, None)?,
                    &PredefinedMenuItem::show_all(app, None)?,
                    &line()?,
                    &item("quit", "Quit Zerux", Some("CmdOrCtrl+Q"))?,
                ],
            )?,
            // ⌘W is the page's: it closes a tab, never the window.
            &Submenu::with_items(app, "File", true, &[&item("close-window", "Close Window", None)?])?,
            &Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::undo(app, None)?,
                    &PredefinedMenuItem::redo(app, None)?,
                    &line()?,
                    &PredefinedMenuItem::cut(app, None)?,
                    &PredefinedMenuItem::copy(app, None)?,
                    &PredefinedMenuItem::paste(app, None)?,
                    &item("paste-as-text", "Paste as Text", Some("CmdOrCtrl+Shift+V"))?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "View",
                true,
                &[
                    &item("reload", "Reload", Some("CmdOrCtrl+R"))?,
                    &item("devtools", "Toggle Developer Tools", Some("Alt+CmdOrCtrl+I"))?,
                    &line()?,
                    &item("zoom-reset", "Actual Size", Some("CmdOrCtrl+0"))?,
                    &item("zoom-in", "Zoom In", Some("CmdOrCtrl+="))?,
                    &item("zoom-out", "Zoom Out", Some("CmdOrCtrl+-"))?,
                    &line()?,
                    &PredefinedMenuItem::fullscreen(app, None)?,
                ],
            )?,
            &Submenu::with_id_and_items(
                app,
                tauri::menu::WINDOW_SUBMENU_ID,
                "Window",
                true,
                &[&PredefinedMenuItem::minimize(app, None)?, &PredefinedMenuItem::maximize(app, None)?],
            )?,
        ],
    )
}

pub fn run(app: &AppHandle, event: MenuEvent) {
    let window = app.get_webview_window("main");
    match event.id().as_ref() {
        "open-settings" => {
            desktop::reveal(app);
            desktop::emit(app, "menu", "open-settings");
        }
        "paste-as-text" => desktop::emit(app, "menu", "paste-as-text"),
        "check-for-updates" => {
            desktop::reveal(app);
            updater::check_from_menu(app);
        }
        "close-window" => drop(window.map(|window| window.hide())),
        "reload" => drop(window.map(|window| window.reload())),
        "devtools" => {
            if let Some(window) = window {
                if window.is_devtools_open() { window.close_devtools() } else { window.open_devtools() }
            }
        }
        "zoom-reset" => desktop::emit(app, "zoom", 0),
        "zoom-in" => desktop::emit(app, "zoom", 1),
        "zoom-out" => desktop::emit(app, "zoom", -1),
        "quit" => request_quit(app),
        _ => {}
    }
}

#[derive(Default)]
pub struct Quit(Mutex<Press>);

#[derive(Default)]
struct Press {
    /// Counts presses, so a late timer or answer knows it is about an old one.
    id: u64,
    at: Option<Instant>,
    previous: Option<Instant>,
    /// Q is still down: further menu events are the key repeating.
    down: bool,
    answered: bool,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
}

/// Whether the key that types Q on this Mac's keyboard is down.
fn q_is_down() -> bool {
    const HID_SYSTEM_STATE: i32 = 1;
    const ANSI_Q: u16 = 12;
    // SAFETY: a plain query of the key state.
    unsafe { CGEventSourceKeyState(HID_SYSTEM_STATE, ANSI_Q) }
}

/// ⌘Q asks the page for the "Quit shortcut" setting (`quit_mode` answers). Quit clicked in the
/// menu quits at once.
fn request_quit(app: &AppHandle) {
    let id = {
        let quit = app.state::<Quit>();
        let mut press = quit.0.lock().unwrap();
        if press.down {
            return;
        }
        if !q_is_down() && press.at.is_none_or(|at| at.elapsed() > DOUBLE_PRESS) {
            return app.exit(0);
        }
        press.id += 1;
        press.previous = press.at.replace(Instant::now());
        press.down = true;
        press.answered = false;
        press.id
    };
    desktop::emit(app, "quit-request", ());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PAGE_ANSWERS).await;
        let hung = {
            let quit = app.state::<Quit>();
            let press = quit.0.lock().unwrap();
            press.id == id && !press.answered
        };
        if hung {
            app.exit(0);
        }
    });
    // With the window hidden or gone nothing shows the hint, but holding still quits.
}

#[tauri::command]
pub async fn quit_mode(app: AppHandle, quit: State<'_, Quit>, mode: String) -> Result<(), ()> {
    let (id, at, double) = {
        let mut press = quit.0.lock().unwrap();
        let Some(at) = press.at.filter(|_| !press.answered) else { return Ok(()) };
        press.answered = true;
        (press.id, at, press.previous.is_some_and(|before| at - before <= DOUBLE_PRESS))
    };
    if mode == "direct" || double {
        app.exit(0);
        return Ok(());
    }
    desktop::emit(&app, "quit-hint", json!({ "state": "down", "mode": mode }));
    let mut armed = false;
    while q_is_down() {
        if mode == "hold" && !armed && at.elapsed() >= HOLD {
            // Quits on release, so the repeating key does not reach the next app.
            armed = true;
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
            }
        }
        tokio::time::sleep(KEY_POLL).await;
    }
    if armed {
        app.exit(0);
        return Ok(());
    }
    quit.0.lock().unwrap().down = false;
    if mode == "double-click" {
        tokio::time::sleep(DOUBLE_PRESS.saturating_sub(at.elapsed())).await;
    }
    if quit.0.lock().unwrap().id == id {
        desktop::emit(&app, "quit-hint", json!({ "state": "up" }));
    }
    Ok(())
}
