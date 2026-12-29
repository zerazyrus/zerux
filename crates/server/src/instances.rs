//! Agent instances: the user can set up an agent several times (work and private accounts, two
//! versions), each with its own program, home, variables and arguments. An instance id is what
//! threads and settings name; its *driver* says which agent it is. Without settings, each
//! agent has one instance named after its driver.

use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::codex::home;
use crate::providers::codex_runtime;
use crate::{State, acp, agent, claude, codex, echo};

/// The agents with a default instance, in the order the UI lists their default instances.
fn defaults(state: &State) -> impl Iterator<Item = &'static str> {
    [codex::INSTANCE_ID, claude::INSTANCE_ID, acp::ANTIGRAVITY, acp::OMP].into_iter().chain(state.options.echo.then_some(echo::INSTANCE_ID))
}

fn known(state: &State, driver: &str) -> Option<&'static str> {
    defaults(state).chain([acp::DRIVER]).find(|known| *known == driver)
}

/// The driver of instance `id`, unless Zerux has no such instance or agent.
pub fn driver(state: &State, id: &str) -> Option<&'static str> {
    match agent::instance(state, id)["driver"].as_str() {
        Some(driver) => known(state, driver),
        None => defaults(state).find(|default| *default == id),
    }
}

/// Every instance of an agent Zerux runs, with its driver: the default ones first.
pub fn all(state: &State) -> Vec<(String, &'static str)> {
    let settings = state.settings.full();
    let configured = settings.get("providerInstances").and_then(Value::as_object);
    let driver_of = |id: &str| configured.and_then(|all| all.get(id)).map_or_else(|| defaults(state).find(|default| *default == id), |instance| instance["driver"].as_str().and_then(|driver| known(state, driver)));
    let added = configured.into_iter().flat_map(|all| all.keys().map(String::as_str)).filter(|id| !defaults(state).any(|default| default == *id));
    let mut all: Vec<(String, &'static str)> = defaults(state).filter_map(|id| Some((id.to_owned(), driver_of(id)?))).collect();
    all.extend(added.filter_map(|id| Some((id.to_owned(), driver_of(id)?))));
    all
}

/// An agent's name for the user.
pub fn label(driver: &str) -> &'static str {
    match driver {
        codex::INSTANCE_ID => "Codex",
        claude::INSTANCE_ID => "Claude",
        acp::ANTIGRAVITY => "Antigravity",
        acp::OMP => "OMP",
        acp::DRIVER => "ACP agent",
        _ => "Echo",
    }
}

/// The CLI of an agent without a path of its own in settings.
pub fn program_name(driver: &str) -> &'static str {
    match driver {
        codex::INSTANCE_ID => "codex",
        acp::ANTIGRAVITY => "agy",
        acp::OMP => "omp",
        _ => "claude",
    }
}

/// Whether an instance set up as `new` runs in another way than as `old`: a name or a colour
/// does not matter.
pub fn runs_differently(old: &Value, new: &Value) -> bool {
    ["driver", "enabled", "environment", "config"].iter().any(|key| old[key] != new[key])
}

/// How to run the CLI of one instance.
#[derive(Clone, Debug)]
pub struct Program {
    pub binary: PathBuf,
    /// Variables over the server's own: `PATH` of the login shell, the instance's, its home.
    pub env: Vec<(String, OsString)>,
    /// The instance's `launchArgs`, in words.
    pub args: Vec<String>,
}

impl Program {
    pub fn command(&self) -> tokio::process::Command {
        let mut command = crate::process::background(&self.binary);
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
    }

    pub fn path(&self) -> Option<&OsString> {
        self.env.iter().rev().find(|(name, _)| name == "PATH").map(|(_, value)| value)
    }

    pub fn variable(&self, name: &str) -> Option<&str> {
        self.env.iter().rev().find(|(known, _)| known == name).and_then(|(_, value)| value.to_str())
    }
}

