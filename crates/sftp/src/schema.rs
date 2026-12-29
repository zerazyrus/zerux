//! The zod v4 schemas of the TS (`vscode-sftp-json.ts`, `sftp-connection-store.ts`), reporting
//! the first issue with zod's path and message.

use crate::js::Jv;
use crate::types::{SftpConnectionProfile, SftpWorkspaceConnections};
use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq)]
pub enum PathSeg {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct Issue {
    pub path: Vec<PathSeg>,
    pub message: String,
}

impl Issue {
    fn new(message: String) -> Self {
        Issue { path: Vec::new(), message }
    }
    fn at(mut self, seg: PathSeg) -> Self {
        self.path.insert(0, seg);
        self
    }
    pub fn joined_path(&self, skip: usize) -> String {
        self.path
            .iter()
            .skip(skip)
            .map(|seg| match seg {
                PathSeg::Key(k) => k.clone(),
                PathSeg::Index(i) => i.to_string(),
            })
            .collect::<Vec<_>>()
            .join(".")
    }
}

type V<T> = Result<T, Issue>;

fn invalid_type(expected: &str, value: Option<&Jv>) -> Issue {
    let received = value.map_or("undefined", Jv::zod_type);
    Issue::new(format!("Invalid input: expected {expected}, received {received}"))
}

fn field<'a>(entries: &'a [(String, Jv)], key: &str) -> Option<&'a Jv> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn string(value: Option<&Jv>) -> V<String> {
    match value {
        Some(Jv::Str(s)) => Ok(s.clone()),
        other => Err(invalid_type("string", other)),
    }
}

fn string_min1(value: Option<&Jv>) -> V<String> {
    let s = string(value)?;
    if s.is_empty() {
        return Err(Issue::new("Too small: expected string to have >=1 characters".into()));
    }
    Ok(s)
}

fn boolean(value: Option<&Jv>) -> V<bool> {
    match value {
        Some(Jv::Bool(b)) => Ok(*b),
        other => Err(invalid_type("boolean", other)),
    }
}

fn opt<T>(value: Option<&Jv>, parse: impl Fn(Option<&Jv>) -> V<T>) -> V<Option<T>> {
    match value {
        None => Ok(None),
        some => parse(some).map(Some),
    }
}

fn keyed<T>(key: &str, result: V<T>) -> V<T> {
    result.map_err(|issue| issue.at(PathSeg::Key(key.to_owned())))
}

fn string_array(value: Option<&Jv>) -> V<Vec<String>> {
    match value {
        Some(Jv::Arr(items)) => items
            .iter()
            .enumerate()
            .map(|(i, item)| string(Some(item)).map_err(|e| e.at(PathSeg::Index(i))))
            .collect(),
        other => Err(invalid_type("array", other)),
    }
}

fn positive_int(value: Option<&Jv>) -> V<u64> {
    match value {
        Some(Jv::Num(n)) if n.is_finite() => {
            if n.fract() != 0.0 {
                return Err(Issue::new("Invalid input: expected int, received number".into()));
            }
            if n.abs() > 9_007_199_254_740_991.0 {
                let bound = if *n > 0.0 { "Too big: expected int to be <=9007199254740991" } else { "Too small: expected int to be >=-9007199254740991" };
                return Err(Issue::new(bound.into()));
            }
            if *n <= 0.0 {
                return Err(Issue::new("Too small: expected number to be >0".into()));
            }
            Ok(*n as u64)
        }
        Some(Jv::Num(n)) if n.is_nan() => Err(invalid_type("number", value)),
        Some(Jv::Num(_)) => Err(Issue::new("Invalid input: expected int, received number".into())),
        other => Err(invalid_type("number", other)),
    }
}

/// `passphrase: z.union([z.string(), z.boolean()])`.
#[derive(Debug, Clone, PartialEq)]
pub enum Passphrase {
    Str(String),
    Bool(bool),
}

/// `SftpFieldsSchema` output (unknown keys stripped).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SftpFields {
    pub name: Option<String>,
    pub context: Option<String>,
    pub protocol: Option<String>,
    pub host: Option<String>,
    pub port: Option<u64>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub passphrase: Option<Passphrase>,
    pub private_key_path: Option<String>,
    pub remote_path: Option<String>,
    pub upload_on_save: Option<bool>,
    pub ssh_custom_params: Option<String>,
    pub ignore: Option<Vec<String>>,
}

impl SftpFields {
    /// `{ ...defaults, ...profile }`: keys present in `over` win.
    pub fn merged_with(&self, over: &SftpFields) -> SftpFields {
        SftpFields {
            name: over.name.clone().or_else(|| self.name.clone()),
            context: over.context.clone().or_else(|| self.context.clone()),
            protocol: over.protocol.clone().or_else(|| self.protocol.clone()),
            host: over.host.clone().or_else(|| self.host.clone()),
            port: over.port.or(self.port),
            username: over.username.clone().or_else(|| self.username.clone()),
            password: over.password.clone().or_else(|| self.password.clone()),
            passphrase: over.passphrase.clone().or_else(|| self.passphrase.clone()),
            private_key_path: over.private_key_path.clone().or_else(|| self.private_key_path.clone()),
            remote_path: over.remote_path.clone().or_else(|| self.remote_path.clone()),
            upload_on_save: over.upload_on_save.or(self.upload_on_save),
            ssh_custom_params: over.ssh_custom_params.clone().or_else(|| self.ssh_custom_params.clone()),
            ignore: over.ignore.clone().or_else(|| self.ignore.clone()),
        }
    }
}

