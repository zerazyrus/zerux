//! The skills Claude finds for a session in a folder: the
//! administrator's, the user's, the project's, those of `--add-dir` folders, and those of
//! plugins. Claude lists commands by itself but does not say where a skill is or who may use it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

use super::files::{self, Source};
use crate::agent;

struct Root {
    folder: PathBuf,
    scope: &'static str,
    /// The plugin's name, which its skills carry.
    prefix: Option<String>,
}

#[derive(Default, Debug, PartialEq)]
struct Front {
    name: Option<String>,
    description: Option<String>,
    only_user: bool,
    only_agent: bool,
}

/// What Claude's settings say about skills and plugins.
#[derive(Default)]
struct Choices {
    /// `skillOverrides`: `off`, `user-invocable-only`, `on` or `name-only`.
    skills: HashMap<String, String>,
    plugins: HashMap<String, bool>,
}

fn choices(config: &Path, cwd: Option<&Path>) -> Choices {
    let mut choices = Choices::default();
    for (_, path) in files::settings(config, cwd) {
        let settings = files::read(&path);
        let skills: Vec<(&String, Option<&str>)> = settings["skillOverrides"].as_object().into_iter().flatten().map(|(name, value)| (name, value.as_str())).collect();
        // Claude drops the whole map when one entry is not a value it knows.
        if skills.iter().all(|(_, value)| value.is_some_and(|value| ["on", "name-only", "user-invocable-only", "off"].contains(&value))) {
            choices.skills.extend(skills.into_iter().filter_map(|(name, value)| Some((name.clone(), value?.to_owned()))));
        }
        for (key, value) in settings["enabledPlugins"].as_object().into_iter().flatten() {
            match value.as_bool() {
                Some(enabled) => choices.plugins.insert(key.clone(), enabled),
                None => choices.plugins.remove(key),
            };
        }
    }
    choices
}

/// `path` without `.` and `..`, from `base` when it is relative.
fn resolve(base: &Path, path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in base.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// The values of a repeatable launch flag; `--add-dir` takes several words at once.
fn flag_values(args: &[String], flag: &str, many: bool) -> Vec<String> {
    let mut values = Vec::new();
    let mut taking = false;
    for arg in args {
        if arg == flag {
            taking = true;
        } else if let Some(value) = arg.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')) {
            values.push(value.to_owned());
            taking = false;
        } else if arg.starts_with('-') {
            taking = false;
        } else if taking {
            values.push(arg.clone());
            taking = many;
        }
    }
    values
}

