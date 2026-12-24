//! `shell.openInEditor` and the list of installed editors the UI offers it. An editor is found on `PATH` or where its
//! installer puts it, and is started detached so it outlives the request.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::paths::expand_home;

/// How an editor is told which file, line and column to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchStyle {
    /// VS Code family: `--goto path:line[:col]`, folders in a new window.
    Goto,
    /// JetBrains IDEs: `[project] --line L [--column C0] path`, columns counted from 0.
    LineColumn,
    /// The position rides on the path itself: `path:line[:col]`.
    DirectPath,
}

pub struct Editor {
    pub id: &'static str,
    /// Commands looked up on `PATH`, first one preferred; empty for the file manager.
    pub commands: &'static [&'static str],
    /// Arguments placed before every launch's own.
    pub base_args: &'static [&'static str],
    pub launch_style: LaunchStyle,
    /// App bundle names (without `.app`) under `~/Applications` and `/Applications`.
    pub install_names: &'static [&'static str],
}

const fn editor(
    id: &'static str,
    commands: &'static [&'static str],
    launch_style: LaunchStyle,
    install_names: &'static [&'static str],
) -> Editor {
    Editor { id, commands, base_args: &[], launch_style, install_names }
}

use LaunchStyle::{DirectPath, Goto, LineColumn};

/// The editors on offer: the UI lists available editors in this order.
pub const EDITORS: &[Editor] = &[
    // File and workspace opens must target the IDE even when the Agents Window is active.
    Editor { base_args: &["--classic"], ..editor("cursor", &["cursor"], Goto, &["Cursor"]) },
    editor("trae", &["trae"], Goto, &["Trae"]),
    Editor { base_args: &["ide"], ..editor("kiro", &["kiro"], Goto, &["Kiro"]) },
    editor("vscode", &["code"], Goto, &["Visual Studio Code"]),
    editor("vscode-insiders",
        &["code-insiders"],
        Goto,
        &["Visual Studio Code - Insiders"],
    ),
    editor("vscodium", &["codium"], Goto, &["VSCodium"]),
    editor("zed", &["zed", "zeditor"], DirectPath, &["Zed", "Zed Preview", "Zed Nightly", "Zed Dev"]),
    // The IDE ships antigravity-ide; agy is the standalone CLI. `Antigravity.app` is the Hub.
    editor("antigravity", &["antigravity-ide", "agy-ide"], Goto, &["Antigravity IDE"]),
    editor("idea",
        &["idea"],
        LineColumn,
        &["IntelliJ IDEA", "IntelliJ IDEA CE", "IntelliJ IDEA Ultimate"],
    ),
    editor("aqua", &["aqua"], LineColumn, &["Aqua"]),
    editor("clion", &["clion"], LineColumn, &["CLion"]),
    editor("datagrip", &["datagrip"], LineColumn, &["DataGrip"]),
    editor("dataspell", &["dataspell"], LineColumn, &["DataSpell"]),
    editor("goland", &["goland"], LineColumn, &["GoLand"]),
    editor("phpstorm", &["phpstorm"], LineColumn, &["PhpStorm"]),
    editor("pycharm", &["pycharm"], LineColumn, &["PyCharm", "PyCharm CE"]),
    editor("rider", &["rider"], LineColumn, &["Rider", "JetBrains Rider"]),
    editor("rubymine", &["rubymine"], LineColumn, &["RubyMine"]),
    editor("rustrover", &["rustrover"], LineColumn, &["RustRover"]),
    editor("webstorm", &["webstorm"], LineColumn, &["WebStorm"]),
    editor("file-manager", &[], DirectPath, &[]),
    editor("devin", &["devin-desktop"], Goto, &["Devin"]),
];

const AVAILABLE_TTL: Duration = Duration::from_secs(60);
/// A slow first start after an update must not hide a working Cursor.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// What shows folders in the file manager and files in their default app.
const FILE_MANAGER_COMMAND: &str = if cfg!(target_os = "macos") {
    "open"
} else if cfg!(windows) {
    "explorer.exe"
} else {
    "xdg-open"
};

