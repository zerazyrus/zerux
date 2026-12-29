//! The app's projects as an agent handles them. Changes go the way the UI's do, once their fields
//! are checked against the contract, which the UI does before it sends them.

use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::{Value, json};

use super::{Caller, required};
use crate::projects::{Mutation, TRACKED_FOLDERS_MAX, command};
use crate::settings::Object;
use crate::store::Project;
use crate::threads::{array, new_id};
use crate::vcs::repositories;
use crate::{State, agent, instances, managed_folders, preparation};

const PAGE: u64 = 20;
const MAX_PAGE: u64 = 100;
const COLORS: [&str; 18] = [
    "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
];
const SCRIPT_ICONS: [&str; 6] = ["play", "test", "lint", "configure", "build", "debug"];
const MISSING: &str = "The project was not found.";
const UNAVAILABLE: &str = "The operation could not be completed.";

/// Projects belong to the whole app, so only a thread the user gave full access changes them, and
/// only while it works.
fn may_change(caller: &Caller) -> Result<(), String> {
    let thread = caller.thread();
    let behind = || array(&caller.projection, "providerThreads").iter().any(|thread| array(thread, "pendingBackgroundTasks").iter().any(|task| task["kind"] == "subagent"));
    let live = thread["archivedAt"].is_null() && (caller.active_run().is_ok() || behind());
    if live && thread["runtimeMode"] == "full-access" && thread["interactionMode"] == "default" {
        return Ok(());
    }
    Err("Changing projects or environment settings needs a live full-access/default calling thread. Only the user can change a thread's access and mode.".to_owned())
}

/// Why a project command failed, as far as it is the agent's to know.
fn refused(error: Value) -> String {
    let cause = &error["cause"];
    match cause["_tag"].as_str() {
        Some("ProjectInvalidError") => cause["message"].as_str().unwrap_or(UNAVAILABLE).to_owned(),
        Some("ProjectNotFoundError") => MISSING.to_owned(),
        Some("ProjectWorkspaceConflictError") => "The workspace is already registered to a project.".to_owned(),
        Some("ProjectNotEmptyError") => "The project is not empty; force=true is required to delete it.".to_owned(),
        _ => UNAVAILABLE.to_owned(),
    }
}

/// The project with its settings as new threads take them.
fn shown(state: &State, settings: &Object, project: &Project) -> Value {
    let null = Value::Null;
    let at = |key: &str| settings.get(key).unwrap_or(&null);
    let id = project.project_id.as_str();
    let own = &at("projectSettingsOverrides")[id];
    let mut view = project.reply();
    view["scripts"] = preparation::scripts(settings, project);
    view["autoPull"] = crate::text::setting(settings, Some(id), "defaultAutoPull");
    // Settings took over what older projects kept in their row.
    let kept = if at("projectSettingsFolded") == true { &null } else { &project.default_model_selection };
    let model = own.get("defaultModelSelection").unwrap_or(kept);
    view["defaultModelSelection"] = if usable(state, settings, own, model) { model.clone() } else { Value::Null };
    view
}

/// Whether new threads can start with the model: its agent is on for the project, and the user did
/// not hide the model.
fn usable(state: &State, settings: &Object, own: &Value, selection: &Value) -> bool {
    let (Some(instance), Some(model)) = (selection["instanceId"].as_str(), selection["model"].as_str()) else { return false };
    let on = own["providerInstances"][instance]["enabled"].as_bool();
    let on = on.unwrap_or_else(|| instances::driver(state, instance).is_some() && agent::enabled(state, instance));
    let listed = |list: &Value| list.as_array().into_iter().flatten().any(|entry| entry.as_str().or(entry["slug"].as_str()).map(str::trim) == Some(model));
    let hidden = settings.get("providerModelPreferences").is_some_and(|all| listed(&all[instance]["hiddenModels"]));
    on && (!hidden || listed(&agent::instance(state, instance)["config"]["customModels"]))
}

fn find(state: &State, id: &str) -> Result<Project, String> {
    let found = state.projects.store.project(id).map_err(|_| UNAVAILABLE)?;
    found.filter(|project| project.deleted_at.is_none()).ok_or_else(|| MISSING.to_owned())
}

/// `zerux_project_list`.
pub fn list(state: &State, input: &Value) -> Result<Value, String> {
    let number = |key: &str, least: u64, default: u64| match &input[key] {
        Value::Null => Ok(default),
        value => value.as_u64().filter(|number| *number >= least).ok_or_else(|| format!("`{key}` must be a whole number of at least {least}.")),
    };
    let (cursor, limit) = (number("cursor", 0, 0)?, number("limit", 1, PAGE)?.min(MAX_PAGE));
    let all = state.projects.store.projects().map_err(|_| UNAVAILABLE)?;
    let settings = state.settings.full();
    let page = all.iter().skip(usize::try_from(cursor).unwrap_or(usize::MAX)).take(limit as usize);
    let next = cursor.saturating_add(limit);
    Ok(json!({ "projects": page.map(|project| shown(state, &settings, project)).collect::<Vec<_>>(), "nextCursor": (next < all.len() as u64).then_some(next) }))
}

