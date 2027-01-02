//! The saved connections and SSH hosts, and those that come from Codezera.

use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::broadcast;
use zerux_sftp::codezera_import;
use zerux_sftp::host::{AppHost, FileAppHost};
use zerux_sftp::store::SftpConnectionStore;
use zerux_sftp::types::SftpWorkspaceConnections;
use zerux_sftp::Service;

/// A project folder: a path without a drive is not absolute on Windows.
const WORK: &str = if cfg!(windows) { "C:/w" } else { "/w" };
const MINE: &str = if cfg!(windows) { "C:/mine" } else { "/mine" };
const TREE: &str = if cfg!(windows) { "C:/trees/one" } else { "/trees/one" };

fn profile(name: &str) -> Value {
    json!({ "name": name, "sshTargetId": "t1", "remotePath": "/srv", "uploadOnSave": false, "ignore": [] })
}

fn service(data: &Path) -> Service {
    let host = Arc::new(FileAppHost::new(data.join("ssh-targets.json")));
    Service::with_host(data.to_path_buf(), broadcast::channel(8).0, host)
}

async fn state(service: &Service, workspace: &str) -> Value {
    service.invoke("getState", vec![json!({ "workspacePath": workspace })]).await.unwrap()
}

#[tokio::test]
async fn saved_connections_are_written_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    std::fs::write(data.join("ssh-targets.json"), r#"[{"id":"t1","label":"h","host":"h","port":22,"username":"u"}]"#).unwrap();
    let svc = service(data);
    svc.invoke("saveProfile", vec![json!({ "workspacePath": WORK, "previousName": null, "profile": profile("b") })]).await.unwrap();
    let written = std::fs::read_to_string(data.join("sftp-connections.json")).unwrap();
    assert_eq!(
        written,
        "{
  \"/w\": {
    \"activeProfile\": \"b\",
    \"profiles\": [
      {
        \"name\": \"b\",
        \"sshTargetId\": \"t1\",
        \"remotePath\": \"/srv\",
        \"uploadOnSave\": false,
        \"ignore\": []
      }
    ]
  }
}
"
        .replace("/w", WORK)
    );
    assert_eq!(state(&service(data), WORK).await["summary"]["activeProfile"], "b");
}

#[tokio::test]
async fn damaged_store_surfaces_as_invalid() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("sftp-connections.json");
    let cases = [
        ("{\"/w\": {", "Expected property name or '}' in JSON at position 8 (line 1 column 9)".to_owned()),
        ("", "Unexpected end of JSON input".to_owned()),
        ("{\"/w\": {\"activeProfile\": \"a\", \"profiles\": []}}", format!("{} is invalid: Too small: expected array to have >=1 items", file.display())),
    ];
    for (text, error) in cases {
        std::fs::write(&file, text).unwrap();
        let svc = service(tmp.path());
        assert_eq!(state(&svc, WORK).await, json!({ "status": "invalid", "error": error }), "{text:?}");
        let err = svc.invoke("saveProfile", vec![json!({ "workspacePath": WORK, "previousName": null, "profile": profile("a") })]).await.unwrap_err();
        assert_eq!(err, error);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "a damaged file is never overwritten");
    }
}

fn profile_db(dir: &Path, documents: &[(&str, Value)], parts: &[(&str, &[&str], Value)]) {
    std::fs::create_dir_all(dir).unwrap();
    let db = Connection::open(dir.join("profile-state.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE profile_state_documents (domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL, domain_version INTEGER NOT NULL, revision INTEGER NOT NULL, updated_at INTEGER NOT NULL, content_hash TEXT NOT NULL);
         CREATE TABLE profile_state_document_parts (domain TEXT NOT NULL, part_key TEXT NOT NULL, ordinal INTEGER NOT NULL, payload TEXT NOT NULL, content_hash TEXT NOT NULL, PRIMARY KEY (domain, part_key));
         CREATE TABLE profile_state_document_parts_meta (domain TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, content_hash TEXT NOT NULL, legacy_revision INTEGER);",
    )
    .unwrap();
    for (domain, payload) in documents {
        db.execute("insert into profile_state_documents values (?1, ?2, 1, 7, 0, '')", (domain, payload.to_string())).unwrap();
    }
    for (ordinal, (domain, key, payload)) in parts.iter().enumerate() {
        let key = serde_json::to_string(key).unwrap();
        db.execute("insert into profile_state_document_parts values (?1, ?2, ?3, ?4, '')", (domain, key, ordinal as i64, payload.to_string())).unwrap();
        db.execute("insert or replace into profile_state_document_parts_meta values (?1, 1, '', 7)", [domain]).unwrap();
    }
}

/// Codezera's folder: two connected folders, and the hosts in its profile.
fn codezera(dir: &Path) {
    std::fs::create_dir_all(dir.join("codezera")).unwrap();
    let connections = json!({ WORK: { "activeProfile": "a", "profiles": [profile("a")] }, MINE: { "activeProfile": "a", "profiles": [profile("a")] } });
    std::fs::write(dir.join("codezera/sftp-connections.json"), connections.to_string()).unwrap();
    std::fs::write(dir.join("orca-profile-index.json"), r#"{"activeProfileId":"p"}"#).unwrap();
    let targets = json!([
        { "id": "t1", "label": "web", "configHost": "web", "host": "10.0.0.1", "port": 22, "username": "root", "generation": 3 },
        { "id": "t2", "label": "unused", "host": "h", "port": 22, "username": "u" },
    ]);
    profile_db(&dir.join("profiles/p"), &[("sshTargets", targets)], &[]);
}

#[tokio::test]
async fn codezera_connections_come_over_without_replacing_any() {
    let tmp = tempfile::tempdir().unwrap();
    let (source, data) = (tmp.path().join("source"), tmp.path().join("data"));
    codezera(&source);
    let store = SftpConnectionStore::new(data.join("sftp-connections.json"));
    let mine = SftpWorkspaceConnections { active_profile: "m".into(), profiles: vec![serde_json::from_value(profile("m")).unwrap()] };
    store.set(MINE, Some(mine.clone())).await.unwrap();
    let host = FileAppHost::new(data.join("ssh-targets.json"));
    assert!(codezera_import::found(&source));
    let result = codezera_import::run(&source, &store, &host).await.unwrap();
    assert_eq!(result, json!({ "imported": [WORK], "alreadyConfigured": [MINE], "hosts": ["web"] }));
    assert_eq!(store.get(MINE).await.unwrap(), Some(mine));
    assert_eq!(state(&service(&data), WORK).await["summary"]["hostLabel"], "web");
    // Again: nothing is added twice.
    let again = codezera_import::run(&source, &store, &host).await.unwrap();
    assert_eq!(again["hosts"], json!([]));
    assert_eq!(host.list_targets().len(), 1);
}

#[tokio::test]
async fn worktrees_use_the_connection_of_their_project() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("ssh-targets.json"), r#"[{"id":"t1","label":"h","host":"h","port":22,"username":"u"}]"#).unwrap();
    let svc = service(tmp.path());
    svc.invoke("saveProfile", vec![json!({ "workspacePath": WORK, "previousName": null, "profile": profile("a") })]).await.unwrap();
    let got = svc.invoke("getState", vec![json!({ "workspacePath": TREE, "projectPath": WORK })]).await.unwrap();
    assert_eq!(got["summary"]["activeProfile"], "a");
    assert_eq!(got["summary"]["localRoot"], TREE);
}
