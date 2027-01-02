//! Zerux: a desktop window over the local Zerux server. The server runs in this process, on a
//! loopback port; the window loads its page and `bridge.js` gives that page the desktop.
//!
//! `ZERUX_DATA_DIR` keeps the state elsewhere and lets a second copy run, for tests.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activation;
#[cfg(unix)]
mod cli;
#[cfg(target_os = "linux")]
mod command;
#[cfg(target_os = "macos")]
mod cookies;
mod desktop;
#[cfg(target_os = "macos")]
mod menu;
mod microphone;
#[cfg_attr(target_os = "macos", path = "notifications/macos.rs")]
#[cfg_attr(target_os = "linux", path = "notifications/linux.rs")]
#[cfg_attr(windows, path = "notifications/windows.rs")]
mod notifications;
#[cfg(target_os = "macos")]
mod preview;
#[cfg(target_os = "macos")]
mod speech;
#[cfg_attr(target_os = "macos", path = "system/macos.rs")]
#[cfg_attr(not(target_os = "macos"), path = "system/other.rs")]
mod system;
mod updater;

use std::path::{Path, PathBuf};

use serde_json::json;
use tauri::ipc::{CapabilityBuilder, Invoke};
use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_window_state::StateFlags;

/// The shell's commands on every system.
const COMMANDS: &[&str] = &include!("../commands.rs");
const DATA_DIR: &str = "ZERUX_DATA_DIR";

/// The built UI: inside the app bundle when packaged, else the workspace build.
fn ui_dir(app: &tauri::App) -> PathBuf {
    let bundled = app.path().resource_dir().map(|dir| dir.join("ui"));
    match bundled {
        Ok(dir) if dir.join("index.html").exists() => dir,
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/apps/web/dist"),
    }
}

/// `name` in `dir`, or `name (2)`, `name (3)`... when taken.
fn free_path(dir: &Path, name: &Path) -> PathBuf {
    let stem = name.file_stem().unwrap_or_default().to_string_lossy();
    let ext = name.extension().map(|ext| format!(".{}", ext.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|n| dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") }))
        .find(|path| !path.exists())
        .expect("a free name")
}

fn open_window(app: &tauri::App, server: &zerux_server::Server) -> Result<(), Box<dyn std::error::Error>> {
    let origin = format!("http://127.0.0.1:{}", server.port);
    // Only this server's own page may call the shell.
    let mut page = CapabilityBuilder::new("page").local(false).remote(origin.clone()).window("main");
    for command in COMMANDS.iter().chain(system::COMMANDS) {
        page = page.permission(format!("allow-{}", command.replace('_', "-")));
    }
    app.add_capability(page)?;

    let boot = json!({
        "origin": origin,
        "token": server.auth.mint_pairing_token(),
        "platform": system::PLATFORM,
        "command": system::has_command(),
        "appleSpeech": system::has_apple_speech(),
        "locale": system::locale(),
        "languages": system::languages(),
    });
    let page: Url = origin.parse()?;
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(page.clone()))
        .initialization_script(format!("window.__ZERUX_BOOT__ = {boot};\n(() => {{\n{}{}\n}})();", system::SCRIPT, include_str!("bridge.js")))
        .title("Zerux")
        .inner_size(1440.0, 900.0)
        .min_inner_size(800.0, 560.0)
        // The page handles dropped files itself.
        .disable_drag_drop_handler()
        .on_new_window(|url, _| {
            std::thread::spawn(move || desktop::open_url(&url));
            NewWindowResponse::Deny
        })
        .on_download(|webview, event| {
            if let DownloadEvent::Requested { destination, .. } = event {
                let Ok(dir) = webview.path().download_dir() else { return false };
                let name = destination.file_name().map_or_else(|| "download".into(), PathBuf::from);
                *destination = free_path(&dir, &name);
            }
            true
        });
    let window = system::dress(window).build()?;
    if let Err(error) = microphone::offer(&window, page) {
        eprintln!("[microphone] {error}");
    }
    system::opened(&window)?;
    Ok(())
}

/// The commands of every system, and those of one.
macro_rules! handler {
    ($($own:tt)*) => {
        tauri::generate_handler![
            desktop::window_reveal,
            desktop::window_drag,
            desktop::window_toggle_maximize,
            desktop::window_fullscreen,
            desktop::window_zoom,
            desktop::window_theme,
            desktop::window_badge,
            desktop::pick_folder,
            desktop::pick_image,
            desktop::open_external,
            desktop::read_media,
            desktop::write_clipboard_png,
            notifications::notification_permission,
            notifications::notification_show,
            notifications::notification_close,
            activation::activation_ready,
            activation::activation_complete,
            updater::update_state,
            updater::update_check,
            updater::update_download,
            updater::update_install,
            desktop::remote_state,
            desktop::remote_set,
            desktop::own_server_state,
            desktop::own_server_set,
            desktop::account_state,
            desktop::account_sign_in,
            desktop::account_cancel_sign_in,
            desktop::account_sign_out,
            desktop::account_set_reachable,
            desktop::account_connect,
            desktop::account_remove,
            desktop::connections_get,
            desktop::connections_set,
            $($own)*
        ]
    };
}

#[cfg(target_os = "macos")]
fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    handler![
        system::open_system_settings,
        system::system_permission,
        system::paste_as_text,
        system::dragged_paths,
        preview::preview_tab,
        preview::preview_attach,
        preview::preview_blur,
        preview::preview_shortcuts,
        preview::preview_theme,
        preview::preview_clear,
        cookies::cookie_sources,
        cookies::cookie_import,
        preview::preview_pick,
        preview::preview_screenshot,
        preview::preview_frame,
        preview::preview_save_recording,
        preview::preview_artifact,
        preview::preview_read_artifact,
        preview::agent::preview_recorded,
        menu::quit_mode,
        speech::speech_locales,
        speech::speech_prepare,
        speech::speech_transcribe,
        cli::cli_state,
        cli::cli_install,
        cli::cli_uninstall,
        cli::cli_add_to_path,
    ]
}

