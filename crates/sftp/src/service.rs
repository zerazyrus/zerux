//! SFTP for local folders: connections, transfers and the terminal command, by action.

use crate::connection::{SftpConnection, SftpConnectionPool};
use crate::endpoint::{append_ssh_target_destination_args, resolve_sftp_endpoint, sftp_target_fingerprint, SftpEndpoint};
use crate::host::{AppHost, FileAppHost};
use crate::ignore::IgnoreMatcher;
use crate::js::{js_string, posix_basename, posix_join, quote_posix_shell_unless_plain};
use crate::path_mapping::{local_relative_path, local_to_remote_path, remote_relative_path, remote_to_local_path};
use crate::profile_editing::{active_sftp_profile, with_active_sftp_profile, with_saved_sftp_profile, without_sftp_profile};
use crate::store::SftpConnectionStore;
use crate::sudo_upload::SftpSudoPasswords;
use crate::transfers::{download_path, list_remote_directory, plan_upload, read_remote_file_text, upload_path};
use crate::types::*;
use crate::vscode_import::{import_vs_code_sftp_config, ImportDeps, SshAliasRoute};
use crate::vscode_json::vs_code_sftp_json_path;
use futures::future::{BoxFuture, FutureExt, Shared};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub const CONFIG_CHANGED_CHANNEL: &str = "configChanged";

type SharedEndpoint = Shared<BoxFuture<'static, Result<SftpEndpoint, String>>>;

/// The folder whose connections are used, and the one its files are in.
struct Place {
    config: String,
    root: String,
}

/// Local paths are joined with `/`, which Windows takes too.
fn slashed(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() }
}

struct SftpSession {
    key: String,
    profile: SftpConnectionProfile,
    endpoint: SftpEndpoint,
    ignore: Arc<IgnoreMatcher>,
}

struct Inner {
    /// Where another app's connections can be taken from.
    source: Option<(PathBuf, Arc<FileAppHost>)>,
    store: SftpConnectionStore,
    host: Arc<dyn AppHost>,
    events: broadcast::Sender<(String, Value)>,
    pool: SftpConnectionPool,
    sudo_passwords: SftpSudoPasswords,
    endpoints: Mutex<HashMap<String, SharedEndpoint>>,
}

/// SFTP for local workspaces, configured from the feature's own connection store.
pub struct Service {
    inner: Arc<Inner>,
}

struct HostDeps<'a>(&'a dyn AppHost);

impl ImportDeps for HostDeps<'_> {
    fn list_targets(&self) -> Vec<SshTarget> {
        self.0.list_targets()
    }
    fn add_target(&self, input: SshTargetCreateInput) -> impl Future<Output = Result<SshTarget, String>> + Send {
        self.0.add_target(input)
    }
    fn resolve_alias(&self, alias: &str) -> impl Future<Output = Option<SshAliasRoute>> + Send {
        crate::ssh_config::resolve_user_ssh_config_host(alias)
    }
}

impl Service {
    pub fn new(data_dir: PathBuf, events: broadcast::Sender<(String, Value)>) -> Self {
        let host = Arc::new(FileAppHost::new(data_dir.join("ssh-targets.json")));
        let source = crate::codezera_import::default_source().map(|dir| (dir, Arc::clone(&host)));
        Self::build(data_dir, events, host, source)
    }

    /// `host` supplies the SSH hosts.
    pub fn with_host(data_dir: PathBuf, events: broadcast::Sender<(String, Value)>, host: Arc<dyn AppHost>) -> Self {
        Self::build(data_dir, events, host, None)
    }

