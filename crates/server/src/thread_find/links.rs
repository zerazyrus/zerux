//! Which links and code spans of a message the UI shows as a file chip, and the chip's label: `name
//! · folder · L12`.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::LazyLock;

use percent_encoding::percent_decode_str;
use regex::Regex;

use crate::paths;

const ROOTS: &[&str] = &[
    "/Users/", "/home/", "/tmp/", "/var/", "/etc/", "/opt/", "/mnt/", "/Volumes/", "/private/", "/root/", "/usr/", "/bin/", "/sbin/", "/lib/", "/lib64/", "/srv/", "/dev/",
    "/proc/", "/sys/", "/run/", "/boot/", "/media/", "/workspace/", "/workspaces/",
];
const PLAIN_NAMES: &[&str] = &[
    "Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile", "Justfile", "justfile", "Rakefile", "Gemfile", "Procfile", "Brewfile", "Caddyfile", "Vagrantfile",
    "Jenkinsfile", "Podfile", "Fastfile", "Appfile", "Pipfile", "Tiltfile", "Earthfile", "Snakefile", "Dangerfile", "Guardfile", "Capfile", "Cartfile", "Berksfile", "BUILD",
    "WORKSPACE", "LICENSE", "LICENCE", "COPYING", "NOTICE", "AUTHORS", "CONTRIBUTORS", "CHANGELOG", "README", "CODEOWNERS",
];
const HOSTS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz", "xyz", "me", "tv", "gg", "chat", "cloud", "site", "online", "tech", "store", "link",
];

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a valid pattern")
}

static SUFFIX: LazyLock<Regex> = LazyLock::new(|| pattern(r":(\d+)(?::(\d+)|-(\d+))?$"));
static HASH: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)#L(\d+)(?:C(\d+))?(?:-L?(\d+)(?:C\d+)?)?$"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9+.-]*:(.*)$"));
static ONLY_POSITION: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\d+(?::\d+|-\d+)?$"));
static ELIDED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|/)(?:\.{3,}|…)(?:/|$)"));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"\.[A-Za-z0-9_-]+$"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"\d\.\d[^.]*$"));
static DOTFILE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\.[\p{L}\p{N}][\p{L}\p{N}_-]*$"));
static RELATIVE: LazyLock<Regex> = LazyLock::new(|| {
    let name = r"[\p{L}\p{M}\p{N}._$+@()\[\]&',!#%?=-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]&',!#%?=-]+)*";
    pattern(&format!(r"^(?:{name}/)+(?:{name}(?::\d+(?::\d+|-\d+)?)?)?$"))
});
static DRIVE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z]:[\\/]"));
static FILE_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[\p{L}\p{M}\p{N}._$+()\[\]&',!#%?= -]+\.[\p{L}\p{M}\p{N}_-]+$"));

/// A file and the lines a link names in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    pub path: String,
    line: Option<u32>,
    column: Option<u32>,
    end_line: Option<u32>,
}

fn split(path: &str, hash: &str) -> Position {
    let suffix = SUFFIX.captures(path);
    let Some(found) = suffix.as_ref().or(HASH.captures(hash).as_ref()).cloned_parts() else { return Position { path: path.to_owned(), ..Position::default() } };
    let (line, column, end_line) = found;
    let line = line.filter(|line| *line > 0);
    Position {
        path: suffix.map_or(path, |suffix| &path[..path.len() - suffix[0].len()]).to_owned(),
        line,
        column: column.filter(|column| *column > 0),
        end_line: end_line.filter(|end| line.is_some_and(|line| *end > line)),
    }
}

/// The three numbers of a position match.
trait Parts {
    fn cloned_parts(self) -> Option<(Option<u32>, Option<u32>, Option<u32>)>;
}

impl Parts for Option<&regex::Captures<'_>> {
    fn cloned_parts(self) -> Option<(Option<u32>, Option<u32>, Option<u32>)> {
        let found = self?;
        let number = |index: usize| found.get(index).and_then(|part| part.as_str().parse().ok());
        Some((number(1), number(2), number(3)))
    }
}

