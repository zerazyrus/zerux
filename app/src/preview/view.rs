//! The native side of a browser tab: the view that clips it to its panel, WebKit's callbacks, and
//! what those are turned into.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::null_mut;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, ProtocolObject, Sel};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSResponder, NSTextField, NSView, NSWindow, NSWindowDelegate, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::CGAffineTransform;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSNotification, NSObject, NSObjectNSKeyValueObserverRegistration,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLResponse, ns_string,
};
use objc2_quartz_core::{CAShapeLayer, kCAFillRuleEvenOdd};
use objc2_web_kit::{
    WKDownload, WKDownloadDelegate, WKFrameInfo, WKMediaCaptureType, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKNavigationType,
    WKOpenPanelParameters, WKPermissionDecision, WKScriptMessage, WKScriptMessageHandler, WKSecurityOrigin, WKUIDelegate,
    WKUserContentController, WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use serde_json::{Value, json};
use tauri::Url;

/// The properties of a web view a tab's state is made of.
const OBSERVED: [&str; 6] = ["title", "URL", "loading", "canGoBack", "canGoForward", "_isPlayingAudio"];

/// A rounded rectangle in the clip's coordinates: x, y, width, height, corner radius.
pub type Hole = [f64; 5];

fn rounded(path: &CGMutablePath, [x, y, width, height, radius]: Hole) {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
    // SAFETY: a null transform is the identity, and the radius fits the rectangle.
    unsafe { CGMutablePath::add_rounded_rect(Some(path), std::ptr::null::<CGAffineTransform>(), rect, radius, radius) };
}

define_class!(
    /// Shows the part of the web view its panel shows, and nothing where the page has a menu or a
    /// dialog above the panel: those are drawn by the page below, and get their clicks.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Vec<Hole>>]
    pub struct ClipView;

    unsafe impl NSObjectProtocol for ClipView {}

    impl ClipView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: the superview is alive while it asks.
            let at = self.convertPoint_fromView(point, unsafe { self.superview() }.as_deref());
            let inside = |[x, y, width, height, _]: &Hole| at.x >= *x && at.y >= *y && at.x < x + width && at.y < y + height;
            let in_hole = self.ivars().borrow().iter().any(inside);
            if in_hole { None } else { unsafe { msg_send![super(self), hitTest: point] } }
        }
    }
);

impl ClipView {
    pub fn new(main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(RefCell::default());
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        this.setClipsToBounds(true);
        this
    }

    pub fn set_holes(&self, radius: f64, holes: Vec<Hole>) {
        let Some(layer) = self.layer() else { return };
        let size = self.bounds().size;
        let path = CGMutablePath::new();
        rounded(&path, [0.0, 0.0, size.width, size.height, radius]);
        for hole in &holes {
            rounded(&path, *hole);
        }
        let mask = CAShapeLayer::new();
        let path: &CGPath = &path;
        mask.setPath(Some(path));
        // SAFETY: a constant of the framework.
        mask.setFillRule(unsafe { kCAFillRuleEvenOdd });
        // SAFETY: the mask is new, so no other layer uses it.
        unsafe { layer.setMask(if radius > 0.0 || !holes.is_empty() { Some(&mask) } else { None }) };
        self.ivars().replace(holes);
    }
}

/// What a tab hears from its web view.
pub trait Events {
    fn changed(&self);
    fn started(&self);
    fn committed(&self);
    fn refuses(&self, url: &Url, whole_tab: bool) -> bool;
    fn failed(&self, error: &NSError);
    fn crashed(&self);
    fn message(&self, body: &str);
    fn open_link(&self, url: &Url, background: bool);
    fn found(&self, index: isize, matches: usize);
    fn window_closed(&self);
    /// The page opened a dialog, or it was answered.
    fn asked(&self, dialog: Option<Dialog>);
}

/// A page's own dialog, which waits for the user, as a sheet, or for an agent.
pub struct Dialog {
    kind: &'static str,
    message: String,
    alert: Retained<NSAlert>,
    /// Where its page is.
    view: Retained<WKWebView>,
    /// The window its sheet is on, once it is shown.
    window: RefCell<Option<Retained<NSWindow>>>,
    end: RcBlock<dyn Fn(NSModalResponse)>,
    field: Option<Retained<NSTextField>>,
}

