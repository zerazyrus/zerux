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
        speech_worker: None,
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
    // Anyone on a hostile network can serve a page under the plain address.
    assert_eq!(ask(AWAY, Some(&format!("https://{AWAY}"))).await.unwrap().status(), 200);
    assert_eq!(ask(AWAY, Some(&format!("http://{AWAY}"))).await.unwrap().status(), 403);
    assert!(socket(&server, &cookie, AWAY, &format!("http://{AWAY}")).await.is_err());

    let phone = pair(&server, &cookie).await;
    let mut held = socket(&server, &phone, AWAY, &format!("https://{AWAY}")).await.unwrap();
    let mut window = socket(&server, &cookie, &local, &format!("http://{local}")).await.unwrap();
    server.remote.set(false).await.unwrap();
    assert_eq!(ask(AWAY, None).await.unwrap().status(), 403);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async { while let Some(Ok(_)) = held.next().await {} }).await;
    assert!(ended.is_ok(), "a socket that is open is cut off too");
    assert!(!devices(&mut window).await.is_empty());
}

#[tokio::test]
async fn a_revoked_device_cannot_come_back_with_a_code_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    server.remote.set(true).await.unwrap();
    let window = sign_in(&server).await;
    let phone = pair(&server, &window).await;
    let made: Value = away(Client::new().post(format!("http://127.0.0.1:{}/api/auth/pairing-token", server.port))).header("cookie", &phone).json(&json!({})).send().await.unwrap().json().await.unwrap();
    let others = code(&server, &window).await;

    let local = format!("127.0.0.1:{}", server.port);
    let mut ws = socket(&server, &window, &local, &format!("http://{local}")).await.unwrap();
    let id = devices(&mut ws).await.iter().find(|device| device["current"] != true).unwrap()["sessionId"].clone();
    let answer = Client::new().post(format!("http://{local}/api/auth/clients/revoke")).header("cookie", &window).json(&json!({ "sessionId": id })).send().await.unwrap();
    assert_eq!(answer.json::<Value>().await.unwrap()["revoked"], true);
    assert_eq!(trade(&server, made["credential"].as_str().unwrap()).await.status(), 401);
    assert_eq!(trade(&server, &others).await.status(), 200);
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
    assert_eq!(trade(&server, "WRONG").await.status(), 429);
    // Whoever guesses does not keep a device with a right code out.
    assert_eq!(trade(&server, &good).await.status(), 200);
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

/// The window of the Zerux on another computer.
const OTHER: &str = "http://127.0.0.1:51234";

fn exchange(server: &zerux_server::Server, host: &str, code: &str, origin: &str) -> RequestBuilder {
    Client::new().post(format!("http://127.0.0.1:{}/oauth/token", server.port)).header("host", host).header("origin", origin).form(&[
        ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
        ("subject_token", code),
        ("subject_token_type", "urn:zerux:params:oauth:token-type:environment-bootstrap"),
        ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
        ("client_label", "Office PC"),
        ("client_device_type", "desktop"),
        ("client_os", "Windows"),
        ("verification_code", "4821"),
    ])
}

async fn by_ticket(server: &zerux_server::Server, ticket: &str, origin: &str) -> Option<Socket> {
    socket_by_ticket(server, "ws?orchestrationProtocol=2&", ticket, origin).await
}

async fn socket_by_ticket(server: &zerux_server::Server, path: &str, ticket: &str, origin: &str) -> Option<Socket> {
    let mut request = format!("ws://127.0.0.1:{}/{path}wsTicket={ticket}", server.port).into_client_request().unwrap();
    for (name, value) in [("host", AWAY), ("origin", origin)] {
        request.headers_mut().insert(name, HeaderValue::from_str(value).unwrap());
    }
    tokio_tungstenite::connect_async(request).await.map(|(ws, _)| ws).ok()
}

