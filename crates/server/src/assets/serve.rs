//! `GET /api/assets/<token>/<name>`: sends the file a signed URL allows, whole or a range, with
//! headers that keep its scripts away from the app.

use std::fs::{File, Metadata};
use std::io::{self, Read, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use axum::body::Body;
use axum::extract::{Path as UrlPath, RawQuery, State as Extract};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use super::signer::hex;
use super::{access, kinds};
use crate::State;
use crate::mcp_apps::page;

/// A page above this size is served as it is, without the script added to it.
const MAX_PAGE: u64 = 5 * 1024 * 1024;
/// What the policy put into the page of an MCP app may add to it.
const MAX_POLICY: u64 = 256 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// An opaque origin keeps a page's scripts from the app's cookies, storage and server. A page
/// can open without a click, so `alert` and its like are off.
const HTML_POLICY: &str = "sandbox allow-scripts allow-forms allow-popups allow-downloads";
const XML_POLICY: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const DOWNLOAD_POLICY: &str = "default-src 'none'; sandbox";
/// Tells the app the scroll position of a previewed page and puts it back after a reload; only the
/// page itself can. Minified.
const SCROLL_SCRIPT: &str = r#"<script>"use strict";(()=>{var E="zerux/notifications/file-preview-scroll",i="zerux/file-preview/restore-scroll",r="zerux/notifications/file-preview-scroll-restored";var t=window.parent;if(t!==window){let o=0;window.addEventListener("scroll",()=>{o||(o=requestAnimationFrame(()=>{o=0,t.postMessage({jsonrpc:"2.0",method:E,params:{x:scrollX,y:scrollY}},"*")}))},{passive:!0}),window.addEventListener("message",({source:_,data:e})=>{if(_!==t||e?.jsonrpc!=="2.0"||e.method!==i)return;let{x:n,y:s}=e.params??{};typeof n!="number"||typeof s!="number"||(window.scrollTo({left:n,top:s,behavior:"instant"}),t.postMessage({jsonrpc:"2.0",method:r},"*"))})}})();</script>"#;
/// Hands Escape to the app from a page shown full screen.
const ESCAPE_SCRIPT: &str = r#"<script>"use strict";(()=>{var e="zerux/notifications/keydown";window.parent!==window&&window.addEventListener("keydown",o=>{if(!o.isTrusted||o.key!=="Escape"||o.isComposing||o.repeat||document.fullscreenElement||document.querySelector(":modal"))return;let t=n=>{n!==o||o.defaultPrevented||o.cancelBubble||window.parent.postMessage({jsonrpc:"2.0",method:e,params:{key:o.key,code:o.code}},"*")};window.addEventListener("keydown",t),setTimeout(()=>window.removeEventListener("keydown",t))},!0);})();</script>"#;
const FULLSCREEN_PARAM: &str = "zerux-fullscreen";

const URL_PART: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');
/// RFC 5987 leaves fewer characters bare than a URL does.
const HEADER_PART: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~');

static MIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w!#$&^.+-]+/[\w!#$&^.+-]+$").expect("a valid pattern"));

/// What a URL leads to.
pub enum Asset {
    File(Box<FileAsset>),
    Bytes { bytes: Vec<u8>, mime: String },
}

pub struct FileAsset {
    pub path: PathBuf,
    pub file: File,
    pub meta: Metadata,
    /// The type to serve it as; None goes by the extension.
    pub mime: Option<String>,
    /// The name to save it under, for a download.
    pub download: Option<String>,
    /// A project's page or a file it loads: the URL stays while the file changes, so the
    /// browser asks again each time.
    pub live: bool,
    /// The page of an MCP app.
    pub app: Option<AppPage>,
}

pub struct AppPage {
    /// What the page tells the UI to show it is the one asked for.
    pub proof: Option<String>,
}

impl FileAsset {
    pub fn open(path: PathBuf) -> io::Result<Option<FileAsset>> {
        Ok(access::open(&path, None)?.map(|(file, meta)| FileAsset { path, file, meta, mime: None, download: None, live: false, app: None }))
    }
}

/// `encodeURIComponent`.
pub fn url_part(text: &str) -> String {
    utf8_percent_encode(text, URL_PART).to_string()
}

fn is_xml(mime: &str) -> bool {
    mime.ends_with("/xml") || mime.contains("/xml-") || mime.ends_with("+xml")
}

fn inline_mime(path: &Path, claimed: Option<&str>) -> String {
    let claimed = claimed.map(kinds::bare).filter(|mime| MIME.is_match(mime));
    claimed.unwrap_or_else(|| match kinds::preview_type(&kinds::extension(path)) {
        Some(mime) => mime.to_owned(),
        None => mime_guess::from_path(path).first_or_octet_stream().to_string(),
    })
}

fn disposition(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() || matches!(c, '"' | '\\') { '_' } else { c }).collect();
    let ascii: String = name.chars().map(|c| if matches!(c, ' '..='~') && c != '%' { c } else { '_' }).collect();
    let extended = if ascii == name { String::new() } else { format!("; filename*=UTF-8''{}", utf8_percent_encode(&name, HEADER_PART)) };
    format!("attachment; filename=\"{ascii}\"{extended}")
}