impl Dialog {
    pub fn describe(&self) -> Value {
        let text = self.field.as_ref().map(|field| field.stringValue().to_string()).unwrap_or_default();
        json!({ "type": self.kind, "message": self.message, "defaultValue": text })
    }

    pub fn show(&self) {
        if self.window.borrow().is_some() {
            return;
        }
        let Some(window) = self.view.window() else { return };
        self.window.replace(Some(window.clone()));
        self.alert.beginSheetModalForWindow_completionHandler(&window, Some(&self.end));
    }

    /// Ends it as the buttons of its sheet do.
    pub fn answer(&self, accept: bool, text: Option<&str>) {
        if let (Some(field), Some(text)) = (&self.field, text) {
            field.setStringValue(&NSString::from_str(text));
        }
        let code = if accept { NSAlertFirstButtonReturn } else { NSAlertSecondButtonReturn };
        match &*self.window.borrow() {
            Some(window) => window.endSheet_returnCode(&self.alert.window(), code),
            None => self.end.call((code,)),
        }
    }
}

pub struct DelegateIvars {
    /// None for a popup window, which has no tab.
    tab: Option<Box<dyn Events>>,
    popups: RefCell<Vec<Popup>>,
}

/// A window a page opened for itself, such as a sign-in.
struct Popup {
    window: Retained<NSWindow>,
    view: Retained<WKWebView>,
    _delegate: Retained<Delegate>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    impl Delegate {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observed(
            &self,
            _key: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut std::ffi::c_void,
        ) {
            self.tab(|tab| tab.changed());
        }

        // WebKit's private find delegate: its public search does not count matches.
        #[unsafe(method(_webView:didFindMatches:forString:withMatchIndex:))]
        fn found(&self, _view: &WKWebView, matches: usize, _text: &NSString, index: isize) {
            self.tab(|tab| tab.found(index, matches));
        }

        #[unsafe(method(_webView:didFailToFindString:))]
        fn not_found(&self, _view: &WKWebView, _text: &NSString) {
            self.tab(|tab| tab.found(-1, 0));
        }
    }

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn message(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: the body is read on the main thread, as WebKit requires.
            if let Ok(body) = unsafe { message.body() }.downcast::<NSString>() {
                self.tab(|tab| tab.message(&body.to_string()));
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_action(&self, _view: &WKWebView, action: &WKNavigationAction, decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            decide.call((self.policy(action),));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(&self, _view: &WKWebView, response: &WKNavigationResponse, decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let shown = unsafe { response.canShowMIMEType() } && !unsafe { is_attachment(&response.response()) };
            decide.call((if shown { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Download },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.tab(|tab| tab.started());
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.tab(|tab| tab.committed());
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_early(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            self.tab(|tab| tab.failed(error));
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
            self.tab(|tab| tab.failed(error));
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, _view: &WKWebView) {
            self.tab(|tab| tab.crashed());
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_download(&self, _view: &WKWebView, _action: &WKNavigationAction, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_download(&self, _view: &WKWebView, _response: &WKNavigationResponse, download: &WKDownload) {
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }
    }

    unsafe impl WKDownloadDelegate for Delegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn destination(&self, _download: &WKDownload, _response: &NSURLResponse, name: &NSString, decide: &DynBlock<dyn Fn(*mut NSURL)>) {
            let downloads = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Downloads"));
            let name = PathBuf::from(name.to_string());
            let path = downloads.zip(name.file_name()).map(|(dir, name)| crate::free_path(&dir, name.as_ref()));
            let url = path.map(|path| NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())));
            decide.call((url.as_deref().map_or(null_mut(), |url| std::ptr::from_ref(url).cast_mut()),));
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            view: &WKWebView,
            configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            self.new_view(view, configuration, action, features)
        }

        #[unsafe(method(webViewDidClose:))]
        fn closed(&self, view: &WKWebView) {
            if let Some(window) = view.window().filter(|_| self.ivars().tab.is_none()) {
                window.close();
            }
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, view: &WKWebView, message: &NSString, _frame: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            let done = done.copy();
            self.ask(view, "alert", message, None, move |_| done.call(()));
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, view: &WKWebView, message: &NSString, _frame: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let done = done.copy();
            self.ask(view, "confirm", message, None, move |agreed| done.call((Bool::new(agreed),)));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(&self, view: &WKWebView, message: &NSString, text: Option<&NSString>, _frame: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSString)>) {
            let done = done.copy();
            let field = NSTextField::textFieldWithString(text.unwrap_or(ns_string!("")), self.mtm());
            field.setFrameSize(NSSize::new(260.0, 24.0));
            let answer = field.clone();
            self.ask(view, "prompt", message, Some(&field), move |agreed| {
                let text = agreed.then(|| answer.stringValue());
                done.call((text.as_deref().map_or(null_mut(), |text| std::ptr::from_ref(text).cast_mut()),));
            });
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn choose_files(&self, view: &WKWebView, parameters: &WKOpenPanelParameters, _frame: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            let Some(window) = view.window() else { return done.call((null_mut(),)) };
            let panel = NSOpenPanel::openPanel(self.mtm());
            // SAFETY: plain property reads.
            let (several, folders) = unsafe { (parameters.allowsMultipleSelection(), parameters.allowsDirectories()) };
            panel.setAllowsMultipleSelection(several);
            panel.setCanChooseDirectories(folders);
            let (done, picked) = (done.copy(), panel.clone());
            let block = RcBlock::new(move |response| {
                let urls = (response == NSModalResponseOK).then(|| picked.URLs());
                done.call((urls.as_deref().map_or(null_mut(), |urls| std::ptr::from_ref(urls).cast_mut()),));
            });
            panel.beginSheetModalForWindow_completionHandler(&window, &block);
        }

        // There is no prompt that names the site, and the app's own permission is for dictation.
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn media(&self, _view: &WKWebView, _origin: &WKSecurityOrigin, _frame: &WKFrameInfo, _kind: WKMediaCaptureType, decide: &DynBlock<dyn Fn(WKPermissionDecision)>) {
            decide.call((WKPermissionDecision::Deny,));
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            let closing = notification.object();
            let closing = closing.as_deref().map(std::ptr::from_ref);
            // Dropped after this callback, which the window itself is running.
            let gone: Vec<Popup> = self
                .ivars()
                .popups
                .borrow_mut()
                .extract_if(.., |popup| closing == Some(Retained::as_ptr(&popup.window).cast()))
                .collect();
            if gone.is_empty() {
                self.tab(|tab| tab.window_closed());
            }
            for popup in &gone {
                unsafe { popup.view.setUIDelegate(None) };
            }
        }
    }
);

fn is_attachment(response: &NSURLResponse) -> bool {
    let Some(http) = response.downcast_ref::<objc2_foundation::NSHTTPURLResponse>() else { return false };
    http.valueForHTTPHeaderField(ns_string!("Content-Disposition"))
        .is_some_and(|value| value.to_string().trim_start().to_ascii_lowercase().starts_with("attachment"))
}

impl Delegate {
    pub fn new(main: MainThreadMarker, tab: Option<Box<dyn Events>>) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(DelegateIvars { tab, popups: RefCell::default() });
        unsafe { msg_send![super(this), init] }
    }

    fn tab(&self, tell: impl FnOnce(&dyn Events)) {
        if let Some(tab) = &self.ivars().tab {
            tell(&**tab);
        }
    }

    /// Reports the view's changes to the tab until `stop`.
    pub fn watch(&self, view: &WKWebView) {
        for key in OBSERVED {
            // SAFETY: `stop` removes the observer before either side goes away.
            unsafe {
                view.addObserver_forKeyPath_options_context(self, &NSString::from_str(key), NSKeyValueObservingOptions::empty(), null_mut());
            }
        }
        // SAFETY: WebKit keeps these weakly, and `stop` clears them.
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(self)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(self)));
            if view.respondsToSelector(sel!(_setFindDelegate:)) {
                let _: () = msg_send![view, _setFindDelegate: self];
            }
        }
    }

    pub fn stop(&self, view: &WKWebView) {
        for key in OBSERVED {
            // SAFETY: added by `watch`.
            unsafe { view.removeObserver_forKeyPath(self, &NSString::from_str(key)) };
        }
        unsafe {
            view.setNavigationDelegate(None);
            view.setUIDelegate(None);
            if view.respondsToSelector(sel!(_setFindDelegate:)) {
                let _: () = msg_send![view, _setFindDelegate: None::<&AnyObject>];
            }
        }
        for popup in self.ivars().popups.take() {
            popup.window.close();
        }
    }

    fn policy(&self, action: &WKNavigationAction) -> WKNavigationActionPolicy {
        // SAFETY: plain property reads.
        let (download, url, link, keys, own_window) = unsafe {
            (
                action.shouldPerformDownload(),
                action.request().URL().and_then(|url| url.absoluteString()),
                action.navigationType() == WKNavigationType::LinkActivated,
                action.modifierFlags(),
                action.targetFrame().is_some(),
            )
        };
        if download {
            return WKNavigationActionPolicy::Download;
        }
        let Some(url) = url.and_then(|url| Url::parse(&url.to_string()).ok()) else { return WKNavigationActionPolicy::Allow };
        let whole_tab = unsafe { action.targetFrame().is_some_and(|frame| frame.isMainFrame()) };
        if self.ivars().tab.as_ref().is_some_and(|tab| tab.refuses(&url, whole_tab)) {
            return WKNavigationActionPolicy::Cancel;
        }
        match url.scheme() {
            "http" | "https" if link && own_window && keys.contains(NSEventModifierFlags::Command) && self.ivars().tab.is_some() => {
                self.tab(|tab| tab.open_link(&url, !keys.contains(NSEventModifierFlags::Shift)));
                WKNavigationActionPolicy::Cancel
            }
            "http" | "https" | "about" | "data" | "blob" => WKNavigationActionPolicy::Allow,
            // Only on a click: a page must not start other apps by itself.
            "mailto" | "tel" if link => {
                let _ = std::process::Command::new("open").arg(url.as_str()).spawn();
                WKNavigationActionPolicy::Cancel
            }
            _ => WKNavigationActionPolicy::Cancel,
        }
    }

    /// A window with a size of its own opens as one; any other becomes a tab.
    fn new_view(
        &self,
        view: &WKWebView,
        configuration: &WKWebViewConfiguration,
        action: &WKNavigationAction,
        features: &WKWindowFeatures,
    ) -> Option<Retained<WKWebView>> {
        // SAFETY: plain property reads.
        let (width, height, url) = unsafe { (features.width(), features.height(), action.request().URL()) };
        let url = url.and_then(|url| url.absoluteString()).and_then(|url| Url::parse(&url.to_string()).ok());
        if width.is_some() || height.is_some() {
            let size = NSSize::new(width.map_or(600.0, |n| n.as_f64()), height.map_or(700.0, |n| n.as_f64()));
            return Some(self.open_popup(view, configuration, size));
        }
        let url = url.filter(|url| matches!(url.scheme(), "http" | "https"))?;
        let background = unsafe { action.modifierFlags() }.contains(NSEventModifierFlags::Command);
        self.tab(|tab| tab.open_link(&url, background));
        None
    }

    fn open_popup(&self, opener: &WKWebView, configuration: &WKWebViewConfiguration, size: NSSize) -> Retained<WKWebView> {
        let main = self.mtm();
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(size.width.clamp(320.0, 1600.0), size.height.clamp(240.0, 1200.0)));
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable;
        // SAFETY: the window is kept by `popups`, so it must not release itself on close.
        let (window, view) = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(main), frame, style, NSBackingStoreType::Buffered, false);
            window.setReleasedWhenClosed(false);
            (window, WKWebView::initWithFrame_configuration(WKWebView::alloc(main), frame, configuration))
        };
        let delegate = Self::new(main, None);
        // SAFETY: the delegate lives in `popups` beside the view and the window.
        unsafe {
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setCustomUserAgent(opener.customUserAgent().as_deref());
        }
        let host = unsafe { action_host(opener) };
        window.setTitle(&NSString::from_str(&host));
        window.setContentView(Some(&view));
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        window.center();
        window.makeKeyAndOrderFront(None);
        self.ivars().popups.borrow_mut().push(Popup { window, view: view.clone(), _delegate: delegate });
        view
    }

    /// A page's own alert, confirm or prompt, as a sheet: only its tab waits.
    fn ask(&self, view: &WKWebView, kind: &'static str, message: &NSString, field: Option<&NSTextField>, answer: impl Fn(bool) + 'static) {
        if view.window().is_none() {
            return answer(false);
        }
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(&unsafe { action_host(view) }));
        alert.setInformativeText(message);
        alert.addButtonWithTitle(ns_string!("OK"));
        if kind != "alert" {
            alert.addButtonWithTitle(ns_string!("Cancel"));
        }
        alert.setAccessoryView(field.map(|field| &***field));
        let this = self.retain();
        let end = RcBlock::new(move |response: NSModalResponse| {
            this.tab(|tab| tab.asked(None));
            answer(response == NSAlertFirstButtonReturn);
        });
        let field = field.map(|field| field.retain());
        let dialog = Dialog { kind, message: message.to_string(), alert, view: view.retain(), window: RefCell::default(), end, field };
        match &self.ivars().tab {
            Some(tab) => tab.asked(Some(dialog)),
            None => dialog.show(),
        }
    }
}

