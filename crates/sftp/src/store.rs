//! `sftp-connection-store.ts`: one JSON file keyed by local workspace root.

use crate::js::Jv;
use crate::schema::connections_file;
use crate::types::SftpWorkspaceConnections;
use indexmap::IndexMap;
use std::path::PathBuf;
use tokio::sync::Mutex;

pub type SftpConnectionsFile = IndexMap<String, SftpWorkspaceConnections>;

pub struct SftpConnectionStore {
    file_path: PathBuf,
    cache: Mutex<Option<SftpConnectionsFile>>,
    write_lock: Mutex<()>,
}

impl SftpConnectionStore {
    pub fn new(file_path: PathBuf) -> Self {
        SftpConnectionStore { file_path, cache: Mutex::new(None), write_lock: Mutex::new(()) }
    }

    pub async fn get(&self, workspace_path: &str) -> Result<Option<SftpWorkspaceConnections>, String> {
        Ok(self.read_all().await?.get(workspace_path).cloned())
    }

    pub async fn list(&self) -> Result<SftpConnectionsFile, String> {
        self.read_all().await
    }

    /// Replaces a workspace's config; None removes it. The workspace moves to the end, as in JS.
    pub async fn set(&self, workspace_path: &str, connections: Option<SftpWorkspaceConnections>) -> Result<(), String> {
        let _write = self.write_lock.lock().await;
        let mut all = self.read_all().await?;
        all.shift_remove(workspace_path);
        if let Some(connections) = connections {
            all.insert(workspace_path.to_owned(), connections);
        }
        *self.cache.lock().await = Some(all.clone());
        write_json_atomic(&self.file_path, &all).await
    }

    async fn read_all(&self) -> Result<SftpConnectionsFile, String> {
        let mut cache = self.cache.lock().await;
        if let Some(all) = cache.as_ref() {
            return Ok(all.clone());
        }
        let text = match tokio::fs::read(&self.file_path).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".to_owned(),
            Err(e) => return Err(crate::fs_error::node_fs_error(&e, "open", &self.file_path.to_string_lossy())),
        };
        if let Some(message) = crate::js::json_parse_error(&text) {
            return Err(message);
        }
        let value: Jv = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        // A damaged file must surface, not be silently replaced by the next write.
        let parsed = connections_file(&value).map_err(|issue| format!("{} is invalid: {}", self.file_path.display(), issue.message))?;
        *cache = Some(parsed.clone());
        Ok(parsed)
    }

}

/// `JSON.stringify(value, null, 2) + "\n"` via temp file + rename.
pub async fn write_json_atomic(path: &std::path::Path, value: &impl serde::Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| crate::fs_error::node_fs_error(&e, "mkdir", &parent.to_string_lossy()))?;
    }
    let temp = PathBuf::from(format!("{}.tmp", path.display()));
    let text = format!("{}\n", serde_json::to_string_pretty(value).map_err(|e| e.to_string())?);
    tokio::fs::write(&temp, text).await.map_err(|e| crate::fs_error::node_fs_error(&e, "open", &temp.to_string_lossy()))?;
    tokio::fs::rename(&temp, path).await.map_err(|e| crate::fs_error::node_fs_error(&e, "rename", &temp.to_string_lossy()))
}
