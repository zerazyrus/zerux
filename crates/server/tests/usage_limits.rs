//! How much of an account's plan is used: from the agent itself, a hub and a quota address.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use common::*;
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use zerux_protocol::schema::{Part, check};

/// Requests seen, and whether ChatGPT refuses the hub.
#[derive(Default)]
struct Seen {
    keys: Vec<String>,
    refuses: bool,
    redeemed: Vec<Value>,
}

async fn answer(State(seen): State<Arc<Mutex<Seen>>>, uri: Uri, headers: HeaderMap, body: String) -> Json<Value> {
    let mut seen = seen.lock().unwrap();
    seen.keys.push(headers.get("authorization").map(|key| key.to_str().unwrap().to_owned()).unwrap_or_default());
    let body: Value = serde_json::from_str(&body).unwrap_or_default();
    let said = |status: u16, body: Value| json!({ "status_code": status, "header": {}, "body": body.to_string() });
    Json(match uri.path() {
        "/quota" => json!({ "version": 1, "accounts": [
            { "id": "a", "label": "Team", "windows": [{ "id": "w", "kind": "weekly", "label": "Weekly", "usedPercent": 30 }] },
            { "id": "bad", "label": "Broken", "windows": [{ "id": "w", "kind": "weekly", "label": "Weekly", "usedPercent": 300 }] },
        ] }),
        "/hub/v0/management/auth-files" => json!({ "files": [
            { "id": "one.json", "auth_index": "1", "provider": "codex", "email": "a@b.c", "id_token": { "chatgpt_account_id": "ws" } },
            { "id": "two.json", "auth_index": "2", "provider": "claude", "email": "d@e.f" },
            { "id": "off.json", "auth_index": "3", "provider": "claude", "disabled": true },
            { "id": "other.json", "auth_index": "4", "provider": "qwen" },
        ] }),
        "/hub/v0/management/auth-files/models" => json!({ "models": [{ "id": format!("model-of-{}", uri.query().unwrap()) }] }),
        "/hub/v0/management/api-call" => match body["url"].as_str().unwrap() {
            _ if seen.refuses && body["auth_index"] == "1" => said(500, json!({})),
            url if url.ends_with("/wham/usage") => said(200, json!({ "plan_type": "pro", "rate_limit": { "primary_window": { "used_percent": 11, "reset_at": 1_900_000_000, "limit_window_seconds": 18000 } } })),
            url if url.ends_with("/consume") => {
                seen.redeemed.push(serde_json::from_str(body["data"].as_str().unwrap()).unwrap());
                said(200, json!({ "code": "reset" }))
            }
            url if url.ends_with("/rate-limit-reset-credits") => said(200, json!({ "credits": [{ "id": "c1", "reset_type": "codex_rate_limits", "status": "available", "expires_at": "2099-01-01T00:00:00Z" }] })),
            _ => said(200, json!({ "five_hour": { "utilization": 5, "resets_at": null }, "limits": [{ "kind": "weekly_scoped", "percent": 9, "resets_at": null, "scope": { "model": { "display_name": "Opus" } } }] })),
        },
        _ => json!({}),
    })
}

/// Reads the config stream until `done` holds for an event.
async fn config_event(ws: &mut Socket, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..60 {
        let reply = next_json(ws).await;
        if reply["_tag"] != "Chunk" {
            continue;
        }
        ws.send(Message::Text(json!({ "_tag": "Ack", "requestId": reply["requestId"] }).to_string().into())).await.unwrap();
        for event in reply["values"].as_array().unwrap() {
            assert_eq!(check("subscribeServerConfig", Part::Success, event), Vec::<String>::new(), "{event}");
            if done(event) {
                return event.clone();
            }
        }
    }
    panic!("the event did not come");
}

fn source<'a>(event: &'a Value, id: &str) -> &'a Value {
    event["payload"]["sources"].as_array().into_iter().flatten().find(|source| source["id"] == id).unwrap_or(&Value::Null)
}

