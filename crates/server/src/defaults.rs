//! The defaults the UI compiles in, exported with its protocol (`defaults.json` beside
//! `rpc.json`). The server stores settings and shortcuts as changes from these, and answers in
//! the sparse and overrides-only forms only to a UI whose digests equal these.

use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    pub settings: SettingsDefaults,
    pub keybindings: KeybindingDefaults,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDefaults {
    /// Every setting at its default, in wire (JSON) form.
    pub defaults: Map<String, Value>,
    /// Object settings stored field by field, so a default field is left out.
    pub nested_keys: Vec<String>,
    /// Older per-project maps, derived from `projectSettingsOverrides`.
    pub legacy_keys: Vec<String>,
    /// The fields a `projectSettingsOverrides` entry may have.
    pub project_override_keys: Vec<String>,
    pub digest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingDefaults {
    pub max_count: usize,
    /// Every command a rule may name, besides `script.<id>.run`.
    pub commands: Vec<String>,
    /// `{ key, command, when? }` as written.
    pub defaults: Vec<Value>,
    /// The same, compiled.
    pub resolved: Vec<Value>,
    pub digest: String,
}

pub static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../protocol/schema/defaults.json")).expect("defaults.json matches its export script")
});
