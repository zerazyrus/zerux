//! Computers signed in to one account: who gets in, and what each can do with the others.

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use axum::extract::Query;
use axum::response::Redirect;
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};

use common::*;

/// The window of the Zerux on another computer.
const OTHER: &str = "http://127.0.0.1:51234";

/// Plays Google for one address: it sends the browser straight back.
async fn google(email: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let auth = |Query(asked): Query<HashMap<String, String>>| async move {
        assert_eq!((asked["client_id"].as_str(), asked["response_type"].as_str()), ("the-client", "code"));
        Redirect::to(&format!("{}?state={}&code=from-google", asked["redirect_uri"], asked["state"]))
    };
    let token = move |Form(asked): Form<HashMap<String, String>>| async move {
        assert_eq!((asked["client_secret"].as_str(), asked["code"].as_str()), ("the-secret", "from-google"));
        let claims = json!({ "aud": "the-client", "sub": format!("number of {email}"), "email": email, "email_verified": true });
        Json(json!({ "id_token": format!("e30.{}.x", BASE64_URL_SAFE_NO_PAD.encode(claims.to_string())) }))
    };
    let app = Router::new().route("/auth", get(auth)).route("/token", post(token));
    tokio::spawn(async move { axum::serve(listener, app).await });
    json!({ "web": { "client_id": "the-client", "client_secret": "the-secret", "auth_uri": format!("{base}/auth"), "token_uri": format!("{base}/token") } }).to_string()
}

/// The account server, on a runtime of its own so that it can stop.
struct Service {
    address: SocketAddr,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Service {
    fn start(dir: &Path, google: &str, port: u16) -> Service {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let options = zerux_connect::Options {
            url: format!("http://localhost:{port}").parse().unwrap(),
            listen: ([127, 0, 0, 1], port).into(),
            data_dir: dir.join("service"),
            google: zerux_connect::Google::read(google).unwrap(),
            allowed: vec!["Me@example.com".into()],
            certificates: None,
        };
        let (send, started) = std::sync::mpsc::channel();
        runtime.spawn(async move { send.send(zerux_connect::start(options).await.unwrap()) });
        Service { address: started.recv().unwrap(), runtime: Some(runtime) }
    }

    fn url(&self) -> String {
        format!("http://localhost:{}", self.address.port())
    }

    /// A call to a computer's own host name, which no name server knows here.
    fn at(&self, url: &str, path: &str, call: impl Fn(String) -> RequestBuilder) -> RequestBuilder {
        call(format!("http://{}{path}", self.address)).header("host", url.strip_prefix("http://").unwrap())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.runtime.take().unwrap().shutdown_background();
    }
}

async fn computer(dir: &Path, name: &str) -> zerux_server::Server {
    let ui = dir.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "ui".repeat(500_000)).unwrap();
    let options = zerux_server::Options {
        ui_dir: ui,
        data_dir: dir.join(name),
        cwd: dir.into(),
        tools_dir: None,
        downloads_url: Some("http://127.0.0.1:9".into()),
        echo: true,
        tailscale: Some(fake("fake_tailscale.py").into()),
        ssh: Some(fake("fake_ssh.py").into()),
    };
    zerux_server::start(options).await.unwrap()
}

/// Signs in as a browser would, and returns the last page.
async fn sign_in(service: &Service, server: &zerux_server::Server) -> String {
    let page = server.account.sign_in(&service.url()).unwrap();
    Client::new().get(page).send().await.unwrap().text().await.unwrap()
}

