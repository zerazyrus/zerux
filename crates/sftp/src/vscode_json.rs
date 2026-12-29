//! `vscode-sftp-json.ts`: natizyskunk.sftp's `.vscode/sftp.json`.

use crate::ignore::js_trim;
use crate::js::{parse_jsonc, posix_normalize, Jv};
use crate::schema::{sftp_entries, Passphrase, VsCodeSftpEntry};
use crate::types::DEFAULT_SFTP_IGNORE;
use serde::Serialize;
use std::path::Path;

/// One VS Code sftp.json profile with the top-level defaults merged under it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VsCodeSftpProfile {
    pub name: String,
    pub host: String,
    pub port: Option<u64>,
    pub username: Option<String>,
    pub uses_secret: bool,
    pub private_key_path: Option<String>,
    pub remote_path: String,
    pub context: String,
    pub upload_on_save: bool,
    pub ssh_custom_params: Option<String>,
    pub ignore: Vec<String>,
}

pub fn vs_code_sftp_json_path(workspace_path: &str) -> String {
    Path::new(workspace_path).join(".vscode").join("sftp.json").to_string_lossy().into_owned()
}

/// Parses sftp.json (JSONC, object or array) and returns the entry for the workspace root.
pub fn parse_vs_code_sftp_json(text: &str) -> Result<VsCodeSftpEntry, String> {
    let value = parse_jsonc(text).map_err(|code| format!("sftp.json is not valid JSON ({code})"))?;
    let (items, is_array) = match value {
        Jv::Arr(items) => (items, true),
        other => (vec![other], false),
    };
    let entries = sftp_entries(&items).map_err(|issue| {
        let path = issue.joined_path(if is_array { 0 } else { 1 });
        let path = if path.is_empty() { "config".to_owned() } else { path };
        format!("sftp.json: {path}: {}", issue.message)
    })?;
    let root = entries.iter().position(|e| normalize_context(e.fields.context.as_deref()).is_empty()).unwrap_or(0);
    Ok(entries.into_iter().nth(root).expect("min 1"))
}

/// Profile names in file order; a config without `profiles` has one implicit profile.
pub fn vs_code_sftp_profile_names(entry: &VsCodeSftpEntry) -> Vec<String> {
    let names: Vec<String> = entry.profiles.iter().flatten().map(|(name, _)| name.clone()).collect();
    if !names.is_empty() {
        return names;
    }
    let name = entry.fields.name.as_deref().map(js_trim).unwrap_or("");
    vec![if name.is_empty() { "default".into() } else { name.to_owned() }]
}

pub fn resolve_vs_code_sftp_profile(entry: &VsCodeSftpEntry, profile_name: &str) -> Result<VsCodeSftpProfile, String> {
    let profile_map = entry.profiles.as_deref().unwrap_or(&[]);
    let merged = if profile_map.is_empty() {
        entry.fields.clone()
    } else {
        match profile_map.iter().find(|(name, _)| name == profile_name) {
            Some((_, profile)) => entry.fields.merged_with(profile),
            None => entry.fields.clone(),
        }
    };
    if let Some(protocol) = merged.protocol.as_deref().filter(|p| !p.is_empty())
        && protocol != "sftp"
    {
        return Err(format!("protocol \"{protocol}\" is not supported; only sftp is"));
    }
    let host = merged.host.as_deref().map(js_trim).unwrap_or("");
    if host.is_empty() {
        return Err("no host".into());
    }
    let remote_path = merged.remote_path.as_deref().map(js_trim).unwrap_or("");
    if remote_path.is_empty() {
        return Err("no remotePath".into());
    }
    let private_key_path = merged.private_key_path.clone().filter(|p| !p.is_empty()).map(|p| {
        if p == "~" || p.starts_with("~/") {
            format!("{}{}", home_dir(), &p[1..])
        } else {
            p
        }
    });
    let mut ignore: Vec<String> = Vec::new();
    for pattern in DEFAULT_SFTP_IGNORE.iter().map(|s| s.to_string()).chain(merged.ignore.clone().unwrap_or_default()) {
        if !ignore.contains(&pattern) {
            ignore.push(pattern);
        }
    }
    Ok(VsCodeSftpProfile {
        name: profile_name.to_owned(),
        host: host.to_owned(),
        port: merged.port,
        username: merged.username.clone().filter(|u| !u.is_empty()),
        uses_secret: merged.password.as_deref().is_some_and(|p| !p.is_empty())
            || matches!(merged.passphrase, Some(Passphrase::Str(_))),
        private_key_path,
        remote_path: normalize_remote_path(remote_path),
        context: normalize_context(merged.context.as_deref()),
        upload_on_save: merged.upload_on_save == Some(true),
        ssh_custom_params: merged.ssh_custom_params.clone().filter(|s| !s.is_empty()),
        ignore,
    })
}

pub fn home_dir() -> String {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| dirs::home_dir().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

pub fn normalize_remote_path(remote_path: &str) -> String {
    let normalized = posix_normalize(remote_path);
    if normalized.len() > 1 && normalized.ends_with('/') {
        normalized[..normalized.len() - 1].to_owned()
    } else {
        normalized
    }
}

fn normalize_context(value: Option<&str>) -> String {
    let context = posix_normalize(&value.unwrap_or(".").replace('\\', "/"));
    let trimmed = if let Some(rest) = context.strip_prefix("./") {
        rest
    } else if let Some(rest) = context.strip_prefix('.') {
        rest
    } else {
        &context
    };
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed == "." { String::new() } else { trimmed.to_owned() }
}