/// The site a view shows, to name whose dialog or window this is.
unsafe fn action_host(view: &WKWebView) -> String {
    let host = unsafe { view.URL() }.and_then(|url| url.host());
    host.map_or_else(|| "This page".into(), |host| host.to_string())
}

pub fn above(host: &NSView, clip: &ClipView) {
    // SAFETY: the host view is in a window, so it has a superview, alive on the main thread.
    if let Some(parent) = unsafe { host.superview() } {
        parent.addSubview_positioned_relativeTo(clip, NSWindowOrderingMode::Above, Some(host));
    }
}

/// A floating window for a tab taken out of the app.
pub fn floating_panel(main: MainThreadMarker, delegate: &Delegate, title: &str, size: NSSize) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable;
    let frame = NSRect::new(NSPoint::ZERO, size);
    // SAFETY: the tab keeps the window, so it must not release itself on close.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(main), frame, style, NSBackingStoreType::Buffered, false);
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitle(&NSString::from_str(title));
    window.setLevel(objc2_app_kit::NSFloatingWindowLevel);
    window.setContentAspectRatio(size);
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    window.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    if let Some(screen) = window.screen() {
        let area = screen.visibleFrame();
        let margin = 24.0;
        window.setFrameOrigin(NSPoint::new(area.origin.x + area.size.width - size.width - margin, area.origin.y + margin));
    }
    window
}