struct Headers(HeaderMap);

impl Headers {
    fn new(cache: &'static str) -> Headers {
        let mut headers = HeaderMap::new();
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        // Pages have an opaque origin, which may load its own fonts and modules only this way.
        // The signature in the URL is what guards the file.
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        Headers(headers)
    }

    fn set(&mut self, name: header::HeaderName, value: impl AsRef<str>) {
        if let Ok(value) = HeaderValue::from_str(value.as_ref()) {
            self.0.insert(name, value);
        }
    }
}

fn unchanged(asked: &HeaderMap, etag: &str) -> bool {
    let tag = |text: &str| text.trim().trim_start_matches("W/").to_owned();
    let given = asked.get(header::IF_NONE_MATCH).and_then(|value| value.to_str().ok());
    given.is_some_and(|given| given.trim() == "*" || given.split(',').any(|one| tag(one) == tag(etag)))
}

#[derive(Debug, PartialEq)]
enum Range {
    Whole,
    Part { start: u64, len: u64 },
    Unsatisfiable,
}

/// One `bytes=` range of a file of `size` bytes; anything else asks for the whole file.
fn range(asked: &str, size: u64) -> Range {
    let bounds = asked.trim().to_ascii_lowercase().strip_prefix("bytes=").and_then(|text| text.split_once('-').map(|(a, b)| (a.to_owned(), b.to_owned())));
    let number = |text: &str| if text.is_empty() { Ok(None) } else { text.parse::<u64>().map(Some) };
    let Some((Ok(first), Ok(last))) = bounds.map(|(first, last)| (number(&first), number(&last))) else { return Range::Whole };
    let (start, end) = match (first, last) {
        (None, None) => return Range::Whole,
        (Some(first), Some(last)) if last < first => return Range::Whole,
        (Some(first), _) if first >= size => return Range::Unsatisfiable,
        (None, Some(0)) => return Range::Unsatisfiable,
        (None, _) if size == 0 => return Range::Unsatisfiable,
        (Some(first), last) => (first, last.map_or(size, |last| last.saturating_add(1).min(size))),
        (None, Some(tail)) => (size.saturating_sub(tail), size),
    };
    Range::Part { start, len: end - start }
}

