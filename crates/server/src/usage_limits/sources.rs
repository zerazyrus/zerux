//! Accounts whose limits are read from an address the user gave (settings `usageLimitSources`): a
//! hub, or any address that answers the hub quota format.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use url::Url;

use super::hub::{Hub, bare_path};
use crate::secrets::REDACTED;
use crate::threads::now;
use crate::{State, secret_requests};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 1024 * 1024;
/// A hub asks for every account, so checks nobody asked for read it less often.
const HUB_EVERY: i64 = 5 * 60;

pub struct Sources {
    /// What the sources last said, for the UI.
    pub current: watch::Sender<Arc<Vec<Value>>>,
    /// One reading at a time, so a slow old one cannot undo a newer.
    turn: tokio::sync::Mutex<()>,
    /// The settings last read with.
    read_with: Mutex<Value>,
}

impl Default for Sources {
    fn default() -> Sources {
        Sources { current: watch::channel(Arc::default()).0, turn: tokio::sync::Mutex::default(), read_with: Mutex::new(json!([{}, [], null])) }
    }
}

fn error(detail: impl Into<String>) -> Value {
    json!({ "_tag": "UsageLimitSourceError", "detail": detail.into() })
}

fn http() -> Result<reqwest::Client, String> {
    // A redirect could carry the key to another site.
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(|error| error.to_string())
}

/// The key of the source, None when a password manager holds it and does not hand it out.
async fn key(state: &State, id: &str, config: &Value) -> Option<String> {
    match &config["managementKey"] {
        reference @ Value::Object(_) => secret_requests::read_reference(state, reference).await,
        Value::String(key) if key == REDACTED => state.settings.source_key(id),
        key => Some(key.as_str().unwrap_or_default().to_owned()),
    }
}

fn no_key(config: &Value) -> &'static str {
    if config["managementKey"].is_object() { "Could not read the management key from its secret provider." } else { "No management key configured." }
}

/// The accounts of an answer in the hub quota format; one it cannot show is left out.
fn quota_accounts(answer: &Value) -> Option<Vec<Value>> {
    fn told(value: &Value, key: &str) -> Option<String> {
        value[key].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
    }
    let window = |window: &Value| {
        let used = window["usedPercent"].as_f64().filter(|used| (0.0..=100.0).contains(used))?;
        let kind = window["kind"].as_str().filter(|kind| matches!(*kind, "session" | "weekly" | "monthly" | "other"))?;
        Some(super::window(&told(window, "id")?, kind, &told(window, "label")?, used, super::iso_of(&window["resetsAt"]), None))
    };
    let account = |account: &Value| {
        let mut read = json!({ "id": told(account, "id")?, "label": told(account, "label")?, "windows": account["windows"].as_array()?.iter().map(window).collect::<Option<Vec<_>>>()? });
        if let Some(instance) = told(account, "providerInstanceId") {
            read["providerInstanceId"] = json!(instance);
        }
        Some(read)
    };
    (answer["version"] == 1).then(|| answer["accounts"].as_array())?.map(|accounts| accounts.iter().filter_map(account).collect())
}

async fn read_quota(url: Url, key: &str) -> Option<Vec<Value>> {
    let mut request = http().ok()?.get(url).timeout(TIMEOUT).header("accept", "application/json");
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.ok().filter(|response| response.status().is_success())?;
    let mut body = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        body.extend_from_slice(&chunk.ok()?);
        if body.len() > MAX_ANSWER {
            return None;
        }
    }
    quota_accounts(&serde_json::from_slice(&body).ok()?)
}

async fn read(state: &State, id: &str, config: &Value) -> Value {
    let address = config["url"].as_str().unwrap_or_default().trim();
    let url = Url::parse(address).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
    let host = url.as_ref().and_then(|url| Some(url.port().map_or(url.host_str()?.to_owned(), |port| format!("{}:{port}", url.host_str().unwrap_or_default()))));
    let label = config["label"].as_str().filter(|label| !label.is_empty()).map(str::to_owned).or(host);
    let mut read = json!({ "id": id, "kind": config["kind"], "label": label.as_deref().unwrap_or(id), "checkedAt": now(), "accounts": [] });
    let key = key(state, id, config).await;
    let problem = if config["kind"] == "http" {
        let Some(url) = url.filter(|url| url.username().is_empty() && url.password().is_none()) else {
            read["error"] = json!("Invalid HTTP quota source URL.");
            return read;
        };
        // A key or a query may say whose accounts these are, and the UI must not learn either.
        if url.query().is_none() && config["managementKey"].as_str().is_none_or(str::is_empty) && !config["managementKey"].is_object() {
            read["endpoint"] = json!(format!("{}{}", url.origin().ascii_serialization(), url.path()));
        }
        match key {
            None => Some("Could not resolve the quota source token.".to_owned()),
            Some(key) => match read_quota(url, &key).await {
                Some(accounts) => {
                    read["quotaAccounts"] = json!(accounts);
                    None
                }
                None => Some("Could not read the HTTP quota source.".to_owned()),
            },
        }
    } else {
        if let Some(url) = &url {
            let origin = url.origin().ascii_serialization();
            read["endpoint"] = json!(format!("{origin}{}", bare_path(url.path())));
            read["origin"] = json!(origin);
        }
        match open(address, key, config) {
            Err(problem) => Some(problem),
            Ok(hub) => match hub.accounts().await {
                Err(problem) => Some(problem),
                Ok((accounts, unread)) => {
                    read["accounts"] = json!(accounts);
                    if !unread.is_empty() {
                        read["unreadProviders"] = json!(unread);
                    }
                    None
                }
            },
        }
    };
    if let Some(problem) = problem {
        read["error"] = json!(problem);
    }
    read
}