async fn state(server: &zerux_server::Server, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let state = server.account.state();
        if done(&state) {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{what}: {}", server.account.state());
}

fn devices(state: &Value) -> &Vec<Value> {
    state["devices"].as_array().unwrap()
}

fn exchange(service: &Service, url: &str, code: &str) -> RequestBuilder {
    service.at(url, "/oauth/token", |url| Client::new().post(url)).header("origin", OTHER).form(&[
        ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
        ("subject_token", code),
        ("subject_token_type", "urn:zerux:params:oauth:token-type:environment-bootstrap"),
        ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
    ])
}

#[tokio::test]
async fn a_computer_that_was_let_in_uses_another_until_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::start(dir.path(), &google("me@example.com").await, 0);
    let mac = computer(dir.path(), "mac").await;
    assert!(sign_in(&service, &mac).await.contains("Signed in"));
    let first = state(&mac, "the first computer needs nobody", |state| devices(state).iter().any(|one| one["url"].is_string())).await;
    assert_eq!((first["email"].as_str(), first["status"].as_str(), devices(&first)[0]["waiting"].is_null()), (Some("me@example.com"), Some("connected"), true));
    let url = devices(&first)[0]["url"].as_str().unwrap().to_owned();
    let mac_id = devices(&first)[0]["id"].as_str().unwrap().to_owned();

    // Knowing the Google account is not enough.
    let pc = computer(dir.path(), "pc").await;
    sign_in(&service, &pc).await;
    let waiting = state(&pc, "the second waits", |state| state["status"] == "connected").await;
    assert_eq!(devices(&waiting).len(), 1, "it sees no other");
    let pc_id = waiting["own"].as_str().unwrap().to_owned();
    assert!(pc.account.connect(&mac_id).await.is_err());
    assert!(pc.account.approve(&pc_id).await.is_err());
    let asks = state(&mac, "the first is asked", |state| devices(state).len() == 2).await;
    let asks = devices(&asks).iter().find(|one| one["id"] == pc_id.as_str()).unwrap();
    assert_eq!(asks["waiting"], devices(&waiting)[0]["waiting"], "both show one number");
    assert_eq!(asks["waiting"].as_str().unwrap().len(), 4);
    mac.account.approve(&pc_id).await.unwrap();
    state(&pc, "it is let in", |state| devices(state).len() == 2).await;

    let way = pc.account.connect(&mac_id).await.unwrap();
    assert_eq!(way["url"], url.as_str());
    let code = way["code"].as_str().unwrap();
    let answer: Value = exchange(&service, &url, code).send().await.unwrap().json().await.unwrap();
    let token = answer["access_token"].as_str().expect("no second question").to_owned();
    assert_eq!(exchange(&service, &url, code).send().await.unwrap().status(), 401, "a code works once");

    let get = |path: &str| service.at(&url, path, |url| Client::new().get(url)).header("origin", OTHER);
    assert_eq!(get("/api/orchestration/shell").bearer_auth(&token).send().await.unwrap().status(), 200);
    assert_eq!(get("/api/hooks/a/b").send().await.unwrap().status(), 404);
    assert_eq!(service.at(&url, "/mcp", |url| Client::new().post(url)).send().await.unwrap().status(), 404);
    // Many at once, each larger than what is under way at a time.
    let page = || async { service.at(&url, "/", |url| Client::new().get(url)).send().await.unwrap().bytes().await.unwrap().len() };
    let sizes = futures_util::future::join_all((0..20).map(|_| page())).await;
    assert_eq!(sizes, vec![1_000_000; 20]);

    let ticket: Value = service.at(&url, "/api/auth/websocket-ticket/rpc", |url| Client::new().post(url)).header("origin", OTHER).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    let mut request = format!("ws://{}/ws?orchestrationProtocol=2&wsTicket={}", service.address, ticket["ticket"].as_str().unwrap()).into_client_request().unwrap();
    for (name, value) in [("host", &url[7..]), ("origin", OTHER)] {
        request.headers_mut().insert(name, HeaderValue::from_str(value).unwrap());
    }
    let mut socket = tokio_tungstenite::connect_async(request).await.unwrap().0;
    let listed = call(&mut socket, 1, "subscribeAuthAccess", json!({})).await;
    let listed = listed["values"][0]["payload"]["clientSessions"].as_array().unwrap().clone();
    assert!(listed.iter().any(|one| one["current"] == true && one["client"]["label"].is_string()));

    mac.account.remove(&pc_id).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), async { while let Some(Ok(_)) = socket.next().await {} }).await;
    assert!(ended.is_ok(), "its socket is closed");
    assert_eq!(get("/api/orchestration/shell").bearer_auth(&token).send().await.unwrap().status(), 401);
    let out = state(&pc, "it is signed out", |state| state["status"] == "signed-out").await;
    assert!(out["problem"].as_str().unwrap().contains("signed out"));
    assert_eq!(out["server"], format!("{}/", service.url()), "the address stays for the next time");
}