static AVAILABLE: Mutex<Option<(Instant, Vec<&'static str>)>> = Mutex::new(None);
static TARGET_WITH_POSITION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*?):([0-9]+)(?::([0-9]+))?$").unwrap());
static NUMERIC_SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":[0-9]+(:|$)").unwrap());

#[derive(Deserialize, Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Position {
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub column: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenInput {
    pub cwd: String,
    pub editor: String,
    /// Present: `cwd` is an exact path (`{}` opens it without a position). Absent: a trailing
    /// `:line[:col]` on `cwd` is read as a position.
    #[serde(default)]
    pub position: Option<Position>,
    /// Workspace the target belongs to; JetBrains IDEs open positioned files in this project.
    #[serde(default)]
    pub project_root: Option<String>,
    /// Only for the file manager: select the item in Finder instead of opening it.
    #[serde(default)]
    pub reveal: Option<bool>,
}

/// A path with a line and maybe a column, all as written.
#[derive(Debug, PartialEq, Eq)]
struct Positioned<'a> {
    path: &'a str,
    line: String,
    column: Option<String>,
}

/// Ids of the installed editors, in catalog order. Probes `--version` of some candidates, so
/// this blocks for up to a few seconds; the answer is reused for a minute.
pub fn available_editors() -> Vec<&'static str> {
    let mut cache = AVAILABLE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, ids)) = cache.as_ref()
        && at.elapsed() < AVAILABLE_TTL
    {
        return ids.clone();
    }
    let ids: Vec<&'static str> = EDITORS
        .iter()
        .filter(|editor| {
            if editor.commands.is_empty() {
                file_manager_available()
            } else {
                resolve_editor_command(editor).is_some()
            }
        })
        .map(|editor| editor.id)
        .collect();
    *cache = Some((Instant::now(), ids.clone()));
    ids
}

/// Opens `input.cwd` in the chosen editor. Editors are started detached and not waited for;
/// only a reveal waits, since it reports failure only through its exit status.
pub fn open_in_editor(input: &OpenInput) -> Result<(), Value> {
    let Some(editor) = EDITORS.iter().find(|editor| editor.id == input.editor) else {
        return Err(json!({"_tag": "ExternalLauncherUnknownEditorError", "editor": input.editor}));
    };
    let target = expand_home(&input.cwd).to_string_lossy().into_owned();
    let project_root = input
        .project_root
        .as_deref()
        .map(str::trim)
        .map(|root| expand_home(root).to_string_lossy().into_owned());

    if editor.commands.is_empty() {
        return open_in_file_manager(editor, &target, input.position, input.reveal == Some(true));
    }

    let mut position = input.position;
    if editor.id == "zed" {
        position = zed_position(&target, position, exists);
    }
    let Some((command, base_args)) = resolve_editor_command(editor) else {
        return Err(json!({
            "_tag": "ExternalLauncherCommandNotFoundError",
            "editor": editor.id,
            "command": editor.commands[0],
        }));
    };
    let is_directory = editor.launch_style == Goto && fs::metadata(&target).is_ok_and(|meta| meta.is_dir());
    let mut args: Vec<String> = base_args.iter().map(|arg| arg.to_string()).collect();
    args.extend(editor_args(editor.launch_style, &target, is_directory, project_root.as_deref(), position));
    spawn_detached(&text(&command), &args).map_err(|cause| spawn_error(editor, &text(&command), &args, &cause, &target))
}

/// Zed resolves existing paths before positions, so a spelling that could also name a file
/// (`a:3` given line 4, or an existing `a:4`) is opened literally, without the position.
fn zed_position(target: &str, position: Option<Position>, exists: impl Fn(&str) -> bool) -> Option<Position> {
    let Some(Position { line: Some(line), column }) = position else { return position };
    let literal = match column {
        Some(column) => format!("{target}:{line}:{column}"),
        None => format!("{target}:{line}"),
    };
    if NUMERIC_SEGMENT.is_match(target) || exists(&literal) { Some(Position::default()) } else { position }
}

