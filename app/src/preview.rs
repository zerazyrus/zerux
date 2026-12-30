//! The in-app browser. Each tab is a WebKit view of its own, laid over the place the page keeps for
//! it; `preview.js` gives the page its `DesktopPreviewBridge` on top of these commands.
//!
//! Tabs live on the main thread, where WebKit wants them. Tauri runs plain commands there; the
//! async ones hop over with `on_main`.

pub mod agent;
mod view;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::rc::Rc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use block2::RcBlock;
use chrono::Utc;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, available, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBitmapImageFileType,
    NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage, NSPasteboard,
    NSPasteboardTypePNG, NSView, NSWindow,
};
use objc2_foundation::{
    NSData, NSDate, NSDictionary, NSError, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSURLErrorDomain, NSURLRequest, NSUUID, ns_string,
};
use objc2_web_kit::{
    WKContentWorld, WKSnapshotConfiguration, WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager, Url};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::desktop::emit;
use view::{ClipView, Delegate, Hole};

/// Chromium's zoom steps.
const ZOOM_LEVELS: [f64; 17] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];
const MAX_ICON_BYTES: usize = 100_000;
/// The UI's limit for a tab icon's data URL.
const MAX_ICON_URL: usize = 8192;
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);
/// What sites that sniff for Safari look for; WebKit's own string for an app leaves it out.
const SAFARI: &str = "Version/26.0 Safari/605.1.15";

struct Guest {
    number: u32,
    web: Retained<WKWebView>,
    clip: Retained<ClipView>,
    delegate: Retained<Delegate>,
}

struct Tab {
    app: AppHandle,
    id: String,
    guest: RefCell<Option<Guest>>,
    /// Asked for before the page mounted a view.
    pending: RefCell<Option<String>>,
    zoom: Cell<f64>,
    /// How much smaller than its layout the page draws the tab, for a device frame that does not fit.
    scale: Cell<f64>,
    scheme: RefCell<String>,
    muted: Cell<bool>,
    failure: RefCell<Option<Value>>,
    icon: RefCell<Option<Value>>,
    pick: RefCell<Option<oneshot::Sender<Value>>>,
    may_send: Cell<bool>,
    /// Its thread runs on another computer, whose localhost this one must not stand in for.
    elsewhere: Cell<bool>,
    /// The options of the running recording.
    recording: RefCell<Option<Value>>,
    /// The window of a tab taken out of the app.
    panel: RefCell<Option<Retained<NSWindow>>>,
    place: RefCell<Option<Place>>,
    /// The page's document is the one its address names.
    committed: Cell<bool>,
    /// The page stands still until this is answered.
    dialog: RefCell<Option<view::Dialog>>,
    /// The agent's calls to tell when the page asks something.
    waiting: RefCell<Vec<oneshot::Sender<Value>>>,
}

#[derive(Default)]
struct Shared {
    tabs: RefCell<HashMap<String, Rc<Tab>>>,
    host: OnceCell<Retained<NSView>>,
    shortcuts: RefCell<Value>,
    theme: RefCell<Value>,
    last_number: Cell<u32>,
}

thread_local! {
    static SHARED: Shared = Shared::default();
}

fn find(id: &str) -> Option<Rc<Tab>> {
    SHARED.with(|shared| shared.tabs.borrow().get(id).cloned())
}

fn every_tab() -> Vec<Rc<Tab>> {
    SHARED.with(|shared| shared.tabs.borrow().values().cloned().collect())
}

/// Remembers the view tabs are laid over.
pub fn start(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    window.with_webview(|webview| {
        // SAFETY: the window's own web view, on the main thread, alive as long as the app.
        let Some(host) = (unsafe { Retained::retain(webview.inner().cast::<NSView>()) }) else { return };
        view::quiet_under_guests(&host);
        SHARED.with(|shared| drop(shared.host.set(host)));
    })
}

// --- a tab ---------------------------------------------------------------------------------------

/// Where the page wants a tab: `clip` in the window, `frame` in the clip, both in points from the
/// top left, and the holes its menus need.
#[derive(Clone, Deserialize)]
pub struct Place {
    clip: [f64; 4],
    frame: [f64; 4],
    scale: f64,
    radius: f64,
    holes: Vec<Hole>,
    visible: bool,
}

fn rect([x, y, width, height]: [f64; 4]) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

impl Tab {
    fn with<T>(&self, run: impl FnOnce(&WKWebView) -> T) -> Option<T> {
        // Not borrowed while WebKit runs: it may call back into this tab.
        let web = self.guest.borrow().as_ref().map(|guest| guest.web.clone())?;
        Some(run(&web))
    }

    fn state(&self) -> Value {
        let number = self.guest.borrow().as_ref().map(|guest| guest.number);
        // SAFETY: plain property reads.
        let (url, title, loading, back, forward, audible) = self
            .with(|web| unsafe {
                let playing = web.respondsToSelector(sel!(_isPlayingAudio)) && msg_send![web, _isPlayingAudio];
                let url = web.URL().and_then(|url| url.absoluteString()).map(|url| url.to_string());
                let title = web.title().map(|title| title.to_string());
                (url.unwrap_or_default(), title.unwrap_or_default(), web.isLoading(), web.canGoBack(), web.canGoForward(), playing)
            })
            .unwrap_or_default();
        let status = match self.failure.borrow().clone() {
            Some(failure) => failure,
            None if url.is_empty() || url == "about:blank" => json!({ "kind": "Idle" }),
            None => json!({ "kind": if loading { "Loading" } else { "Success" }, "url": url, "title": title }),
        };
        let mut state = json!({
            "tabId": self.id,
            "webContentsId": number,
            "navStatus": status,
            "canGoBack": back,
            "canGoForward": forward,
            "zoomFactor": self.zoom.get(),
            "pictureInPicture": self.panel.borrow().is_some(),
            "colorScheme": *self.scheme.borrow(),
            "audioMuted": self.muted.get(),
            "audible": audible,
            "controller": "none",
            "capturing": false,
            "viewerSize": null,
            "updatedAt": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        });
        if let Some(icon) = self.icon.borrow().clone() {
            state["favicon"] = icon;
        }
        state
    }