/// `SftpEntrySchema` output.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VsCodeSftpEntry {
    pub fields: SftpFields,
    /// Record in JS key order; None when absent.
    pub profiles: Option<Vec<(String, SftpFields)>>,
    pub default_profile: Option<String>,
}

fn object(value: Option<&Jv>) -> V<&[(String, Jv)]> {
    match value {
        Some(Jv::Obj(entries)) => Ok(entries),
        other => Err(invalid_type("object", other)),
    }
}

fn sftp_fields(entries: &[(String, Jv)]) -> V<SftpFields> {
    let f = |key: &str| field(entries, key);
    Ok(SftpFields {
        name: keyed("name", opt(f("name"), string))?,
        context: keyed("context", opt(f("context"), string))?,
        protocol: keyed("protocol", opt(f("protocol"), string))?,
        host: keyed("host", opt(f("host"), string))?,
        port: keyed("port", opt(f("port"), positive_int))?,
        username: keyed("username", opt(f("username"), string))?,
        password: keyed("password", opt(f("password"), string))?,
        passphrase: keyed(
            "passphrase",
            opt(f("passphrase"), |value| match value {
                Some(Jv::Str(s)) => Ok(Passphrase::Str(s.clone())),
                Some(Jv::Bool(b)) => Ok(Passphrase::Bool(*b)),
                _ => Err(Issue::new("Invalid input".into())),
            }),
        )?,
        private_key_path: keyed("privateKeyPath", opt(f("privateKeyPath"), string))?,
        remote_path: keyed("remotePath", opt(f("remotePath"), string))?,
        upload_on_save: keyed("uploadOnSave", opt(f("uploadOnSave"), boolean))?,
        ssh_custom_params: keyed("sshCustomParams", opt(f("sshCustomParams"), string))?,
        ignore: keyed("ignore", opt(f("ignore"), string_array))?,
    })
}

fn sftp_entry(value: &Jv) -> V<VsCodeSftpEntry> {
    let entries = object(Some(value))?;
    let fields = sftp_fields(entries)?;
    let profiles = keyed(
        "profiles",
        opt(field(entries, "profiles"), |value| match value {
            Some(Jv::Obj(records)) => records
                .iter()
                .map(|(name, profile)| {
                    object(Some(profile))
                        .and_then(sftp_fields)
                        .map(|fields| (name.clone(), fields))
                        .map_err(|e| e.at(PathSeg::Key(name.clone())))
                })
                .collect(),
            other => Err(invalid_type("record", other)),
        }),
    )?;
    let default_profile = keyed("defaultProfile", opt(field(entries, "defaultProfile"), string))?;
    Ok(VsCodeSftpEntry { fields, profiles, default_profile })
}

/// `z.array(SftpEntrySchema).min(1)`.
pub fn sftp_entries(items: &[Jv]) -> V<Vec<VsCodeSftpEntry>> {
    let entries = items
        .iter()
        .enumerate()
        .map(|(i, item)| sftp_entry(item).map_err(|e| e.at(PathSeg::Index(i))))
        .collect::<V<Vec<_>>>()?;
    if entries.is_empty() {
        return Err(Issue::new("Too small: expected array to have >=1 items".into()));
    }
    Ok(entries)
}

fn profile(value: &Jv) -> V<SftpConnectionProfile> {
    let entries = object(Some(value))?;
    let f = |key: &str| field(entries, key);
    Ok(SftpConnectionProfile {
        name: keyed("name", string_min1(f("name")))?,
        ssh_target_id: keyed("sshTargetId", string_min1(f("sshTargetId")))?,
        remote_path: keyed("remotePath", string_min1(f("remotePath")))?,
        upload_on_save: keyed("uploadOnSave", boolean(f("uploadOnSave")))?,
        ignore: keyed("ignore", string_array(f("ignore")))?,
        terminal_command: keyed("terminalCommand", opt(f("terminalCommand"), string))?,
        sudo: keyed("sudo", opt(f("sudo"), boolean))?,
    })
}

/// `ConnectionsFileSchema`.
pub fn connections_file(value: &Jv) -> V<IndexMap<String, SftpWorkspaceConnections>> {
    let records = match value {
        Jv::Obj(records) => records,
        other => return Err(invalid_type("record", Some(other))),
    };
    let mut out = IndexMap::new();
    for (workspace, connections) in records {
        let parsed = (|| {
            let entries = object(Some(connections))?;
            let active_profile = keyed("activeProfile", string(field(entries, "activeProfile")))?;
            let profiles = keyed(
                "profiles",
                match field(entries, "profiles") {
                    Some(Jv::Arr(items)) => {
                        let profiles = items
                            .iter()
                            .enumerate()
                            .map(|(i, item)| profile(item).map_err(|e| e.at(PathSeg::Index(i))))
                            .collect::<V<Vec<_>>>()?;
                        if profiles.is_empty() {
                            Err(Issue::new("Too small: expected array to have >=1 items".into()))
                        } else {
                            Ok(profiles)
                        }
                    }
                    other => Err(invalid_type("array", other)),
                },
            )?;
            Ok(SftpWorkspaceConnections { active_profile, profiles })
        })()
        .map_err(|e: Issue| e.at(PathSeg::Key(workspace.clone())))?;
        out.insert(workspace.clone(), parsed);
    }
    Ok(out)
}
