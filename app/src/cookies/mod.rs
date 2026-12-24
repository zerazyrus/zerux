//! Cookies of another browser copied into a profile of the in-app browser, so sites stay signed
//! in. The other browser's files are only read.
//!
//! - [`sources`]: the browsers of this Mac, their profiles, and why one cannot be read.
//! - [`chromium`], [`firefox`], [`safari`]: the cookies of one file.

mod chromium;
mod firefox;
mod safari;
mod sources;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use block2::RcBlock;
use chrono::Utc;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_foundation::{
    NSDate, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieExpires, NSHTTPCookieName, NSHTTPCookiePath,
    NSHTTPCookieSameSiteLax, NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict, NSHTTPCookieSecure,
    NSHTTPCookieValue, NSMutableDictionary, NSString, ns_string,
};
use objc2_web_kit::WKHTTPCookieStore;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::preview::{data_store, on_main};
use sources::Engine;

/// How many sites without their cookies are named.
const NAMED_DOMAINS: usize = 20;

/// Why an import did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Refusal {
    NotInstalled,
    NeedsKeychainApproval,
    KeychainItemMissing,
    NeedsFullDiskAccess,
    BrowserRunning,
    KeychainUnavailable,
    UnknownSource,
    UnknownSourceProfile,
    SessionUnavailable,
    ReadFailed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SameSite {
    /// `None`, or not said.
    Open,
    Lax,
    Strict,
}

#[derive(Debug, PartialEq)]
struct Cookie {
    /// Starts with a dot when subdomains get the cookie too.
    host: String,
    name: String,
    value: String,
    path: String,
    secure: bool,
    http_only: bool,
    /// Unix seconds; `None` ends with the session.
    expires: Option<i64>,
    same_site: SameSite,
}

#[derive(Debug, Default)]
struct Found {
    cookies: Vec<Cookie>,
    /// Hosts of cookies that could not be read, one entry per cookie.
    unreadable: Vec<String>,
}

fn bare(host: &str) -> &str {
    host.strip_prefix('.').unwrap_or(host)
}

/// Opens another browser's database, never for writing.
fn open(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
}

/// The cookies of the profile the UI chose, which must be one of those listed.
fn read(source_id: &str, directory: &str) -> Result<Found, Refusal> {
    let home = sources::home();
    let source = sources::all().iter().find(|source| source.id == source_id).ok_or(Refusal::UnknownSource)?;
    if let Some(refusal) = source.unavailable(&home) {
        return Err(refusal);
    }
    if !source.profiles(&home).iter().any(|profile| profile.directory == directory) {
        return Err(Refusal::UnknownSourceProfile);
    }
    let file = source.cookie_file(&home, directory).ok_or(Refusal::ReadFailed)?;
    match source.engine {
        Engine::Chromium { service, account } => chromium::read(&file, &chromium::key(service, account)?),
        Engine::Firefox => firefox::read(&file).map_err(|_| Refusal::ReadFailed),
        Engine::Safari => safari::read(&file),
    }
}

/// `None` when macOS finds the cookie malformed.
fn native(cookie: &Cookie) -> Option<Retained<NSHTTPCookie>> {
    let text = NSString::from_str;
    let properties = NSMutableDictionary::<NSString, AnyObject>::new();
    // SAFETY: Foundation's constant keys, each with the type of value it documents.
    unsafe {
        properties.insert(NSHTTPCookieName, &*text(&cookie.name));
        properties.insert(NSHTTPCookieValue, &*text(&cookie.value));
        properties.insert(NSHTTPCookieDomain, &*text(&cookie.host));
        properties.insert(NSHTTPCookiePath, &*text(&cookie.path));
        if cookie.secure {
            properties.insert(NSHTTPCookieSecure, ns_string!("TRUE"));
        }
        if cookie.http_only {
            // No public constant; `NSHTTPCookie` reads this key all the same.
            properties.insert(ns_string!("HttpOnly"), ns_string!("TRUE"));
        }
        if let Some(expires) = cookie.expires {
            properties.insert(NSHTTPCookieExpires, &*NSDate::dateWithTimeIntervalSince1970(expires as f64));
        }
        match cookie.same_site {
            SameSite::Open => {}
            SameSite::Lax => properties.insert(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteLax),
            SameSite::Strict => properties.insert(NSHTTPCookieSameSitePolicy, NSHTTPCookieSameSiteStrict),
        }
        NSHTTPCookie::cookieWithProperties(&properties)
    }
}

/// WebKit writes cookies out seconds later, and an app that quits first loses them. It can be told
/// to hurry, though not by its public interface.
fn flush(jar: &WKHTTPCookieStore, then: &RcBlock<dyn Fn()>) {
    if jar.respondsToSelector(sel!(_flushCookiesToDiskWithCompletionHandler:)) {
        // SAFETY: the method exists, and takes a block without arguments.
        unsafe { msg_send![jar, _flushCookiesToDiskWithCompletionHandler: &**then] }
    } else {
        then.call(());
    }
}