/// A text setting of an instance's `config`, unless it is blank.
pub fn text<'a>(config: &'a Value, key: &str) -> Option<&'a str> {
    config[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The variables of instance `id` over the server's own: `PATH` of the login shell, then what
/// the user set.
pub async fn environment(state: &State, id: &str) -> Vec<(String, OsString)> {
    let mut env: Vec<(String, OsString)> = agent::login_path().await.into_iter().map(|path| ("PATH".to_owned(), path)).collect();
    for (name, value) in state.settings.instance_environment(id, &agent::instance(state, id)) {
        let home = matches!(name.as_str(), "CODEX_HOME" | "CLAUDE_CONFIG_DIR");
        env.push((name, if home { agent::expand_home(&value).into() } else { value.into() }));
    }
    // Where the vendors' installers put their CLIs; no shell that is already open knows it yet.
    let last = |name: &str| env.iter().rev().find(|(known, _)| known == name).map(|(_, value)| value.clone());
    let home = last("HOME").map_or_else(crate::paths::home, PathBuf::from);
    let folders = std::env::split_paths(&last("PATH").unwrap_or_default()).chain(vendor_folders(&home)).collect::<Vec<_>>();
    if let Ok(path) = std::env::join_paths(folders) {
        env.push(("PATH".to_owned(), path));
    }
    env
}

fn vendor_folders(home: &std::path::Path) -> Vec<PathBuf> {
    let mut folders = vec![home.join(".local").join("bin")];
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA").map_or_else(|| home.join("AppData/Local"), PathBuf::from);
        let roaming = std::env::var_os("APPDATA").map_or_else(|| home.join("AppData/Roaming"), PathBuf::from);
        folders.extend([local.join("Programs/OpenAI/Codex/bin"), local.join("agy/bin"), local.join("omp"), home.join(".bun/bin"), roaming.join("npm")]);
    }
    folders
}

/// Where an instance of Claude or Codex keeps its conversations.
pub async fn home(state: &State, id: &str, driver: &str) -> PathBuf {
    let config = &agent::instance(state, id)["config"];
    let mut program = Program { binary: PathBuf::new(), env: environment(state, id).await, args: Vec::new() };
    let named = text(config, "homePath").map(agent::expand_home);
    if driver == codex::INSTANCE_ID {
        let from_env = || program.variable("CODEX_HOME").filter(|home| !home.is_empty() && !codex::is_managed(config)).map(PathBuf::from);
        return named.or_else(from_env).unwrap_or_else(|| home::Layout::of(config).shared);
    }
    program.env.extend(named.map(|home| ("CLAUDE_CONFIG_DIR".to_owned(), home.into())));
    claude::config_folder(&program)
}

/// The program of an instance: the `binaryPath` of its settings, else the agent's CLI on `path`.
fn find(state: &State, config: &Value, driver: &str, label: &str, path: Option<&OsString>) -> Result<PathBuf, String> {
    let name = text(config, "binaryPath").unwrap_or(program_name(driver));
    if crate::paths::is_path(name) {
        let path = agent::expand_home(name);
        return Ok(agent::program_file(&path).unwrap_or(path));
    }
    let own = || if driver == codex::INSTANCE_ID && codex::is_managed(config) { codex_runtime::active(state).map(|(_, program)| program) } else { None };
    agent::find_program(path, name).or_else(own).ok_or_else(|| format!("Could not find {label} CLI (`{name}`). Install it, or set its path in Settings → Providers → {label}."))
}

