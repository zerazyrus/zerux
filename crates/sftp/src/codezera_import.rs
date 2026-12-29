//! Bringing over the connections kept by Codezera, once the user asks. Its files are only read.

use crate::host::FileAppHost;
use crate::js::Jv;
use crate::schema::connections_file;
use crate::store::SftpConnectionStore;
use crate::types::SshTarget;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const PROFILE_INDEX_FILE: &str = "orca-profile-index.json";
/// Where older profiles keep what is in `profile-state.db` now.
const PROFILE_DATA_FILE: &str = "orca-data.json";

pub fn default_source() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("codezera"))
}

fn connections_path(source: &Path) -> PathBuf {
    source.join("codezera").join("sftp-connections.json")
}

pub fn found(source: &Path) -> bool {
    connections_path(source).is_file()
}

/// The profile in use.
fn active_profile(source: &Path) -> Option<PathBuf> {
    let index: Value = serde_json::from_slice(&std::fs::read(source.join(PROFILE_INDEX_FILE)).ok()?).ok()?;
    Some(source.join("profiles").join(index["activeProfileId"].as_str()?))
}

fn sqlite_uri(path: &Path, immutable: bool) -> String {
    let mut uri = String::from("file:");
    for c in path.to_string_lossy().chars() {
        match c {
            ' ' => uri.push_str("%20"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            '%' => uri.push_str("%25"),
            c => uri.push(c),
        }
    }
    uri.push_str(if immutable { "?immutable=1" } else { "?mode=ro" });
    uri
}

fn open_profile_db(path: &Path) -> Option<rusqlite::Connection> {
    use rusqlite::OpenFlags;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if !path.is_file() {
        return None;
    }
    let try_open = |immutable: bool| {
        let conn = rusqlite::Connection::open_with_flags(sqlite_uri(path, immutable), flags).ok()?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
        conn.query_row("select count(*) from profile_state_documents", [], |_| Ok(())).ok()?;
        Some(conn)
    };
    try_open(false).or_else(|| try_open(true))
}

/// One profile-state domain as JSON; split domains reassemble their per-key parts.
fn read_profile_state_domain(profile: &Path, domain: &str) -> Option<Value> {
    if let Some(conn) = open_profile_db(&profile.join("profile-state.db")) {
        let row: Option<(String, i64)> = conn
            .query_row("select payload, revision from profile_state_documents where domain = ?1", [domain], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok();
        let parts_revision: Option<i64> = conn
            .query_row("select legacy_revision from profile_state_document_parts_meta where domain = ?1", [domain], |r| r.get(0))
            .ok()
            .flatten();
        if let Some((_, revision)) = &row
            && parts_revision == Some(*revision)
        {
            let mut stmt = conn.prepare("select part_key, payload from profile_state_document_parts where domain = ?1 order by ordinal").ok()?;
            let parts: Vec<(String, String)> =
                stmt.query_map([domain], |r| Ok((r.get(0)?, r.get(1)?))).ok()?.filter_map(Result::ok).collect();
            return Some(assemble_parts(&parts));
        }
        return row.and_then(|(payload, _)| serde_json::from_str(&payload).ok());
    }
    let legacy: Value = serde_json::from_slice(&std::fs::read(profile.join(PROFILE_DATA_FILE)).ok()?).ok()?;
    legacy.get(domain).cloned()
}

/// Rebuilds a split domain from its `[path...] → payload` parts.
fn assemble_parts(parts: &[(String, String)]) -> Value {
    let mut root = Value::Object(Default::default());
    for (key, payload) in parts {
        let Ok(path) = serde_json::from_str::<Vec<String>>(key) else { continue };
        let Ok(value) = serde_json::from_str::<Value>(payload) else { continue };
        if path.is_empty() {
            root = value;
            continue;
        }
        let mut node = &mut root;
        for segment in &path[..path.len() - 1] {
            if !node.is_object() {
                *node = Value::Object(Default::default());
            }
            node = node.as_object_mut().unwrap().entry(segment.clone()).or_insert_with(|| Value::Object(Default::default()));
        }
        if let Some(map) = node.as_object_mut() {
            map.insert(path.last().unwrap().clone(), value);
        }
    }
    root
}

/// Adds the folders that have no connection here yet, with the SSH hosts they use.
pub async fn run(source: &Path, store: &SftpConnectionStore, host: &FileAppHost) -> Result<Value, String> {
    let path = connections_path(source);
    let text = tokio::fs::read_to_string(&path).await.map_err(|error| crate::fs_error::node_fs_error(&error, "open", &path.to_string_lossy()))?;
    let value: Jv = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let connections = connections_file(&value).map_err(|issue| format!("{} is invalid: {}", path.display(), issue.message))?;
    let targets = active_profile(source).and_then(|profile| read_profile_state_domain(&profile, "sshTargets")).unwrap_or_else(|| json!([]));
    let targets: Vec<SshTarget> = serde_json::from_value(targets).map_err(|error| error.to_string())?;

    let (mut imported, mut kept, mut used) = (Vec::new(), Vec::new(), Vec::new());
    for (folder, connections) in connections {
        if store.get(&folder).await?.is_some() {
            kept.push(folder);
            continue;
        }
        used.extend(connections.profiles.iter().map(|profile| profile.ssh_target_id.clone()));
        store.set(&folder, Some(connections)).await?;
        imported.push(folder);
    }
    let hosts = host.add_all(targets.into_iter().filter(|target| target.owner.is_none() && used.contains(&target.id)).collect())?;
    Ok(json!({ "imported": imported, "alreadyConfigured": kept, "hosts": hosts }))
}
