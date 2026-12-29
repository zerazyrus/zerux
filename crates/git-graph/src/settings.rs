//! `zerux:gitGraph:{getSettings,setSettings}`: port of `git-graph-settings-store.ts`.
//! Validation mirrors its zod schema, including zod 4's issue list as the thrown message.

use std::path::PathBuf;

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use crate::js;

pub const FILE_NAME: &str = "git-graph-repos.json";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueLinking {
    pub issue_regex: String,
    pub issue_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoSettings {
    pub initial_branches: Option<Vec<String>>,
    pub show_stashes: bool,
    pub show_tags: bool,
    pub include_reflogs: bool,
    pub first_parent_only: bool,
    pub hidden_remotes: Vec<String>,
    pub issue_linking: Option<IssueLinking>,
}

impl Default for RepoSettings {
    fn default() -> Self {
        Self {
            initial_branches: None,
            show_stashes: true,
            show_tags: true,
            include_reflogs: false,
            first_parent_only: false,
            hidden_remotes: Vec::new(),
            issue_linking: None,
        }
    }
}

/// One zod issue; field order matches zod 4's JSON.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Issue {
    InvalidType { expected: &'static str, code: &'static str, path: Vec<Value>, message: String },
    Size {
        origin: &'static str,
        code: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        maximum: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        minimum: Option<usize>,
        inclusive: bool,
        path: Vec<Value>,
        message: String,
    },
}

fn received(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

struct Validator {
    issues: Vec<Issue>,
}

impl Validator {
    fn invalid_type(&mut self, expected: &'static str, value: Option<&Value>, path: &[Value]) {
        self.issues.push(Issue::InvalidType {
            expected,
            code: "invalid_type",
            path: path.to_vec(),
            message: format!("Invalid input: expected {expected}, received {}", received(value)),
        });
    }

    fn too_big(&mut self, origin: &'static str, maximum: usize, path: &[Value]) {
        let unit = if origin == "array" { "items" } else { "characters" };
        self.issues.push(Issue::Size {
            origin,
            code: "too_big",
            maximum: Some(maximum),
            minimum: None,
            inclusive: true,
            path: path.to_vec(),
            message: format!("Too big: expected {origin} to have <={maximum} {unit}"),
        });
    }

    fn too_small(&mut self, origin: &'static str, minimum: usize, path: &[Value]) {
        let unit = if origin == "array" { "items" } else { "characters" };
        self.issues.push(Issue::Size {
            origin,
            code: "too_small",
            maximum: None,
            minimum: Some(minimum),
            inclusive: true,
            path: path.to_vec(),
            message: format!("Too small: expected {origin} to have >={minimum} {unit}"),
        });
    }

    fn string(&mut self, value: Option<&Value>, min: usize, max: usize, path: &[Value]) -> Option<String> {
        let Some(Value::String(s)) = value else {
            self.invalid_type("string", value, path);
            return None;
        };
        let len = js::utf16_len(s);
        let before = self.issues.len();
        if len < min {
            self.too_small("string", min, path);
        }
        if len > max {
            self.too_big("string", max, path);
        }
        (self.issues.len() == before).then(|| s.clone())
    }

    fn boolean(&mut self, value: Option<&Value>, path: &[Value]) -> Option<bool> {
        match value {
            Some(Value::Bool(b)) => Some(*b),
            other => {
                self.invalid_type("boolean", other, path);
                None
            }
        }
    }

    /// zod 4 checks the array's size before its elements and stops there when it is too big.
    fn string_array(&mut self, value: Option<&Value>, max_items: usize, max_len: usize, path: &[Value]) -> Option<Vec<String>> {
        let Some(Value::Array(items)) = value else {
            self.invalid_type("array", value, path);
            return None;
        };
        if items.len() > max_items {
            self.too_big("array", max_items, path);
            return None;
        }
        let mut out = Vec::with_capacity(items.len());
        let mut ok = true;
        for (index, item) in items.iter().enumerate() {
            let mut item_path = path.to_vec();
            item_path.push(json!(index));
            match self.string(Some(item), 0, max_len, &item_path) {
                Some(s) => out.push(s),
                None => ok = false,
            }
        }
        ok.then_some(out)
    }
}

fn key_path(key: &str) -> Vec<Value> {
    vec![json!(key)]
}

/// Parses with RepoSettingsSchema; Err holds the zod issue list.
pub fn parse_repo_settings(value: &Value) -> Result<RepoSettings, String> {
    let mut v = Validator { issues: Vec::new() };
    let Value::Object(obj) = value else {
        v.invalid_type("object", Some(value), &[]);
        return Err(issues_message(&v.issues));
    };
    let get = |key: &str| obj.get(key);
    let initial_branches = match get("initialBranches") {
        Some(Value::Null) => Some(None),
        other => v.string_array(other, 500, 512, &key_path("initialBranches")).map(Some),
    };
    let show_stashes = v.boolean(get("showStashes"), &key_path("showStashes"));
    let show_tags = v.boolean(get("showTags"), &key_path("showTags"));
    let include_reflogs = v.boolean(get("includeReflogs"), &key_path("includeReflogs"));
    let first_parent_only = v.boolean(get("firstParentOnly"), &key_path("firstParentOnly"));
    let hidden_remotes = v.string_array(get("hiddenRemotes"), 100, 255, &key_path("hiddenRemotes"));
    let issue_linking = match get("issueLinking") {
        Some(Value::Null) => Some(None),
        Some(Value::Object(link)) => {
            let regex = v.string(link.get("issueRegex"), 1, 500, &[json!("issueLinking"), json!("issueRegex")]);
            let url = v.string(link.get("issueUrl"), 1, 2048, &[json!("issueLinking"), json!("issueUrl")]);
            match (regex, url) {
                (Some(issue_regex), Some(issue_url)) => Some(Some(IssueLinking { issue_regex, issue_url })),
                _ => None,
            }
        }
        other => {
            v.invalid_type("object", other, &key_path("issueLinking"));
            None
        }
    };
    if !v.issues.is_empty() {
        return Err(issues_message(&v.issues));
    }
    match (
        initial_branches,
        show_stashes,
        show_tags,
        include_reflogs,
        first_parent_only,
        hidden_remotes,
        issue_linking,
    ) {
        (Some(initial_branches), Some(show_stashes), Some(show_tags), Some(include_reflogs), Some(first_parent_only), Some(hidden_remotes), Some(issue_linking)) => {
            Ok(RepoSettings {
                initial_branches,
                show_stashes,
                show_tags,
                include_reflogs,
                first_parent_only,
                hidden_remotes,
                issue_linking,
            })
        }
        _ => unreachable!("every failed field records an issue"),
    }
}

/// `JSON.stringify(issues, null, 2)`, zod 4's error message.
fn issues_message(issues: &[Issue]) -> String {
    serde_json::to_string_pretty(issues).unwrap_or_default()
}

/// Stored entries stay as read; entries written here keep the schema's field order.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Entry {
    #[serde(skip_deserializing)]
    Valid(RepoSettings),
    Raw(Value),
}

