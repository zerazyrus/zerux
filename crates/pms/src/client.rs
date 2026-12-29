//! PMS over its two APIs and the web UI session (`pms-client.ts`, `pms-web-session.ts`).

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{Map, Value, json};

use crate::account::Account;
use crate::js::{self, Record};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default)]
pub struct User {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
struct ClientState {
    cloud_work_token: Option<String>,
    open_api_token: Option<(String, f64)>,
    user: Option<User>,
    manager_ids: Vec<String>,
}

/// An ordered set of string fields (`Record<string,string>` with JS spread semantics).
pub type Form = Vec<(String, String)>;

pub fn form_set(form: &mut Form, key: &str, value: String) {
    match form.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value,
        None => form.push((key.to_string(), value)),
    }
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

/// The message Node's fetch throws for a failed or timed-out request.
fn fetch_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "The operation was aborted due to timeout".into()
    } else {
        "fetch failed".into()
    }
}

fn encode_query(pairs: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

struct Reply {
    status: u16,
    ok: bool,
    url: String,
    location: String,
    set_cookies: Vec<String>,
    body: String,
}

async fn send(request: reqwest::RequestBuilder) -> Result<Reply, String> {
    let response = request.timeout(REQUEST_TIMEOUT).send().await.map_err(fetch_error)?;
    let status = response.status();
    let headers = response.headers();
    let location = headers
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let set_cookies = headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    let url = response.url().to_string();
    let body = response.text().await.map_err(fetch_error)?;
    Ok(Reply { status: status.as_u16(), ok: status.is_success(), url, location, set_cookies, body })
}

/// `JSON.parse(text)` as a record; non-object JSON reads as an empty record.
fn read_json(reply: &Reply, what: &str) -> Result<Record, String> {
    match serde_json::from_str::<Value>(&reply.body) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Ok(Map::new()),
        Err(_) => Err(format!("{what} returned HTTP {} without JSON", reply.status)),
    }
}

/// CloudWORK wraps payloads as `{status, data}`; the login endpoint sometimes returns them bare.
fn unwrap(payload: Record) -> Record {
    match payload.get("data") {
        Some(Value::Object(data)) => data.clone(),
        _ => payload,
    }
}

fn message_of(payload: &Record, fallback: &str) -> String {
    match payload.get("message") {
        Some(Value::String(m)) if !m.is_empty() => m.clone(),
        _ => fallback.to_string(),
    }
}

/// Talks to PMS through CloudWORK (`/api/CloudWorkApi.php`, password login; workflow calls with
/// server-side rules) and OpenAPI (access key; picklist metadata and timesheets).
pub struct PmsClient {
    pub account: Account,
    http: reqwest::Client,
    http_manual: reqwest::Client,
    state: Mutex<ClientState>,
    pub web: WebSession,
}

impl PmsClient {
    pub fn new(account: Account) -> Self {
        let http = reqwest::Client::builder().build().expect("http client");
        let http_manual = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("http client");
        Self {
            web: WebSession::new(account.base_url.clone(), account.username.clone(), account.password.clone()),
            account,
            http,
            http_manual,
            state: Mutex::new(ClientState::default()),
        }
    }

    pub fn user(&self) -> Option<User> {
        self.state.lock().unwrap().user.clone()
    }

    /// `pms.user?.id ?? ''`.
    pub fn user_id(&self) -> String {
        self.user().map(|u| u.id).unwrap_or_default()
    }

