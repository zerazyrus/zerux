//! Who may use this server: a one-time pairing code, traded for a session cookie, or for a token
//! by the Zerux of another computer, whose page comes from an address of its own.
//!
//! The window on this computer gets a session that lives as long as the server. A device paired
//! from Settings gets one that is kept, as a hash, until it is revoked or unused for 30 days.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::extract::{Path, Request, State as Extract};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_HEADERS, AUTHORIZATION, COOKIE, HOST, ORIGIN, SET_COOKIE,
    USER_AGENT,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;
use zerux_protocol::Exit;

use crate::State;
use crate::rpc::Reply;
use crate::store::Store;

const SESSION_DAYS: i64 = 30;
const PAIRING_MINUTES: i64 = 10;
/// Wrong codes other devices may send within a minute, all together.
const MAX_WRONG_CODES: usize = 10;
/// How long a device waits to be let in. Phones give a request up after a minute.
const APPROVAL_SECONDS: i64 = 50;
/// How long a ticket opens a socket.
const TICKET_SECONDS: i64 = 60;
const COOKIE_METHOD: &str = "browser-session-cookie";
const TOKEN_METHOD: &str = "bearer-access-token";
const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// What a session may do. Zerux has one user, so every session gets all of it.
pub const SCOPES: &[&str] = &[
    "orchestration:read",
    "orchestration:operate",
    "terminal:operate",
    "relay:read",
    "access:read",
    "access:write",
    "relay:write",
];
pub const PERMISSIONS: &[&str] = &[
    "orchestration:read",
    "orchestration:operate",
    "settings:write",
    "providers:manage",
    "environment:maintain",
    "preview:operate",
    "diagnostics:read",
    "terminal:read",
    "terminal:operate",
    "source-control:write",
    "filesystem:read",
    "filesystem:write",
    "relay:read",
    "access:read",
    "access:write",
    "relay:write",
];

/// A caller's session. `revoked` ends the sockets it opened.
#[derive(Clone)]
pub struct Session {
    pub id: String,
    pub expires_at: DateTime<Utc>,
    pub revoked: CancellationToken,
}

struct Entry {
    session: Session,
    /// A paired device, kept across restarts; else the window on this computer.
    paired: bool,
    /// `COOKIE_METHOD` or `TOKEN_METHOD`.
    method: String,
    client: Value,
    account_device: Option<String>,
    issued_at: DateTime<Utc>,
    last_connected_at: Option<DateTime<Utc>>,
    sockets: usize,
}

struct Pairing {
    id: String,
    /// None for the window on this computer, which is not listed.
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    label: Option<String>,
    /// The computer of the user's account it was made for.
    account_device: Option<String>,
    /// The session that asked for it, which takes it along when it is revoked.
    made_by: Option<String>,
}

/// A way other devices reach this server.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    Tailscale,
    OwnServer,
    Account,
}

/// A computer of the user's account that has been let in here.
struct Trusted {
    /// The number it showed then.
    check: String,
    client: Value,
    since: DateTime<Utc>,
}

/// A device with a right code that the user has still to let in.
struct Waiting {
    /// A computer of the user's account, not one with a code from Settings.
    of_account: bool,
    /// Made up by the device and shown there too: whoever used the code first shows another.
    check: String,
    client: Value,
    since: DateTime<Utc>,
    approve: oneshot::Sender<()>,
}

pub struct Auth {
    port: u16,
    cookie_name: String,
    pairings: Mutex<HashMap<String, Pairing>>,
    /// By the hash of the secret in the cookie or token.
    sessions: Mutex<HashMap<String, Entry>>,
    wrong_codes: Mutex<Vec<DateTime<Utc>>>,
    /// For sockets, which cannot send a token: the key of the session each opens one for.
    tickets: Mutex<HashMap<String, (String, DateTime<Utc>)>>,
    /// By the id of the pairing.
    waiting: Mutex<HashMap<String, Waiting>>,
    /// By the id the account server knows the computer by.
    trusted: Mutex<HashMap<String, Trusted>>,
    /// The names other devices reach this server by, while those ways are on, and what ends the
    /// sockets that came by them.
    remote_hosts: Mutex<HashMap<Route, (String, CancellationToken)>>,
    changes: watch::Sender<u64>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn random_text(len: usize, alphabet: &[u8]) -> String {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| alphabet[*b as usize % alphabet.len()] as char).collect()
}

fn hash(secret: &str) -> String {
    Sha256::digest(secret).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn iso(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|time| time.with_timezone(&Utc))
}