fn decoded(text: &str) -> String {
    percent_decode_str(text).decode_utf8().map_or_else(|_| text.to_owned(), |text| text.into_owned())
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

fn looks_like_file(position: &Position, written: &str) -> bool {
    let path = position.path.as_str();
    if ["~/", "./", "../"].iter().any(|start| path.starts_with(start)) || DRIVE.is_match(path) {
        return true;
    }
    if path.starts_with('/') {
        let name = path.rsplit('/').next().unwrap_or_default();
        return ROOTS.iter().any(|root| path.starts_with(root)) || (position.line.is_some() && !name.is_empty()) || PLAIN_NAMES.contains(&name) || EXTENSION.is_match(name.trim_end());
    }
    PLAIN_NAMES.contains(&path) || DOTFILE.is_match(path) || RELATIVE.is_match(written) || FILE_NAME.is_match(path)
}

/// The file a link's address names, if it names one.
pub fn parse(href: &str) -> Option<Position> {
    let href = href.trim().trim_start_matches('<').trim_end_matches('>');
    if href.is_empty() || href.starts_with('#') || href.starts_with("//") {
        return None;
    }
    let lower = href.get(..8).unwrap_or(href).to_ascii_lowercase();
    let (is_url, rest) = if lower.starts_with("sandbox:") {
        (true, &href[8..])
    } else if lower.starts_with("file://") {
        let rest = &href[7..];
        (true, rest.strip_prefix("localhost").unwrap_or(rest))
    } else {
        (false, href)
    };
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let hash = rest.find('#').map_or("", |at| &rest[at..]);
    let path = decoded(rest[..path_end].trim());
    let path = path.trim_start_matches(['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}', '\u{FEFF}']);
    // `file:///C:/a.txt`
    let path = path.strip_prefix('/').filter(|rest| is_url && DRIVE.is_match(rest)).unwrap_or(path);
    let is_drive = DRIVE.is_match(path);
    let path = if is_drive { path.replace('\\', "/") } else { path.to_owned() };
    let path = path.as_str();
    if path.is_empty() || (is_url && !is_drive && (!path.starts_with('/') || path.starts_with("//"))) {
        return None;
    }
    let is_scheme = !is_drive && SCHEME.captures(path).is_some_and(|found| found[1].starts_with("//") || !ONLY_POSITION.is_match(&found[1]));
    if is_scheme {
        return None;
    }
    let position = split(path, &decoded(hash));
    (!ELIDED.is_match(&position.path) && (is_url || looks_like_file(&position, path))).then_some(position)
}

/// The address an inline code span stands for when it reads as a file path.
pub fn code_path(code: &str) -> Option<String> {
    let code = code.trim();
    let is_spaced = code.contains(char::is_whitespace);
    if code.is_empty() || code.contains(['`', '<', '>']) || (is_spaced && !is_spaced_path(code)) {
        return None;
    }
    let candidate = code.replace('\\', "/");
    let path = SUFFIX.replace(&candidate, "");
    let path = if path.len() == candidate.len() { HASH.replace(&candidate, "") } else { path };
    let has_position = path.len() < candidate.len();
    let is_only_root = matches!(path.as_ref(), "/" | "~/" | "./" | "../");
    if path.contains(['#', '?']) || (!has_position && !candidate.contains('/')) || is_only_root || ELIDED.is_match(&path) || is_shell_variable(&candidate) {
        return None;
    }
    if !["/", "~/", "./", "../"].iter().any(|start| candidate.starts_with(start)) && !DRIVE.is_match(&candidate) {
        if path.ends_with('/') || decoded(&path).contains(['&', '\'', ',', '!', '#', '%', '?']) || is_host(path.split('/').next().unwrap_or_default()) {
            return None;
        }
        let name = base_name(&path);
        if VERSION.is_match(name) || !(EXTENSION.is_match(name) || PLAIN_NAMES.contains(&name)) {
            return None;
        }
    }
    parse(&candidate).map(|_| candidate)
}

/// `$HOME/.zshrc`.
fn is_shell_variable(path: &str) -> bool {
    path.strip_prefix('$').and_then(|rest| rest.split_once('/')).is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
}

fn is_host(name: &str) -> bool {
    let Some((_, last)) = name.rsplit_once('.') else { return false };
    name.chars().all(|c| c.is_ascii_digit() || c == '.') || (!name.starts_with('.') && HOSTS.contains(&last.to_ascii_lowercase().as_str()))
}

/// An absolute path with spaces that ends in a file name.
fn is_spaced_path(path: &str) -> bool {
    let is_rooted = path.starts_with("~/") || path.starts_with("/Users/") || path.starts_with("/home/");
    is_rooted && !path.contains(['\n', '\t']) && !path.contains(" -") && (EXTENSION.is_match(base_name(&SUFFIX.replace(path, ""))) || PLAIN_NAMES.contains(&base_name(path)))
}

/// Whether a link's text only names its file, which shows as a chip; any other text shows itself.
pub fn is_label(label: &str, file: &Position) -> bool {
    let normal = |path: &str| path.replace('\\', "/").trim_start_matches("./").trim_end_matches('/').to_owned();
    let target = normal(&file.path);
    let is_same = |label: &Position| {
        let agrees = |own: Option<u32>, linked: Option<u32>| own.is_none() || own == linked;
        let path = normal(&label.path);
        agrees(label.line, file.line)
            && agrees(label.column, file.column)
            && agrees(label.end_line, file.end_line)
            && (path.is_empty() || target == path || target.ends_with(&format!("/{path}")))
    };
    let label = label.trim();
    let anchored = label.rfind('#').map(|at| split(&label[..at], &label[at..])).filter(|position| position.line.is_some());
    anchored.is_some_and(|position| is_same(&position)) || is_same(&split(label, ""))
}

/// The file with its path made absolute, which tells files of one name apart.
pub fn resolve(file: Position, cwd: &Path) -> Position {
    let path = paths::resolve(cwd, &paths::expand_home(&file.path));
    Position { path: paths::slashed(&path), ..file }
}

/// For files that share a name, the folders that tell them apart.
pub struct Folders(HashMap<String, String>);

impl Folders {
    pub fn new(files: impl IntoIterator<Item = String>) -> Folders {
        let mut by_name: HashMap<String, BTreeSet<String>> = HashMap::new();
        for path in files {
            by_name.entry(base_name(&path).to_owned()).or_default().insert(path);
        }
        let mut folders = HashMap::new();
        for group in by_name.into_values().filter(|group| group.len() > 1) {
            let parents = |path: &str| -> Vec<String> {
                let mut parts: Vec<String> = path.split('/').filter(|part| !part.is_empty()).map(str::to_owned).collect();
                parts.pop();
                parts
            };
            let mut counts: HashMap<String, usize> = HashMap::new();
            let all: Vec<(String, Vec<String>)> = group.into_iter().map(|path| (path.clone(), parents(&path))).collect();
            let last = |parts: &[String], depth: usize| parts[parts.len() - depth..].join("/");
            for (_, parts) in &all {
                (1..=parts.len()).for_each(|depth| *counts.entry(last(parts, depth)).or_default() += 1);
            }
            for (path, parts) in all.into_iter().filter(|(_, parts)| !parts.is_empty()) {
                let unique = (1..=parts.len()).find(|depth| counts[&last(&parts, *depth)] == 1).unwrap_or(parts.len());
                folders.insert(path, last(&parts, unique.max(2).min(parts.len())));
            }
        }
        Folders(folders)
    }

    pub fn label(&self, file: &Position) -> String {
        let lines = file.line.map(|line| match (file.end_line, file.column) {
            (Some(end), _) => format!("L{line}–{end}"),
            (None, Some(column)) => format!("L{line}:C{column}"),
            _ => format!("L{line}"),
        });
        let name = Some(base_name(&file.path).to_owned());
        [name, self.0.get(&file.path).cloned(), lines].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_files_are_told_from_addresses() {
        for file in ["src/main.rs", "src/main.rs:12", "/Users/a/b.md#L3-L9", "file:///tmp/a%20b.txt", "sandbox:/mnt/data/x.csv", "C:\\repo\\main.rs:4", "file:///C:/repo/a.txt", "Makefile", ".gitignore", "main.rs:4"] {
            assert!(parse(file).is_some(), "{file}");
        }
        for other in ["https://a.dev/b.html", "mailto:me@a.dev", "#part", "//host/x", "/settings", "a/.../b.rs", ""] {
            assert!(parse(other).is_none(), "{other}");
        }
        let lines = parse("src/a.rs#L3-L9").unwrap();
        assert_eq!((lines.path.as_str(), lines.line, lines.end_line), ("src/a.rs", Some(3), Some(9)));
    }

    #[test]
    fn code_spans_that_are_paths() {
        for path in ["src/main.rs", "main.rs:12", "./run", "/usr/bin/env", "docs/README", "~/My Files/a.txt"] {
            assert!(code_path(path).is_some(), "{path}");
        }
        for code in ["main.rs", "a / b", "example.com/a.js", "$HOME/.zshrc", "and/or", "v1/2.0", "patches/", "a.ts,b/c.ts", "127.0.0.1:80", "/"] {
            assert!(code_path(code).is_none(), "{code}");
        }
    }

    #[test]
    fn files_of_one_name_show_their_folders() {
        let folders = Folders::new(["/w/a/x/mod.rs", "/w/b/x/mod.rs", "/w/main.rs"].map(str::to_owned));
        let label = |path: &str| folders.label(&parse(path).unwrap());
        assert_eq!(label("/w/a/x/mod.rs:7"), "mod.rs · a/x · L7");
        assert_eq!(label("/w/main.rs#L1-L4"), "main.rs · L1–4");
    }

    #[test]
    fn only_a_label_naming_the_file_is_a_chip() {
        let file = parse("src/a/main.rs:12").unwrap();
        assert!(is_label("main.rs", &file) && is_label("a/main.rs:12", &file) && is_label("main.rs#L12", &file));
        assert!(!is_label("the entry point", &file) && !is_label("main.rs:13", &file));
    }
}