pub async fn get(Extract(state): Extract<Arc<State>>, UrlPath((token, name)): UrlPath<(String, String)>, RawQuery(query): RawQuery, method: Method, asked: HeaderMap) -> Response {
    let found = tokio::task::spawn_blocking(move || state.assets.resolve(&state, &token, &name)).await;
    let fullscreen = query.is_some_and(|query| query.split('&').any(|pair| pair.split('=').next() == Some(FULLSCREEN_PARAM)));
    let response = match found {
        Ok(Ok(Some(Asset::Bytes { bytes, mime }))) => Ok(send_bytes(bytes, &mime, &asked)),
        Ok(Ok(Some(Asset::File(asset)))) => send_file(*asset, &method, &asked, fullscreen).await,
        Ok(Ok(None)) => return (StatusCode::NOT_FOUND, "Not Found").into_response(),
        Ok(Err(error)) => Err(error),
        Err(error) => Err(io::Error::other(error)),
    };
    response.unwrap_or_else(|error| {
        eprintln!("[assets] {error}");
        (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response()
    })
}

fn send_bytes(bytes: Vec<u8>, mime: &str, asked: &HeaderMap) -> Response {
    let mut headers = Headers::new("private, max-age=3600");
    let etag = format!("W/\"{}\"", &hex(&Sha256::digest(&bytes))[..32]);
    headers.set(header::ETAG, &etag);
    if unchanged(asked, &etag) {
        return (StatusCode::NOT_MODIFIED, headers.0).into_response();
    }
    headers.set(header::CONTENT_TYPE, mime);
    (headers.0, bytes).into_response()
}

/// Whether a frame is loading the page, rather than a script reading it.
fn is_frame(asked: &HeaderMap) -> bool {
    let is = |name: &str, wanted: &str| asked.get(name).is_none_or(|value| value == wanted);
    !asked.contains_key(header::ORIGIN) && is("sec-fetch-mode", "navigate") && is("sec-fetch-dest", "iframe")
}

async fn send_app(mut headers: Headers, file: File, app: AppPage, asked: &HeaderMap) -> io::Result<Response> {
    let limit = page::MAX_HTML as u64 + MAX_POLICY;
    let read = move || {
        let mut html = String::new();
        file.take(limit + 1).read_to_string(&mut html).map(|_| html)
    };
    let html = tokio::task::spawn_blocking(read).await.map_err(io::Error::other)??;
    if html.len() as u64 > limit {
        return Ok((StatusCode::PAYLOAD_TOO_LARGE, "MCP app is too large to preview.").into_response());
    }
    headers.set(header::REFERRER_POLICY, "no-referrer");
    // Only the frame gets the proof: any page may read this URL with a script.
    let proof = app.proof.map(Value::from);
    if proof.is_some() {
        headers.set(header::CACHE_CONTROL, "private, no-store");
    }
    let bridge = if proof.is_none() { Some(Value::Null) } else { proof.filter(|_| is_frame(asked)) };
    Ok((headers.0, page::with_scripts(&html, bridge.as_ref())).into_response())
}

async fn send_file(asset: FileAsset, method: &Method, asked: &HeaderMap, fullscreen: bool) -> io::Result<Response> {
    let FileAsset { path, file, meta, mime, download, live, app } = asset;
    let inline = inline_mime(&path, mime.as_deref());
    let is_media = download.is_none() && (inline.starts_with("audio/") || inline.starts_with("video/"));
    let mut headers = Headers::new(match (live, is_media) {
        (true, _) => "private, no-cache",
        // Kept media would outlive its URL.
        (_, true) => "private, no-store",
        _ => "private, max-age=3600",
    });
    let is_page = download.is_none() && inline == "text/html";
    match &download {
        Some(name) => {
            // A type that opens as a document is not named, whatever becomes of the disposition.
            let safe = mime.filter(|mime| MIME.is_match(mime) && !mime.eq_ignore_ascii_case("text/html") && !is_xml(&mime.to_lowercase()));
            headers.set(header::CONTENT_TYPE, safe.as_deref().unwrap_or("application/octet-stream"));
            headers.set(header::CONTENT_DISPOSITION, disposition(name));
            headers.set(header::CONTENT_SECURITY_POLICY, DOWNLOAD_POLICY);
        }
        None if is_page => {
            headers.set(header::CONTENT_TYPE, "text/html; charset=utf-8");
            headers.set(header::CONTENT_SECURITY_POLICY, HTML_POLICY);
        }
        None => {
            headers.set(header::CONTENT_TYPE, &inline);
            if is_xml(&inline) {
                headers.set(header::CONTENT_SECURITY_POLICY, XML_POLICY);
            }
        }
    }
    if let Some(app) = app.filter(|_| is_page) {
        return send_app(headers, file, app, asked).await;
    }
    let script = match (is_page, live) {
        (true, true) => Some(SCROLL_SCRIPT),
        (true, false) if fullscreen => Some(ESCAPE_SCRIPT),
        _ => None,
    };
    let script = script.filter(|_| meta.len() <= MAX_PAGE);
    let etag = format!("W/\"{}\"", &hex(&Sha256::digest(format!("{}{}", crate::os::revision(&meta), script.is_some())))[..32]);
    headers.set(header::ETAG, &etag);
    if unchanged(asked, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, headers.0).into_response());
    }
    if let Some(script) = script {
        let mut page = tokio::task::spawn_blocking(move || {
            let mut page = Vec::with_capacity(meta.len() as usize + script.len());
            file.take(MAX_PAGE).read_to_end(&mut page).map(|_| page)
        })
        .await
        .map_err(io::Error::other)??;
        // Last in the document, so it changes neither the doctype nor the page's own scripts.
        page.extend_from_slice(script.as_bytes());
        return Ok((headers.0, page).into_response());
    }
    headers.set(header::ACCEPT_RANGES, "bytes");
    let size = meta.len();
    // A range that depends on a version is answered whole, which is always right.
    let wanted = asked.get(header::RANGE).filter(|_| method == Method::GET && !asked.contains_key(header::IF_RANGE)).and_then(|value| value.to_str().ok());
    let (status, start, len) = match wanted.map_or(Range::Whole, |wanted| range(wanted, size)) {
        Range::Whole => (StatusCode::OK, 0, size),
        Range::Part { start, len } => {
            headers.set(header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", start + len - 1));
            (StatusCode::PARTIAL_CONTENT, start, len)
        }
        Range::Unsatisfiable => {
            headers.set(header::CONTENT_RANGE, format!("bytes */{size}"));
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers.0).into_response());
        }
    };
    headers.set(header::CONTENT_LENGTH, len.to_string());
    let mut file = tokio::fs::File::from_std(file);
    file.seek(SeekFrom::Start(start)).await?;
    Ok((status, headers.0, Body::from_stream(ReaderStream::with_capacity(file.take(len), READ_CHUNK))).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_as_browsers_ask_for_them() {
        assert_eq!(range("bytes=0-", 10), Range::Part { start: 0, len: 10 });
        assert_eq!(range("bytes=2-4", 10), Range::Part { start: 2, len: 3 });
        assert_eq!(range("bytes=8-99", 10), Range::Part { start: 8, len: 2 });
        assert_eq!(range("bytes=-3", 10), Range::Part { start: 7, len: 3 });
        assert_eq!(range("bytes=-30", 10), Range::Part { start: 0, len: 10 });
        assert_eq!((range("bytes=10-", 10), range("bytes=-0", 10), range("bytes=-1", 0)), (Range::Unsatisfiable, Range::Unsatisfiable, Range::Unsatisfiable));
        for whole in ["bytes=-", "bytes=4-2", "bytes=0-1,3-4", "items=0-1", "bytes=a-"] {
            assert_eq!(range(whole, 10), Range::Whole, "{whole}");
        }
        assert_eq!(range("bytes=0-18446744073709551615", 10), Range::Part { start: 0, len: 10 });
    }

    #[test]
    fn a_download_keeps_its_name() {
        assert_eq!(disposition("a b.txt"), r#"attachment; filename="a b.txt""#);
        assert_eq!(disposition("tệp\"1.txt"), r#"attachment; filename="t_p_1.txt"; filename*=UTF-8''t%E1%BB%87p_1.txt"#);
        assert_eq!(disposition("50%25.txt"), r#"attachment; filename="50_25.txt"; filename*=UTF-8''50%2525.txt"#);
    }
}