/// What a browser says about its device, for the list in Settings.
fn client(headers: &HeaderMap, label: Option<&str>) -> Value {
    let agent = headers.get(USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let first = |names: &[(&str, &'static str)]| names.iter().find(|(mark, _)| agent.contains(mark)).map(|(_, name)| *name);
    let os = first(&[("iPhone", "iOS"), ("iPad", "iPadOS"), ("Android", "Android"), ("Mac OS X", "macOS"), ("Windows", "Windows"), ("Linux", "Linux")]);
    let browser = first(&[("ZeruxMobile", "Zerux"), ("Edg", "Edge"), ("CriOS", "Chrome"), ("FxiOS", "Firefox"), ("Firefox", "Firefox"), ("Chrome", "Chrome"), ("Safari", "Safari")]);
    let device = match os {
        Some("iOS") => "mobile",
        Some("iPadOS") => "tablet",
        Some("Android") if agent.contains("Mobile") => "mobile",
        Some("Android") => "tablet",
        Some(_) => "desktop",
        None => "unknown",
    };
    let mut client = json!({ "deviceType": device });
    let name = first(&[("iPhone", "iPhone"), ("iPad", "iPad")]).or(os);
    for (key, value) in [("label", label.or(name)), ("os", os), ("browser", browser)] {
        if let Some(value) = value {
            client[key] = json!(value);
        }
    }
    client
}

/// The host of a `Host` header or an origin's authority, without the port.
fn host_name(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    }
}

pub(crate) fn is_loopback(host: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].contains(&host)
}

fn host(headers: &HeaderMap) -> &str {
    headers.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

pub(crate) fn random_secret() -> String {
    random_text(43, b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_")
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers.get(AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
}

/// Where an admitted request comes from.
enum Caller {
    /// The server's own page, or no page at all.
    Own,
    /// The page of the Zerux on another computer.
    OtherComputer,
}

impl Auth {
    pub fn load(port: u16, store: &Store) -> rusqlite::Result<Self> {
        let now = Utc::now();
        let sessions = store.with(|conn| {
            conn.execute("DELETE FROM device_sessions WHERE expires_at <= ?1", [iso(now)])?;
            let mut statement = conn.prepare("SELECT secret_hash, session_id, client_json, issued_at, expires_at, last_connected_at, method, account_device FROM device_sessions")?;
            let rows = statement.query_map([], |row| {
                let (issued, expires): (String, String) = (row.get(3)?, row.get(4)?);
                let last: Option<String> = row.get(5)?;
                let entry = Entry {
                    session: Session { id: row.get(1)?, expires_at: time(&expires).unwrap_or(now), revoked: CancellationToken::new() },
                    paired: true,
                    method: row.get(6)?,
                    client: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_else(|_| json!({ "deviceType": "unknown" })),
                    account_device: row.get(7)?,
                    issued_at: time(&issued).unwrap_or(now),
                    last_connected_at: last.as_deref().and_then(time),
                    sockets: 0,
                };
                Ok((row.get(0)?, entry))
            })?;
            rows.collect()
        })?;
        let trusted = store.with(|conn| {
            let mut statement = conn.prepare("SELECT device, verification_code, client_json, approved_at FROM account_devices")?;
            let rows = statement.query_map([], |row| {
                let client = serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_else(|_| json!({ "deviceType": "unknown" }));
                Ok((row.get(0)?, Trusted { check: row.get(1)?, client, since: time(&row.get::<_, String>(3)?).unwrap_or(now) }))
            })?;
            rows.collect()
        })?;
        Ok(Auth {
            port,
            cookie_name: format!("zerux_session_{port}"),
            pairings: Mutex::default(),
            sessions: Mutex::new(sessions),
            wrong_codes: Mutex::default(),
            tickets: Mutex::default(),
            waiting: Mutex::default(),
            trusted: Mutex::new(trusted),
            remote_hosts: Mutex::default(),
            changes: watch::Sender::new(1),
        })
    }

    fn changed(&self) {
        self.changes.send_modify(|revision| *revision += 1);
    }

    pub fn set_remote_host(&self, route: Route, host: Option<String>) {
        let mut hosts = lock(&self.remote_hosts);
        let host = host.map(|host| host.to_ascii_lowercase());
        if hosts.get(&route).map(|(name, _)| name) == host.as_ref() {
            return;
        }
        let before = match host {
            Some(host) => hosts.insert(route, (host, CancellationToken::new())),
            None => hosts.remove(&route),
        };
        if let Some((_, closed)) = before {
            closed.cancel();
        }
    }

    /// Ends when the way a request came by is turned off. None if it already is.
    pub fn way_closed(&self, headers: &HeaderMap) -> Option<CancellationToken> {
        let name = host_name(host(headers));
        if is_loopback(&name.to_ascii_lowercase()) {
            return Some(CancellationToken::new());
        }
        lock(&self.remote_hosts).values().find(|(host, _)| host.eq_ignore_ascii_case(name)).map(|(_, closed)| closed.clone())
    }

    fn came_by(&self, route: Route, headers: &HeaderMap) -> bool {
        lock(&self.remote_hosts).get(&route).is_some_and(|(name, _)| name.eq_ignore_ascii_case(host_name(host(headers))))
    }

    fn is_remote(&self, headers: &HeaderMap) -> bool {
        !is_loopback(host_name(host(headers)))
    }

    /// Who asks, if the request names this server and does not come from a page of another site.
    /// The first stops a site whose name was pointed at this computer, the second one that
    /// would use the cookie the browser holds.
    fn admits(&self, request: &Request) -> Option<Caller> {
        let (path, headers) = (request.uri().path(), request.headers());
        // These carry a secret in their path: webhooks come through any tunnel, and a previewed
        // page has an origin of its own.
        if path.starts_with("/api/hooks/") || path.starts_with("/api/assets/") {
            return Some(Caller::Own);
        }
        let host = host(headers).to_ascii_lowercase();
        let name = host_name(&host);
        if !is_loopback(name) && !lock(&self.remote_hosts).values().any(|(host, _)| host == name) {
            return None;
        }
        // Only the agents on this computer use the app's tools.
        if path == "/mcp" && !is_loopback(name) {
            return None;
        }
        let Some(origin) = headers.get(ORIGIN) else { return Some(Caller::Own) };
        let origin = origin.to_str().ok()?.to_ascii_lowercase();
        let (scheme, site) = origin.split_once("://").filter(|(scheme, _)| matches!(*scheme, "http" | "https"))?;
        // On a hostile network anyone can answer for the plain address of a remote name.
        if site == host && (scheme == "https" || is_loopback(name) || name.ends_with(".localhost")) {
            return Some(Caller::Own);
        }
        // Zerux's window has a loopback address on every computer. Its cookie never counts here.
        let has_secret = || {
            bearer(headers).is_some()
                || path.starts_with("/api/attachments/upload/")
                || matches!(path, "/ws" | "/ws/voice") && request.uri().query().is_some_and(|query| query.split('&').any(|part| part.starts_with("wsTicket=")))
        };
        let open = path == "/.well-known/zerux/environment" || path == "/oauth/token";
        let asks = request.method() == Method::OPTIONS;
        (scheme == "http" && is_loopback(host_name(site)) && path != "/mcp" && (open || asks || has_secret())).then_some(Caller::OtherComputer)
    }

    /// A code that signs the window on this computer in, once.
    pub fn mint_pairing_token(&self) -> String {
        self.pair(None, None, None, None).0
    }

    /// A code for another computer of the user's account.
    pub(crate) fn pair_account_device(&self, device: String, name: String) -> String {
        self.pair(Some(name), Some(Duration::minutes(1)), Some(device), None).0
    }

    pub(crate) fn trusts(&self, device: &str) -> bool {
        lock(&self.trusted).contains_key(device)
    }

    fn trust(&self, store: &Store, device: &str, check: &str, client: &Value) -> Result<(), Refusal> {
        let now = Utc::now();
        store
            .with(|conn| {
                conn.execute(
                    "INSERT INTO account_devices (device, verification_code, client_json, approved_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (device) DO UPDATE SET client_json = excluded.client_json",
                    params![device, check, client.to_string(), iso(now)],
                )
            })
            .map_err(|_| Refusal::Store)?;
        let mut trusted = lock(&self.trusted);
        let known = trusted.entry(device.to_owned()).or_insert_with(|| Trusted { check: check.to_owned(), client: Value::Null, since: now });
        known.client = client.clone();
        Ok(())
    }

    /// Forgets computers of the account, and ends their sessions.
    fn distrust(&self, store: &Store, which: impl Fn(&str) -> bool) -> rusqlite::Result<bool> {
        let gone: Vec<String> = lock(&self.trusted).keys().filter(|device| which(device)).cloned().collect();
        for device in &gone {
            store.with(|conn| conn.execute("DELETE FROM account_devices WHERE device = ?1", [device]))?;
            lock(&self.trusted).remove(device);
        }
        lock(&self.pairings).retain(|_, pairing| !pairing.account_device.as_deref().is_some_and(&which));
        self.end_account_sessions(store, which)?;
        if !gone.is_empty() {
            self.changed();
        }
        Ok(!gone.is_empty())
    }

    pub(crate) fn end_account_sessions(&self, store: &Store, which: impl Fn(&str) -> bool) -> rusqlite::Result<()> {
        let ended: Vec<String> = lock(&self.sessions).values().filter(|entry| entry.account_device.as_deref().is_some_and(&which)).map(|entry| entry.session.id.clone()).collect();
        if !ended.is_empty() {
            self.revoke(store, |id| ended.iter().any(|ended| ended == id))?;
        }
        Ok(())
    }

    /// Forgets the computers that are no longer in the account.
    pub(crate) fn keep_account_devices(&self, store: &Store, kept: &[&str]) {
        if self.distrust(store, |device| !kept.contains(&device)).is_err() {
            eprintln!("[account] could not end the sessions of removed computers");
        }
    }

    fn pair(&self, label: Option<String>, lifetime: Option<Duration>, account_device: Option<String>, made_by: Option<String>) -> (String, String) {
        let (code, id, now) = (random_text(12, CODE_ALPHABET), uuid::Uuid::new_v4().to_string(), Utc::now());
        let pairing = Pairing { id: id.clone(), expires_at: lifetime.map(|lifetime| now + lifetime), created_at: now, label, account_device, made_by };
        lock(&self.pairings).insert(code.clone(), pairing);
        (code, id)
    }

    /// Takes the pairing a code stands for, which uses the code up.
    fn claim(&self, code: &str, headers: &HeaderMap) -> Result<Pairing, Refusal> {
        let now = Utc::now();
        let pairing = lock(&self.pairings).remove(code).filter(|pairing| pairing.expires_at.is_none_or(|end| end > now));
        if let Some(pairing) = pairing {
            return Ok(pairing);
        }
        // Only wrong codes are held back: someone guessing must not keep other devices out.
        if self.is_remote(headers) {
            let mut wrong = lock(&self.wrong_codes);
            wrong.retain(|at| now - *at < Duration::minutes(1));
            if wrong.len() >= MAX_WRONG_CODES {
                return Err(Refusal::TooMany);
            }
            wrong.push(now);
        }
        Err(Refusal::Wrong)
    }

    /// Waits until the user lets the device in. The page is open to the internet on this way, so
    /// a code someone saw over a shoulder must not be enough.
    async fn approved(&self, pairing: &Pairing, check: Option<String>, client: Value) -> Result<(), Refusal> {
        /// Also when the device hangs up.
        struct Leave<'a>(&'a Auth, &'a str);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                lock(&self.0.waiting).remove(self.1);
                self.0.changed();
            }
        }
        let check = check.filter(|check| (4..=8).contains(&check.len()) && check.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or(Refusal::NotApproved)?;
        let (approve, answer) = oneshot::channel();
        let waiting = Waiting { of_account: pairing.account_device.is_some(), check, client, since: Utc::now(), approve };
        lock(&self.waiting).insert(pairing.id.clone(), waiting);
        let _leave = Leave(self, &pairing.id);
        self.changed();
        match tokio::time::timeout(std::time::Duration::from_secs(APPROVAL_SECONDS as u64), answer).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Refusal::NotApproved),
        }
    }

    /// Trades a code for a session, once the user lets the device in where that is needed.
    /// `describe` tells of the device, given the label the code was made for. `asks`: a new
    /// computer of the user's account needs that too.
    async fn enter(&self, store: &Store, asks: bool, headers: &HeaderMap, code: &str, check: Option<String>, method: &str, describe: impl Fn(Option<&str>) -> Value) -> Result<(String, DateTime<Utc>), Refusal> {
        let pairing = self.claim(&code.trim().to_ascii_uppercase(), headers)?;
        let client = describe(pairing.label.as_deref());
        let open_to_all = [Route::OwnServer, Route::Account].iter().any(|route| self.came_by(*route, headers));
        let must_ask = pairing.account_device.as_deref().map_or(open_to_all, |device| asks && !self.trusts(device));
        if must_ask {
            self.approved(&pairing, check.clone(), client.clone()).await?;
        }
        if let Some(device) = &pairing.account_device {
            self.trust(store, device, check.as_deref().unwrap_or("0000"), &client)?;
        }
        self.admit(store, &pairing, method, client)
    }

    /// Opens a session for the pairing: its secret, and when it ends.
    fn admit(&self, store: &Store, pairing: &Pairing, method: &str, client: Value) -> Result<(String, DateTime<Utc>), Refusal> {
        let now = Utc::now();
        let secret = random_secret();
        let entry = Entry {
            session: Session { id: uuid::Uuid::new_v4().to_string(), expires_at: now + Duration::days(SESSION_DAYS), revoked: CancellationToken::new() },
            paired: pairing.expires_at.is_some(),
            method: method.to_owned(),
            client: if pairing.expires_at.is_some() { client } else { json!({ "label": "Zerux", "deviceType": "desktop" }) },
            account_device: pairing.account_device.clone(),
            issued_at: now,
            last_connected_at: None,
            sockets: 0,
        };
        let (key, expires_at) = (hash(&secret), entry.session.expires_at);
        if entry.paired {
            store
                .with(|conn| {
                    conn.execute(
                        "INSERT INTO device_sessions (secret_hash, session_id, client_json, issued_at, expires_at, method, account_device) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![key, entry.session.id, entry.client.to_string(), iso(now), iso(expires_at), entry.method, entry.account_device],
                    )
                })
                .map_err(|_| Refusal::Store)?;
        }
        // A device of the account that connects again leaves its last session behind.
        let old: Vec<String> = match &entry.account_device {
            None => Vec::new(),
            device => lock(&self.sessions).values().filter(|other| other.account_device == *device).map(|other| other.session.id.clone()).collect(),
        };
        lock(&self.sessions).insert(key, entry);
        if !old.is_empty() {
            self.revoke(store, |id| old.iter().any(|old| old == id)).map_err(|_| Refusal::Store)?;
        }
        self.changed();
        Ok((secret, expires_at))
    }

    /// Browsers share the cookies of loopback between all ports, so there the port is in the name.
    /// Another device knows this server by one address, whichever port it gets at a restart.
    fn cookie_name(&self, headers: &HeaderMap) -> &str {
        if self.is_remote(headers) { "zerux_session" } else { &self.cookie_name }
    }

    fn secret<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        let name = self.cookie_name(headers);
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
    }

    fn live(&self, key: &str) -> Option<Session> {
        lock(&self.sessions).get(key).map(|entry| entry.session.clone()).filter(|session| session.expires_at > Utc::now())
    }

    /// The live session named by the request's token, else by its cookie.
    pub fn session(&self, headers: &HeaderMap) -> Option<Session> {
        self.live(&hash(bearer(headers).or_else(|| self.secret(headers))?))
    }

    /// Moves the end of a session in use, at most once a day. Whether it did.
    fn renew(&self, store: &Store, secret: &str) -> bool {
        let (key, now) = (hash(secret), Utc::now());
        let end = now + Duration::days(SESSION_DAYS);
        {
            let mut sessions = lock(&self.sessions);
            let Some(entry) = sessions.get_mut(&key) else { return false };
            if entry.session.expires_at <= now || end - entry.session.expires_at < Duration::days(1) {
                return false;
            }
            entry.session.expires_at = end;
        }
        let _ = store.with(|conn| conn.execute("UPDATE device_sessions SET expires_at = ?2 WHERE secret_hash = ?1", params![key, iso(end)]));
        true
    }

    /// A ticket for one socket of the session the request names, and when it ends.
    fn ticket(&self, store: &Store, headers: &HeaderMap) -> Option<(String, DateTime<Utc>)> {
        let token = bearer(headers);
        let key = hash(token.or_else(|| self.secret(headers))?);
        self.live(&key)?;
        // A cookie is renewed where it can be sent again.
        if let Some(token) = token {
            self.renew(store, token);
        }
        let (ticket, now) = (random_secret(), Utc::now());
        let end = now + Duration::seconds(TICKET_SECONDS);
        let mut tickets = lock(&self.tickets);
        tickets.retain(|_, (_, end)| *end > now);
        tickets.insert(ticket.clone(), (key, end));
        Some((ticket, end))
    }

    /// The session a ticket opens a socket for, which uses the ticket up.
    pub fn redeem(&self, ticket: &str) -> Option<Session> {
        let (key, end) = lock(&self.tickets).remove(ticket)?;
        if end > Utc::now() { self.live(&key) } else { None }
    }

    fn cookie(&self, secret: &str, headers: &HeaderMap) -> String {
        let secure = if self.is_remote(headers) { "; Secure" } else { "" };
        format!("{}={secret}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{secure}", self.cookie_name(headers), SESSION_DAYS * 86_400)
    }

    /// Counts a socket of the session until the guard is dropped.
    pub fn connected(self: &Arc<Self>, store: &Store, id: &str) -> Connected {
        let now = Utc::now();
        if let Some(entry) = lock(&self.sessions).values_mut().find(|entry| entry.session.id == id) {
            entry.sockets += 1;
            entry.last_connected_at = Some(now);
        }
        let _ = store.with(|conn| conn.execute("UPDATE device_sessions SET last_connected_at = ?2 WHERE session_id = ?1", params![id, iso(now)]));
        self.changed();
        Connected { auth: Arc::clone(self), id: id.to_owned() }
    }

    /// Ends the paired sessions `which` picks, with their sockets. The window on this computer
    /// stays: it could not sign in again before a restart.
    fn revoke(&self, store: &Store, which: impl Fn(&str) -> bool) -> rusqlite::Result<usize> {
        let ids: Vec<String> = lock(&self.sessions).values().filter(|entry| entry.paired && which(&entry.session.id)).map(|entry| entry.session.id.clone()).collect();
        store.with(|conn| {
            let tx = conn.transaction()?;
            for id in &ids {
                tx.execute("DELETE FROM device_sessions WHERE session_id = ?1", [id])?;
            }
            tx.commit()
        })?;
        lock(&self.sessions).retain(|_, entry| {
            let ends = ids.contains(&entry.session.id);
            if ends {
                entry.session.revoked.cancel();
            }
            !ends
        });
        lock(&self.pairings).retain(|_, pairing| !pairing.made_by.as_ref().is_some_and(|by| ids.contains(by)));
        self.changed();
        Ok(ids.len())
    }

    pub fn descriptor(&self) -> Value {
        json!({
            "policy": if !lock(&self.remote_hosts).is_empty() { "remote-reachable" } else { "loopback-browser" },
            "bootstrapMethods": ["one-time-token"],
            "sessionMethods": [COOKIE_METHOD, TOKEN_METHOD],
            "sessionCookieName": self.cookie_name,
            "serverUpdateScope": "environment:maintain",
        })
    }

    /// The open codes and the sessions, as `current` sees them.
    fn snapshot(&self, current: &str) -> Value {
        let now = Utc::now();
        let mut links = Vec::new();
        for pairing in lock(&self.pairings).values().filter(|pairing| pairing.account_device.is_none()) {
            let Some(expires_at) = pairing.expires_at.filter(|end| *end > now) else { continue };
            let mut link = json!({
                "id": pairing.id, "subject": "one-time-token", "scopes": SCOPES, "permissions": PERMISSIONS,
                "createdAt": iso(pairing.created_at), "expiresAt": iso(expires_at),
            });
            if let Some(label) = &pairing.label {
                link["label"] = json!(label);
            }
            links.push(link);
        }
        for (id, waiting) in lock(&self.waiting).iter() {
            links.push(json!({
                "id": id, "subject": if waiting.of_account { "cloud-connect" } else { "one-time-token" }, "scopes": SCOPES, "permissions": PERMISSIONS,
                "createdAt": iso(waiting.since), "expiresAt": iso(waiting.since + Duration::seconds(APPROVAL_SECONDS)),
                "connectDeviceRequest": { "verificationCode": waiting.check, "client": waiting.client },
            }));
        }
        let mut sessions: Vec<(DateTime<Utc>, Value)> = lock(&self.sessions)
            .values()
            .filter(|entry| entry.session.expires_at > now)
            .map(|entry| {
                let mut session = json!({
                    "sessionId": entry.session.id,
                    "subject": if entry.account_device.is_some() { "cloud-connect" } else if entry.paired { "one-time-token" } else { "desktop" },
                    "scopes": SCOPES,
                    "permissions": PERMISSIONS,
                    "method": entry.method,
                    "client": entry.client,
                    "issuedAt": iso(entry.issued_at),
                    "expiresAt": iso(entry.session.expires_at),
                    "lastConnectedAt": entry.last_connected_at.map(iso),
                    "connected": entry.sockets > 0,
                    "current": entry.session.id == current,
                });
                if let Some(device) = &entry.account_device {
                    session["proofKeyThumbprint"] = json!(device);
                }
                (entry.issued_at, session)
            })
            .collect();
        sessions.sort_by_key(|(issued_at, _)| *issued_at);
        let mut devices: Vec<(DateTime<Utc>, Value)> = lock(&self.trusted)
            .iter()
            .map(|(id, trusted)| (trusted.since, json!({ "proofKeyThumbprint": id, "verificationCode": trusted.check, "client": trusted.client, "approvedAt": iso(trusted.since) })))
            .collect();
        devices.sort_by_key(|(since, _)| *since);
        json!({
            "pairingLinks": links,
            "clientSessions": sessions.into_iter().map(|(_, session)| session).collect::<Vec<_>>(),
            "connectDevices": devices.into_iter().map(|(_, device)| device).collect::<Vec<_>>(),
        })
    }

    /// The list of devices, whole again after each change.
    pub async fn subscribe(&self, session: &Session, reply: &Reply) -> Exit {
        let mut changes = self.changes.subscribe();
        loop {
            let revision = *changes.borrow_and_update();
            reply.chunk(vec![json!({ "version": 1, "revision": revision, "type": "snapshot", "payload": self.snapshot(&session.id) })]).await;
            if changes.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

pub struct Connected {
    auth: Arc<Auth>,
    id: String,
}

impl Drop for Connected {
    fn drop(&mut self) {
        if let Some(entry) = lock(&self.auth.sessions).values_mut().find(|entry| entry.session.id == self.id) {
            entry.sockets = entry.sockets.saturating_sub(1);
        }
        self.auth.changed();
    }
}

/// Why a request got no session, or not what it asked for.
enum Refusal {
    Wrong,
    TooMany,
    NotApproved,
    Store,
    NoSession,
    Scopes,
    OwnSession,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, mut body) = match self {
            Refusal::Wrong => (StatusCode::UNAUTHORIZED, json!({ "_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid", "reason": "invalid_credential" })),
            Refusal::NoSession => (StatusCode::UNAUTHORIZED, json!({ "_tag": "EnvironmentAuthInvalidError", "code": "auth_invalid", "reason": "missing_credential" })),
            Refusal::TooMany => (StatusCode::TOO_MANY_REQUESTS, json!({ "error": "Too many wrong pairing codes. Try again in a minute." })),
            Refusal::Store => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "_tag": "EnvironmentInternalError", "code": "internal_error", "reason": "internal_error" })),
            Refusal::NotApproved => (StatusCode::INTERNAL_SERVER_ERROR, json!({ "_tag": "EnvironmentInternalError", "code": "internal_error", "reason": "connect_device_approve_failed" })),
            Refusal::Scopes => (StatusCode::BAD_REQUEST, json!({ "_tag": "EnvironmentRequestInvalidError", "code": "invalid_request", "reason": "invalid_scope" })),
            Refusal::OwnSession => {
                (StatusCode::FORBIDDEN, json!({ "_tag": "EnvironmentOperationForbiddenError", "code": "operation_forbidden", "reason": "current_session_revoke_not_allowed" }))
            }
        };
        body["traceId"] = json!(uuid::Uuid::new_v4().to_string());
        (status, Json(body)).into_response()
    }
}

