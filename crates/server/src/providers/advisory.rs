//! Newer versions of the agents' CLIs, and updating them with whatever installed them. How a CLI
//! was installed is read from where its program really is; an install no tool is proven to own is
//! only reported.

use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

use super::{codex_runtime, download, entry, lock, refresh};
use crate::instances::{self, Program};
use crate::paths::slashed;
use crate::threads::now;
use crate::{State, acp, agent, claude, codex};

const FOUND_TTL: Duration = Duration::from_secs(60 * 60);
const MISSING_TTL: Duration = Duration::from_secs(60);
const LOOKUP_WAIT: Duration = Duration::from_secs(4);
/// How long an update waits for turns of the agent to end.
const IDLE_WAIT: Duration = Duration::from_secs(10 * 60);
/// The end of an updater's output that is kept.
const MAX_OUTPUT: usize = 10_000;

/// The latest versions found, by where they were looked up, and when to look again.
#[derive(Default)]
pub struct Latest(Mutex<HashMap<String, (Instant, Option<String>)>>);

/// What installed a CLI, from the paths of its program.
#[derive(Debug, PartialEq)]
enum Owner {
    /// The vendor's own installer, for Codex with the home it installed into.
    Vendor { home: Option<PathBuf> },
    Npm { prefix: PathBuf },
    Bun { root: PathBuf },
    Pnpm,
    Yarn,
    Volta,
    Brew { prefix: PathBuf, name: String, cask: bool },
    /// Zerux's own copy of Codex.
    Managed,
    Unknown,
}

struct Updater {
    /// One update at a time per package manager.
    lock: String,
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, OsString)>,
}

fn package(driver: &str) -> &'static str {
    match driver {
        codex::INSTANCE_ID => "@openai/codex",
        acp::OMP => "@oh-my-pi/pi-coding-agent",
        _ => "@anthropic-ai/claude-code",
    }
}

/// The part of `path` before `marker`.
fn before(path: &str, marker: &str) -> Option<PathBuf> {
    path.find(marker).map(|at| PathBuf::from(if at == 0 { "/" } else { &path[..at] }))
}

fn owner(driver: &str, command: &Path, real: &Path, managed: &Path) -> Owner {
    let program = command;
    let (command, real_text) = (slashed(command), slashed(real));
    let either = |marker: &str| command.contains(marker) || real_text.contains(marker);
    if real.starts_with(managed) {
        return Owner::Managed;
    }
    if either("/nix/store/") || either("/mise/shims/") || (either("/mise/installs/") && !either("/mise/installs/node/")) {
        return Owner::Unknown;
    }
    let npm = before(&real_text, &format!("/lib/node_modules/{}/", package(driver))).filter(|prefix| !prefix.to_string_lossy().contains("/node_modules/"));
    if npm.is_none() {
        if driver == codex::INSTANCE_ID {
            if let Some(home) = before(&real_text, "/packages/standalone/").or_else(|| before(&command, "/packages/standalone/")) {
                return Owner::Vendor { home: Some(home) };
            }
        } else if driver == acp::OMP {
            // Its script leaves a plain file there.
            if real_text.ends_with("/.local/bin/omp") || real_text.ends_with("/Local/omp/omp.exe") {
                return Owner::Vendor { home: None };
            }
        } else if either("/.local/share/claude/") || either("/claude/versions/") || real_text.ends_with("/.local/bin/claude.exe") {
            return Owner::Vendor { home: None };
        }
    }
    if let Some(root) = before(&command, "/bin/").filter(|root| root.ends_with(".bun")) {
        return Owner::Bun { root };
    }
    if either("/.local/share/pnpm/") || either("/Library/pnpm/") || either("/pnpm/global/") || either("/Local/pnpm/") {
        return Owner::Pnpm;
    }
    if either("/yarn/global/node_modules/") || either("/yarn/data/global/node_modules/") {
        return Owner::Yarn;
    }
    if either("/.volta/") || either("/Local/Volta/") {
        return Owner::Volta;
    }
    if let Some(prefix) = npm {
        return Owner::Npm { prefix };
    }
    // npm on Windows puts a script for each program beside `node_modules`.
    if let Some(prefix) = program.parent().filter(|folder| cfg!(windows) && !folder.ends_with(".bin") && folder.join("node_modules").join(package(driver)).is_dir()) {
        return Owner::Npm { prefix: prefix.to_owned() };
    }
    for (folder, cask) in [("/Cellar/", false), ("/Caskroom/", true)] {
        if let (Some(prefix), Some((_, rest))) = (before(&real_text, folder), real_text.split_once(folder)) {
            return Owner::Brew { prefix, name: rest.split('/').next().unwrap_or_default().to_owned(), cask };
        }
    }
    Owner::Unknown
}

