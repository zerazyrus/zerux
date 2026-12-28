//! The user's account: the computers signed in to it use each other's Zerux.
//!
//! An account server of the user's own (`crates/connect`) knows the account and passes requests on.
//! This side keeps a tunnel open to it, through which they reach this server on loopback. A
//! computer of the account gets a pairing code from here, and is let in without a question unless
//! the user wants to be asked about new ones.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use axum::extract::{Query, State as Extract};
use axum::response::Html;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_util::sync::CancellationToken;
use url::Url;
use zerux_tunnel::{Device, Event, Frame, Handle, ToDevice, ToService};

use crate::State;
use crate::auth::{Auth, Route, is_loopback, random_secret};
use crate::os;
use crate::own_server::{WAITS, sleep_awake, slept};

const TIMEOUT: Duration = Duration::from_secs(20);
/// The account server of this build, for which the user types no address.
const BUILT_IN: &str = match option_env!("ZERUX_CONNECT_URL") {
    Some(url) => url,
    None => "",
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    /// The address of the account server.
    server: String,
    /// None once signed out; the address stays for the next time.
    token: Option<String>,
    /// Whether the other computers may use this one; the user turns it on after signing in.
    reachable: bool,
}

/// A sign-in the browser has still to come back from.
struct SignIn {
    server: Url,
    verifier: String,
    mark: String,
}

#[derive(Default)]
struct Inner {
    config: Option<Config>,
    sign_in: Option<SignIn>,
    connected: bool,
    problem: Option<String>,
    email: Option<String>,
    own: String,
    devices: Vec<Device>,
    running: Option<CancellationToken>,
    tunnel: Option<Handle>,
}

pub struct Account {
    auth: Arc<Auth>,
    http: reqwest::Client,
    file: PathBuf,
    environment_id: String,
    name: String,
    inner: Mutex<Inner>,
    /// Set once the server runs.
    state: OnceLock<Weak<State>>,
    changes: watch::Sender<()>,
}

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

/// The address as typed. Only this computer itself may be reached without HTTPS.
fn address(typed: &str) -> Option<Url> {
    let typed = typed.trim();
    let url = if typed.contains("://") { typed.to_owned() } else { format!("https://{typed}") };
    let url = Url::parse(&url).ok()?;
    let host = url.host_str()?;
    let safe = url.scheme() == "https" && host.contains('.') || url.scheme() == "http" && is_loopback(host);
    safe.then(|| url.join("/").ok())?
}

async fn said(answer: Result<reqwest::Response, reqwest::Error>) -> Result<Value, String> {
    let answer = answer.map_err(|_| "The account server does not answer. Check its address and the network.".to_owned())?;
    let good = answer.status().is_success();
    let body: Value = answer.json().await.unwrap_or_default();
    if good { Ok(body) } else { Err(body["error"].as_str().unwrap_or("The account server gave an unexpected answer.").to_owned()) }
}

