//! Finds the conversations Claude Code and Codex keep, and the project each belongs to.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read as _};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::transcript;
use crate::{codex, paths};

/// The newest of each agent's conversations.
const MAX_FILES: usize = 5000;
/// How far into a file its folder is looked for.
const MAX_SCAN_BYTES: u64 = 1024 * 1024;
const MAX_SCAN_RECORDS: usize = 1000;

/// Where an instance of an agent keeps its conversations.
#[derive(Clone)]
pub struct Home {
    pub instance: String,
    pub driver: &'static str,
    pub folder: PathBuf,
}

/// A transcript as it was when it was looked at.
#[derive(Clone, Debug)]
pub struct File {
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ms: i64,
    pub inode: u64,
}

/// A conversation and the folder it ran in.
pub struct Session {
    pub home: usize,
    pub file: File,
    pub cwd: PathBuf,
}

/// Rollouts end in their thread's id; one a rewind started, in `<thread>_<rollout>`.
pub fn rollout_ids(path: &Path) -> Option<(String, Option<String>)> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        let id = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
        Regex::new(&format!(r"-({id})(?:_({id}))?\.jsonl(?:\.zst)?$")).expect("a valid pattern")
    });
    let found = NAME.captures(path.file_name()?.to_str()?)?;
    Some((found[1].to_owned(), found.get(2).map(|id| id.as_str().to_owned())))
}

pub fn lines(path: &Path) -> std::io::Result<Box<dyn BufRead>> {
    let file = std::fs::File::open(path)?;
    Ok(if path.extension().is_some_and(|end| end == "zst") {
        Box::new(BufReader::new(ruzstd::decoding::StreamingDecoder::new(file).map_err(std::io::Error::other)?))
    } else {
        Box::new(BufReader::with_capacity(64 * 1024, file))
    })
}

/// Hands `each` the records of a file until it says to stop.
pub fn records(mut lines: impl BufRead, mut each: impl FnMut(Value) -> bool) -> std::io::Result<()> {
    let mut line = Vec::new();
    while { line.clear(); lines.read_until(b'\n', &mut line)? } > 0 {
        if let Ok(record) = serde_json::from_slice(&line) && !each(record) {
            break;
        }
    }
    Ok(())
}

pub fn look_at(path: PathBuf) -> Option<File> {
    let meta = std::fs::metadata(&path).ok().filter(std::fs::Metadata::is_file)?;
    Some(File { path, size: meta.len(), mtime_ms: meta.mtime() * 1000 + meta.mtime_nsec() / 1_000_000, inode: meta.ino() })
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
}