#[tokio::test]
async fn another_computer_uses_a_token_from_its_own_page() {
    let dir = tempfile::tempdir().unwrap();
    let token = {
        let server = zerux_server::start(options(dir.path())).await.unwrap();
        server.remote.set(true).await.unwrap();
        let window = sign_in(&server).await;
        let good = code(&server, &window).await;
        let evil = exchange(&server, AWAY, &good, "https://evil.example").send().await.unwrap();
        assert_eq!(evil.status(), 403);
        let answer = exchange(&server, AWAY, &good, OTHER).send().await.unwrap();
        assert_eq!((answer.status().as_u16(), answer.headers()["access-control-allow-origin"].to_str().unwrap()), (200, "*"));
        assert!(answer.headers().get("access-control-allow-credentials").is_none() && answer.headers().get("set-cookie").is_none());
        let answer: Value = answer.json().await.unwrap();
        assert_eq!(answer["token_type"], "Bearer");
        assert_eq!(exchange(&server, AWAY, &good, OTHER).send().await.unwrap().status(), 401);
        answer["access_token"].as_str().unwrap().to_owned()
    };
    // Kept across a restart, and still a token there.
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    server.remote.set(true).await.unwrap();
    let base = format!("http://127.0.0.1:{}", server.port);
    let page = |call: RequestBuilder| call.header("host", AWAY).header("origin", OTHER);

    let asked = page(Client::new().request(reqwest::Method::OPTIONS, format!("{base}/api/orchestration/shell"))).header("access-control-request-headers", "authorization,b3").send().await.unwrap();
    assert_eq!((asked.status().as_u16(), asked.headers()["access-control-allow-headers"].to_str().unwrap()), (204, "authorization,b3"));
    assert!(page(Client::new().get(format!("{base}/.well-known/zerux/environment"))).send().await.unwrap().status().is_success());
    // The cookie of the browser is no use from there, alone or beside a wrong token.
    let phone = pair(&server, &sign_in(&server).await).await;
    let shell = || page(Client::new().get(format!("{base}/api/orchestration/shell")));
    assert_eq!(shell().header("cookie", &phone).send().await.unwrap().status(), 403);
    assert_eq!(shell().header("cookie", &phone).bearer_auth("wrong").send().await.unwrap().status(), 401);
    assert_eq!(shell().bearer_auth(&token).send().await.unwrap().status(), 200);
    let tools = Client::new().post(format!("{base}/mcp")).header("origin", OTHER).bearer_auth(&token).json(&json!({})).send().await.unwrap();
    assert_eq!(tools.status(), 403);

    let ticket = async |token: &str| page(Client::new().post(format!("{base}/api/auth/websocket-ticket/rpc"))).bearer_auth(token).send().await.unwrap();
    assert_eq!(ticket("wrong").await.status(), 401);
    let made: Value = ticket(&token).await.json().await.unwrap();
    let made = made["ticket"].as_str().unwrap();
    assert!(by_ticket(&server, "wrong", OTHER).await.is_none());
    assert!(by_ticket(&server, made, "https://evil.example").await.is_none());
    let mut held = by_ticket(&server, made, OTHER).await.expect("the ticket opens a socket");
    assert!(by_ticket(&server, made, OTHER).await.is_none(), "a ticket works once");
    let voice: Value = page(Client::new().post(format!("{base}/api/auth/websocket-ticket/media"))).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    assert!(socket_by_ticket(&server, "ws/voice?", voice["ticket"].as_str().unwrap(), OTHER).await.is_some());
    assert!(socket_by_ticket(&server, "ws/voice?", "wrong", OTHER).await.is_none());

    let listed = devices(&mut held).await;
    let own = listed.iter().find(|device| device["current"] == true).unwrap();
    assert_eq!((own["client"]["label"].as_str(), own["client"]["os"].as_str(), own["method"].as_str()), (Some("Office PC"), Some("Windows"), Some("bearer-access-token")));
    let unused: Value = ticket(&token).await.json().await.unwrap();
    let window = sign_in(&server).await;
    let revoked = Client::new().post(format!("{base}/api/auth/clients/revoke")).header("cookie", &window).json(&json!({ "sessionId": own["sessionId"] })).send().await.unwrap();
    assert_eq!(revoked.status(), 200);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async { while let Some(Ok(_)) = held.next().await {} }).await;
    assert!(ended.is_ok(), "its socket is closed");
    assert_eq!(shell().bearer_auth(&token).send().await.unwrap().status(), 401);
    assert!(by_ticket(&server, unused["ticket"].as_str().unwrap(), OTHER).await.is_none(), "a ticket ends with its session");
}

#[tokio::test]
async fn another_computer_waits_for_approval_through_the_own_server() {
    let dir = tempfile::tempdir().unwrap();
    let server = zerux_server::start(options(dir.path())).await.unwrap();
    let window = sign_in(&server).await;
    server.own_server.set(true, OWN, "zerux@example.com").await.unwrap();
    tunnel(&server, "connected").await;
    let answer = tokio::spawn(exchange(&server, OWN, &code(&server, &window).await, OTHER).send());
    let local = format!("http://127.0.0.1:{}", server.port);
    let link = loop {
        let mut ws = socket(&server, &window, &local[7..], &local).await.unwrap();
        let chunk = call(&mut ws, 91, "subscribeAuthAccess", json!({})).await;
        let links = chunk["values"][0]["payload"]["pairingLinks"].as_array().unwrap().clone();
        if let Some(link) = links.into_iter().find(|link| !link["connectDeviceRequest"].is_null()) {
            break link;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!((link["connectDeviceRequest"]["client"]["label"].as_str(), link["connectDeviceRequest"]["verificationCode"].as_str()), (Some("Office PC"), Some("4821")));
    assert!(!answer.is_finished());
    Client::new().post(format!("{local}/api/auth/pairing-links/revoke")).header("cookie", &window).json(&json!({ "id": link["id"] })).send().await.unwrap();
    let refused = answer.await.unwrap().unwrap();
    assert_eq!(refused.status(), 500);
    assert!(refused.json::<Value>().await.unwrap()["access_token"].is_null());
}
