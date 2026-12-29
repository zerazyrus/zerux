//! `sftp-vscode-import.ts`.

use crate::ignore::js_trim;
use crate::types::{SftpConnectionProfile, SftpVsCodeImportResult, SftpWorkspaceConnections, SkippedProfile, SshTarget, SshTargetCreateInput};
use crate::vscode_json::{parse_vs_code_sftp_json, resolve_vs_code_sftp_profile, vs_code_sftp_json_path, vs_code_sftp_profile_names, VsCodeSftpProfile};
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

/// Where a ~/.ssh/config alias points; None when the name is not an alias.
#[derive(Debug, Clone, PartialEq)]
pub struct SshAliasRoute {
    pub hostname: String,
    pub port: u64,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SftpTargetDecision {
    #[serde(rename = "reuse", rename_all = "camelCase")]
    Reuse { target: SshTarget, matched_by: &'static str },
    #[serde(rename = "create")]
    Create { input: SshTargetCreateInput },
}

pub fn normalize_ssh_config_alias(alias: Option<&str>) -> String {
    alias.map(|a| js_trim(a).to_lowercase()).unwrap_or_default()
}

/// Maps an sftp.json `host` to an SSH host: same alias first, then same host+port+user, else a new manual host.
pub fn decide_ssh_target(profile: &VsCodeSftpProfile, targets: &[SshTarget], alias_route: Option<&SshAliasRoute>) -> SftpTargetDecision {
    let alias = normalize_ssh_config_alias(Some(&profile.host));
    if let Some(target) = targets.iter().find(|t| {
        normalize_ssh_config_alias(t.config_host.as_deref()) == alias || normalize_ssh_config_alias(Some(&t.label)) == alias
    }) {
        return SftpTargetDecision::Reuse { target: target.clone(), matched_by: "alias" };
    }
    let host = alias_route.map_or(profile.host.as_str(), |r| r.hostname.as_str());
    let port = profile.port.or(alias_route.map(|r| r.port)).unwrap_or(22);
    let username = profile.username.clone().or_else(|| alias_route.map(|r| r.username.clone())).unwrap_or_default();
    if let Some(target) = targets
        .iter()
        .find(|t| t.host.to_lowercase() == host.to_lowercase() && u64::from(t.port) == port && t.username == username)
    {
        return SftpTargetDecision::Reuse { target: target.clone(), matched_by: "endpoint" };
    }
    SftpTargetDecision::Create {
        input: SshTargetCreateInput {
            label: profile.host.clone(),
            config_host: if alias_route.is_some() { profile.host.clone() } else { host.to_owned() },
            host: host.to_owned(),
            port,
            username,
            identity_file: profile.private_key_path.clone(),
            source: "manual".into(),
        },
    }
}

static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^'((?:[^']|'\\'')*)'$").unwrap());

/// VS Code needs `sshCustomParams` single-quoted for its shell; the app quotes the command itself.
pub fn vs_code_terminal_command(ssh_custom_params: Option<&str>) -> Option<String> {
    let value = js_trim(ssh_custom_params?);
    if value.is_empty() {
        return None;
    }
    match QUOTED.captures(value) {
        Some(c) => Some(c[1].replace("'\\''", "'")),
        None => Some(value.to_owned()),
    }
}

fn to_sftp_profile(profile: &VsCodeSftpProfile, ssh_target_id: &str) -> SftpConnectionProfile {
    SftpConnectionProfile {
        name: profile.name.clone(),
        ssh_target_id: ssh_target_id.to_owned(),
        remote_path: profile.remote_path.clone(),
        upload_on_save: profile.upload_on_save,
        ignore: profile.ignore.clone(),
        terminal_command: vs_code_terminal_command(profile.ssh_custom_params.as_deref()),
        sudo: None,
    }
}

/// What the import needs from the SSH host registry.
pub trait ImportDeps {
    fn list_targets(&self) -> Vec<SshTarget>;
    fn add_target(&self, input: SshTargetCreateInput) -> impl Future<Output = Result<SshTarget, String>> + Send;
    fn resolve_alias(&self, alias: &str) -> impl Future<Output = Option<SshAliasRoute>> + Send;
}

/// Copies a workspace's `.vscode/sftp.json` into the app's shape, creating SSH hosts it lacks.
pub async fn import_vs_code_sftp_config(
    workspace_path: &str,
    deps: &impl ImportDeps,
) -> Result<(Option<SftpWorkspaceConnections>, SftpVsCodeImportResult), String> {
    let json_path = vs_code_sftp_json_path(workspace_path);
    let text = tokio::fs::read(&json_path).await.map_err(|e| crate::fs_error::node_fs_error(&e, "open", &json_path))?;
    let entry = parse_vs_code_sftp_json(&String::from_utf8_lossy(&text))?;
    let mut result = SftpVsCodeImportResult {
        workspace_path: workspace_path.to_owned(),
        profiles: vec![],
        hosts_created: vec![],
        hosts_reused: vec![],
        hosts_needing_credentials: vec![],
        skipped: vec![],
    };
    let mut targets = deps.list_targets();
    let mut created_ids: Vec<String> = Vec::new();
    let mut profiles: Vec<SftpConnectionProfile> = Vec::new();

    for name in vs_code_sftp_profile_names(&entry) {
        let profile = match resolve_vs_code_sftp_profile(&entry, &name) {
            Ok(profile) => profile,
            Err(reason) => {
                result.skipped.push(SkippedProfile { profile: name, reason });
                continue;
            }
        };
        if !profile.context.is_empty() {
            result.skipped.push(SkippedProfile {
                profile: name,
                reason: format!("maps subfolder \"{}\" (context), which Zerux does not support", profile.context),
            });
            continue;
        }
        let route = deps.resolve_alias(&profile.host).await;
        let target = match decide_ssh_target(&profile, &targets, route.as_ref()) {
            SftpTargetDecision::Create { input } => {
                let target = deps.add_target(input).await?;
                targets.push(target.clone());
                created_ids.push(target.id.clone());
                result.hosts_created.push(target.label.clone());
                target
            }
            SftpTargetDecision::Reuse { target, .. } => {
                if !created_ids.contains(&target.id) && !result.hosts_reused.contains(&target.label) {
                    result.hosts_reused.push(target.label.clone());
                }
                target
            }
        };
        if profile.uses_secret && !result.hosts_needing_credentials.contains(&target.label) {
            result.hosts_needing_credentials.push(target.label.clone());
        }
        profiles.push(to_sftp_profile(&profile, &target.id));
        result.profiles.push(name);
    }

    if profiles.is_empty() {
        return Ok((None, result));
    }
    let active_profile = match &entry.default_profile {
        Some(default) if result.profiles.contains(default) => default.clone(),
        _ => profiles[0].name.clone(),
    };
    Ok((Some(SftpWorkspaceConnections { active_profile, profiles }), result))
}