/// The arguments after the editor's base arguments; pure so the rules can be tested.
fn editor_args(
    style: LaunchStyle,
    target: &str,
    is_directory: bool,
    project_root: Option<&str>,
    position: Option<Position>,
) -> Vec<String> {
    let parsed = match position {
        None => parse_target_position(target),
        Some(Position { line, column }) => line.map(|line| Positioned {
            path: target,
            line: line.to_string(),
            column: column.map(|column| column.to_string()),
        }),
    };
    let positioned = || match &parsed {
        None => target.to_owned(),
        Some(Positioned { path, line, column: None }) => format!("{path}:{line}"),
        Some(Positioned { path, line, column: Some(column) }) => format!("{path}:{line}:{column}"),
    };
    match style {
        DirectPath => vec![positioned()],
        Goto => {
            // An existing folder wins over a position: `build:2026` is a legal folder name.
            // Without a window flag, VS Code may replace the user's last active window.
            if is_directory {
                return vec!["--new-window".into(), target.into()];
            }
            // VS Code splits every numeric colon segment, including ones inside the file name.
            if position.is_some() && target.split(':').any(is_js_number) {
                return vec![target.into()];
            }
            match parsed {
                Some(_) => vec!["--goto".into(), positioned()],
                None => vec![target.into()],
            }
        }
        LineColumn => match parsed {
            None => vec![target.into()],
            Some(Positioned { path, line, column }) => {
                // Only positioned targets get the root: a folder would open as a second project.
                let mut args: Vec<String> = project_root.map(str::to_owned).into_iter().collect();
                args.extend(["--line".into(), line]);
                if let Some(column) = column {
                    // JetBrains IDEs count `--column` from 0; targets count columns from 1.
                    let zero_based = column.parse::<u64>().map_or(0, |c| c.saturating_sub(1));
                    args.extend(["--column".into(), zero_based.to_string()]);
                }
                args.push(path.into());
                args
            }
        },
    }
}

/// `path:line[:col]` split apart; `None` without a numeric suffix or with an empty path.
fn parse_target_position(target: &str) -> Option<Positioned<'_>> {
    let captures = TARGET_WITH_POSITION.captures(target)?;
    let path = captures.get(1)?.as_str();
    if path.is_empty() {
        return None;
    }
    Some(Positioned {
        path,
        line: captures[2].to_owned(),
        column: captures.get(3).map(|column| column.as_str().to_owned()),
    })
}

/// Whether JavaScript's `Number(segment)` is a number rather than `NaN`; empty text counts.
fn is_js_number(segment: &str) -> bool {
    let text = segment.trim();
    if text.is_empty() {
        return true;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        }
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "Infinity" {
        return true;
    }
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    let mantissa_ok = digits(whole) && digits(fraction) && !(whole.is_empty() && fraction.is_empty());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    mantissa_ok && exponent_ok
}

fn open_in_file_manager(
    editor: &Editor,
    target: &str,
    position: Option<Position>,
    reveal: bool,
) -> Result<(), Value> {
    if !file_manager_available() {
        return Err(json!({"_tag": "ExternalLauncherUnsupportedEditorError", "editor": editor.id}));
    }
    file_manager_launch(editor, target, position, reveal, exists)
        .and_then(|(item, reveal)| run_file_manager(editor, &item, reveal))
}

/// The item to open, and whether to show it in its folder instead. Without a position, `a.js:12` is a
/// diagnostic suffix unless that literal name exists.
fn file_manager_launch(
    editor: &Editor,
    target: &str,
    position: Option<Position>,
    reveal: bool,
    exists: impl Fn(&str) -> bool,
) -> Result<(String, bool), Value> {
    let item = match position.is_none().then(|| parse_target_position(target)).flatten() {
        Some(parsed) if !exists(target) => parsed.path,
        _ => target,
    };
    if !reveal {
        return Ok((item.into(), false));
    }
    if !exists(item) {
        return Err(json!({
            "_tag": "ExternalLauncherRevealTargetMissingError",
            "editor": editor.id,
            "target": target,
        }));
    }
    Ok((item.into(), true))
}

