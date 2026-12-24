//! Project folders Zerux makes itself: the "No project" project,
//! whose threads each get a folder of their own below `<data>/scratch`, and new projects started
//! from a name, as Git repositories below `<data>/projects`.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use icu_normalizer::DecomposingNormalizerBorrowed;
use regex::Regex;
use serde_json::{Value, json};

use crate::State;
use crate::paths;
use crate::projects::Mutation;
use crate::threads::{new_id, now};
use crate::vcs::git;

const MAX_NAMED_FOLDERS: usize = 100;
const COMMIT: Option<Duration> = Some(Duration::from_secs(30));
const ICON_BACKGROUNDS: [&str; 15] = [
    "#dc2626", "#ea580c", "#d97706", "#16a34a", "#059669", "#0d9488", "#0891b2", "#0284c7", "#2563eb", "#4f46e5", "#7c3aed", "#9333ea", "#c026d3", "#db2777", "#e11d48",
];

/// Accented Latin letters as ASCII ("tìm" → "tim"); other scripts pass through.
fn fold_latin(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        // Letters that do not come apart into a base letter and a mark.
        plain.push_str(match c {
            'Ŀ' | 'Ł' => "L",
            'ŀ' | 'ł' => "l",
            'ŉ' | 'ŋ' => "n",
            'Ŋ' => "N",
            'Đ' | 'Ð' => "D",
            'đ' | 'ð' => "d",
            'ß' => "ss",
            'ẞ' => "SS",
            'Ø' => "O",
            'ø' => "o",
            'Æ' => "AE",
            'æ' => "ae",
            'Œ' => "OE",
            'œ' => "oe",
            'Þ' => "TH",
            'þ' => "th",
            'Ħ' => "H",
            'ħ' => "h",
            'ı' => "i",
            'ĸ' => "q",
            'Ŧ' => "T",
            'ŧ' => "t",
            _ => {
                plain.push(c);
                continue;
            }
        });
    }
    DecomposingNormalizerBorrowed::new_nfkd().normalize(&plain).chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).collect()
}

/// `text` as lowercase words of ASCII letters and digits joined by `-`, at most `max` long.
fn slug(text: &str, words: usize, max: usize) -> String {
    let folded = fold_latin(text).to_lowercase();
    let joined = folded.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).take(words).collect::<Vec<_>>().join("-");
    joined[..joined.len().min(max)].trim_end_matches('-').to_owned()
}

fn folder_name(name: &str) -> String {
    static RESERVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(con|prn|aux|nul|com[1-9]|lpt[1-9])$").expect("a valid pattern"));
    let slug = slug(name, usize::MAX, 64);
    match slug.as_str() {
        "" => "project".to_owned(),
        reserved if RESERVED.is_match(reserved) => format!("{slug}-project"),
        _ => slug,
    }
}

