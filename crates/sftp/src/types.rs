//! The source's shared `sftp-types.ts` and the `SshTarget` fields SFTP reads.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEFAULT_SFTP_IGNORE: [&str; 3] = [".vscode", ".git", ".DS_Store"];
pub const DEFAULT_SFTP_TERMINAL_COMMAND: &str = "cd \"${remotePath}\"; exec $SHELL -l";
pub const SFTP_SUDO_PASSWORD_REQUIRED: &str = "zerux-sftp-sudo-password-required";
pub const SFTP_SUDO_PASSWORD_WRONG: &str = "zerux-sftp-sudo-password-wrong";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpConnectionProfile {
    pub name: String,
    pub ssh_target_id: String,
    pub remote_path: String,
    pub upload_on_save: bool,
    pub ignore: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sudo: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpWorkspaceConnections {
    pub active_profile: String,
    pub profiles: Vec<SftpConnectionProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpWorkspaceSummary {
    pub profiles: Vec<String>,
    pub active_profile: String,
    pub ssh_target_id: String,
    pub host_label: Option<String>,
    pub endpoint: Option<String>,
    pub endpoint_error: Option<String>,
    pub remote_path: String,
    pub local_root: String,
    pub upload_on_save: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SftpConfigState {
    #[serde(rename = "missing", rename_all = "camelCase")]
    Missing { has_vs_code_config: bool },
    #[serde(rename = "invalid")]
    Invalid { error: String },
    #[serde(rename = "ok", rename_all = "camelCase")]
    Ok { has_vs_code_config: bool, connections: SftpWorkspaceConnections, summary: SftpWorkspaceSummary },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpRemoteEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub size: u64,
    pub mtime_ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct TransferCounts {
    pub files: u64,
    pub directories: u64,
    pub ignored: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpTransferResult {
    pub files: u64,
    pub directories: u64,
    pub ignored: u64,
    pub bytes: u64,
    pub local_path: String,
    pub remote_path: String,
}

impl SftpTransferResult {
    pub fn new(counts: TransferCounts, local_path: String, remote_path: String) -> Self {
        SftpTransferResult {
            files: counts.files,
            directories: counts.directories,
            ignored: counts.ignored,
            bytes: counts.bytes,
            local_path,
            remote_path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpRemoteFile {
    pub remote_path: String,
    pub exists: bool,
    pub content: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkippedProfile {
    pub profile: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpVsCodeImportResult {
    pub workspace_path: String,
    pub profiles: Vec<String>,
    pub hosts_created: Vec<String>,
    pub hosts_reused: Vec<String>,
    pub hosts_needing_credentials: Vec<String>,
    pub skipped: Vec<SkippedProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedImport {
    pub workspace_path: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpVsCodeImportAllResult {
    pub imported: Vec<SftpVsCodeImportResult>,
    pub already_configured: Vec<String>,
    pub failed: Vec<FailedImport>,
}

/// A saved SSH host. Fields SFTP does not read are kept verbatim in `extra`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshTarget {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_host: Option<String>,
    pub host: String,
    pub port: u32,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file_none: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identities_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gssapi_authentication: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A host to save.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTargetCreateInput {
    pub label: String,
    pub config_host: String,
    pub host: String,
    pub port: u64,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    pub source: String,
}