fn is_transcript(path: &Path, driver: &str) -> bool {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if driver == codex::INSTANCE_ID { name.starts_with("rollout-") && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")) } else { name.ends_with(".jsonl") }
}

/// The transcripts of a home: Claude's one folder deep, Codex's by year, month and day.
fn transcripts(home: &Home) -> Vec<File> {
    let (root, depth) = if home.driver == codex::INSTANCE_ID { ("sessions", 3) } else { ("projects", 1) };
    let mut folders = vec![home.folder.join(root)];
    for _ in 0..depth {
        folders = folders.iter().flat_map(|folder| entries(folder)).filter(|path| path.is_dir()).collect();
    }
    folders.iter().flat_map(|folder| entries(folder)).filter(|path| is_transcript(path, home.driver)).filter_map(look_at).collect()
}

/// The folder a transcript names first. None also for a conversation of a Codex subagent.
fn cwd(file: &File, driver: &str) -> Option<String> {
    let mut reader = transcript::Reader::new(driver, None);
    let (mut seen, mut is_subagent) = (0, false);
    let look = |record: Value| {
        seen += 1;
        is_subagent = driver == codex::INSTANCE_ID && transcript::is_subagent(&record);
        reader.read(&record);
        !is_subagent && reader.cwd.is_none() && seen < MAX_SCAN_RECORDS
    };
    records(lines(&file.path).ok()?.take(MAX_SCAN_BYTES), look).ok()?;
    reader.cwd.filter(|_| !is_subagent)
}

/// The project folder of each Codex conversation that Codex's app keeps in a project.
fn codex_projects(home: &Path) -> HashMap<String, PathBuf> {
    let read = || -> rusqlite::Result<HashMap<String, PathBuf>> {
        let database = rusqlite::Connection::open_with_flags(home.join("state_5.sqlite"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        database.busy_timeout(std::time::Duration::from_millis(100))?;
        let mut rows = database.prepare("SELECT threads.id, project_roots.path FROM threads JOIN project_roots ON project_roots.project_id = threads.project_id ORDER BY project_roots.position DESC")?;
        rows.query_map([], |row| Ok((row.get(0)?, PathBuf::from(row.get::<_, String>(1)?))))?.collect()
    };
    read().unwrap_or_default()
}

/// The names the user gave Codex's conversations; the newest wins.
pub fn codex_names(home: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(home.join("session_index.jsonl")).unwrap_or_default();
    let entries = text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    entries.filter_map(|entry| Some((entry["id"].as_str()?.to_owned(), entry["thread_name"].as_str().map(str::trim).filter(|name| !name.is_empty())?.to_owned()))).collect()
}

/// The newest conversations of each agent. The second is whether some were left out.
pub fn sessions(homes: &[Home], places: &Places) -> (Vec<Session>, bool) {
    let (mut found, mut truncated) = (Vec::new(), false);
    for driver in homes.iter().map(|home| home.driver).collect::<HashSet<_>>() {
        let mut files: Vec<(usize, File)> = homes.iter().enumerate().filter(|(_, home)| home.driver == driver).flat_map(|(index, home)| transcripts(home).into_iter().map(move |file| (index, file))).collect();
        files.sort_by(|(_, a), (_, b)| b.mtime_ms.cmp(&a.mtime_ms).then_with(|| a.path.cmp(&b.path)));
        truncated |= files.len() > MAX_FILES;
        files.truncate(MAX_FILES);
        let roots: HashMap<usize, HashMap<String, PathBuf>> = if driver == codex::INSTANCE_ID { homes.iter().enumerate().map(|(index, home)| (index, codex_projects(&home.folder))).collect() } else { HashMap::new() };
        for (home, file) in files {
            let Some(cwd) = cwd(&file, driver).map(|cwd| paths::expand_home(&cwd)).filter(|cwd| cwd.is_absolute()) else { continue };
            // A chat Codex's app keeps in a folder of its own belongs to the project it is in.
            let root = roots.get(&home).filter(|_| places.is_scratch(&cwd)).and_then(|roots| roots.get(&rollout_ids(&file.path)?.0));
            found.push(Session { home, cwd: root.cloned().unwrap_or(cwd), file });
        }
    }
    (found, truncated)
}

/// Folders that are no project of the user's.
pub struct Places {
    exact: Vec<PathBuf>,
    under: Vec<PathBuf>,
    own: Vec<PathBuf>,
}

impl Places {
    /// `own` are the folders Zerux makes for its threads.
    pub fn new(own: Vec<PathBuf>) -> Places {
        let home = paths::home();
        let own = own.into_iter().flat_map(|folder| [std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone()), folder]).collect();
        Places { under: vec![home.join("Downloads"), home.join("Documents/Codex")], exact: vec![home, std::env::temp_dir(), "/tmp".into(), "/private/tmp".into()], own }
    }

    fn is_scratch(&self, folder: &Path) -> bool {
        self.exact.iter().any(|one| one == folder) || self.under.iter().any(|one| folder.starts_with(one))
    }

    fn is_project(&self, folder: &Path) -> bool {
        let is_excluded = |folder: &Path| self.is_scratch(folder) || self.own.iter().any(|own| folder.starts_with(own));
        !is_excluded(folder) && folder.is_dir() && std::fs::canonicalize(folder).is_ok_and(|folder| !is_excluded(&folder))
    }
}

/// The project a folder counts toward: a linked worktree, its main checkout.
#[derive(Clone, Debug)]
pub struct Project {
    /// The folder as the disk knows it.
    pub key: PathBuf,
    pub path: PathBuf,
    pub git: Value,
    /// The git folder of the worktree the folder is.
    pub worktree: Option<PathBuf>,
}

fn origin(config: &str) -> Option<String> {
    let mut in_origin = false;
    config.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
        }
        let (key, value) = line.split_once('=')?;
        (in_origin && key.trim() == "url").then(|| value.trim().to_owned())
    })
}