/// `zerux_project_read`.
pub fn read(state: &State, input: &Value) -> Result<Value, String> {
    let project = find(state, required(input, "projectId")?)?;
    Ok(shown(state, &state.settings.full(), &project))
}

/// `zerux_project_create`.
pub async fn create(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    may_change(caller)?;
    let mut fields = checked(input, &["title", "workspaceRoot", "createWorkspaceRootIfMissing", "defaultModelSelection", "scripts", "trackedFolders"])?;
    let title = fields.get("title").and_then(Value::as_str).ok_or("`title` is missing.")?.to_owned();
    let has_model = fields.get("defaultModelSelection").is_some_and(|model| !model.is_null());
    if !fields.contains_key("workspaceRoot") {
        let filled = |key: &str| fields.get(key).and_then(Value::as_array).is_some_and(|list| !list.is_empty());
        if has_model || filled("scripts") || filled("trackedFolders") || fields.contains_key("createWorkspaceRootIfMissing") {
            return Err("A project started from its title takes only a title; set scripts or defaultModelSelection afterwards with zerux_project_update.".to_owned());
        }
        let scripts = fields.contains_key("scripts").then(Vec::new);
        let created = managed_folders::create_named(state, &title, scripts).await.map_err(super::refusal)?;
        let mut view = shown(state, &state.settings.full(), &find(state, created["projectId"].as_str().unwrap_or_default())?);
        if let Some(error) = created.get("commitError") {
            view["commitError"] = error.clone();
        }
        return Ok(view);
    }
    if has_model {
        return Err("Creating a project does not set its default model; set defaultModelSelection afterwards with zerux_project_update.".to_owned());
    }
    let id = new_id();
    fields.extend([("type".to_owned(), json!("project.create")), ("commandId".to_owned(), json!(new_id())), ("projectId".to_owned(), json!(id))]);
    change(state, fields).await?;
    Ok(shown(state, &state.settings.full(), &find(state, &id)?))
}

/// `zerux_project_update`.
pub async fn update(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    may_change(caller)?;
    let id = required(input, "projectId")?;
    let mut fields = checked(input, &[
        "title", "workspaceRoot", "defaultModelSelection", "autoPull", "projectIcon", "faviconPath", "defaultThreadEnvMode", "scripts", "trackedFolders", "pinned", "archived",
    ])?;
    fields.extend([("type".to_owned(), json!("project.update")), ("commandId".to_owned(), json!(new_id())), ("projectId".to_owned(), json!(id))]);
    change(state, fields).await?;
    Ok(shown(state, &state.settings.full(), &find(state, id)?))
}

async fn change(state: &Arc<State>, fields: Object) -> Result<Value, String> {
    let mutation = serde_json::from_value::<Mutation>(Value::Object(fields)).map_err(|error| error.to_string())?;
    command(state, mutation).await.map_err(refused)
}

/// `zerux_project_delete`.
pub async fn delete(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    may_change(caller)?;
    let id = required(input, "projectId")?;
    let force = match &input["force"] {
        Value::Null => None,
        value => Some(flag(value, "force")?),
    };
    if managed_folders::is_scratch(state, id) {
        return Err("\"No project\" is the built-in scratch project and cannot be deleted through MCP. The user can remove it in Settings.".to_owned());
    }
    command(state, Mutation::Delete { command_id: new_id(), project_id: id.to_owned(), force }).await.map_err(refused)
}

/// `zerux_project_clone`. As long as it takes: the agent's own call has a limit, and one it gives up
/// stops git.
pub async fn clone(state: &State, caller: &Caller, input: &Value) -> Result<Value, String> {
    may_change(caller)?;
    for key in ["provider", "repository", "remoteUrl", "destinationPath"] {
        if key == "destinationPath" || !input[key].is_null() {
            trimmed(&input[key], key, usize::MAX)?;
        }
    }
    if !input["protocol"].is_null() {
        one_of(&input["protocol"], "protocol", &["auto", "ssh", "https"])?;
    }
    repositories::clone_repository(state, input, None).await.map_err(|failure| failure.detail)
}

/// The fields of `input` named in `keys`, as the contract has them. A null clears where a field can
/// be empty, and elsewhere counts as left out.
fn checked(input: &Value, keys: &[&str]) -> Result<Object, String> {
    let mut fields = Object::new();
    for key in keys.iter().copied() {
        let Some(value) = input.get(key) else { continue };
        if value.is_null() {
            if matches!(key, "defaultModelSelection" | "projectIcon" | "faviconPath" | "defaultThreadEnvMode") {
                fields.insert(key.to_owned(), Value::Null);
            }
            continue;
        }
        let value = match key {
            "title" | "workspaceRoot" => json!(trimmed(value, key, usize::MAX)?),
            "defaultModelSelection" => model(value)?,
            "projectIcon" => icon(value)?,
            "faviconPath" => json!(not_blank(value, key)?),
            "defaultThreadEnvMode" => json!(one_of(value, key, &["local", "worktree"])?),
            "scripts" => items(value, key)?.iter().enumerate().map(|(at, value)| script(value, &format!("scripts[{at}]"))).collect::<Result<_, _>>()?,
            "trackedFolders" => {
                let folders = items(value, key)?;
                if folders.len() > TRACKED_FOLDERS_MAX {
                    return Err(format!("`trackedFolders` takes at most {TRACKED_FOLDERS_MAX} folders."));
                }
                let folder = |(at, value): (usize, &Value)| {
                    let (path, name) = (format!("trackedFolders[{at}].path"), format!("trackedFolders[{at}].name"));
                    Ok::<_, String>(json!({ "path": not_blank(&value["path"], &path)?, "name": trimmed(&value["name"], &name, 128)? }))
                };
                folders.iter().enumerate().map(folder).collect::<Result<_, _>>()?
            }
            _ => json!(flag(value, key)?),
        };
        fields.insert(key.to_owned(), value);
    }
    Ok(fields)
}

