//! The `projects.*` file methods of the file tree and the editor: list a folder, read and write
//! a file, list git-ignored files. Paths in and out are relative to the project folder and use
//! `/`.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::paths::{self, expand_home, resolve};
use crate::process::command;

/// Larger files open read-only and cut, as a notice in the editor.
const READ_MAX_BYTES: u64 = 1024 * 1024;
/// The whole-project listing stops here and says so.
const LIST_MAX_ENTRIES: usize = 25_000;
const IGNORED_FILES_LIMIT: usize = 200;
/// A folder with more children than this is asked about once before its children are.
const IGNORE_CHECK_CHUNK: usize = 1_000;
const BOM: &str = "\u{feff}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListInput {
    pub cwd: String,
    #[serde(default)]
    pub directory_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadInput {
    pub cwd: String,
    pub relative_path: String,
    #[serde(default)]
    pub allow_missing: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteInput {
    pub cwd: String,
    pub relative_path: String,
    pub contents: String,
    /// The `revision` of each text this write may replace; any when absent.
    pub if_revisions: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredInput {
    pub cwd: String,
    #[serde(default)]
    pub query: Option<String>,
}

/// Why a project folder could not be listed or searched.
pub struct EntriesFailure {
    pub failure: &'static str,
    pub normalized: Option<PathBuf>,
    pub detail: Option<String>,
}

impl EntriesFailure {
    /// The error `tag` with the fields of `base`, this failure and `message`.
    pub fn error(self, tag: &str, mut base: Value, message: String) -> Value {
        base["_tag"] = json!(tag);
        base["failure"] = json!(self.failure);
        if let Some(normalized) = self.normalized {
            base["normalizedCwd"] = json!(paths::text(&normalized));
        }
        if let Some(detail) = self.detail {
            base["detail"] = json!(detail);
        }
        base["message"] = json!(message);
        base
    }
}

/// The project folder `cwd` names: trimmed, `~` expanded, absolute, and an existing folder.
pub fn normalize_root(cwd: &str, server_cwd: &Path) -> Result<PathBuf, EntriesFailure> {
    let path = resolve(server_cwd, &expand_home(cwd.trim()));
    let fail = |failure, detail| Err(EntriesFailure { failure, normalized: Some(path.clone()), detail });
    match fs::metadata(&path) {
        Ok(meta) if meta.is_dir() => Ok(path),
        Ok(_) => fail("workspace_root_not_directory", None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fail("workspace_root_not_found", None),
        Err(e) => fail("workspace_root_stat_failed", Some(e.to_string())),
    }
}

/// `relative` inside `root`, lexically (`..` collapsed, links not followed), with its `/` form.
/// None for absolute paths, the root itself and anything above it.
fn within_root(root: &Path, relative: &str) -> Option<(PathBuf, String)> {
    if Path::new(relative).is_absolute() {
        return None;
    }
    let absolute = resolve(root, Path::new(relative));
    let inside = absolute.strip_prefix(root).ok()?;
    let text: Vec<_> = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    if text.is_empty() {
        return None;
    }
    let text = text.join("/");
    Some((absolute, text))
}

fn has_git_segment(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
}

fn entry(path: String, directory: bool) -> Value {
    json!({ "path": path, "kind": if directory { "directory" } else { "file" } })
}

/// `projects.listEntries`: one folder's children with git-ignored ones flagged, or, without
/// `directoryPath`, every file and folder of the project that git does not ignore.
pub fn list_entries(input: &ListInput, server_cwd: &Path) -> Result<Value, Value> {
    let fail = |failure: EntriesFailure| {
        failure.error("ProjectListEntriesError", json!({ "cwd": input.cwd }), format!("Failed to list workspace entries in '{}'.", input.cwd))
    };
    let root = normalize_root(&input.cwd, server_cwd).map_err(fail)?;
    let Some(directory) = &input.directory_path else {
        let all = walk(&root);
        let truncated = all.len() > LIST_MAX_ENTRIES;
        let entries: Vec<Value> = all.into_iter().take(LIST_MAX_ENTRIES).map(|(path, directory)| entry(path, directory)).collect();
        return Ok(json!({ "entries": entries, "truncated": truncated }));
    };
    let mut entries = list_directory(&root, directory).map_err(|detail| {
        fail(EntriesFailure { failure: "directory_list_failed", normalized: Some(root.clone()), detail: Some(detail) })
    })?;
    mark_ignored(&root, directory, &mut entries);
    Ok(json!({ "entries": entries, "truncated": false }))
}

/// Walks the project as git sees it, on all cores: ignored files and `.git` left out, hidden
/// files kept, links not followed.
pub fn walker(root: &Path) -> ignore::WalkParallel {
    ignore::WalkBuilder::new(root).hidden(false).filter_entry(|item| item.file_name() != ".git").build_parallel()
}

/// Every file and folder of the project git does not ignore, as `(relative path, is folder)`
/// in path order.
pub fn walk(root: &Path) -> Vec<(String, bool)> {
    let all = std::sync::Mutex::new(Vec::new());
    // Each walker thread fills its own list and hands it over when done.
    struct Batch<'a> {
        items: Vec<(String, bool)>,
        all: &'a std::sync::Mutex<Vec<(String, bool)>>,
    }
    impl Drop for Batch<'_> {
        fn drop(&mut self) {
            self.all.lock().unwrap().append(&mut self.items);
        }
    }
    walker(root).run(|| {
        let mut batch = Batch { items: Vec::new(), all: &all };
        Box::new(move |item| {
            if let Some(found) = item.ok().and_then(|item| walked(root, &item)) {
                batch.items.push(found);
            }
            ignore::WalkState::Continue
        })
    });
    let mut all = all.into_inner().unwrap();
    all.sort_unstable();
    all
}

/// A walked entry as `(relative path, is folder)`; None for the root and for what is neither.
pub fn walked(root: &Path, item: &ignore::DirEntry) -> Option<(String, bool)> {
    let kind = item.file_type()?;
    if item.depth() == 0 || !(kind.is_dir() || kind.is_file()) {
        return None;
    }
    let inside = item.path().strip_prefix(root).ok()?;
    let parts: Vec<_> = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    Some((parts.join("/"), kind.is_dir()))
}

fn list_directory(root: &Path, directory: &str) -> Result<Vec<Value>, String> {
    let read_error = |e: io::Error| format!("Failed to read workspace directory '{directory}' from '{}': {e}", paths::text(root));
    let (absolute, relative) = if directory.is_empty() {
        (root.to_path_buf(), String::new())
    } else {
        within_root(root, directory).ok_or_else(|| format!("Workspace path '{directory}' is outside the workspace root."))?
    };
    let real_root = dunce::canonicalize(root).map_err(read_error)?;
    let real_directory = dunce::canonicalize(&absolute).map_err(read_error)?;
    // Links may lead out of the project, never into a `.git` folder.
    let listable = |resolved: &Path| !has_git_segment(resolved.strip_prefix(&real_root).unwrap_or(resolved));
    if !listable(&real_directory) || has_git_segment(Path::new(&relative)) {
        return Err("Directory must not be inside .git.".into());
    }
    // A link to the folder itself or one above it is left out, so "expand all" cannot loop.
    let mut ancestors = vec![real_root.clone()];
    let mut current = root.to_path_buf();
    for segment in relative.split('/').filter(|s| !s.is_empty()) {
        current.push(segment);
        ancestors.extend(dunce::canonicalize(&current).ok());
    }
    let mut entries = Vec::new();
    for child in fs::read_dir(&real_directory).map_err(read_error)?.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let Ok(kind) = child.file_type() else { continue };
        let directory = if name == ".git" {
            continue;
        } else if kind.is_dir() {
            true
        } else if kind.is_file() {
            false
        } else if kind.is_symlink() {
            let Some(resolved) = dunce::canonicalize(child.path()).ok().filter(|r| listable(r)) else { continue };
            match fs::metadata(&resolved) {
                Ok(meta) if meta.is_file() => false,
                Ok(meta) if meta.is_dir() && !ancestors.iter().any(|a| a.starts_with(&resolved)) => true,
                _ => continue,
            }
        } else {
            continue;
        };
        let path = if relative.is_empty() { name } else { format!("{relative}/{name}") };
        entries.push((path, directory));
    }
    entries.sort_by(|a, b| paths::natural_cmp(&a.0, &b.0));
    Ok(entries.into_iter().map(|(path, directory)| entry(path, directory)).collect())
}