impl Account {
    pub(crate) fn new(auth: Arc<Auth>, data_dir: &Path, environment_id: &str, name: &str) -> Self {
        let file = data_dir.join("account.json");
        let config = std::fs::read(&file).ok().and_then(|text| serde_json::from_slice(&text).ok());
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().unwrap_or_default();
        Account { auth, http, file, environment_id: environment_id.to_owned(), name: name.to_owned(), inner: Mutex::new(Inner { config, ..Inner::default() }), state: OnceLock::new(), changes: watch::Sender::new(()) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn save(&self, config: Config) -> Result<(), String> {
        let text = serde_json::to_vec(&config).map_err(|error| error.to_string())?;
        os::write_private(&self.file, &text).map_err(|error| format!("Could not save the account: {error}"))?;
        self.lock().config = Some(config);
        self.changed();
        Ok(())
    }

    /// Tells of every change of `state`.
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_replace(());
    }

    /// Whether the user wants to approve new computers of the account.
    pub(crate) fn asks_first(&self) -> bool {
        self.state.get().and_then(Weak::upgrade).is_some_and(|state| state.settings.sparse().get("requireConnectDeviceApproval") == Some(&Value::Bool(true)))
    }

    /// As the UI's `DesktopAccountState`.
    pub fn state(&self) -> Value {
        let inner = self.lock();
        let config = inner.config.as_ref();
        json!({
            "server": config.map_or(BUILT_IN, |config| config.server.as_str()),
            "status": if inner.connected { "connected" } else if config.is_some_and(|config| config.token.is_some()) { "connecting" } else if inner.sign_in.is_some() { "signing-in" } else { "signed-out" },
            "problem": inner.problem,
            "email": inner.email,
            "reachable": config.is_some_and(|config| config.reachable),
            "own": inner.own,
            "devices": inner.devices,
        })
    }

    /// Begins to sign in: the page to open in the browser, which comes back to `callback`.
    pub fn sign_in(&self, server: &str) -> Result<String, String> {
        let server = address(server).ok_or("Enter the address of your account server, like zerux.example.com.")?;
        let (verifier, mark) = (random_secret(), random_secret());
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        let page = Url::parse_with_params(server.join("signin").map_err(|error| error.to_string())?.as_str(), [("challenge", challenge.as_str()), ("state", &mark), ("port", &self.auth.port().to_string())]);
        let mut inner = self.lock();
        if inner.config.as_ref().is_some_and(|config| config.token.is_some()) {
            return Err("This computer is signed in already.".into());
        }
        inner.problem = None;
        inner.sign_in = Some(SignIn { server, verifier, mark });
        self.changed();
        page.map(String::from).map_err(|error| error.to_string())
    }

    pub fn cancel_sign_in(&self) {
        self.lock().sign_in = None;
        self.changed();
    }

    async fn finish(self: &Arc<Self>, back: Back) -> Result<(), String> {
        let sign_in = {
            let mut inner = self.lock();
            // A page that only guesses must not end a sign-in.
            if inner.sign_in.as_ref().is_none_or(|sign_in| sign_in.mark != back.state) {
                return Err("This sign-in is no longer valid. Start again in Zerux.".into());
            }
            inner.sign_in.take().expect("just seen")
        };
        let result = self.fetch(sign_in, back).await;
        self.lock().problem = result.clone().err();
        self.changed();
        result?;
        self.run();
        Ok(())
    }

    async fn fetch(&self, sign_in: SignIn, back: Back) -> Result<(), String> {
        let code = match (back.code, back.error.as_deref()) {
            (Some(code), _) => code,
            (None, Some("not_allowed")) => return Err("This Google account may not use that account server.".into()),
            (None, Some("cancelled")) => return Err("The sign-in was cancelled.".into()),
            _ => return Err("Google did not confirm the account. Try again.".into()),
        };
        let url = sign_in.server.join("api/token").map_err(|error| error.to_string())?;
        let body = json!({ "code": code, "verifier": sign_in.verifier, "environmentId": self.environment_id, "name": self.name, "os": os_name() });
        let answer = said(self.http.post(url).json(&body).send().await).await?;
        let token = answer["token"].as_str().ok_or("The account server gave an unexpected answer.")?.to_owned();
        self.save(Config { server: sign_in.server.into(), token: Some(token), reachable: false })
    }

    pub(crate) fn start(self: &Arc<Self>, state: &Arc<State>) {
        let _ = self.state.set(Arc::downgrade(state));
        self.run();
    }

    /// Keeps the tunnel open while signed in.
    fn run(self: &Arc<Self>) {
        let mut inner = self.lock();
        let Some(config) = inner.config.clone() else { return };
        let Some(token) = config.token else { return };
        let stop = CancellationToken::new();
        if let Some(before) = inner.running.replace(stop.clone()) {
            before.cancel();
        }
        drop(inner);
        let this = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = this.keep_open(&config.server, &token, &stop) => {}
            }
        });
    }

    async fn keep_open(&self, server: &str, token: &str, stop: &CancellationToken) {
        let mut tries = 0;
        loop {
            let ended = self.tunnel(server, token, stop, &mut tries).await;
            {
                let mut inner = self.lock();
                if stop.is_cancelled() {
                    return;
                }
                (inner.connected, inner.tunnel) = (false, None);
                inner.problem = ended.as_ref().err().cloned().flatten();
            }
            self.changed();
            if matches!(ended, Err(None)) {
                self.signed_out(Some("This computer was signed out of the account. Sign in again to use it.".into()));
                return;
            }
            sleep_awake(Duration::from_secs(WAITS[tries.min(WAITS.len() - 1)])).await;
            tries += 1;
        }
    }

    /// Runs one tunnel until it ends. An error without words means that the account does not
    /// know this computer any more.
    async fn tunnel(&self, server: &str, token: &str, stop: &CancellationToken, tries: &mut usize) -> Result<(), Option<String>> {
        let unreachable = || Some("The account server cannot be reached. Trying again.".to_owned());
        let url = format!("ws{}tunnel", server.strip_prefix("http").ok_or_else(unreachable)?);
        let mut request = url.into_client_request().map_err(|_| unreachable())?;
        request.headers_mut().insert("authorization", HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| None)?);
        let socket = match tokio::time::timeout(TIMEOUT, tokio_tungstenite::connect_async(request)).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(tungstenite::Error::Http(answer))) if answer.status() == 401 => return Err(None),
            _ => return Err(unreachable()),
        };
        let socket = socket
            .map(|message| {
                message.map(|message| match message {
                    Message::Text(text) => Frame::Text(text.to_string()),
                    Message::Binary(bytes) => Frame::Data(bytes),
                    _ => Frame::Alive,
                })
            })
            .with(|frame: Frame| {
                std::future::ready(Ok::<_, tungstenite::Error>(match frame {
                    Frame::Text(text) => Message::Text(text.into()),
                    Frame::Data(bytes) => Message::Binary(bytes),
                    Frame::Ping | Frame::Alive => Message::Ping(Default::default()),
                }))
            });
        let (tunnel, mut events) = zerux_tunnel::run(socket, false);
        {
            let mut inner = self.lock();
            let allowed = inner.config.as_ref().is_some_and(|config| config.reachable);
            tunnel.send(&ToService::Reachable { allowed });
            inner.tunnel = Some(tunnel.clone());
        }
        loop {
            let event = tokio::select! {
                event = events.recv() => event,
                // After sleep the connection is gone, and noticing would take half a minute.
                () = slept() => None,
            };
            match event {
                None => return Ok(()),
                Some(Event::Connection(mut stream)) => {
                    let port = self.auth.port();
                    let stop = stop.clone();
                    tokio::spawn(async move {
                        let pass = async {
                            let mut here = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
                            tokio::io::copy_bidirectional(&mut stream, &mut here).await
                        };
                        tokio::select! {
                            _ = pass => {}
                            () = stop.cancelled() => {}
                        }
                    });
                }
                Some(Event::Message(text)) => match serde_json::from_str(&text) {
                    Ok(ToDevice::State { email, own, devices }) => {
                        *tries = 0;
                        self.follow(stop, email, own, devices);
                    }
                    Ok(ToDevice::Pair { request, device, name }) => {
                        if self.lets_in(&device) {
                            tunnel.send(&ToService::Paired { request, approval: self.asks_first() && !self.auth.trusts(&device), code: self.auth.pair_account_device(device, name) });
                        }
                    }
                    // From a newer account server.
                    Err(_) => {}
                },
            }
        }
    }

    fn lets_in(&self, device: &str) -> bool {
        let inner = self.lock();
        inner.config.as_ref().is_some_and(|config| config.reachable) && inner.devices.iter().any(|one| one.id == device)
    }

    fn follow(&self, stop: &CancellationToken, email: String, own: String, devices: Vec<Device>) {
        let mut inner = self.lock();
        if stop.is_cancelled() {
            return;
        }
        let here = devices.iter().find(|device| device.id == own);
        let host = here.and_then(|device| Url::parse(device.url.as_ref()?).ok()?.host_str().map(str::to_owned));
        let allowed = inner.config.as_ref().is_some_and(|config| config.reachable);
        self.auth.set_remote_host(Route::Account, host.filter(|_| allowed));
        self.keep(&devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>());
        (inner.connected, inner.problem, inner.email, inner.own, inner.devices) = (true, None, Some(email), own, devices);
        drop(inner);
        self.changed();
    }

    fn keep(&self, devices: &[&str]) {
        if let Some(state) = self.state.get().and_then(Weak::upgrade) {
            self.auth.keep_account_devices(&state.projects.store, devices);
        }
    }

    /// Lets the other computers use this one, or not.
    pub fn set_reachable(&self, reachable: bool) -> Result<Value, String> {
        let config = self.lock().config.clone().ok_or("This computer is not signed in.")?;
        self.save(Config { reachable, ..config })?;
        if !reachable {
            self.auth.set_remote_host(Route::Account, None);
            // They stay trusted for when access comes back.
            if let Some(state) = self.state.get().and_then(Weak::upgrade) {
                self.auth.end_account_sessions(&state.projects.store, |_| true).map_err(|_| "Could not end the sessions of the other computers.")?;
            }
        }
        if let Some(tunnel) = &self.lock().tunnel {
            tunnel.send(&ToService::Reachable { allowed: reachable });
        }
        Ok(self.state())
    }

    async fn ask(&self, path: &str) -> Result<Value, String> {
        let config = self.lock().config.clone().ok_or("This computer is not signed in.")?;
        let token = config.token.ok_or("This computer is not signed in.")?;
        said(self.http.post(format!("{}api/{path}", config.server)).bearer_auth(token).send().await).await
    }

    /// The address of another computer of the account, a code for it, and whether its user has to approve.
    pub async fn connect(&self, device: &str) -> Result<Value, String> {
        self.ask(&format!("computers/{device}/connect")).await
    }

    pub async fn remove(&self, device: &str) -> Result<(), String> {
        self.ask(&format!("computers/{device}/remove")).await.map(drop)
    }

    pub async fn sign_out(&self) -> Value {
        // Without an answer it is signed out here all the same; another computer can remove it there.
        let _ = self.ask("signout").await;
        self.signed_out(None);
        self.state()
    }

    fn signed_out(&self, problem: Option<String>) {
        let mut inner = self.lock();
        if let Some(running) = inner.running.take() {
            running.cancel();
        }
        let config = inner.config.take().map(|config| Config { token: None, ..config });
        *inner = Inner { problem, config: config.clone(), ..Inner::default() };
        drop(inner);
        self.auth.set_remote_host(Route::Account, None);
        self.keep(&[]);
        if let Some(Err(error)) = config.map(|config| self.save(config)) {
            self.lock().problem = Some(error);
        }
        self.changed();
    }
}

#[derive(Deserialize)]
pub struct Back {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

/// The browser comes back here from the account server.
pub async fn callback(Extract(state): Extract<Arc<State>>, Query(back): Query<Back>) -> Html<String> {
    let (title, text) = match state.account.finish(back).await {
        Ok(()) => ("Signed in", "You can close this page and go back to Zerux.".to_owned()),
        Err(problem) => ("Not signed in", problem),
    };
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    Html(format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Zerux</title><body style="font:17px system-ui;color-scheme:light dark;text-align:center;padding:30vh 24px 0"><h2>{title}</h2><p>{text}</p>"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_server_needs_https() {
        let read = |typed| address(typed).map(String::from);
        assert_eq!(read(" zerux.example.com "), Some("https://zerux.example.com/".into()));
        assert_eq!(read("https://zerux.example.com/settings?x=1"), Some("https://zerux.example.com/".into()));
        assert_eq!(read("http://localhost:4000"), Some("http://localhost:4000/".into()));
        for bad in ["", "http://zerux.example.com", "zerux", "ftp://zerux.example.com", "http://127.0.0.1.example.com"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
