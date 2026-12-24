//! System notifications (UNUserNotificationCenter), behind the `Notification` of `bridge.js`.
//! They only work from the app bundle: outside one the framework throws, so they stay denied.

use std::sync::{LazyLock, Mutex, OnceLock};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{ClassType, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tauri::AppHandle;
use tokio::sync::oneshot;

use crate::desktop;

static APP: OnceLock<AppHandle> = OnceLock::new();
pub static IN_BUNDLE: LazyLock<bool> =
    LazyLock::new(|| NSBundle::mainBundle().bundlePath().to_string().ends_with(".app"));

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "ZeruxNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// The page decides when to notify, so a banner shows even with the app in front.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &DynBlock<dyn Fn()>,
        ) {
            let tag = response.notification().request().identifier().to_string();
            if let Some(app) = APP.get().cloned() {
                let _ = app.clone().run_on_main_thread(move || {
                    desktop::reveal(&app);
                    desktop::emit(&app, "notification-click", tag);
                });
            }
            handler.call(());
        }
    }
);

/// Hears clicks. Called once at startup.
pub fn start(app: &AppHandle) {
    if !*IN_BUNDLE {
        return;
    }
    let _ = APP.set(app.clone());
    // SAFETY: NSObject's `new`.
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::class(), new] };
    UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center holds its delegate weakly; this one lives as long as the app.
    std::mem::forget(delegate);
}

/// A system callback's one answer, as a channel.
fn once<T: Send + 'static>() -> (impl Fn(T) + Send + 'static, oneshot::Receiver<T>) {
    let (send, receive) = oneshot::channel();
    let send = Mutex::new(Some(send));
    let answer = move |value| {
        if let Some(send) = send.lock().unwrap().take() {
            let _ = send.send(value);
        }
    };
    (answer, receive)
}

fn ask_for_permission() -> oneshot::Receiver<bool> {
    let (answer, receive) = once();
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Badge,
        &RcBlock::new(move |granted: Bool, _: *mut NSError| answer(granted.as_bool())),
    );
    receive
}

fn read_status() -> oneshot::Receiver<UNAuthorizationStatus> {
    let (answer, receive) = once();
    UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&RcBlock::new(
        // SAFETY: the system hands over live settings.
        move |settings: std::ptr::NonNull<UNNotificationSettings>| answer(unsafe { settings.as_ref() }.authorizationStatus()),
    ));
    receive
}

/// `granted`, `denied` or `default` (never asked), asking the user first with `ask`.
#[tauri::command]
pub async fn notification_permission(ask: bool) -> &'static str {
    if !*IN_BUNDLE {
        return "denied";
    }
    if ask {
        return if ask_for_permission().await.unwrap_or(false) { "granted" } else { "denied" };
    }
    match read_status().await {
        Ok(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional) => "granted",
        Ok(UNAuthorizationStatus::NotDetermined) => "default",
        _ => "denied",
    }
}

/// Posts a notification; one with the same tag is replaced.
#[tauri::command]
pub fn notification_show(tag: &str, title: &str, body: &str) {
    if !*IN_BUNDLE {
        return;
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(tag), &content, None);
    UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(
        &request,
        Some(&RcBlock::new(|error: *mut NSError| {
            // SAFETY: null, or a live error.
            if let Some(error) = unsafe { error.as_ref() } {
                eprintln!("[notifications] {}", error.localizedDescription());
            }
        })),
    );
}

#[tauri::command]
pub fn notification_close(tag: &str) {
    if *IN_BUNDLE {
        UNUserNotificationCenter::currentNotificationCenter()
            .removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&[NSString::from_str(tag)]));
    }
}
