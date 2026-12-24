//! Zerux: a desktop window over the local Zerux server. The server runs in this process, on a
//! loopback port; the window loads its page and `bridge.js` gives that page the desktop.
//!
//! `ZERUX_DATA_DIR` keeps the state elsewhere and lets a second copy run, for tests.

mod activation;
mod cli;
mod cookies;
mod desktop;
mod menu;
mod notifications;
mod preview;
mod updater;

use std::path::{Path, PathBuf};

use objc2_foundation::{NSArgumentDomain, NSLocale, NSMutableDictionary, NSNumber, NSUserDefaults, ns_string};
use serde_json::json;
use tauri::ipc::CapabilityBuilder;
use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{LogicalPosition, Manager, RunEvent, TitleBarStyle, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_window_state::StateFlags;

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
    for command in include!("../commands.rs") {
        page = page.permission(format!("allow-{}", command.replace('_', "-")));
    }
    app.add_capability(page)?;

    let boot = json!({
        "origin": origin,
        "token": server.auth.mint_pairing_token(),
        "locale": NSLocale::currentLocale().localeIdentifier().to_string().split('@').next().map(|tag| tag.replace('_', "-")),
        "languages": NSLocale::preferredLanguages().iter().map(|tag| tag.to_string()).collect::<Vec<_>>(),
    });
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(origin.parse()?))
        .initialization_script(format!("window.__ZERUX_BOOT__ = {boot};\n(() => {{\n{}\n}})();", concat!(include_str!("preview.js"), include_str!("bridge.js"))))
        .title("Zerux")
        .inner_size(1440.0, 900.0)
        .min_inner_size(800.0, 560.0)
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true)
        // Centered in the UI's 52 px top bar.
        .traffic_light_position(LogicalPosition::new(16.0, 28.0))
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
        })
        .build()?;
    preview::start(&window)?;
    Ok(())
}

/// WebKit animates a blinking caret frame by frame, which costs an idle window about 5% of a core.
/// Its accessibility setting for a steady caret is turned on for this process only: the argument
/// domain lives in memory, so nothing is written to the user's settings.
fn keep_caret_steady() {
    let defaults = NSUserDefaults::standardUserDefaults();
    // SAFETY: a constant string of Foundation, and a dictionary of property-list values.
    unsafe {
        let domain = NSMutableDictionary::dictionaryWithDictionary(&defaults.volatileDomainForName(NSArgumentDomain));
        domain.insert(ns_string!("PrefersNonBlinkingCursorIndicator"), &NSNumber::new_bool(true));
        defaults.setVolatileDomain_forName(&domain, NSArgumentDomain);
    }
}

fn main() {
    keep_caret_steady();
    let mut context = tauri::generate_context!();
    updater::allow_test_feed(&mut context);
    let data_dir = std::env::var_os(DATA_DIR).map(PathBuf::from);
    let mut builder = tauri::Builder::default();
    if data_dir.is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| desktop::reveal(app)));
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_window_state::Builder::new().with_state_flags(StateFlags::all() - StateFlags::VISIBLE).build())
        .manage(menu::Quit::default())
        .manage(activation::Folders::default())
        .menu(menu::build)
        .on_menu_event(menu::run)
        .invoke_handler(tauri::generate_handler![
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
            desktop::open_system_settings,
            desktop::read_media,
            desktop::write_clipboard_png,
            desktop::paste_as_text,
            desktop::dragged_paths,
            preview::preview_tab,
            preview::preview_attach,
            preview::preview_blur,
            preview::preview_shortcuts,
            preview::preview_theme,
            preview::preview_clear,
            cookies::cookie_sources,
            cookies::cookie_import,
            cookies::full_disk_access,
            preview::preview_pick,
            preview::preview_screenshot,
            preview::preview_frame,
            preview::preview_save_recording,
            preview::preview_artifact,
            preview::preview_read_artifact,
            preview::agent::preview_recorded,
            menu::quit_mode,
            notifications::notification_permission,
            notifications::notification_show,
            notifications::notification_close,
            activation::activation_ready,
            activation::activation_complete,
            cli::cli_state,
            cli::cli_install,
            cli::cli_uninstall,
            cli::cli_add_to_path,
            updater::update_state,
            updater::update_check,
            updater::update_download,
            updater::update_install,
        ])
        .setup(move |app| {
            let options = zerux_server::Options {
                ui_dir: ui_dir(app),
                data_dir: data_dir.map_or_else(|| app.path().app_data_dir(), Ok)?,
                cwd: app.path().home_dir()?,
                tools_dir: None,
                downloads_url: None,
                echo: false,
            };
            let server = tauri::async_runtime::block_on(zerux_server::start(options))?;
            let _ = server.browser.set(std::sync::Arc::new(preview::agent::Driver(app.handle().clone())));
            notifications::start(app.handle());
            updater::start(app.handle());
            open_window(app, &server)?;
            app.manage(server);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing leaves the agents running; the Dock icon brings the window back.
            WindowEvent::CloseRequested { api, .. } => {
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
        .run(|app, event| match event {
            RunEvent::Reopen { has_visible_windows: false, .. } => desktop::reveal(app),
            RunEvent::Opened { urls } => activation::open(app, &urls),
            _ => {}
        });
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
