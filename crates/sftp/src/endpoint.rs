//! `sftp-endpoint.ts` plus the app's SSH helpers it builds on: effective endpoint
//! (`ssh-connect-config.ts`), key/agent resolution (`ssh-auth-resolution.ts`), proxy
//! (`ssh-proxy-command.ts`) and system ssh destination args (`system-ssh-args.ts`).

use crate::js::quote_posix_shell;
use crate::ssh_config::{resolve_ssh_config_home_path, resolve_with_ssh_g, SshResolvedConfig};
use crate::types::SshTarget;
use std::io::Read;

/// An SSH host merged with `ssh -G`.
#[derive(Debug, Clone)]
pub struct SftpEndpoint {
    pub target: SshTarget,
    pub resolved: Option<SshResolvedConfig>,
    /// `user@host:port` after alias resolution.
    pub label: String,
}

pub fn is_open_ssh_config_backed_target(target: &SshTarget) -> bool {
    match target.source.as_deref() {
        Some("ssh-config") => true,
        Some("manual") => false,
        _ => target.config_host.as_deref().is_some_and(|c| !c.is_empty() && c != target.host),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

fn resolved_hostname(resolved: Option<&SshResolvedConfig>) -> Option<&str> {
    resolved.map(|r| r.hostname.as_str()).filter(|h| !h.is_empty())
}

fn should_use_resolved_endpoint(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> bool {
    let Some(config_host) = non_empty(target.config_host.as_deref()) else { return false };
    if resolved_hostname(resolved).is_none() {
        return false;
    }
    let host = crate::ignore::js_trim(&target.host);
    host.is_empty() || host == config_host || host == target.label
}

fn effective_host(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> String {
    if is_open_ssh_config_backed_target(target)
        && let Some(h) = resolved_hostname(resolved)
    {
        return h.to_owned();
    }
    if should_use_resolved_endpoint(target, resolved) {
        return resolved_hostname(resolved).unwrap().to_owned();
    }
    non_empty(Some(&target.host)).or(resolved_hostname(resolved)).unwrap_or(&target.label).to_owned()
}

fn effective_port(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> u32 {
    let resolved_port = resolved.map_or(0, |r| r.port);
    if is_open_ssh_config_backed_target(target) && resolved.is_some() {
        return [resolved_port, target.port].into_iter().find(|p| *p != 0).unwrap_or(22);
    }
    if non_empty(target.config_host.as_deref()).is_some() && target.port == 22 && resolved_port != 0 {
        return resolved_port;
    }
    [target.port, resolved_port].into_iter().find(|p| *p != 0).unwrap_or(22)
}

/// `resolveEffectiveSshEndpoint`.
pub fn resolve_effective_ssh_endpoint(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> (String, u32, String) {
    let username = match resolved {
        Some(r) if is_open_ssh_config_backed_target(target) => r.user.clone().unwrap_or_else(|| target.username.clone()),
        _ => non_empty(Some(&target.username))
            .or(resolved.and_then(|r| non_empty(r.user.as_deref())))
            .unwrap_or("")
            .to_owned(),
    };
    (effective_host(target, resolved), effective_port(target, resolved), username)
}

pub async fn resolve_sftp_endpoint(target: &SshTarget) -> Result<SftpEndpoint, String> {
    let alias = non_empty(target.config_host.as_deref()).unwrap_or(&target.label).to_owned();
    let resolved = resolve_with_ssh_g(&alias).await;
    let (host, port, username) = resolve_effective_ssh_endpoint(target, resolved.as_ref());
    if username.is_empty() {
        return Err(format!("SSH host \"{}\" has no username; set one in Settings › SSH Hosts", target.label));
    }
    Ok(SftpEndpoint { target: target.clone(), resolved, label: format!("{username}@{host}:{port}") })
}

/// Key that changes whenever a routing-relevant field of the target changes.
pub fn sftp_target_fingerprint(target: &SshTarget) -> String {
    serde_json::json!([
        target.id,
        target.config_host,
        target.host,
        target.port,
        target.username,
        target.identity_file,
        target.identity_agent,
        target.identities_only,
        target.jump_host,
        target.proxy_command,
        target.source
    ])
    .to_string()
}

// ---------------------------------------------------------------------------------------------
// Keys and agent.

const DEFAULT_KEY_NAMES: [&str; 5] = ["id_ed25519", "id_rsa", "id_ecdsa", "id_dsa", "id_xmss"];
const DEFAULT_SECURITY_KEY_NAMES: [&str; 2] = ["id_ed25519_sk", "id_ecdsa_sk"];
const MAX_SSH_IDENTITY_FILE_BYTES: u64 = 1024 * 1024;

fn expanded_default_key_paths() -> Vec<String> {
    DEFAULT_KEY_NAMES
        .iter()
        .chain(DEFAULT_SECURITY_KEY_NAMES.iter())
        .map(|name| resolve_ssh_config_home_path(&format!("~/.ssh/{name}")))
        .collect()
}

#[derive(Debug, Clone)]
pub struct PrivateKeyFile {
    pub path: String,
    pub contents: Vec<u8>,
}

/// Bounded regular-file read; None when absent or unreadable.
pub fn read_identity_file(path: &str) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SSH_IDENTITY_FILE_BYTES {
        return None;
    }
    let mut contents = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_SSH_IDENTITY_FILE_BYTES + 1).read_to_end(&mut contents).ok()?;
    Some(contents)
}

fn read_private_key(path: &str) -> Option<PrivateKeyFile> {
    read_identity_file(&resolve_ssh_config_home_path(path)).map(|contents| PrivateKeyFile { path: path.to_owned(), contents })
}

fn read_private_keys(paths: &[String]) -> Vec<PrivateKeyFile> {
    paths.iter().filter_map(|p| read_private_key(p)).collect()
}

pub fn resolve_identity_file_paths(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Vec<String> {
    if let Some(r) = resolved
        && is_open_ssh_config_backed_target(target)
    {
        return r.identity_file.clone();
    }
    if let Some(file) = non_empty(target.identity_file.as_deref()) {
        return vec![file.to_owned()];
    }
    resolved.map(|r| r.identity_file.clone()).unwrap_or_default()
}

fn resolve_explicit_private_key_paths(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Vec<String> {
    let defaults = expanded_default_key_paths();
    let resolved_identities: Vec<String> =
        resolved.map(|r| r.identity_file.iter().filter(|f| !defaults.contains(f)).cloned().collect()).unwrap_or_default();
    if resolved.is_some() && is_open_ssh_config_backed_target(target) {
        return resolved_identities;
    }
    if let Some(file) = non_empty(target.identity_file.as_deref()) {
        return vec![file.to_owned()];
    }
    resolved_identities
}

/// `resolvePrivateKeys`.
pub fn resolve_private_keys(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Vec<PrivateKeyFile> {
    let paths = resolve_identity_file_paths(target, resolved);
    if !paths.is_empty()
        || resolved.is_some()
        || non_empty(target.identity_file.as_deref()).is_some()
        || target.identity_file_none == Some(true)
    {
        return read_private_keys(&paths);
    }
    DEFAULT_KEY_NAMES
        .iter()
        .find_map(|name| read_private_key(&format!("~/.ssh/{name}")))
        .into_iter()
        .collect()
}

pub fn is_unencrypted_private_key(contents: &[u8]) -> bool {
    std::str::from_utf8(contents).is_ok_and(|text| russh::keys::decode_secret_key(text, None).is_ok())
}

fn resolve_unencrypted_explicit_private_keys(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Vec<PrivateKeyFile> {
    read_private_keys(&resolve_explicit_private_key_paths(target, resolved))
        .into_iter()
        .filter(|k| is_unencrypted_private_key(&k.contents))
        .collect()
}

fn expand_identity_agent_env(value: &str) -> Option<String> {
    if value == "SSH_AUTH_SOCK" {
        return std::env::var("SSH_AUTH_SOCK").ok().filter(|v| !v.is_empty());
    }
    let re = regex::Regex::new(r"\$(\w+)|\$\{([^}]+)\}").unwrap();
    let mut missing = false;
    let out = re.replace_all(value, |caps: &regex::Captures| {
        let name = caps.get(1).or(caps.get(2)).map_or("", |m| m.as_str());
        std::env::var(name).unwrap_or_else(|_| {
            missing = true;
            String::new()
        })
    });
    (!missing).then(|| out.into_owned())
}

/// `resolveAgentSocket`.
pub fn resolve_agent_socket(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Option<String> {
    let resolved_agent = resolved.and_then(|r| r.identity_agent.clone());
    let configured = if is_open_ssh_config_backed_target(target) {
        resolved_agent.or_else(|| target.identity_agent.clone())
    } else {
        target.identity_agent.clone().or(resolved_agent)
    };
    match configured {
        Some(value) => {
            let trimmed = crate::ignore::js_trim(&value);
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                None
            } else {
                expand_identity_agent_env(&resolve_ssh_config_home_path(trimmed))
            }
        }
        None => std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|v| !v.is_empty())
            // Where the agent of Windows listens; nothing sets the variable there.
            .or_else(|| cfg!(windows).then(|| r"\\.\pipe\openssh-ssh-agent".to_owned())),
    }
}

/// The agent ssh2 would use: the socket, optionally limited to the IdentityFile public keys.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub socket: String,
    /// Some when IdentitiesOnly limits agent identities to these keys.
    pub allowed_keys: Option<Vec<russh::keys::PublicKey>>,
}

fn parse_public_key_file(path: &str) -> Option<russh::keys::PublicKey> {
    let contents = read_identity_file(path)?;
    let text = std::str::from_utf8(&contents).ok()?;
    if let Ok(key) = russh::keys::PublicKey::from_openssh(crate::ignore::js_trim(text)) {
        return Some(key);
    }
    russh::keys::decode_secret_key(text, None).ok().map(|k| k.public_key().clone())
}

fn resolve_agent_config(socket: String, target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Option<AgentConfig> {
    let identities_only = if is_open_ssh_config_backed_target(target) {
        resolved.map(|r| r.identities_only).or(target.identities_only).unwrap_or(false)
    } else {
        target.identities_only == Some(true) || resolved.is_some_and(|r| r.identities_only)
    };
    if !identities_only {
        return Some(AgentConfig { socket, allowed_keys: None });
    }
    let keys: Vec<_> = resolve_identity_file_paths(target, resolved)
        .iter()
        .filter_map(|path| {
            let path = resolve_ssh_config_home_path(path);
            parse_public_key_file(&format!("{path}.pub")).or_else(|| parse_public_key_file(&path))
        })
        .collect();
    if keys.is_empty() {
        return None;
    }
    Some(AgentConfig { socket, allowed_keys: Some(keys) })
}

/// What `openSftpConnectConfig` hands ssh2.
#[derive(Debug, Clone)]
pub struct ConnectPlan {
    pub host: String,
    pub port: u32,
    pub username: String,
    pub agent: Option<AgentConfig>,
    pub keys: Vec<PrivateKeyFile>,
    pub proxy: Option<EffectiveProxy>,
}

pub fn open_sftp_connect_plan(endpoint: &SftpEndpoint) -> ConnectPlan {
    let target = &endpoint.target;
    let resolved = endpoint.resolved.as_ref();
    let keys = resolve_private_keys(target, resolved);
    let all_unencrypted = !keys.is_empty() && keys.iter().all(|k| is_unencrypted_private_key(&k.contents));
    let (host, port, username) = resolve_effective_ssh_endpoint(target, resolved);
    let agent = resolve_agent_socket(target, resolved).and_then(|socket| resolve_agent_config(socket, target, resolved));
    let include_private_key = if all_unencrypted { true } else { agent.is_none() };
    let keys = if include_private_key { resolve_private_keys(target, resolved) } else { resolve_unencrypted_explicit_private_keys(target, resolved) };
    ConnectPlan { host, port, username, agent, keys, proxy: resolve_effective_proxy(target, resolved) }
}

// ---------------------------------------------------------------------------------------------
// Proxy.

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EffectiveProxy {
    #[serde(rename = "proxy-command")]
    ProxyCommand { command: String },
    #[serde(rename = "jump-host", rename_all = "camelCase")]
    JumpHost { jump_host: String },
}

pub fn resolve_effective_proxy(target: &SshTarget, resolved: Option<&SshResolvedConfig>) -> Option<EffectiveProxy> {
    if let Some(r) = resolved
        && is_open_ssh_config_backed_target(target)
    {
        if let Some(command) = non_empty(r.proxy_command.as_deref()) {
            return Some(EffectiveProxy::ProxyCommand { command: command.to_owned() });
        }
        return non_empty(r.proxy_jump.as_deref()).map(|j| EffectiveProxy::JumpHost { jump_host: j.to_owned() });
    }
    if let Some(command) = non_empty(target.proxy_command.as_deref()) {
        return Some(EffectiveProxy::ProxyCommand { command: command.to_owned() });
    }
    if let Some(command) = resolved.and_then(|r| non_empty(r.proxy_command.as_deref())) {
        return Some(EffectiveProxy::ProxyCommand { command: command.to_owned() });
    }
    non_empty(target.jump_host.as_deref())
        .or(resolved.and_then(|r| non_empty(r.proxy_jump.as_deref())))
        .map(|j| EffectiveProxy::JumpHost { jump_host: j.to_owned() })
}

/// Program and argv the proxy process runs.
pub fn proxy_spawn_args(proxy: &EffectiveProxy, host: &str, port: u32, user: &str) -> (String, Vec<String>) {
    match proxy {
        EffectiveProxy::JumpHost { jump_host } => {
            let hops: Vec<&str> = jump_host.split(',').map(crate::ignore::js_trim).filter(|h| !h.is_empty()).collect();
            let destination = hops.last().copied().unwrap_or(jump_host.as_str());
            let mut args = vec!["-W".to_owned(), format!("{host}:{port}")];
            if hops.len() > 1 {
                args.push("-J".into());
                args.push(hops[..hops.len() - 1].join(","));
            }
            args.push("--".into());
            args.push(destination.to_owned());
            ("ssh".into(), args)
        }
        EffectiveProxy::ProxyCommand { command } => {
            let re = regex::Regex::new("%([hpr])").unwrap();
            let expanded = re.replace_all(command, |caps: &regex::Captures| match &caps[1] {
                "h" => quote_posix_shell(host),
                "p" => quote_posix_shell(&port.to_string()),
                _ => quote_posix_shell(user),
            });
            ("/bin/sh".into(), vec!["-c".into(), expanded.into_owned()])
        }
    }
}

// ---------------------------------------------------------------------------------------------
// System ssh destination args (`appendSshTargetDestinationArgs` without loopback/alias-claim options).

pub fn append_ssh_target_destination_args(args: &mut Vec<String>, target: &SshTarget) {
    let use_config_host = non_empty(target.config_host.as_deref()).is_some() && is_open_ssh_config_backed_target(target);
    if !use_config_host && target.port != 22 {
        args.push("-p".into());
        args.push(target.port.to_string());
    }
    if !use_config_host && let Some(file) = non_empty(target.identity_file.as_deref()) {
        args.push("-i".into());
        args.push(file.to_owned());
    } else if !use_config_host && target.identity_file_none == Some(true) {
        args.push("-o".into());
        args.push("IdentityFile=none".into());
    }
    if !use_config_host && let Some(agent) = non_empty(target.identity_agent.as_deref()) {
        args.push("-o".into());
        args.push(format!("IdentityAgent={agent}"));
    }
    if !use_config_host && target.identities_only == Some(true) {
        args.push("-o".into());
        args.push("IdentitiesOnly=yes".into());
    }
    if !use_config_host && target.gssapi_authentication == Some(true) {
        args.push("-o".into());
        args.push("GSSAPIAuthentication=yes".into());
    }
    if !use_config_host && let Some(jump) = non_empty(target.jump_host.as_deref()) {
        args.push("-J".into());
        args.push(jump.to_owned());
    }
    if !use_config_host && let Some(command) = non_empty(target.proxy_command.as_deref()) {
        args.push("-o".into());
        args.push(format!("ProxyCommand={command}"));
    }
    let host = non_empty(target.config_host.as_deref()).unwrap_or(&target.host);
    let user_host = if use_config_host || target.username.is_empty() { host.to_owned() } else { format!("{}@{host}", target.username) };
    args.push("--".into());
    args.push(user_host);
}