/// Makes the first folder of `names` that does not exist; making it is what claims it.
fn claim(names: impl Iterator<Item = PathBuf>) -> std::io::Result<Option<PathBuf>> {
    for folder in names {
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(Some(folder)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

pub fn dispatch_error(message: impl Into<String>, cause: Option<Value>) -> Value {
    let mut error = json!({ "_tag": "OrchestrationDispatchCommandError", "message": message.into() });
    if let Some(cause) = cause {
        error["cause"] = cause;
    }
    error
}

fn scratch_root(state: &State) -> PathBuf {
    paths::resolve(&state.options.cwd, &state.options.data_dir).join("scratch")
}

/// Whether the project is the one for threads without a project.
pub fn is_scratch(state: &State, project_id: &str) -> bool {
    let root = paths::text(&scratch_root(state));
    state.projects.store.project(project_id).ok().flatten().is_some_and(|project| project.workspace_root == root)
}

/// Whether the folder was made for a thread without a project.
pub fn is_thread_folder(state: &State, folder: &Path) -> bool {
    folder.parent() == Some(scratch_root(state).as_path())
}

/// Creates a project, or finds the one that already has the folder. The bool says it was created.
pub async fn bootstrap(state: &State, command_id: String, title: &str, folder: &str, scripts: Option<Vec<Value>>) -> Result<(String, bool), Value> {
    let project_id = new_id();
    let create = Mutation::Create {
        command_id,
        project_id: project_id.clone(),
        title: title.to_owned(),
        workspace_root: folder.to_owned(),
        create_workspace_root_if_missing: false,
        default_model_selection: Value::Null,
        scripts,
        tracked_folders: None,
    };
    match state.projects.mutate(create, &state.options.cwd).await {
        Ok(_) => Ok((project_id, true)),
        Err(error) => match error["cause"]["conflictingProjectId"].as_str() {
            Some(owner) => Ok((owner.to_owned(), false)),
            None => Err(error),
        },
    }
}

/// `projects.ensureScratch`: the "No project" project, made on first use.
pub async fn ensure_scratch(state: &State) -> Result<String, Value> {
    let root = scratch_root(state);
    let folder = paths::text(&root);
    if let Ok(Some(project)) = state.projects.store.active_by_root(&folder)
        && root.is_dir()
    {
        return Ok(project.project_id);
    }
    // Inside a checkout these folders would show its changes and be part of its commits.
    if let Some(repository) = git::read(&state.options.data_dir, &["rev-parse", "--show-toplevel"]).await {
        let detail = format!("Zerux keeps its data inside the Git repository {}, so threads without a project are not available.", repository.trim());
        return Err(dispatch_error(detail, None));
    }
    std::fs::create_dir_all(&root).map_err(|error| dispatch_error("Failed to create the folder for threads without a project.", Some(json!(error.to_string()))))?;
    let failed = |cause: Value| dispatch_error("Failed to create the project for threads without a project.", Some(cause));
    let (project_id, created) = bootstrap(state, format!("scratch-project:{}", new_id()), "No project", &folder, None).await.map_err(failed)?;
    if created {
        // Set once, so the user's own icon is never overwritten.
        let icon = json!({
            "type": "project.update", "commandId": format!("scratch-project-icon:{project_id}"), "projectId": project_id,
            "projectIcon": { "kind": "lucide", "name": "message-square-dashed", "color": "gray" },
        });
        let icon = serde_json::from_value(icon).map_err(|error| failed(json!(error.to_string())))?;
        state.projects.mutate(icon, &state.options.cwd).await.map_err(failed)?;
    }
    Ok(project_id)
}

/// A folder for a thread of the "No project" project, named by day and words; None for threads
/// of other projects.
pub fn folder_for_thread(state: &State, project_id: &str, thread_id: &str, text: &str) -> Result<Option<String>, String> {
    if !is_scratch(state, project_id) {
        return Ok(None);
    }
    let root = scratch_root(state);
    let id: String = thread_id.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    let words = slug(text, 5, 48);
    let day = &now()[..10];
    let name = |id: &str| root.join([day, &words, id].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-"));
    let names = [name(&id[id.len().saturating_sub(8)..]), name(&id)].into_iter().chain(std::iter::repeat_with(|| name(&format!("{id}-{}", &new_id()[..8]))));
    let claimed = std::fs::create_dir_all(&root).and_then(|()| claim(names));
    claimed.map(|folder| folder.map(|folder| paths::text(&folder))).map_err(|error| format!("Failed to create the thread's folder: {error}"))
}

fn icon(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric()).filter_map(|word| word.chars().next()).take(2).collect::<String>().to_uppercase();
    let initials = if words.is_empty() { name.trim().chars().next().map_or_else(|| "?".to_owned(), String::from) } else { words };
    let hash = name.chars().fold(0u32, |hash, c| hash.wrapping_mul(31).wrapping_add(c as u32));
    let background = ICON_BACKGROUNDS[hash as usize % ICON_BACKGROUNDS.len()];
    let size = if initials.chars().count() > 1 { 26 } else { 32 };
    let text = initials.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <rect width="64" height="64" rx="14" fill="{background}"/>
  <text x="32" y="32" dy="0.35em" text-anchor="middle" font-family="ui-sans-serif, system-ui, -apple-system, sans-serif" font-size="{size}" font-weight="600" fill="#ffffff">{text}</text>
</svg>
"##
    )
}

/// Fills the folder with a repository holding a README and an icon. Returns why the first
/// commit could not be made, which leaves the project usable.
async fn scaffold(folder: &Path, name: &str) -> Result<Option<String>, String> {
    let default = git::read(folder, &["config", "--get", "init.defaultBranch"]).await;
    let branch = default.as_deref().map(str::trim).filter(|branch| !branch.is_empty()).unwrap_or("main");
    let run = async |args: &[&str]| match git::run(folder, args, git::READ).await {
        Ok(output) if output.ok() => Ok(()),
        Ok(output) => Err(git::detail(&output, "Git could not set up the project.")),
        Err(error) => Err(error),
    };
    run(&["init", &format!("--initial-branch={branch}")]).await?;
    let readme = format!("<img src=\"assets/icon.svg\" width=\"64\" height=\"64\" alt=\"\">\n\n# {name}\n\nCreated in Zerux.\n");
    let written = std::fs::write(folder.join("README.md"), readme)
        .and_then(|()| std::fs::create_dir(folder.join("assets")))
        .and_then(|()| std::fs::write(folder.join("assets/icon.svg"), icon(name)));
    written.map_err(|error| error.to_string())?;
    // By name and forced, so the user's global ignore rules cannot drop them.
    run(&["-c", "core.safecrlf=false", "add", "--force", "--", "README.md", "assets/icon.svg"]).await?;
    Ok(match git::run(folder, &["commit", "--message", "Initial commit"], COMMIT).await {
        Ok(output) if output.ok() => None,
        Ok(output) => Some(commit_failure(&output.stderr)),
        Err(error) => Some(error),
    })
}

fn commit_failure(stderr: &str) -> String {
    let lower = stderr.to_lowercase();
    if ["identity unknown", "tell me who you are", "no name was given", "no email was given"].iter().any(|text| lower.contains(text)) {
        return "Git has no name or email on this machine. Set user.name and user.email, then commit.".to_owned();
    }
    stderr.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or("Git could not make the first commit.").to_owned()
}

/// `projects.createNew`: a new repository named by the user, as a project.
pub async fn create_named(state: &State, name: &str, scripts: Option<Vec<Value>>) -> Result<Value, Value> {
    let failed = |detail: String| dispatch_error("Failed to create the project folder.", Some(json!(detail)));
    let root = paths::resolve(&state.options.cwd, &state.options.data_dir).join("projects");
    let slug = folder_name(name);
    let names = (1..=MAX_NAMED_FOLDERS).map(|n| root.join(if n == 1 { slug.clone() } else { format!("{slug}-{n}") }));
    let folder = std::fs::create_dir_all(&root).and_then(|()| claim(names)).map_err(|error| failed(error.to_string()))?;
    let folder = folder.ok_or_else(|| failed(format!("Every folder name for \"{slug}\" is taken.")))?;
    let discard = || {
        if let Err(error) = std::fs::remove_dir_all(&folder) {
            eprintln!("[projects] {}: {error}", folder.display());
        }
    };
    let commit_error = scaffold(&folder, name).await.map_err(|error| {
        discard();
        failed(error)
    })?;
    let text = paths::text(&folder);
    let (project_id, _) = bootstrap(state, format!("named-project:{}", new_id()), name, &text, scripts).await.map_err(|error| {
        discard();
        dispatch_error("Failed to create the project.", Some(error))
    })?;
    let mut created = json!({ "projectId": project_id, "workspaceRoot": text });
    if let Some(error) = commit_error {
        created["commitError"] = json!(error);
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_folders() {
        assert_eq!(folder_name("Đồ án Tốt nghiệp!"), "do-an-tot-nghiep");
        assert_eq!(folder_name("Straße & Łódź"), "strasse-lodz");
        assert_eq!(folder_name("日本"), "project");
        assert_eq!(folder_name("NUL"), "nul-project");
        assert_eq!(slug("one two three four five six", 5, 48), "one-two-three-four-five");
        assert_eq!(slug("abc def", 5, 4), "abc");
    }

    #[test]
    fn icons_show_initials() {
        assert!(icon("my app").contains(">MA</text>"));
        assert!(icon("<").contains(">&lt;</text>") && icon("<").contains("font-size=\"32\""));
    }
}
