//! What the server's test files share: a server on a folder of its own, calls as the UI makes
//! them with their replies checked against the UI's schemas, and a thread's stream.
#![allow(dead_code)]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

/// The program that plays an agent or tool. Windows starts it as it does those npm installs, by
/// a `.cmd` file beside the script.
pub fn fake(script: &str) -> String {
    // The app's tests use this file too.
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let server = if package.ends_with("app") { package.with_file_name("crates").join("server") } else { package.to_owned() };
    let path = server.join("tests").join(script);
    let path = if cfg!(windows) { path.with_extension("cmd") } else { path };
    path.to_string_lossy().into_owned()
}

pub async fn start() -> (zerux_server::Server, tempfile::TempDir) {
    // Nothing answers there: tests stay off the network.
    start_with("http://127.0.0.1:9").await
}

/// [`start`] with another computer in place of the ones on the internet.
pub async fn start_with(internet: &str) -> (zerux_server::Server, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html><title>ui</title>").unwrap();
    let server = zerux_server::start(zerux_server::Options {
        ui_dir: ui,
        data_dir: dir.path().join("data"),
        cwd: dir.path().to_path_buf(),
        tools_dir: Some(dir.path().join("tools")),
        downloads_url: Some(internet.into()),
        echo: true,
        tailscale: Some(fake("fake_tailscale.py").into()),
        ssh: Some(fake("fake_ssh.py").into()),
        speech_worker: Some(fake("fake_speech.py").into()),
    })
    .await
    .unwrap();
    (server, dir)
}

/// Trades a fresh pairing token for the session cookie, as the UI's /pair page does.
pub async fn sign_in(server: &zerux_server::Server) -> String {
    let url = server.pairing_url();
    let token = url.rsplit("token=").next().unwrap();
    let base = format!("http://127.0.0.1:{}", server.port);
    let http = reqwest::Client::new();
    let response = http.post(format!("{base}/api/auth/browser-session")).json(&json!({ "credential": token })).send().await.unwrap();
    assert!(response.status().is_success());
    let cookie = response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    // A pairing token works once.
    let again = http.post(format!("{base}/api/auth/browser-session")).json(&json!({ "credential": token })).send().await.unwrap();
    assert_eq!(again.status(), 401);
    let session: Value = http.get(format!("{base}/api/auth/session")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!(session["authenticated"], true);
    // The shell snapshot needs the session; other /api paths are missing endpoints, not UI pages.
    assert_eq!(http.get(format!("{base}/api/orchestration/shell")).send().await.unwrap().status(), 401);
    let shell: Value = http.get(format!("{base}/api/orchestration/shell")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!((shell["schemaVersion"].as_i64(), shell["projects"].is_array()), (Some(2), true));
    assert_eq!(http.get(format!("{base}/api/no-such-endpoint")).send().await.unwrap().status(), 404);
    cookie
}

pub async fn next_json<S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin>(ws: &mut S) -> Value {
    // A large frame comes in parts, each but the last with a mark in front.
    let mut whole = String::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(20), ws.next()).await.unwrap().unwrap().unwrap();
        if let Message::Text(text) = frame {
            whole.push_str(text.trim_start_matches('\u{1e}'));
            if !text.starts_with('\u{1e}') {
                return serde_json::from_str(&whole).unwrap();
            }
        }
    }
}

pub async fn connect(server: &zerux_server::Server, query: &str) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let cookie = sign_in(server).await;
    let mut request = format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=2{query}", server.port).into_client_request().unwrap();
    request.headers_mut().insert("cookie", HeaderValue::from_str(&cookie).unwrap());
    tokio_tungstenite::connect_async(request).await.unwrap().0
}

pub async fn call<S>(ws: &mut S, id: u32, tag: &str, payload: Value) -> Value
where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    let request = json!({ "_tag": "Request", "id": id, "tag": tag, "payload": payload, "headers": [] });
    ws.send(Message::Text(request.to_string().into())).await.unwrap();
    loop {
        let reply = next_json(ws).await;
        // What the server sends by itself after a while without news.
        if reply["_tag"] != "Pong" {
            return reply;
        }
    }
}

/// Reads a thread stream until `done` holds for an item, acknowledging each chunk
/// as the UI does and checking each item against the UI's schema; returns every item read.
pub async fn read_thread<S>(ws: &mut S, done: impl Fn(&Value) -> bool) -> Vec<Value>
where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    use zerux_protocol::schema::{Part, check};
    let mut items = Vec::new();
    loop {
        let reply = next_json(ws).await;
        assert_eq!(reply["_tag"], "Chunk", "{reply}");
        ws.send(Message::Text(json!({ "_tag": "Ack", "requestId": reply["requestId"] }).to_string().into())).await.unwrap();
        for item in reply["values"].as_array().unwrap() {
            assert_eq!(check("orchestration.subscribeThread", Part::Success, item), Vec::<String>::new(), "thread item {item}");
            items.push(item.clone());
            if done(item) {
                return items;
            }
        }
    }
}

pub fn run_completed(item: &Value) -> bool {
    item["event"]["type"] == "run.updated" && item["event"]["payload"]["status"] == "completed"
}

pub fn run_status(status: &'static str) -> impl Fn(&Value) -> bool {
    move |item| item["event"]["type"] == "run.updated" && item["event"]["payload"]["status"] == status
}

/// A call that must succeed, with a reply the UI can decode.
pub async fn ok<S>(ws: &mut S, id: u32, tag: &str, payload: Value) -> Value
where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    use zerux_protocol::schema::{Part, check};
    let reply = call(ws, id, tag, payload).await;
    assert_eq!(reply["exit"]["_tag"], "Success", "{tag}: {reply}");
    let value = reply["exit"]["value"].clone();
    assert_eq!(check(tag, Part::Success, &value), Vec::<String>::new(), "{tag} reply {value}");
    value
}

pub fn checkpointed(item: &Value) -> bool {
    item["event"]["type"] == "run.updated" && item["event"]["payload"]["checkpointId"].is_string() && item["event"]["payload"]["status"] != "rolled_back"
}

pub fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The thread once `done` holds for it.
pub async fn until(ws: &mut Socket, thread: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..600 {
        last = ok(ws, 50, "orchestration.getThreadProjection", json!({ "threadId": thread })).await;
        if done(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{what}: {last}");
}

pub fn run(projection: &Value, at: usize) -> &str {
    projection["runs"][at]["status"].as_str().unwrap_or_default()
}

/// A server with a repository as its project `p1`, and the stand-in Claude.
pub struct Setup {
    pub _server: zerux_server::Server,
    pub _dir: tempfile::TempDir,
    pub root: std::path::PathBuf,
    pub repo: std::path::PathBuf,
    pub ws: Socket,
}

pub async fn setup() -> Setup {
    let (server, dir) = start().await;
    let root = dunce::canonicalize(dir.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-qm", "first"]);
    let mut ws = connect(&server, "").await;
    let claude = json!({ "driver": "claudeAgent", "config": { "binaryPath": fake("fake_claude.py") } });
    let patch = json!({ "providerInstances": { "claudeAgent": claude }, "textGenerationModelSelection": { "instanceId": "claudeAgent", "model": "haiku" } });
    ok(&mut ws, 1, "server.updateSettings", json!({ "patch": patch })).await;
    // Only an agent found signed in is asked for names.
    ok(&mut ws, 1, "server.refreshProviders", json!({})).await;
    ok(&mut ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": repo })).await;
    Setup { _server: server, _dir: dir, root, repo, ws }
}
