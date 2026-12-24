//! Whether an ACP agent may do what it asks for, from the thread's runtime mode, and which of the
//! agent's own answers says so.

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Ask,
}

/// The mode a thread runs its agent in.
#[derive(Clone, Debug)]
pub struct Policy {
    pub runtime_mode: String,
    pub plan_mode: bool,
    /// The agent runs in its own Auto mode: what it still asks about is for the user.
    pub reviews_itself: bool,
    pub cwd: PathBuf,
}

fn is_change(kind: &str) -> bool {
    matches!(kind, "edit" | "delete" | "move")
}

/// `path` without `..` and links, as far as it exists: a file about to be made has none yet.
fn real(path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(plain.pop()),
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    let mut missing = Vec::new();
    let mut found = plain.as_path();
    loop {
        if let Ok(real) = found.canonicalize() {
            return Some(missing.iter().rev().fold(real, |path, name| path.join(name)));
        }
        // A link to nowhere resolves to a place nothing can vouch for.
        if found.symlink_metadata().is_ok() {
            return None;
        }
        missing.push(found.file_name()?.to_owned());
        found = found.parent()?;
    }
}

/// Whether `path`, relative to `cwd`, is inside `cwd` whatever links it goes through.
pub fn is_inside(cwd: &Path, path: &str) -> bool {
    let path = path.strip_prefix("file://").unwrap_or(path);
    matches!((real(cwd), real(&cwd.join(path))), (Some(root), Some(path)) if path.starts_with(&root))
}

/// The files a tool call changes, or None when it does not say all of them plainly.
fn changed_paths(call: &Value) -> Option<Vec<&str>> {
    let mut paths = Vec::new();
    for location in call["locations"].as_array().into_iter().flatten() {
        paths.push(location["path"].as_str()?);
    }
    for part in call["content"].as_array().into_iter().flatten() {
        match part["type"].as_str()? {
            "content" | "terminal" => {}
            "diff" => paths.push(part["path"].as_str()?),
            _ => return None,
        }
    }
    for key in ["path", "filePath", "file_path"] {
        if let Some(path) = call["rawInput"].get(key).filter(|path| !path.is_null()) {
            paths.push(path.as_str()?);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

impl Policy {
    pub fn on_tool(&self, call: &Value) -> Verdict {
        let kind = call["kind"].as_str().unwrap_or("other");
        if matches!(kind, "read" | "search" | "think") {
            Verdict::Allow
        } else if self.plan_mode && (is_change(kind) || kind == "execute") {
            Verdict::Ask
        } else {
            match self.runtime_mode.as_str() {
                "approval-required" => Verdict::Ask,
                "auto-accept-edits" => {
                    let inside = is_change(kind) && changed_paths(call).is_some_and(|paths| paths.iter().all(|path| is_inside(&self.cwd, path)));
                    if inside { Verdict::Allow } else { Verdict::Ask }
                }
                "auto" if self.reviews_itself => Verdict::Ask,
                _ => Verdict::Allow,
            }
        }
    }

    /// The agent asks to run a command in a terminal of Zerux.
    pub fn on_terminal(&self) -> Verdict {
        if self.runtime_mode == "auto" && !self.plan_mode { Verdict::Allow } else { self.on_tool(&json!({ "kind": "execute" })) }
    }
}

/// The id of the agent's first answer of one of `kinds`, by their order.
fn option_of(options: &Value, kinds: &[&str]) -> Option<String> {
    let options = options.as_array()?;
    kinds.iter().find_map(|kind| options.iter().find(|option| option["kind"] == *kind)).and_then(|option| option["optionId"].as_str()).map(str::to_owned)
}

fn selected(option: Option<String>) -> Value {
    json!({ "outcome": option.map_or_else(|| json!({ "outcome": "cancelled" }), |id| json!({ "outcome": "selected", "optionId": id })) })
}

pub fn cancelled() -> Value {
    selected(None)
}

/// The agent's answer for what the thread's mode allows by itself: once rather than for good.
pub fn allowed(options: &Value) -> Value {
    selected(option_of(options, &["allow_once", "allow_always"]))
}

/// The agent's answer for the user's `decision`.
pub fn outcome(options: &Value, decision: &str) -> Value {
    selected(match decision {
        "accept" => option_of(options, &["allow_once", "allow_always"]),
        // An agent may offer only "once"; "cancelled" would stop the turn the user approved.
        "acceptForSession" | "acceptAlways" => option_of(options, &["allow_always", "allow_once"]),
        "decline" => option_of(options, &["reject_once", "reject_always"]),
        _ => None,
    })
}

/// The answers the UI offers: those the agent takes, and cancelling.
pub fn choices(options: &Value) -> Value {
    let has = |kind: &str| option_of(options, &[kind]).is_some();
    let mut choices = Vec::new();
    if has("allow_once") {
        choices.push(json!({ "decision": "accept", "label": "Allow once" }));
    }
    if has("allow_always") {
        choices.push(json!({ "decision": "acceptForSession", "label": "Always allow" }));
    }
    if has("reject_once") || has("reject_always") {
        choices.push(json!({ "decision": "decline", "label": "Deny" }));
    }
    choices.push(json!({ "decision": "cancel", "label": "Cancel" }));
    json!(choices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(mode: &str, cwd: &Path) -> Policy {
        Policy { runtime_mode: mode.into(), plan_mode: false, reviews_itself: false, cwd: cwd.into() }
    }

    #[test]
    fn edits_are_accepted_only_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("out")).unwrap();
        let edit = |path: &str| policy("auto-accept-edits", &root).on_tool(&json!({ "kind": "edit", "locations": [{ "path": path }] }));
        assert_eq!(edit("new/file.txt"), Verdict::Allow);
        assert_eq!(edit(root.join("a.txt").to_str().unwrap()), Verdict::Allow);
        assert_eq!(edit("../a.txt"), Verdict::Ask);
        assert_eq!(edit("out/a.txt"), Verdict::Ask);
        assert_eq!(policy("auto-accept-edits", &root).on_tool(&json!({ "kind": "edit" })), Verdict::Ask);
        assert_eq!(policy("auto-accept-edits", &root).on_tool(&json!({ "kind": "execute" })), Verdict::Ask);
    }

    #[test]
    fn an_agent_that_reviews_itself_asks_the_user() {
        let mut policy = policy("auto", Path::new("/"));
        let command = json!({ "kind": "execute" });
        assert_eq!(policy.on_tool(&command), Verdict::Allow);
        policy.reviews_itself = true;
        assert_eq!((policy.on_tool(&command), policy.on_terminal()), (Verdict::Ask, Verdict::Allow));
    }

    #[test]
    fn a_plan_changes_nothing_unasked() {
        let mut policy = policy("full-access", Path::new("/"));
        assert_eq!(policy.on_terminal(), Verdict::Allow);
        policy.plan_mode = true;
        assert_eq!(policy.on_terminal(), Verdict::Ask);
        assert_eq!(policy.on_tool(&json!({ "kind": "read" })), Verdict::Allow);
    }

    #[test]
    fn a_decision_picks_the_nearest_answer_the_agent_takes() {
        let options = json!([{ "kind": "allow_once", "optionId": "yes" }, { "kind": "reject_always", "optionId": "never" }]);
        assert_eq!(outcome(&options, "acceptForSession")["outcome"]["optionId"], "yes");
        assert_eq!(outcome(&options, "decline")["outcome"]["optionId"], "never");
        assert_eq!(outcome(&options, "cancel"), cancelled());
    }
}