#[cfg(target_os = "linux")]
fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    handler![
        system::dragged_paths,
        system::window_toggle_fullscreen,
        system::quit,
        cli::cli_state,
        cli::cli_install,
        cli::cli_uninstall,
        cli::cli_add_to_path,
    ]
}

#[cfg(windows)]
fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    handler![
        system::window_minimize,
        system::window_maximized,
        system::window_close,
        system::window_toggle_fullscreen,
        system::quit,
    ]
}

fn main() {
    zerux_server::run_speech_worker_if_asked();
    system::prepare();
    let mut context = tauri::generate_context!();
    updater::allow_test_feed(&mut context);
    let data_dir = std::env::var_os(DATA_DIR).map(PathBuf::from);
    // Whether there is a title bar is `dress`'s to say, not the last run's.
    let window_state = StateFlags::all() - StateFlags::VISIBLE - StateFlags::DECORATIONS;
    let mut builder = tauri::Builder::default();
    if data_dir.is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| system::started_again(app, args, Path::new(&cwd))));
    }
    system::configure(builder)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::new().with_state_flags(window_state).build())
        .manage(activation::Folders::default())
        .invoke_handler(commands())
        .setup(move |app| {
            let options = zerux_server::Options {
                ui_dir: ui_dir(app),
                data_dir: data_dir.map_or_else(|| app.path().app_data_dir(), Ok)?,
                cwd: app.path().home_dir()?,
                tools_dir: None,
                downloads_url: None,
                echo: false,
                tailscale: None,
                ssh: None,
                speech_worker: None,
            };
            let server = tauri::async_runtime::block_on(zerux_server::start(options))?;
            system::serve(app.handle(), &server);
            desktop::follow_account(app.handle(), &server);
            notifications::start(app.handle());
            updater::start(app.handle());
            open_window(app, &server)?;
            app.manage(server);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing leaves the agents running, where something can bring the window back.
            WindowEvent::CloseRequested { api, .. } if system::stays_open(window.app_handle()) => {
                api.prevent_close();
                let _ = window.hide();
            }
            WindowEvent::Resized(_) => {
                if let Ok(fullscreen) = window.is_fullscreen() {
                    desktop::emit(window.app_handle(), "fullscreen", fullscreen);
                }
            }
            _ => {}
        })
        .build(context)
        .expect("error while building Zerux")
        .run(system::on_run);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let next = || free_path(dir.path(), Path::new("a.b.png"));
        assert_eq!(next().file_name().unwrap(), "a.b.png");
        std::fs::write(next(), "").unwrap();
        assert_eq!(next().file_name().unwrap(), "a.b (2).png");
    }
}
