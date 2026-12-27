//! Other devices: who gets in, by which address, and how they are put out again.

mod common;

use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};

use common::*;

const AWAY: &str = "mac.tail.ts.net";
const PHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1";

fn options(dir: &std::path::Path) -> zerux_server::Options {
    let ui = dir.join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "ui").unwrap();
    zerux_server::Options {
        ui_dir: ui,
        data_dir: dir.join("data"),
        cwd: dir.into(),
        tools_dir: None,
        downloads_url: Some("http://127.0.0.1:9".into()),
        echo: true,
        tailscale: Some(fake("fake_tailscale.py").into()),
        ssh: Some(fake("fake_ssh.py").into()),
    }
}

/// A call as Tailscale passes it on from a phone.
fn away(call: RequestBuilder) -> RequestBuilder {
    call.header("host", AWAY).header("origin", format!("https://{AWAY}")).header("user-agent", PHONE)
}

async fn code(server: &zerux_server::Server, cookie: &str) -> String {
    let url = format!("http://127.0.0.1:{}/api/auth/pairing-token", server.port);
    let made: Value = Client::new().post(url).header("cookie", cookie).json(&json!({})).send().await.unwrap().json().await.unwrap();
    made["credential"].as_str().unwrap().to_owned()
}

async fn trade(server: &zerux_server::Server, code: &str) -> Response {
    let url = format!("http://127.0.0.1:{}/api/auth/browser-session", server.port);
    away(Client::new().post(url)).json(&json!({ "credential": code })).send().await.unwrap()
}

async fn pair(server: &zerux_server::Server, cookie: &str) -> String {
    let answer = trade(server, &code(server, cookie).await).await;
    assert_eq!(answer.status(), 200);
    let set = answer.headers()["set-cookie"].to_str().unwrap();
    assert!(set.contains("; Secure") && set.contains("HttpOnly"), "{set}");
    set.split(';').next().unwrap().to_owned()
}

async fn signed_in(server: &zerux_server::Server, cookie: &str) -> bool {
    let url = format!("http://127.0.0.1:{}/api/auth/session", server.port);
    let state: Value = away(Client::new().get(url)).header("cookie", cookie).send().await.unwrap().json().await.unwrap();
    state["authenticated"] == true
}

async fn socket(server: &zerux_server::Server, cookie: &str, host: &str, origin: &str) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=2", server.port).into_client_request().unwrap();
    for (name, value) in [("cookie", cookie), ("host", host), ("origin", origin)] {
        request.headers_mut().insert(name, HeaderValue::from_str(value).unwrap());
    }
    tokio_tungstenite::connect_async(request).await.map(|(ws, _)| ws)
}

async fn devices(ws: &mut Socket) -> Vec<Value> {
    let chunk = call(ws, 90, "subscribeAuthAccess", json!({})).await;
    let event = &chunk["values"][0];
    assert_eq!(zerux_protocol::schema::check("subscribeAuthAccess", zerux_protocol::schema::Part::Success, event), Vec::<String>::new());
    event["payload"]["clientSessions"].as_array().unwrap().clone()
}