#[cfg(target_os = "macos")]
fn run_file_manager(editor: &Editor, item: &str, reveal: bool) -> Result<(), Value> {
    let mut args = vec![item.to_owned()];
    if !reveal {
        return spawn_detached(FILE_MANAGER_COMMAND, &args).map_err(|cause| spawn_error(editor, FILE_MANAGER_COMMAND, &args, &cause, item));
    }
    args.insert(0, "-R".into());
    let status = launch_command(FILE_MANAGER_COMMAND, &args).status().map_err(|error| error.to_string());
    let ended = status.and_then(|status| if status.success() { Ok(()) } else { Err(status.code().map_or_else(|| "a signal".to_owned(), |code| format!("status {code}"))) });
    ended.map_err(|cause| spawn_error(editor, FILE_MANAGER_COMMAND, &args, &format!("{FILE_MANAGER_COMMAND} exited with {cause}"), item))
}

/// File managers take a request to select a file over D-Bus. Without one that does, its folder
/// is opened.
#[cfg(all(unix, not(target_os = "macos")))]
fn run_file_manager(editor: &Editor, item: &str, reveal: bool) -> Result<(), Value> {
    let mut args = vec![item.to_owned()];
    if reveal {
        let address = url::Url::from_file_path(item).map(String::from).unwrap_or_default();
        let ask = ["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"];
        // A comma parts the entries of an array.
        let ask: Vec<String> = ask.into_iter().map(str::to_owned).chain([format!("array:string:{}", address.replace(',', "%2C")), "string:".to_owned()]).collect();
        if launch_command("dbus-send", &ask).status().is_ok_and(|status| status.success()) {
            return Ok(());
        }
        args = vec![text(Path::new(item).parent().unwrap_or(Path::new("/")))];
    }
    spawn_detached(FILE_MANAGER_COMMAND, &args).map_err(|cause| spawn_error(editor, FILE_MANAGER_COMMAND, &args, &cause, item))
}

/// Explorer reads its command line by rules of its own, and ends with 1 even when all went well.
#[cfg(windows)]
fn run_file_manager(editor: &Editor, item: &str, reveal: bool) -> Result<(), Value> {
    use std::os::windows::process::CommandExt;
    let item = crate::paths::native(item);
    let line = if reveal { format!("/select,\"{item}\"") } else { format!("\"{item}\"") };
    let started = launch_command(FILE_MANAGER_COMMAND, &[]).raw_arg(&line).spawn();
    started.map(drop).map_err(|error| spawn_error(editor, FILE_MANAGER_COMMAND, &[line], &error.to_string(), &item))
}

fn spawn_error(editor: &Editor, command: &str, args: &[String], cause: &str, target: &str) -> Value {
    json!({
        "_tag": "ExternalLauncherEditorSpawnError",
        "command": command,
        "args": args,
        "cause": cause,
        "editor": editor.id,
        "target": target,
    })
}