/// `host/owner/repo` and `owner/repo` of a remote's address.
fn repository(url: &str) -> Option<(String, String)> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let is_scp = rest.len() == url.len();
    let rest = rest.split_once('@').filter(|(user, _)| !user.contains('/')).map_or(rest, |(_, rest)| rest);
    let (host, path) = if is_scp { rest.split_once(':')? } else { rest.split_once('/')? };
    let host = host.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| (format!("{host}/{path}").to_lowercase(), path.to_owned()))
}

pub fn project(folder: &Path, places: &Places) -> Option<Project> {
    if !places.is_project(folder) {
        return None;
    }
    let of = |path: PathBuf, git: Value, worktree: Option<PathBuf>| Some(Project { key: std::fs::canonicalize(&path).ok()?, path, git, worktree });
    let pointer = folder.join(".git");
    let mut worktree = None;
    let git = if pointer.is_dir() {
        pointer
    } else {
        let text = std::fs::read_to_string(&pointer).unwrap_or_default();
        let Some(target) = text.trim().strip_prefix("gitdir:") else { return of(folder.to_owned(), Value::Null, None) };
        let git = paths::resolve(folder, Path::new(target.trim()));
        // A submodule's git folder is not among worktrees.
        if git.parent().and_then(Path::file_name).is_some_and(|name| name == "worktrees") {
            let common = std::fs::read_to_string(git.join("commondir")).ok()?;
            worktree = Some(git.clone());
            paths::resolve(&git, Path::new(common.trim()))
        } else {
            git
        }
    };
    let config = std::fs::read_to_string(git.join("config")).unwrap_or_default();
    let (key, name) = origin(&config).and_then(|url| repository(&url)).unzip();
    let identity = json!({ "remoteKey": key, "repository": name });
    let is_bare = config.lines().any(|line| line.split_once('=').is_some_and(|(key, value)| key.trim() == "bare" && value.trim() == "true"));
    // A bare repository has no main checkout, so its worktrees stand on their own.
    if worktree.is_none() || is_bare {
        return of(folder.to_owned(), identity, None);
    }
    let main = git.parent().filter(|_| git.file_name().is_some_and(|name| name == ".git"))?.to_owned();
    places.is_project(&main).then(|| of(main, identity, worktree))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_of_one_repository_have_one_key() {
        for url in ["git@github.com:Owner/Repo.git", "https://github.com/Owner/Repo", "ssh://git@github.com:22/Owner/Repo.git/"] {
            assert_eq!(repository(url), Some(("github.com/owner/repo".to_owned(), "Owner/Repo".to_owned())), "{url}");
        }
        assert_eq!(repository("/srv/repo.git"), None);
        assert_eq!(origin("[remote \"up\"]\n url = a\n[remote \"origin\"]\n\turl = b\n"), Some("b".to_owned()));
    }

    #[test]
    fn a_rewound_rollout_names_its_thread() {
        let (a, b) = ("0199aaaa-0000-7000-8000-000000000001", "0199aaaa-0000-7000-8000-000000000002");
        assert_eq!(rollout_ids(Path::new(&format!("rollout-2026-01-01T00-00-00-{a}_{b}.jsonl.zst"))), Some((a.to_owned(), Some(b.to_owned()))));
        assert_eq!(rollout_ids(Path::new(&format!("rollout-2026-01-01T00-00-00-{a}.jsonl"))), Some((a.to_owned(), None)));
    }
}
