//! The agents of the official ACP Registry: finding one, installing it in Zerux's own folder,
//! and how to run it. Releases come as an archive, an npm package
//! or a Python one; only the first needs nothing else on the computer.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::rpc::Launch;
use crate::providers::download;
use crate::{State, agent, os, paths};

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const FRESH: Duration = Duration::from_secs(5 * 60);
const REGISTRY_WAIT: Duration = Duration::from_secs(30);
const INSTALL_WAIT: Duration = Duration::from_secs(20 * 60);
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const DEFAULT_LIMIT: usize = 20;

#[derive(Default)]
pub struct Catalog {
    listed: Mutex<Option<(Instant, Vec<Value>)>>,
    /// One install at a time.
    installing: tokio::sync::Mutex<()>,
}

pub fn error(reason: &str, message: impl Into<String>) -> Value {
    json!({ "_tag": "AcpRegistryOperationError", "reason": reason, "message": message.into() })
}

fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin-aarch64",
        ("macos", _) => "darwin-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", _) => "linux-x86_64",
        (_, "aarch64") => "windows-aarch64",
        _ => "windows-x86_64",
    }
}

pub fn is_id(id: &str) -> bool {
    id.len() <= 128 && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

/// A version or package name that is safe as one folder's name.
fn folder_name(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect()
}

/// The release of `agent` this computer can use, by `preference` (`auto` or one kind).
fn distribution<'a>(agent: &'a Value, preference: &str) -> Option<(&'static str, &'a Value)> {
    let all = &agent["distribution"];
    ["binary", "npx", "uvx"].into_iter().filter(|kind| preference == "auto" || preference == *kind).find_map(|kind| {
        let release = if kind == "binary" { &all[kind][platform()] } else { &all[kind] };
        release.is_object().then_some((kind, release))
    })
}

fn root(state: &State) -> PathBuf {
    state.options.data_dir.join("providers/acp")
}

fn words(list: &Value) -> Vec<String> {
    list.as_array().into_iter().flatten().filter_map(|word| word.as_str().map(str::to_owned)).collect()
}

/// What was installed of agent `id`, if it is still there.
fn record(state: &State, id: &str) -> Option<Value> {
    let record: Value = serde_json::from_str(&std::fs::read_to_string(root(state).join(Some(id).filter(|id| is_id(id))?).join("installed.json")).ok()?).ok()?;
    let binary = Path::new(record["binary"].as_str()?);
    (binary.is_file()).then_some(record)
}

fn launch_of(record: &Value) -> Launch {
    let env = record["env"].as_object().into_iter().flatten().filter_map(|(name, value)| Some((name.clone(), OsString::from(value.as_str()?))));
    Launch { binary: record["binary"].as_str().unwrap_or_default().into(), args: words(&record["args"]), env: env.collect() }
}