#[tokio::test]
async fn a_phone_signs_in_and_opens_a_computer() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::start(dir.path(), &google("me@example.com").await, 0);
    let mac = computer(dir.path(), "mac").await;
    sign_in(&service, &mac).await;
    state(&mac, "ready", |state| devices(state).iter().any(|one| one["url"].is_string())).await;

    let verifier = "a secret only the phone knows";
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(<sha2::Sha256 as sha2::Digest>::digest(verifier));
    let back = std::sync::Arc::new(std::sync::Mutex::new(None));
    let seen = back.clone();
    // The app gets the address of its own scheme from the browser, which opens nothing for it.
    let browser = Client::builder().redirect(reqwest::redirect::Policy::custom(move |step| {
        if step.url().scheme() != "zerux" {
            return step.follow();
        }
        *seen.lock().unwrap() = Some(step.url().clone());
        step.stop()
    }));
    browser.build().unwrap().get(format!("{}/signin?challenge={challenge}&state=mark", service.url())).send().await.unwrap();
    let back = back.lock().unwrap().take().expect("back in the app");
    let said: HashMap<String, String> = back.query_pairs().into_owned().collect();
    assert_eq!((back.host_str(), said["state"].as_str()), (Some("account"), "mark"));

    let api = |path: &str| format!("{}/api/{path}", service.url());
    let fetch = |verifier: &str| Client::new().post(api("token")).json(&json!({ "code": said["code"], "verifier": verifier, "environmentId": "phone", "name": "iPhone", "os": "iOS 19.0" })).send();
    let token: Value = fetch(verifier).await.unwrap().json().await.unwrap();
    let token = token["token"].as_str().unwrap();
    let list = || async { Client::new().get(api("computers")).bearer_auth(token).send().await.unwrap() };
    let waiting: Value = list().await.json().await.unwrap();
    assert_eq!((devices(&waiting).len(), devices(&waiting)[0]["waiting"].is_string()), (1, true));
    let phone = waiting["own"].as_str().unwrap();
    state(&mac, "the computer is asked", |state| devices(state).len() == 2).await;
    mac.account.approve(phone).await.unwrap();

    let listed: Value = list().await.json().await.unwrap();
    let other = devices(&listed).iter().find(|one| one["id"] != phone).unwrap();
    assert_eq!((other["online"].as_bool(), listed["email"].as_str()), (Some(true), Some("me@example.com")));
    let connect = || async {
        let way: Value = Client::new().post(api(&format!("computers/{}/connect", other["id"].as_str().unwrap()))).bearer_auth(token).send().await.unwrap().json().await.unwrap();
        let url = way["url"].as_str().unwrap().to_owned();
        let entered = service.at(&url, "/api/auth/browser-session", |url| Client::new().post(url)).header("origin", &url).json(&json!({ "credential": way["code"] })).send().await.unwrap();
        assert_eq!(entered.status(), 200);
        (url, entered.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned())
    };
    let ((url, first), (_, second)) = (connect().await, connect().await);
    let shell = |cookie: String| service.at(&url, "/api/orchestration/shell", |url| Client::new().get(url)).header("cookie", cookie).send();
    assert_eq!(shell(first).await.unwrap().status(), 401, "each time it connects, the last session ends");
    assert_eq!(shell(second.clone()).await.unwrap().status(), 200);

    mac.account.remove(phone).await.unwrap();
    assert_eq!(list().await.status(), 401);
    state(&mac, "the phone is gone", |state| devices(state).len() == 1).await;
    assert_eq!(shell(second).await.unwrap().status(), 401);
}

