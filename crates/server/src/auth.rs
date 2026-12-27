//! Who may use this server: a one-time pairing code, traded for a session cookie.
//!
//! The window on this computer gets a session that lives as long as the server. A device paired
//! from Settings gets one that is kept, as a hash, until it is revoked or unused for 30 days.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::Json;
use axum::extract::{Request, State as Extract};
use axum::http::header::{COOKIE, HOST, ORIGIN, SET_COOKIE, USER_AGENT};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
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
    client: Value,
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
}

/// A way other devices reach this server.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    Tailscale,
    OwnServer,
}

/// A device with a right code that the user has still to let in.
struct Waiting {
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
    /// By the hash of the secret in the cookie.
    sessions: Mutex<HashMap<String, Entry>>,
    wrong_codes: Mutex<Vec<DateTime<Utc>>>,
    /// By the id of the pairing.
    waiting: Mutex<HashMap<String, Waiting>>,
    /// The names other devices reach this server by, while those ways are on.
    remote_hosts: Mutex<HashMap<Route, String>>,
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

fn is_loopback(host: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].contains(&host)
}

fn host(headers: &HeaderMap) -> &str {
    headers.get(HOST).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

impl Auth {
    pub fn load(port: u16, store: &Store) -> rusqlite::Result<Self> {
        let now = Utc::now();
        let sessions = store.with(|conn| {
            conn.execute("DELETE FROM device_sessions WHERE expires_at <= ?1", [iso(now)])?;
            let mut statement = conn.prepare("SELECT secret_hash, session_id, client_json, issued_at, expires_at, last_connected_at FROM device_sessions")?;
            let rows = statement.query_map([], |row| {
                let (issued, expires): (String, String) = (row.get(3)?, row.get(4)?);
                let last: Option<String> = row.get(5)?;
                let entry = Entry {
                    session: Session { id: row.get(1)?, expires_at: time(&expires).unwrap_or(now), revoked: CancellationToken::new() },
                    paired: true,
                    client: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_else(|_| json!({ "deviceType": "unknown" })),
                    issued_at: time(&issued).unwrap_or(now),
                    last_connected_at: last.as_deref().and_then(time),
                    sockets: 0,
                };
                Ok((row.get(0)?, entry))
            })?;
            rows.collect()
        })?;
        Ok(Auth {
            port,
            cookie_name: format!("zerux_session_{port}"),
            pairings: Mutex::default(),
            sessions: Mutex::new(sessions),
            wrong_codes: Mutex::default(),
            waiting: Mutex::default(),
            remote_hosts: Mutex::default(),
            changes: watch::Sender::new(1),
        })
    }

    fn changed(&self) {
        self.changes.send_modify(|revision| *revision += 1);
    }

    pub fn set_remote_host(&self, route: Route, host: Option<String>) {
        let mut hosts = lock(&self.remote_hosts);
        match host {
            Some(host) => hosts.insert(route, host.to_ascii_lowercase()),
            None => hosts.remove(&route),
        };
    }

    fn came_by(&self, route: Route, headers: &HeaderMap) -> bool {
        lock(&self.remote_hosts).get(&route).is_some_and(|name| name.eq_ignore_ascii_case(host_name(host(headers))))
    }

    fn is_remote(&self, headers: &HeaderMap) -> bool {
        !is_loopback(host_name(host(headers)))
    }

    /// Whether the request names this server and does not come from a page of another site.
    /// The first stops a site whose name was pointed at this computer, the second one that
    /// would use the cookie the browser holds.
    fn admits(&self, path: &str, headers: &HeaderMap) -> bool {
        // These carry a secret in their path: webhooks come through any tunnel, and a previewed
        // page has an origin of its own.
        if path.starts_with("/api/hooks/") || path.starts_with("/api/assets/") {
            return true;
        }
        let host = host(headers).to_ascii_lowercase();
        let name = host_name(&host);
        if !is_loopback(name) && !lock(&self.remote_hosts).values().any(|host| host == name) {
            return false;
        }
        // Only the agents on this computer use the app's tools.
        if path == "/mcp" && !is_loopback(name) {
            return false;
        }
        match headers.get(ORIGIN).map(|origin| origin.to_str().unwrap_or_default().to_ascii_lowercase()) {
            None => true,
            Some(origin) => origin.split_once("://").is_some_and(|(scheme, site)| matches!(scheme, "http" | "https") && site == host),
        }
    }

    /// A code that signs the window on this computer in, once.
    pub fn mint_pairing_token(&self) -> String {
        self.pair(None, None).0
    }

    fn pair(&self, label: Option<String>, lifetime: Option<Duration>) -> (String, String) {
        let (code, id, now) = (random_text(12, CODE_ALPHABET), uuid::Uuid::new_v4().to_string(), Utc::now());
        let pairing = Pairing { id: id.clone(), expires_at: lifetime.map(|lifetime| now + lifetime), created_at: now, label };
        lock(&self.pairings).insert(code.clone(), pairing);
        (code, id)
    }

    /// Takes the pairing a code stands for, which uses the code up.
    fn claim(&self, code: &str, headers: &HeaderMap) -> Result<Pairing, Refusal> {
        let now = Utc::now();
        // Someone guessing from outside must not lock the window on this computer out.
        let counted = self.is_remote(headers);
        if counted {
            let mut wrong = lock(&self.wrong_codes);
            wrong.retain(|at| now - *at < Duration::minutes(1));
            if wrong.len() >= MAX_WRONG_CODES {
                return Err(Refusal::TooMany);
            }
        }
        let pairing = lock(&self.pairings).remove(code).filter(|pairing| pairing.expires_at.is_none_or(|end| end > now));
        let Some(pairing) = pairing else {
            if counted {
                lock(&self.wrong_codes).push(now);
            }
            return Err(Refusal::Wrong);
        };
        Ok(pairing)
    }

    /// Waits until the user lets the device in. The page is open to the internet on this way, so
    /// a code someone saw over a shoulder must not be enough.
    async fn approved(&self, pairing: &Pairing, check: Option<String>, headers: &HeaderMap) -> Result<(), Refusal> {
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
        let waiting = Waiting { check, client: client(headers, pairing.label.as_deref()), since: Utc::now(), approve };
        lock(&self.waiting).insert(pairing.id.clone(), waiting);
        let _leave = Leave(self, &pairing.id);
        self.changed();
        match tokio::time::timeout(std::time::Duration::from_secs(APPROVAL_SECONDS as u64), answer).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Refusal::NotApproved),
        }
    }

    /// Opens a session for the pairing: the secret for the cookie, and when it ends.
    fn admit(&self, store: &Store, pairing: &Pairing, headers: &HeaderMap) -> Result<(String, DateTime<Utc>), Refusal> {
        let now = Utc::now();
        let secret = random_text(43, b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_");
        let entry = Entry {
            session: Session { id: uuid::Uuid::new_v4().to_string(), expires_at: now + Duration::days(SESSION_DAYS), revoked: CancellationToken::new() },
            paired: pairing.expires_at.is_some(),
            client: if pairing.expires_at.is_some() { client(headers, pairing.label.as_deref()) } else { json!({ "label": "Zerux", "deviceType": "desktop" }) },
            issued_at: now,
            last_connected_at: None,
            sockets: 0,
        };
        let (key, expires_at) = (hash(&secret), entry.session.expires_at);
        if entry.paired {
            store
                .with(|conn| {
                    conn.execute(
                        "INSERT INTO device_sessions (secret_hash, session_id, client_json, issued_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![key, entry.session.id, entry.client.to_string(), iso(now), iso(expires_at)],
                    )
                })
                .map_err(|_| Refusal::Store)?;
        }
        lock(&self.sessions).insert(key, entry);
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

    /// The live session named by the request's cookie.
    pub fn session(&self, headers: &HeaderMap) -> Option<Session> {
        let key = hash(self.secret(headers)?);
        lock(&self.sessions).get(&key).map(|entry| entry.session.clone()).filter(|session| session.expires_at > Utc::now())
    }

    /// Moves the end of a session in use, at most once a day: the cookie to send again.
    fn renew(&self, store: &Store, headers: &HeaderMap) -> Option<String> {
        let (secret, now) = (self.secret(headers)?, Utc::now());
        let (key, end) = (hash(secret), now + Duration::days(SESSION_DAYS));
        {
            let mut sessions = lock(&self.sessions);
            let entry = sessions.get_mut(&key)?;
            if entry.session.expires_at <= now || end - entry.session.expires_at < Duration::days(1) {
                return None;
            }
            entry.session.expires_at = end;
        }
        let _ = store.with(|conn| conn.execute("UPDATE device_sessions SET expires_at = ?2 WHERE secret_hash = ?1", params![key, iso(end)]));
        Some(self.cookie(secret, headers))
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
        self.changed();
        Ok(ids.len())
    }

    pub fn descriptor(&self) -> Value {
        json!({
            "policy": if !lock(&self.remote_hosts).is_empty() { "remote-reachable" } else { "loopback-browser" },
            "bootstrapMethods": ["one-time-token"],
            "sessionMethods": ["browser-session-cookie"],
            "sessionCookieName": self.cookie_name,
            "serverUpdateScope": "environment:maintain",
        })
    }

    /// The open codes and the sessions, as `current` sees them.
    fn snapshot(&self, current: &str) -> Value {
        let now = Utc::now();
        let mut links = Vec::new();
        for pairing in lock(&self.pairings).values() {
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
                "id": id, "subject": "one-time-token", "scopes": SCOPES, "permissions": PERMISSIONS,
                "createdAt": iso(waiting.since), "expiresAt": iso(waiting.since + Duration::seconds(APPROVAL_SECONDS)),
                "connectDeviceRequest": { "verificationCode": waiting.check, "client": waiting.client },
            }));
        }
        let mut sessions: Vec<(DateTime<Utc>, Value)> = lock(&self.sessions)
            .values()
            .filter(|entry| entry.session.expires_at > now)
            .map(|entry| {
                let session = json!({
                    "sessionId": entry.session.id,
                    "subject": if entry.paired { "one-time-token" } else { "desktop" },
                    "scopes": SCOPES,
                    "permissions": PERMISSIONS,
                    "method": "browser-session-cookie",
                    "client": entry.client,
                    "issuedAt": iso(entry.issued_at),
                    "expiresAt": iso(entry.session.expires_at),
                    "lastConnectedAt": entry.last_connected_at.map(iso),
                    "connected": entry.sockets > 0,
                    "current": entry.session.id == current,
                });
                (entry.issued_at, session)
            })
            .collect();
        sessions.sort_by_key(|(issued_at, _)| *issued_at);
        json!({ "pairingLinks": links, "clientSessions": sessions.into_iter().map(|(_, session)| session).collect::<Vec<_>>() })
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
    if !state.auth.admits(request.uri().path(), request.headers()) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "This address or page may not use Zerux." }))).into_response();
    }
    next.run(request).await
}