    fn publish(&self) {
        emit(&self.app, "preview-state", self.state());
    }

    /// Calls the listeners of `isolated.js`, in the world only the shell and that script share.
    fn send(&self, channel: &str, args: &[Value]) {
        let args: String = args.iter().map(|arg| format!(", {arg}")).collect();
        let code = format!("window.__zeruxReceive?.({}{args})", json!(channel));
        self.with(|web| unsafe {
            web.evaluateJavaScript_inFrame_inContentWorld_completionHandler(&NSString::from_str(&code), None, &world(web.mtm()), None)
        });
    }

    fn load(&self, url: &str) {
        self.committed.set(false);
        self.failure.take();
        let loaded = self.with(|web| {
            let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else { return };
            unsafe { web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        });
        if loaded.is_none() {
            self.pending.replace(Some(url.to_owned()));
        }
        self.publish();
    }

    fn reload(&self, from_origin: bool) {
        // A page that never loaded is not in the history, so there is nothing to reload.
        let failed = self.failure.borrow().as_ref().and_then(|failure| failure["url"].as_str().map(str::to_owned));
        if let Some(url) = failed {
            return self.load(&url);
        }
        self.with(|web| unsafe { if from_origin { web.reloadFromOrigin() } else { web.reload() } });
    }

    fn set_zoom(&self, zoom: f64) {
        let nearest = |a: &&f64, b: &&f64| (*a - zoom).abs().total_cmp(&(*b - zoom).abs());
        self.zoom.set(ZOOM_LEVELS.iter().min_by(nearest).copied().unwrap_or(1.0));
        self.apply_zoom();
        self.publish();
    }

    fn step_zoom(&self, by: isize) {
        let at = ZOOM_LEVELS.iter().position(|level| *level == self.zoom.get()).unwrap_or(7);
        self.set_zoom(ZOOM_LEVELS[at.saturating_add_signed(by).min(ZOOM_LEVELS.len() - 1)]);
    }

    fn apply_zoom(&self) {
        self.with(|web| unsafe { web.setPageZoom(self.zoom.get() * self.scale.get()) });
    }

    fn apply_scheme(&self) {
        // SAFETY: constants of the framework.
        let name = unsafe {
            match &**self.scheme.borrow() {
                "light" => Some(NSAppearanceNameAqua),
                "dark" => Some(NSAppearanceNameDarkAqua),
                _ => None,
            }
        };
        self.with(|web| web.setAppearance(name.and_then(NSAppearance::appearanceNamed).as_deref()));
    }

    fn apply_muted(&self) {
        self.with(|web| unsafe {
            if web.respondsToSelector(sel!(_setPageMuted:)) {
                let _: () = msg_send![web, _setPageMuted: usize::from(self.muted.get())];
            }
        });
    }

    fn put(&self, place: Place) {
        let Some((web, clip)) = self.guest.borrow().as_ref().map(|guest| (guest.web.clone(), guest.clip.clone())) else { return };
        self.place.replace(Some(place.clone()));
        if self.panel.borrow().is_some() {
            return;
        }
        if place.visible {
            let mut outer = rect(place.clip);
            if let Some(host) = SHARED.with(|shared| shared.host.get().cloned()) {
                let host = host.frame();
                let flipped = unsafe { clip.superview() }.is_some_and(|parent| parent.isFlipped());
                outer.origin.x += host.origin.x;
                outer.origin.y = if flipped {
                    host.origin.y + outer.origin.y
                } else {
                    host.origin.y + host.size.height - outer.origin.y - outer.size.height
                };
            }
            clip.setFrame(outer);
            web.setFrame(rect(place.frame));
            clip.set_holes(place.radius, place.holes);
            if self.scale.replace(place.scale) != place.scale {
                self.apply_zoom();
            }
        }
        clip.setHidden(!place.visible);
        if place.visible {
            self.show_dialog();
        }
    }

    /// Whether the user can see the page.
    fn on_screen(&self) -> bool {
        self.panel.borrow().is_some() || self.place.borrow().as_ref().is_some_and(|place| place.visible)
    }

    fn show_dialog(&self) {
        if let Some(dialog) = &*self.dialog.borrow() {
            dialog.show();
        }
    }

    fn focus(&self) {
        self.with(|web| web.window().map(|window| window.makeFirstResponder(Some(web))));
    }

    /// Answers the page's dialog; false when it has none.
    fn answer(&self, accept: bool, text: Option<&str>) -> bool {
        // Taken first: closing the sheet reports back to this tab.
        let dialog = self.dialog.take();
        dialog.inspect(|dialog| dialog.answer(accept, text)).is_some()
    }

    /// Gives a tab that is not on screen the size its page is to be laid out for.
    fn lay_out(&self, width: f64, height: f64) {
        if self.on_screen() {
            return;
        }
        let zoom = self.zoom.get() * self.scale.get();
        self.with(|web| web.setFrame(rect([0.0, 0.0, width * zoom, height * zoom])));
    }

    fn end_pick(&self, answer: Value) {
        if let Some(pick) = self.pick.take() {
            let _ = pick.send(answer);
        }
    }

    fn open_panel(&self, main: MainThreadMarker) {
        let Some((web, clip, delegate)) =
            self.guest.borrow().as_ref().map(|guest| (guest.web.clone(), guest.clip.clone(), guest.delegate.clone()))
        else {
            return;
        };
        if self.panel.borrow().is_some() {
            return;
        }
        // The tab keeps the width its page is laid out for and is drawn smaller.
        let full = web.frame().size;
        let full = if full.width < 1.0 || full.height < 1.0 { NSSize::new(1280.0, 800.0) } else { full };
        let shrink = (480.0 / full.width).min(1.0);
        let size = NSSize::new((full.width * shrink).round(), (full.height * shrink).round().max(160.0));
        let title = unsafe { web.title() }.map(|title| title.to_string()).filter(|title| !title.is_empty());
        let panel = view::floating_panel(main, &delegate, title.as_deref().unwrap_or("Browser"), size);
        panel.setContentView(Some(&clip));
        clip.set_holes(0.0, Vec::new());
        clip.setHidden(false);
        web.setFrame(clip.bounds());
        self.scale.set(self.scale.get() * shrink);
        self.apply_zoom();
        web.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable);
        panel.orderFront(None);
        self.panel.replace(Some(panel));
        self.show_dialog();
        self.publish();
    }