#[tokio::test]
async fn a_paired_device_stays_after_a_restart_until_it_is_revoked() {
    let dir = tempfile::tempdir().unwrap();
    let phone = {
        let server = zerux_server::start(options(dir.path())).await.unwrap();
        let on = server.remote.set(true).await.unwrap();
        assert_eq!((on["endpointUrl"].as_str(), on["tailscaleServeEnabled"].as_bool()), (Some("https://mac.tail.ts.net"), Some(true)));
        let window = sign_in(&server).await;
        pair(&server, &window).await
    };
    let database = std::fs::read(dir.path().join("data/zerux.sqlite")).unwrap();
    let secret = phone.split_once('=').unwrap().1.as_bytes();
    assert!(!database.windows(secret.len()).any(|part| part == secret), "the secret itself is not stored");

    // The first server still holds its port, so this one gets another.
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    // Access comes back on by itself.
    for _ in 0..200 {
        if server.remote.state().await["tailscaleServeEnabled"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(signed_in(&server, &phone).await);

    let window = sign_in(&server).await;
    let local = format!("127.0.0.1:{}", server.port);
    let mut ws = socket(&server, &window, &local, &format!("http://{local}")).await.unwrap();
    let mut held = socket(&server, &phone, AWAY, &format!("https://{AWAY}")).await.unwrap();
    let listed = devices(&mut ws).await;
    let device = listed.iter().find(|device| device["subject"] == "one-time-token").unwrap();
    assert_eq!((device["client"]["label"].as_str(), device["client"]["deviceType"].as_str(), device["connected"].as_bool()), (Some("iPhone"), Some("mobile"), Some(true)));
    let own = listed.iter().find(|device| device["current"] == true).unwrap();

    let revoke = |cookie: &str, id: &Value| {
        let call = Client::new().post(format!("http://{local}/api/auth/clients/revoke")).header("cookie", cookie.to_owned()).json(&json!({ "sessionId": id }));
        if cookie == phone { away(call) } else { call }.send()
    };
    assert_eq!(revoke(&window, &own["sessionId"]).await.unwrap().status(), 403);
    // A device cannot put the window on this computer out.
    let answer: Value = revoke(&phone, &own["sessionId"]).await.unwrap().json().await.unwrap();
    assert_eq!(answer["revoked"], false);
    let answer: Value = revoke(&window, &device["sessionId"]).await.unwrap().json().await.unwrap();
    assert_eq!(answer["revoked"], true);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async { while let Some(Ok(_)) = held.next().await {} }).await;
    assert!(ended.is_ok(), "its socket is closed");
    assert!(!signed_in(&server, &phone).await);
    let kept: Value = Client::new().get(format!("http://{local}/api/auth/session")).header("cookie", &window).send().await.unwrap().json().await.unwrap();
    assert_eq!(kept["authenticated"], true);
}

#[tokio::test]
async fn other_addresses_and_other_pages_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    let cookie = sign_in(&server).await;
    let local = format!("127.0.0.1:{}", server.port);
    let url = format!("http://{local}/api/auth/session");
    let ask = |host: &str, origin: Option<&str>| {
        let call = Client::new().get(&url).header("host", host).header("cookie", &cookie);
        origin.map_or(call.try_clone().unwrap(), |origin| call.header("origin", origin)).send()
    };
    assert_eq!(ask(&local, None).await.unwrap().status(), 200);
    assert_eq!(ask("evil.example", None).await.unwrap().status(), 403);
    assert_eq!(ask(&local, Some("https://evil.example")).await.unwrap().status(), 403);
    // A page of another server on this computer, which the browser would send the cookie for.
    assert_eq!(ask(&local, Some("http://127.0.0.1:3000")).await.unwrap().status(), 403);
    assert!(socket(&server, &cookie, &local, "http://localhost:3000").await.is_err());

    assert_eq!(ask(AWAY, None).await.unwrap().status(), 403);
    server.remote.set(true).await.unwrap();
    assert_eq!(ask(AWAY, None).await.unwrap().status(), 200);
    // The agents' tools are for this computer alone.
    let tools = away(Client::new().post(format!("http://{local}/mcp"))).json(&json!({})).send().await.unwrap();
    assert_eq!(tools.status(), 403);
    server.remote.set(false).await.unwrap();
    assert_eq!(ask(AWAY, None).await.unwrap().status(), 403);
}

#[tokio::test]
async fn a_code_works_once_and_guessing_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    server.remote.set(true).await.unwrap();
    let window = sign_in(&server).await;
    let made = Client::new().post(format!("http://127.0.0.1:{}/api/auth/pairing-token", server.port)).json(&json!({})).send().await.unwrap();
    assert_eq!(made.status(), 401, "only a signed-in device makes codes");

    let once = code(&server, &window).await;
    assert_eq!(trade(&server, &once).await.status(), 200);
    assert_eq!(trade(&server, &once).await.status(), 401);
    let good = code(&server, &window).await;
    for _ in 0..9 {
        assert_eq!(trade(&server, "WRONG").await.status(), 401);
    }
    assert_eq!(trade(&server, &good).await.status(), 429);
    // The window on this computer still signs in.
    sign_in(&server).await;
}

const OWN: &str = "zerux.example.com";