/// No stdio, its own process group, and no inherited `ELECTRON_RUN_AS_NODE`, which would make
/// an Electron editor run as plain Node and exit.
fn launch_command(command: &str, args: &[String]) -> Command {
    let mut process = crate::process::command(command);
    process
        .args(args)
        .env_remove("ELECTRON_RUN_AS_NODE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut process, 0);
    process
}

/// Starts the process and reaps it in the background so it never lingers as a zombie.
fn spawn_detached(command: &str, args: &[String]) -> Result<(), String> {
    let mut child = launch_command(command, args).spawn().map_err(|error| error.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn file_manager_available() -> bool {
    cfg!(windows) || !path_matches(FILE_MANAGER_COMMAND).is_empty()
}

/// The command to launch an editor with and its base arguments, or `None` when not installed.
fn resolve_editor_command(editor: &Editor) -> Option<(PathBuf, &'static [&'static str])> {
    if editor.commands.is_empty() {
        return None;
    }
    let command = editor.commands[0];
    // Prefer Zed's bundle because OpenZFS also installs a `zed` executable.
    let prefer_bundle = editor.id == "zed";
    // The Cursor Agent CLI installs a `cursor` script that fails without an IDE behind it.
    let probe_cursor = editor.id == "cursor";
    if !prefer_bundle && !probe_cursor {
        for &name in editor.commands {
            let Some(found) = path_matches(name).into_iter().next() else { continue };
            if editor.id == "kiro" {
                // Only Kiro's router needs `ide`; its IDE launcher takes paths directly.
                let base_args = if is_ide_launcher(&found) { &[][..] } else { editor.base_args };
                return Some((found, base_args));
            }
            return Some((found, editor.base_args));
        }
    }

    let jetbrains = editor.launch_style == LineColumn;
    let mut candidates: Vec<PathBuf> = if probe_cursor {
        editor.commands.iter().map(PathBuf::from).collect()
    } else {
        Vec::new()
    };
    let home = crate::paths::home();
    if cfg!(windows) {
        candidates.extend(windows_programs(editor, command, jetbrains));
    }
    let roots = [home.join("Applications"), PathBuf::from("/Applications")];
    for root in roots.iter().filter(|_| cfg!(target_os = "macos")) {
        for bundle in bundle_names(root, editor.install_names) {
            let contents = root.join(bundle).join("Contents");
            if jetbrains || editor.id == "zed" {
                candidates.push(contents.join("MacOS").join(if editor.id == "zed" { "cli" } else { command }));
            } else {
                candidates.push(contents.join("Resources/app/bin").join(command));
                candidates.push(contents.join("Resources/app/bin/code"));
            }
        }
    }
    if editor.id == "zed" {
        // Channel before folder: a user-folder Preview must not shadow a system-wide stable Zed.
        let channel = |cli: &PathBuf| {
            let bundle = cli.ancestors().nth(3).and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
            bundle.and_then(|bundle| editor.install_names.iter().position(|name| is_bundle_of(&bundle, name)))
        };
        candidates.sort_by_key(|cli| channel(cli).map_or(-1, |index| index as i64));
    }
    let shared = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map_or_else(|| home.join("AppData/Local"), PathBuf::from)
    } else {
        home.join(".local/share")
    };
    let toolbox = jetbrains.then(|| shared.join("JetBrains/Toolbox/scripts"));
    if let Some(dir) = &toolbox {
        candidates.push(dir.join(command));
    }
    if prefer_bundle {
        candidates.extend(editor.commands.iter().map(PathBuf::from));
    }
    if let Some(dir) = &toolbox {
        // Toolbox names a script `idea1`, `idea2`, ... while `idea` is taken, and keeps that name
        // after the other install is removed; these come after every canonical candidate.
        candidates.extend(numbered_scripts(dir, command).into_iter().map(|name| dir.join(name)));
    }

    let probe_zed = editor.id == "zed";
    let mut rejected: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        let bare = candidate.as_os_str() == command;
        let matches = if (probe_zed || probe_cursor) && bare {
            path_matches(command)
        } else {
            resolve_command_path(&candidate).into_iter().collect()
        };
        let probed = probe_cursor || (probe_zed && candidate.file_name().is_some_and(|name| name == "zed"));
        for resolved in matches {
            if rejected.contains(&resolved) {
                continue;
            }
            if probed && !is_editor_command(&resolved, probe_zed) {
                rejected.push(resolved);
                continue;
            }
            // On macOS only a Kiro router reached through PATH keeps `ide`.
            let base_args = if editor.id == "kiro" { &[][..] } else { editor.base_args };
            return Some((resolved, base_args));
        }
    }
    None
}