    /// Puts the tab back into the app.
    fn close_panel(&self) {
        let Some(panel) = self.panel.take() else { return };
        panel.setDelegate(None);
        if let Some((web, clip)) = self.guest.borrow().as_ref().map(|guest| (guest.web.clone(), guest.clip.clone())) {
            clip.removeFromSuperview();
            web.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::empty());
            clip.setHidden(true);
            if let Some(host) = SHARED.with(|shared| shared.host.get().cloned()) {
                view::above(&host, &clip);
            }
        }
        panel.close();
        let place = self.place.borrow().clone();
        if let Some(place) = place {
            self.scale.set(place.scale);
            self.apply_zoom();
            self.put(place);
        }
        self.publish();
    }

    fn attach(self: &Rc<Self>, main: MainThreadMarker, url: &str, partition: &str) -> u32 {
        self.detach();
        let (partition, elsewhere) = partition.strip_suffix(ELSEWHERE).map_or((partition, false), |partition| (partition, true));
        self.elsewhere.set(elsewhere);
        let number = SHARED.with(|shared| {
            shared.last_number.set(shared.last_number.get() + 1);
            shared.last_number.get()
        });
        let delegate = Delegate::new(main, Some(Box::new(Rc::downgrade(self))));
        // SAFETY: the configuration is fresh and used on the main thread only.
        let web = unsafe {
            let configuration = WKWebViewConfiguration::new(main);
            configuration.setWebsiteDataStore(&data_store(main, partition));
            configuration.setApplicationNameForUserAgent(Some(&NSString::from_str(SAFARI)));
            configuration.preferences().setElementFullscreenEnabled(true);
            let content = configuration.userContentController();
            content.addScriptMessageHandler_contentWorld_name(ProtocolObject::from_ref(&*delegate), &world(main), ns_string!("zerux"));
            for (code, world) in [
                (include_str!("preview/page.js"), WKContentWorld::pageWorld(main)),
                (include_str!("preview/console.js"), WKContentWorld::pageWorld(main)),
                (include_str!("preview/isolated.js"), world(main)),
            ] {
                content.addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(main),
                    &NSString::from_str(code),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &world,
                ));
            }
            WKWebView::initWithFrame_configuration(WKWebView::alloc(main), rect([0.0, 0.0, 1280.0, 800.0]), &configuration)
        };
        unsafe {
            web.setAllowsBackForwardNavigationGestures(true);
            web.setAllowsMagnification(true);
            if available!(macos = 13.3) {
                web.setInspectable(true);
            }
            // A page that focuses one of its fields would take the keyboard from the chat, also from
            // a hidden tab. Clicks, Tab and `focus` still give it.
            if web.respondsToSelector(sel!(_setShouldSuppressFirstResponderChanges:)) {
                let _: () = msg_send![&*web, _setShouldSuppressFirstResponderChanges: true];
            }
        }
        let clip = ClipView::new(main);
        clip.setHidden(true);
        clip.addSubview(&web);
        if let Some(host) = SHARED.with(|shared| shared.host.get().cloned()) {
            view::above(&host, &clip);
        }
        delegate.watch(&web);
        self.guest.replace(Some(Guest { number, web, clip, delegate }));
        self.apply_zoom();
        self.apply_scheme();
        self.apply_muted();
        let url = self.pending.take().unwrap_or_else(|| url.to_owned());
        // An empty tab stays out of the history, so the first page has nothing to go back to.
        if url == "about:blank" { self.publish() } else { self.load(&url) }
        number
    }

    fn detach(&self) {
        self.end_pick(Value::Null);
        self.answer(false, None);
        if let Some(panel) = self.panel.take() {
            panel.setDelegate(None);
            panel.close();
        }
        let Some(guest) = self.guest.take() else { return };
        guest.delegate.stop(&guest.web);
        unsafe {
            guest.web.stopLoading();
            guest.web.configuration().userContentController().removeAllScriptMessageHandlers();
        }
        guest.clip.removeFromSuperview();
        self.scale.set(1.0);
        self.failure.take();
    }

    fn fetch_icon(self: &Rc<Self>, urls: Vec<String>) {
        let Some(page) = self.with(|web| unsafe { web.URL() }.and_then(|url| url.absoluteString())).flatten() else { return };
        let (app, id, page) = (self.app.clone(), self.id.clone(), page.to_string());
        tauri::async_runtime::spawn(async move {
            for url in urls {
                let Some(bytes) = icon_bytes(&url).await else { continue };
                let shown = on_main(&app, move |done| drop(done.send(icon_png(&bytes)))).await;
                let Ok(Some(png)) = shown else { continue };
                let data_url = format!("data:image/png;base64,{}", BASE64.encode(png));
                if data_url.len() > MAX_ICON_URL {
                    continue;
                }
                let _ = app.run_on_main_thread(move || {
                    let Some(tab) = find(&id) else { return };
                    tab.icon.replace(Some(json!({ "dataUrl": data_url, "pageUrl": page, "capturedAt": Utc::now().timestamp_millis() })));
                    tab.publish();
                });
                return;
            }
        });
    }
}

