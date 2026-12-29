//! A scripted PMS server for the parity fixtures: serves the CloudGO app login, CloudWORK, OpenAPI
//! and the web UI session from `scenario.json`, and logs every request it gets, one segment per
//! test case (`GET /__case/<n>` starts a segment, `GET /__log` returns them all).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

pub struct Mock {
    base: String,
    scenario: Value,
    log: Mutex<Vec<Vec<Value>>>,
}

/// Binds `127.0.0.1:<port>` (0 = any free port) and returns the base URL.
pub async fn start(scenario: Value, port: u16) -> (String, Arc<Mock>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = Arc::new(Mock { base: base.clone(), scenario, log: Mutex::new(vec![Vec::new()]) });
    let app = Router::new().fallback(handle).with_state(mock.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, mock)
}

impl Mock {
    pub fn begin_case(&self) {
        self.log.lock().unwrap().push(Vec::new());
    }

    /// Request segments, the first one being whatever came before the first case.
    pub fn segments(&self) -> Vec<Vec<Value>> {
        self.log.lock().unwrap().clone()
    }
}

/// Sorts object keys all the way down so logs compare and sort independently of key order.
pub fn canonical(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map.into_iter().map(|(k, v)| (k, canonical(v))).collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other,
    }
}

fn pairs(text: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(text.as_bytes()).into_owned().collect()
}

/// Form and query values that hold JSON are logged parsed, so their key order does not matter.
fn pair_map(pairs: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        let parsed = match serde_json::from_str::<Value>(value) {
            Ok(v @ (Value::Object(_) | Value::Array(_))) => v,
            _ => Value::String(value.clone()),
        };
        map.insert(key.clone(), parsed);
    }
    Value::Object(map)
}

const LOGGED_HEADERS: [&str; 7] = [
    "token",
    "x-api-version",
    "access-token",
    "content-type",
    "cookie",
    "referer",
    "x-requested-with",
];

fn json_response(status: StatusCode, body: &Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

/// A scripted payload; `{{BASE}}` in it becomes the server's own URL.
fn scripted(mock: &Mock, body: &Value) -> Response {
    let text = body.to_string().replace("{{BASE}}", &mock.base);
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/json")], text).into_response()
}

fn rules<'a>(mock: &'a Mock, api: &str) -> impl Iterator<Item = &'a Value> {
    let api = api.to_string();
    mock.scenario["rules"].as_array().unwrap().iter().filter(move |rule| rule["api"] == api.as_str())
}

fn wants(rule: &Value, key: &str, actual: Option<&str>) -> bool {
    match rule[key].as_str() {
        Some(expected) => actual == Some(expected),
        None => true,
    }
}

/// The body carries `id` as a JSON string or number value.
fn mentions(raw: &str, id: &str) -> bool {
    raw.contains(&format!("\"{id}\""))
        || raw.match_indices(&format!(":{id}")).any(|(at, m)| {
            !raw[at + m.len()..].starts_with(|c: char| c.is_ascii_digit())
        })
}

fn contains(rule: &Value, haystack: &str) -> bool {
    rule["contains"].as_str().is_none_or(|needle| haystack.contains(needle))
}