/// Adds the cookies to a profile; answers the hosts of those WebKit cannot hold.
async fn write(app: &AppHandle, partition: String, cookies: Vec<Cookie>) -> Result<Vec<String>, String> {
    on_main(app, move |done| {
        let Some(main) = MainThreadMarker::new() else { return };
        // SAFETY: on the main thread.
        let (store, jar) = unsafe {
            let store = data_store(main, &partition);
            let jar = store.httpCookieStore();
            (store, jar)
        };
        let mut refused = Vec::new();
        let mut accepted = Vec::new();
        for cookie in &cookies {
            match native(cookie) {
                Some(cookie) => accepted.push(cookie),
                None => refused.push(bare(&cookie.host).to_owned()),
            }
        }
        if accepted.is_empty() {
            let _ = done.send(refused);
            return;
        }
        let left = Cell::new(accepted.len());
        let answer = RefCell::new(Some((done, refused)));
        let finish = RcBlock::new(move || {
            // The store is held until its cookies are on disk.
            let _held = &store;
            if let Some((done, refused)) = answer.take() {
                let _ = done.send(refused);
            }
        });
        let kept = jar.clone();
        let settled = Rc::new(move || {
            left.set(left.get() - 1);
            if left.get() == 0 {
                flush(&kept, &finish);
            }
        });
        for cookie in &accepted {
            let settled = Rc::clone(&settled);
            // SAFETY: on the main thread, where WebKit also calls the block it copies.
            unsafe { jar.setCookie_completionHandler(cookie, Some(&RcBlock::new(move || settled()))) };
        }
    })
    .await
}

#[tauri::command(async)]
pub fn cookie_sources() -> Vec<sources::Listed> {
    let home = sources::home();
    sources::all().iter().map(|source| source.listed(&home)).collect()
}

/// Whether Safari's cookies can be read, which takes Full Disk Access.
#[tauri::command(async)]
pub fn full_disk_access() -> bool {
    sources::safari_readable(&sources::home())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    source_id: String,
    source_profile_directory: String,
    partition: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    imported: usize,
    skipped: usize,
    skipped_domains: Vec<String>,
}

#[tauri::command]
pub async fn cookie_import(app: AppHandle, input: Import) -> Result<Imported, String> {
    let Import { source_id, source_profile_directory: directory, partition } = input;
    // The UI picks its words by the reason in this message.
    let refused = |refusal: Refusal| {
        let reason = serde_json::to_value(refusal).unwrap_or_default();
        format!("Importing cookies from {source_id} failed: {}.", reason.as_str().unwrap_or("readFailed"))
    };
    // Off the runtime's own threads: the Keychain may ask the user first.
    let source = source_id.clone();
    let found = tauri::async_runtime::spawn_blocking(move || read(&source, &directory)).await;
    let mut found = found.map_err(|_| refused(Refusal::ReadFailed))?.map_err(refused)?;
    // Browsers keep cookies past their end until they next tidy up; writing one would delete its namesake.
    let now = Utc::now().timestamp();
    found.cookies.retain(|cookie| cookie.expires.is_none_or(|end| end > now));
    let total = found.cookies.len();
    let unwritten = write(&app, partition, found.cookies).await.map_err(|_| refused(Refusal::SessionUnavailable))?;
    let imported = total - unwritten.len();
    let skipped = unwritten.len() + found.unreadable.len();
    let domains: BTreeSet<String> = found.unreadable.into_iter().chain(unwritten).collect();
    Ok(Imported { imported, skipped, skipped_domains: domains.into_iter().take(NAMED_DOMAINS).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_keeps_every_part_of_a_cookie() {
        // macOS cuts an end more than 400 days away.
        let end = Utc::now().timestamp() + 30 * 24 * 60 * 60;
        let mut cookie = Cookie {
            host: ".example.com".into(),
            name: "sid".into(),
            value: "a=b; ü".into(),
            path: "/app".into(),
            secure: true,
            http_only: true,
            expires: Some(end),
            same_site: SameSite::Strict,
        };
        let made = native(&cookie).unwrap();
        assert_eq!((made.domain().to_string(), made.path().to_string()), (".example.com".into(), "/app".into()));
        assert_eq!((made.name().to_string(), made.value().to_string()), ("sid".into(), "a=b; ü".into()));
        assert!(made.isSecure() && made.isHTTPOnly() && !made.isSessionOnly());
        assert_eq!(made.expiresDate().unwrap().timeIntervalSince1970(), end as f64);
        assert_eq!(made.sameSitePolicy().unwrap().to_string().to_lowercase(), "strict");

        cookie = Cookie { host: "example.com".into(), secure: false, http_only: false, expires: None, same_site: SameSite::Open, ..cookie };
        let made = native(&cookie).unwrap();
        assert_eq!(made.domain().to_string(), "example.com", "for this host alone");
        assert!(!made.isSecure() && !made.isHTTPOnly() && made.isSessionOnly());
        assert!(made.sameSitePolicy().is_none());
    }
}