/// The update of `driver`'s CLI through its owner; to `version`, for the owners that can.
fn updater(state: &State, driver: &str, owner: &Owner, program: &Program, version: Option<&str>) -> Option<Updater> {
    let package = package(driver);
    let spec = format!("{package}@{}", version.unwrap_or("latest"));
    let tool = |name: &str| agent::find_program(program.path(), name).unwrap_or_else(|| PathBuf::from(name));
    let text = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let path: Vec<(String, OsString)> = program.path().map(|path| ("PATH".to_owned(), path.clone())).into_iter().collect();
    let (lock, program, args, extra) = match owner {
        _ if version.is_some_and(|version| !is_release(version)) => return None,
        Owner::Npm { prefix } => {
            let prefix = prefix.to_string_lossy();
            (format!("npm-global:{prefix}"), tool("npm"), text(&["install", "-g", "--prefix", &prefix, &format!("--allow-scripts={package}"), &spec]), None)
        }
        Owner::Bun { root } => ("bun-global".into(), tool("bun"), text(&["i", "-g", &spec]), Some(("BUN_INSTALL", root.clone()))),
        Owner::Pnpm => ("pnpm-global".into(), tool("pnpm"), text(&["add", "-g", &spec]), None),
        Owner::Yarn => ("yarn-global".into(), tool("yarn"), text(&["global", "add", &spec]), None),
        Owner::Volta => ("volta".into(), tool("volta"), text(&["install", &spec]), None),
        Owner::Vendor { .. } | Owner::Brew { .. } | Owner::Managed if version.is_some() => return None,
        // ckit updates OMP too, and the gateway turns away an old ckit.
        Owner::Vendor { .. } if driver == acp::OMP && acp::cloudgo::ckit(&program.env).is_some() => {
            ("omp-native".into(), acp::cloudgo::ckit(&program.env)?, text(&["up"]), None)
        }
        Owner::Vendor { home } => (format!("{driver}-native"), program.binary.clone(), text(&["update"]), home.clone().map(|home| ("CODEX_HOME", home))),
        Owner::Brew { prefix, name, cask } => {
            let brew = prefix.join("bin/brew");
            let brew = if brew.is_file() { brew } else { tool("brew") };
            ("homebrew".into(), brew, if *cask { text(&["upgrade", "--cask", name]) } else { text(&["upgrade", name]) }, None)
        }
        Owner::Managed => ("codex-managed".into(), codex_runtime::folder(state), Vec::new(), None),
        Owner::Unknown => return None,
    };
    let env = path.into_iter().chain(extra.map(|(name, value)| (name.to_owned(), value.into()))).collect();
    Some(Updater { lock, program, args, env })
}

/// The command as the user would type it.
fn shown(updater: &Updater, owner: &Owner) -> Option<String> {
    let program = match owner {
        Owner::Managed => return None,
        Owner::Vendor { .. } => updater.program.to_string_lossy(),
        _ => updater.program.file_name()?.to_string_lossy(),
    };
    let quoted = |word: &str| {
        let plain = word.chars().all(|c| c.is_alphanumeric() || "_./:@=-".contains(c));
        if plain { word.to_owned() } else { format!("'{}'", word.replace('\'', "'\\''")) }
    };
    Some(std::iter::once(program.as_ref()).chain(updater.args.iter().map(String::as_str)).map(quoted).collect::<Vec<_>>().join(" "))
}