fn flag(value: &Value, name: &str) -> Result<bool, String> {
    value.as_bool().ok_or_else(|| format!("`{name}` must be true or false."))
}

fn items<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value.as_array().ok_or_else(|| format!("`{name}` must be a list."))
}

fn not_blank<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value.as_str().filter(|text| !text.trim().is_empty()).ok_or_else(|| format!("`{name}` must be text that is not empty."))
}

/// Text without the space around it, of at most `max` UTF-16 units as the contract counts them.
fn trimmed<'a>(value: &'a Value, name: &str, max: usize) -> Result<&'a str, String> {
    let text = not_blank(value, name)?.trim();
    if text.encode_utf16().count() > max { Err(format!("`{name}` takes at most {max} characters.")) } else { Ok(text) }
}

fn one_of<'a>(value: &'a Value, name: &str, known: &[&str]) -> Result<&'a str, String> {
    value.as_str().filter(|text| known.contains(text)).ok_or_else(|| format!("`{name}` must be one of {}.", known.join(", ")))
}

fn icon(value: &Value) -> Result<Value, String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("a valid pattern"));
    static LETTERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}][\p{L}\p{N}\p{M}\x{200c}\x{200d}]*$").expect("a valid pattern"));
    let color = || one_of(&value["color"], "projectIcon.color", &COLORS);
    match one_of(&value["kind"], "projectIcon.kind", &["lucide", "emoji", "monogram"])? {
        "lucide" => {
            let name = trimmed(&value["name"], "projectIcon.name", 64)?;
            if !NAME.is_match(name) {
                return Err("`projectIcon.name` must be the name of a Lucide icon, such as folder-git-2.".to_owned());
            }
            Ok(json!({ "kind": "lucide", "name": name, "color": color()? }))
        }
        "emoji" => Ok(json!({ "kind": "emoji", "emoji": trimmed(&value["emoji"], "projectIcon.emoji", 32)? })),
        // That there are at most two is the project command's to say.
        _ => {
            let text = trimmed(&value["text"], "projectIcon.text", 32)?;
            if !LETTERS.is_match(text) {
                return Err("`projectIcon.text` must be letters or digits.".to_owned());
            }
            Ok(json!({ "kind": "monogram", "text": text, "color": color()? }))
        }
    }
}

fn script(value: &Value, name: &str) -> Result<Value, String> {
    let at = |key: &str| format!("{name}.{key}");
    let mut script = json!({ "icon": one_of(&value["icon"], &at("icon"), &SCRIPT_ICONS)?, "runOnWorktreeCreate": flag(&value["runOnWorktreeCreate"], &at("runOnWorktreeCreate"))? });
    for key in ["id", "name", "command", "previewUrl"] {
        if key != "previewUrl" || !value[key].is_null() {
            script[key] = json!(trimmed(&value[key], &at(key), usize::MAX)?);
        }
    }
    for key in ["runOnSettle", "stopOnSettle", "async", "autoOpenPreview"] {
        if !value[key].is_null() {
            script[key] = json!(flag(&value[key], &at(key))?);
        }
    }
    Ok(script)
}

fn model(value: &Value) -> Result<Value, String> {
    // Older callers name the agent by `provider`.
    let instance = if value["instanceId"].is_null() { &value["provider"] } else { &value["instanceId"] };
    let mut selection = json!({ "instanceId": trimmed(instance, "defaultModelSelection.instanceId", usize::MAX)?, "model": trimmed(&value["model"], "defaultModelSelection.model", usize::MAX)? });
    let wrong = || "`defaultModelSelection.options` must map option ids to text or true/false.".to_owned();
    let option = |id: &str, value: &Value| if value.is_string() || value.is_boolean() { Ok(json!({ "id": id, "value": value })) } else { Err(wrong()) };
    let options: Result<Vec<Value>, String> = match &value["options"] {
        Value::Null => return Ok(selection),
        Value::Object(options) => options.iter().map(|(id, value)| option(id, value)).collect(),
        Value::Array(options) => options.iter().map(|entry| option(entry["id"].as_str().ok_or_else(wrong)?, &entry["value"])).collect(),
        _ => Err(wrong()),
    };
    selection["options"] = Value::Array(options?);
    Ok(selection)
}