/// What the instance's CLI runs with, once found.
pub async fn program(state: &State, id: &str) -> Result<Program, String> {
    let instance = agent::instance(state, id);
    let config = &instance["config"];
    let driver = driver(state, id).ok_or_else(|| format!("The provider '{id}' is not available in Zerux."))?;
    let label = instance["displayName"].as_str().unwrap_or_else(|| label(driver));
    let mut program = Program { binary: PathBuf::new(), env: environment(state, id).await, args: words(text(config, "launchArgs").unwrap_or_default()) };
    program.binary = find(state, config, driver, label, program.path())?;
    if driver == codex::INSTANCE_ID {
        let mut layout = home::Layout::of(config);
        // A second account in the managed set-up signs in to a home of its own.
        if codex::is_managed(config) && layout.shadow.is_none() && id != codex::INSTANCE_ID {
            layout.shadow = Some(state.options.data_dir.join("providers/codex").join(id).join("shadow"));
        }
        let prepared = layout.clone();
        tokio::task::spawn_blocking(move || prepared.prepare()).await.map_err(|error| error.to_string())??;
        layout.apply(&mut program.env, &mut program.args);
    } else {
        if let Some(home) = text(config, "homePath") {
            program.env.push(("CLAUDE_CONFIG_DIR".to_owned(), agent::expand_home(home).into()));
        }
        if let Some(window) = text(config, "autoCompactWindow") {
            program.env.push(("CLAUDE_CODE_AUTO_COMPACT_WINDOW".to_owned(), window.into()));
        }
        program.args = flags(program.args);
    }
    Ok(program)
}

/// Splits a command line as a shell would: quotes group words, and a backslash keeps the quote or
/// space after it.
pub fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote = None;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '\\') if rest.peek().is_some_and(|next| "\"\\$`".contains(*next)) => word.extend(rest.next()),
            (None, '\\') if rest.peek().is_some_and(|next| next.is_whitespace() || "'\"".contains(*next)) => word.extend(rest.next()),
            (None, '\'' | '"') => (quote, started) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            (_, c) => word.push(c),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    words
}

/// Only flags and their values: Claude would take any other word for a prompt.
fn flags(words: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    // What follows `--` is only words.
    for word in words.into_iter().take_while(|word| word != "--") {
        let value = kept.last().is_some_and(|flag| flag.starts_with("--") && !flag.contains('='));
        if word.starts_with("--") || value {
            kept.push(word);
        }
    }
    kept
}

/// Puts what the user said about the instance on the entry its agent reports.
pub fn dress(state: &State, id: &str, driver: &str, mut entry: Value) -> Value {
    let instance = agent::instance(state, id);
    let config = &instance["config"];
    entry["instanceId"] = json!(id);
    entry["driver"] = json!(driver);
    entry["supportsTextGeneration"] = json!(crate::text::writes(Some(driver)));
    entry["displayName"] = json!(instance["displayName"].as_str().unwrap_or_else(|| label(driver)));
    if let Some(color) = text(&instance, "accentColor") {
        entry["accentColor"] = json!(color);
    }
    let own: Vec<Value> = config["customModels"].as_array().into_iter().flatten().filter_map(custom_model).collect();
    if let Some(models) = entry["models"].as_array_mut() {
        for model in own {
            if !models.iter().any(|known| known["slug"] == model["slug"]) {
                models.push(model);
            }
        }
    }
    entry
}

/// A model the user added by name: a slug, or an object with a `slug` and `name`.
fn custom_model(model: &Value) -> Option<Value> {
    let slug = model.as_str().or(model["slug"].as_str()).map(str::trim).filter(|slug| !slug.is_empty())?;
    let name = model["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(slug);
    Some(json!({ "slug": slug, "name": name, "isCustom": true, "capabilities": { "optionDescriptors": [] } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_arguments_split_like_a_shell() {
        assert_eq!(words(r#"-c 'a b' --x="y \"z\"" one\ two "" "#), ["-c", "a b", r#"--x=y "z""#, "one two", ""]);
        assert_eq!(words(r"C:\dir"), [r"C:\dir"]);
    }

    #[test]
    fn claude_gets_no_stray_words() {
        assert_eq!(flags(words("hello --add-dir /a extra --chrome -- prompt")), ["--add-dir", "/a", "--chrome"]);
        assert_eq!(flags(words("--a=b stray")), ["--a=b"]);
    }
}