impl view::Events for std::rc::Weak<Tab> {
    fn changed(&self) {
        if let Some(tab) = self.upgrade() {
            tab.publish();
        }
    }

    fn started(&self) {
        let Some(tab) = self.upgrade() else { return };
        tab.failure.take();
        tab.committed.set(false);
        tab.publish();
    }

    /// Whether a page may be shown here. Says why where the tab itself was to show it.
    fn refuses(&self, url: &Url, whole_tab: bool) -> bool {
        let Some(tab) = self.upgrade().filter(|tab| tab.elsewhere.get() && is_local(url)) else { return false };
        if whole_tab {
            tab.failure.replace(Some(json!({ "kind": "LoadFailed", "url": url.as_str(), "title": "", "code": -109, "description": "ERR_OTHER_COMPUTER" })));
            tab.publish();
        }
        true
    }

    fn committed(&self) {
        let Some(tab) = self.upgrade() else { return };
        tab.committed.set(true);
        // The overlay went with the old page.
        tab.end_pick(Value::Null);
        let origin = |url: &str| Url::parse(url).ok().map(|url| url.origin());
        let now = tab.with(|web| unsafe { web.URL() }.and_then(|url| url.absoluteString())).flatten();
        let same_site = tab.icon.borrow().as_ref().is_some_and(|icon| {
            now.is_some_and(|now| origin(&now.to_string()) == origin(icon["pageUrl"].as_str().unwrap_or_default()))
        });
        if !same_site {
            tab.icon.take();
        }
        tab.publish();
    }

    fn failed(&self, error: &NSError) {
        let Some(tab) = self.upgrade() else { return };
        // SAFETY: a constant of the framework.
        let network = *error.domain() == *unsafe { NSURLErrorDomain };
        // Stopped by the user, or turned into a download or another tab.
        let unsafe_port = !network && error.code() == 103;
        if error.code() == -999 || (!network && error.code() == 102) {
            return tab.publish();
        }
        let url = error.userInfo().objectForKey(ns_string!("NSErrorFailingURLKey")).and_then(|url| url.downcast::<NSURL>().ok());
        let name = if unsafe_port { Some((-312, "ERR_UNSAFE_PORT")) } else { failure_name(error.code()) };
        let (code, description) = name
            .map_or_else(|| (error.code(), error.localizedDescription().to_string()), |(code, name)| (code, name.to_owned()));
        let url = url.and_then(|url| url.absoluteString()).map(|url| url.to_string()).unwrap_or_default();
        tab.failure.replace(Some(json!({ "kind": "LoadFailed", "url": url, "title": "", "code": code, "description": description })));
        tab.publish();
    }

    /// The page mounts a new view when it sees a tab lose its own.
    fn crashed(&self) {
        let Some(tab) = self.upgrade() else { return };
        // Not from inside the callback of the view this drops.
        let (app, id) = (tab.app.clone(), tab.id.clone());
        let _ = app.clone().run_on_main_thread(move || {
            if let Some(tab) = find(&id) {
                tab.detach();
                tab.publish();
            }
        });
    }

    fn message(&self, body: &str) {
        let Some(tab) = self.upgrade() else { return };
        let Ok(mut message) = serde_json::from_str::<Value>(body) else { return };
        let args = message["args"].take();
        match message["channel"].as_str().unwrap_or_default() {
            "zerux:ready" => {
                let (shortcuts, theme) = SHARED.with(|shared| (shared.shortcuts.borrow().clone(), shared.theme.borrow().clone()));
                tab.send("zerux:shortcuts", &[shortcuts]);
                if !theme.is_null() {
                    tab.send("preview:annotation-theme", &[theme]);
                }
                if let Some(options) = tab.recording.borrow().clone() {
                    tab.send("preview:recording-cursor", &[json!(true), options, json!("human")]);
                }
            }
            "zerux:command" if args[0] == "reload" => tab.reload(false),
            "zerux:command" => emit(&tab.app, "menu", &args[0]),
            "zerux:icons" => tab.fetch_icon(serde_json::from_value(args[0].clone()).unwrap_or_default()),
            "preview:pointer-down" => emit(&tab.app, "preview-pressed", &tab.id),
            "preview:recording-input" => emit(&tab.app, "preview-recording-input", json!({ "tabId": tab.id, "input": args[0] })),
            "preview:element-picked" => tab.end_pick(args),
            _ => {}
        }
    }

    fn open_link(&self, url: &Url, background: bool) {
        if let Some(tab) = self.upgrade() {
            emit(&tab.app, "preview-link", json!({ "tabId": tab.id, "url": url, "background": background }));
        }
    }

