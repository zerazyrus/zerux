//! Git Graph (`zerux:gitGraph:*`).

mod actions;
mod commit;
mod git;
mod js;
mod log;
mod repo_info;
mod settings;

use std::path::PathBuf;

use serde_json::Value;

pub use log::{insert_stashes, parse_git_history_log};
pub use repo_info::parse_git_remotes;
pub use settings::parse_repo_settings;

const SSH_HOST_NOT_SERVED_MESSAGE: &str =
    "Remote connection dropped. Click Reconnect on the SSH target before retrying.";

pub struct Service {
    settings: settings::SettingsStore,
}

impl Service {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { settings: settings::SettingsStore::new(data_dir) }
    }

    pub async fn invoke(&self, action: &str, args: Vec<Value>) -> Result<Value, String> {
        let first = args.first();
        match action {
            "log" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                log::load_git_graph(&cwd, request).await
            }
            "action" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                actions::run_git_graph_action(&cwd, request.get("action")).await
            }
            "commitFiles" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                commit::commit_files(&cwd, request.get("commit")).await
            }
            "commitDiff" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                let (commit, file) = (request.get("commit"), request.get("file"));
                commit::commit_diff(&cwd, commit, file, request.get("oldFile")).await
            }
            "repoRoot" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                commit::repo_root(&cwd).await
            }
            "repoInfo" => {
                let request = first.unwrap_or(&Value::Null);
                let cwd = worktree_path(request)?;
                repo_info::load_git_graph_repo_info(&cwd).await
            }
            "getSettings" => {
                let repo_id = js::to_string(first);
                let settings = self.settings.get(&repo_id).await;
                serde_json::to_value(settings).map_err(|e| e.to_string())
            }
            "setSettings" => {
                let repo_id = match first {
                    // `!repoId || repoId.length > 512`: non-strings have no length.
                    Some(Value::String(s)) => s.clone(),
                    other if !js::truthy(other) => return Err("Invalid repository id".into()),
                    other => js::to_string(other),
                };
                let settings = args.get(1).unwrap_or(&Value::Null);
                self.settings.set(&repo_id, settings).await.map(|()| Value::Null)
            }
            _ => Err(format!("No handler registered for '{action}'")),
        }
    }
}

/// The request's worktree, refusing SSH targets like `requireReachableGitRoute`.
fn worktree_path(request: &Value) -> Result<String, String> {
    if request.is_null() {
        return Err("Cannot read properties of null (reading 'connectionId')".into());
    }
    if js::truthy(request.get("connectionId")) {
        return Err(SSH_HOST_NOT_SERVED_MESSAGE.into());
    }
    match request.get("worktreePath") {
        Some(Value::String(path)) if !path.is_empty() => Ok(path.clone()),
        other => Err(format!("Invalid worktree path: {}", js::to_string(other))),
    }
}