    fn build(data_dir: PathBuf, events: broadcast::Sender<(String, Value)>, host: Arc<dyn AppHost>, source: Option<(PathBuf, Arc<FileAppHost>)>) -> Self {
        Service {
            inner: Arc::new(Inner {
                source,
                store: SftpConnectionStore::new(data_dir.join("sftp-connections.json")),
                host,
                events,
                pool: SftpConnectionPool::default(),
                sudo_passwords: SftpSudoPasswords::default(),
                endpoints: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub async fn invoke(&self, action: &str, args: Vec<Value>) -> Result<Value, String> {
        let request = args.first();
        let field = |name: &str| -> Result<Option<&Value>, String> {
            match request {
                None | Some(Value::Null) => {
                    Err(format!("Cannot read properties of {} (reading '{name}')", if request.is_none() { "undefined" } else { "null" }))
                }
                Some(Value::Object(map)) => Ok(map.get(name)),
                Some(_) => Ok(None),
            }
        };
        let absolute = |name: &str| -> Result<String, String> {
            match field(name)? {
                Some(Value::String(s)) if Path::new(s).is_absolute() => Ok(slashed(s)),
                _ => Err(format!("{name} must be an absolute path")),
            }
        };
        // Worktrees of a project share its connections; files map to the worktree in use.
        let place = || -> Result<Place, String> {
            let root = absolute("workspacePath")?;
            let config = if field("projectPath")?.is_none_or(Value::is_null) { root.clone() } else { absolute("projectPath")? };
            Ok(Place { config, root })
        };
        let to_json = |value: &dyn erased::Ser| value.to_json();
        let s = &self.inner;
        match action {
            "getState" => Ok(to_json(&s.get_state(&place()?).await)),
            "listTargets" => Ok(to_json(&s.host.list_targets())),
            "setProfile" => {
                let workspace = place()?;
                Ok(to_json(&s.set_profile(&workspace, &js_string(field("profile")?)).await?))
            }
            "saveProfile" => {
                let previous_name = match field("previousName")? {
                    Some(Value::Null) => None,
                    other => Some(js_string(other)),
                };
                let profile_value = field("profile")?.cloned();
                let workspace = place()?;
                let profile = parse_profile_arg(profile_value)?;
                Ok(to_json(&s.save_profile(&workspace, previous_name.as_deref(), &profile).await?))
            }
            "deleteProfile" => {
                let workspace = place()?;
                Ok(to_json(&s.delete_profile(&workspace, &js_string(field("profile")?)).await?))
            }
            "importFromVsCode" => Ok(to_json(&s.import_from_vs_code(&place()?).await?)),
            "importAllFromVsCode" => {
                let paths: Vec<String> = match field("workspacePaths")? {
                    Some(Value::Array(paths)) => paths.iter().filter_map(Value::as_str).map(slashed).collect(),
                    _ => return Err("workspacePaths must be a list".into()),
                };
                Ok(to_json(&s.import_all_from_vs_code(&paths).await))
            }
            "canImportFromCodezera" => Ok(json!(s.source.as_ref().is_some_and(|(dir, _)| crate::codezera_import::found(dir)))),
            "importFromCodezera" => {
                let (dir, host) = s.source.as_ref().ok_or("There is nothing to import.")?;
                let result = crate::codezera_import::run(dir, &s.store, host).await?;
                let _ = s.events.send((CONFIG_CHANGED_CHANNEL.to_owned(), result["imported"].clone()));
                Ok(result)
            }
            "addTarget" => {
                let input = serde_json::from_value(field("target")?.cloned().unwrap_or_default()).map_err(|e| e.to_string())?;
                Ok(to_json(&s.host.add_target(input).await?))
            }
            "resolveAlias" => {
                let route = crate::ssh_config::resolve_user_ssh_config_host(&js_string(field("alias")?)).await;
                Ok(route.map_or(Value::Null, |r| json!({ "host": r.hostname, "port": r.port, "username": r.username })))
            }
            "sshAliases" => Ok(json!(tokio::task::spawn_blocking(crate::ssh_config::load_user_ssh_config_aliases).await.map_err(|e| e.to_string())?)),
            "list" => {
                let workspace = place()?;
                Ok(to_json(&s.list(&workspace, &js_string(field("remotePath")?)).await?))
            }
            "downloadRemote" => {
                let workspace = place()?;
                Ok(to_json(&s.download_remote(&workspace, &js_string(field("remotePath")?)).await?))
            }
            "downloadLocal" => Ok(to_json(&s.download_local(&place()?, &absolute("localPath")?).await?)),
            "upload" => Ok(to_json(&s.upload(&place()?, &absolute("localPath")?).await?)),
            "uploadOnSave" => Ok(to_json(&s.upload_on_save(&place()?, &absolute("localPath")?).await?)),
            "readRemoteFile" => Ok(to_json(&s.read_remote_file(&place()?, &absolute("localPath")?).await?)),
            "sshCommand" => Ok(Value::String(s.ssh_command(&place()?).await?)),
            "setSudoPassword" => {
                let workspace = place()?;
                let password = match field("password")? {
                    Some(Value::String(p)) => p.clone(),
                    _ => String::new(),
                };
                s.set_sudo_password(&workspace, &password).await?;
                Ok(Value::Null)
            }
            "disconnect" => {
                s.invalidate(&place()?);
                Ok(Value::Null)
            }
            other => Err(format!("No handler registered for '{other}'")),
        }
    }

    /// Forgets sudo passwords and closes every connection (the source app does this on quit).
    pub fn dispose(&self) {
        self.inner.sudo_passwords.clear();
        self.inner.pool.close_all();
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.dispose();
    }
}

mod erased {
    pub trait Ser {
        fn to_json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Ser for T {
        fn to_json(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
        }
    }
}

/// The form's profile, read the way the TS reads its fields (a missing one throws a TypeError).
fn parse_profile_arg(value: Option<Value>) -> Result<SftpConnectionProfile, String> {
    let Some(Value::Object(map)) = value else {
        return Err(format!("Cannot read properties of {} (reading 'name')", if value.is_none() { "undefined" } else { "null" }));
    };
    let string = |key: &str| -> Result<String, String> {
        match map.get(key) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(other) if key == "sshTargetId" => Ok(js_string(Some(other))),
            None if key == "sshTargetId" => Ok("undefined".into()),
            _ => Err(format!("profile.{key}.trim is not a function")),
        }
    };
    let ignore = match map.get("ignore") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => Ok(s.clone()),
                _ => Err("pattern.trim is not a function".to_owned()),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("Cannot read properties of undefined (reading 'map')".into()),
    };
    Ok(SftpConnectionProfile {
        name: string("name")?,
        ssh_target_id: string("sshTargetId")?,
        remote_path: string("remotePath")?,
        upload_on_save: map.get("uploadOnSave").and_then(Value::as_bool).unwrap_or(false),
        ignore,
        terminal_command: map.get("terminalCommand").and_then(Value::as_str).map(str::to_owned),
        sudo: map.get("sudo").and_then(Value::as_bool),
    })
}

fn has_vs_code_config(workspace_path: &str) -> bool {
    Path::new(&vs_code_sftp_json_path(workspace_path)).exists()
}

impl Inner {
    async fn get_state(&self, at: &Place) -> SftpConfigState {
        let has_vs_code_config = has_vs_code_config(&at.config);
        let connections = match self.store.get(&at.config).await {
            Ok(Some(connections)) => connections,
            Ok(None) => return SftpConfigState::Missing { has_vs_code_config },
            Err(error) => return SftpConfigState::Invalid { error },
        };
        let profile = active_sftp_profile(&connections).clone();
        let target = self.find_target(&profile.ssh_target_id);
        let (endpoint, endpoint_error) = match self.endpoint_for(at, &profile).await {
            Ok(endpoint) => (Some(endpoint.label), None),
            Err(error) => (None, Some(error)),
        };
        SftpConfigState::Ok {
            has_vs_code_config,
            summary: SftpWorkspaceSummary {
                profiles: connections.profiles.iter().map(|p| p.name.clone()).collect(),
                active_profile: profile.name.clone(),
                ssh_target_id: profile.ssh_target_id.clone(),
                host_label: target.map(|t| t.label),
                endpoint,
                endpoint_error,
                remote_path: profile.remote_path.clone(),
                local_root: at.root.clone(),
                upload_on_save: profile.upload_on_save,
            },
            connections,
        }
    }

    async fn set_profile(&self, at: &Place, profile: &str) -> Result<SftpConfigState, String> {
        let connections = self.store.get(&at.config).await?;
        self.write(at, Some(with_active_sftp_profile(connections.as_ref(), profile)?)).await?;
        Ok(self.get_state(at).await)
    }

    async fn save_profile(&self, at: &Place, previous_name: Option<&str>, profile: &SftpConnectionProfile) -> Result<SftpConfigState, String> {
        let connections = self.store.get(&at.config).await?;
        let targets = self.host.list_targets();
        let next = with_saved_sftp_profile(connections.as_ref(), previous_name, profile, &targets)?;
        self.write(at, Some(next)).await?;
        Ok(self.get_state(at).await)
    }

    async fn delete_profile(&self, at: &Place, profile: &str) -> Result<SftpConfigState, String> {
        let connections = self.store.get(&at.config).await?;
        self.write(at, without_sftp_profile(connections.as_ref(), profile)?).await?;
        Ok(self.get_state(at).await)
    }

    async fn import_from_vs_code(&self, at: &Place) -> Result<SftpVsCodeImportResult, String> {
        let (connections, result) = import_vs_code_sftp_config(&at.config, &HostDeps(self.host.as_ref())).await?;
        if let Some(connections) = connections {
            self.write(at, Some(connections)).await?;
        }
        Ok(result)
    }

    async fn import_all_from_vs_code(&self, workspace_paths: &[String]) -> SftpVsCodeImportAllResult {
        let mut summary = SftpVsCodeImportAllResult::default();
        for workspace_path in workspace_paths {
            let at = &Place { config: workspace_path.clone(), root: workspace_path.clone() };
            if !has_vs_code_config(&at.config) {
                continue;
            }
            let outcome = async {
                if self.store.get(&at.config).await?.is_some() {
                    return Ok(None);
                }
                self.import_from_vs_code(at).await.map(Some)
            }
            .await;
            match outcome {
                Ok(None) => summary.already_configured.push(workspace_path.clone()),
                Ok(Some(result)) => summary.imported.push(result),
                Err(error) => summary.failed.push(FailedImport { workspace_path: workspace_path.clone(), error }),
            }
        }
        summary
    }

    async fn list(&self, at: &Place, remote_dir: &str) -> Result<Vec<SftpRemoteEntry>, String> {
        let session = self.require_session(at).await?;
        let relative_dir = remote_relative_path(&session.profile.remote_path, remote_dir)?;
        let connection = self.connect(&session).await?;
        let ignore = session.ignore.clone();
        list_remote_directory(&connection.sftp, remote_dir, move |name, is_dir| ignore.is_ignored(&posix_join(&[&relative_dir, name]), is_dir)).await
    }

    async fn download_remote(&self, at: &Place, remote_path: &str) -> Result<SftpTransferResult, String> {
        let session = self.require_session(at).await?;
        let relative_path = remote_relative_path(&session.profile.remote_path, remote_path)?;
        let local_path = remote_to_local_path(&at.root, &session.profile.remote_path, remote_path)?;
        let connection = self.connect(&session).await?;
        let ignore = session.ignore.clone();
        let counts = download_path(&connection.sftp, remote_path, &local_path, &relative_path, &|p, d| ignore.is_ignored(p, d)).await?;
        Ok(SftpTransferResult::new(counts, local_path, remote_path.to_owned()))
    }

    async fn download_local(&self, at: &Place, local_path: &str) -> Result<SftpTransferResult, String> {
        let session = self.require_session(at).await?;
        let remote_path = local_to_remote_path(&at.root, &session.profile.remote_path, local_path)?;
        let relative_path = local_relative_path(&at.root, local_path)?;
        let connection = self.connect(&session).await?;
        let ignore = session.ignore.clone();
        let counts = download_path(&connection.sftp, &remote_path, local_path, &relative_path, &|p, d| ignore.is_ignored(p, d)).await?;
        Ok(SftpTransferResult::new(counts, local_path.to_owned(), remote_path))
    }

    async fn upload(&self, at: &Place, local_path: &str) -> Result<SftpTransferResult, String> {
        let session = self.require_session(at).await?;
        self.upload_with(at, &session, local_path).await
    }

    async fn upload_on_save(&self, at: &Place, local_path: &str) -> Result<Option<SftpTransferResult>, String> {
        let Some(session) = self.session(at).await? else { return Ok(None) };
        if !session.profile.upload_on_save {
            return Ok(None);
        }
        let Ok(relative_path) = local_relative_path(&at.root, local_path) else { return Ok(None) };
        if session.ignore.is_ignored(&relative_path, false) {
            return Ok(None);
        }
        self.upload_with(at, &session, local_path).await.map(Some)
    }

    async fn read_remote_file(&self, at: &Place, local_path: &str) -> Result<SftpRemoteFile, String> {
        let session = self.require_session(at).await?;
        let remote_path = local_to_remote_path(&at.root, &session.profile.remote_path, local_path)?;
        let connection = self.connect(&session).await?;
        let content = read_remote_file_text(&connection.sftp, &remote_path).await?;
        Ok(SftpRemoteFile {
            remote_path,
            exists: content.is_some(),
            content: content.unwrap_or_default(),
            label: format!("server ({})", session.profile.name),
        })
    }

    /// `ssh -t <host> <terminal command>`, routed like the app's own system ssh.
    async fn ssh_command(&self, at: &Place) -> Result<String, String> {
        let session = self.require_session(at).await?;
        Ok(build_ssh_command(&session.profile, &session.endpoint.target))
    }

    async fn set_sudo_password(&self, at: &Place, password: &str) -> Result<(), String> {
        let session = self.require_session(at).await?;
        self.sudo_passwords.set(&session.profile.ssh_target_id, password)
    }

    /// Drops cached endpoints and connections, e.g. after the config or an SSH host changed.
    fn invalidate(&self, at: &Place) {
        let prefix = format!("{}\0", at.config);
        self.endpoints.lock().unwrap().retain(|key, _| !key.starts_with(&prefix));
        self.pool.close_matching(&prefix);
    }

    async fn write(&self, at: &Place, connections: Option<SftpWorkspaceConnections>) -> Result<(), String> {
        self.store.set(&at.config, connections).await?;
        self.invalidate(at);
        let _ = self.events.send((CONFIG_CHANGED_CHANNEL.to_owned(), json!([at.config])));
        Ok(())
    }

    fn find_target(&self, ssh_target_id: &str) -> Option<SshTarget> {
        self.host.list_targets().into_iter().find(|t| t.id == ssh_target_id)
    }

    async fn upload_with(&self, at: &Place, session: &SftpSession, local_path: &str) -> Result<SftpTransferResult, String> {
        let remote_path = local_to_remote_path(&at.root, &session.profile.remote_path, local_path)?;
        let relative_path = local_relative_path(&at.root, local_path)?;
        let ignore = session.ignore.clone();
        let (local, remote) = (local_path.to_owned(), remote_path.clone());
        let plan = tokio::task::spawn_blocking(move || plan_upload(&local, &remote, &relative_path, &|p, d| ignore.is_ignored(p, d)))
            .await
            .map_err(|e| e.to_string())??;
        let connection = self.connect(session).await?;
        let counts = if session.profile.sudo == Some(true) {
            self.sudo_passwords.upload(&connection, &plan, &session.profile.ssh_target_id, &session.endpoint.label).await?
        } else {
            upload_path(&connection.sftp, &plan).await?
        };
        Ok(SftpTransferResult::new(counts, local_path.to_owned(), remote_path))
    }

    async fn connect(&self, session: &SftpSession) -> Result<Arc<SftpConnection>, String> {
        self.pool.acquire(&session.key, &session.endpoint).await
    }

    fn session_key(&self, at: &Place, profile: &SftpConnectionProfile) -> String {
        let fingerprint = self.find_target(&profile.ssh_target_id).map_or_else(|| profile.ssh_target_id.clone(), |t| sftp_target_fingerprint(&t));
        format!("{}\0{}\0{fingerprint}", at.config, profile.name)
    }

    async fn endpoint_for(&self, at: &Place, profile: &SftpConnectionProfile) -> Result<SftpEndpoint, String> {
        let key = self.session_key(at, profile);
        let endpoint = {
            let mut endpoints = self.endpoints.lock().unwrap();
            endpoints
                .entry(key.clone())
                .or_insert_with(|| match self.find_target(&profile.ssh_target_id) {
                    Some(target) => async move { resolve_sftp_endpoint(&target).await }.boxed().shared(),
                    None => {
                        let message = format!("The SSH host of profile \"{}\" was removed from Zerux; edit it", profile.name);
                        async move { Err(message) }.boxed().shared()
                    }
                })
                .clone()
        };
        let result = endpoint.clone().await;
        if result.is_err() {
            // A failed resolution (host fixed later) must be retried on the next call.
            let mut endpoints = self.endpoints.lock().unwrap();
            if endpoints.get(&key).is_some_and(|current| current.ptr_eq(&endpoint)) {
                endpoints.remove(&key);
            }
        }
        result
    }

    async fn session(&self, at: &Place) -> Result<Option<SftpSession>, String> {
        let Some(connections) = self.store.get(&at.config).await? else { return Ok(None) };
        let profile = active_sftp_profile(&connections).clone();
        Ok(Some(SftpSession {
            key: self.session_key(at, &profile),
            endpoint: self.endpoint_for(at, &profile).await?,
            ignore: Arc::new(IgnoreMatcher::new(&profile.ignore)),
            profile,
        }))
    }

    async fn require_session(&self, at: &Place) -> Result<SftpSession, String> {
        self.session(at)
            .await?
            .ok_or_else(|| format!("No SFTP connection for {}", posix_basename(&at.config)))
    }
}

/// `['ssh', '-t', ...destinationArgs, remoteCommand]`, each word quoted unless plain.
pub fn build_ssh_command(profile: &SftpConnectionProfile, target: &SshTarget) -> String {
    let mut args = vec!["ssh".to_owned(), "-t".to_owned()];
    append_ssh_target_destination_args(&mut args, target);
    let remote_command = profile.terminal_command.as_deref().unwrap_or(DEFAULT_SFTP_TERMINAL_COMMAND).replace("${remotePath}", &profile.remote_path);
    args.push(remote_command);
    args.iter().map(|a| quote_posix_shell_unless_plain(a)).collect::<Vec<_>>().join(" ")
}