    fn asked(&self, dialog: Option<view::Dialog>) {
        let Some(tab) = self.upgrade() else { return };
        if let Some(dialog) = &dialog {
            tab.waiting.take().into_iter().for_each(|call| drop(call.send(dialog.describe())));
        }
        tab.dialog.replace(dialog);
        // What an agent does out of sight does not come up in front of the user.
        if tab.on_screen() {
            tab.show_dialog();
        }
    }

    fn found(&self, index: isize, matches: usize) {
        if let Some(tab) = self.upgrade() {
            // WebKit reports a count past its limit as the largest number.
            let matches = matches.min(i32::MAX as usize);
            emit(&tab.app, "preview-found", json!({ "tabId": tab.id, "activeMatchOrdinal": index + 1, "matches": matches }));
        }
    }

    fn window_closed(&self) {
        let Some(tab) = self.upgrade() else { return };
        let id = tab.id.clone();
        let _ = tab.app.run_on_main_thread(move || {
            if let Some(tab) = find(&id) {
                tab.close_panel();
            }
        });
    }
}

/// The world of `isolated.js`: it shares the page's document but none of its objects.
fn world(main: MainThreadMarker) -> Retained<WKContentWorld> {
    unsafe { WKContentWorld::worldWithName(ns_string!("zerux"), main) }
}

/// Ends the partition of a tab whose thread runs on another computer; see preview.js.
const ELSEWHERE: &str = "|elsewhere";

/// Whether the address names the computer it is opened on.
fn is_local(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let ip = host.trim_matches(['[', ']']).parse::<IpAddr>();
    ip.map_or(host == "localhost" || host.ends_with(".localhost"), |ip| ip.is_loopback() || ip.is_unspecified())
}

/// Cookies and storage of one browser profile. Before macOS 14 all profiles share one store.
pub fn data_store(main: MainThreadMarker, partition: &str) -> Retained<WKWebsiteDataStore> {
    let id = Uuid::new_v5(&Uuid::NAMESPACE_URL, partition.as_bytes());
    // SAFETY: called on the main thread.
    unsafe {
        if available!(macos = 14.0) {
            WKWebsiteDataStore::dataStoreForIdentifier(&NSUUID::from_bytes(id.into_bytes()), main)
        } else {
            WKWebsiteDataStore::defaultDataStore(main)
        }
    }
}

/// The names the UI knows load failures by are Chromium's.
fn failure_name(code: isize) -> Option<(isize, &'static str)> {
    Some(match code {
        -1001 => (-7, "ERR_TIMED_OUT"),
        -1003 | -1006 => (-105, "ERR_NAME_NOT_RESOLVED"),
        -1004 => (-102, "ERR_CONNECTION_REFUSED"),
        -1005 => (-100, "ERR_CONNECTION_CLOSED"),
        -1007 => (-310, "ERR_TOO_MANY_REDIRECTS"),
        -1009 => (-106, "ERR_INTERNET_DISCONNECTED"),
        -1017 => (-320, "ERR_INVALID_RESPONSE"),
        -1200 => (-107, "ERR_SSL_PROTOCOL_ERROR"),
        -1201 | -1204 => (-201, "ERR_CERT_DATE_INVALID"),
        -1202 | -1203 => (-202, "ERR_CERT_AUTHORITY_INVALID"),
        _ => return None,
    })
}

// --- commands ------------------------------------------------------------------------------------