pub struct SettingsStore {
    data_dir: PathBuf,
    cache: Mutex<Option<IndexMap<String, Entry>>>,
}

impl SettingsStore {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir, cache: Mutex::new(None) }
    }

    fn path(&self) -> PathBuf {
        self.data_dir.join(FILE_NAME)
    }

    async fn read_all(&self) -> IndexMap<String, Entry> {
        match tokio::fs::read_to_string(self.path()).await {
            Ok(text) => match serde_json::from_str::<IndexMap<String, Entry>>(&text) {
                Ok(map) => map,
                Err(_) => IndexMap::new(),
            },
            Err(_) => IndexMap::new(),
        }
    }

    async fn loaded<'a>(
        &self,
        guard: &'a mut tokio::sync::MutexGuard<'_, Option<IndexMap<String, Entry>>>,
    ) -> &'a mut IndexMap<String, Entry> {
        if guard.is_none() {
            **guard = Some(self.read_all().await);
        }
        guard.as_mut().expect("loaded above")
    }

    /// Unknown or older shapes fall back field by field to defaults instead of failing the graph.
    pub async fn get(&self, repo_id: &str) -> RepoSettings {
        let mut guard = self.cache.lock().await;
        let all = self.loaded(&mut guard).await;
        let defaults = RepoSettings::default();
        let mut merged = match serde_json::to_value(&defaults) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let stored = match all.get(repo_id) {
            Some(Entry::Valid(valid)) => return valid.clone(),
            Some(Entry::Raw(raw)) => Some(raw),
            None => None,
        };
        match stored {
            Some(Value::Object(stored)) => {
                for (key, value) in stored {
                    merged.insert(key.clone(), value.clone());
                }
            }
            Some(Value::Array(items)) => {
                for (index, value) in items.iter().enumerate() {
                    merged.insert(index.to_string(), value.clone());
                }
            }
            _ => {}
        }
        parse_repo_settings(&Value::Object(merged)).unwrap_or(defaults)
    }

    pub async fn set(&self, repo_id: &str, settings: &Value) -> Result<(), String> {
        if repo_id.is_empty() || js::utf16_len(repo_id) > 512 {
            return Err("Invalid repository id".into());
        }
        let valid = parse_repo_settings(settings)?;
        if let Some(link) = &valid.issue_linking {
            // Reject regexes the renderer could not compile before they reach disk.
            regress::Regex::with_flags(&link.issue_regex, "g").map_err(|error| {
                format!("Invalid regular expression: /{}/g: {error}", link.issue_regex)
            })?;
        }
        let mut guard = self.cache.lock().await;
        let all = self.loaded(&mut guard).await;
        all.insert(repo_id.to_string(), Entry::Valid(valid));
        let text = serde_json::to_string_pretty(&*all).map_err(|e| e.to_string())?;
        // Holding the lock serializes writes like the TS write chain.
        let path = self.path();
        tokio::fs::create_dir_all(&self.data_dir).await.map_err(|e| e.to_string())?;
        let temp = path.with_file_name(format!("{FILE_NAME}.tmp"));
        tokio::fs::write(&temp, text).await.map_err(|e| e.to_string())?;
        tokio::fs::rename(&temp, &path).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}
