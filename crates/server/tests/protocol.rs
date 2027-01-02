mod common;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

use common::*;

#[tokio::test]
async fn socket_needs_a_session_and_the_current_protocol() {
    let (server, _dir) = start().await;
    let url = format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=2", server.port);
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());

    let cookie = sign_in(&server).await;
    let mut old = format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=1", server.port).into_client_request().unwrap();
    old.headers_mut().insert("cookie", HeaderValue::from_str(&cookie).unwrap());
    assert!(tokio_tungstenite::connect_async(old).await.is_err());
}

#[tokio::test]
async fn streams_answer_pings_and_end_on_interrupt() {
    let (server, _dir) = start().await;
    let cookie = sign_in(&server).await;
    let mut request = format!("ws://127.0.0.1:{}/ws?orchestrationProtocol=2", server.port).into_client_request().unwrap();
    request.headers_mut().insert("cookie", HeaderValue::from_str(&cookie).unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();

    let subscribe = json!({ "_tag": "Request", "id": 3, "tag": "orchestration.subscribeShell", "payload": {}, "headers": [] });
    ws.send(Message::Text(subscribe.to_string().into())).await.unwrap();
    let first = next_json(&mut ws).await;
    assert_eq!((first["_tag"].as_str(), first["requestId"].as_i64()), (Some("Chunk"), Some(3)));
    assert_eq!(first["values"][0]["kind"], "snapshot");
    assert_eq!(next_json(&mut ws).await["values"][0]["kind"], "synchronized");

    ws.send(Message::Text(r#"{"_tag":"Ping"}"#.into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await, json!({ "_tag": "Pong" }));

    ws.send(Message::Text(r#"{"_tag":"Interrupt","requestId":3}"#.into())).await.unwrap();
    let exit = next_json(&mut ws).await;
    assert_eq!(exit["_tag"], "Exit");
    assert_eq!(exit["exit"]["cause"][0]["_tag"], "Interrupt");

    let unknown = json!({ "_tag": "Request", "id": 4, "tag": "no.such.method", "payload": {}, "headers": [] });
    ws.send(Message::Text(unknown.to_string().into())).await.unwrap();
    let exit = next_json(&mut ws).await;
    assert_eq!((exit["requestId"].as_i64(), exit["exit"]["cause"][0]["_tag"].as_str()), (Some(4), Some("Die")));
}

#[tokio::test]
async fn keeps_the_port_of_the_last_run_so_the_ui_keeps_its_origin() {
    let dir = tempfile::tempdir().unwrap();
    // Below the ephemeral range: the OS hands out a just-freed ephemeral port again soon, and
    // another test's server would take it.
    let options = || zerux_server::Options { ui_dir: dir.path().into(), data_dir: dir.path().into(), cwd: dir.path().into(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };
    // A port seen free can be taken before the server binds it; only that may move it.
    let mut ports = (20_000 + std::process::id() as u16 % 10_000..40_000).filter(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok()).take(3);
    let (free, _first) = loop {
        let free = ports.next().expect("the remembered port is used when free");
        std::fs::write(dir.path().join("port"), free.to_string()).unwrap();
        let server = zerux_server::start(options()).await.unwrap();
        if server.port == free {
            break (free, server);
        }
    };
    // Taken (here by the first server): a new port, remembered for next time.
    let second = zerux_server::start(options()).await.unwrap();
    assert_ne!(second.port, free);
    assert_eq!(std::fs::read_to_string(dir.path().join("port")).unwrap(), second.port.to_string());
}

/// Every method the server answers, with a payload the UI really sends. Each reply must decode in
/// the UI: it is checked against the schema exported from the UI's contracts.
#[tokio::test]
async fn every_reply_matches_the_ui_contracts() {
    use zerux_protocol::schema::{Part, check, is_stream};
    let (server, dir) = start().await;
    let root = dir.path().to_string_lossy().into_owned();
    let calls = [
        ("server.getConfig", json!({})),
        ("subscribeServerConfig", json!({ "keybindingsOverridesOnly": true, "sparseSettings": true, "environmentThemes": true, "providerCatalogsOnDemand": true, "providerStatusDeltas": true, "discoveryDeltas": true })),
        ("subscribeServerLifecycle", json!({})),
        ("orchestration.subscribeShell", json!({ "afterSequence": 0, "requestCompletionMarker": true, "compactShell": true, "compactIds": true, "acceptShellDeltas": true })),
        ("subscribeProjectClones", json!({})),
        ("subscribeAuthAccess", json!({})),
        ("provider.install.subscribe", json!({ "instanceId": "codex" })),
        ("provider.auth.subscribe", json!({ "instanceId": "codex" })),
        ("server.refreshProviders", json!({ "workspaceSnapshotsOnDemand": true, "omitProviders": true })),
        ("server.reportClientActivity", json!({ "environmentId": "e", "clientId": "c", "clientKind": "web", "visible": true, "focused": true, "recentlyInteracted": true, "appState": "active", "scopes": [], "ttlMs": 120000, "observedAt": "2026-12-22T01:41:07.743Z" })),
        ("preview.reportProfiles", json!({ "profiles": [], "defaultProfileId": "default" })),
        ("scheduledTasks.subscribe", json!({})),
        ("orchestration.getOlderSettledThreads", json!({ "before": { "settledAt": "2026-12-22T00:00:00.000Z" }, "limit": 20 })),
        ("server.getProviderRuntimeModeLimits", json!({ "instanceId": "echo", "cwd": root.clone() })),
        ("filesystem.browse", json!({ "partialPath": format!("{root}/") })),
        ("filesystem.getMetadata", json!({ "paths": [format!("{root}/ui/index.html"), root.clone()] })),
        ("projects.mutate", json!({ "type": "project.create", "commandId": "c1", "projectId": "p1", "title": "Demo", "workspaceRoot": root.clone(), "createWorkspaceRootIfMissing": false })),
        ("projects.mutate", json!({ "type": "project.update", "commandId": "c2", "projectId": "p1", "title": "Renamed", "pinned": true, "projectIcon": { "kind": "monogram", "text": "Zx", "color": "red" } })),
        // The stream again, now with a project in its snapshot.
        ("orchestration.subscribeShell", json!({ "afterSequence": 0, "requestCompletionMarker": true, "compactShell": true, "compactIds": true, "acceptShellDeltas": true })),
        ("projects.listEntries", json!({ "cwd": root.clone(), "directoryPath": "" })),
        ("projects.listEntries", json!({ "cwd": root.clone() })),
        ("projects.readFile", json!({ "cwd": root.clone(), "relativePath": "ui/index.html" })),
        ("projects.readFile", json!({ "cwd": root.clone(), "relativePath": "notes/new.md", "allowMissing": true })),
        ("projects.writeFile", json!({ "cwd": root.clone(), "relativePath": "notes/new.md", "contents": "# Hi\n" })),
        ("projects.searchEntries", json!({ "cwd": root.clone(), "query": "index", "limit": 20 })),
        ("projects.searchContents", json!({ "cwd": root.clone(), "query": "title", "limit": 20, "caseSensitive": false, "wholeWord": true, "useRegex": false })),
        ("projects.listIgnoredFiles", json!({ "cwd": root.clone(), "query": "" })),
        ("projects.mutate", json!({ "type": "project.delete", "commandId": "c3", "projectId": "p1" })),
        // Settings and shortcuts in both wire forms: as changes from the UI's defaults, and whole.
        ("subscribeServerConfig", json!({ "keybindingsOverridesOnly": true, "keybindingsDefaultsDigest": digest("keybindings"), "sparseSettings": true, "settingsDefaultsDigest": digest("settings") })),
        ("server.getSettings", json!({})),
        ("server.updateSettings", json!({ "patch": { "branchNamePrefix": "zx", "storageCleanup": { "worktreeOnMerge": true } }, "sparseResult": true, "settingsDefaultsDigest": digest("settings") })),
        ("server.upsertKeybinding", json!({ "key": "mod+alt+n", "command": "sidebar.toggle", "overridesOnly": true, "keybindingsDefaultsDigest": digest("keybindings") })),
        ("server.upsertKeybinding", json!({ "key": "mod+alt+m", "command": "sidebar.toggle", "replace": { "key": "mod+alt+n", "command": "sidebar.toggle" } })),
        ("subscribeServerConfig", json!({ "sparseSettings": true, "settingsDefaultsDigest": digest("settings") })),
        ("subscribeServerConfig", json!({})),
        ("server.removeKeybinding", json!({ "key": "mod+alt+m", "command": "sidebar.toggle" })),
    ];
    let mut ws = connect(&server, "&ackWindow=4&frameParts=1").await;
    for (id, (tag, payload)) in calls.iter().enumerate() {
        assert_eq!(check(tag, Part::Payload, payload), Vec::<String>::new(), "{tag} test payload");
        let request = json!({ "_tag": "Request", "id": id, "tag": tag, "payload": payload, "headers": [] });
        ws.send(Message::Text(request.to_string().into())).await.unwrap();
        let reply = next_json(&mut ws).await;
        assert_eq!(reply["requestId"], id, "{tag}: {reply}");
        let (part, values) = match (reply["_tag"].as_str(), reply["exit"]["_tag"].as_str()) {
            (Some("Chunk"), _) => (Part::Success, reply["values"].as_array().unwrap().clone()),
            (Some("Exit"), Some("Success")) => (Part::Success, vec![reply["exit"]["value"].clone()]),
            _ => panic!("{tag} failed: {reply}"),
        };
        assert_eq!(reply["_tag"] == "Chunk", is_stream(tag).unwrap(), "{tag}: stream or call");
        for value in &values {
            assert_eq!(check(tag, part, value), Vec::<String>::new(), "{tag} reply {value}");
        }
        if reply["_tag"] == "Chunk" {
            let stop = json!({ "_tag": "Interrupt", "requestId": id });
            ws.send(Message::Text(stop.to_string().into())).await.unwrap();
            // Later chunks of the stream may come before its Exit.
            while next_json(&mut ws).await["_tag"] != "Exit" {}
        }
    }
    // Failures carry the error the UI's schema describes.
    let failing = [
        ("projects.readFile", json!({ "cwd": root.clone(), "relativePath": "../outside" })),
        // The project is gone, so its folder is no longer writable.
        ("projects.writeFile", json!({ "cwd": root.clone(), "relativePath": "x.md", "contents": "" })),
        ("projects.listEntries", json!({ "cwd": format!("{root}/missing") })),
        ("projects.searchEntries", json!({ "cwd": format!("{root}/missing"), "query": "x", "limit": 5 })),
        ("projects.searchContents", json!({ "cwd": format!("{root}/missing"), "query": "x", "limit": 5, "caseSensitive": false, "wholeWord": false, "useRegex": false })),
        ("server.updateSettings", json!({ "patch": { "setModelsHidden": [{ "provider": "codex" }] } })),
        ("shell.openInEditor", json!({ "cwd": format!("{root}/missing"), "editor": "file-manager", "reveal": true })),
    ];
    for (id, (tag, payload)) in failing.iter().enumerate() {
        let id = 100 + id;
        let request = json!({ "_tag": "Request", "id": id, "tag": tag, "payload": payload, "headers": [] });
        ws.send(Message::Text(request.to_string().into())).await.unwrap();
        let reply = next_json(&mut ws).await;
        let cause = &reply["exit"]["cause"][0];
        assert_eq!((reply["exit"]["_tag"].as_str(), cause["_tag"].as_str()), (Some("Failure"), Some("Fail")), "{tag}: {reply}");
        assert_eq!(check(tag, Part::Error, &cause["error"]), Vec::<String>::new(), "{tag} error {cause}");
    }
}

/// The digest of the UI's compiled defaults for `part` (`settings` or `keybindings`).
fn digest(part: &str) -> String {
    let defaults: serde_json::Value = serde_json::from_str(include_str!("../../protocol/schema/defaults.json")).unwrap();
    defaults[part]["digest"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn the_config_stream_sends_each_change_in_the_form_asked_for() {
    use zerux_protocol::schema::{Part, check};
    let (server, _dir) = start().await;
    let mut ws = connect(&server, "").await;
    let subscribe = |id: u32, payload: serde_json::Value| json!({ "_tag": "Request", "id": id, "tag": "subscribeServerConfig", "payload": payload, "headers": [] });
    let sparse = json!({ "sparseSettings": true, "settingsDefaultsDigest": digest("settings"), "keybindingsOverridesOnly": true, "keybindingsDefaultsDigest": digest("keybindings") });
    ws.send(Message::Text(subscribe(1, sparse).to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await["values"][0]["type"], "compactSnapshot");
    // A client with other defaults gets whole settings.
    ws.send(Message::Text(subscribe(2, json!({ "sparseSettings": true, "settingsDefaultsDigest": "other" })).to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await["values"][0]["type"], "snapshot");

    let update = json!({ "_tag": "Request", "id": 3, "tag": "server.updateSettings", "payload": { "patch": { "branchNamePrefix": "zx" } }, "headers": [] });
    ws.send(Message::Text(update.to_string().into())).await.unwrap();
    let mut items = std::collections::HashMap::new();
    while items.len() < 3 {
        let reply = next_json(&mut ws).await;
        let id = reply["requestId"].as_u64().unwrap();
        let item = if reply["_tag"] == "Chunk" { reply["values"][0].clone() } else { reply["exit"].clone() };
        // A check of the agents may end in between and be told too.
        if item["type"] != "providerStatuses" {
            items.insert(id, item);
        }
    }
    assert_eq!(items[&1], json!({ "version": 1, "type": "settingsPatched", "payload": { "set": { "branchNamePrefix": "zx" } } }));
    assert_eq!(items[&2]["type"], "settingsUpdated");
    assert_eq!(items[&2]["payload"]["settings"]["branchNamePrefix"], "zx");
    assert_eq!(items[&3]["value"]["branchNamePrefix"], "zx");
    for id in [1, 2] {
        assert_eq!(check("subscribeServerConfig", Part::Success, &items[&id]), Vec::<String>::new(), "{}", items[&id]);
    }

    // Back to the default: the sparse client is told to reset it.
    let back = json!({ "_tag": "Request", "id": 4, "tag": "server.updateSettings", "payload": { "patch": { "branchNamePrefix": "zerux" } }, "headers": [] });
    ws.send(Message::Text(back.to_string().into())).await.unwrap();
    let mut reset = None;
    while reset.is_none() {
        let reply = next_json(&mut ws).await;
        if reply["requestId"] == 1 && reply["values"][0]["type"] == "settingsPatched" {
            reset = Some(reply["values"][0]["payload"].clone());
        }
    }
    assert_eq!(reset.unwrap(), json!({ "set": {}, "reset": ["branchNamePrefix"] }));

    let shortcut = json!({ "_tag": "Request", "id": 5, "tag": "server.upsertKeybinding", "payload": { "key": "mod+alt+n", "command": "sidebar.toggle" }, "headers": [] });
    ws.send(Message::Text(shortcut.to_string().into())).await.unwrap();
    let mut sent = None;
    while sent.is_none() {
        let reply = next_json(&mut ws).await;
        if reply["requestId"] == 1 && reply["values"][0]["type"] == "keybindingsUpdated" {
            sent = Some(reply["values"][0].clone());
        }
    }
    let sent = sent.unwrap();
    assert_eq!(sent["payload"]["overridesOnly"], true);
    // Only the saved rules travel: the command's other defaults, kept, then the new one.
    let rules = sent["payload"]["keybindings"].as_array().unwrap();
    assert!(rules.iter().all(|r| r["command"] == "sidebar.toggle"), "{rules:?}");
    assert_eq!(rules.last().unwrap()["shortcut"]["key"], "n");
    assert_eq!(check("subscribeServerConfig", Part::Success, &sent), Vec::<String>::new());
}

#[tokio::test]
async fn notifications_get_no_reply_and_discarded_calls_only_an_acknowledgement() {
    let (server, _dir) = start().await;
    let mut ws = connect(&server, "").await;
    let notify = json!({ "_tag": "Request", "id": 1, "tag": "server.getConfig", "payload": {}, "headers": [], "isNotification": true });
    let discard = json!({ "_tag": "Request", "id": 2, "tag": "subscribeServerLifecycle", "payload": {}, "headers": [], "discard": true });
    ws.send(Message::Text(json!([notify, discard]).to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await, json!({ "_tag": "Exit", "requestId": 2, "exit": { "_tag": "Success", "value": null } }));
    ws.send(Message::Text(r#"{"_tag":"Ping"}"#.into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await, json!({ "_tag": "Pong" }));
    // A frame that is not a protocol message is a defect of the connection, not of a request.
    ws.send(Message::Text(r#"{"_tag":"Bogus"}"#.into())).await.unwrap();
    assert_eq!(next_json(&mut ws).await["_tag"], "Defect");
}

/// Adding a project as the UI does: the reply is not what the UI shows; the shell stream is.
/// A command sent again after a lost reply gets its first answer, and a folder belongs to one
/// project at a time.
#[tokio::test]
async fn projects_reach_the_shell_stream_and_commands_answer_once() {
    let (server, dir) = start().await;
    let root = dir.path().join("repo");
    let root_text = root.to_string_lossy().into_owned();
    let mut watcher = connect(&server, "").await;
    let shell = json!({ "afterSequence": 0, "compactShell": true, "acceptShellDeltas": true });
    let first = call(&mut watcher, 1, "orchestration.subscribeShell", shell.clone()).await;
    assert_eq!(first["values"][0]["snapshot"]["projects"], json!([]));
    assert_eq!(next_json(&mut watcher).await["values"][0], json!({ "kind": "synchronized", "throughSequence": 0 }));

    let mut ui = connect(&server, "").await;
    let create = json!({ "type": "project.create", "commandId": "c1", "projectId": "p1", "title": " Repo ", "workspaceRoot": format!("{root_text}/"), "createWorkspaceRootIfMissing": true });
    let created = call(&mut ui, 1, "projects.mutate", create.clone()).await;
    assert_eq!(created["exit"]["value"]["workspaceRoot"], json!(root_text), "{created}");
    assert!(root.is_dir());
    let pushed = next_json(&mut watcher).await;
    assert_eq!(pushed["values"][0]["kind"], "project.updated");
    assert_eq!(pushed["values"][0]["sequence"], 1);
    assert_eq!(pushed["values"][0]["project"]["title"], "Repo");

    // Resent after a lost reply: same answer, nothing new on the stream.
    let again = call(&mut ui, 2, "projects.mutate", create).await;
    assert_eq!(again["exit"]["value"], created["exit"]["value"]);
    let taken = json!({ "type": "project.create", "commandId": "c2", "projectId": "p2", "title": "Twin", "workspaceRoot": root_text });
    let refused = call(&mut ui, 3, "projects.mutate", taken.clone()).await;
    let error = &refused["exit"]["cause"][0]["error"];
    assert_eq!((error["_tag"].as_str(), error["cause"]["_tag"].as_str()), (Some("ProjectMutationError"), Some("ProjectWorkspaceConflictError")), "{refused}");
    // A rejected command stays rejected, even once the folder is free.
    let removed = call(&mut ui, 4, "projects.mutate", json!({ "type": "project.delete", "commandId": "c3", "projectId": "p1" })).await;
    assert_eq!(removed["exit"]["_tag"], "Success", "{removed}");
    assert_eq!(next_json(&mut watcher).await["values"][0], json!({ "kind": "project.removed", "sequence": 2, "projectId": "p1" }));
    assert_eq!(call(&mut ui, 5, "projects.mutate", taken).await["exit"]["_tag"], "Failure");
    let missing = call(&mut ui, 6, "projects.mutate", json!({ "type": "project.create", "commandId": "c4", "projectId": "p3", "title": "Gone", "workspaceRoot": dir.path().join("nope").to_string_lossy() })).await;
    assert_eq!(missing["exit"]["cause"][0]["error"]["message"], "Failed to mutate project.");
    let bad_icon = call(&mut ui, 7, "projects.mutate", json!({ "type": "project.create", "commandId": "c5", "projectId": "p4", "title": "Icon", "workspaceRoot": root_text })).await;
    assert_eq!(bad_icon["exit"]["_tag"], "Success");
    let icon = json!({ "type": "project.update", "commandId": "c6", "projectId": "p4", "projectIcon": { "kind": "monogram", "text": "abc", "color": "red" } });
    let refused = call(&mut ui, 8, "projects.mutate", icon).await;
    assert_eq!(refused["exit"]["cause"][0]["error"]["message"], "Project monograms must contain at most two characters.");

    // A client that saw sequence 2 resumes: the project created since is in the new snapshot.
    let mut late = connect(&server, "").await;
    let resumed = call(&mut late, 1, "orchestration.subscribeShell", json!({ "afterSequence": 2 })).await;
    let projects = &resumed["values"][0]["snapshot"]["projects"];
    assert_eq!((projects.as_array().map(Vec::len), projects[0]["id"].as_str()), (Some(1), Some("p4")));
    assert_eq!(next_json(&mut late).await["values"][0], json!({ "kind": "synchronized", "throughSequence": 3 }));
    // One that is current gets only the marker; one that can load over HTTP is told to.
    let current = call(&mut late, 2, "orchestration.subscribeShell", json!({ "afterSequence": 3 })).await;
    assert_eq!((current["requestId"].as_i64(), &current["values"][0]), (Some(2), &json!({ "kind": "synchronized", "throughSequence": 3 })));
    let fallback = call(&mut late, 3, "orchestration.subscribeShell", json!({ "afterSequence": 1, "httpSnapshotFallback": true })).await;
    assert_eq!(fallback["values"][0], json!({ "kind": "snapshot-required" }));
}

/// A chat as the UI drives it, answered by the Echo agent: launch with a first message, stream
/// the reply, send another, and find it all again after a restart.
#[tokio::test]
async fn a_thread_streams_its_reply_and_survives_a_restart() {
    use zerux_protocol::schema::{Part, check};
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let options = || zerux_server::Options { ui_dir: ui.clone(), data_dir: dir.path().join("data"), cwd: dir.path().to_path_buf(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };
    let root = dir.path().to_string_lossy().into_owned();
    let model = json!({ "instanceId": "echo", "model": "echo" });

    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let created = call(&mut ui_ws, 1, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": root })).await;
    assert_eq!(created["exit"]["_tag"], "Success", "{created}");

    let launch = json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Hello", "modelSelection": model,
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": "xin chào bạn", "attachments": [] },
    });
    assert_eq!(check("orchestration.launchThread", Part::Payload, &launch), Vec::<String>::new());
    // Watching from before the launch, so every event of the reply arrives on the stream.
    let mut watcher = connect(&server, "").await;
    let subscribe = json!({ "threadId": "t1", "afterSequence": 0 });
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": subscribe, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    let launched = call(&mut ui_ws, 2, "orchestration.launchThread", launch.clone()).await;
    let value = &launched["exit"]["value"];
    assert_eq!(check("orchestration.launchThread", Part::Success, value), Vec::<String>::new(), "{launched}");
    assert_eq!(value["threadId"], "t1");

    let items = read_thread(&mut watcher, run_completed).await;
    let streamed: String = items
        .iter()
        .filter(|item| item["event"]["type"] == "turn-item.updated" && item["event"]["payload"]["type"] == "assistant_message")
        .filter_map(|item| item["event"]["payload"]["text"].as_str())
        .last()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(streamed, "Echo: xin chào bạn");

    // A launch sent again after a lost reply opens the same thread and starts nothing new.
    let again = call(&mut ui_ws, 3, "orchestration.launchThread", launch).await;
    assert_eq!((again["exit"]["value"]["threadId"].as_str(), again["exit"]["value"]["resumed"].as_bool()), (Some("t1"), Some(true)));

    let message = json!({
        "type": "message.dispatch", "commandId": "d1", "threadId": "t1", "messageId": "m2", "text": "lần hai",
        "attachments": [], "dispatchMode": { "type": "start_immediately" }, "modelSelection": model,
        "runtimeMode": "full-access", "interactionMode": "default",
    });
    let sent = call(&mut ui_ws, 4, "orchestration.dispatchCommand", message).await;
    assert_eq!(check("orchestration.dispatchCommand", Part::Success, &sent["exit"]["value"]), Vec::<String>::new(), "{sent}");
    read_thread(&mut watcher, run_completed).await;

    let projection = call(&mut ui_ws, 5, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    let projection = &projection["exit"]["value"];
    assert_eq!(check("orchestration.getThreadProjection", Part::Success, projection), Vec::<String>::new());
    let texts = |projection: &Value| -> Vec<String> {
        projection["visibleTurnItems"].as_array().unwrap().iter().filter_map(|row| row["item"]["text"].as_str().map(str::to_owned)).collect()
    };
    let before = texts(projection);
    assert_eq!(before, ["xin chào bạn", "Echo: xin chào bạn", "lần hai", "Echo: lần hai"]);
    drop((ui_ws, watcher));
    drop(server);

    // Restarted: the sidebar lists the thread and its history is all there.
    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let shell = call(&mut ui_ws, 1, "orchestration.subscribeShell", json!({})).await;
    assert_eq!(shell["values"][0]["snapshot"]["threads"][0]["id"], "t1", "{shell}");
    ui_ws.send(Message::Text(json!({ "_tag": "Interrupt", "requestId": 1 }).to_string().into())).await.unwrap();
    while next_json(&mut ui_ws).await["_tag"] != "Exit" {}
    let reloaded = call(&mut ui_ws, 2, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    assert_eq!(texts(&reloaded["exit"]["value"]), before);
    let snapshot = call(&mut ui_ws, 6, "orchestration.subscribeThread", json!({ "threadId": "t1" })).await;
    assert_eq!(snapshot["values"][0]["kind"], "snapshot", "{snapshot}");
    assert_eq!(texts(&snapshot["values"][0]["projection"]), before);
    let stop = json!({ "_tag": "Interrupt", "requestId": 6 });
    ui_ws.send(Message::Text(stop.to_string().into())).await.unwrap();
    while next_json(&mut ui_ws).await["_tag"] != "Exit" {}

    // A project with threads goes only when forced, taking its threads with it.
    let delete = json!({ "type": "project.delete", "commandId": "x1", "projectId": "p1" });
    let refused = call(&mut ui_ws, 3, "projects.mutate", delete).await;
    let error = &refused["exit"]["cause"][0]["error"];
    assert_eq!(error["cause"]["_tag"], "ProjectNotEmptyError", "{refused}");
    assert_eq!(check("projects.mutate", Part::Error, error), Vec::<String>::new());
    let forced = call(&mut ui_ws, 4, "projects.mutate", json!({ "type": "project.delete", "commandId": "x2", "projectId": "p1", "force": true })).await;
    assert_eq!(forced["exit"]["_tag"], "Success", "{forced}");
    // A deleted thread keeps its record, marked deleted, and leaves the sidebar.
    let gone = call(&mut ui_ws, 5, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    assert!(gone["exit"]["value"]["thread"]["deletedAt"].is_string(), "{gone}");
    let shell = call(&mut ui_ws, 7, "orchestration.subscribeShell", json!({})).await;
    assert_eq!(shell["values"][0]["snapshot"]["threads"], json!([]), "{shell}");
}

/// A chat with Codex, played by a scripted `codex app-server` (`fake_codex.py`): the provider
/// entry, an answer streamed from the project folder, an approval answered from the UI, a Stop
/// mid-turn, and the same Codex thread resumed after a restart.
#[tokio::test]
async fn a_codex_thread_answers_asks_for_approval_and_stops() {
    use zerux_protocol::schema::{Part, check};
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let fake = common::fake("fake_codex.py");
    let settings = json!({ "providerInstances": { "codex": { "driver": "codex", "config": { "binaryPath": fake } } } });
    std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
    let options = || zerux_server::Options { ui_dir: ui.clone(), data_dir: data.clone(), cwd: dir.path().to_path_buf(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };
    let root = dir.path().to_string_lossy().into_owned();
    let model = json!({ "instanceId": "codex", "model": "fake-1", "options": [{ "id": "reasoningEffort", "value": "low" }] });

    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let refreshed = call(&mut ui_ws, 1, "server.refreshProviders", json!({})).await;
    let value = &refreshed["exit"]["value"];
    assert_eq!(check("server.refreshProviders", Part::Success, value), Vec::<String>::new(), "{refreshed}");
    let codex = &value["providers"][0];
    assert_eq!((codex["status"].as_str(), codex["version"].as_str(), codex["auth"]["label"].as_str()), (Some("ready"), Some("9.9.9"), Some("OpenAI API Key")), "{codex}");
    assert_eq!(codex["models"][0]["slug"], "fake-1");

    call(&mut ui_ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": root })).await;
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1", "afterSequence": 0 }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    let launch = json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Hi", "modelSelection": model,
        "runtimeMode": "approval-required", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": "xin chào", "attachments": [] },
    });
    let launched = call(&mut ui_ws, 3, "orchestration.launchThread", launch).await;
    assert_eq!(launched["exit"]["_tag"], "Success", "{launched}");
    read_thread(&mut watcher, run_completed).await;

    let message = |id: &str, text: &str| {
        json!({
            "type": "message.dispatch", "commandId": id, "threadId": "t1", "messageId": format!("m-{id}"), "text": text,
            "attachments": [], "dispatchMode": { "type": "start_immediately" }, "modelSelection": model,
            "runtimeMode": "approval-required", "interactionMode": "default",
        })
    };
    // An approval: the UI sees a pending request, answers it, and Codex goes on.
    call(&mut ui_ws, 4, "orchestration.dispatchCommand", message("d1", "approve it")).await;
    let asked = read_thread(&mut watcher, |item| item["event"]["type"] == "runtime-request.updated").await;
    let request = &asked.last().unwrap()["event"]["payload"];
    assert_eq!((request["kind"].as_str(), request["status"].as_str()), (Some("command"), Some("pending")));
    let shell = call(&mut ui_ws, 5, "orchestration.subscribeShell", json!({})).await;
    let row = &shell["values"][0]["snapshot"]["threads"][0];
    assert_eq!(row["pendingRuntimeRequest"]["id"], request["id"], "{shell}");
    ui_ws.send(Message::Text(json!({ "_tag": "Interrupt", "requestId": 5 }).to_string().into())).await.unwrap();
    while next_json(&mut ui_ws).await["_tag"] != "Exit" {}
    let respond = json!({ "type": "runtime-request.respond", "commandId": "r1", "threadId": "t1", "requestId": request["id"], "decision": "accept" });
    assert_eq!(check("orchestration.dispatchCommand", Part::Payload, &respond), Vec::<String>::new());
    let answered = call(&mut ui_ws, 6, "orchestration.dispatchCommand", respond.clone()).await;
    assert_eq!(answered["exit"]["_tag"], "Success", "{answered}");
    read_thread(&mut watcher, run_completed).await;
    // Answered once: Codex no longer waits on it.
    let respond_again = json!({ "type": "runtime-request.respond", "commandId": "r2", "threadId": "t1", "requestId": request["id"], "decision": "accept" });
    let again = call(&mut ui_ws, 7, "orchestration.dispatchCommand", respond_again).await;
    assert_eq!(again["exit"]["_tag"], "Failure", "{again}");

    // Stop mid-turn: the run ends interrupted, and the next message goes to the same thread.
    call(&mut ui_ws, 8, "orchestration.dispatchCommand", message("d2", "hold on")).await;
    read_thread(&mut watcher, run_status("running")).await;
    let stop = json!({ "type": "thread.stop", "commandId": "s1", "threadId": "t1" });
    call(&mut ui_ws, 9, "orchestration.dispatchCommand", stop).await;
    read_thread(&mut watcher, run_status("interrupted")).await;
    call(&mut ui_ws, 10, "orchestration.dispatchCommand", message("d3", "after stop")).await;
    read_thread(&mut watcher, run_completed).await;

    let projection = call(&mut ui_ws, 11, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    let projection = &projection["exit"]["value"];
    assert_eq!(check("orchestration.getThreadProjection", Part::Success, projection), Vec::<String>::new());
    let rows = |projection: &Value| -> Vec<String> {
        projection["visibleTurnItems"].as_array().unwrap().iter().map(|row| {
            let item = &row["item"];
            format!("{} {} {}", item["type"].as_str().unwrap(), item["status"].as_str().unwrap(), item["text"].as_str().or(item["input"].as_str()).or(item["prompt"].as_str()).unwrap_or(""))
        }).collect()
    };
    let before = rows(projection);
    assert_eq!(before, [
        "user_message completed xin chào".to_owned(),
        format!("assistant_message completed Codex: xin chào @ {root}"),
        "user_message completed approve it".to_owned(),
        "approval_request completed touch x".to_owned(),
        "command_execution completed touch x".to_owned(),
        format!("assistant_message completed Codex: approve it (accept) @ {root}"),
        "user_message completed hold on".to_owned(),
        "user_message completed after stop".to_owned(),
        format!("assistant_message completed Codex: after stop @ {root}"),
    ]);
    let native: Vec<&str> = projection["providerThreads"].as_array().unwrap().iter().map(|p| p["nativeThreadRef"]["nativeId"].as_str().unwrap()).collect();
    assert_eq!(native, ["ct1"]);
    assert_eq!(projection["runtimeRequests"][0]["decision"], "accept");
    drop((ui_ws, watcher));
    drop(server);

    // Restarted: a new Codex process resumes the thread's Codex thread.
    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1" }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    call(&mut ui_ws, 1, "orchestration.dispatchCommand", message("d4", "again")).await;
    read_thread(&mut watcher, run_completed).await;
    let projection = call(&mut ui_ws, 2, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    let projection = &projection["exit"]["value"];
    assert_eq!(rows(projection).last().unwrap(), &format!("assistant_message completed Codex: again @ {root}"));
    assert_eq!(projection["providerThreads"].as_array().unwrap().len(), 1);

    // Signing in with an API key: the flow asks for the key, Codex takes it, the flow succeeds.
    let mut flows = connect(&server, "").await;
    let subscribe = json!({ "_tag": "Request", "id": 1, "tag": "provider.auth.subscribe", "payload": { "instanceId": "codex" }, "headers": [] });
    flows.send(Message::Text(subscribe.to_string().into())).await.unwrap();
    let mut next_flow = async || {
        let reply = next_json(&mut flows).await;
        flows.send(Message::Text(json!({ "_tag": "Ack", "requestId": 1 }).to_string().into())).await.unwrap();
        let flow = reply["values"][0].clone();
        assert_eq!(check("provider.auth.subscribe", Part::Success, &flow), Vec::<String>::new(), "{flow}");
        flow
    };
    assert_eq!(next_flow().await["phase"], "idle");
    let started = call(&mut ui_ws, 3, "provider.auth.start", json!({ "instanceId": "codex", "methodId": "apiKey" })).await;
    let flow_id = started["exit"]["value"]["flowId"].clone();
    assert_eq!(started["exit"]["value"]["phase"], "starting", "{started}");
    let waiting = loop {
        let flow = next_flow().await;
        if flow["phase"] == "waiting" {
            break flow;
        }
    };
    assert_eq!(waiting["interaction"]["type"], "credentials");
    let respond = json!({ "instanceId": "codex", "flowId": flow_id, "interactionId": "apiKey", "response": { "type": "credentials", "values": { "apiKey": "sk-test" } } });
    let responded = call(&mut ui_ws, 4, "provider.auth.respond", respond).await;
    assert_eq!(responded["exit"]["_tag"], "Success", "{responded}");
    while next_flow().await["phase"] != "succeeded" {}
}

/// A chat with Claude, played by a scripted `claude` CLI (`fake_claude.py`): the provider entry
/// from `initialize`, an answer streamed from the project folder, an approval answered from the
/// UI, a Stop mid-turn, the session resumed after a restart and replaced once it is gone, and
/// signing in with a pasted code.
#[tokio::test]
async fn a_claude_thread_answers_asks_for_approval_and_stops() {
    use zerux_protocol::schema::{Part, check};
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    let data = dir.path().join("data");
    let project = dir.path().join("project");
    for folder in [&ui, &data, &project] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let fake = common::fake("fake_claude.py");
    // Without guesses the CLI ends with each turn, so each run opens the session again.
    let settings = json!({ "promptSuggestionsEnabled": false, "providerInstances": { "claudeAgent": { "driver": "claudeAgent", "config": { "binaryPath": fake } } } });
    std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
    let options = || zerux_server::Options { ui_dir: ui.clone(), data_dir: data.clone(), cwd: dir.path().to_path_buf(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };
    // Resolved, as the CLI's working folder reports it (`/var` is a link on macOS).
    let project = dunce::canonicalize(project).unwrap();
    let root = project.to_string_lossy().into_owned();
    let model = json!({ "instanceId": "claudeAgent", "model": "default", "options": [{ "id": "effort", "value": "high" }] });

    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let refreshed = call(&mut ui_ws, 1, "server.refreshProviders", json!({})).await;
    let value = &refreshed["exit"]["value"];
    assert_eq!(check("server.refreshProviders", Part::Success, value), Vec::<String>::new(), "{refreshed}");
    let claude = value["providers"].as_array().unwrap().iter().find(|p| p["instanceId"] == "claudeAgent").unwrap();
    assert_eq!((claude["status"].as_str(), claude["version"].as_str(), claude["auth"]["label"].as_str()), (Some("ready"), Some("9.9.9"), Some("Claude Pro Subscription")), "{claude}");
    assert_eq!(claude["models"][0]["slug"], "default");

    call(&mut ui_ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": root })).await;
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1", "afterSequence": 0 }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    let launch = json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Hi", "modelSelection": model,
        "runtimeMode": "approval-required", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": "xin chào", "attachments": [] },
    });
    let launched = call(&mut ui_ws, 3, "orchestration.launchThread", launch).await;
    assert_eq!(launched["exit"]["_tag"], "Success", "{launched}");
    read_thread(&mut watcher, run_completed).await;

    let message = |id: &str, text: &str| {
        json!({
            "type": "message.dispatch", "commandId": id, "threadId": "t1", "messageId": format!("m-{id}"), "text": text,
            "attachments": [], "dispatchMode": { "type": "start_immediately" }, "modelSelection": model,
            "runtimeMode": "approval-required", "interactionMode": "default",
        })
    };
    // An approval: the UI sees a pending request, answers it, and Claude goes on.
    call(&mut ui_ws, 4, "orchestration.dispatchCommand", message("d1", "approve it")).await;
    let asked = read_thread(&mut watcher, |item| item["event"]["type"] == "runtime-request.updated").await;
    let request = &asked.last().unwrap()["event"]["payload"];
    assert_eq!((request["kind"].as_str(), request["status"].as_str()), (Some("command"), Some("pending")));
    let respond = json!({ "type": "runtime-request.respond", "commandId": "r1", "threadId": "t1", "requestId": request["id"], "decision": "accept" });
    let answered = call(&mut ui_ws, 5, "orchestration.dispatchCommand", respond).await;
    assert_eq!(answered["exit"]["_tag"], "Success", "{answered}");
    read_thread(&mut watcher, run_completed).await;
    let respond_again = json!({ "type": "runtime-request.respond", "commandId": "r2", "threadId": "t1", "requestId": request["id"], "decision": "accept" });
    let again = call(&mut ui_ws, 6, "orchestration.dispatchCommand", respond_again).await;
    assert_eq!(again["exit"]["_tag"], "Failure", "{again}");

    // Stop mid-turn: the run ends interrupted, and the next message continues the session.
    call(&mut ui_ws, 7, "orchestration.dispatchCommand", message("d2", "hold on")).await;
    read_thread(&mut watcher, run_status("running")).await;
    call(&mut ui_ws, 8, "orchestration.dispatchCommand", json!({ "type": "thread.stop", "commandId": "s1", "threadId": "t1" })).await;
    read_thread(&mut watcher, run_status("interrupted")).await;
    call(&mut ui_ws, 9, "orchestration.dispatchCommand", message("d3", "after stop")).await;
    read_thread(&mut watcher, run_completed).await;

    let projection = call(&mut ui_ws, 10, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    let projection = &projection["exit"]["value"];
    assert_eq!(check("orchestration.getThreadProjection", Part::Success, projection), Vec::<String>::new());
    let rows = |projection: &Value| -> Vec<String> {
        projection["visibleTurnItems"].as_array().unwrap().iter().map(|row| {
            let item = &row["item"];
            format!("{} {} {}", item["type"].as_str().unwrap(), item["status"].as_str().unwrap(), item["text"].as_str().or(item["input"].as_str()).or(item["prompt"].as_str()).unwrap_or(""))
        }).collect()
    };
    assert_eq!(rows(projection), [
        "user_message completed xin chào".to_owned(),
        format!("assistant_message completed Claude: xin chào @ {root}"),
        "user_message completed approve it".to_owned(),
        "command_execution completed touch x".to_owned(),
        "approval_request completed touch x".to_owned(),
        format!("assistant_message completed Claude: approve it (allow) @ {root}"),
        "user_message completed hold on".to_owned(),
        "user_message completed after stop".to_owned(),
        format!("assistant_message completed Claude: after stop @ {root}"),
    ]);
    // Every run continued the one Claude session.
    let sessions = || std::fs::read_to_string(project.join(".fake-claude-sessions")).unwrap().lines().map(str::to_owned).collect::<Vec<_>>();
    let native = |projection: &Value| -> Vec<String> {
        projection["providerThreads"].as_array().unwrap().iter().map(|p| p["nativeThreadRef"]["nativeId"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(native(projection), sessions());
    // Four runs: the launch, "approve it", "hold on", "after stop".
    assert_eq!(projection["providerThreads"][0]["lastRunOrdinal"], 4);
    drop((ui_ws, watcher));
    drop(server);

    // Restarted: the next run resumes the same session; once the CLI has lost it, a new one starts.
    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1" }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    call(&mut ui_ws, 1, "orchestration.dispatchCommand", message("d4", "again")).await;
    read_thread(&mut watcher, run_completed).await;
    assert_eq!(sessions().len(), 1);
    std::fs::remove_file(project.join(".fake-claude-sessions")).unwrap();
    call(&mut ui_ws, 2, "orchestration.dispatchCommand", message("d5", "fresh")).await;
    read_thread(&mut watcher, run_completed).await;
    let projection = call(&mut ui_ws, 3, "orchestration.getThreadProjection", json!({ "threadId": "t1" })).await;
    let projection = &projection["exit"]["value"];
    assert_eq!(rows(projection)[rows(projection).len() - 3..], [
        format!("assistant_message completed Claude: again @ {root}"),
        "user_message completed fresh".to_owned(),
        format!("assistant_message completed Claude: fresh @ {root}"),
    ]);
    assert_eq!(native(projection).len(), 2);
    assert_eq!(native(projection)[1], sessions()[0]);

    // Signing in: the link the CLI hands to `BROWSER` is shown, the pasted code goes to the CLI.
    let mut flows = connect(&server, "").await;
    let subscribe = json!({ "_tag": "Request", "id": 1, "tag": "provider.auth.subscribe", "payload": { "instanceId": "claudeAgent" }, "headers": [] });
    flows.send(Message::Text(subscribe.to_string().into())).await.unwrap();
    let mut next_flow = async || {
        let reply = next_json(&mut flows).await;
        flows.send(Message::Text(json!({ "_tag": "Ack", "requestId": 1 }).to_string().into())).await.unwrap();
        let flow = reply["values"][0].clone();
        assert_eq!(check("provider.auth.subscribe", Part::Success, &flow), Vec::<String>::new(), "{flow}");
        flow
    };
    assert_eq!(next_flow().await["phase"], "idle");
    let started = call(&mut ui_ws, 4, "provider.auth.start", json!({ "instanceId": "claudeAgent", "methodId": "claudeai" })).await;
    let flow_id = started["exit"]["value"]["flowId"].clone();
    assert_eq!(started["exit"]["value"]["phase"], "starting", "{started}");
    let waiting = loop {
        let flow = next_flow().await;
        if flow["phase"] == "waiting" {
            break flow;
        }
    };
    assert_eq!(waiting["authorizationUrl"], "https://claude.ai/oauth/authorize?fake=1");
    assert_eq!((waiting["interaction"]["type"].as_str(), waiting["interaction"]["callbackKind"].as_str()), (Some("browser"), Some("code")));
    let complete = json!({ "instanceId": "claudeAgent", "flowId": flow_id, "callbackUrl": "good-code" });
    assert_eq!(check("provider.auth.complete", Part::Payload, &complete), Vec::<String>::new());
    let completed = call(&mut ui_ws, 5, "provider.auth.complete", complete).await;
    assert_eq!(completed["exit"]["_tag"], "Success", "{completed}");
    while next_flow().await["phase"] != "succeeded" {}
}

/// Reads one terminal stream until `done` holds for an item, acknowledging each chunk and
/// checking each item against the UI's schema for `method`.
async fn read_terminal<S>(ws: &mut S, method: &str, done: impl Fn(&Value) -> bool) -> Vec<Value>
where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    use zerux_protocol::schema::{Part, check};
    let mut items = Vec::new();
    loop {
        let Ok(reply) = tokio::time::timeout(Duration::from_secs(15), next_json(ws)).await else { panic!("{method} went quiet after {}", json!(items)) };
        if reply["_tag"] == "Exit" {
            assert_eq!(reply["exit"]["_tag"], "Success", "{reply}");
            return items;
        }
        assert_eq!(reply["_tag"], "Chunk", "{reply}");
        ws.send(Message::Text(json!({ "_tag": "Ack", "requestId": reply["requestId"] }).to_string().into())).await.unwrap();
        for item in reply["values"].as_array().unwrap() {
            assert_eq!(check(method, Part::Success, item), Vec::<String>::new(), "{method} item {item}");
            items.push(item.clone());
            if done(item) {
                return items;
            }
        }
    }
}

fn output_of(items: &[Value]) -> String {
    items.iter().filter(|i| i["type"] == "output").filter_map(|i| i["data"].as_str()).collect()
}

/// A terminal as the UI drives it: attach opens a shell, typed commands echo through the
/// stream, a second viewer sees the same terminal, clear and close reach every viewer, and a
/// terminal opened again after a restart shows its earlier output above a new shell.
#[tokio::test]
async fn a_terminal_runs_a_shell_and_keeps_its_history() {
    let dir = tempfile::tempdir().unwrap();
    let ui = dir.path().join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let options = || zerux_server::Options { ui_dir: ui.clone(), data_dir: dir.path().join("data"), cwd: dir.path().to_path_buf(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };
    let root = dunce::canonicalize(dir.path()).unwrap().to_string_lossy().into_owned();
    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let mut meta = connect(&server, "").await;

    let request = json!({ "_tag": "Request", "id": 1, "tag": "subscribeTerminalMetadata", "payload": {}, "headers": [] });
    meta.send(Message::Text(request.to_string().into())).await.unwrap();
    let first = read_terminal(&mut meta, "subscribeTerminalMetadata", |_| true).await;
    assert_eq!(first[0]["terminals"], json!([]), "{first:?}");

    let missing = call(&mut ui_ws, 1, "terminal.observe", json!({ "threadId": "t", "terminalId": "term-1" })).await;
    assert_eq!(missing["exit"]["cause"][0]["error"]["_tag"], "TerminalSessionLookupError", "{missing}");
    let nowhere = call(&mut ui_ws, 2, "terminal.open", json!({ "threadId": "t", "terminalId": "term-1", "cwd": format!("{root}/nope") })).await;
    assert_eq!(nowhere["exit"]["cause"][0]["error"]["_tag"], "TerminalCwdNotFoundError", "{nowhere}");

    let attach = json!({ "threadId": "t", "terminalId": "term-1", "cwd": root, "cols": 100, "rows": 30, "supportsSnapshotSequenceState": true, "maxHistoryBytes": 524288 });
    let request = json!({ "_tag": "Request", "id": 3, "tag": "terminal.attach", "payload": attach, "headers": [] });
    ui_ws.send(Message::Text(request.to_string().into())).await.unwrap();
    let items = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "snapshot").await;
    let snapshot = &items[0]["snapshot"];
    assert_eq!((snapshot["status"].as_str(), snapshot["label"].as_str(), snapshot["cols"].as_u64()), (Some("running"), Some("Terminal 1"), Some(100)), "{snapshot}");
    let pid = snapshot["pid"].as_u64().unwrap();
    let upsert = read_terminal(&mut meta, "subscribeTerminalMetadata", |i| i["type"] == "upsert").await;
    assert_eq!(upsert[0]["terminal"]["status"], "running", "{upsert:?}");
    let mut meta = connect(&server, "").await;

    // Writes go to the shell; a stale pid is refused.
    let mut other = connect(&server, "").await;
    let write = json!({ "threadId": "t", "terminalId": "term-1", "data": "echo zerux-ok-$((6*7))\r", "expectedPid": pid });
    assert_eq!(call(&mut other, 1, "terminal.write", write).await["exit"]["_tag"], "Success");
    let items = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "output" && output_of(std::slice::from_ref(i)).contains("zerux-ok-42")).await;
    assert!(output_of(&items).contains("zerux-ok-42"));
    // Keys reach the shell in the order they were typed, though no write waits for the one before.
    let mut typist = connect(&server, "").await;
    let typed = "qwertyuiopasdfghjklzxcvbnm0123456789".repeat(3);
    for (id, key) in format!("echo {typed}\r").chars().enumerate() {
        let request = json!({ "_tag": "Request", "id": id, "tag": "terminal.write", "payload": { "threadId": "t", "terminalId": "term-1", "data": key }, "headers": [] });
        typist.send(Message::Text(request.to_string().into())).await.unwrap();
    }
    let items = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "output" && output_of(std::slice::from_ref(i)).contains('\n')).await;
    let mut shown = output_of(&items);
    while !shown.contains(&typed[..36]) {
        shown += &output_of(&read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "output").await);
    }
    let stale = call(&mut other, 2, "terminal.write", json!({ "threadId": "t", "terminalId": "term-1", "data": "x", "expectedPid": pid + 100000 })).await;
    assert_eq!(stale["exit"]["cause"][0]["error"]["_tag"], "TerminalProcessChangedError", "{stale}");

    // A second viewer gets the history so far, then live output.
    let request = json!({ "_tag": "Request", "id": 3, "tag": "terminal.observe", "payload": { "threadId": "t", "terminalId": "term-1" }, "headers": [] });
    other.send(Message::Text(request.to_string().into())).await.unwrap();
    let seen = read_terminal(&mut other, "terminal.observe", |i| i["type"] == "snapshot").await;
    assert!(seen[0]["snapshot"]["history"].as_str().unwrap().contains("zerux-ok-42"));

    assert_eq!(call(&mut meta, 2, "terminal.resize", json!({ "threadId": "t", "terminalId": "term-1", "cols": 120, "rows": 40 })).await["exit"]["_tag"], "Success");
    let resized = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "activity").await;
    assert_eq!(resized.last().unwrap()["cols"], 120);
    // A running program shows in the label.
    let (command, program) = if cfg!(windows) { ("ping -n 30 127.0.0.1\r", "ping") } else { ("sleep 30\r", "sleep") };
    let sleep = json!({ "threadId": "t", "terminalId": "term-1", "data": command });
    assert_eq!(call(&mut meta, 3, "terminal.write", sleep).await["exit"]["_tag"], "Success");
    let busy = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "activity" && i["hasRunningSubprocess"] == true).await;
    assert_eq!(busy.last().unwrap()["label"], program);
    let interrupt = json!({ "threadId": "t", "terminalId": "term-1", "data": "\u{3}" });
    assert_eq!(call(&mut meta, 4, "terminal.write", interrupt).await["exit"]["_tag"], "Success");
    let mut idle = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "activity" && i["hasRunningSubprocess"] == false).await;
    // PowerShell drops what is typed between Ctrl+C and its next prompt.
    while cfg!(windows) && !output_of(&idle).contains("> ") {
        idle.extend(read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "output").await);
    }
    let write = json!({ "threadId": "t", "terminalId": "term-1", "data": "echo after-$((1+1))\r" });
    assert_eq!(call(&mut meta, 4, "terminal.write", write).await["exit"]["_tag"], "Success");
    read_terminal(&mut ui_ws, "terminal.attach", |i| output_of(std::slice::from_ref(i)).contains("after-2")).await;

    assert_eq!(call(&mut meta, 5, "terminal.clear", json!({ "threadId": "t", "terminalId": "term-1" })).await["exit"]["_tag"], "Success");
    read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "cleared").await;
    let write = json!({ "threadId": "t", "terminalId": "term-1", "data": "echo kept-$((2+3))\r" });
    assert_eq!(call(&mut meta, 6, "terminal.write", write).await["exit"]["_tag"], "Success");
    read_terminal(&mut ui_ws, "terminal.attach", |i| output_of(std::slice::from_ref(i)).contains("kept-5")).await;
    // Let the history save, then restart the server.
    tokio::time::sleep(Duration::from_secs(6)).await;
    drop((ui_ws, other, meta, server));

    let server = zerux_server::start(options()).await.unwrap();
    let mut ui_ws = connect(&server, "").await;
    let opened = call(&mut ui_ws, 1, "terminal.open", json!({ "threadId": "t", "terminalId": "term-1", "cwd": root })).await;
    let history = opened["exit"]["value"]["history"].as_str().unwrap().to_owned();
    assert!(history.contains("kept-5") && !history.contains("zerux-ok-42"), "{history}");
    assert_ne!(opened["exit"]["value"]["pid"].as_u64(), Some(pid));

    // Exit ends the shell; close ends the stream; deleted history is gone for good.
    let request = json!({ "_tag": "Request", "id": 2, "tag": "terminal.attach", "payload": { "threadId": "t", "terminalId": "term-1" }, "headers": [] });
    ui_ws.send(Message::Text(request.to_string().into())).await.unwrap();
    read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "snapshot").await;
    let mut other = connect(&server, "").await;
    assert_eq!(call(&mut other, 1, "terminal.write", json!({ "threadId": "t", "terminalId": "term-1", "data": "exit 7\r" })).await["exit"]["_tag"], "Success");
    let exited = read_terminal(&mut ui_ws, "terminal.attach", |i| i["type"] == "exited").await;
    assert_eq!(exited.last().unwrap()["exitCode"], 7);
    let not_running = call(&mut other, 2, "terminal.write", json!({ "threadId": "t", "terminalId": "term-1", "data": "x" })).await;
    assert_eq!(not_running["exit"]["cause"][0]["error"]["_tag"], "TerminalNotRunningError");
    assert_eq!(call(&mut other, 3, "terminal.close", json!({ "threadId": "t", "deleteHistory": true })).await["exit"]["_tag"], "Success");
    let closed = read_terminal(&mut ui_ws, "terminal.attach", |_| false).await;
    assert_eq!(closed.last().unwrap()["type"], "closed");
    let fresh = call(&mut other, 4, "terminal.open", json!({ "threadId": "t", "terminalId": "term-1", "cwd": root })).await;
    assert_eq!(fresh["exit"]["value"]["history"], "", "{fresh}");
}

/// Git as the UI drives it, on a real repository with an `origin`: status and branch streams
/// follow edits and checkouts, branches are listed, created and switched, a pull brings in a
/// commit pushed elsewhere, and a worktree is created for a new branch and removed again.
#[tokio::test]
async fn git_status_branches_pull_and_worktrees() {
    let (server, dir) = start().await;
    let root = dunce::canonicalize(dir.path()).unwrap();
    let (work, origin, other) = (root.join("work"), root.join("origin.git"), root.join("other"));
    std::fs::create_dir_all(&work).unwrap();
    git_in(&root, &["init", "-q", "--bare", "origin.git"]);
    git_in(&work, &["init", "-q"]);
    std::fs::write(work.join("a.txt"), "one\ntwo\n").unwrap();
    git_in(&work, &["add", "."]);
    git_in(&work, &["commit", "-qm", "first"]);
    git_in(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git_in(&work, &["push", "-qu", "origin", "main"]);
    git_in(&work, &["remote", "set-head", "origin", "main"]);
    let cwd = work.to_string_lossy().into_owned();

    let mut status_ws = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "subscribeVcsStatus", "payload": { "cwd": cwd, "includeRemote": true }, "headers": [] });
    status_ws.send(Message::Text(request.to_string().into())).await.unwrap();
    let first = read_terminal(&mut status_ws, "subscribeVcsStatus", |_| true).await;
    let (local, remote) = (&first[0]["local"], &first[0]["remote"]);
    assert_eq!((local["refName"].as_str(), local["isDefaultRef"].as_bool(), local["hasPrimaryRemote"].as_bool()), (Some("main"), Some(true), Some(true)), "{local}");
    assert_eq!((local["hasWorkingTreeChanges"].as_bool(), remote["hasUpstream"].as_bool(), remote["aheadCount"].as_u64()), (Some(false), Some(true), Some(0)), "{remote}");

    // An edit shows within a poll, with its line counts.
    std::fs::write(work.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(work.join("new.txt"), "x\n").unwrap();
    let updated = read_terminal(&mut status_ws, "subscribeVcsStatus", |i| i["_tag"] == "localUpdated").await;
    let tree = &updated.last().unwrap()["local"]["workingTree"];
    assert_eq!((tree["insertions"].as_u64(), tree["files"].as_array().map(Vec::len)), (Some(1), Some(2)), "{tree}");

    let mut branch_ws = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "subscribeVcsBranch", "payload": { "cwd": cwd }, "headers": [] });
    branch_ws.send(Message::Text(request.to_string().into())).await.unwrap();
    assert_eq!(read_terminal(&mut branch_ws, "subscribeVcsBranch", |_| true).await[0], json!({ "refName": "main", "isRepo": true }));

    let mut ui = connect(&server, "").await;
    assert_eq!(ok(&mut ui, 1, "vcs.createRef", json!({ "cwd": cwd, "refName": "feature/x", "switchRef": true })).await["refName"], "feature/x");
    assert_eq!(read_terminal(&mut branch_ws, "subscribeVcsBranch", |_| true).await[0]["refName"], "feature/x");
    let refs = ok(&mut ui, 2, "vcs.listRefs", json!({ "cwd": cwd })).await;
    let names: Vec<&str> = refs["refs"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
    assert_eq!(names, ["feature/x", "main"], "{refs}");
    assert_eq!((refs["refs"][1]["isDefault"].as_bool(), refs["isAtRepositoryRoot"].as_bool()), (Some(true), Some(true)));
    let all = ok(&mut ui, 3, "vcs.listRefs", json!({ "cwd": cwd, "includeMatchingRemoteRefs": true, "query": "MAIN" })).await;
    let names: Vec<&str> = all["refs"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
    assert_eq!(names, ["main", "origin/main"], "{all}");
    let paged = ok(&mut ui, 4, "vcs.listRefs", json!({ "cwd": cwd, "limit": 1 })).await;
    assert_eq!((paged["nextCursor"].as_u64(), paged["totalCount"].as_u64()), (Some(1), Some(2)));
    let refused = call(&mut ui, 5, "vcs.switchRef", json!({ "cwd": cwd, "refName": "-x" })).await;
    assert_eq!(refused["exit"]["cause"][0]["error"]["_tag"], "GitCommandError", "{refused}");
    assert_eq!(ok(&mut ui, 6, "vcs.switchRef", json!({ "cwd": cwd, "refName": "main" })).await["refName"], "main");

    // A commit pushed from another clone: a refresh fetches it, a pull brings it in.
    git_in(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    std::fs::write(other.join("b.txt"), "b\n").unwrap();
    git_in(&other, &["add", "."]);
    git_in(&other, &["commit", "-qm", "second"]);
    git_in(&other, &["push", "-q"]);
    let refreshed = ok(&mut ui, 7, "vcs.refreshStatus", json!({ "cwd": cwd })).await;
    assert_eq!(refreshed["behindCount"], 1, "{refreshed}");
    let omitted = ok(&mut ui, 8, "vcs.refreshStatus", json!({ "cwd": cwd, "localOnly": true, "omitResult": true })).await;
    assert_eq!(omitted["omitted"], true);
    assert_eq!(ok(&mut ui, 9, "vcs.pull", json!({ "cwd": cwd })).await, json!({ "status": "pulled", "refName": "main", "upstreamRef": "origin/main" }));
    assert_eq!(ok(&mut ui, 10, "vcs.pull", json!({ "cwd": cwd })).await["status"], "skipped_up_to_date");
    assert!(work.join("b.txt").exists());

    // A worktree for a new branch, listed with its folder, then removed (the branch stays).
    let created = ok(&mut ui, 11, "vcs.createWorktree", json!({ "cwd": cwd, "refName": "main", "newRefName": "wt/one", "path": null })).await;
    let folder = created["worktree"]["path"].as_str().unwrap().to_owned();
    assert!(std::path::Path::new(&folder).join("b.txt").exists() && folder.replace('\\', "/").contains("/worktrees/work/wt-one-"), "{folder}");
    let refs = ok(&mut ui, 12, "vcs.listRefs", json!({ "cwd": cwd, "query": "wt/" })).await;
    assert_eq!(refs["refs"][0]["worktreePath"].as_str().map(|p| std::fs::canonicalize(p).unwrap()), Some(std::fs::canonicalize(&folder).unwrap()));
    std::fs::write(std::path::Path::new(&folder).join("dirty.txt"), "x").unwrap();
    let dirty = call(&mut ui, 13, "vcs.removeWorktree", json!({ "cwd": cwd, "path": folder })).await;
    assert_eq!(dirty["exit"]["_tag"], "Failure", "{dirty}");
    ok(&mut ui, 14, "vcs.removeWorktree", json!({ "cwd": cwd, "path": folder, "force": true })).await;
    assert!(!std::path::Path::new(&folder).exists());
    assert_eq!(ok(&mut ui, 15, "vcs.listRefs", json!({ "cwd": cwd, "query": "wt/" })).await["totalCount"], 1);

    // Outside a repository: not an error, just not a repo.
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(ok(&mut ui, 16, "vcs.refreshStatus", json!({ "cwd": plain })).await["isRepo"], false);
    assert_eq!(ok(&mut ui, 17, "vcs.listRefs", json!({ "cwd": plain })).await["isRepo"], false);
    ok(&mut ui, 18, "vcs.init", json!({ "cwd": plain })).await;
    assert!(plain.join(".git").exists());
}

/// What a run changed on disk is its checkpoint: files and patch, without the user's own edits
/// between runs, and without touching the checkout. The Diff panel's reads on the same folder.
#[tokio::test]
async fn runs_leave_checkpoints_and_the_diff_panel_reads_git() {
    let (server, dir) = start().await;
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-qm", "first"]);
    let root = repo.to_string_lossy().into_owned();
    let model = json!({ "instanceId": "echo", "model": "echo" });
    let long = "từ ".repeat(40);
    let mut ws = connect(&server, "").await;
    let created = call(&mut ws, 1, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": root })).await;
    assert_eq!(created["exit"]["_tag"], "Success", "{created}");
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1", "afterSequence": 0 }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();

    // The first run edits a file and makes one.
    ok(&mut ws, 2, "orchestration.launchThread", json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Hello", "modelSelection": model,
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": long, "attachments": [] },
    }))
    .await;
    read_thread(&mut watcher, run_status("running")).await;
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    let items = read_thread(&mut watcher, checkpointed).await;
    let captured: Vec<&Value> = items.iter().filter(|i| i["event"]["type"] == "checkpoint.captured").map(|i| &i["event"]["payload"]).collect();
    assert_eq!(captured.len(), 2, "the thread's start and the run");
    assert_eq!(captured[1]["files"], json!([
        { "path": "a.txt", "kind": "modified", "additions": 1, "deletions": 0 },
        { "path": "new.txt", "kind": "modified", "additions": 1, "deletions": 0 },
    ]));

    // The user's edit between the runs belongs to neither.
    std::fs::write(repo.join("mine.txt"), "mine\n").unwrap();
    ok(&mut ws, 3, "orchestration.dispatchCommand", json!({
        "type": "message.dispatch", "commandId": "d1", "threadId": "t1", "messageId": "m2", "text": long,
        "attachments": [], "dispatchMode": { "type": "start_immediately" }, "modelSelection": model,
        "runtimeMode": "full-access", "interactionMode": "default",
    }))
    .await;
    read_thread(&mut watcher, run_status("running")).await;
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    read_thread(&mut watcher, checkpointed).await;

    let turn = ok(&mut ws, 4, "orchestration.getTurnDiff", json!({ "threadId": "t1", "fromTurnCount": 1, "toTurnCount": 2 })).await;
    let diff = turn["diff"].as_str().unwrap();
    assert!(diff.contains("+three") && !diff.contains("+two") && !diff.contains("mine"), "{diff}");
    let full = ok(&mut ws, 5, "orchestration.getFullThreadDiff", json!({ "threadId": "t1", "toTurnCount": 2 })).await;
    let diff = full["diff"].as_str().unwrap();
    assert!(diff.contains("+two") && diff.contains("+three") && diff.contains("b/new.txt"), "{diff}");
    let missing = call(&mut ws, 6, "orchestration.getTurnDiff", json!({ "threadId": "t1", "fromTurnCount": 2, "toTurnCount": 3 })).await;
    assert_eq!(missing["exit"]["cause"][0]["error"]["_tag"], "OrchestrationGetTurnDiffError", "{missing}");
    assert_eq!(git_in(&repo, &["status", "--porcelain"]), " M a.txt\n?? mine.txt\n?? new.txt\n");
    assert_eq!(git_in(&repo, &["log", "--oneline"]).lines().count(), 1);

    // The Diff panel: the list first, then one file's patch, then the file whole.
    let list = ok(&mut ws, 7, "review.getDiffPreview", json!({ "cwd": root, "sourceKind": "working-tree", "metadataOnly": true, "trackedOnly": true })).await;
    let source = &list["sources"][0];
    let paths: Vec<&str> = source["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!((paths, source["files"][1]["changeType"].as_str(), source["diff"].as_str()), (vec!["a.txt", "mine.txt", "new.txt"], Some("new"), Some("")));
    let file = ok(&mut ws, 8, "review.getDiffPreview", json!({ "cwd": root, "file": { "path": "mine.txt", "previousPath": null, "sourceKind": "working-tree" } })).await;
    assert!(file["sources"][0]["diff"].as_str().unwrap().contains("+mine"), "{file}");
    let contents = ok(&mut ws, 9, "review.getDiffFileContents", json!({
        "cwd": root, "sourceKind": "working-tree", "changeType": "change", "baseRef": "HEAD", "headRef": null, "oldPath": "a.txt", "newPath": "a.txt",
    }))
    .await;
    assert_eq!(contents, json!({ "oldContents": "one\n", "newContents": "one\ntwo\nthree\n" }));
    let outside = call(&mut ws, 10, "review.getDiffFileContents", json!({
        "cwd": root, "sourceKind": "working-tree", "changeType": "new", "baseRef": "HEAD", "headRef": null, "oldPath": "x", "newPath": "../ui/index.html",
    }))
    .await;
    assert_eq!(outside["exit"]["_tag"], "Failure", "{outside}");

    // On a branch: its commits, and everything since it left main.
    git_in(&repo, &["switch", "-qc", "feature"]);
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-qm", "work"]);
    let commits = ok(&mut ws, 11, "review.getBranchCommits", json!({ "cwd": root })).await;
    assert_eq!((commits["commits"].as_array().unwrap().len(), commits["commits"][0]["subject"].as_str()), (1, Some("work")));
    let branch = ok(&mut ws, 12, "review.getDiffPreview", json!({ "cwd": root, "sourceKind": "branch-range" })).await;
    assert_eq!((branch["sources"][0]["title"].as_str(), branch["sources"][0]["files"].as_array().unwrap().len()), (Some("Changes vs main"), 3));
    let commit = ok(&mut ws, 13, "review.getDiffPreview", json!({ "cwd": root, "commitSha": commits["commits"][0]["sha"] })).await;
    assert_eq!(commit["sources"][0]["commitSubject"], "work", "{commit}");

    // Deleting the thread drops its refs.
    assert!(!git_in(&repo, &["for-each-ref", "refs/zerux"]).is_empty());
    ok(&mut ws, 14, "orchestration.dispatchCommand", json!({ "type": "thread.delete", "commandId": "x", "threadId": "t1" })).await;
    for _ in 0..50 {
        if git_in(&repo, &["for-each-ref", "refs/zerux"]).is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the deleted thread's snapshots are still there");
}

/// Runs a stacked action to its end: its events, and the error it failed with.
async fn stacked<S>(ws: &mut S, id: u32, payload: Value) -> (Vec<Value>, Option<Value>)
where
    S: SinkExt<Message> + StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
{
    use zerux_protocol::schema::{Part, check};
    const TAG: &str = "git.runStackedAction";
    assert_eq!(check(TAG, Part::Payload, &payload), Vec::<String>::new());
    let mut reply = call(ws, id, TAG, payload).await;
    let mut events = Vec::new();
    while reply["_tag"] == "Chunk" {
        for event in reply["values"].as_array().unwrap() {
            assert_eq!(check(TAG, Part::Success, event), Vec::<String>::new(), "{event}");
            events.push(event.clone());
        }
        ws.send(Message::Text(json!({ "_tag": "Ack", "requestId": id }).to_string().into())).await.unwrap();
        reply = next_json(ws).await;
    }
    let error = (reply["exit"]["_tag"] == "Failure").then(|| reply["exit"]["cause"][0]["error"].clone());
    if let Some(error) = &error {
        assert_eq!(check(TAG, Part::Error, error), Vec::<String>::new(), "{reply}");
        assert_eq!(events.last().unwrap()["kind"], "action_failed", "{events:?}");
    }
    (events, error)
}

/// The Git button on a real repository whose GitHub is a scripted `gh`: commit some files,
/// a refused hook, a new branch with a written message, push, a pull request, and that pull
/// request opened in a worktree.
#[tokio::test]
async fn changes_are_committed_pushed_and_opened_as_a_pull_request() {
    let (server, dir) = start().await;
    let mut ws = connect(&server, "").await;
    let root = dunce::canonicalize(dir.path()).unwrap();
    let (work, origin, tools) = (root.join("work"), root.join("origin.git"), root.join("tools"));
    for folder in [&work, &tools] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let gh = if cfg!(windows) { "gh.cmd" } else { "gh" };
    std::fs::copy(common::fake("fake_gh.py"), tools.join(gh)).unwrap();
    #[cfg(windows)]
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_gh.py"), tools.join("gh.py")).unwrap();
    git_in(&root, &["init", "-q", "--bare", "origin.git"]);
    git_in(&work, &["init", "-q"]);
    git_in(&work, &["config", "core.autocrlf", "false"]);
    let url = "https://github.com/acme/web.git";
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), (&format!("url.{}.insteadOf", origin.display()), url)] {
        git_in(&work, &["config", key, value]);
    }
    std::fs::write(work.join("a.txt"), "one\n").unwrap();
    std::fs::write(work.join("old name.txt"), "a file long enough to be seen as renamed\n").unwrap();
    std::fs::write(work.join("gone.txt"), "gone\n").unwrap();
    git_in(&work, &["add", "."]);
    git_in(&work, &["commit", "-qm", "first"]);
    git_in(&work, &["remote", "add", "origin", url]);
    git_in(&work, &["push", "-qu", "origin", "main"]);
    git_in(&work, &["remote", "set-head", "origin", "main"]);
    let cwd = work.to_string_lossy().into_owned();
    let act = |action: &str, more: Value| {
        let mut payload = json!({ "actionId": "a", "cwd": cwd, "action": action });
        payload.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        payload
    };
    let finished = |events: &[Value]| events.last().unwrap()["result"].clone();

    // Nothing changed yet.
    let (events, error) = stacked(&mut ws, 1, act("commit", json!({ "commitMessage": "x" }))).await;
    assert_eq!((error, finished(&events)["commit"]["status"].as_str()), (None, Some("skipped_no_changes")));

    // Only the picked files: a new one, a deleted one and a staged rename; `[x]` is no pattern.
    // What else was staged stays staged, and out of the commit.
    std::fs::write(work.join("[x].txt"), "new\n").unwrap();
    std::fs::write(work.join("x.txt"), "not picked\n").unwrap();
    std::fs::write(work.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::remove_file(work.join("gone.txt")).unwrap();
    git_in(&work, &["mv", "old name.txt", "new name.txt"]);
    git_in(&work, &["add", "a.txt"]);
    let picked = json!({ "commitMessage": "Pick files\n\n- body", "filePaths": ["[x].txt", "gone.txt", "new name.txt"] });
    let (events, error) = stacked(&mut ws, 2, act("commit", picked)).await;
    assert_eq!(error, None);
    let result = finished(&events);
    assert_eq!((result["commit"]["subject"].as_str(), result["toast"]["cta"]["action"]["kind"].as_str()), (Some("Pick files"), Some("push")), "{result}");
    assert_eq!(git_in(&work, &["show", "--no-renames", "--format=%B", "--name-only", "HEAD"]).trim(), "Pick files\n\n- body\n\n\n[x].txt\ngone.txt\nnew name.txt\nold name.txt");
    assert_eq!(git_in(&work, &["status", "--porcelain"]), "M  a.txt\n?? x.txt\n");

    // A hook that refuses: its words are shown, and the staging is as it was.
    let hook = work.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'lint: a.txt is wrong' >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let (events, error) = stacked(&mut ws, 3, act("commit", json!({ "commitMessage": "Refused" }))).await;
    assert_eq!(error.unwrap()["detail"], "lint: a.txt is wrong");
    assert!(events.iter().any(|e| e["kind"] == "hook_output" && e["text"] == "lint: a.txt is wrong"), "{events:?}");
    assert_eq!(git_in(&work, &["status", "--porcelain"]), "M  a.txt\n?? x.txt\n");
    std::fs::remove_file(&hook).unwrap();

    // No agent can write a message, `main` has no pull request of its own, and a branch the user
    // did not confirm is left alone.
    let (_, error) = stacked(&mut ws, 4, act("commit", json!({}))).await;
    assert!(error.unwrap()["detail"].as_str().unwrap().starts_with("No signed-in agent can write"));
    let (_, error) = stacked(&mut ws, 5, act("commit_push_pr", json!({ "commitMessage": "x" }))).await;
    let error = error.unwrap();
    assert_eq!(error["reason"], "head-is-base", "{error}");
    let (_, error) = stacked(&mut ws, 6, act("commit", json!({ "commitMessage": "x", "expectedBranch": "other" }))).await;
    assert!(error.unwrap()["detail"].as_str().unwrap().starts_with("other is no longer checked out"));

    // Claude signs in: it writes the message and names the branch, then everything goes up.
    let fake = common::fake("fake_claude.py");
    let patch = json!({ "patch": { "providerInstances": { "claudeAgent": { "driver": "claudeAgent", "config": { "binaryPath": fake } } }, "sourceControlWriterModelSelection": { "instanceId": "claudeAgent", "model": "default" } } });
    ok(&mut ws, 7, "server.updateSettings", patch).await;
    ok(&mut ws, 8, "server.refreshProviders", json!({})).await;
    let (events, error) = stacked(&mut ws, 9, act("commit_push_pr", json!({ "featureBranch": true }))).await;
    assert_eq!(error, None, "{events:?}");
    let result = finished(&events);
    assert_eq!(events[0]["phases"], json!(["branch", "commit", "push", "pr"]));
    assert_eq!((result["branch"]["name"].as_str(), result["commit"]["subject"].as_str()), (Some("feature/written-branch"), Some("written subject")), "{result}");
    assert_eq!((result["push"]["upstreamBranch"].as_str(), result["push"]["setUpstream"].as_bool()), (Some("origin/feature/written-branch"), Some(true)), "{result}");
    assert_eq!((result["pr"]["number"].as_u64(), result["pr"]["baseBranch"].as_str(), result["pr"]["title"].as_str()), (Some(1), Some("main"), Some("written title.")), "{result}");
    assert_eq!((result["toast"]["title"].as_str(), result["toast"]["cta"]["label"].as_str()), (Some("Created PR #1"), Some("View PR")), "{result}");
    let prompt = std::fs::read_to_string(root.join("writer-prompt.txt")).unwrap();
    assert!(prompt.contains("Base branch: main") && prompt.contains("+two"), "{prompt}");
    assert_eq!(git_in(&origin, &["rev-parse", "feature/written-branch"]), git_in(&work, &["rev-parse", "HEAD"]));

    // Again: nothing to push, and the open pull request is found instead of a second one.
    let (events, error) = stacked(&mut ws, 10, act("commit_push_pr", json!({ "commitMessage": "x" }))).await;
    let result = finished(&events);
    assert_eq!((error, result["push"]["status"].as_str(), result["pr"]["status"].as_str()), (None, Some("skipped_up_to_date"), Some("opened_existing")), "{result}");

    // The status of the checkout shows it.
    let mut status_ws = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "subscribeVcsStatus", "payload": { "cwd": cwd, "includeRemote": true }, "headers": [] });
    status_ws.send(Message::Text(request.to_string().into())).await.unwrap();
    let seen = read_terminal(&mut status_ws, "subscribeVcsStatus", |v| v["remote"]["pr"]["number"] == 1).await;
    assert_eq!(seen.last().unwrap()["remote"]["pr"]["state"], "open");

    // Commits of a branch that was never pushed count as waiting to be pushed.
    git_in(&work, &["switch", "-q", "-c", "unpushed", "--no-track", "origin/main"]);
    git_in(&work, &["commit", "-q", "--allow-empty", "-m", "Waiting"]);
    let status = ok(&mut ws, 20, "vcs.refreshStatus", json!({ "cwd": cwd })).await;
    assert_eq!((status["hasUpstream"].as_bool(), status["aheadCount"].as_u64()), (Some(false), Some(1)), "{status}");

    // A branch cut from `origin/main` that tracks it is published under its own name.
    git_in(&work, &["switch", "-q", "-c", "cut", "--track", "origin/main"]);
    std::fs::write(work.join("b.txt"), "b\n").unwrap();
    let (events, error) = stacked(&mut ws, 11, act("commit_push", json!({ "commitMessage": "Cut" }))).await;
    let result = finished(&events);
    assert_eq!((error, result["push"]["upstreamBranch"].as_str(), result["toast"]["cta"]["label"].as_str()), (None, Some("origin/cut"), Some("Create PR")), "{result}");
    assert_eq!(git_in(&origin, &["log", "-1", "--format=%s", "main"]).trim(), "first");

    // A rejected push says why.
    git_in(&work, &["commit", "-q", "--amend", "-m", "Cut again"]);
    let (_, error) = stacked(&mut ws, 12, act("push", json!({}))).await;
    assert_eq!(error.unwrap()["reason"], "push_rejected_non_fast_forward");

    // The pull request by its number, then in a worktree; asking twice gives the same folder.
    let found = ok(&mut ws, 13, "git.resolvePullRequest", json!({ "cwd": cwd, "reference": "#1" })).await;
    assert_eq!((found["pullRequest"]["headBranch"].as_str(), found["pullRequest"]["state"].as_str()), (Some("feature/written-branch"), Some("open")));
    git_in(&origin, &["update-ref", "refs/pull/1/head", "feature/written-branch"]);
    let opened = ok(&mut ws, 14, "git.preparePullRequestThread", json!({ "cwd": cwd, "reference": "1", "mode": "worktree" })).await;
    let folder = opened["worktreePath"].as_str().unwrap();
    assert_eq!((opened["isOnPullRequestHead"].as_bool(), std::fs::read_to_string(format!("{folder}/a.txt")).unwrap().as_str()), (Some(true), "one\ntwo\n"));
    let again = ok(&mut ws, 15, "git.preparePullRequestThread", json!({ "cwd": cwd, "reference": "1", "mode": "worktree" })).await;
    let real = |value: &Value| std::fs::canonicalize(value["worktreePath"].as_str().unwrap()).unwrap();
    assert_eq!(real(&again), real(&opened));
    let missing = call(&mut ws, 16, "git.resolvePullRequest", json!({ "cwd": cwd, "reference": "9" })).await;
    assert_eq!(missing["exit"]["cause"][0]["error"]["detail"], "no pull requests found for 9", "{missing}");

    let tools = ok(&mut ws, 17, "server.discoverSourceControl", json!({})).await;
    let github = &tools["sourceControlProviders"][0];
    assert_eq!((github["version"]["value"].as_str(), github["auth"]["account"]["value"].as_str()), (Some("9.9.9"), Some("tester")), "{github}");
}

/// Going back to before a message, for each agent: its conversation forgets the messages from
/// there on, a worktree of its own gets its files back, and a shared folder is left alone.
#[tokio::test]
async fn a_thread_goes_back_to_an_earlier_message() {
    use zerux_protocol::schema::{Part, check};
    let (server, dir) = start().await;
    let root = dunce::canonicalize(dir.path()).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-qm", "first"]);
    let mut ws = connect(&server, "").await;
    let fake = |driver: &str, file: &str| json!({ "driver": driver, "config": { "binaryPath": common::fake(file) } });
    let agents = json!({ "codex": fake("codex", "fake_codex.py"), "claudeAgent": fake("claudeAgent", "fake_claude.py") });
    ok(&mut ws, 1, "server.updateSettings", json!({ "patch": { "providerInstances": agents } })).await;
    ok(&mut ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": repo })).await;

    let message = |thread: &str, instance: &str, n: u32, text: &str| {
        json!({
            "type": "message.dispatch", "commandId": format!("{thread}-d{n}"), "threadId": thread, "messageId": format!("{thread}-m{n}"), "text": text,
            "attachments": [], "dispatchMode": { "type": "start_immediately" }, "modelSelection": { "instanceId": instance, "model": "default" },
            "runtimeMode": "full-access", "interactionMode": "default",
        })
    };
    let launch = |thread: &str, instance: &str, worktree: Option<&std::path::Path>, text: &str| {
        let strategy = worktree.map_or(json!({ "type": "root" }), |path| json!({ "type": "existing_worktree", "worktreePath": path, "branch": thread }));
        json!({
            "commandId": format!("{thread}-l"), "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": { "instanceId": instance, "model": "default" },
            "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": strategy,
            "initialMessage": { "messageId": format!("{thread}-m1"), "text": text, "attachments": [] },
        })
    };
    let rewind = |thread: &str, n: u32, checkpoint: &Value, files: bool| {
        let command = json!({
            "type": "checkpoint.rollback", "commandId": format!("{thread}-r{n}"), "threadId": thread,
            "scopeId": checkpoint["scopeId"], "checkpointId": checkpoint["id"], "restoreFiles": files,
        });
        assert_eq!(check("orchestration.dispatchCommand", Part::Payload, &command), Vec::<String>::new());
        command
    };
    let settled = |item: &Value| run_status("rolled_back")(item) || item["event"]["payload"]["rollbackFailure"].is_object();
    let texts = |projection: &Value| -> Vec<String> { projection["visibleTurnItems"].as_array().unwrap().iter().map(|row| row["item"]["text"].as_str().unwrap_or_default().to_owned()).collect() };

    for (instance, probe) in [("codex", "history"), ("claudeAgent", "head")] {
        let worktree = root.join(format!("wt-{instance}"));
        git_in(&repo, &["worktree", "add", "-q", "-b", instance, worktree.to_str().unwrap()]);
        let mut watcher = connect(&server, "").await;
        let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": instance, "afterSequence": 0 }, "headers": [] });
        watcher.send(Message::Text(request.to_string().into())).await.unwrap();
        ok(&mut ws, 3, "orchestration.launchThread", launch(instance, instance, Some(&worktree), "one")).await;
        read_thread(&mut watcher, checkpointed).await;
        // The user's own file, then a turn that changes, makes, stages and removes files.
        std::fs::write(worktree.join("mine.txt"), "mine\n").unwrap();
        ok(&mut ws, 4, "orchestration.dispatchCommand", message(instance, instance, 2, "hold on")).await;
        read_thread(&mut watcher, run_status("running")).await;
        std::fs::write(worktree.join("a.txt"), "changed\n").unwrap();
        std::fs::create_dir_all(worktree.join("made/deep")).unwrap();
        std::fs::write(worktree.join("made/deep/new.txt"), "new\n").unwrap();
        std::fs::write(worktree.join("kept.log"), "ignored\n").unwrap();
        git_in(&worktree, &["add", "a.txt", "made"]);
        ok(&mut ws, 5, "orchestration.dispatchCommand", json!({ "type": "thread.stop", "commandId": format!("{instance}-s"), "threadId": instance })).await;
        read_thread(&mut watcher, checkpointed).await;
        ok(&mut ws, 6, "orchestration.dispatchCommand", message(instance, instance, 3, "three")).await;
        read_thread(&mut watcher, checkpointed).await;

        let projection = ok(&mut ws, 7, "orchestration.getThreadProjection", json!({ "threadId": instance })).await;
        let first = projection["checkpoints"].as_array().unwrap().iter().find(|c| c["appRunOrdinal"] == 1).unwrap().clone();
        ok(&mut ws, 8, "orchestration.dispatchCommand", rewind(instance, 1, &first, true)).await;
        let items = read_thread(&mut watcher, settled).await;
        assert_eq!(items.last().unwrap()["event"]["payload"]["status"], "rolled_back", "{:?}", items.last());
        assert_eq!(std::fs::read_to_string(worktree.join("a.txt")).unwrap(), "one\n");
        assert!(worktree.join("mine.txt").exists() && worktree.join("kept.log").exists() && !worktree.join("made").exists());
        assert_eq!(git_in(&worktree, &["diff", "--cached", "--name-only"]), "");
        let projection = ok(&mut ws, 9, "orchestration.getThreadProjection", json!({ "threadId": instance })).await;
        let shown = texts(&projection);
        assert_eq!((shown.len(), shown[0].as_str()), (2, "one"), "{shown:?}");
        assert_eq!(projection["providerThreads"][0]["lastRunOrdinal"], 1);

        // The next message goes to the shortened conversation, and gets a diff of its own.
        ok(&mut ws, 10, "orchestration.dispatchCommand", message(instance, instance, 4, probe)).await;
        read_thread(&mut watcher, checkpointed).await;
        let after = ok(&mut ws, 11, "orchestration.getThreadProjection", json!({ "threadId": instance })).await;
        let answer = texts(&after).pop().unwrap();
        let expected = if instance == "codex" { "Codex: one, history @".to_owned() } else { format!("Claude: head {} @", projection["providerTurns"][0]["nativeTurnRef"]["nativeId"].as_str().unwrap()) };
        assert!(answer.starts_with(&expected), "{answer} / {expected}");
        assert!(after["providerThreads"][0]["nativeConversationHeadRef"].is_null(), "{after}");
        ok(&mut ws, 12, "orchestration.getFullThreadDiff", json!({ "threadId": instance, "toTurnCount": 4 })).await;
        // A discarded checkpoint is no place to go back to.
        let stale = after["checkpoints"].as_array().unwrap().iter().find(|c| c["appRunOrdinal"] == 2).unwrap();
        let refused = call(&mut ws, 13, "orchestration.dispatchCommand", rewind(instance, 2, stale, false)).await;
        assert_eq!(refused["exit"]["_tag"], "Failure", "{refused}");
    }

    // A second thread in Codex's worktree: files stay, the conversation alone can go back, here
    // to its very start.
    let shared = root.join("wt-codex");
    let mut watcher = connect(&server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "e", "afterSequence": 0 }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    ok(&mut ws, 20, "orchestration.launchThread", launch("e", "echo", Some(&shared), "hello there")).await;
    read_thread(&mut watcher, checkpointed).await;
    let projection = ok(&mut ws, 21, "orchestration.getThreadProjection", json!({ "threadId": "e" })).await;
    let start = projection["checkpoints"].as_array().unwrap().iter().find(|c| c["appRunOrdinal"].is_null()).unwrap().clone();
    let refused = call(&mut ws, 22, "orchestration.dispatchCommand", rewind("e", 1, &start, true)).await;
    assert!(refused["exit"]["cause"][0]["error"]["message"].as_str().unwrap().contains("isolated worktree"), "{refused}");
    std::fs::write(shared.join("a.txt"), "stays\n").unwrap();
    ok(&mut ws, 23, "orchestration.dispatchCommand", rewind("e", 2, &start, false)).await;
    read_thread(&mut watcher, settled).await;
    assert_eq!(std::fs::read_to_string(shared.join("a.txt")).unwrap(), "stays\n");
    let projection = ok(&mut ws, 25, "orchestration.getThreadProjection", json!({ "threadId": "e" })).await;
    assert_eq!(texts(&projection), Vec::<String>::new());
    ok(&mut ws, 26, "orchestration.dispatchCommand", message("e", "echo", 2, "again")).await;
    read_thread(&mut watcher, checkpointed).await;
    let projection = ok(&mut ws, 27, "orchestration.getThreadProjection", json!({ "threadId": "e" })).await;
    assert_eq!(texts(&projection), ["again", "Echo: again"]);
}

/// What a chat offers beside plain messages, for each agent: messages queued, edited, moved and
/// steered into a running turn, a question answered, a plan proposed and carried out, a fork
/// that continues the agent's own conversation and is merged back, another agent answering in
/// between, and a queue held by Stop.
#[tokio::test]
async fn a_chat_queues_steers_asks_plans_and_forks() {
    use zerux_protocol::schema::{Part, check};
    let (server, dir) = start().await;
    let project = dunce::canonicalize(dir.path()).unwrap().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut ws = connect(&server, "").await;
    let fake = |driver: &str, file: &str| json!({ "driver": driver, "config": { "binaryPath": common::fake(file) } });
    let agents = json!({ "codex": fake("codex", "fake_codex.py"), "claudeAgent": fake("claudeAgent", "fake_claude.py") });
    ok(&mut ws, 1, "server.updateSettings", json!({ "patch": { "providerInstances": agents } })).await;
    ok(&mut ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": project })).await;

    type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
    async fn send(ws: &mut Socket, mut command: Value) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        command["commandId"] = json!(format!("c{id}"));
        assert_eq!(check("orchestration.dispatchCommand", Part::Payload, &command), Vec::<String>::new(), "{command}");
        ok(ws, id, "orchestration.dispatchCommand", command).await;
    }
    async fn until(ws: &mut Socket, thread: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..200 {
            let projection = ok(ws, 50, "orchestration.getThreadProjection", json!({ "threadId": thread })).await;
            if done(&projection) {
                return projection;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{thread}: no {what}: {}", ok(ws, 51, "orchestration.getThreadProjection", json!({ "threadId": thread })).await);
    }
    fn list<'a>(projection: &'a Value, key: &str) -> &'a [Value] {
        projection[key].as_array().unwrap()
    }
    let idle = |count: usize| move |p: &Value| list(p, "runs").len() == count && list(p, "runs").iter().all(|run| matches!(run["status"].as_str(), Some("completed" | "interrupted")));
    let texts = |p: &Value| -> Vec<String> { list(p, "visibleTurnItems").iter().filter_map(|row| row["item"]["text"].as_str().map(str::to_owned)).collect() };
    let run_of = |p: &Value, message: &str| list(p, "messages").iter().find(|m| m["id"] == message).unwrap()["runId"].as_str().unwrap().to_owned();

    for (instance, label) in [("codex", "Codex"), ("claudeAgent", "Claude")] {
        let t = instance;
        let selection = |instance: &str| json!({ "instanceId": instance, "model": match instance { "codex" => "fake-1", "echo" => "echo", _ => "default" } });
        let message = |thread: &str, n: u32, text: &str, instance: &str, mode: &str| {
            json!({
                "type": "message.dispatch", "threadId": thread, "messageId": format!("{thread}-m{n}"), "text": text, "attachments": [], "dispatchMode": { "type": mode },
                "modelSelection": selection(instance), "runtimeMode": "full-access", "interactionMode": "default", "createdBy": "user", "creationSource": "web",
            })
        };
        let (now, after) = ("start_immediately", "queue_after_active");
        let said = |text: &str| format!("{label}: {text} @ {}", project.display());
        let mut watcher = connect(&server, "").await;
        let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": t, "afterSequence": 0 }, "headers": [] });
        watcher.send(Message::Text(request.to_string().into())).await.unwrap();
        ok(&mut ws, 3, "orchestration.launchThread", json!({
            "commandId": format!("{t}-l"), "projectId": "p1", "threadId": t, "title": "T", "modelSelection": selection(instance), "runtimeMode": "full-access",
            "interactionMode": "default", "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": format!("{t}-m1"), "text": "hold on", "attachments": [] },
        })).await;
        let running = |p: &Value| list(p, "runs").iter().any(|run| run["status"] == "running");
        until(&mut ws, t, "running turn", running).await;

        // Two messages wait; the second is rewritten and goes first. A third joins the turn.
        send(&mut ws, message(t, 2, "second", instance, after)).await;
        send(&mut ws, message(t, 3, "third", instance, after)).await;
        let p = until(&mut ws, t, "queue", |p| list(p, "runs").len() == 3).await;
        assert_eq!(texts(&p), ["hold on"]);
        let (second, third) = (run_of(&p, &format!("{t}-m2")), run_of(&p, &format!("{t}-m3")));
        send(&mut ws, json!({ "type": "queued-run.edit", "threadId": t, "runId": third, "text": "third!" })).await;
        send(&mut ws, json!({ "type": "queued-run.reorder", "threadId": t, "runId": third, "beforeRunId": second })).await;
        let mut steer = message(t, 4, "more", instance, after);
        steer["deliveryIntent"] = json!("steer");
        send(&mut ws, steer).await;
        let p = until(&mut ws, t, "queue served", idle(3)).await;
        assert_eq!(texts(&p), ["hold on".to_owned(), "more".into(), said("hold on + more"), "third!".into(), said("third!"), "second".into(), said("second")]);

        // A question, answered by the UI.
        send(&mut ws, message(t, 5, "ask me", instance, now)).await;
        let waiting = |p: &Value| list(p, "runtimeRequests").iter().any(|r| r["status"] == "pending");
        let p = until(&mut ws, t, "question", waiting).await;
        let item = list(&p, "turnItems").iter().find(|i| i["type"] == "user_input_request").unwrap();
        assert_eq!(item["questions"][0]["options"][1]["label"], "Blue");
        let answers = json!({ item["questions"][0]["id"].as_str().unwrap(): "Blue" });
        send(&mut ws, json!({ "type": "runtime-request.respond", "threadId": t, "requestId": item["requestId"], "answers": answers })).await;
        let p = until(&mut ws, t, "answer", idle(4)).await;
        assert_eq!(texts(&p).last().unwrap(), &said("ask me (Blue)"));

        // A plan, then the message that has it carried out.
        send(&mut ws, json!({ "type": "thread.interaction-mode.set", "threadId": t, "interactionMode": "plan" })).await;
        send(&mut ws, message(t, 6, "plan it", instance, now)).await;
        let p = until(&mut ws, t, "plan", idle(5)).await;
        let plan = list(&p, "plans").iter().find(|plan| plan["kind"] == "proposed_plan").unwrap().clone();
        assert_eq!((plan["markdown"].as_str(), plan["status"].as_str()), (Some("# The plan"), Some("active")));
        assert_eq!(list(&p, "plans").iter().any(|plan| plan["kind"] == "todo_list"), instance == "codex");
        send(&mut ws, json!({ "type": "thread.interaction-mode.set", "threadId": t, "interactionMode": "default" })).await;
        let mut carry_out = message(t, 7, "plan done", instance, now);
        carry_out["sourcePlanRef"] = json!({ "threadId": t, "planId": plan["id"] });
        send(&mut ws, carry_out).await;
        let p = until(&mut ws, t, "plan carried out", idle(6)).await;
        assert_eq!(texts(&p).last().unwrap(), &said("plan done"));
        assert_eq!(list(&p, "plans").iter().find(|other| other["id"] == plan["id"]).unwrap()["status"], "completed");

        // A fork at the first run: the agent's own conversation, up to there.
        let fork = format!("fork-{t}");
        let point = json!({ "type": "run", "runId": run_of(&p, &format!("{t}-m1")) });
        send(&mut ws, json!({ "type": "thread.fork", "sourceThreadId": t, "targetThreadId": fork, "sourcePoint": point, "createdBy": "user", "creationSource": "web" })).await;
        let forked = until(&mut ws, &fork, "fork", |_| true).await;
        assert_eq!(texts(&forked), ["hold on".to_owned(), "more".into(), said("hold on + more")]);
        let (probe, expected) = if instance == "codex" {
            ("history", said("hold on, history"))
        } else {
            ("head", said(&format!("head {}", p["providerTurns"][0]["nativeTurnRef"]["nativeId"].as_str().unwrap())))
        };
        send(&mut ws, message(&fork, 1, probe, instance, now)).await;
        let forked = until(&mut ws, &fork, "fork's answer", idle(1)).await;
        assert_eq!(texts(&forked).last().unwrap(), &expected);

        // Merged back, and after another agent's answer: the thread's agent is told both.
        send(&mut ws, json!({ "type": "thread.merge_back", "sourceThreadId": fork, "targetThreadId": t, "sourcePoint": { "type": "latest_stable" }, "createdBy": "user", "creationSource": "web" })).await;
        send(&mut ws, message(t, 8, "context", instance, now)).await;
        let p = until(&mut ws, t, "merge", idle(7)).await;
        let told = texts(&p).pop().unwrap();
        assert!(told.contains("now merged back") && told.contains(&expected) && !told.contains("plan done"), "{told}");
        send(&mut ws, message(t, 9, "other", "echo", now)).await;
        until(&mut ws, t, "Echo", idle(8)).await;
        send(&mut ws, message(t, 10, "context", instance, now)).await;
        let told = texts(&until(&mut ws, t, "context", idle(9)).await).pop().unwrap();
        assert!(told.contains("Echo: other") && !told.contains("merged back") && !told.contains("plan done"), "{told}");

        // Stop holds the queue until the user resumes it.
        send(&mut ws, message(t, 11, "hold again", instance, now)).await;
        until(&mut ws, t, "running turn", running).await;
        send(&mut ws, message(t, 12, "later", instance, after)).await;
        send(&mut ws, json!({ "type": "thread.stop", "threadId": t })).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let p = until(&mut ws, t, "stop", |_| true).await;
        let held = list(&p, "runs").iter().find(|run| run["id"] == run_of(&p, &format!("{t}-m12"))).unwrap();
        assert_eq!((held["status"].as_str(), held["queueHeld"].as_bool()), (Some("queued"), Some(true)));
        send(&mut ws, json!({ "type": "queue.resume", "threadId": t })).await;
        let p = until(&mut ws, t, "queue resumed", idle(11)).await;
        assert_eq!(texts(&p).last().unwrap(), &said("later"));

        // Settled, then every event so far decodes in the UI.
        send(&mut ws, json!({ "type": "thread.settle", "threadId": t })).await;
        read_thread(&mut watcher, |item| item["event"]["type"] == "thread.settled").await;
    }
}