/// A plain `1.2.3`.
fn is_release(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Orders versions by their numbers; a pre-release comes before its release.
pub fn compare(left: &str, right: &str) -> Ordering {
    let parts = |version: &str| {
        let version = version.trim_start_matches('v').split('+').next().unwrap_or_default().to_owned();
        let (numbers, pre) = version.split_once('-').map_or((version.clone(), None), |(n, p)| (n.to_owned(), Some(p.to_owned())));
        let numbers: Vec<u64> = numbers.split('.').map(|part| part.parse().unwrap_or(0)).collect();
        (numbers, pre)
    };
    let ((left, left_pre), (right, right_pre)) = (parts(left), parts(right));
    left.cmp(&right).then_with(|| match (left_pre, right_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => {
            let numbered = |pre: &str| pre.split('.').map(|part| (part.parse::<u64>().ok(), part.to_owned())).collect::<Vec<_>>();
            numbered(&left).cmp(&numbered(&right))
        }
    })
}

/// Which channel Claude's own updater follows (`autoUpdatesChannel`).
async fn claude_channel(program: &Program) -> &'static str {
    let folder = claude::config_folder(program);
    let settings = tokio::fs::read(folder.join("settings.json")).await.unwrap_or_default();
    let settings: Value = serde_json::from_slice(&settings).unwrap_or_default();
    if settings["autoUpdatesChannel"] == "stable" { "stable" } else { "latest" }
}

/// The newest version `owner` would install, looked up at most hourly.
async fn latest(state: &State, driver: &str, owner: &Owner, updater: Option<&Updater>, program: &Program) -> Option<String> {
    let channel = if matches!(owner, Owner::Vendor { .. }) && driver == claude::INSTANCE_ID { claude_channel(program).await } else { "" };
    let key = match owner {
        Owner::Vendor { .. } => format!("{driver}-native:{channel}"),
        Owner::Brew { prefix, name, .. } => format!("brew:{}:{name}", prefix.display()),
        Owner::Managed => "codex-managed".to_owned(),
        _ => package(driver).to_owned(),
    };
    if let Some((until, version)) = lock(&state.providers.latest.0).get(&key) {
        if Instant::now() < *until {
            return version.clone();
        }
    }
    let version = match owner {
        Owner::Vendor { .. } if driver == claude::INSTANCE_ID => {
            let text = download::text(state, &format!("https://downloads.claude.ai/claude-code-releases/{channel}"), LOOKUP_WAIT).await;
            text.map(|text| text.trim().to_owned()).filter(|version| is_release(version))
        }
        Owner::Vendor { .. } if driver == codex::INSTANCE_ID => {
            let release = download::json(state, "https://releases.openai.com/codex/channels/latest", LOOKUP_WAIT).await;
            release.and_then(|release| release["tag_name"].as_str()?.strip_prefix("rust-v").map(str::to_owned)).filter(|version| is_release(version))
        }
        Owner::Brew { name, cask, .. } => match updater {
            Some(updater) => brew_version(updater, name, *cask).await,
            None => None,
        },
        Owner::Managed => codex_runtime::newest(state).await.map(|release| release.version),
        // OMP publishes the same versions in both places.
        _ => {
            let release = download::json(state, &format!("https://registry.npmjs.org/{}/latest", package(driver)), LOOKUP_WAIT).await;
            release.and_then(|release| release["version"].as_str().map(str::to_owned)).filter(|version| !version.trim().is_empty())
        }
    };
    let mut known = lock(&state.providers.latest.0);
    let ttl = if version.is_some() { FOUND_TTL } else { MISSING_TTL };
    // A lookup that failed keeps the version found before, so a known update does not vanish.
    let version = version.or_else(|| known.get(&key).and_then(|(_, version)| version.clone()));
    known.insert(key, (Instant::now() + ttl, version.clone()));
    version
}

async fn brew_version(updater: &Updater, name: &str, cask: bool) -> Option<String> {
    let mut command = crate::process::background(&updater.program);
    command.args(["info", "--json=v2", name]).envs(updater.env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), command.output()).await.ok()?.ok()?;
    let info: Value = serde_json::from_slice(&output.stdout).ok()?;
    let version = if cask { info["casks"][0]["version"].as_str()?.split(',').next() } else { info["formulae"][0]["versions"]["stable"].as_str() };
    version.filter(|version| *version != "latest").map(str::to_owned)
}

/// How instance `id` was installed.
async fn installation(state: &State, id: &str) -> Option<(&'static str, Program, Owner)> {
    let driver = instances::driver(state, id).filter(|driver| [codex::INSTANCE_ID, claude::INSTANCE_ID, acp::OMP].contains(driver))?;
    let program = instances::program(state, id).await.ok()?;
    let real = dunce::canonicalize(&program.binary).ok()?;
    let managed = dunce::canonicalize(codex_runtime::folder(state)).unwrap_or_else(|_| codex_runtime::folder(state));
    let owner = owner(driver, &program.binary, &real, &managed);
    Some((driver, program, owner))
}

