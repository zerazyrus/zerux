//! Loopback browser auth: a one-time pairing token, traded for a session cookie.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State as Extract;
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::State;

const SESSION_DAYS: i64 = 30;

/// What a session may do. Zerux has one local user, so every session gets all of it.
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

#[derive(Clone)]
pub struct Session {
    pub id: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

pub struct Auth {
    cookie_name: String,
    pairing_tokens: Mutex<HashSet<String>>,
    sessions: Mutex<HashMap<String, Session>>,
}

fn random_text(len: usize, alphabet: &[u8]) -> String {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| alphabet[*b as usize % alphabet.len()] as char).collect()
}

pub fn iso(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Auth {
    pub fn new(port: u16) -> Self {
        Auth {
            cookie_name: format!("zerux_session_{port}"),
            pairing_tokens: Mutex::default(),
            sessions: Mutex::default(),
        }
    }

    /// A token that signs one browser in, once.
    pub fn mint_pairing_token(&self) -> String {
        let token = random_text(12, b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789");
        self.pairing_tokens.lock().unwrap().insert(token.clone());
        token
    }

    fn redeem(&self, token: &str) -> Option<(String, Session)> {
        if !self.pairing_tokens.lock().unwrap().remove(token) {
            return None;
        }
        let now = Utc::now();
        let session = Session {
            id: uuid::Uuid::new_v4().to_string(),
            issued_at: now,
            expires_at: now + Duration::days(SESSION_DAYS),
        };
        let secret = random_text(43, b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_");
        self.sessions.lock().unwrap().insert(secret.clone(), session.clone());
        Some((secret, session))
    }

    /// The live session named by the request's cookie.
    pub fn session(&self, headers: &HeaderMap) -> Option<Session> {
        let prefix = format!("{}=", self.cookie_name);
        let secret = headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .find_map(|pair| pair.trim().strip_prefix(prefix.as_str()))?;
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(secret) {
            Some(s) if s.expires_at > Utc::now() => Some(s.clone()),
            Some(_) => {
                sessions.remove(secret);
                None
            }
            None => None,
        }
    }

    pub fn descriptor(&self) -> Value {
        json!({
            "policy": "loopback-browser",
            "bootstrapMethods": ["one-time-token"],
            "sessionMethods": ["browser-session-cookie"],
            "sessionCookieName": self.cookie_name,
            "serverUpdateScope": "environment:maintain",
        })
    }
}

pub async fn session(Extract(state): Extract<Arc<State>>, headers: HeaderMap) -> Json<Value> {
    let auth = &state.auth;
    Json(match auth.session(&headers) {
        Some(s) => json!({
            "authenticated": true,
            "auth": auth.descriptor(),
            "scopes": SCOPES,
            "permissions": PERMISSIONS,
            "sessionMethod": "browser-session-cookie",
            "expiresAt": iso(s.expires_at),
        }),
        None => json!({ "authenticated": false, "auth": auth.descriptor() }),
    })
}

#[derive(Deserialize)]
pub struct Credential {
    credential: String,
}

pub async fn browser_session(Extract(state): Extract<Arc<State>>, Json(body): Json<Credential>) -> Response {
    let Some((secret, session)) = state.auth.redeem(body.credential.trim()) else {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "The pairing token is invalid or was already used." })))
            .into_response();
    };
    let cookie = format!(
        "{}={secret}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax",
        state.auth.cookie_name,
        SESSION_DAYS * 86_400
    );
    let body = json!({
        "authenticated": true,
        "scopes": SCOPES,
        "permissions": PERMISSIONS,
        "sessionMethod": "browser-session-cookie",
        "expiresAt": iso(session.expires_at),
    });
    ([(SET_COOKIE, cookie)], Json(body)).into_response()
}
