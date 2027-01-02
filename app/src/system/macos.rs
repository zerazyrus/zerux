//! What only macOS does, or does its own way. `other.rs` has the same interface.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{ClassType, MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardNameDrag, NSPasteboardTypeFileURL, NSPasteboardTypePNG};
use objc2_foundation::{
    NSArgumentDomain, NSArray, NSBundle, NSData, NSLocale, NSMutableDictionary, NSNumber, NSObject, NSString, NSURL, NSUserDefaults,
    ns_string,
};
use objc2_web_kit::{WKPreferences, WKWebView};
use tauri::{App, AppHandle, Builder, LogicalPosition, RunEvent, TitleBarStyle, WebviewWindow, WebviewWindowBuilder, Wry};
use zerux_server::Server;

use crate::{activation, cookies, desktop, menu, microphone, preview, speech};

/// As the UI names it (`getClientPlatform`).
pub const PLATFORM: &str = "darwin";
pub const COMMANDS: &[&str] = &include!("../../commands_macos.rs");
/// Defines `installPlatform` for `bridge.js`.
pub const SCRIPT: &str = concat!(include_str!("../preview.js"), include_str!("macos.js"));

/// Notifications and updates need the app bundle.
pub static INSTALLED: LazyLock<bool> = LazyLock::new(|| NSBundle::mainBundle().bundlePath().to_string().ends_with(".app"));

/// WebKit animates a blinking caret frame by frame, which costs an idle window about 5% of a core.
/// Its accessibility setting for a steady caret is turned on for this process only: the argument
/// domain lives in memory, so nothing is written to the user's settings.
pub fn prepare() {
    let defaults = NSUserDefaults::standardUserDefaults();
    // SAFETY: a constant string of Foundation, and a dictionary of property-list values.
    unsafe {
        let domain = NSMutableDictionary::dictionaryWithDictionary(&defaults.volatileDomainForName(NSArgumentDomain));
        domain.insert(ns_string!("PrefersNonBlinkingCursorIndicator"), &NSNumber::new_bool(true));
        defaults.setVolatileDomain_forName(&domain, NSArgumentDomain);
    }
}

pub fn configure(builder: Builder<Wry>) -> Builder<Wry> {
    builder.manage(menu::Quit::default()).menu(menu::build).on_menu_event(menu::run)
}

pub fn serve(app: &AppHandle, server: &Server) {
    let _ = server.browser.set(Arc::new(preview::agent::Driver(app.clone())));
}

pub fn dress<'a>(window: WebviewWindowBuilder<'a, Wry, App>) -> WebviewWindowBuilder<'a, Wry, App> {
    window
        .title_bar_style(TitleBarStyle::Overlay)
        .hidden_title(true)
        // Centered in the UI's 52 px top bar.
        .traffic_light_position(LogicalPosition::new(16.0, 28.0))
}

pub fn opened(window: &WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|webview| {
        // SAFETY: the window's own web view, on the main thread, alive for this call.
        let web = unsafe { &*webview.inner().cast::<WKWebView>() };
        let preferences = unsafe { web.configuration().preferences() };
        draw_at_display_rate(&preferences);
    })?;
    preview::start(window)
}

/// WebKit draws pages at 60 frames a second, also on a 120 Hz display, where the sidebar's short
/// animations then look rough. Its switch for that has no public name, so a macOS without it keeps
/// WebKit's own rate.
fn draw_at_display_rate(preferences: &WKPreferences) {
    let set = sel!(_setEnabled:forFeature:);
    if !WKPreferences::class().metaclass().responds_to(sel!(_features)) || !preferences.respondsToSelector(set) {
        return;
    }
    // SAFETY: both methods exist, and take and return these types.
    unsafe {
        let features: Retained<NSArray<NSObject>> = msg_send![WKPreferences::class(), _features];
        for feature in &features {
            if !feature.respondsToSelector(sel!(key)) {
                return;
            }
            let key: Retained<NSString> = msg_send![&*feature, key];
            if &*key == ns_string!("PreferPageRenderingUpdatesNear60FPSEnabled") {
                let _: () = msg_send![preferences, _setEnabled: false, forFeature: &*feature];
                return;
            }
        }
    }
}

/// Whether a closed window can come back; the Dock icon brings it.
pub fn stays_open(_app: &AppHandle) -> bool {
    true
}

/// Another copy was started, and quit in favour of this one.
pub fn started_again(app: &AppHandle, _args: Vec<String>, _cwd: &Path) {
    desktop::reveal(app);
}

pub fn on_run(app: &AppHandle, event: RunEvent) {
    match event {
        RunEvent::Reopen { has_visible_windows: false, .. } => desktop::reveal(app),
        RunEvent::Opened { urls } => activation::open(app, urls.iter().filter_map(|url| url.to_file_path().ok())),
        _ => {}
    }
}

/// Quits, and opens the app again once this process is gone. Tauri's own restart opens the new copy
/// while the old one still runs, and the Dock then gives it an icon beside the one the user pinned.
/// Not for the main thread, which has to stay free to quit.
pub fn restart(app: &AppHandle) -> ! {
    const REOPEN: &str = r#"while kill -0 "$0" 2>/dev/null; do sleep 0.1; done; exec open -n "$1""#;
    let bundle = NSBundle::mainBundle().bundlePath().to_string();
    let waiting = Command::new("/bin/sh")
        .args(["-c", REOPEN, &std::process::id().to_string(), &bundle])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    if let Err(error) = waiting {
        eprintln!("[update] cannot wait to reopen: {error}");
        app.restart();
    }
    app.exit(0);
    loop {
        std::thread::park();
    }
}

/// Whether the `zerux` command can be put on PATH.
pub fn has_command() -> bool {
    true
}

/// Whether this Mac can transcribe dictation itself.
pub fn has_apple_speech() -> bool {
    speech::is_offered()
}

/// The system's locale, when the page cannot tell it.
pub fn locale() -> Option<String> {
    NSLocale::currentLocale().localeIdentifier().to_string().split('@').next().map(|tag| tag.replace('_', "-"))
}

/// Likewise its languages, most preferred first.
pub fn languages() -> Option<Vec<String>> {
    Some(NSLocale::preferredLanguages().iter().map(|tag| tag.to_string()).collect())
}

/// The Dock icon's count.
pub fn badge(window: &WebviewWindow, count: Option<i64>, _image: Option<String>) -> tauri::Result<()> {
    window.set_badge_count(count)
}

pub fn open_url(url: &str) -> bool {
    Command::new("open").arg(url).status().is_ok_and(|status| status.success())
}

pub fn write_clipboard_png(png: &[u8]) -> Result<(), String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: a constant of the framework.
    let written = pasteboard.setData_forType(Some(&NSData::with_bytes(png)), unsafe { NSPasteboardTypePNG });
    if written { Ok(()) } else { Err("The clipboard refused the image".into()) }
}

/// What the user grants in Privacy & Security, as the UI names it (`SystemSettingsPaneSchema`).
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pane {
    FullDiskAccess,
    Microphone,
}

#[tauri::command(async)]
pub fn open_system_settings(pane: Pane) -> bool {
    let name = match pane {
        Pane::FullDiskAccess => "AllFiles",
        Pane::Microphone => "Microphone",
    };
    open_url(&format!("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_{name}"))
}

/// Whether it is granted. This never asks.
#[tauri::command(async)]
pub fn system_permission(pane: Pane) -> bool {
    match pane {
        Pane::FullDiskAccess => cookies::full_disk_access(),
        Pane::Microphone => microphone::is_granted(),
    }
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
