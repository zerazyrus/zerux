//! Signing in to OpenRouter, which then makes a key for this computer. The key and the proof that
//! gets it never leave the server; the app only opens OpenRouter's page.

use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::cloud;
use crate::State;
use crate::providers::download;

pub const CALLBACK_PATH: &str = "/api/voice/cloud/openrouter/callback";

/// OpenRouter's codes last as long.
const LIFETIME: Duration = Duration::from_secs(600);
const MOST_PENDING: usize = 16;

struct Pending {
    state: String,
    verifier: String,
    until: Instant,
}

/// Oldest first.
#[derive(Default)]
struct Inner {
    pending: Vec<Pending>,
    /// How each sign-in ended, as long as the app may still ask.
    ended: Vec<(String, &'static str, Instant)>,
}

#[derive(Default)]
pub struct SignIns(Mutex<Inner>);

fn random(size: usize) -> String {
    let mut bytes = vec![0; size];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// OpenRouter goes back only to https, or to this computer.
pub fn is_callback(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        let own = url.scheme() == "https" || url.scheme() == "http" && url.host_str() == Some("localhost");
        own && url.path() == CALLBACK_PATH && url.username().is_empty() && url.password().is_none()
    })
}

impl SignIns {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The page to open. It goes back to `callback`, or shows a code to paste without one.
    pub fn start(&self, callback: Option<&str>, label: &str) -> Value {
        let (state, verifier, now) = (random(32), random(64), Instant::now());
        let mut inner = self.inner();
        inner.pending.retain(|entry| entry.until > now);
        inner.ended.retain(|(_, _, until)| *until > now);
        if inner.pending.len() >= MOST_PENDING {
            inner.pending.remove(0);
        }
        let mut url = url::Url::parse("https://openrouter.ai/auth").expect("a fixed address");
        url.query_pairs_mut()
            .extend_pairs(callback.map(|callback| ("callback_url", callback)))
            .append_pair("code_challenge", &URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)))
            .append_pair("code_challenge_method", "S256")
            .append_pair("key_label", label)
            .append_pair("state", &state);
        inner.pending.push(Pending { state: state.clone(), verifier, until: now + LIFETIME });
        json!({ "authorizationUrl": url.as_str(), "state": state })
    }

    pub fn status(&self, state: &str) -> &'static str {
        let (inner, now) = (self.inner(), Instant::now());
        if inner.pending.iter().any(|entry| entry.state == state && entry.until > now) {
            return "pending";
        }
        inner.ended.iter().rev().find(|(ended, _, until)| ended == state && *until > now).map_or("expired", |(_, how, _)| how)
    }
}

/// Trades the code OpenRouter gave for a key, and saves it. Fails with why, as the app names it.
pub async fn finish(app: &State, state: &str, code: &str) -> Result<(), &'static str> {
    let started = {
        let mut inner = app.sign_ins.inner();
        let found = inner.pending.iter().position(|entry| entry.state == state);
        found.map(|index| inner.pending.remove(index))
    };
    // One that was never started, or used before, must not change how the real one ended.
    let started = started.ok_or("expired")?;
    let outcome = if started.until > Instant::now() { exchange(app, &started.verifier, code).await } else { Err("expired") };
    app.sign_ins.inner().ended.push((started.state, outcome.err().unwrap_or("signed-in"), Instant::now() + LIFETIME));
    outcome
}

async fn exchange(app: &State, verifier: &str, code: &str) -> Result<(), &'static str> {
    let unavailable = "unavailable";
    let client = cloud::client(Duration::from_secs(30)).map_err(|_| unavailable)?;
    let body = json!({ "code": code, "code_verifier": verifier, "code_challenge_method": "S256" });
    let response = client.post(download::address(app, "https://openrouter.ai/api/v1/auth/keys")).json(&body).send().await.map_err(|_| unavailable)?;
    match response.status().as_u16() {
        400 | 403 => return Err("rejected"),
        200..=299 => {}
        _ => return Err(unavailable),
    }
    let answer: Value = response.json().await.map_err(|_| unavailable)?;
    let key = answer["key"].as_str().filter(|key| !key.is_empty()).ok_or(unavailable)?;
    cloud::set_key(app, "openrouter", json!(key)).map_err(|_| unavailable)
}

pub fn message(reason: &str) -> &'static str {
    match reason {
        "expired" => "This OpenRouter sign-in expired. Sign in again.",
        "rejected" => "OpenRouter didn’t accept this sign-in. Sign in again.",
        _ => "Couldn’t reach OpenRouter. Try again.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_app_is_gone_back_to() {
        assert!(is_callback("https://zerux.example.com/api/voice/cloud/openrouter/callback"));
        assert!(is_callback("http://localhost:4000/api/voice/cloud/openrouter/callback"));
        for bad in ["http://example.com/api/voice/cloud/openrouter/callback", "https://example.com/other", "https://a@example.com/api/voice/cloud/openrouter/callback", "x"] {
            assert!(!is_callback(bad), "{bad}");
        }
    }

    #[test]
    fn only_so_many_sign_ins_wait() {
        let sign_ins = SignIns::default();
        let first = sign_ins.start(None, "Zerux")["state"].as_str().unwrap().to_owned();
        assert_eq!(sign_ins.status(&first), "pending");
        for _ in 0..MOST_PENDING {
            sign_ins.start(None, "Zerux");
        }
        assert_eq!(sign_ins.status(&first), "expired");
    }
}