async fn run(program: &Path, args: &[&str], cwd: &Path, what: &str) -> Result<(), String> {
    let mut command = crate::process::background(program);
    command.args(args).current_dir(cwd).stdin(Stdio::null()).kill_on_drop(true);
    if let Some(path) = agent::login_path().await {
        command.env("PATH", path);
    }
    let output = tokio::time::timeout(INSTALL_WAIT, command.output()).await.map_err(|_| format!("{what} took too long."))?;
    let output = output.map_err(|error| format!("{what} could not start: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    // The reason comes last.
    let said = String::from_utf8_lossy(&output.stderr);
    let end: Vec<&str> = said.trim().lines().rev().take(4).collect();
    Err(format!("{what} failed. {}", end.into_iter().rev().collect::<Vec<_>>().join("\n")))
}

/// The program npm package `name` in `folder` offers: the one named like it, else the first.
fn npm_program(folder: &Path, name: &str) -> Option<PathBuf> {
    let home = folder.join("node_modules").join(name);
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(home.join("package.json")).ok()?).ok()?;
    let short = name.rsplit('/').next().unwrap_or(name);
    let command = match &manifest["bin"] {
        Value::String(_) => short.to_owned(),
        Value::Object(all) => if all.contains_key(short) { short.to_owned() } else { all.keys().next()?.clone() },
        _ => return None,
    };
    let program = folder.join("node_modules/.bin").join(command);
    agent::program_file(&program)
}

/// `@scope/name@1.2.3` without its version.
fn npm_name(package: &str) -> &str {
    package.char_indices().rfind(|(at, c)| *c == '@' && *at > 0).map_or(package, |(at, _)| &package[..at])
}

impl Catalog {
    fn cached(&self) -> Option<(bool, Vec<Value>)> {
        let listed = self.listed.lock().unwrap_or_else(|p| p.into_inner());
        listed.as_ref().map(|(at, agents)| (at.elapsed() < FRESH, agents.clone()))
    }

    /// The registry's agents; those last read when it cannot be reached.
    async fn agents(&self, state: &State) -> Result<Vec<Value>, Value> {
        let cached = self.cached();
        if let Some((true, agents)) = cached {
            return Ok(agents);
        }
        let Some(registry) = download::json(state, REGISTRY_URL, REGISTRY_WAIT).await.filter(|registry| registry["agents"].is_array()) else {
            return cached.map(|(_, agents)| agents).ok_or_else(|| error("registry_unavailable", "The ACP Registry could not be reached. Check your internet connection, then try again."));
        };
        let known = |agent: &&Value| agent["id"].as_str().is_some_and(is_id) && agent["version"].as_str().is_some_and(|version| !version.trim().is_empty()) && agent["name"].is_string();
        let agents: Vec<Value> = registry["agents"].as_array().into_iter().flatten().filter(known).cloned().collect();
        *self.listed.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), agents.clone()));
        Ok(agents)
    }

    /// `server.searchAcpRegistry`: names that match come before descriptions that do.
    pub async fn search(&self, state: &State, query: &str, limit: Option<u64>) -> Result<Value, Value> {
        let wanted: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let field = |agent: &Value, key: &str| agent[key].as_str().unwrap_or_default().to_lowercase();
        let rank = |agent: &Value| {
            let name = format!("{} {}", field(agent, "id"), field(agent, "name"));
            let all = format!("{name} {}", field(agent, "description"));
            if wanted.iter().all(|word| name.contains(word)) { Some(0) } else { wanted.iter().all(|word| all.contains(word)).then_some(1) }
        };
        let mut found: Vec<(i32, String, Value)> = self.agents(state).await?.into_iter().filter_map(|agent| Some((rank(&agent)?, field(&agent, "name"), agent))).collect();
        found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let text = |value: &Value, max: usize| value.as_str().map_or(Value::Null, |text| json!(text.chars().take(max).collect::<String>()));
        let shown = found.into_iter().filter_map(|(_, _, agent)| {
            let (kind, release) = distribution(&agent, "auto")?;
            let authors: Vec<Value> = agent["authors"].as_array().into_iter().flatten().filter(|author| author.is_string()).take(16).map(|author| text(author, 256)).collect();
            Some(json!({
                "id": agent["id"], "name": text(&agent["name"], 160), "version": text(&agent["version"], 128), "description": agent["description"].as_str().map_or_else(String::new, |d| d.chars().take(1024).collect()),
                "authors": authors, "license": text(&agent["license"], 128), "website": text(&agent["website"], 2048), "repository": text(&agent["repository"], 2048), "icon": text(&agent["icon"], 2048),
                "distribution": kind, "integrity": if kind == "binary" && release["sha256"].is_string() { "sha256" } else { "registry" },
            }))
        });
        Ok(json!({ "agents": shown.take(limit.map_or(DEFAULT_LIMIT, |limit| limit as usize)).collect::<Vec<_>>() }))
    }

    /// Installs the registry's release of agent `id`, unless that is there already.
    pub async fn prepare(&self, state: &State, id: &str, preference: &str) -> Result<Value, Value> {
        let _one = self.installing.lock().await;
        let agent = self.agents(state).await?.into_iter().find(|agent| agent["id"] == id).ok_or_else(|| error("agent_not_found", format!("The ACP Registry has no agent '{id}'.")))?;
        let version = agent["version"].as_str().unwrap_or_default();
        let (kind, release) = distribution(&agent, preference).ok_or_else(|| error("unsupported_platform", format!("{} is not published for this computer.", agent["name"].as_str().unwrap_or(id))))?;
        let answer = json!({ "agentId": id, "version": version, "distribution": kind, "prepared": true });
        let earlier = record(state, id);
        if earlier.as_ref().is_some_and(|record| record["version"] == version && record["distribution"] == kind) {
            return Ok(answer);
        }
        let home = root(state).join(id);
        let folder = home.join(format!("{}-{kind}", folder_name(version)));
        let disk = |cause: std::io::Error| error("install_failed", format!("Could not install the agent. Check disk space and folder access, then try again. ({cause})"));
        // What an install that was cut short left.
        if folder.exists() {
            std::fs::remove_dir_all(&folder).map_err(disk)?;
        }
        std::fs::create_dir_all(&folder).map_err(disk)?;
        let made = match kind {
            "binary" => archive(state, release, &folder).await,
            "npx" => npm(release, &folder).await,
            _ => uvx(release).await,
        };
        let (binary, args) = match made {
            Ok(made) => made,
            Err(failed) => {
                let _ = std::fs::remove_dir_all(&folder);
                return Err(failed);
            }
        };
        let made = json!({ "version": version, "distribution": kind, "folder": paths::text(&folder), "binary": paths::text(&binary), "args": args, "env": release["env"] });
        paths::write_atomically(&home.join("installed.json"), made.to_string().as_bytes()).map_err(disk)?;
        // A process of the release before keeps its open files; the folder goes once it is idle.
        if let Some(old) = earlier.and_then(|record| record["folder"].as_str().map(PathBuf::from)).filter(|old| *old != folder && old.starts_with(&home) && !state.acp.uses(old)) {
            let _ = std::fs::remove_dir_all(old);
        }
        Ok(answer)
    }

    pub fn installed(&self, state: &State, id: &str, preference: &str) -> Option<Launch> {
        record(state, id).filter(|record| preference == "auto" || record["distribution"] == preference).map(|record| launch_of(&record))
    }

    /// How to run agent `id`: the installed release, else the newest, which is installed first.
    pub async fn launch(&self, state: &State, id: &str, preference: &str) -> Result<Launch, Value> {
        if let Some(launch) = self.installed(state, id, preference) {
            return Ok(launch);
        }
        self.prepare(state, id, preference).await?;
        self.installed(state, id, preference).ok_or_else(|| error("install_failed", "The installed agent is gone. Try again."))
    }

    /// `server.uninstallAcpRegistryManagedBinary`.
    pub async fn uninstall(&self, state: &State, id: &str) -> Result<Value, Value> {
        let _one = self.installing.lock().await;
        let folder = root(state).join(id);
        let removed = is_id(id) && folder.is_dir();
        if removed {
            std::fs::remove_dir_all(&folder).map_err(|cause| error("install_failed", format!("Could not remove the agent: {cause}")))?;
        }
        Ok(json!({ "agentId": id, "removed": removed }))
    }
}