async fn tunnel(server: &zerux_server::Server, status: &str) -> Value {
    for _ in 0..200 {
        let state = server.own_server.state().await.unwrap();
        if state["status"] == status {
            return state;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the tunnel is not {status}: {}", server.own_server.state().await.unwrap());
}

#[tokio::test]
async fn a_device_that_comes_through_the_own_server_waits_to_be_let_in() {
    let dir = tempfile::tempdir().unwrap();
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    let window = sign_in(&server).await;
    server.own_server.set(true, OWN, "zerux@example.com").await.unwrap();
    tunnel(&server, "connected").await;
    let local = format!("http://127.0.0.1:{}", server.port);

    let ask = |code: String| {
        let call = Client::new().post(format!("{local}/api/auth/browser-session")).header("host", OWN).header("origin", format!("https://{OWN}")).header("user-agent", PHONE);
        tokio::spawn(call.json(&json!({ "credential": code, "verificationCode": "4821" })).send())
    };
    let post = |path: &str, body: Value| Client::new().post(format!("{local}/api/auth/{path}")).header("cookie", &window).json(&body).send();
    for let_in in [true, false] {
        let answer = ask(code(&server, &window).await);
        let request = loop {
            let mut ws = socket(&server, &window, &local[7..], &local).await.unwrap();
            let chunk = call(&mut ws, 91, "subscribeAuthAccess", json!({})).await;
            let event = &chunk["values"][0];
            assert_eq!(zerux_protocol::schema::check("subscribeAuthAccess", zerux_protocol::schema::Part::Success, event), Vec::<String>::new());
            if let Some(link) = event["payload"]["pairingLinks"].as_array().unwrap().iter().find(|link| !link["connectDeviceRequest"].is_null()) {
                break link.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        assert_eq!(request["connectDeviceRequest"]["client"]["label"], "iPhone");
        assert_eq!(request["connectDeviceRequest"]["verificationCode"], "4821");
        assert!(!answer.is_finished());
        if let_in {
            let stranger = Client::new().post(format!("{local}/api/auth/connect-devices/approve")).json(&json!({ "pairingLinkId": request["id"] })).send().await.unwrap();
            assert_eq!(stranger.status(), 401);
            let said: Value = post("connect-devices/approve", json!({ "pairingLinkId": request["id"] })).await.unwrap().json().await.unwrap();
            assert_eq!(said["approved"], true);
            assert_eq!(answer.await.unwrap().unwrap().status(), 200);
        } else {
            post("pairing-links/revoke", json!({ "id": request["id"] })).await.unwrap();
            let refused = answer.await.unwrap().unwrap();
            assert!(refused.status() == 500 && refused.headers().get("set-cookie").is_none());
        }
    }
    let state = server.own_server.set(false, OWN, "zerux@example.com").await.unwrap();
    assert_eq!(state["status"], "off");
    let away = Client::new().get(format!("{local}/api/auth/session")).header("host", OWN).send().await.unwrap();
    assert_eq!(away.status(), 403);
}

#[tokio::test]
async fn the_tunnel_comes_back_and_says_what_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    assert!(server.own_server.set(true, "nowhere", "zerux@example.com").await.is_err());
    assert!(server.own_server.set(true, OWN, "example.com").await.is_err());

    std::fs::write(data.join("fake-ssh"), "refuse").unwrap();
    server.own_server.set(true, OWN, "zerux@example.com:2222").await.unwrap();
    let mut state = server.own_server.state().await.unwrap();
    while state["problem"].is_null() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        state = server.own_server.state().await.unwrap();
    }
    assert!(state["problem"].as_str().unwrap().contains("does not accept this computer's key"), "{state}");
    assert!(state["publicKey"].as_str().unwrap().starts_with("ssh-ed25519 "));

    // The connection drops once, then holds.
    std::fs::write(data.join("fake-ssh"), "lost").unwrap();
    while !data.join("fake-ssh-pid").exists() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tunnel(&server, "connected").await;
    let calls = std::fs::read_to_string(data.join("fake-ssh-calls")).unwrap();
    let last = calls.lines().last().unwrap();
    assert!(last.contains("-p 2222") && last.contains(&format!("-R /run/zerux/{OWN}.sock:127.0.0.1:{} zerux@example.com", server.port)), "{last}");

    #[cfg(unix)]
    {
        let pid = std::fs::read_to_string(data.join("fake-ssh-pid")).unwrap();
        let runs = || std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
        assert!(runs());
        server.own_server.set(false, OWN, "").await.unwrap();
        for _ in 0..100 {
            if !runs() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("ssh outlives the tunnel");
    }
}