    pub fn manager_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().manager_ids.clone()
    }

    pub async fn login(&self) -> Result<User, String> {
        let body = json!({
            "RequestAction": "Login",
            "Credentials": { "username": self.account.username, "password": self.account.password },
        });
        let reply = send(
            self.http
                .post(format!("{}/api/CloudGoAppApi.php", self.account.base_url))
                .header("Content-Type", "application/json")
                .body(body.to_string()),
        )
        .await?;
        let payload = unwrap(read_json(&reply, "PMS login")?);
        let token = match payload.get("token") {
            Some(Value::String(t)) if !t.is_empty() => t.clone(),
            _ => {
                return Err(format!(
                    "PMS login failed: {}",
                    message_of(&payload, "wrong username or password")
                ));
            }
        };
        let info = match js::present(payload.get("user_info")) {
            Some(Value::Object(map)) => map.clone(),
            _ => Map::new(),
        };
        let parts: Vec<&str> = ["first_name", "last_name"]
            .iter()
            .filter_map(|key| info.get(*key).and_then(Value::as_str).filter(|s| !s.is_empty()))
            .collect();
        let id = match js::present(info.get("id")) {
            Some(value) => js::to_js_string(Some(value)),
            None => String::new(),
        };
        let user = User {
            id: id.clone(),
            name: if parts.is_empty() { self.account.username.clone() } else { parts.join(" ") },
        };
        let mut managers: Vec<String> = Vec::new();
        for owner in js::array(info.get("report_to")) {
            let text = js::to_js_string(Some(owner));
            let manager = text.strip_prefix("Users:").unwrap_or(&text).to_string();
            if !manager.is_empty()
                && manager.bytes().all(|b| b.is_ascii_digit())
                && manager != id
                && !managers.contains(&manager)
            {
                managers.push(manager);
            }
        }
        let mut state = self.state.lock().unwrap();
        state.cloud_work_token = Some(token);
        state.user = Some(user.clone());
        state.manager_ids = managers;
        Ok(user)
    }

    /// Returns the unwrapped `data`; a rejected token logs in again once.
    pub async fn cloud_work(&self, request: Value) -> Result<Record, String> {
        self.cloud_work_inner(&request, true).await
    }

    async fn cloud_work_inner(&self, request: &Value, retry: bool) -> Result<Record, String> {
        if self.state.lock().unwrap().cloud_work_token.is_none() {
            self.login().await?;
        }
        let token = self.state.lock().unwrap().cloud_work_token.clone().unwrap_or_default();
        let action = js::to_js_string(request.get("RequestAction"));
        let reply = send(
            self.http
                .post(format!("{}/api/CloudWorkApi.php", self.account.base_url))
                .header("Content-Type", "application/json")
                .header("Token", token)
                .header("X-Api-Version", "2")
                .body(request.to_string()),
        )
        .await?;
        if reply.status == 401 && retry {
            self.state.lock().unwrap().cloud_work_token = None;
            return Box::pin(self.cloud_work_inner(request, false)).await;
        }
        let payload = read_json(&reply, &format!("PMS {action}"))?;
        if !reply.ok {
            return Err(format!(
                "PMS {action}: {}",
                message_of(&payload, &format!("HTTP {}", reply.status))
            ));
        }
        Ok(unwrap(payload))
    }

    async fn open_api_access_token(&self) -> Result<String, String> {
        if let Some((token, expires_at)) = &self.state.lock().unwrap().open_api_token
            && *expires_at > now_ms() + 60_000.0
        {
            return Ok(token.clone());
        }
        let digest = Md5::digest(self.account.access_key.as_bytes());
        let md5_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let query = encode_query(&[
            ("action".into(), "auth".into()),
            ("username".into(), self.account.username.clone()),
            ("access_key_md5".into(), md5_hex),
        ]);
        let reply = send(
            self.http.get(format!("{}/api/OpenAPI/Endpoint.php?{query}", self.account.base_url)),
        )
        .await?;
        let payload = read_json(&reply, "PMS OpenAPI auth")?;
        let token_payload =
            if payload.contains_key("access_token") { payload.clone() } else { unwrap(payload.clone()) };
        let token = match token_payload.get("access_token") {
            Some(Value::String(t)) if !t.is_empty() => t.clone(),
            _ => {
                return Err(format!(
                    "PMS OpenAPI login failed: {}",
                    message_of(&payload, "check the access key")
                ));
            }
        };
        let expire_time = js::to_number(token_payload.get("expire_time"));
        let expires_at = if expire_time.is_finite() && expire_time > 0.0 {
            expire_time * 1000.0
        } else {
            now_ms() + 3_600_000.0
        };
        self.state.lock().unwrap().open_api_token = Some((token.clone(), expires_at));
        Ok(token)
    }

    /// An OpenAPI action; `body` makes it a JSON POST.
    pub async fn open_api(
        &self,
        action: &str,
        params: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Record, String> {
        let mut pairs = vec![("action".to_string(), action.to_string())];
        pairs.extend(params.iter().map(|(k, v)| ((*k).to_string(), v.clone())));
        let url = format!("{}/api/OpenAPI/Endpoint.php?{}", self.account.base_url, encode_query(&pairs));
        let token = self.open_api_access_token().await?;
        let request = match &body {
            Some(body) => self
                .http
                .post(url)
                .header("Access-Token", token)
                .header("Content-Type", "application/json; charset=utf-8")
                .body(body.to_string()),
            None => self.http.get(url).header("Access-Token", token),
        };
        let reply = send(request).await?;
        let payload = read_json(&reply, &format!("PMS OpenAPI {action}"))?;
        let success = js::to_js_string(Some(js::present(payload.get("success")).unwrap_or(&json!("1"))));
        if !reply.ok || success == "0" {
            return Err(format!(
                "PMS OpenAPI {action}: {}",
                message_of(&payload, &format!("HTTP {}", reply.status))
            ));
        }
        Ok(payload)
    }

    /// POSTs a web UI action (the PHPSESSID session) and returns its `result`.
    pub async fn web_action(&self, form: Form) -> Result<Value, String> {
        self.web.action(&self.http, &self.http_manual, form, true).await
    }

    /// A GET with the default client, for downloads.
    pub async fn download(&self, url: &str) -> Result<(u16, Vec<u8>), String> {
        let response = self
            .http
            .get(url)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(fetch_error)?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(fetch_error)?;
        Ok((status, bytes.to_vec()))
    }
}