fn texts(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// The folders `declared` names inside the plugin at `install`, and nowhere else.
fn inside(install: &Path, declared: &[&str]) -> Vec<PathBuf> {
    let Ok(real) = dunce::canonicalize(install) else { return Vec::new() };
    declared.iter().map(|path| resolve(install, path)).filter(|folder| folder.starts_with(install) && dunce::canonicalize(folder).is_ok_and(|folder| folder.starts_with(&real))).collect()
}

/// Where the plugin at `install` keeps its skills. `listed` is what its marketplace says.
fn plugin_roots(install: &Path, scope: &'static str, prefix: &str, manifest: &Value, listed: Option<Vec<&str>>) -> Vec<Root> {
    let root = |folder| Root { folder, scope, prefix: Some(prefix.to_owned()) };
    let default = install.join("skills");
    let listed = listed.map(|listed| inside(install, &listed)).unwrap_or_default();
    if !listed.is_empty() {
        return listed.into_iter().map(|folder| root(if folder == install { default.clone() } else { folder })).collect();
    }
    let mut folders = Vec::new();
    if default.is_dir() {
        folders.push(default);
    } else if manifest["skills"].is_null() && install.join("SKILL.md").is_file() {
        folders.push(install.to_owned());
    }
    folders.extend(inside(install, &texts(&manifest["skills"])));
    folders.into_iter().map(root).collect()
}

fn manifest(install: &Path) -> Value {
    files::read(&install.join(".claude-plugin/plugin.json"))
}

/// Plugins of `--plugin-dir` folders: the folder itself, or each plugin in it.
fn inline_plugins(folders: Vec<PathBuf>, choices: &Choices, names: &mut HashSet<String>) -> Vec<Root> {
    let mut roots = Vec::new();
    for folder in folders {
        let single = [".claude-plugin/plugin.json", "skills", "SKILL.md"].iter().any(|part| folder.join(part).exists());
        let installs = if single { vec![folder] } else { children(&folder).into_iter().map(|name| folder.join(name)).filter(|child| child.join(".claude-plugin/plugin.json").is_file()).collect() };
        for install in installs {
            let manifest = manifest(&install);
            let folder_name = install.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let name = manifest["name"].as_str().map_or(folder_name, str::to_owned);
            let enabled = choices.plugins.get(&format!("{name}@inline")).copied().unwrap_or(manifest["defaultEnabled"] != false);
            if enabled {
                names.insert(name.to_lowercase());
                roots.extend(plugin_roots(&install, "user", &name, &manifest, None));
            }
        }
    }
    roots
}

/// Installed plugins that are on, for the user or for the project `cwd` is in.
fn installed_plugins(config: &Path, cwd: Option<&Path>, choices: &Choices, inline: &HashSet<String>) -> Vec<Root> {
    let folder = config.join("plugins");
    let installed = files::read(&folder.join("installed_plugins.json"));
    let marketplaces = files::read(&folder.join("known_marketplaces.json"));
    let base = cwd.unwrap_or(Path::new("/"));
    let real = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let places: Vec<PathBuf> = cwd.map(|cwd| [Some(real(cwd)), files::repository(&real(cwd))].into_iter().flatten().collect()).unwrap_or_default();
    let mut roots = Vec::new();
    let ordered: BTreeMap<&String, &Value> = installed["plugins"].as_object().into_iter().flatten().collect();
    for (key, records) in ordered.into_iter().filter(|(key, _)| choices.plugins.get(*key) == Some(&true)) {
        let applies = |record: &&Value| match record["scope"].as_str() {
            Some("user" | "managed") => true,
            Some("project" | "local") => record["projectPath"].as_str().is_some_and(|path| places.contains(&real(Path::new(path)))),
            _ => false,
        };
        let records: Vec<&Value> = records.as_array().into_iter().flatten().filter(applies).collect();
        let path_of = |record: &Value| record["installPath"].as_str().map(|path| resolve(base, path));
        let Some((record, cached)) = records.iter().find_map(|record| path_of(record).filter(|path| path.exists()).map(|path| (*record, path))) else { continue };
        let (name, marketplace) = key.rsplit_once('@').unwrap_or((key, ""));
        let known = &marketplaces[marketplace];
        let location = known["installLocation"].as_str().map(PathBuf::from);
        let listing = location.as_ref().map(|location| files::read(&location.join(".claude-plugin/marketplace.json"))).unwrap_or_default();
        let entry = listing["plugins"].as_array().into_iter().flatten().find(|entry| entry["name"] == name).cloned().unwrap_or_default();
        let source = entry["source"].as_str();
        // A marketplace that is a folder of the user's own is used where it is.
        let live = location.filter(|_| known["source"]["source"] == "directory").and_then(|location| Some((resolve(&location, source?), location)));
        let live = live.filter(|(path, location)| path.starts_with(location) && path.exists()).map(|(path, _)| path);
        let install = live.unwrap_or(cached);
        let manifest = manifest(&install);
        let prefix = manifest["name"].as_str().unwrap_or(name);
        if prefix.is_empty() || inline.contains(&prefix.to_lowercase()) {
            continue;
        }
        let is_root = source.is_some_and(|source| source.split('/').all(|part| part.is_empty() || part == "."));
        let listed = (is_root && !entry["skills"].is_null()).then(|| texts(&entry["skills"]));
        let scope = if matches!(record["scope"].as_str(), Some("user" | "managed")) { "user" } else { "project" };
        roots.extend(plugin_roots(&install, scope, prefix, &manifest, listed));
    }
    roots
}

fn children(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries.filter_map(|entry| entry.file_name().into_string().ok()).collect();
    names.sort();
    names
}

/// The frontmatter of a `SKILL.md`; none at all is fine.
fn front(text: &str) -> Front {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Front::default();
    }
    let lines: Vec<&str> = lines.take_while(|line| line.trim_end() != "---").collect();
    let fields = fields(&lines);
    let text = |key: &str| fields.get(key).map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    let is = |key: &str, word: &str| fields.get(key).is_some_and(|text| text.trim().eq_ignore_ascii_case(word));
    Front { name: text("name"), description: text("description"), only_user: is("disable-model-invocation", "true"), only_agent: is("user-invocable", "false") }
}