fn open(address: &str, key: Option<String>, config: &Value) -> Result<Hub, String> {
    let key = key.filter(|key| !key.is_empty()).ok_or_else(|| no_key(config))?;
    Hub::new(address, key, http()?)
}

/// An account whose reading failed keeps its last good one, if it is surely the same account.
fn keep_last_good(before: &[Value], source: &mut Value) {
    let Some(last) = before.iter().find(|last| last["id"] == source["id"] && last["endpoint"] == source["endpoint"]) else { return };
    for account in source["accounts"].as_array_mut().into_iter().flatten() {
        if account["usageLimits"]["unavailable"]["reason"] != "probeFailed" || (account["email"].is_null() && account["workspaceId"].is_null()) {
            continue;
        }
        let same = |last: &&Value| ["id", "driver", "email", "workspaceId"].iter().all(|key| last[*key] == account[*key]) && last["usageLimits"]["unavailable"].is_null();
        if let Some(last) = last["accounts"].as_array().into_iter().flatten().find(same) {
            let models = account.get("models").cloned();
            *account = last.clone();
            match (models, account.as_object_mut()) {
                (Some(models), Some(account)) => account.insert("models".into(), models),
                (None, Some(account)) => account.remove("models"),
                _ => None,
            };
        }
    }
}

/// What decides what is read. A key typed over another leaves the same mark in the settings,
/// so the saved keys count too.
fn watched(state: &State) -> Value {
    let settings = state.settings.full();
    let sources = settings.get("usageLimitSources").cloned().unwrap_or(json!({}));
    let referenced = sources.as_object().into_iter().flatten().any(|(_, config)| config["managementKey"].is_object());
    let keys: Vec<Option<String>> = sources.as_object().into_iter().flatten().map(|(id, _)| state.settings.source_key(id)).collect();
    json!([sources, keys, if referenced { settings.get("secretProviders") } else { None }])
}

impl Sources {
    /// Whether the settings of the sources differ from those last read with.
    pub fn outdated(&self, state: &State) -> bool {
        *self.read_with.lock().unwrap_or_else(|p| p.into_inner()) != watched(state)
    }

    /// Reads all sources again; by itself (`asked` false) a hub only now and then.
    pub async fn refresh(&self, state: &State, asked: bool) {
        let _turn = self.turn.lock().await;
        *self.read_with.lock().unwrap_or_else(|p| p.into_inner()) = watched(state);
        let before = Arc::clone(&self.current.borrow());
        let sources: Map<String, Value> = state.settings.full().get("usageLimitSources").and_then(Value::as_object).cloned().unwrap_or_default();
        let recent = |id: &str| {
            let last = before.iter().find(|last| last["id"] == id)?;
            let age = chrono::Utc::now().timestamp() - chrono::DateTime::parse_from_rfc3339(last["checkedAt"].as_str()?).ok()?.timestamp();
            (age < HUB_EVERY).then(|| last.clone())
        };
        let reads = sources.iter().filter(|(_, config)| config["enabled"] != false).map(async |(id, config)| {
            if let Some(last) = (!asked && config["kind"] != "http").then(|| recent(id)).flatten() {
                return last;
            }
            let mut source = read(state, id, config).await;
            keep_last_good(&before, &mut source);
            source
        });
        let next = futures_util::future::join_all(reads).await;
        self.current.send_if_modified(|current| {
            let changed = **current != next;
            *current = Arc::new(next);
            changed
        });
    }

    /// `provider.consumeResetCredit` for an account of a hub.
    pub async fn consume(&self, state: &State, payload: &Value) -> Result<Value, Value> {
        let _turn = self.turn.lock().await;
        let id = payload["sourceId"].as_str().unwrap_or_default();
        let config = state.settings.full().get("usageLimitSources").map(|sources| sources[id].clone()).unwrap_or_default();
        if config["kind"] != "cliproxy" || config["enabled"] == false {
            return Err(error("The usage limit source is missing or disabled."));
        }
        let hub = open(config["url"].as_str().unwrap_or_default().trim(), key(state, id, &config).await, &config).map_err(error)?;
        let text = |key: &str| payload[key].as_str().unwrap_or_default();
        let result = hub.consume(text("accountId"), text("creditId")).await.map_err(error)?;
        // The bars of before the reset would be wrong now, so nothing old is kept.
        let read = read(state, id, &config).await;
        self.current.send_modify(|current| {
            *current = Arc::new(current.iter().map(|source| if source["id"] == id { read.clone() } else { source.clone() }).collect());
        });
        Ok(result)
    }
}