/// Runs `job` on the main thread and waits for what it sends.
pub async fn on_main<T: Send + 'static>(app: &AppHandle, job: impl FnOnce(oneshot::Sender<T>) + Send + 'static) -> Result<T, String> {
    let (done, answer) = oneshot::channel();
    app.run_on_main_thread(move || job(done)).map_err(|e| e.to_string())?;
    answer.await.map_err(|_| "The tab closed.".into())
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Action {
    Create { zoom_factor: Option<f64>, color_scheme: Option<String> },
    Close,
    Detach,
    Place { place: Place },
    Focus,
    Navigate { url: String },
    Back,
    Forward,
    Refresh,
    HardReload,
    Stop,
    ZoomIn,
    ZoomOut,
    Zoom { factor: f64 },
    ColorScheme { scheme: String },
    Muted { muted: bool },
    Find { text: String, forward: bool, new_session: bool },
    StopFind,
    DevTools,
    MaySend { enabled: bool },
    CancelPick,
    OpenPanel,
    ClosePanel,
    Record { options: Option<Value> },
    Layout { width: Option<f64>, height: Option<f64> },
}

/// Does `action` to a tab; one for a tab that is gone does nothing.
#[tauri::command]
pub fn preview_tab(app: AppHandle, tab_id: String, action: Action) {
    let Some(main) = MainThreadMarker::new() else { return };
    if let Action::Create { zoom_factor, color_scheme } = &action {
        if find(&tab_id).is_some() {
            return;
        }
        let tab = Rc::new(Tab {
            app,
            id: tab_id.clone(),
            guest: RefCell::default(),
            pending: RefCell::default(),
            zoom: Cell::new(1.0),
            scale: Cell::new(1.0),
            scheme: RefCell::new(color_scheme.clone().unwrap_or_else(|| "system".into())),
            muted: Cell::default(),
            failure: RefCell::default(),
            icon: RefCell::default(),
            pick: RefCell::default(),
            may_send: Cell::default(),
            elsewhere: Cell::default(),
            recording: RefCell::default(),
            panel: RefCell::default(),
            place: RefCell::default(),
            committed: Cell::default(),
            dialog: RefCell::default(),
            waiting: RefCell::default(),
        });
        SHARED.with(|shared| shared.tabs.borrow_mut().insert(tab_id, tab.clone()));
        return tab.set_zoom(zoom_factor.unwrap_or(1.0));
    }
    let Some(tab) = find(&tab_id) else { return };
    match action {
        Action::Create { .. } => {}
        Action::Close => {
            tab.detach();
            SHARED.with(|shared| shared.tabs.borrow_mut().remove(&tab_id));
        }
        Action::Detach => tab.detach(),
        Action::Place { place } => tab.put(place),
        Action::Focus => tab.focus(),
        Action::Navigate { url } => tab.load(&url),
        Action::Back => drop(tab.with(|web| unsafe { web.goBack() })),
        Action::Forward => drop(tab.with(|web| unsafe { web.goForward() })),
        Action::Refresh => tab.reload(false),
        Action::HardReload => tab.reload(true),
        Action::Stop => drop(tab.with(|web| unsafe { web.stopLoading() })),
        Action::ZoomIn => tab.step_zoom(1),
        Action::ZoomOut => tab.step_zoom(-1),
        Action::Zoom { factor } => tab.set_zoom(factor),
        Action::ColorScheme { scheme } => {
            tab.scheme.replace(scheme);
            tab.apply_scheme();
            tab.publish();
        }
        Action::Muted { muted } => {
            tab.muted.set(muted);
            tab.apply_muted();
            tab.publish();
        }
        Action::Find { text, forward, new_session } => search(&tab, &text, forward, new_session),
        Action::StopFind => drop(tab.with(|web| unsafe {
            if web.respondsToSelector(sel!(_hideFindUI)) {
                let _: () = msg_send![web, _hideFindUI];
            }
        })),
        Action::DevTools => drop(tab.with(|web| unsafe {
            if web.respondsToSelector(sel!(_inspector)) {
                let inspector: Option<Retained<AnyObject>> = msg_send![web, _inspector];
                if let Some(inspector) = inspector {
                    let _: () = msg_send![&*inspector, show];
                }
            }
        })),
        Action::MaySend { enabled } => {
            tab.may_send.set(enabled);
            tab.send("preview:annotation-send-enabled", &[json!(enabled)]);
        }
        Action::CancelPick => {
            tab.send("preview:cancel-pick", &[]);
            tab.end_pick(Value::Null);
        }
        Action::OpenPanel => tab.open_panel(main),
        Action::ClosePanel => tab.close_panel(),
        Action::Layout { width, height } => tab.lay_out(width.unwrap_or(1280.0), height.unwrap_or(800.0)),
        Action::Record { options } => {
            tab.send("preview:recording-cursor", &[json!(options.is_some()), options.clone().unwrap_or_default(), json!("human")]);
            tab.recording.replace(options);
        }
    }
}

/// WebKit's private find-in-page: the public one neither counts the matches nor marks them all.
fn search(tab: &Tab, text: &str, forward: bool, new_session: bool) {
    const CASE_INSENSITIVE: usize = 1 << 0;
    const BACKWARDS: usize = 1 << 3;
    const WRAP_AROUND: usize = 1 << 4;
    const SHOW_OVERLAY: usize = 1 << 5;
    const SHOW_INDICATOR: usize = 1 << 6;
    const DETERMINE_INDEX: usize = 1 << 9;
    let mut options = CASE_INSENSITIVE | WRAP_AROUND | SHOW_OVERLAY | SHOW_INDICATOR | DETERMINE_INDEX;
    if !forward {
        options |= BACKWARDS;
    }
    tab.with(|web| unsafe {
        if !web.respondsToSelector(sel!(_findString:options:maxCount:)) {
            return;
        }
        if new_session {
            let _: () = msg_send![web, _hideFindUI];
        }
        let _: () = msg_send![web, _findString: &*NSString::from_str(text), options: options, maxCount: 1000usize];
    });
}

/// Gives a tab its web view, showing `url` unless it was sent elsewhere meanwhile.
#[tauri::command]
pub fn preview_attach(tab_id: &str, url: &str, partition: &str) -> Option<u32> {
    Some(find(tab_id)?.attach(MainThreadMarker::new()?, url, partition))
}

/// Takes the keyboard back to the app's page.
#[tauri::command]
pub fn preview_blur() {
    let Some(host) = SHARED.with(|shared| shared.host.get().cloned()) else { return };
    if let Some(window) = host.window() {
        window.makeFirstResponder(Some(&host));
    }
}

#[tauri::command]
pub fn preview_shortcuts(shortcuts: Value) {
    every_tab().iter().for_each(|tab| tab.send("zerux:shortcuts", std::slice::from_ref(&shortcuts)));
    SHARED.with(|shared| shared.shortcuts.replace(shortcuts));
}

#[tauri::command]
pub fn preview_theme(theme: Value) {
    every_tab().iter().for_each(|tab| tab.send("preview:annotation-theme", std::slice::from_ref(&theme)));
    SHARED.with(|shared| shared.theme.replace(theme));
}

/// Clears a profile's cookies and storage, or its cache.
#[tauri::command]
pub async fn preview_clear(app: AppHandle, partition: String, cache: bool) -> Result<(), String> {
    on_main(&app, move |done| {
        let Some(main) = MainThreadMarker::new() else { return };
        let done = Cell::new(Some(done));
        let block = RcBlock::new(move || if let Some(done) = done.take() { let _ = done.send(()); });
        // SAFETY: on the main thread; WebKit copies the block.
        unsafe {
            let store = data_store(main, &partition);
            let is_cache = |kind: &NSString| kind.to_string().contains("Cache");
            let kinds: Vec<_> = WKWebsiteDataStore::allWebsiteDataTypes(main).iter().filter(|kind| is_cache(kind) == cache).collect();
            let kinds = objc2_foundation::NSSet::from_retained_slice(&kinds);
            store.removeDataOfTypes_modifiedSince_completionHandler(&kinds, &NSDate::distantPast(), &block);
        }
    })
    .await
}

// --- pictures ------------------------------------------------------------------------------------

struct Picture {
    bytes: Vec<u8>,
    width: isize,
    height: isize,
}

/// A picture of what a tab shows, or of `area` of it (in points of its view).
async fn picture(app: &AppHandle, tab_id: String, area: Option<[f64; 4]>, jpeg: bool) -> Result<Picture, &'static str> {
    let taken = on_main(app, move |done| {
        let done = Cell::new(Some(done));
        let answer = move |picture| drop(done.take().map(|done| done.send(picture)));
        let Some(tab) = find(&tab_id).filter(|tab| tab.guest.borrow().is_some()) else { return answer(Err("renderer-unavailable")) };
        tab.with(|web| unsafe {
            let configuration = WKSnapshotConfiguration::new(web.mtm());
            // A hidden view gets no further screen update to wait for.
            configuration.setAfterScreenUpdates(!jpeg && !web.isHiddenOrHasHiddenAncestor());
            if let Some(area) = area {
                configuration.setRect(rect(area));
            }
            let block = RcBlock::new(move |image: *mut NSImage, _error: *mut NSError| {
                let kind = if jpeg { NSBitmapImageFileType::JPEG } else { NSBitmapImageFileType::PNG };
                answer(image.as_ref().and_then(|image| encode(image, kind)).ok_or("capture-failed"));
            });
            web.takeSnapshotWithConfiguration_completionHandler(Some(&configuration), &block);
        });
    });
    match tokio::time::timeout(SNAPSHOT_TIMEOUT, taken).await {
        Err(_) => Err("capture-timeout"),
        Ok(Err(_)) => Err("renderer-unavailable"),
        Ok(Ok(picture)) => picture,
    }
}