/// Looks for a newer version of the CLI of `id`, unless the user turned such checks off.
pub async fn check(state: &State, id: &str) {
    let checks = state.settings.full().get("enableProviderUpdateChecks") != Some(&json!(false));
    let known = entry(state, id);
    let advisory = match known["version"].as_str().filter(|_| known["enabled"] == true) {
        Some(version) => advise(state, id, version, checks).await,
        None => None,
    };
    let changed = lock(&state.providers.extras).get(id).map(|extra| &extra.advisory) != Some(&advisory);
    if changed && (advisory.is_some() || lock(&state.providers.extras).contains_key(id)) {
        state.providers.set_extra(id, |extra| extra.advisory = advisory);
    }
}

async fn advise(state: &State, id: &str, version: &str, checks: bool) -> Option<Value> {
    let (driver, program, owner) = installation(state, id).await?;
    let updater_now = updater(state, driver, &owner, &program, None);
    let newest = if checks { latest(state, driver, &owner, updater_now.as_ref(), &program).await } else { None };
    let behind = newest.as_deref().is_some_and(|newest| compare(version, newest) == Ordering::Less);
    let status = if newest.is_none() { "unknown" } else if behind { "behind_latest" } else { "current" };
    let message = newest.as_deref().filter(|_| behind).map(|newest| match updater_now {
        Some(_) => "Install the update now or review provider settings.".to_owned(),
        None => format!("Version {newest} is out. Zerux runs {}; update it with the app or tool that installed it.", program.binary.display()),
    });
    // pnpm holds back `latest` for its minimum release age; a named version installs.
    let pinned = newest.as_deref().filter(|_| owner == Owner::Pnpm).and_then(|newest| updater(state, driver, &owner, &program, Some(newest)));
    Some(json!({
        "status": status,
        "currentVersion": version,
        "latestVersion": newest,
        "updateCommand": pinned.as_ref().or(updater_now.as_ref()).and_then(|updater| shown(updater, &owner)),
        "canUpdate": updater_now.is_some(),
        "canInstallVersion": updater(state, driver, &owner, &program, Some("0.0.0")).is_some(),
        "checkedAt": if checks { json!(now()) } else { Value::Null },
        "message": message,
    }))
}

/// `server.updateProvider`: updates the CLI, then checks every instance that runs it.
pub async fn update(state: &Arc<State>, payload: &Value) -> Result<Value, Value> {
    let driver = payload["provider"].as_str().unwrap_or_default();
    let id = payload["instanceId"].as_str().unwrap_or(driver).to_owned();
    let failed = |reason: &str| json!({ "_tag": "ServerProviderUpdateError", "provider": driver, "reason": reason });
    let (driver, program, owner) = installation(state, &id).await.filter(|(found, ..)| *found == driver).ok_or_else(|| failed("This provider is not installed."))?;
    let version = payload["targetVersion"].as_str();
    let newest = if version.is_none() && owner == Owner::Pnpm { latest(state, driver, &owner, None, &program).await } else { None };
    let plan = updater(state, driver, &owner, &program, version.or(newest.as_deref()));
    let plan = plan.ok_or_else(|| {
        failed(if version.is_some() { "This installer cannot install a specific version. Refresh provider settings." } else { "This provider does not support one-click updates." })
    })?;
    if !state.providers.updating.lock().await.insert(plan.lock.clone()) {
        return Err(failed("An update is already running for this provider."));
    }
    // The update runs to its end even if the window that asked is closed: an installer stopped
    // halfway leaves the CLI broken.
    let (state, binary) = (Arc::clone(state), program.binary.clone());
    let job = tokio::spawn(async move {
        let sharing = sharing(&state, driver, &binary).await;
        run(&state, &sharing, &owner, &plan, version_target(&owner, &plan)).await;
        state.providers.updating.lock().await.remove(&plan.lock);
        json!({ "providers": super::list(&state) })
    });
    job.await.map_err(|error| failed(&error.to_string()))
}