/// Refuses what was not meant for this server, before anything else sees it.
pub async fn guard(Extract(state): Extract<Arc<State>>, request: Request, next: Next) -> Response {
    let mut request = request;
    match state.auth.admits(&request) {
        None => (StatusCode::FORBIDDEN, Json(json!({ "error": "This address or page may not use Zerux." }))).into_response(),
        Some(Caller::Own) => next.run(request).await,
        Some(Caller::OtherComputer) => {
            let mut response = if request.method() == Method::OPTIONS {
                let asked = request.headers().get(ACCESS_CONTROL_REQUEST_HEADERS).cloned().unwrap_or(HeaderValue::from_static(""));
                let allowed = [(ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST")), (ACCESS_CONTROL_ALLOW_HEADERS, asked), (ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"))];
                (StatusCode::NO_CONTENT, allowed).into_response()
            } else {
                request.headers_mut().remove(COOKIE);
                next.run(request).await
            };
            // Any page may read the answer, which without a cookie holds only what a secret gave.
            response.headers_mut().insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            response
        }
    }
}

pub async fn session(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Response {
    let auth = &state.auth;
    let token = bearer(&headers);
    let secret = token.or_else(|| auth.secret(&headers));
    let renewed = secret.filter(|secret| auth.renew(&state.projects.store, secret) && token.is_none()).map(|secret| auth.cookie(secret, &headers));
    let body = match auth.session(&headers) {
        Some(s) => json!({
            "authenticated": true,
            "auth": auth.descriptor(),
            "scopes": SCOPES,
            "permissions": PERMISSIONS,
            "sessionMethod": if token.is_some() { TOKEN_METHOD } else { COOKIE_METHOD },
            "sessionId": s.id,
            "expiresAt": iso(s.expires_at),
        }),
        None => json!({ "authenticated": false, "auth": auth.descriptor() }),
    };
    match renewed {
        Some(cookie) => ([(SET_COOKIE, cookie)], Json(body)).into_response(),
        None => Json(body).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    credential: String,
    verification_code: Option<String>,
}

pub async fn browser_session(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(body): Json<Credential>) -> Response {
    let auth = &state.auth;
    let entered = auth.enter(&state.projects.store, state.account.asks_first(), &headers, &body.credential, body.verification_code, COOKIE_METHOD, |label| client(&headers, label));
    let (secret, expires_at) = match entered.await {
        Ok(session) => session,
        Err(refusal) => return refusal.into_response(),
    };
    let body = json!({
        "authenticated": true,
        "scopes": SCOPES,
        "permissions": PERMISSIONS,
        "sessionMethod": COOKIE_METHOD,
        "expiresAt": iso(expires_at),
    });
    ([(SET_COOKIE, state.auth.cookie(&secret, &headers))], Json(body)).into_response()
}

#[derive(Deserialize)]
pub struct TokenRequest {
    grant_type: String,
    subject_token: String,
    subject_token_type: String,
    requested_token_type: String,
    scope: Option<String>,
    client_label: Option<String>,
    client_device_type: Option<String>,
    client_os: Option<String>,
    verification_code: Option<String>,
}

/// Trades a pairing code for a token, which the Zerux of another computer keeps.
pub async fn token(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Form(body): Form<TokenRequest>) -> Response {
    let known = body.grant_type == "urn:ietf:params:oauth:grant-type:token-exchange"
        && body.subject_token_type == "urn:zerux:params:oauth:token-type:environment-bootstrap"
        && body.requested_token_type == ACCESS_TOKEN;
    // As for codes: no session can be given less than everything.
    if !known || body.scope.is_some() {
        return Refusal::Scopes.into_response();
    }
    let say = |text: &Option<String>| text.as_deref().map(|text| text.trim().chars().take(80).collect::<String>()).filter(|text| !text.is_empty());
    let kind = body.client_device_type.as_deref().filter(|kind| ["desktop", "mobile", "tablet"].contains(kind)).unwrap_or("unknown");
    let describe = |label: Option<&str>| {
        let mut client = json!({ "deviceType": kind });
        for (key, value) in [("label", label.map(str::to_owned).or_else(|| say(&body.client_label))), ("os", say(&body.client_os))] {
            if let Some(value) = value {
                client[key] = json!(value);
            }
        }
        client
    };
    match state.auth.enter(&state.projects.store, state.account.asks_first(), &headers, &body.subject_token, body.verification_code.clone(), TOKEN_METHOD, describe).await {
        Ok((secret, expires_at)) => Json(json!({
            "access_token": secret,
            "issued_token_type": ACCESS_TOKEN,
            "token_type": "Bearer",
            "expires_in": (expires_at - Utc::now()).num_seconds(),
            "scope": SCOPES.join(" "),
        }))
        .into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// A ticket to open one socket with, as a page can send no token along with it.
pub async fn ticket(Extract(state): Extract<Arc<State>>, Path(purpose): Path<String>, headers: HeaderMap) -> Response {
    if !matches!(purpose.as_str(), "rpc" | "media") {
        return StatusCode::NOT_FOUND.into_response();
    }
    match state.auth.ticket(&state.projects.store, &headers) {
        Some((ticket, end)) => Json(json!({ "ticket": ticket, "expiresAt": iso(end) })).into_response(),
        None => no_session(&headers),
    }
}

/// Refuses a request that has no session, or one that ended.
pub fn no_session(headers: &HeaderMap) -> Response {
    if bearer(headers).is_some() { Refusal::Wrong } else { Refusal::NoSession }.into_response()
}

pub async fn create_pairing(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<Value>) -> Response {
    let Some(session) = state.auth.session(&headers) else { return Refusal::NoSession.into_response() };
    // Every session may do everything, so a code for less cannot be given.
    if ["scopes", "access", "purpose", "bindToSessionKey"].iter().any(|key| !input[key].is_null()) {
        return Refusal::Scopes.into_response();
    }
    let label = input["label"].as_str().map(|label| label.trim().chars().take(80).collect::<String>()).filter(|label| !label.is_empty());
    let lifetime = Duration::minutes(PAIRING_MINUTES);
    let (code, id) = state.auth.pair(label.clone(), Some(lifetime), None, Some(session.id));
    state.auth.changed();
    let mut body = json!({ "id": id, "credential": code, "expiresAt": iso(Utc::now() + lifetime) });
    if let Some(label) = label {
        body["label"] = json!(label);
    }
    Json(body).into_response()
}

#[derive(Deserialize)]
pub struct LinkId {
    id: String,
}

pub async fn revoke_pairing(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<LinkId>) -> Response {
    if state.auth.session(&headers).is_none() {
        return Refusal::NoSession.into_response();
    }
    let revoked = {
        let mut pairings = lock(&state.auth.pairings);
        let before = pairings.len();
        pairings.retain(|_, pairing| pairing.expires_at.is_none() || pairing.id != input.id);
        pairings.len() < before
    };
    // Dropping the other end of its wait turns the device away.
    let revoked = lock(&state.auth.waiting).remove(&input.id).is_some() || revoked;
    state.auth.changed();
    Json(json!({ "revoked": revoked })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingId {
    pairing_link_id: String,
}

pub async fn approve(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<WaitingId>) -> Response {
    if state.auth.session(&headers).is_none() {
        return Refusal::NoSession.into_response();
    }
    let waiting = lock(&state.auth.waiting).remove(&input.pairing_link_id);
    let approved = waiting.is_some_and(|waiting| waiting.approve.send(()).is_ok());
    Json(json!({ "approved": approved })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionId {
    session_id: String,
}

pub async fn revoke_client(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<SessionId>) -> Response {
    let Some(current) = state.auth.session(&headers) else { return Refusal::NoSession.into_response() };
    if current.id == input.session_id {
        return Refusal::OwnSession.into_response();
    }
    // A computer of the account would come back by itself where new ones are not asked about.
    let device = lock(&state.auth.sessions).values().find(|entry| entry.session.id == input.session_id).and_then(|entry| entry.account_device.clone());
    if let Some(device) = device {
        return revoked(state.auth.distrust(&state.projects.store, |id| id == device));
    }
    match state.auth.revoke(&state.projects.store, |id| id == input.session_id) {
        Ok(count) => Json(json!({ "revoked": count > 0 })).into_response(),
        Err(_) => Refusal::Store.into_response(),
    }
}

fn revoked(result: rusqlite::Result<bool>) -> Response {
    match result {
        Ok(revoked) => Json(json!({ "revoked": revoked })).into_response(),
        Err(_) => Refusal::Store.into_response(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceId {
    /// The UI's name for what stands for the device; here its id in the account.
    proof_key_thumbprint: String,
}

/// Takes the trust in a computer of the account back.
pub async fn revoke_device(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<DeviceId>) -> Response {
    if state.auth.session(&headers).is_none() {
        return Refusal::NoSession.into_response();
    }
    revoked(state.auth.distrust(&state.projects.store, |id| id == input.proof_key_thumbprint))
}

pub async fn revoke_others(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Response {
    let Some(current) = state.auth.session(&headers) else { return Refusal::NoSession.into_response() };
    lock(&state.auth.pairings).retain(|_, pairing| pairing.expires_at.is_none());
    let own = lock(&state.auth.sessions).values().find(|entry| entry.session.id == current.id).and_then(|entry| entry.account_device.clone());
    if state.auth.distrust(&state.projects.store, |device| own.as_deref() != Some(device)).is_err() {
        return Refusal::Store.into_response();
    }
    match state.auth.revoke(&state.projects.store, |id| id != current.id) {
        Ok(count) => Json(json!({ "revokedCount": count })).into_response(),
        Err(_) => Refusal::Store.into_response(),
    }
}