async fn handle(
    State(mock): State<Arc<Mock>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    if let Some(_n) = path.strip_prefix("/__case/") {
        mock.begin_case();
        return "ok".into_response();
    }
    if path == "/__reset" {
        *mock.log.lock().unwrap() = vec![Vec::new()];
        return "ok".into_response();
    }
    if path == "/__log" {
        return json_response(StatusCode::OK, &json!(mock.segments()));
    }
    let query = pairs(uri.query().unwrap_or(""));
    let raw = String::from_utf8_lossy(&body).to_string();
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let form = if content_type.starts_with("application/x-www-form-urlencoded") { pairs(&raw) } else { Vec::new() };
    let body_json: Option<Value> = serde_json::from_str(&raw).ok();
    let logged_body = if !form.is_empty() {
        pair_map(&form)
    } else if let Some(v) = &body_json {
        v.clone()
    } else if raw.is_empty() {
        Value::Null
    } else {
        Value::String(raw.clone())
    };
    let mut logged_headers = Map::new();
    for name in LOGGED_HEADERS {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
            logged_headers.insert(name.into(), json!(value));
        }
    }
    let entry = canonical(json!({
        "method": method.as_str(),
        "path": path,
        "query": pair_map(&query),
        "headers": logged_headers,
        "body": logged_body,
    }));
    mock.log.lock().unwrap().last_mut().unwrap().push(entry);

    let q = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let b = |key: &str| body_json.as_ref().and_then(|v| v.get(key)).and_then(Value::as_str).map(str::to_string);
    match path.as_str() {
        "/api/CloudGoAppApi.php" => json_response(StatusCode::OK, &mock.scenario["login"]),
        "/api/CloudWorkApi.php" => {
            let action = b("RequestAction");
            let rule = rules(&mock, "cloudwork").find(|rule| {
                wants(rule, "action", action.as_deref())
                    && rule["id"].as_str().is_none_or(|id| mentions(&raw, id))
                    && contains(rule, &raw)
            });
            match rule {
                Some(rule) => scripted(&mock, &rule["response"]),
                None => json_response(StatusCode::NOT_FOUND, &json!({"status": 0, "message": "no rule"})),
            }
        }
        "/api/OpenAPI/Endpoint.php" => {
            let action = q("action");
            if action == Some("auth") {
                return json_response(
                    StatusCode::OK,
                    &json!({"success": 1, "access_token": "oa-token", "expire_time": 4_102_444_800_u64}),
                );
            }
            let module = q("module").map(str::to_string).or_else(|| b("module"));
            let record = q("record").map(str::to_string).or_else(|| b("record")).or_else(|| b("id"));
            let haystack = format!(
                "{} {raw}",
                query.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(" ")
            );
            let rule = rules(&mock, "openapi").find(|rule| {
                wants(rule, "action", action)
                    && wants(rule, "module", module.as_deref())
                    && wants(rule, "record", record.as_deref())
                    && contains(rule, &haystack)
            });
            match rule {
                Some(rule) => scripted(&mock, &rule["response"]),
                None => json_response(StatusCode::NOT_FOUND, &json!({"success": 0, "message": "no rule"})),
            }
        }
        "/index.php" => web(&mock, &method, &query, &form),
        _ => json_response(StatusCode::NOT_FOUND, &json!({"success": 0, "message": "no route"})),
    }
}

fn web(mock: &Mock, method: &Method, query: &[(String, String)], form: &[(String, String)]) -> Response {
    let q = |key: &str| query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let f = |key: &str| form.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    if method == Method::GET {
        return match (q("module"), q("view")) {
            (Some("Users"), Some("Login")) => (
                [(header::SET_COOKIE, "PHPSESSID=pre; path=/")],
                "<form><input type=\"hidden\" name=\"__vtrftk\" value=\"sid:login,1\"><input name=\"username\"></form>",
            )
                .into_response(),
            (Some("HelpDesk"), Some("List")) => {
                "<html><script>var csrfMagicToken = \"csrf-1\";</script></html>".into_response()
            }
            _ => (StatusCode::NOT_FOUND, "no page").into_response(),
        };
    }
    if f("module") == Some("Users") && f("action") == Some("Login") {
        return (
            StatusCode::FOUND,
            [
                (header::LOCATION, "index.php?module=Home&view=DashBoard"),
                (header::SET_COOKIE, "PHPSESSID=sess1; path=/; HttpOnly"),
            ],
        )
            .into_response();
    }
    let haystack = form.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(" ");
    let rule = rules(mock, "web").find(|rule| {
        wants(rule, "action", f("action")) && wants(rule, "mode", f("mode")) && contains(rule, &haystack)
    });
    match rule {
        Some(rule) => scripted(mock, &json!({"success": true, "result": rule["response"]})),
        None => json_response(StatusCode::OK, &json!({"success": false, "error": {"message": "no rule"}})),
    }
}