/// The version the plan names, when it is not just the latest.
fn version_target(owner: &Owner, plan: &Updater) -> Option<String> {
    if matches!(owner, Owner::Vendor { .. } | Owner::Brew { .. } | Owner::Managed) {
        return None;
    }
    plan.args.last().and_then(|spec| spec.rsplit_once('@')).map(|(_, version)| version.to_owned()).filter(|version| version != "latest")
}

/// The instances of `driver` that run `binary`.
async fn sharing(state: &State, driver: &str, binary: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for (id, _) in instances::all(state).into_iter().filter(|(_, of)| *of == driver) {
        if instances::program(state, &id).await.is_ok_and(|program| program.binary == binary) {
            ids.push(id);
        }
    }
    ids
}

fn busy(state: &State, ids: &[String]) -> bool {
    ids.iter().any(|id| state.codex.is_busy(id) || state.claude.is_busy(id))
}

async fn run(state: &Arc<State>, ids: &[String], owner: &Owner, plan: &Updater, target: Option<String>) {
    let started = now();
    let report = |status: &str, message: Option<&str>, output: Option<&str>| {
        let finished = !matches!(status, "running" | "queued");
        let value = json!({
            "status": status, "startedAt": started, "finishedAt": finished.then(now), "message": message.filter(|m| !m.is_empty()), "output": output,
        });
        for id in ids {
            state.providers.set_extra(id, |extra| extra.update = Some(value.clone()));
        }
    };
    let waiting = Instant::now();
    // A managed update lands beside the copy turns run on, so it need not wait for them.
    while *owner != Owner::Managed && busy(state, ids) {
        if waiting.elapsed() > IDLE_WAIT {
            return report("failed", Some("Active turns are using this provider. Finish or stop them, then try updating again."), None);
        }
        report("running", Some("Waiting for running provider work to finish."), None);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    report("running", Some("Updating provider."), None);
    let result = if *owner == Owner::Managed {
        super::install::update_managed(state).await.map(|()| (true, String::new()))
    } else {
        execute(plan, |line| report("running", Some(line), None)).await
    };
    lock(&state.providers.latest.0).clear();
    let (ok, output) = match result {
        Ok(result) => result,
        Err(message) => return report("failed", Some(&message), None),
    };
    for id in ids {
        if instances::driver(state, id) == Some(codex::INSTANCE_ID) {
            state.codex.instance(id).restart().await;
        }
        refresh(state, id).await;
    }
    let output = Some(output.trim()).filter(|output| !output.is_empty());
    if !ok {
        let reason = output.and_then(reason).map_or_else(|| "Update command failed.".to_owned(), |line| format!("Update command failed: {line}"));
        return report("failed", Some(&reason), output);
    }
    let id = ids.first().map(String::as_str).unwrap_or_default();
    let current = entry(state, id);
    let advisory = lock(&state.providers.extras).get(id).and_then(|extra| extra.advisory.clone()).unwrap_or_default();
    let missed = target.is_some_and(|target| current["version"] != target.as_str());
    if current["installed"] != true || current["version"].is_null() {
        report("failed", Some("Update command completed, but Zerux could not verify the provider version."), output);
    } else if missed || advisory["status"] == "behind_latest" {
        report("unchanged", Some("Update command completed, but Zerux still detects an outdated provider version."), output);
    } else {
        report("succeeded", Some("Provider updated."), output);
    }
}

/// Runs the updater without a time limit: whether it succeeded, and the end of what it said.
async fn execute(plan: &Updater, mut progress: impl FnMut(&str)) -> Result<(bool, String), String> {
    let mut command = crate::process::background(&plan.program);
    command.args(&plan.args).envs(plan.env.iter().map(|(name, value)| (name, value))).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("Failed to run update command {}: {error}", plan.program.display()))?;
    let output = Arc::new(Mutex::new(VecDeque::new()));
    let readers = [child.stdout.take().map(|pipe| tokio::spawn(collect(pipe, Arc::clone(&output)))), child.stderr.take().map(|pipe| tokio::spawn(collect(pipe, Arc::clone(&output))))];
    let text = |output: &Mutex<VecDeque<u8>>| String::from_utf8_lossy(lock(output).make_contiguous()).into_owned();
    let mut shown = String::new();
    let status = loop {
        tokio::select! {
            status = child.wait() => break status.map_err(|error| error.to_string())?,
            () = tokio::time::sleep(Duration::from_secs(1)) => {
                let said = text(&output);
                if let Some(line) = said.lines().rev().map(plain).find(|line| !line.is_empty() && *line != shown) {
                    shown = line;
                    progress(&shown);
                }
            }
        }
    };
    for reader in readers.into_iter().flatten() {
        // A daemon the updater left behind may hold the pipe open.
        let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
    }
    Ok((status.success(), text(&output)))
}