/// The top-level text fields of a YAML mapping: plain, quoted, folded (`>`) and literal (`|`)
/// ones, which is all the frontmatter of a skill uses for the fields read here.
fn fields(lines: &[&str]) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        let Some((key, value)) = line.split_once(':').filter(|(key, _)| !key.starts_with([' ', '\t', '#', '-']) && !key.is_empty()) else { continue };
        let start = at;
        while at < lines.len() && (lines[at].trim().is_empty() || lines[at].starts_with([' ', '\t'])) {
            at += 1;
        }
        let more = &lines[start..at];
        let value = value.trim();
        let text = if value.starts_with(['|', '>']) {
            let indent = more.iter().filter(|line| !line.trim().is_empty()).map(|line| line.len() - line.trim_start().len()).min().unwrap_or(0);
            let body: Vec<&str> = more.iter().map(|line| line.get(indent..).unwrap_or_default()).collect();
            body.join(if value.starts_with('>') { " " } else { "\n" })
        } else {
            let whole = std::iter::once(value).chain(more.iter().map(|line| line.trim())).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ");
            scalar(&whole)
        };
        fields.insert(key.trim().to_owned(), text);
    }
    fields
}

fn scalar(text: &str) -> String {
    if text.starts_with('"') {
        let end = text.char_indices().skip(1).find(|(at, c)| *c == '"' && !text[..*at].ends_with('\\')).map_or(text.len(), |(at, _)| at + 1);
        return serde_json::from_str(&text[..end]).unwrap_or_else(|_| text.trim_matches('"').to_owned());
    }
    if let Some(inner) = text.strip_prefix('\'') {
        return inner.strip_suffix('\'').unwrap_or(inner).replace("''", "'");
    }
    text.split(" #").next().unwrap_or_default().trim_end().to_owned()
}

/// Whether the composer can name it as `$name`.
fn is_mention(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "_:-".contains(c))
}