#[tokio::test]
async fn sources_are_read_and_a_reset_is_spent() {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(answer).with_state(Arc::clone(&seen));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let mut events = connect(&_server, "").await;
    let subscribe = json!({ "_tag": "Request", "id": 1, "tag": "subscribeServerConfig", "payload": { "usageLimitSources": true, "usageLimitsCommand": true }, "headers": [] });
    events.send(Message::Text(subscribe.to_string().into())).await.unwrap();
    let add = json!({
        "hub": { "kind": "cliproxy", "url": format!("{base}/hub/management.html"), "managementKey": "k1", "enabled": true },
        "own": { "kind": "http", "label": "Own", "url": format!("{base}/quota"), "managementKey": "", "enabled": true },
        "gone": { "kind": "http", "url": "http://127.0.0.1:9/x", "managementKey": "", "enabled": true },
    });
    let saved = ok(&mut ws, 20, "server.updateSettings", json!({ "patch": { "usageLimitSources": add } })).await;
    assert!(!saved.to_string().contains("k1"));
    let event = config_event(&mut events, |event| !source(event, "hub").is_null()).await;

    let hub = source(&event, "hub");
    assert_eq!((hub["endpoint"].as_str(), &hub["unreadProviders"], &hub["error"]), (Some(format!("{base}/hub").as_str()), &json!(["qwen"]), &Value::Null));
    let accounts = hub["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!((accounts[0]["plan"].as_str(), accounts[0]["models"][0].as_str()), (Some("ChatGPT Pro 200 Subscription"), Some("model-of-name=one.json")));
    assert_eq!((&accounts[0]["usageLimits"]["windows"][0]["usedPercent"], accounts[0]["usageLimits"]["resetCredits"]["nextCreditId"].as_str()), (&json!(11.0), Some("c1")));
    assert_eq!(accounts[1]["usageLimits"]["windows"][1]["id"], "seven_day_opus");
    assert_eq!(accounts[1]["plan"], "Claude Subscription");
    let own = source(&event, "own");
    assert_eq!((own["quotaAccounts"].as_array().unwrap().len(), own["endpoint"].as_str()), (1, Some(format!("{base}/quota").as_str())));
    assert_eq!(source(&event, "gone")["error"], "Could not read the HTTP quota source.");
    // The hub's Claude account is what makes the command useful to Claude threads.
    let event = config_event(&mut events, |event| event["type"] == "providerStatuses").await;
    let claude = event["payload"]["providers"].as_array().unwrap().iter().find(|provider| provider["driver"] == "claudeAgent").unwrap();
    assert!(claude["slashCommands"].as_array().unwrap().iter().any(|command| command["name"] == "usage-limits"));

    // An account that cannot be read for once keeps its bars.
    seen.lock().unwrap().refuses = true;
    ok(&mut ws, 21, "server.refreshProviders", json!({ "limitsOnly": true })).await;
    let event = config_event(&mut events, |event| !source(event, "hub").is_null()).await;
    assert_eq!(source(&event, "hub")["accounts"][0]["usageLimits"]["windows"][0]["usedPercent"], 11.0);
    seen.lock().unwrap().refuses = false;

    let spent = ok(&mut ws, 22, "provider.consumeResetCredit", json!({ "sourceId": "hub", "accountId": "one.json", "creditId": "c1" })).await;
    assert_eq!(spent, json!({ "outcome": "reset" }));
    assert_eq!(seen.lock().unwrap().redeemed[0]["credit_id"], "c1");
    assert!(seen.lock().unwrap().keys.iter().any(|key| key == "Bearer k1"));

    // The saved key does not follow the hub to another address.
    let mut moved = saved["usageLimitSources"]["hub"].clone();
    moved["url"] = json!(format!("{base}/elsewhere"));
    seen.lock().unwrap().keys.clear();
    ok(&mut ws, 23, "server.updateSettings", json!({ "patch": { "usageLimitSources": { "hub": moved, "own": null, "gone": null } } })).await;
    let event = config_event(&mut events, |event| !source(event, "hub")["error"].is_null()).await;
    assert_eq!(source(&event, "hub")["error"], "No management key configured.");
    assert!(seen.lock().unwrap().keys.is_empty());
}

#[tokio::test]
async fn an_agent_tells_the_limits_of_its_plan() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let codex = json!({ "driver": "codex", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_codex.py") }, "environment": [{ "name": "FAKE_PLAN", "value": "1", "sensitive": false }] });
    let claude = json!({ "driver": "claudeAgent", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_claude.py") } });
    ok(&mut ws, 20, "server.updateSettings", json!({ "patch": { "providerInstances": { "codex": codex, "claudeAgent": claude } } })).await;
    let read = ok(&mut ws, 21, "server.refreshProviders", json!({ "instanceId": "codex", "usageLimitsCommand": true })).await;
    let codex = read["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "codex").unwrap();
    assert_eq!(codex["usageLimits"]["windows"][0]["usedPercent"], 100.0, "{codex}");
    let read = ok(&mut ws, 22, "server.refreshProviders", json!({ "instanceId": "claudeAgent", "limitsOnly": true, "usageLimitsCommand": true })).await;
    let claude = read["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "claudeAgent").unwrap();
    assert_eq!(claude["usageLimits"]["windows"][0]["usedPercent"], 12.0, "{claude}");
}