type Made = Result<(PathBuf, Vec<String>), Value>;

async fn archive(state: &State, release: &Value, folder: &Path) -> Made {
    let disk = |cause: std::io::Error| error("install_failed", format!("Could not install the agent. Check disk space and folder access, then try again. ({cause})"));
    let lost = |cause: String| error("download_failed", format!("The download failed ({cause}). Check your internet connection, then try again."));
    let url = release["archive"].as_str().filter(|url| url.starts_with("https://")).ok_or_else(|| error("archive_invalid", "The registry names no download for this agent."))?;
    let command = release["cmd"].as_str().unwrap_or_default().trim_start_matches("./");
    if command.is_empty() || Path::new(command).components().any(|part| !matches!(part, std::path::Component::Normal(_))) {
        return Err(error("archive_invalid", "The registry names no program for this agent."));
    }
    let mut response = download::get(state, url).await.map_err(lost)?;
    let packed = folder.join(".download");
    let mut file = std::fs::File::create_new(&packed).map_err(disk)?;
    let (mut hash, mut read) = (Sha256::new(), 0);
    while let Some(chunk) = response.chunk().await.map_err(|cause| lost(cause.without_url().to_string()))? {
        read += chunk.len() as u64;
        if read > MAX_ARCHIVE {
            return Err(error("archive_invalid", "The download is larger than 1 GB."));
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(disk)?;
    }
    drop(file);
    let sum: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if release["sha256"].as_str().is_some_and(|expected| !expected.eq_ignore_ascii_case(&sum)) {
        return Err(error("checksum_mismatch", "The download is not the file the registry names. Nothing was installed."));
    }
    let program = folder.join(command);
    let path = url.split(['?', '#']).next().unwrap_or_default().to_lowercase();
    if [".zip", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".tar"].iter().any(|end| path.ends_with(end)) {
        unpack(&packed, folder, path.ends_with(".zip")).await.map_err(|cause| error("archive_invalid", cause))?;
        std::fs::remove_file(&packed).map_err(disk)?;
    } else {
        // The program itself.
        if let Some(parent) = program.parent() {
            std::fs::create_dir_all(parent).map_err(disk)?;
        }
        std::fs::rename(&packed, &program).map_err(disk)?;
    }
    let real = dunce::canonicalize(&program).ok().filter(|real| real.is_file() && dunce::canonicalize(folder).is_ok_and(|folder| real.starts_with(folder)));
    let real = real.ok_or_else(|| error("archive_invalid", "The download does not hold the agent's program."))?;
    os::make_executable(&real).map_err(disk)?;
    Ok((program, words(&release["args"])))
}

/// Unpacks into `folder`, and keeps every entry inside it. macOS's tar reads zip files too.
async fn unpack(packed: &Path, folder: &Path, is_zip: bool) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    if is_zip {
        let (packed, folder) = (packed.to_owned(), folder.to_owned());
        let unzip = move || std::fs::File::open(packed).map_err(zip::result::ZipError::from).and_then(|file| zip::ZipArchive::new(file)?.extract(folder));
        return tokio::task::spawn_blocking(unzip).await.map_err(|error| error.to_string())?.map_err(|error| format!("Unpacking the agent failed. {error}"));
    }
    let _ = (packed, is_zip);
    run(&crate::process::tar(), &["-xf", ".download"], folder, "Unpacking the agent").await
}

