//! System notifications (toasts), behind the `Notification` of `bridge.js`. Windows ties them to
//! the Start menu shortcut the installer makes: outside an installed app they stay denied.

use std::sync::OnceLock;

use tauri::AppHandle;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::core::{HSTRING, h};

use crate::{desktop, system};

/// Toasts are removed by tag and group.
const GROUP: &HSTRING = h!("threads");

static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn start(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

#[tauri::command]
pub fn notification_permission(ask: bool) -> &'static str {
    let _ = ask;
    if *system::INSTALLED { "granted" } else { "denied" }
}

fn show(app: &AppHandle, tag: &str, title: &str, body: &str) -> windows::core::Result<()> {
    let xml = XmlDocument::new()?;
    // The page plays the sound the user chose.
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        system::escape(title),
        system::escape(body)
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&HSTRING::from(tag))?;
    toast.SetGroup(GROUP)?;
    let (app_id, app, tag) = (HSTRING::from(&app.config().identifier), app.clone(), tag.to_owned());
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        desktop::notification_clicked(&app, tag.clone());
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&app_id)?.Show(&toast)
}

/// Posts a notification; one with the same tag is replaced.
#[tauri::command(async)]
pub fn notification_show(app: AppHandle, tag: &str, title: &str, body: &str) {
    if !*system::INSTALLED {
        return;
    }
    if let Err(error) = show(&app, tag, title, body) {
        eprintln!("[notifications] {error}");
    }
}

#[tauri::command(async)]
pub fn notification_close(app: AppHandle, tag: &str) {
    if *system::INSTALLED {
        let app_id = HSTRING::from(&app.config().identifier);
        // One already gone is no news.
        let _ = ToastNotificationManager::History().and_then(|history| history.RemoveGroupedTagWithId(&HSTRING::from(tag), GROUP, &app_id));
    }
}