/// The skills for a session in `cwd`; where two have one name, the first found wins.
pub fn discover(config: &Path, cwd: Option<&Path>, args: &[String]) -> Vec<Value> {
    let choices = choices(config, cwd);
    let base = cwd.unwrap_or(Path::new("/"));
    let plain = |folder: PathBuf, scope| Root { folder, scope, prefix: None };
    let mut roots = vec![plain(files::managed_folder().join(".claude/skills"), "user"), plain(config.join("skills"), "user")];
    roots.extend(cwd.map(|cwd| plain(cwd.join(".claude/skills"), "project")));
    roots.extend(flag_values(args, "--add-dir", true).iter().map(|folder| plain(resolve(base, folder).join(".claude/skills"), "project")));
    let mut folders: Vec<PathBuf> = flag_values(args, "--plugin-dir", false).iter().map(|folder| resolve(base, folder)).collect();
    let env = files::settings(config, None).into_iter().filter(|(source, _)| matches!(source, Source::User | Source::Managed));
    let env = env.filter_map(|(_, path)| files::read(&path)["env"]["CLAUDE_CODE_PLUGIN_DIRS"].as_str().map(str::to_owned)).last();
    let env = env.or_else(|| std::env::var("CLAUDE_CODE_PLUGIN_DIRS").ok()).unwrap_or_default();
    folders.extend(env.split(':').map(|folder| agent::expand_home(folder.trim())).filter(|folder| folder.is_absolute()));
    let mut inline = HashSet::new();
    roots.extend(inline_plugins(folders, &choices, &mut inline));
    roots.extend(installed_plugins(config, cwd, &choices, &inline));

    let mut found: BTreeMap<String, Value> = BTreeMap::new();
    for root in roots {
        let single = root.prefix.is_some() && root.folder.join("SKILL.md").is_file();
        let names = if single { root.folder.file_name().map(|name| vec![name.to_string_lossy().into_owned()]).unwrap_or_default() } else { children(&root.folder) };
        for folder in names {
            let path = if single { root.folder.join("SKILL.md") } else { root.folder.join(&folder).join("SKILL.md") };
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let front = front(&text);
            let name = match &root.prefix {
                None => folder.clone(),
                Some(prefix) => {
                    let own = front.name.as_deref().filter(|_| single).map(|name| name.strip_prefix(&format!("{prefix}:")).unwrap_or(name)).unwrap_or(&folder);
                    let own: String = own.chars().map(|c| if c.is_ascii_alphanumeric() || "_-".contains(c) { c } else { '-' }).collect();
                    format!("{prefix}:{own}")
                }
            };
            if found.contains_key(&name) || (root.prefix.is_some() && !is_mention(&name)) {
                continue;
            }
            let choice = choices.skills.get(&name).filter(|_| root.prefix.is_none()).map(String::as_str);
            let mut skill = Map::from_iter([
                ("name".to_owned(), json!(name)),
                ("path".to_owned(), json!(path.to_string_lossy())),
                ("enabled".to_owned(), json!(choice != Some("off"))),
                ("scope".to_owned(), json!(root.scope)),
            ]);
            if let Some(description) = front.description {
                skill.insert("description".to_owned(), json!(description));
            }
            if front.only_user || choice == Some("user-invocable-only") {
                skill.insert("userInvocationOnly".to_owned(), json!(true));
            }
            if front.only_agent {
                skill.insert("userInvocable".to_owned(), json!(false));
            }
            found.insert(name, Value::Object(skill));
        }
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn frontmatter_in_the_forms_skills_use() {
        let plain = front("---\nname: a\ndescription: does: things # note\nuser-invocable: false\n---\nbody");
        assert_eq!(plain, Front { name: Some("a".into()), description: Some("does: things".into()), only_user: false, only_agent: true });
        let folded = front("---\ndescription: >-\n  one\n  two\nmetadata:\n  name: inner\ndisable-model-invocation: true\n---\n");
        assert_eq!((folded.name, folded.description.as_deref(), folded.only_user), (None, Some("one two"), true));
        assert_eq!(front("---\ndescription: \"a \\\"b\\\" #c\"\n---").description.as_deref(), Some("a \"b\" #c"));
        assert_eq!(front("no frontmatter"), Front::default());
    }

    #[test]
    fn skills_of_the_user_the_project_and_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let (config, cwd, plugin) = (dir.path().join("home"), dir.path().join("work"), dir.path().join("cache/tools"));
        write(config.join("skills/deploy/SKILL.md"), "---\ndescription: Mine\n---");
        write(cwd.join(".claude/skills/deploy/SKILL.md"), "---\ndescription: Theirs\n---");
        write(cwd.join(".claude/skills/review/SKILL.md"), "");
        write(plugin.join("skills/lint/SKILL.md"), "");
        write(plugin.join(".claude-plugin/plugin.json"), r#"{ "name": "tools" }"#);
        let installed = json!({ "plugins": { "tools@shop": [{ "scope": "user", "installPath": plugin }], "off@shop": [{ "scope": "user", "installPath": plugin }] } });
        write(config.join("plugins/installed_plugins.json"), &installed.to_string());
        write(config.join("settings.json"), r#"{ "enabledPlugins": { "tools@shop": true }, "skillOverrides": { "review": "off" } }"#);
        let skills = discover(&config, Some(&cwd), &[]);
        let brief: Vec<(&str, &str, bool)> = skills.iter().map(|s| (s["name"].as_str().unwrap(), s["scope"].as_str().unwrap(), s["enabled"] == true)).filter(|(name, ..)| ["deploy", "review", "tools:lint"].contains(name)).collect();
        assert_eq!(brief, [("deploy", "user", true), ("review", "project", false), ("tools:lint", "user", true)]);
        assert_eq!(skills.iter().find(|s| s["name"] == "deploy").unwrap()["description"], "Mine");
    }
}