fn encode(image: &NSImage, kind: NSBitmapImageFileType) -> Option<Picture> {
    // SAFETY: a null rectangle asks for the whole image.
    let pixels = unsafe { image.CGImageForProposedRect_context_hints(null_mut(), None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &pixels);
    let data = unsafe { bitmap.representationUsingType_properties(kind, &NSDictionary::new()) }?;
    Some(Picture { bytes: data.to_vec(), width: bitmap.pixelsWide(), height: bitmap.pixelsHigh() })
}

async fn icon_bytes(url: &str) -> Option<Vec<u8>> {
    if url.starts_with("data:") {
        let data = NSData::dataWithContentsOfURL(&*NSURL::URLWithString(&NSString::from_str(url))?)?;
        return Some(data.to_vec()).filter(|bytes| bytes.len() <= MAX_ICON_BYTES);
    }
    let mut reply = reqwest::get(url).await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.ok()? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_ICON_BYTES {
            return None;
        }
    }
    Some(bytes)
}

/// Any image format the system reads, as a 32-pixel PNG.
fn icon_png(bytes: &[u8]) -> Option<Vec<u8>> {
    const SIZE: isize = 32;
    let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))?;
    // SAFETY: null planes ask the bitmap to allocate its own; the sizes agree with each other.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), null_mut(), SIZE, SIZE, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(rect([0.0, 0.0, SIZE as f64, SIZE as f64]), NSRect::ZERO, NSCompositingOperation::Copy, 1.0);
    NSGraphicsContext::restoreGraphicsState_class();
    let png = unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}

/// Lets the user point at parts of the page and comment on them. Null when they cancel.
#[tauri::command]
pub async fn preview_pick(app: AppHandle, tab_id: String) -> Result<Value, String> {
    let id = tab_id.clone();
    let (mut picked, may_send, zoom) = {
        let picked = on_main(&app, move |done| {
            let Some(tab) = find(&id).filter(|tab| tab.guest.borrow().is_some()) else { return };
            tab.end_pick(Value::Null);
            tab.pick.replace(Some(done));
            let theme = SHARED.with(|shared| shared.theme.borrow().clone());
            tab.focus();
            tab.send("preview:cancel-pick", &[]);
            tab.send("preview:start-pick", &[theme, json!(tab.may_send.get())]);
        })
        .await?;
        let id = tab_id.clone();
        let (may_send, zoom) = on_main(&app, move |done| {
            if let Some(tab) = find(&id) {
                let _ = done.send((tab.may_send.get(), tab.zoom.get() * tab.scale.get()));
            }
        })
        .await?;
        (picked, may_send, zoom)
    };
    let Some(mut annotation) = picked.get_mut(0).map(Value::take).filter(Value::is_object) else { return Ok(Value::Null) };
    let submission = if picked[2] == "send" && may_send { "send" } else { "attach" };
    let id = tab_id.clone();
    let size = on_main(&app, move |done| {
        let size = find(&id).and_then(|tab| tab.with(|web| web.bounds().size));
        let _ = done.send(size.map_or((0.0, 0.0), |size| (size.width, size.height)));
    })
    .await?;
    let crop: Option<Rect> = picked.get_mut(1).and_then(|crop| serde_json::from_value(crop.take()).ok());
    let area = crop.as_ref().map_or(Some([0.0, 0.0, size.0, size.1]), |crop| crop.within(zoom, size));
    let shot = match area {
        Some(area) => picture(&app, tab_id.clone(), Some(area), false).await.ok(),
        None => None,
    };
    let _ = app.run_on_main_thread(move || if let Some(tab) = find(&tab_id) { tab.send("preview:annotation-captured", &[]) });
    let mut result = json!({ "submission": submission });
    match shot {
        Some(shot) => {
            let crop = crop.unwrap_or(Rect { x: 0.0, y: 0.0, width: shot.width as f64, height: shot.height as f64 });
            annotation["screenshot"] = json!({
                "dataUrl": format!("data:image/png;base64,{}", BASE64.encode(shot.bytes)),
                "width": shot.width,
                "height": shot.height,
                "cropRect": { "x": crop.x, "y": crop.y, "width": crop.width, "height": crop.height },
            });
        }
        None => result["screenshotFailed"] = json!(true),
    }
    result["annotation"] = annotation;
    Ok(result)
}

