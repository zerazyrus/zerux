//! `zerux:gitGraph:repoInfo`: port of `git-graph-repo-info.ts`.

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;

use crate::git::{argv, git};
use crate::js;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    pub name: String,
    pub fetch_url: Option<String>,
    pub push_url: Option<String>,
}

fn is_non_space(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(js::is_js_whitespace)
}

/// `/^(\S+)\t(\S+) \((fetch|push)\)$/` on each trimmed line, keeping first-seen order.
pub fn parse_git_remotes(stdout: &str) -> Vec<Remote> {
    let mut remotes: IndexMap<String, Remote> = IndexMap::new();
    for line in stdout.split('\n') {
        let line = js::trim(line);
        let Some((name, rest)) = line.split_once('\t') else { continue };
        let (url, kind) = if let Some(url) = rest.strip_suffix(" (fetch)") {
            (url, "fetch")
        } else if let Some(url) = rest.strip_suffix(" (push)") {
            (url, "push")
        } else {
            continue;
        };
        if !is_non_space(name) || !is_non_space(url) {
            continue;
        }
        let remote = remotes.entry(name.to_string()).or_insert_with(|| Remote {
            name: name.to_string(),
            fetch_url: None,
            push_url: None,
        });
        if kind == "fetch" {
            remote.fetch_url = Some(url.to_string());
        } else {
            remote.push_url = Some(url.to_string());
        }
    }
    remotes.into_values().collect()
}

async fn config_value(cwd: &str, args: &[&str]) -> Option<String> {
    let mut full = vec!["config".to_string()];
    full.extend(args.iter().map(|a| (*a).to_string()));
    let out = git(&full, cwd).await.ok()?;
    let trimmed = js::trim(&out.stdout);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub async fn load_git_graph_repo_info(cwd: &str) -> Result<Value, String> {
    let remote_args = argv(["remote", "-v"]);
    let (user_name, user_email, local_name, local_email, remotes) = tokio::join!(
        config_value(cwd, &["--get", "user.name"]),
        config_value(cwd, &["--get", "user.email"]),
        config_value(cwd, &["--local", "--get", "user.name"]),
        config_value(cwd, &["--local", "--get", "user.email"]),
        git(&remote_args, cwd),
    );
    let remotes = parse_git_remotes(&remotes?.stdout);
    let user_scope = if local_name.is_some() || local_email.is_some() {
        Some("local")
    } else if user_name.is_some() || user_email.is_some() {
        Some("global")
    } else {
        None
    };
    Ok(serde_json::json!({
        "userName": user_name,
        "userEmail": user_email,
        "userScope": user_scope,
        "remotes": remotes,
    }))
}