pub async fn session(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Response {
    let auth = &state.auth;
    let renewed = auth.renew(&state.projects.store, &headers);
    let body = match auth.session(&headers) {
        Some(s) => json!({
            "authenticated": true,
            "auth": auth.descriptor(),
            "scopes": SCOPES,
            "permissions": PERMISSIONS,
            "sessionMethod": "browser-session-cookie",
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
    let enter = async {
        let pairing = auth.claim(&body.credential.trim().to_ascii_uppercase(), &headers)?;
        if auth.came_by(Route::OwnServer, &headers) {
            auth.approved(&pairing, body.verification_code, &headers).await?;
        }
        auth.admit(&state.projects.store, &pairing, &headers)
    };
    let (secret, expires_at) = match enter.await {
        Ok(session) => session,
        Err(refusal) => return refusal.into_response(),
    };
    let body = json!({
        "authenticated": true,
        "scopes": SCOPES,
        "permissions": PERMISSIONS,
        "sessionMethod": "browser-session-cookie",
        "expiresAt": iso(expires_at),
    });
    ([(SET_COOKIE, state.auth.cookie(&secret, &headers))], Json(body)).into_response()
}

pub async fn create_pairing(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(input): Json<Value>) -> Response {
    if state.auth.session(&headers).is_none() {
        return Refusal::NoSession.into_response();
    }
    // Every session may do everything, so a code for less cannot be given.
    if ["scopes", "access", "purpose", "bindToSessionKey"].iter().any(|key| !input[key].is_null()) {
        return Refusal::Scopes.into_response();
    }
    let label = input["label"].as_str().map(|label| label.trim().chars().take(80).collect::<String>()).filter(|label| !label.is_empty());
    let lifetime = Duration::minutes(PAIRING_MINUTES);
    let (code, id) = state.auth.pair(label.clone(), Some(lifetime));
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
    match state.auth.revoke(&state.projects.store, |id| id == input.session_id) {
        Ok(count) => Json(json!({ "revoked": count > 0 })).into_response(),
        Err(_) => Refusal::Store.into_response(),
    }
}

pub async fn revoke_others(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Response {
    let Some(current) = state.auth.session(&headers) else { return Refusal::NoSession.into_response() };
    lock(&state.auth.pairings).retain(|_, pairing| pairing.expires_at.is_none());
    match state.auth.revoke(&state.projects.store, |id| id != current.id) {
        Ok(count) => Json(json!({ "revokedCount": count })).into_response(),
        Err(_) => Refusal::Store.into_response(),
    }
}
