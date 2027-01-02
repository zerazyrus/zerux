//! The microphone, for dictation. The app's own page gets it from its web view without a question;
//! what else the window shows, such as the page of an MCP app in a frame, is refused. The system
//! asks the user once, on macOS with the text in Info.plist. The browser tabs have web views of
//! their own, which refuse (`preview/view.rs`).

#[cfg(target_os = "macos")]
pub use macos::{is_granted, offer};
#[cfg(target_os = "linux")]
pub use linux::offer;
#[cfg(windows)]
pub use windows::offer;

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::OnceLock;

    use block2::DynBlock;
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{NSInteger, NSString};
    use objc2_web_kit::{WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKWebView};
    use tauri::{Url, WebviewWindow};

    static ORIGIN: OnceLock<String> = OnceLock::new();

    /// Tauri's own answer is the same for every frame, so the method that gives it is replaced. Only
    /// the app's window has a delegate of that class.
    pub fn offer(window: &WebviewWindow, page: Url) -> tauri::Result<()> {
        ORIGIN.get_or_init(|| page.origin().ascii_serialization());
        window.with_webview(|webview| {
            // SAFETY: the window's own web view, on the main thread, alive for this call.
            let Some(delegate) = (unsafe { (*webview.inner().cast::<WKWebView>()).UIDelegate() }) else { return };
            let delegate: &AnyObject = (*delegate).as_ref();
            let ask = sel!(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:);
            if let Some(method) = delegate.class().instance_method(ask) {
                let answer: extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, &WKSecurityOrigin, &WKFrameInfo, WKMediaCaptureType, &DynBlock<dyn Fn(WKPermissionDecision)>) = answer;
                // SAFETY: the signature is the method's.
                unsafe { method.set_implementation(std::mem::transmute::<_, Imp>(answer)) };
            }
        })
    }

    /// Whether the user lets the app use the microphone.
    pub fn is_granted() -> bool {
        #[link(name = "AVFoundation", kind = "framework")]
        unsafe extern "C" {
            static AVMediaTypeAudio: &'static NSString;
        }
        const AUTHORIZED: NSInteger = 3;
        // SAFETY: a constant of the framework, and the signature is the method's.
        let status: NSInteger = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio] };
        status == AUTHORIZED
    }

    extern "C-unwind" fn answer(
        _: &AnyObject,
        _: Sel,
        _view: &WKWebView,
        _page: &WKSecurityOrigin,
        frame: &WKFrameInfo,
        kind: WKMediaCaptureType,
        decide: &DynBlock<dyn Fn(WKPermissionDecision)>,
    ) {
        // SAFETY: plain property reads, on the main thread.
        let (whole_page, origin) = unsafe {
            let origin = frame.securityOrigin();
            (frame.isMainFrame(), format!("{}://{}:{}", origin.protocol(), origin.host(), origin.port()))
        };
        let own = whole_page && ORIGIN.get() == Some(&origin);
        decide.call((if own && kind == WKMediaCaptureType::Microphone { WKPermissionDecision::Grant } else { WKPermissionDecision::Deny },));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use gtk::prelude::*;
    use tauri::{Url, WebviewWindow};
    use webkit2gtk::{DeviceInfoPermissionRequest, PermissionRequestExt, SettingsExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt, WebViewExt};

    /// WebKitGTK has capture off, and refuses what nobody answers. It does not tell which frame asks;
    /// it refuses frames the page did not name the microphone for, and the page names it for none.
    pub fn offer(window: &WebviewWindow, page: Url) -> tauri::Result<()> {
        window.with_webview(move |webview| {
            let view = webview.inner();
            view.connect_permission_request(move |view, request| {
                let microphone = request.downcast_ref::<UserMediaPermissionRequest>().is_some_and(|media| media.is_for_audio_device() && !media.is_for_video_device());
                // The names of the microphones to choose from.
                let asked = microphone || request.is::<DeviceInfoPermissionRequest>();
                let own = asked && view.uri().and_then(|uri| Url::parse(&uri).ok()).is_some_and(|url| url.origin() == page.origin());
                if own {
                    request.allow();
                }
                own
            });
            if let Some(settings) = WebViewExt::settings(&view) {
                settings.set_enable_media_stream(true);
            }
        })
    }
}

#[cfg(windows)]
mod windows {
    use tauri::{Url, WebviewWindow};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW, COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2,
        ICoreWebView2_4, ICoreWebView2Frame3, ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2PermissionRequestedEventArgs3,
    };
    use webview2_com::{FrameCreatedEventHandler, FramePermissionRequestedEventHandler, PermissionRequestedEventHandler, take_pwstr};
    use windows::core::{Interface, PWSTR, Result};

    /// WebView2 would ask in a prompt of its own, and keep the answer. A frame's request names the
    /// page's origin, so frames are refused before the page hears of it.
    pub fn offer(window: &WebviewWindow, page: Url) -> tauri::Result<()> {
        window.with_webview(move |webview| {
            // SAFETY: the window's own web view, on the thread it belongs to.
            if let Err(error) = unsafe { webview.controller().CoreWebView2().and_then(|view| attach(&view, page)) } {
                eprintln!("[microphone] {error}");
            }
        })
    }

    unsafe fn attach(view: &ICoreWebView2, page: Url) -> Result<()> {
        let mut token = 0;
        let created = FrameCreatedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            let refuse = FramePermissionRequestedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: the live argument of this event.
                unsafe {
                    if is_microphone(&args)? {
                        answer(&args, false)?;
                        args.SetHandled(true)?;
                    }
                }
                Ok(())
            }));
            let mut token = 0;
            // SAFETY: the live argument of this event, whose frame hears of its inner frames too.
            unsafe { args.Frame()?.cast::<ICoreWebView2Frame3>()?.add_PermissionRequested(&refuse, &mut token) }
        }));
        let asked = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: the live argument of this event; the text is freed by `take_pwstr`.
            unsafe {
                if !is_microphone(&args)? {
                    return Ok(());
                }
                let mut from = PWSTR::null();
                args.Uri(&mut from)?;
                let own = Url::parse(&take_pwstr(from)).is_ok_and(|from| from.origin() == page.origin());
                answer(&args, own)
            }
        }));
        // SAFETY: the view is alive. Without word of its frames the page is not answered either.
        unsafe {
            view.cast::<ICoreWebView2_4>()?.add_FrameCreated(&created, &mut token)?;
            view.add_PermissionRequested(&asked, &mut token)
        }
    }

    unsafe fn is_microphone(args: &ICoreWebView2PermissionRequestedEventArgs) -> Result<bool> {
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        unsafe { args.PermissionKind(&mut kind)? };
        Ok(kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE)
    }

    /// Kept by nobody: a saved answer would also be that of the page's frames.
    unsafe fn answer(args: &ICoreWebView2PermissionRequestedEventArgs, allow: bool) -> Result<()> {
        unsafe {
            args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?.SetSavesInProfile(false)?;
            args.SetState(if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY })
        }
    }
}