#[tokio::test]
async fn others_do_not_get_in() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::start(dir.path(), &google("other@example.com").await, 0);
    let mac = computer(dir.path(), "mac").await;
    assert!(sign_in(&service, &mac).await.contains("may not use"));
    assert_eq!(mac.account.state()["status"], "signed-out");

    // A page that guesses neither signs in nor ends the sign-in under way.
    mac.account.sign_in(&service.url()).unwrap();
    let guess = Client::new().get(format!("http://127.0.0.1:{}/api/account/callback?state=x&code=y", mac.port)).send().await.unwrap();
    assert!(guess.text().await.unwrap().contains("Not signed in"));
    assert_eq!(mac.account.state()["status"], "signing-in");

    assert_eq!(Client::new().get(format!("{}/tunnel", service.url())).bearer_auth("wrong").header("connection", "upgrade").header("upgrade", "websocket").header("sec-websocket-version", "13").header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==").send().await.unwrap().status(), 401);
    let nobody = service.at("http://0123456789abcdef.localhost", "/", |url| Client::new().get(url)).send().await.unwrap();
    assert_eq!(nobody.status(), 404);
    let foreign = service.at("http://evil.example", "/", |url| Client::new().get(url)).send().await.unwrap();
    assert_eq!(foreign.status(), 421);
}

#[tokio::test]
async fn access_can_be_turned_off_and_comes_back_after_an_outage() {
    let dir = tempfile::tempdir().unwrap();
    let google = google("me@example.com").await;
    let service = Service::start(dir.path(), &google, 0);
    let mac = computer(dir.path(), "mac").await;
    sign_in(&service, &mac).await;
    let ready = |state: &Value| state["status"] == "connected" && devices(state).iter().any(|one| one["url"].is_string());
    let url = devices(&state(&mac, "ready", ready).await)[0]["url"].as_str().unwrap().to_owned();
    let page = |service: &Service| service.at(&url, "/", |url| Client::new().get(url)).send();
    let shown = page(&service).await.unwrap();
    assert_eq!((shown.status().as_u16(), shown.headers()["cache-control"].to_str().unwrap()), (200, "no-cache"), "a page from memory would hide that it is away");

    // A code read off the screen still needs the user here.
    let cookie = common::sign_in(&mac).await;
    let made: Value = Client::new().post(format!("http://127.0.0.1:{}/api/auth/pairing-token", mac.port)).header("cookie", cookie).json(&json!({})).send().await.unwrap().json().await.unwrap();
    assert_eq!(exchange(&service, &url, made["credential"].as_str().unwrap()).send().await.unwrap().status(), 500);

    mac.account.set_reachable(false).unwrap();
    state(&mac, "off", |state| devices(state)[0]["url"].is_null()).await;
    assert_eq!(page(&service).await.unwrap().status(), 404);
    mac.account.set_reachable(true).unwrap();
    state(&mac, "on again", ready).await;

    let port = service.address.port();
    drop(service);
    state(&mac, "it notices", |state| state["status"] == "connecting" && state["problem"].is_string()).await;
    let service = Service::start(dir.path(), &google, port);
    state(&mac, "it comes back", ready).await;
    assert_eq!(page(&service).await.unwrap().status(), 200);

    mac.account.sign_out().await;
    assert_eq!(mac.account.state()["status"], "signed-out");
    assert_eq!(page(&service).await.unwrap().status(), 404);
    // With nobody left the next is the first again, at the address it had.
    sign_in(&service, &mac).await;
    assert_eq!(devices(&state(&mac, "back", ready).await)[0]["url"], url.as_str());
}