#[derive(Deserialize)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    /// The visible part, from CSS pixels to points of a view of `size`. None when it is scrolled away.
    fn within(&self, zoom: f64, (width, height): (f64, f64)) -> Option<[f64; 4]> {
        let (left, top) = ((self.x * zoom).floor().max(0.0), (self.y * zoom).floor().max(0.0));
        let right = ((self.x + self.width) * zoom).ceil().min(width);
        let bottom = ((self.y + self.height) * zoom).ceil().min(height);
        (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
    }
}

fn artifacts(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = match std::env::var_os(crate::DATA_DIR) {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir().map_err(|e| e.to_string())?,
    };
    let dir = dir.join("browser-captures");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn save(app: &AppHandle, tab_id: &str, kind: &str, mime: &str, bytes: &[u8]) -> Result<Value, String> {
    let extension = match mime.split(';').next().unwrap_or_default() {
        "image/png" => "png",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        other => return Err(format!("Unknown capture type {other}")),
    };
    let dir = artifacts(app)?;
    let name = format!("{kind} {}.{extension}", chrono::Local::now().format("%Y-%m-%d at %H.%M.%S"));
    let path = crate::free_path(&dir, Path::new(&name));
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(json!({
        "id": path.file_name().unwrap_or_default().to_string_lossy(),
        "tabId": tab_id,
        "path": path,
        "mimeType": mime,
        "sizeBytes": bytes.len(),
        "createdAt": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    }))
}

/// Saves a screenshot. A failure is an answer the page decodes, not an error.
#[tauri::command]
pub async fn preview_screenshot(app: AppHandle, tab_id: String) -> Result<Value, String> {
    match picture(&app, tab_id.clone(), None, false).await {
        Ok(shot) => save(&app, &tab_id, "Screenshot", "image/png", &shot.bytes),
        Err(reason) => Ok(json!({ "_tag": "PreviewCaptureFailure", "reason": reason, "stage": "screenshot" })),
    }
}

/// One frame of a recording, as a JPEG.
#[tauri::command]
pub async fn preview_frame(app: AppHandle, tab_id: String) -> Result<Response, String> {
    let frame = picture(&app, tab_id, None, true).await?;
    Ok(Response::new(frame.bytes))
}

#[tauri::command(async)]
pub fn preview_save_recording(app: AppHandle, request: Request<'_>) -> Result<Value, String> {
    let InvokeBody::Raw(bytes) = request.body() else { return Err("Expected the recording's bytes".into()) };
    let mime = request.headers().get("x-type").and_then(|value| value.to_str().ok()).unwrap_or_default();
    // The page knows which tab this was.
    save(&app, "", "Recording", mime, bytes)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Use {
    Reveal,
    Copy,
}

/// The saved capture `name` is about; only files of the captures folder can be reached.
fn artifact(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let name = Path::new(name).file_name().ok_or("Not a capture")?;
    let path = artifacts(app)?.join(name);
    if path.is_file() { Ok(path) } else { Err("This capture no longer exists.".into()) }
}

#[tauri::command(async)]
pub fn preview_artifact(app: AppHandle, path: &str, r#use: Use) -> Result<(), String> {
    let path = artifact(&app, path)?;
    match r#use {
        Use::Reveal => std::process::Command::new("open").arg("-R").arg(&path).status().map(drop).map_err(|e| e.to_string()),
        Use::Copy => {
            let png = std::fs::read(&path).map_err(|e| e.to_string())?;
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard.clearContents();
            // SAFETY: a constant of the framework.
            let written = pasteboard.setData_forType(Some(&NSData::with_bytes(&png)), unsafe { NSPasteboardTypePNG });
            if written { Ok(()) } else { Err("The clipboard refused the image".into()) }
        }
    }
}

#[tauri::command(async)]
pub fn preview_read_artifact(app: AppHandle, id: &str, max_bytes: u64) -> Result<Response, String> {
    let path = artifact(&app, id)?;
    if path.metadata().map_err(|e| e.to_string())?.len() > max_bytes {
        return Err("The capture is too large to attach.".into());
    }
    std::fs::read(path).map(Response::new).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_stay_inside_the_view() {
        let area = |x, y, width, height| Rect { x, y, width, height }.within(2.0, (200.0, 100.0));
        assert_eq!(area(10.0, 5.0, 20.0, 10.0), Some([20.0, 10.0, 40.0, 20.0]));
        assert_eq!(area(-5.0, 40.0, 10.0, 100.0), Some([0.0, 80.0, 10.0, 20.0]));
        assert_eq!(area(0.0, 60.0, 10.0, 10.0), None, "scrolled out of view");
    }

    #[test]
    fn icons_become_small_pngs() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><rect width="200" height="200" fill="#f00"/></svg>"##;
        let png = icon_png(svg).unwrap();
        assert!(png.starts_with(b"\x89PNG") && png[16..24] == [0, 0, 0, 32, 0, 0, 0, 32], "{} bytes", png.len());
        assert!(icon_png(b"<html>not an image</html>").is_none());
    }
}