static VTRFTK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"name=["']__vtrftk["']\s+value=["']([^"']+)["']"#).unwrap());
static CSRF_MAGIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"csrfMagicToken\s*=\s*"([^"]+)""#).unwrap());

fn is_login_page(url: &str, body: &str) -> bool {
    url.contains("view=Login")
        || url.contains("error=login")
        || body.contains("name=\"username\"")
        || body.contains("name='username'")
}

/// The PMS web UI session, for what neither API offers: the Ticket Dashboard and `SaveAjax`, the
/// only save that accepts the ticket's user fields.
pub struct WebSession {
    base_url: String,
    username: String,
    password: String,
    cookies: Mutex<Vec<(String, String)>>,
    csrf: Mutex<Option<String>>,
    opening: tokio::sync::Mutex<()>,
}

impl WebSession {
    fn new(base_url: String, username: String, password: String) -> Self {
        Self {
            base_url,
            username,
            password,
            cookies: Mutex::new(Vec::new()),
            csrf: Mutex::new(None),
            opening: tokio::sync::Mutex::new(()),
        }
    }

    async fn request(
        &self,
        http: &reqwest::Client,
        path: &str,
        form: Option<&Form>,
    ) -> Result<Reply, String> {
        let url = format!("{}/{path}", self.base_url);
        let cookie = self
            .cookies
            .lock()
            .unwrap()
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        let mut headers = HeaderMap::new();
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            headers.insert("Cookie", value);
        }
        if let Ok(value) = HeaderValue::from_str(&format!("{}/index.php", self.base_url)) {
            headers.insert("Referer", value);
        }
        let builder = match form {
            Some(form) => {
                headers.insert(
                    "Content-Type",
                    HeaderValue::from_static("application/x-www-form-urlencoded"),
                );
                headers.insert("X-Requested-With", HeaderValue::from_static("XMLHttpRequest"));
                http.post(url).headers(headers).body(encode_query(form))
            }
            None => http.get(url).headers(headers),
        };
        let reply = send(builder).await?;
        let mut cookies = self.cookies.lock().unwrap();
        for header in &reply.set_cookies {
            let pair = header.split(';').next().unwrap_or_default();
            if let Some(index) = pair.find('=').filter(|i| *i > 0) {
                let name = pair[..index].trim().to_string();
                let value = pair[index + 1..].trim().to_string();
                match cookies.iter_mut().find(|(n, _)| *n == name) {
                    Some(entry) => entry.1 = value,
                    None => cookies.push((name, value)),
                }
            }
        }
        Ok(reply)
    }

    async fn login(&self, http: &reqwest::Client, manual: &reqwest::Client) -> Result<(), String> {
        self.cookies.lock().unwrap().clear();
        *self.csrf.lock().unwrap() = None;
        let page = self.request(http, "index.php?module=Users&view=Login", None).await?;
        let Some(token) = VTRFTK.captures(&page.body).map(|c| c[1].to_string()) else {
            return Err(
                "PMS web login page has no CSRF token; the PMS layout may have changed.".into()
            );
        };
        let form: Form = vec![
            ("__vtrftk".into(), token),
            ("module".into(), "Users".into()),
            ("action".into(), "Login".into()),
            ("language".into(), "vn_vn".into()),
            ("username".into(), self.username.clone()),
            ("password".into(), self.password.clone()),
        ];
        let result = self.request(manual, "index.php", Some(&form)).await?;
        if result.location.contains("view=Login") || result.location.contains("error=login") {
            return Err("PMS web login failed: wrong password, locked account or 2FA.".into());
        }
        Ok(())
    }

    /// CSRF token of a logged-in page; concurrent callers share one login so cookies never race.
    async fn ensure_session(
        &self,
        http: &reqwest::Client,
        manual: &reqwest::Client,
    ) -> Result<String, String> {
        if let Some(csrf) = self.csrf.lock().unwrap().clone() {
            return Ok(csrf);
        }
        let _opening = self.opening.lock().await;
        if let Some(csrf) = self.csrf.lock().unwrap().clone() {
            return Ok(csrf);
        }
        for fresh in [false, true] {
            if fresh || self.cookies.lock().unwrap().is_empty() {
                self.login(http, manual).await?;
            }
            let page = self.request(http, "index.php?module=HelpDesk&view=List", None).await?;
            let token = CSRF_MAGIC.captures(&page.body).map(|c| c[1].to_string());
            if let Some(token) = token.filter(|_| !is_login_page(&page.url, &page.body)) {
                *self.csrf.lock().unwrap() = Some(token.clone());
                return Ok(token);
            }
        }
        Err("PMS web session could not be opened.".into())
    }

    async fn action(
        &self,
        http: &reqwest::Client,
        manual: &reqwest::Client,
        form: Form,
        retry: bool,
    ) -> Result<Value, String> {
        let csrf = self.ensure_session(http, manual).await?;
        let mut body = form.clone();
        form_set(&mut body, "__vtrftk", csrf.clone());
        let response = self.request(http, "index.php", Some(&body)).await?;
        let lookup = |key: &str| {
            form.iter().find(|(k, _)| k == key).map_or("undefined".to_string(), |(_, v)| v.clone())
        };
        let payload = match serde_json::from_str::<Value>(&response.body) {
            Ok(payload) => payload,
            Err(_) => {
                // A login page means the session expired; "Invalid request" a stale CSRF token.
                let stale =
                    is_login_page(&response.url, &response.body) || response.body == "Invalid request";
                if retry && stale {
                    // Another caller may already have reopened the session; only reset ours.
                    if self.csrf.lock().unwrap().as_deref() == Some(csrf.as_str()) {
                        *self.csrf.lock().unwrap() = None;
                        self.cookies.lock().unwrap().clear();
                    }
                    return Box::pin(self.action(http, manual, form, false)).await;
                }
                return Err(format!(
                    "PMS {}.{} returned HTTP {} without JSON",
                    lookup("module"),
                    lookup("action"),
                    response.status
                ));
            }
        };
        if !js::truthy(js::get(Some(&payload), "success")) {
            let error = js::get(Some(&payload), "error");
            let message = match js::get(error.filter(|e| !e.is_null()), "message") {
                Some(Value::String(m)) => m.clone(),
                _ => payload.to_string(),
            };
            return Err(format!("PMS {}.{}: {message}", lookup("module"), lookup("action")));
        }
        Ok(js::present(js::get(Some(&payload), "result")).cloned().unwrap_or_else(|| json!({})))
    }
}

/// `pmsField(data, 'success')`-style read on a cloudWork payload.
pub fn success_of(payload: &Record) -> String {
    js::to_js_string(Some(js::present(payload.get("success")).unwrap_or(&json!("1"))))
}

/// `(data.data && typeof data.data === 'object' ? data.data : data)` on a retrieve payload.
pub fn retrieved(data: &Record) -> Record {
    match data.get("data") {
        Some(Value::Object(inner)) => inner.clone(),
        // An array is a truthy object in JS, but reads as no fields.
        Some(Value::Array(_)) => Map::new(),
        _ => data.clone(),
    }
}