async fn collect(mut pipe: impl AsyncRead + Unpin, output: Arc<Mutex<VecDeque<u8>>>) {
    let mut buffer = [0; 4096];
    while let Ok(count @ 1..) = pipe.read(&mut buffer).await {
        let mut output = lock(&output);
        output.extend(&buffer[..count]);
        // Characters, not bytes, count against the limit, so bytes are a safe bound.
        let excess = output.len().saturating_sub(MAX_OUTPUT);
        output.drain(..excess);
    }
}

/// A line without terminal codes, short enough for a status.
fn plain(line: &str) -> String {
    let mut text = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if !c.is_control() {
            text.push(c);
        }
    }
    text.trim().chars().take(160).collect()
}

/// The line that says what went wrong: the last that names an error, else the last.
fn reason(output: &str) -> Option<String> {
    let lines: Vec<String> = output.lines().map(plain).filter(|line| !line.is_empty() && !line.contains("A complete log of this run")).collect();
    let named = |line: &&String| {
        let line = line.to_lowercase();
        line.contains("error") || line.contains("fail")
    };
    lines.iter().rev().find(named).or(lines.last()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner_of(driver: &str, command: &str, real: &str) -> Owner {
        owner(driver, Path::new(command), Path::new(real), Path::new("/data/tools/codex"))
    }

    #[test]
    fn the_path_tells_what_installed_a_cli() {
        let npm = owner_of("codex", "/opt/homebrew/bin/codex", "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js");
        assert_eq!(npm, Owner::Npm { prefix: "/opt/homebrew".into() });
        let cask = owner_of("codex", "/opt/homebrew/bin/codex", "/opt/homebrew/Caskroom/codex/0.166.0/codex");
        assert_eq!(cask, Owner::Brew { prefix: "/opt/homebrew".into(), name: "codex".into(), cask: true });
        assert_eq!(owner_of("claudeAgent", "/Users/u/.local/bin/claude", "/Users/u/.local/share/claude/versions/2.1.0"), Owner::Vendor { home: None });
        let standalone = owner_of("codex", "/Users/u/.local/bin/codex", "/Users/u/.codex/packages/standalone/releases/1/codex");
        assert_eq!(standalone, Owner::Vendor { home: Some("/Users/u/.codex".into()) });
        assert_eq!(owner_of("codex", "/Users/u/.bun/bin/codex", "/Users/u/.bun/install/global/node_modules/@openai/codex/bin/codex.js"), Owner::Bun { root: "/Users/u/.bun".into() });
        assert_eq!(owner_of("codex", "/data/tools/codex/1.0.0/bin/codex", "/data/tools/codex/1.0.0/bin/codex"), Owner::Managed);
        assert_eq!(owner_of("omp", "/Users/u/.local/bin/omp", "/Users/u/.local/bin/omp"), Owner::Vendor { home: None });
        assert_eq!(owner_of("omp", "/apps/runtimes/omp/19.8.12/bin/omp", "/apps/runtimes/omp/19.8.12/bin/omp"), Owner::Unknown);
        // Another project's own copy is not npm's to update.
        assert_eq!(owner_of("codex", "/work/node_modules/.bin/codex", "/work/node_modules/@openai/codex/bin/codex.js"), Owner::Unknown);
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(compare("0.9.0", "0.10.0"), Ordering::Less);
        assert_eq!(compare("1.0.0-beta.2", "1.0.0-beta.10"), Ordering::Less);
        assert_eq!(compare("1.0.0", "1.0.0-beta.10"), Ordering::Greater);
        assert_eq!(compare("v2.1.0", "2.1.0"), Ordering::Equal);
    }

    #[test]
    fn a_failure_names_its_error() {
        assert_eq!(reason("start\nnpm error EACCES: denied\nTry claude doctor\n").as_deref(), Some("npm error EACCES: denied"));
        assert_eq!(reason("\u{1b}[31mno luck\u{1b}[0m\n").as_deref(), Some("no luck"));
    }
}
