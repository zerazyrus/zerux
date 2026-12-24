//! The in-app browser as the UI drives it: tabs and their events, and the web servers that a
//! thread's terminal runs.

mod common;

use std::time::Duration;

use common::*;
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use zerux_protocol::schema::{Part, check};

#[tokio::test]
async fn tabs_open_move_and_close() {
    let (server, _dir) = start().await;
    let mut ws = connect(&server, "").await;
    let mut events = connect(&server, "").await;
    events.send(Message::text(json!({ "_tag": "Request", "id": "1", "tag": "subscribePreviewEvents", "payload": {}, "headers": [] }).to_string())).await.unwrap();
    // Answered after the subscription, which was asked for first on the same socket.
    let ping = ok(&mut connect(&server, "").await, 1, "preview.list", json!({ "threadId": "t" })).await;
    assert_eq!((ping["sessions"].clone(), ping["revision"].clone()), (json!([]), json!(0)));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let tab = ok(&mut ws, 1, "preview.open", json!({ "threadId": "t", "url": "localhost:5173/a" })).await;
    let id = tab["tabId"].as_str().unwrap().to_owned();
    assert_eq!(tab["navStatus"], json!({ "_tag": "Loading", "url": "http://localhost:5173/a", "title": "" }));
    let at = |nav: Value| json!({ "threadId": "t", "tabId": id, "navStatus": nav, "canGoBack": true, "canGoForward": false });
    ok(&mut ws, 2, "preview.reportStatus", at(json!({ "_tag": "Success", "url": "http://localhost:5173/b", "title": "B" }))).await;
    ok(&mut ws, 3, "preview.reportStatus", at(json!({ "_tag": "LoadFailed", "url": "http://localhost:5173/c", "title": "", "code": -102, "description": "Refused" }))).await;
    let sized = ok(&mut ws, 4, "preview.resize", json!({ "threadId": "t", "tabId": id, "viewport": { "_tag": "freeform", "width": 800, "height": 600 } })).await;
    assert_eq!(sized["viewport"]["width"], 800);
    let listed = ok(&mut ws, 5, "preview.list", json!({ "threadId": "t" })).await;
    assert_eq!((listed["sessions"][0]["canGoBack"].clone(), listed["revision"].clone()), (json!(true), json!(4)));
    ok(&mut ws, 6, "preview.close", json!({ "threadId": "t" })).await;

    let mut seen = Vec::new();
    while seen.len() < 5 {
        let frame = next_json(&mut events).await;
        assert_eq!(frame["_tag"], "Chunk", "{frame}");
        for event in frame["values"].as_array().unwrap() {
            assert_eq!(check("subscribePreviewEvents", Part::Success, event), Vec::<String>::new(), "{event}");
            seen.push((event["type"].as_str().unwrap().to_owned(), event["revision"].as_u64().unwrap()));
        }
        events.send(Message::text(json!({ "_tag": "Ack", "requestId": "1" }).to_string())).await.unwrap();
    }
    let seen: Vec<(&str, u64)> = seen.iter().map(|(kind, revision)| (kind.as_str(), *revision)).collect();
    assert_eq!(seen, [("opened", 1), ("navigated", 2), ("failed", 3), ("resized", 4), ("closed", 5)]);

    for (id, tag, payload, error) in [
        (7, "preview.open", json!({ "threadId": "t", "url": "file:///etc/hosts" }), "PreviewInvalidUrlError"),
        (8, "preview.resize", json!({ "threadId": "t", "tabId": "gone", "viewport": { "_tag": "fill" } }), "PreviewSessionLookupError"),
        (9, "preview.stopLocalServer", json!({ "pid": std::process::id(), "port": server.port }), "PreviewStopLocalServerError"),
    ] {
        let reply = call(&mut ws, id, tag, payload).await;
        let failure = &reply["exit"]["cause"][0]["error"];
        assert_eq!(failure["_tag"], error, "{reply}");
        assert_eq!(check(tag, Part::Error, failure), Vec::<String>::new(), "{failure}");
    }
}

/// A server run in a thread's terminal is listed for that thread, and stops when asked; this
/// process's own port, which no thread owns, is not listed.
#[tokio::test]
async fn a_terminals_web_server_is_listed_and_stopped() {
    let (server, dir) = start().await;
    let mut ws = connect(&server, "").await;
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let cwd = dir.path().to_str().unwrap();
    ok(&mut ws, 1, "terminal.open", json!({ "threadId": "t", "terminalId": "term-1", "cwd": cwd, "cols": 80, "rows": 24 })).await;
    ok(&mut ws, 2, "terminal.write", json!({ "threadId": "t", "terminalId": "term-1", "data": format!("python3 -m http.server {free} --bind 127.0.0.1\r") })).await;

    let mut watch = connect(&server, "").await;
    watch.send(Message::text(json!({ "_tag": "Request", "id": "1", "tag": "subscribeDiscoveredLocalServers", "payload": {}, "headers": [] }).to_string())).await.unwrap();
    let mut pid = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        assert!(tokio::time::Instant::now() < deadline);
        let Ok(frame) = tokio::time::timeout(Duration::from_secs(20), next_frame(&mut watch)).await else { panic!("no change seen") };
        for list in frame["values"].as_array().into_iter().flatten() {
            assert_eq!(check("subscribeDiscoveredLocalServers", Part::Success, list), Vec::<String>::new(), "{list}");
            let servers = list["servers"].as_array().unwrap();
            assert!(servers.iter().all(|s| s["port"] != server.port), "{list}");
            let found = servers.iter().find(|s| s["port"] == free);
            if let Some(found) = found {
                assert_eq!(found["terminal"], json!({ "threadId": "t", "terminalId": "term-1" }));
                pid = found["pid"].as_u64();
                ok(&mut ws, 3, "preview.stopLocalServer", json!({ "pid": pid, "port": free })).await;
                assert!(std::net::TcpStream::connect(("127.0.0.1", free)).is_err());
            } else if pid.is_some() {
                return;
            }
        }
        watch.send(Message::text(json!({ "_tag": "Ack", "requestId": "1" }).to_string())).await.unwrap();
    }
}

/// Like `next_json`, for a stream that may stay quiet longer.
async fn next_frame(ws: &mut (impl futures_util::StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin)) -> Value {
    loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            return serde_json::from_str(&text).unwrap();
        }
    }
}