/// Where the installers for Windows put the editor's program.
fn windows_programs(editor: &Editor, command: &str, jetbrains: bool) -> Vec<PathBuf> {
    let own = std::env::var_os("LOCALAPPDATA").map(|folder| PathBuf::from(folder).join("Programs"));
    let roots: Vec<PathBuf> = own.into_iter().chain(std::env::var_os("ProgramFiles").map(PathBuf::from)).collect();
    let mut found = Vec::new();
    for name in editor.install_names {
        // Installed under Microsoft's name, and without the dash.
        let folder = name.replace("Visual Studio Code", "Microsoft VS Code").replace(" - ", " ");
        for root in &roots {
            if !jetbrains {
                let folder = root.join(&folder);
                found.extend([folder.join("bin").join(command), folder.join("resources/app/bin").join(command)]);
                continue;
            }
            for root in [root.clone(), root.join("JetBrains")] {
                let versions = fs::read_dir(&root).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
                let mut versions: Vec<String> = versions.filter(|entry| entry == name || is_versioned(entry, name)).collect();
                versions.sort_by(|a, b| crate::paths::natural_cmp(b, a));
                found.extend(versions.iter().map(|folder| root.join(folder).join("bin").join(format!("{command}64.exe"))));
            }
        }
    }
    found
}

/// `<name>.app` for each name, then versioned `<name> 2024.3.app` bundles found in `root`.
fn bundle_names(root: &Path, names: &[&str]) -> Vec<String> {
    let mut bundles: Vec<String> = names.iter().map(|name| format!("{name}.app")).collect();
    let mut entries: Vec<String> = fs::read_dir(root)
        .map(|dir| dir.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    entries.sort();
    for entry in entries {
        if !bundles.contains(&entry) && names.iter().any(|name| is_versioned_bundle(&entry, name)) {
            bundles.push(entry);
        }
    }
    bundles
}

fn is_bundle_of(entry: &str, name: &str) -> bool {
    entry.strip_suffix(".app") == Some(name) || is_versioned_bundle(entry, name)
}

/// JetBrains Toolbox appends versions to bundle names. A bare prefix match is not enough: it
/// would take `Visual Studio Code - Insiders.app` for stable VS Code.
fn is_versioned_bundle(entry: &str, name: &str) -> bool {
    entry.strip_suffix(".app").is_some_and(|entry| is_versioned(entry, name))
}

fn is_versioned(entry: &str, name: &str) -> bool {
    let Some(version) = entry.strip_prefix(name).and_then(|rest| rest.strip_prefix(' ')) else { return false };
    version.starts_with(|c: char| c.is_ascii_digit()) && version.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// `<command><digits>` entries in `dir`, shortest first.
fn numbered_scripts(dir: &Path, command: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|dir| dir.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        names = names.iter().filter_map(|name| name.strip_suffix(".cmd")).map(str::to_owned).collect();
    }
    names.retain(|name| {
        name.strip_prefix(command)
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
    });
    names.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    names
}

/// The IDE launcher's `bin` sits beside or in `resources/app`.
fn is_ide_launcher(command: &Path) -> bool {
    let real = dunce::canonicalize(command).unwrap_or_else(|_| command.to_path_buf());
    let Some(install) = real.parent().and_then(Path::parent) else { return false };
    let mut tail = install.components().rev().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    if tail.next().as_deref() == Some("app") && tail.next().as_deref() == Some("resources") {
        return true;
    }
    install.join("resources").join("app").exists()
}

/// OpenZFS's event daemon is also named zed, and the Cursor Agent CLI's `cursor` script fails
/// without an IDE; both reject `--version`. Zed must also print `Zed` first. A probe still
/// running after the timeout is accepted for Cursor (a slow first start) but not for Zed.
fn is_editor_command(command: &Path, is_zed: bool) -> bool {
    let mut probe = crate::process::command(command);
    probe
        .arg("--version")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(if is_zed { Stdio::piped() } else { Stdio::null() });
    let Ok(mut child) = probe.spawn() else { return false };
    let prefix = child.stdout.take().map(|mut stdout| {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut head = Vec::new();
            let mut buffer = [0u8; 4096];
            while let Ok(read) = stdout.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                if head.len() < 3 {
                    head.extend_from_slice(&buffer[..read.min(3 - head.len())]);
                }
            }
            let _ = send.send(head);
        });
        receive
    });
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                std::thread::spawn(move || child.wait());
                return !is_zed;
            }
            Err(_) => return false,
        }
    };
    if !status.success() {
        return false;
    }
    !is_zed
        || prefix.is_some_and(|receive| {
            receive.recv_timeout(Duration::from_secs(1)).is_ok_and(|head| head == b"Zed")
        })
}

