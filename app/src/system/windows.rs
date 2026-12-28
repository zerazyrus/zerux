use std::sync::LazyLock;

use arboard::{Clipboard, ImageData};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use tauri::image::Image;
use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{App, AppHandle, WebviewWindow, WebviewWindowBuilder, Wry};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// As the UI names it (`getClientPlatform`).
pub const PLATFORM: &str = "win32";
pub const COMMANDS: &[&str] = &include!("../../commands_windows.rs");
/// Defines `installPlatform` for `bridge.js`.
pub const SCRIPT: &str = concat!(include_str!("windows.js"), include_str!("other.js"));

/// Updates and notifications need what the installer sets up.
pub static INSTALLED: LazyLock<bool> = LazyLock::new(|| matches!(bundle_type(), Some(BundleType::Nsis)));

pub fn prepare() {}

/// The page's header is the title bar; `windows.js` draws the buttons.
pub fn dress<'a>(window: WebviewWindowBuilder<'a, Wry, App>) -> WebviewWindowBuilder<'a, Wry, App> {
    window.decorations(false)
}

#[tauri::command]
pub fn window_minimize(window: WebviewWindow) -> tauri::Result<()> {
    window.minimize()
}

#[tauri::command]
pub fn window_maximized(window: WebviewWindow) -> tauri::Result<bool> {
    window.is_maximized()
}

#[tauri::command]
pub fn window_close(window: WebviewWindow) -> tauri::Result<()> {
    window.close()
}

pub fn watch(_window: &WebviewWindow) -> tauri::Result<()> {
    Ok(())
}

pub fn show_tray(app: &AppHandle) -> tauri::Result<()> {
    super::build_tray(app)
}

/// The `zerux` command is not put on PATH here.
pub fn has_command() -> bool {
    false
}

/// The badge the page drew (a data URL), over the taskbar button.
pub fn badge(window: &WebviewWindow, _count: Option<i64>, image: Option<String>) -> tauri::Result<()> {
    let png = image.and_then(|url| BASE64.decode(url.split_once(',')?.1).ok());
    window.set_overlay_icon(png.map(|png| Image::from_bytes(&png)).transpose()?)
}

pub fn open_url(url: &str) -> bool {
    // SAFETY: plain calls with live strings. The shell may hand the link to a COM component.
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let opened = ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if com.is_ok() {
            CoUninitialize();
        }
        // Up to 32 is an error code.
        opened.0 as isize > 32
    }
}

pub fn write_clipboard_png(png: &[u8]) -> Result<(), String> {
    let image = Image::from_bytes(png).map_err(|error| error.to_string())?;
    let image = ImageData { width: image.width() as usize, height: image.height() as usize, bytes: image.rgba().into() };
    Clipboard::new().and_then(|mut clipboard| clipboard.set_image(image)).map_err(|error| error.to_string())
}