/// Paths `git check-ignore` reports ignored, out of `candidates`; empty when git cannot answer
/// (no repository, a path past a link).
fn check_ignore(root: &Path, candidates: &[&str]) -> HashSet<String> {
    let Ok(mut child) = command("git")
        .args(["-c", "core.fsmonitor=false", "check-ignore", "-z", "--stdin"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return HashSet::new();
    };
    // `./` keeps a leading `:` from reading as pathspec magic.
    let input: Vec<u8> = candidates.iter().flat_map(|path| format!("./{path}\0").into_bytes()).collect();
    let mut stdin = child.stdin.take().expect("piped stdin");
    // Git answers while it reads, so feeding it on this thread could fill both pipes.
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let mut ignored = HashSet::new();
    let stdout = child.stdout.take().expect("piped stdout");
    for path in BufReader::new(stdout).split(0).map_while(Result::ok) {
        let path = String::from_utf8_lossy(&path);
        ignored.insert(path.strip_prefix("./").unwrap_or(&path).to_owned());
    }
    let _ = writer.join();
    let _ = child.wait();
    ignored
}

fn mark_ignored(root: &Path, directory: &str, entries: &mut [Value]) {
    // A pathspec with glob characters can name a tracked file it does not mean; left unflagged.
    let is_glob = |path: &str| path.contains(['*', '?', '[', '\\']);
    let directory = directory.trim_matches('/');
    let whole = entries.len() > IGNORE_CHECK_CHUNK
        && !directory.is_empty()
        && !is_glob(directory)
        && check_ignore(root, &[directory]).contains(directory);
    let ignored = if whole {
        None
    } else {
        let candidates: Vec<&str> = entries.iter().filter_map(|e| e["path"].as_str()).filter(|p| !is_glob(p)).collect();
        if candidates.is_empty() {
            return;
        }
        Some(check_ignore(root, &candidates))
    };
    for entry in entries {
        let path = entry["path"].as_str().unwrap_or_default();
        if ignored.as_ref().is_none_or(|set| set.contains(path)) {
            entry["ignored"] = json!(true);
        }
    }
}

/// `projects.listIgnoredFiles`: up to 200 untracked files git ignores whose path contains
/// `query`, first in path order. A folder holding nothing else (`node_modules`) is left out.
pub fn list_ignored_files(input: &IgnoredInput, server_cwd: &Path) -> Result<Value, Value> {
    let root = normalize_root(&input.cwd, server_cwd).map_err(|failure| {
        failure.error("ProjectListEntriesError", json!({ "cwd": input.cwd }), format!("Failed to list workspace entries in '{}'.", input.cwd))
    })?;
    let none = json!({ "files": [], "truncated": false });
    let Ok(mut child) = command("git")
        .args(["-c", "core.fsmonitor=false", "ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "--no-empty-directory", "-z"])
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Ok(none);
    };
    let query = input.query.as_deref().unwrap_or_default().to_lowercase();
    let mut kept: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut keep_smallest = |kept: &mut Vec<String>| {
        kept.sort();
        if kept.len() > IGNORED_FILES_LIMIT {
            truncated = true;
            kept.truncate(IGNORED_FILES_LIMIT);
        }
    };
    // Filtered while read, so memory stays bounded however much git prints.
    for path in BufReader::new(child.stdout.take().expect("piped stdout")).split(0).map_while(Result::ok) {
        let path = String::from_utf8_lossy(&path).into_owned();
        if !path.is_empty() && !path.ends_with('/') && path.to_lowercase().contains(&query) {
            kept.push(path);
            if kept.len() > IGNORED_FILES_LIMIT * 4 {
                keep_smallest(&mut kept);
            }
        }
    }
    if !child.wait().is_ok_and(|status| status.success()) {
        return Ok(none);
    }
    keep_smallest(&mut kept);
    // lstat: following a link could stall on a slow target.
    let files: Vec<Value> = kept
        .into_iter()
        .filter_map(|path| {
            let meta = fs::symlink_metadata(root.join(&path)).ok().filter(|m| m.is_file())?;
            Some(json!({ "path": path, "byteLength": meta.len() }))
        })
        .collect();
    Ok(json!({ "files": files, "truncated": truncated }))
}

/// Why a file could not be read or written.
struct FileFailure {
    failure: &'static str,
    resolved_path: Option<PathBuf>,
    resolved_root: Option<PathBuf>,
    operation: Option<(&'static str, PathBuf, io::Error)>,
}

impl FileFailure {
    fn new(failure: &'static str) -> FileFailure {
        FileFailure { failure, resolved_path: None, resolved_root: None, operation: None }
    }

    fn at(failure: &'static str, resolved: &Path) -> FileFailure {
        FileFailure { resolved_path: Some(resolved.to_path_buf()), ..FileFailure::new(failure) }
    }

    fn operation(operation: &'static str, resolved: &Path, path: &Path, error: io::Error) -> FileFailure {
        FileFailure { operation: Some((operation, path.to_path_buf(), error)), ..FileFailure::at("operation_failed", resolved) }
    }

    fn error(self, tag: &str, cwd: &str, relative_path: &str, verb: &str) -> Value {
        let mut error = json!({
            "_tag": tag,
            "cwd": cwd,
            "relativePath": relative_path,
            "failure": self.failure,
            "message": format!("Failed to {verb} workspace file '{relative_path}' in '{cwd}'."),
        });
        if let Some(path) = self.resolved_path {
            error["resolvedPath"] = json!(paths::text(&path));
        }
        if let Some(root) = self.resolved_root {
            error["resolvedWorkspaceRoot"] = json!(paths::text(&root));
        }
        if let Some((operation, path, cause)) = self.operation {
            error["operation"] = json!(operation);
            error["operationPath"] = json!(paths::text(&path));
            error["cause"] = json!({ "message": cause.to_string() });
        }
        error
    }
}

fn not_found(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

/// Where a read lands, following links: None when nothing is there and that was allowed.
struct ReadTarget {
    relative_path: String,
    real: Option<PathBuf>,
    outside_root: bool,
}

fn read_target(input: &ReadInput, server_cwd: &Path) -> Result<ReadTarget, FileFailure> {
    let requested = input.relative_path.as_str();
    let missing_ok = |error: &io::Error| input.allow_missing && not_found(error);
    // `~/` and absolute paths read a file of the account in place; reading covers all of it.
    if requested.starts_with("~/") || requested.starts_with("~\\") || Path::new(requested).is_absolute() {
        let absolute = expand_home(requested);
        let real = match dunce::canonicalize(&absolute) {
            Ok(real) => Some(real),
            Err(e) if missing_ok(&e) => None,
            Err(e) => return Err(FileFailure::operation("realpath-target", &absolute, &absolute, e)),
        };
        return Ok(ReadTarget { relative_path: requested.to_owned(), real, outside_root: false });
    }
    let root = resolve(server_cwd, &expand_home(input.cwd.trim()));
    let (absolute, relative_path) = within_root(&root, requested).ok_or_else(|| FileFailure::new("workspace_path_outside_root"))?;
    let real_root = match dunce::canonicalize(&root) {
        Ok(real) => real,
        // A cleaned-up worktree keeps its path; nothing below it exists.
        Err(e) if missing_ok(&e) => return Ok(ReadTarget { relative_path, real: None, outside_root: false }),
        Err(e) => return Err(FileFailure::operation("realpath-workspace-root", &absolute, &root, e)),
    };
    // A missing file is judged by its nearest existing folder; an entry that exists but does
    // not resolve is a broken link, not absence.
    let mut candidate = absolute.clone();
    let (real, exists) = loop {
        match dunce::canonicalize(&candidate) {
            // `join("")` would add a trailing `/`, so the found path is kept as it is.
            Ok(real) if candidate == absolute => break (real, true),
            Ok(real) => break (real.join(absolute.strip_prefix(&candidate).unwrap_or(Path::new(""))), false),
            Err(e) if missing_ok(&e) && fs::symlink_metadata(&candidate).is_err() => match candidate.parent() {
                Some(parent) => candidate = parent.to_path_buf(),
                None => return Err(FileFailure::operation("realpath-target", &absolute, &absolute, e)),
            },
            Err(e) => return Err(FileFailure::operation("realpath-target", &absolute, &absolute, e)),
        }
    };
    let outside_root = !real.starts_with(&real_root);
    Ok(ReadTarget { relative_path, real: exists.then_some(real), outside_root })
}

/// One of the server's own files. The folders its threads work in are in its data folder too, but
/// hold the user's files.
pub fn is_internal(path: &Path, data_dir: &Path) -> bool {
    path.starts_with(data_dir) && !["worktrees", "scratch"].iter().any(|work| path.starts_with(data_dir.join(work)))
}

/// `projects.readFile`: up to 1 MiB of a UTF-8 text file. A link out of the project reads
/// read-only; the server's own files are refused.
pub fn read_file(input: &ReadInput, server_cwd: &Path, data_dir: &Path) -> Result<Value, Value> {
    let fail = |failure: FileFailure| failure.error("ProjectReadFileError", &input.cwd, &input.relative_path, "read");
    let target = read_target(input, server_cwd).map_err(fail)?;
    let absent = || json!({ "relativePath": target.relative_path, "contents": "", "byteLength": 0, "truncated": false, "exists": false });
    let Some(real) = &target.real else { return Ok(absent()) };
    let internal = dunce::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if is_internal(real, &internal) {
        return Err(fail(FileFailure::new("workspace_path_outside_root")));
    }
    let meta = match fs::metadata(real) {
        Ok(meta) => meta,
        Err(e) if input.allow_missing && not_found(&e) => return Ok(absent()),
        Err(e) => return Err(fail(FileFailure::operation("stat", real, real, e))),
    };
    // Checked before opening: opening a FIFO would wait for a writer.
    if !meta.is_file() {
        return Err(fail(FileFailure::at("path_not_file", real)));
    }
    let mut bytes = Vec::with_capacity(meta.len().min(READ_MAX_BYTES) as usize);
    File::open(real)
        .and_then(|file| file.take(READ_MAX_BYTES).read_to_end(&mut bytes))
        .map_err(|e| fail(FileFailure::operation("read", real, real, e)))?;
    let truncated = meta.len() > READ_MAX_BYTES;
    let binary = || fail(FileFailure::at("binary_file", real));
    if bytes.contains(&0) {
        return Err(binary());
    }
    // Invalid UTF-8 is refused: saving it back as U+FFFD would corrupt the file. A character the
    // size limit cut in two is dropped instead.
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(e) if truncated && e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).expect("valid prefix"),
        Err(_) => return Err(binary()),
    };
    let contents = text.strip_prefix(BOM).unwrap_or(text);
    let mut value = json!({
        "relativePath": target.relative_path,
        "contents": contents,
        "byteLength": if truncated { meta.len() } else { bytes.len() as u64 },
        "truncated": truncated,
    });
    if target.outside_root {
        value["readOnly"] = json!(true);
    }
    Ok(value)
}

/// Inside a git folder: a `.git` segment, or a folder git would take for a repository (a bare
/// or renamed one, whose config and hooks can run code). Stops at a linked worktree's `.git`
/// file. An entry it cannot check counts as inside.
fn in_git_folder(path: &Path) -> bool {
    if has_git_segment(path) {
        return true;
    }
    let present = |folder: &Path, name: &str| match fs::symlink_metadata(folder.join(name)) {
        Ok(meta) => Some(Some(meta)),
        Err(e) if not_found(&e) || e.kind() == io::ErrorKind::NotADirectory => Some(None),
        Err(_) => None,
    };
    let mut folder = path.parent();
    while let Some(current) = folder {
        let found: Option<Vec<_>> = ["HEAD", "commondir", "objects", "refs", ".git"].iter().map(|name| present(current, name)).collect();
        let Some(found) = found else { return true };
        let [head, commondir, objects, refs, dot_git] = &found[..] else { unreachable!() };
        if head.is_some() && (commondir.is_some() || (objects.is_some() && refs.is_some())) {
            return true;
        }
        if dot_git.as_ref().is_some_and(|meta| meta.is_file()) {
            return false;
        }
        folder = current.parent();
    }
    false
}

/// Real paths of the folders writes may go to: each project's folder and tracked folders.
/// A missing one stays as written.
pub fn real_roots(roots: impl IntoIterator<Item = String>) -> Vec<PathBuf> {
    roots.into_iter().map(|root| dunce::canonicalize(&root).unwrap_or_else(|_| PathBuf::from(root))).filter(|root| root.parent().is_some()).collect()
}

/// The name the UI gives a file's text (`fileContentRevision`): its UTF-16 length and SHA-256.
fn revision(text: &str) -> String {
    let hash: String = Sha256::digest(text.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}:{hash}", text.encode_utf16().count())
}

/// `projects.writeFile`: writes inside a known project folder only, never through a link out
/// of it nor into a git folder; keeps a UTF-8 BOM the file had.
pub fn write_file(input: &WriteInput, server_cwd: &Path, known: &[PathBuf]) -> Result<Value, Value> {
    let fail = |failure: FileFailure| failure.error("ProjectWriteFileError", &input.cwd, &input.relative_path, "write");
    let root = resolve(server_cwd, &expand_home(input.cwd.trim()));
    let known_root = dunce::canonicalize(&root).is_ok_and(|real| known.iter().any(|k| real.starts_with(k)));
    if !known_root {
        return Err(fail(FileFailure::new("workspace_path_outside_root")));
    }
    let (absolute, relative_path) = within_root(&root, &input.relative_path).ok_or_else(|| fail(FileFailure::new("workspace_path_outside_root")))?;
    let real_root = dunce::canonicalize(&root).map_err(|e| fail(FileFailure::operation("realpath-workspace-root", &absolute, &root, e)))?;
    let segments: Vec<&str> = relative_path.split('/').collect();
    let named = segments.iter().fold(real_root.clone(), |path, s| path.join(s));
    // The deepest existing entry decides where the write lands; a broken link stops it.
    let mut real = None;
    for depth in (1..=segments.len()).rev() {
        let candidate = segments[..depth].iter().fold(real_root.clone(), |path, s| path.join(s));
        match dunce::canonicalize(&candidate) {
            Ok(resolved) => {
                real = Some(segments[depth..].iter().fold(resolved, |path, s| path.join(s)));
                break;
            }
            Err(e) if not_found(&e) && fs::symlink_metadata(&candidate).is_err() => {}
            Err(e) => return Err(fail(FileFailure::operation("realpath-target", &absolute, &absolute, e))),
        }
    }
    let real = real.unwrap_or_else(|| named.clone());
    // The path as named is checked too: a `.git/config` link resolves away its `.git`.
    if !real.starts_with(&real_root) || in_git_folder(&real) || in_git_folder(&named) {
        return Err(fail(FileFailure { resolved_root: Some(real_root), ..FileFailure::at("resolved_path_outside_root", &real) }));
    }
    if let Some(allowed) = &input.if_revisions {
        let replaces = |text: &str| text == input.contents || allowed.contains(&revision(text));
        // A deleted file, or one that is no longer text, changed too.
        if !fs::read_to_string(&real).is_ok_and(|text| replaces(text.strip_prefix(BOM).unwrap_or(&text))) {
            return Err(fail(FileFailure::at("changed_on_disk", &real)));
        }
    }
    let had_bom = !input.contents.starts_with(BOM)
        && File::open(&real).and_then(|file| {
            let mut head = Vec::with_capacity(3);
            file.take(3).read_to_end(&mut head).map(|_| head == BOM.as_bytes())
        }).unwrap_or(false);
    if let Some(parent) = real.parent() {
        fs::create_dir_all(parent).map_err(|e| fail(FileFailure::operation("make-directory", &real, parent, e)))?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    // A link swapped in after the checks is not followed.
    crate::os::no_follow(&mut options);
    options
        .open(&real)
        .and_then(|mut file| {
            if had_bom {
                file.write_all(BOM.as_bytes())?;
            }
            file.write_all(input.contents.as_bytes())
        })
        .map_err(|e| fail(FileFailure::operation("write-file", &real, &real, e)))?;
    Ok(json!({ "relativePath": relative_path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}\n").unwrap();
        fs::write(root.join("build/out.js"), "x").unwrap();
        fs::write(root.join("debug.log"), "log").unwrap();
        fs::write(root.join(".gitignore"), "build/\n*.log\n").unwrap();
        command("git").args(["init", "-q"]).current_dir(&root).status().unwrap();
        (dir, root)
    }

    fn paths_of(value: &Value) -> Vec<String> {
        value["entries"].as_array().unwrap().iter().map(|e| {
            let flag = if e["ignored"] == json!(true) { " (ignored)" } else { "" };
            format!("{} {}{flag}", e["path"].as_str().unwrap(), e["kind"].as_str().unwrap())
        }).collect()
    }

    #[test]
    fn lists_a_folder_with_ignored_flags_and_the_whole_project_without_them() {
        let (_dir, root) = project();
        crate::os::symlink(&root.join("src"), &root.join("src/deep/up")).unwrap();
        let cwd = paths::text(&root);
        let top = list_entries(&ListInput { cwd: cwd.clone(), directory_path: Some(String::new()) }, &root).unwrap();
        assert_eq!(paths_of(&top), [".gitignore file", "build directory (ignored)", "debug.log file (ignored)", "src directory"]);
        // A link back up to an ancestor is left out.
        let deep = list_entries(&ListInput { cwd: cwd.clone(), directory_path: Some("src/deep".into()) }, &root).unwrap();
        assert_eq!(paths_of(&deep), Vec::<String>::new());
        let all = list_entries(&ListInput { cwd: cwd.clone(), directory_path: None }, &root).unwrap();
        assert_eq!(paths_of(&all), [".gitignore file", "src directory", "src/a.rs file", "src/deep directory"]);
        let escape = list_entries(&ListInput { cwd: cwd.clone(), directory_path: Some("../x".into()) }, &root).unwrap_err();
        assert_eq!((escape["_tag"].as_str(), escape["failure"].as_str()), (Some("ProjectListEntriesError"), Some("directory_list_failed")));
        let missing = list_entries(&ListInput { cwd: format!("{cwd}/nope"), directory_path: None }, &root).unwrap_err();
        assert_eq!(missing["failure"], "workspace_root_not_found");
    }

    #[test]
    fn lists_ignored_files_but_not_wholly_ignored_folders() {
        let (_dir, root) = project();
        let listed = list_ignored_files(&IgnoredInput { cwd: paths::text(&root), query: None }, &root).unwrap();
        assert_eq!(listed, json!({ "files": [{ "path": "debug.log", "byteLength": 3 }], "truncated": false }));
        let none = list_ignored_files(&IgnoredInput { cwd: paths::text(&root), query: Some("zzz".into()) }, &root).unwrap();
        assert_eq!(none["files"], json!([]));
    }

    #[test]
    fn reads_text_and_refuses_what_it_must() {
        let (_dir, root) = project();
        let data = root.join(".zerux-data");
        fs::create_dir_all(&data).unwrap();
        let read = |path: &str, allow_missing: bool| {
            read_file(&ReadInput { cwd: paths::text(&root), relative_path: path.into(), allow_missing }, &root, &data)
        };
        fs::write(root.join("bom.txt"), "\u{feff}chào").unwrap();
        assert_eq!(read("bom.txt", false).unwrap(), json!({ "relativePath": "bom.txt", "contents": "chào", "byteLength": 8, "truncated": false }));
        assert_eq!(read("./src/../src/a.rs", false).unwrap()["relativePath"], "src/a.rs");
        assert_eq!(read("new/file.txt", true).unwrap()["exists"], false);
        assert_eq!(read("new/file.txt", false).unwrap_err()["failure"], "operation_failed");
        assert_eq!(read("../outside", false).unwrap_err()["failure"], "workspace_path_outside_root");
        assert_eq!(read("src", false).unwrap_err()["failure"], "path_not_file");
        fs::write(root.join("bin"), b"a\0b").unwrap();
        assert_eq!(read("bin", false).unwrap_err()["failure"], "binary_file");
        fs::write(data.join("secret"), "s").unwrap();
        assert_eq!(read(&paths::text(&data.join("secret")), false).unwrap_err()["failure"], "workspace_path_outside_root");
        let worktree = data.join("worktrees/app/x.rs");
        fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        fs::write(&worktree, "w").unwrap();
        assert_eq!(read(&paths::text(&worktree), false).unwrap()["contents"], "w");
        // Cut at the limit inside a two-byte character: the half is dropped, the size is the file's.
        let big = format!("{}é", "a".repeat(READ_MAX_BYTES as usize - 1));
        fs::write(root.join("big.txt"), &big).unwrap();
        let cut = read("big.txt", false).unwrap();
        assert_eq!((cut["contents"].as_str().unwrap().len(), &cut["byteLength"], &cut["truncated"]), (READ_MAX_BYTES as usize - 1, &json!(big.len()), &json!(true)));
        // A link out of the project reads read-only.
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("x.txt"), "x").unwrap();
        crate::os::symlink(&other.path().join("x.txt"), &root.join("link.txt")).unwrap();
        assert_eq!(read("link.txt", false).unwrap()["readOnly"], true);
    }

    #[test]
    fn a_write_replaces_only_the_text_it_names() {
        let (_dir, root) = project();
        let known = real_roots([paths::text(&root)]);
        fs::write(root.join("a.txt"), "\u{feff}é😀").unwrap();
        let write = |contents: &str, allowed: &[&str]| {
            let if_revisions = Some(allowed.iter().map(|text| revision(text)).collect());
            write_file(&WriteInput { cwd: paths::text(&root), relative_path: "a.txt".into(), contents: contents.into(), if_revisions }, &root, &known)
        };
        assert_eq!(revision("é😀").split_once(':').unwrap().0, "3");
        assert_eq!(write("mine", &["older"]).unwrap_err()["failure"], "changed_on_disk");
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "\u{feff}é😀");
        write("mine", &["é😀"]).unwrap();
        write("mine", &[]).unwrap();
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "\u{feff}mine");
        fs::remove_file(root.join("a.txt")).unwrap();
        assert_eq!(write("mine", &["mine"]).unwrap_err()["failure"], "changed_on_disk");
        assert!(!root.join("a.txt").exists());
    }

    #[test]
    fn writes_inside_known_projects_only() {
        let (_dir, root) = project();
        let known = real_roots([paths::text(&root)]);
        let write = |path: &str, contents: &str| {
            write_file(&WriteInput { cwd: paths::text(&root), relative_path: path.into(), contents: contents.into(), if_revisions: None }, &root, &known)
        };
        assert_eq!(write("new/dir/x.txt", "hi").unwrap(), json!({ "relativePath": "new/dir/x.txt" }));
        assert_eq!(fs::read_to_string(root.join("new/dir/x.txt")).unwrap(), "hi");
        fs::write(root.join("bom.txt"), "\u{feff}old").unwrap();
        write("bom.txt", "new").unwrap();
        assert_eq!(fs::read_to_string(root.join("bom.txt")).unwrap(), "\u{feff}new");
        assert_eq!(write(".git/config", "x").unwrap_err()["failure"], "resolved_path_outside_root");
        let other = tempfile::tempdir().unwrap();
        crate::os::symlink(other.path(), &root.join("out")).unwrap();
        assert_eq!(write("out/x.txt", "x").unwrap_err()["failure"], "resolved_path_outside_root");
        assert_eq!(write("../x.txt", "x").unwrap_err()["failure"], "workspace_path_outside_root");
        let unknown = write_file(&WriteInput { cwd: paths::text(other.path()), relative_path: "x".into(), contents: String::new(), if_revisions: None }, &root, &known);
        assert_eq!(unknown.unwrap_err()["failure"], "workspace_path_outside_root");
    }
}