thread_local! {
    static OVER_GUEST: Cell<bool> = const { Cell::new(false) };
}

/// The app's page keeps hearing the mouse over a tab drawn above it, and would fight that tab for
/// the pointer's shape. It hears only the move that leaves it, which ends its hover styles.
pub fn quiet_under_guests(host: &NSView) {
    extern "C-unwind" fn mouse_moved(this: &NSView, _: Sel, event: &NSEvent) {
        // SAFETY: the superview is alive while its subview handles an event.
        let parent = unsafe { this.superview() };
        let top = parent.and_then(|parent| {
            let outer = unsafe { parent.superview() };
            parent.hitTest(outer.map_or(event.locationInWindow(), |outer| outer.convertPoint_fromView(event.locationInWindow(), None)))
        });
        let over = top.is_some_and(|top| !top.isDescendantOf(this));
        if OVER_GUEST.replace(over) && over {
            return;
        }
        // SAFETY: the method this one stands in front of, inherited from WKWebView.
        unsafe { msg_send![super(this, WKWebView::class()), mouseMoved: event] }
    }
    let class: *const AnyClass = host.class();
    // SAFETY: the signature is `mouseMoved:`'s. Only the app's own view class gets the method.
    unsafe {
        let method: extern "C-unwind" fn(&NSView, Sel, &NSEvent) = mouse_moved;
        objc2::ffi::class_addMethod(class.cast_mut(), sel!(mouseMoved:), std::mem::transmute::<_, Imp>(method), c"v@:@".as_ptr());
    }
}
