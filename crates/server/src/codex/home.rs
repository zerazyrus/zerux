//! The `CODEX_HOME` of an instance. With `shadowHomePath` the instance keeps only its sign-in
//! there and shares everything else (sessions, config, skills) with `homePath` through links,
//! so two accounts work on the same conversations.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent;
use crate::instances::text;

const SHARED: [&str; 11] =
    ["sessions", "archived_sessions", "sqlite", "shell_snapshots", "worktrees", "skills", "plugins", "cache", "logs", "mcp-oauth-locks", "thread-writer-locks"];
/// Kept by each home for itself.
const LOCAL: [&str; 4] = ["log", "memories", "tmp", ".DS_Store"];
/// Codex may make these before the links exist. They guard shared state, so links replace them.
const REPLACEABLE: [&str; 3] = ["mcp-oauth-locks", "thread-writer-locks", ".sqlite-maintenance.lock"];

#[derive(Clone, Debug)]
pub struct Layout {
    /// The home with the conversations.
    pub shared: PathBuf,
    /// The home of the sign-in, when it is another one.
    pub shadow: Option<PathBuf>,
    /// Whether the user named `shared`; Codex finds its usual home by itself.
    named: bool,
}

fn is_private(name: &str) -> bool {
    matches!(name, "auth.json" | "auth.lock" | "models_cache.json")
        || name.strip_prefix("models_cache.").and_then(|rest| rest.strip_suffix(".json")).is_some_and(|middle| !middle.is_empty() && !middle.contains('.'))
}

/// Codex opens the shared databases in place, through `CODEX_SQLITE_HOME`.
fn is_database(name: &str) -> bool {
    let name = name.to_lowercase();
    [".sqlite", ".sqlite-wal", ".sqlite-shm", ".sqlite-journal"].iter().any(|end| name.ends_with(end))
}

fn names(folder: &Path) -> Result<Vec<String>, String> {
    let failed = |error: std::io::Error| format!("Could not read the Codex home '{}': {error}", folder.display());
    std::fs::read_dir(folder).map_err(failed)?.map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()).map_err(failed)).collect()
}

impl Layout {
    pub fn of(config: &Value) -> Layout {
        let named = text(config, "homePath");
        Layout { shared: agent::expand_home(named.unwrap_or("~/.codex")), shadow: text(config, "shadowHomePath").map(agent::expand_home), named: named.is_some() }
    }

    pub fn apply(&self, env: &mut Vec<(String, OsString)>, args: &mut Vec<String>) {
        let Some(shadow) = &self.shadow else {
            if self.named {
                env.push(("CODEX_HOME".to_owned(), self.shared.clone().into()));
            }
            return;
        };
        env.push(("CODEX_HOME".to_owned(), shadow.clone().into()));
        if !env.iter().any(|(name, value)| name == "CODEX_SQLITE_HOME" && !value.is_empty()) {
            env.push(("CODEX_SQLITE_HOME".to_owned(), self.shared.clone().into()));
        }
        // Codex takes its bundled plugins only from a path under its own home. The user's
        // arguments come last and win.
        let bundled = shadow.join(".tmp/bundled-marketplaces/openai-bundled");
        args.splice(0..0, ["-c".to_owned(), format!("marketplaces.openai-bundled.source={}", Value::from(bundled.to_string_lossy()))]);
    }

    /// Makes the shadow home and its links.
    pub fn prepare(&self) -> Result<(), String> {
        let Some(shadow) = &self.shadow else { return Ok(()) };
        if *shadow == self.shared {
            return Err(format!("Codex shadow home path '{}' must be different from the shared home path.", shadow.display()));
        }
        for folder in SHARED.iter().map(|name| self.shared.join(name)).chain([shadow.clone()]) {
            std::fs::create_dir_all(&folder).map_err(|error| format!("Could not make the Codex home '{}': {error}", folder.display()))?;
        }
        for name in names(shadow)?.iter().filter(|name| (is_private(name) && *name != "auth.json") || is_database(name)) {
            let path = shadow.join(name);
            if path.is_symlink() {
                std::fs::remove_file(&path).map_err(|error| format!("Could not replace '{}': {error}", path.display()))?;
            }
        }
        let linked = names(&self.shared)?.into_iter().filter(|name| !is_private(name) && !LOCAL.contains(&name.as_str()) && !is_database(name));
        for name in linked.chain(SHARED.map(str::to_owned)).collect::<BTreeSet<_>>() {
            link(&self.shared.join(&name), &shadow.join(&name), &name)?;
        }
        let auth = shadow.join("auth.json");
        if auth.is_symlink() {
            return Err(format!("Codex shadow home private entry '{}' must be a real file, not a symlink.", auth.display()));
        }
        Ok(())
    }
}

fn link(target: &Path, link: &Path, name: &str) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("Could not link '{}' to '{}': {error}", link.display(), target.display());
    match std::fs::read_link(link) {
        Ok(current) if link.parent().is_some_and(|folder| folder.join(&current) == target) => return Ok(()),
        Ok(_) => std::fs::remove_file(link).map_err(failed)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) if error.kind() != ErrorKind::InvalidInput => return Err(failed(error)),
        // Something Codex or the user made there.
        Err(_) if !REPLACEABLE.contains(&name) => {
            return Err(format!("Cannot create Codex shadow home entry '{name}' because '{}' already exists and is not a symlink.", link.display()));
        }
        Err(_) if name == "thread-writer-locks" && names(link)?.iter().any(|lock| lock.ends_with(".lock") && lock != ".coordination.lock") => {
            // A lock left there may still guard a live writer: shared on a later start.
            return Ok(());
        }
        Err(_) if link.is_dir() => std::fs::remove_dir_all(link).map_err(failed)?,
        Err(_) => std::fs::remove_file(link).map_err(failed)?,
    }
    std::os::unix::fs::symlink(target, link).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_shadow_home_shares_all_but_the_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let (shared, shadow) = (dir.path().join("main"), dir.path().join("work"));
        std::fs::create_dir_all(&shared).unwrap();
        for file in ["auth.json", "config.toml", "state.sqlite", "models_cache.zerux.json"] {
            std::fs::write(shared.join(file), "main").unwrap();
        }
        std::fs::create_dir_all(shadow.join("mcp-oauth-locks")).unwrap();
        let layout = Layout::of(&json!({ "homePath": shared, "shadowHomePath": shadow }));
        layout.prepare().unwrap();
        layout.prepare().unwrap();
        assert_eq!(std::fs::read_to_string(shadow.join("config.toml")).unwrap(), "main");
        assert!(shadow.join("sessions").is_symlink() && shadow.join("mcp-oauth-locks").is_symlink());
        assert!(["auth.json", "state.sqlite", "models_cache.zerux.json"].iter().all(|name| !shadow.join(name).exists()));
        // A file of its own in place of a shared one is not thrown away.
        std::fs::remove_file(shadow.join("config.toml")).unwrap();
        std::fs::write(shadow.join("config.toml"), "own").unwrap();
        assert!(layout.prepare().unwrap_err().contains("config.toml"));
        assert_eq!(std::fs::read_to_string(shadow.join("config.toml")).unwrap(), "own");
        assert!(Layout::of(&json!({ "homePath": shared, "shadowHomePath": shared })).prepare().is_err());
    }
}