async fn tool(name: &str, needs: &str) -> Result<PathBuf, Value> {
    let path = agent::login_path().await;
    agent::find_program(path.as_ref(), name).ok_or_else(|| error("runner_unavailable", format!("This agent needs {needs}, which was not found. Install it, then try again.")))
}

async fn npm(release: &Value, folder: &Path) -> Made {
    let package = release["package"].as_str().filter(|package| !package.starts_with('-')).ok_or_else(|| error("unsupported_distribution", "The registry names no package for this agent."))?;
    let npm = tool("npm", "Node.js").await?;
    let prefix = paths::text(folder);
    let args = ["install", "--prefix", &prefix, "--no-audit", "--no-fund", "--loglevel=error", "--", package];
    run(&npm, &args, folder, "Installing the agent with npm").await.map_err(|cause| error("install_failed", cause))?;
    let program = npm_program(folder, npm_name(package)).ok_or_else(|| error("install_failed", format!("The package {package} holds no program.")))?;
    Ok((program, words(&release["args"])))
}

/// uv keeps the package itself, installed on the first start.
async fn uvx(release: &Value) -> Made {
    let package = release["package"].as_str().filter(|package| !package.starts_with('-')).ok_or_else(|| error("unsupported_distribution", "The registry names no package for this agent."))?;
    let uvx = tool("uvx", "uv (https://docs.astral.sh/uv)").await?;
    Ok((uvx, [package.to_owned()].into_iter().chain(words(&release["args"])).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_release_that_runs_here_is_taken() {
        let both = json!({ "distribution": { "npx": { "package": "a@1" }, "binary": { platform(): { "cmd": "./a" } } } });
        assert_eq!(distribution(&both, "auto").unwrap().0, "binary");
        assert_eq!(distribution(&both, "npx").unwrap().0, "npx");
        assert!(distribution(&json!({ "distribution": { "binary": { "other-riscv64": {} } } }), "auto").is_none());
    }

    #[test]
    fn npm_packages_lose_only_their_version() {
        assert_eq!((npm_name("@a/b@1.2"), npm_name("c@1"), npm_name("@a/b")), ("@a/b", "c", "@a/b"));
    }
}