/// A command with a `/` is checked as written; a bare one is searched on `PATH`.
fn resolve_command_path(candidate: &Path) -> Option<PathBuf> {
    if candidate.components().count() > 1 || candidate.is_absolute() {
        return crate::agent::program_file(candidate);
    }
    path_matches(&candidate.to_string_lossy()).into_iter().next()
}

/// Every executable named `name` in `PATH` order, without repeats.
fn path_matches(name: &str) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else { return Vec::new() };
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
        if let Some(program) = crate::agent::program_file(&dir.join(name)).filter(|program| !found.contains(program)) {
            found.push(program);
        }
    }
    found
}

/// Whether something is at `path`; an error other than "not found" counts as yes, so a path
/// that cannot be checked is treated as taken rather than free.
fn exists(path: &str) -> bool {
    match fs::metadata(path) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: Option<u32>, column: Option<u32>) -> Option<Position> {
        Some(Position { line, column })
    }

    fn args(style: LaunchStyle, target: &str, dir: bool, root: Option<&str>, position: Option<Position>) -> Vec<String> {
        editor_args(style, target, dir, root, position)
    }

    #[test]
    fn catalog_matches_zerux_order() {
        let ids: Vec<_> = EDITORS.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 22);
        assert_eq!(ids.first(), Some(&"cursor"));
        assert_eq!(&ids[19..], ["webstorm", "file-manager", "devin"]);
    }

    #[test]
    fn goto_style() {
        assert_eq!(args(Goto, "/p/src", true, None, at(Some(3), None)), ["--new-window", "/p/src"]);
        assert_eq!(args(Goto, "/p/a.ts", false, None, None), ["/p/a.ts"]);
        assert_eq!(args(Goto, "/p/a.ts:12:4", false, None, None), ["--goto", "/p/a.ts:12:4"]);
        assert_eq!(args(Goto, "/p/a.ts", false, None, at(Some(7), Some(2))), ["--goto", "/p/a.ts:7:2"]);
        assert_eq!(args(Goto, "/p/a.ts", false, None, at(Some(7), None)), ["--goto", "/p/a.ts:7"]);
        assert_eq!(args(Goto, "/p/a.ts", false, None, at(None, None)), ["/p/a.ts"]);
        // A numeric segment in an exact path would be split by VS Code: open it plainly.
        assert_eq!(args(Goto, "/p/notes:2026", false, None, at(Some(7), None)), ["/p/notes:2026"]);
        assert_eq!(args(Goto, "/p/v:2/a.ts", false, None, at(Some(7), None)), ["--goto", "/p/v:2/a.ts:7"]);
    }

    #[test]
    fn line_column_style() {
        assert_eq!(args(LineColumn, "/p/a.kt", false, Some("/p"), None), ["/p/a.kt"]);
        assert_eq!(
            args(LineColumn, "/p/a.kt", false, Some("/p"), at(Some(5), Some(1))),
            ["/p", "--line", "5", "--column", "0", "/p/a.kt"]
        );
        assert_eq!(
            args(LineColumn, "/p/a.kt:9:10", false, None, None),
            ["--line", "9", "--column", "9", "/p/a.kt"]
        );
        assert_eq!(args(LineColumn, "/p/a.kt:9", false, None, None), ["--line", "9", "/p/a.kt"]);
    }

    #[test]
    fn direct_path_style() {
        assert_eq!(args(DirectPath, "/p/a.rs", false, None, None), ["/p/a.rs"]);
        assert_eq!(args(DirectPath, "/p/a.rs:3:1", false, None, None), ["/p/a.rs:3:1"]);
        assert_eq!(args(DirectPath, "/p/a.rs", false, None, at(Some(3), Some(8))), ["/p/a.rs:3:8"]);
        assert_eq!(args(DirectPath, "/p/a.rs:3", false, None, at(None, None)), ["/p/a.rs:3"]);
    }

    #[test]
    fn zed_drops_ambiguous_positions() {
        let none = |_: &str| false;
        assert_eq!(zed_position("/p/a.rs", at(Some(3), None), none), at(Some(3), None));
        assert_eq!(zed_position("/p/a.rs:2", at(Some(3), None), none), at(None, None));
        assert_eq!(zed_position("/p/a.rs", at(Some(3), Some(4)), |p: &str| p == "/p/a.rs:3:4"), at(None, None));
        assert_eq!(zed_position("/p/a.rs", None, none), None);
        assert_eq!(zed_position("/p/a.rs:2", at(None, None), none), at(None, None));
    }

    #[test]
    fn parses_trailing_position() {
        let parsed = parse_target_position("/p/a.ts:12:4").unwrap();
        assert_eq!((parsed.path, parsed.line.as_str(), parsed.column.as_deref()), ("/p/a.ts", "12", Some("4")));
        let parsed = parse_target_position("/p/a:b.ts:12").unwrap();
        assert_eq!((parsed.path, parsed.line.as_str(), parsed.column), ("/p/a:b.ts", "12", None));
        assert_eq!(parse_target_position(":12"), None);
        assert_eq!(parse_target_position("/p/a.ts"), None);
        assert_eq!(parse_target_position("/p/a.ts:x"), None);
    }

    #[test]
    fn versioned_bundles() {
        assert!(is_versioned_bundle("PyCharm 2024.3.app", "PyCharm"));
        assert!(is_versioned_bundle("Rider 2025.app", "Rider"));
        assert!(!is_versioned_bundle("PyCharm.app", "PyCharm"));
        assert!(!is_versioned_bundle("PyCharm CE.app", "PyCharm"));
        assert!(!is_versioned_bundle("Visual Studio Code - Insiders.app", "Visual Studio Code"));
        assert!(!is_versioned_bundle("PyCharm .2024.app", "PyCharm"));
        assert!(!is_versioned_bundle("PyCharm 2024.3", "PyCharm"));
    }

    #[test]
    fn js_number_segments() {
        for numeric in ["", " ", "12", "1.5", ".5", "1e3", "0x1f", "-Infinity"] {
            assert!(is_js_number(numeric), "{numeric}");
        }
        for text in ["/p/a.ts", "a1", "1e", "0x", "."] {
            assert!(!is_js_number(text), "{text}");
        }
    }

    #[test]
    fn reveal_of_missing_path_is_reported() {
        let manager = EDITORS.iter().find(|e| e.id == "file-manager").unwrap();
        let error = file_manager_launch(manager, "/nope/a.ts:3", None, true, |_| false).unwrap_err();
        assert_eq!(
            error,
            json!({
                "_tag": "ExternalLauncherRevealTargetMissingError",
                "editor": "file-manager",
                "target": "/nope/a.ts:3",
            })
        );
        let exists = |p: &str| p == "/p/a.ts";
        assert_eq!(
            file_manager_launch(manager, "/p/a.ts:3", None, true, exists).unwrap(),
            ("/p/a.ts".to_owned(), true)
        );
        assert_eq!(file_manager_launch(manager, "/p/a.ts:3", None, false, exists).unwrap(), ("/p/a.ts".to_owned(), false));
    }

    #[test]
    fn unknown_editor_is_reported() {
        let input = OpenInput { cwd: "/p".into(), editor: "notepad".into(), position: None, project_root: None, reveal: None };
        assert_eq!(
            open_in_editor(&input).unwrap_err(),
            json!({"_tag": "ExternalLauncherUnknownEditorError", "editor": "notepad"})
        );
    }
}
