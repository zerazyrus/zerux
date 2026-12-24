//! System notifications (org.freedesktop.Notifications on the session bus), behind the
//! `Notification` of `bridge.js`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tauri::AppHandle;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

use crate::{desktop, system};

const NAME: &str = "org.freedesktop.Notifications";

static SERVICE: OnceLock<Proxy<'static>> = OnceLock::new();
/// The page's tag of each notification on screen, by the service's id.
static SHOWN: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

/// Connects, then hears clicks for as long as the app runs.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(error) = listen(&app) {
            eprintln!("[notifications] {error}");
        }
    });
}

fn listen(app: &AppHandle) -> zbus::Result<()> {
    let service = Proxy::new(&Connection::session()?, NAME, "/org/freedesktop/Notifications", NAME)?;
    let signals = service.receive_all_signals()?;
    let _ = SERVICE.set(service);
    for signal in signals {
        let header = signal.header();
        match header.member().map(|name| name.as_str()) {
            Some("ActionInvoked") => {
                let (id, _action): (u32, String) = signal.body().deserialize()?;
                let tag = SHOWN.lock().unwrap().iter().find(|(shown, _)| *shown == id).map(|(_, tag)| tag.clone());
                if let Some(tag) = tag {
                    desktop::notification_clicked(app, tag);
                }
            }
            Some("NotificationClosed") => {
                let (id, _reason): (u32, u32) = signal.body().deserialize()?;
                SHOWN.lock().unwrap().retain(|(shown, _)| *shown != id);
            }
            _ => {}
        }
    }
    Ok(())
}

#[tauri::command]
pub fn notification_permission(ask: bool) -> &'static str {
    let _ = ask;
    "granted"
}

/// Posts a notification; one with the same tag is replaced.
#[tauri::command(async)]
pub fn notification_show(tag: &str, title: &str, body: &str) {
    let Some(service) = SERVICE.get() else { return };
    let mut shown = SHOWN.lock().unwrap();
    let replaced = shown.iter().find(|(_, had)| had == tag).map_or(0, |(id, _)| *id);
    let hints = HashMap::from([("desktop-entry", Value::from("Zerux"))]);
    // A click on the notification itself is the action "default". -1 leaves the time to the desktop.
    let posted = service.call::<_, _, u32>("Notify", &("Zerux", replaced, "zerux", title, system::escape(body), ["default", "Open"].as_slice(), hints, -1i32));
    match posted {
        Ok(id) => {
            shown.retain(|(had, _)| *had != replaced);
            shown.push((id, tag.to_owned()));
        }
        Err(error) => eprintln!("[notifications] {error}"),
    }
}

#[tauri::command(async)]
pub fn notification_close(tag: &str) {
    let id = SHOWN.lock().unwrap().iter().find(|(_, had)| had == tag).map(|(id, _)| *id);
    if let Some((service, id)) = SERVICE.get().zip(id) {
        // One already gone is no news.
        let _ = service.call::<_, _, ()>("CloseNotification", &id);
    }
}
