//! The in-app browser's tabs: which tabs each thread has and where they are. The pages themselves
//! live in the desktop shell, which reports their state back here. Tabs last as long as the server.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use url::Url;
use zerux_protocol::Exit;

use crate::rpc::Reply;
use crate::threads::now;

const EVENT_BACKLOG: usize = 1024;

struct Tabs {
    /// Snapshots by thread and tab id.
    open: BTreeMap<(String, String), Value>,
    revision: u64,
    next_tab: u64,
}

pub struct Previews {
    /// Tells clients that revisions started over.
    epoch: String,
    tabs: Mutex<Tabs>,
    events: broadcast::Sender<Value>,
}

/// Why `raw` is not an address a tab can open.
fn url_error(raw: &str, reason: &str, protocol: Option<&str>) -> Value {
    let mut error = json!({ "_tag": "PreviewInvalidUrlError", "inputLength": raw.encode_utf16().count(), "reason": reason, "cause": reason });
    if let Some(protocol) = protocol {
        error["protocol"] = json!(protocol);
    }
    error
}

fn is_loopback(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"].contains(&host.as_str())
}

/// The address with a scheme: `http` for this computer, `https` elsewhere.
pub fn normalize_url(raw: &str) -> Result<String, Value> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(url_error(raw, "empty", None));
    }
    let lower = text.to_ascii_lowercase();
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let bare_host = host.rsplit_once(':').filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let scheme = lower.split_once(':').map(|(scheme, _)| scheme).filter(|s| {
        s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let candidate = match scheme {
        Some("http" | "https") if bare_host.is_none() || lower.contains("//") => text.to_owned(),
        Some(scheme) if lower[scheme.len()..].starts_with("://") => return Err(url_error(raw, "unsupported-protocol", Some(&format!("{scheme}:")))),
        Some(scheme) if bare_host.is_none() || matches!(scheme, "about" | "blob" | "chrome" | "data" | "file" | "ftp" | "javascript" | "mailto" | "sms" | "ssh" | "tel" | "view-source" | "ws" | "wss") => {
            return Err(url_error(raw, "unsupported-protocol", Some(&format!("{scheme}:"))));
        }
        _ => format!("{}://{text}", if is_loopback(bare_host.map_or(host, |(host, _)| host)) { "http" } else { "https" }),
    };
    let mut url = Url::parse(&candidate).map_err(|_| url_error(raw, "parse", None))?;
    // Every interface is not an address a page can load from.
    if matches!(url.host_str(), Some("0.0.0.0" | "[::]")) {
        let _ = url.set_host(Some("localhost"));
    }
    Ok(url.into())
}

fn lookup_error(thread_id: &str, tab_id: &str) -> Exit {
    Exit::fail(json!({ "_tag": "PreviewSessionLookupError", "threadId": thread_id, "tabId": tab_id }))
}

impl Previews {
    pub fn new() -> Previews {
        Previews {
            epoch: uuid::Uuid::new_v4().to_string(),
            tabs: Mutex::new(Tabs { open: BTreeMap::new(), revision: 0, next_tab: 0 }),
            events: broadcast::channel(EVENT_BACKLOG).0,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Tabs> {
        self.tabs.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Sent under the lock, so events arrive in revision order.
    fn publish(&self, tabs: &mut Tabs, kind: &str, thread_id: &str, tab_id: &str, fields: Value) {
        tabs.revision += 1;
        let mut event = json!({
            "type": kind, "threadId": thread_id, "tabId": tab_id, "createdAt": now(),
            "serverEpoch": self.epoch, "revision": tabs.revision,
        });
        if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), fields) {
            event.extend(fields);
        }
        let _ = self.events.send(event);
    }

    pub fn command(&self, tag: &str, payload: &Value) -> Exit {
        let thread_id = payload["threadId"].as_str().unwrap_or_default();
        match tag {
            "preview.open" => self.open(thread_id, payload),
            "preview.list" => {
                let tabs = self.lock();
                let mut sessions: Vec<&Value> = tabs.open.iter().filter(|((thread, _), _)| thread == thread_id).map(|(_, tab)| tab).collect();
                sessions.sort_by_key(|tab| tab["updatedAt"].as_str());
                Exit::Success { value: json!({ "sessions": sessions, "serverEpoch": self.epoch, "revision": tabs.revision }) }
            }
            "preview.close" => {
                let only = payload["tabId"].as_str();
                let mut tabs = self.lock();
                let closing: Vec<_> = tabs.open.keys().filter(|(thread, tab)| thread == thread_id && only.is_none_or(|id| id == tab)).cloned().collect();
                for key in closing {
                    tabs.open.remove(&key);
                    self.publish(&mut tabs, "closed", &key.0, &key.1, json!({}));
                }
                Exit::Success { value: Value::Null }
            }
            _ => self.change(tag, thread_id, payload),
        }
    }

    /// What tells this run's tabs from an earlier one's.
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    /// Asks the UI to show an open tab.
    pub fn reveal(&self, thread_id: &str, tab_id: &str) {
        let mut tabs = self.lock();
        let Some(tab) = tabs.open.get_mut(&(thread_id.to_owned(), tab_id.to_owned())) else { return };
        tab["reveal"] = json!(true);
        tab["revealRequest"] = json!({ "id": uuid::Uuid::new_v4().to_string(), "force": false });
        let tab = tab.clone();
        self.publish(&mut tabs, "resized", thread_id, tab_id, json!({ "snapshot": tab }));
    }

    fn open(&self, thread_id: &str, payload: &Value) -> Exit {
        let nav = match payload["url"].as_str().map(normalize_url) {
            Some(Ok(url)) => json!({ "_tag": "Loading", "url": url, "title": "" }),
            Some(Err(error)) => return Exit::fail(error),
            None => json!({ "_tag": "Idle" }),
        };
        let mut tabs = self.lock();
        tabs.next_tab += 1;
        // The epoch keeps a tab a client remembers from an earlier run from becoming this one.
        let tab_id = format!("tab_{}_{}", tabs.next_tab, self.epoch);
        let mut tab = json!({
            "threadId": thread_id, "tabId": tab_id, "navStatus": nav, "canGoBack": false, "canGoForward": false,
            "viewport": { "_tag": "fill" }, "updatedAt": now(),
        });
        for key in ["viewport", "profileId", "colorScheme", "zoomFactor", "reveal", "revealRequest"] {
            if let Some(value) = payload.get(key) {
                tab[key] = value.clone();
            }
        }
        tabs.open.insert((thread_id.to_owned(), tab_id.clone()), tab.clone());
        self.publish(&mut tabs, "opened", thread_id, &tab_id, json!({ "snapshot": tab }));
        Exit::Success { value: tab }
    }

    /// `preview.reportStatus`, `preview.resize` and `preview.adjust`: one tab's own fields.
    fn change(&self, tag: &str, thread_id: &str, payload: &Value) -> Exit {
        let tab_id = payload["tabId"].as_str().unwrap_or_default();
        let key = (thread_id.to_owned(), tab_id.to_owned());
        let mut tabs = self.lock();
        let Some(tab) = tabs.open.get_mut(&key) else { return lookup_error(thread_id, tab_id) };
        for key in ["navStatus", "canGoBack", "canGoForward", "viewport", "colorScheme", "zoomFactor"] {
            if let Some(value) = payload.get(key) {
                tab[key] = value.clone();
            }
        }
        tab["updatedAt"] = json!(now());
        let tab = tab.clone();
        if tag != "preview.reportStatus" {
            let mut fields = json!({ "snapshot": tab });
            let request: serde_json::Map<String, Value> =
                ["hardReload", "clear"].iter().filter_map(|key| Some(((*key).to_owned(), payload.get(*key).filter(|v| **v != json!(false))?.clone()))).collect();
            if !request.is_empty() {
                fields["request"] = Value::Object(request);
            }
            self.publish(&mut tabs, "resized", thread_id, tab_id, fields);
            return Exit::Success { value: tab };
        }
        let nav = &tab["navStatus"];
        if nav["_tag"] == "LoadFailed" {
            let fields = json!({
                "url": nav["url"], "title": nav["title"], "code": nav["code"], "description": nav["description"],
                "canGoBack": tab["canGoBack"], "canGoForward": tab["canGoForward"],
            });
            self.publish(&mut tabs, "failed", thread_id, tab_id, fields);
        } else {
            self.publish(&mut tabs, "navigated", thread_id, tab_id, json!({ "snapshot": tab }));
        }
        Exit::Success { value: Value::Null }
    }

    /// `subscribePreviewEvents`. A client that fell behind reconnects and lists the tabs again.
    pub async fn subscribe(&self, reply: &Reply) -> Exit {
        let mut events = self.events.subscribe();
        loop {
            match events.recv().await {
                Ok(event) => reply.chunk(vec![event]).await,
                Err(broadcast::error::RecvError::Lagged(_)) => return Exit::die("Fell behind the browser's events"),
                Err(broadcast::error::RecvError::Closed) => return Exit::Success { value: Value::Null },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_get_a_scheme() {
        let ok = |raw: &str| normalize_url(raw).unwrap();
        assert_eq!(ok(" localhost:5173 "), "http://localhost:5173/");
        assert_eq!(ok("0.0.0.0:80/a"), "http://localhost/a");
        assert_eq!(ok("[::1]:3000"), "http://[::1]:3000/");
        assert_eq!(ok("example.com/a?b=http://x"), "https://example.com/a?b=http://x");
        assert_eq!(ok("devbox:8080"), "https://devbox:8080/");
        assert_eq!(ok("HTTP://Example.com"), "http://example.com/");
        let reason = |raw: &str| normalize_url(raw).unwrap_err()["reason"].clone();
        assert_eq!(reason("  "), "empty");
        assert_eq!(reason("file:///etc/hosts"), "unsupported-protocol");
        assert_eq!(reason("javascript:alert(1)"), "unsupported-protocol");
        assert_eq!(reason("https://"), "parse");
    }
}
