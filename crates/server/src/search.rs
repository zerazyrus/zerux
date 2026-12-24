//! Quick open and find in files: `projects.searchEntries` and `projects.searchContents`.
//! Nothing is indexed: each search walks the project as git sees it (the `ignore` crate,
//! ripgrep's walker) and keeps only the best results, so idle memory stays flat.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};

use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::paths;
use crate::workspace::{EntriesFailure, normalize_root, walk, walked, walker};

/// Files larger than this are not searched for text.
const CONTENT_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const CONTENT_MAX_MATCHES_PER_FILE: usize = 100;
/// Longer lines are cut, in UTF-16 units like the UI's strings.
const CONTENT_LINE_MAX_LENGTH: usize = 512;
const IMAGE_EXTENSIONS: [&str; 16] =
    ["apng", "avif", "bmp", "gif", "ico", "heic", "heif", "jfif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp", "icns"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntriesInput {
    pub cwd: String,
    pub query: String,
    pub limit: usize,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub image_only: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentsInput {
    pub cwd: String,
    pub query: String,
    pub limit: usize,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn search_error(tag: &str, cwd: &str, query: &str, limit: usize, what: &str) -> impl FnOnce(EntriesFailure) -> Value {
    let base = json!({ "cwd": cwd, "queryLength": utf16_len(query), "limit": limit });
    let message = format!("Failed to search workspace {what} in '{cwd}'.");
    let tag = tag.to_owned();
    move |failure| failure.error(&tag, base, message)
}

// ---- Quick open: the source app's path scorer. Lower scores rank first. ----

struct Term {
    text: Vec<char>,
    /// The term without `-` and `_`, when it has them: `foo-bar` then also finds `foo_bar`.
    without_separators: Option<Vec<char>>,
}

/// Lowercased the same way on both sides: `ς` and `σ` are one letter.
fn lower(text: &str) -> String {
    text.to_lowercase().replace('ς', "σ")
}

fn terms(query: &str) -> Vec<Term> {
    let lowered = lower(&query.trim().replace('\\', "/"));
    let mut texts: Vec<String> = lowered
        .split_whitespace()
        .map(|term| {
            // `./x` names the same file as `x`; a bare `./` stays as typed.
            let mut term = term;
            while let Some(rest) = term.strip_prefix("./").filter(|rest| !rest.is_empty()) {
                term = rest;
            }
            term.to_owned()
        })
        .collect();
    texts.sort();
    texts.dedup();
    texts
        .into_iter()
        .map(|text| Term {
            without_separators: text.contains(['-', '_']).then(|| text.chars().filter(|c| !matches!(c, '-' | '_')).collect()),
            text: text.chars().collect(),
        })
        .collect()
}

struct Candidate {
    path: Vec<char>,
    /// The last segment (a folder's, for a path ending in `/`).
    name: std::ops::Range<usize>,
}

impl Candidate {
    fn new(path: &str) -> Candidate {
        let path: Vec<char> = lower(path).chars().collect();
        let end = if path.last() == Some(&'/') { path.len() - 1 } else { path.len() };
        let start = path[..end].iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
        Candidate { path, name: start..end }
    }

    fn name(&self) -> &[char] {
        &self.path[self.name.clone()]
    }
}

fn find(haystack: &[char], needle: char, from: usize) -> Option<usize> {
    haystack.get(from..)?.iter().position(|&c| c == needle).map(|i| i + from)
}

fn contains(haystack: &[char], needle: &[char]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|window| window == needle)
}

fn is_separator(c: char) -> bool {
    matches!(c, '-' | '_' | ' ')
}

/// Where a prefix of `name` spelling `query` ends, separators skipped on both sides.
fn separator_prefix_end(name: &[char], query: &[char], start: usize) -> Option<usize> {
    let mut at = start;
    for &c in query {
        while name.get(at).is_some_and(|&n| is_separator(n)) {
            at += 1;
        }
        if name.get(at) != Some(&c) {
            return None;
        }
        at += 1;
    }
    Some(at)
}

/// An exact name or `query.ext` earns 100, another prefix of the name 50. The name starts after
/// one leading `.` unless the query has it, so `env` is exact for `.env`.
fn prefix_bonus(name: &[char], query: &[char], without_separators: Option<&[char]>) -> i64 {
    let start = usize::from(name.first() == Some(&'.') && query.first() != Some(&'.'));
    let end = match without_separators {
        None => name.get(start..).filter(|rest| rest.starts_with(query)).map(|_| start + query.len()),
        // A query of separators only earns nothing, so literal separators rank above substitutes.
        Some([]) => None,
        Some(stripped) => separator_prefix_end(name, stripped, start),
    };
    match end {
        Some(end) if end == name.len() || name.iter().rposition(|&c| c == '.') == Some(end) => 100,
        Some(_) => 50,
        None => 0,
    }
}

/// Greedy left-to-right match of `query` in the path: gaps cost, word starts and a hit in the
/// name pay. With `without_separators`, `-`, `_` and space stand for each other.
fn fuzzy(query: &[char], candidate: &Candidate, without_separators: Option<&[char]>) -> Option<i64> {
    let path = &candidate.path;
    let equivalent = without_separators.is_some();
    let mut score = 0i64;
    let mut last: Option<usize> = None;
    for &c in query {
        let next = last.map_or(0, |at| at + 1);
        let mut at = find(path, c, next);
        if equivalent && matches!(c, '-' | '_') {
            for separator in ['-', '_', ' '] {
                if let Some(alternate) = find(path, separator, next) {
                    at = Some(at.map_or(alternate, |at| at.min(alternate)));
                }
            }
        }
        let at = at?;
        if let Some(last) = last {
            score += (at - last - 1) as i64;
        }
        let before = at.checked_sub(1).map(|i| path[i]);
        if matches!(before, Some('/' | '.' | '-')) || (equivalent && before == Some('_')) {
            score -= 5;
        }
        last = Some(at);
    }
    let name = candidate.name();
    let in_name = match without_separators {
        None => contains(name, query),
        Some(stripped) => {
            let unify = |chars: &[char]| chars.iter().map(|&c| if is_separator(c) { '-' } else { c }).collect::<Vec<_>>();
            contains(&unify(name), &unify(query)) || contains(name, stripped)
        }
    };
    if in_name {
        score -= 100 + prefix_bonus(name, query, without_separators);
    }
    Some(score)
}

/// The score of a path for all terms, or None when one term does not match.
fn score(terms: &[Term], candidate: &Candidate) -> Option<i64> {
    terms.iter().try_fold(0, |total, term| {
        let score = fuzzy(&term.text, candidate, None)
            .or_else(|| term.without_separators.as_deref().and_then(|stripped| fuzzy(&term.text, candidate, Some(stripped)).map(|s| s + 10)))?;
        Some(total + score)
    })
}

struct Ranked {
    score: i64,
    path: String,
    directory: bool,
    order: usize,
}

impl Ranked {
    fn cmp_rank(&self, other: &Ranked) -> Ordering {
        self.score
            .cmp(&other.score)
            .then_with(|| paths::natural_cmp(&self.path, &other.path))
            .then_with(|| self.path.cmp(&other.path))
            .then(self.order.cmp(&other.order))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Ranked) -> bool {
        self.cmp_rank(other) == Ordering::Equal
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Ranked) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ranked {
    fn cmp(&self, other: &Ranked) -> Ordering {
        self.cmp_rank(other)
    }
}

fn is_image(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
}

/// `projects.searchEntries`: the `limit` best files and folders for `query`, best first.
pub fn search_entries(input: &EntriesInput, server_cwd: &Path) -> Result<Value, Value> {
    let root = normalize_root(&input.cwd, server_cwd)
        .map_err(search_error("ProjectSearchEntriesError", &input.cwd, &input.query, input.limit, "entries"))?;
    let terms = terms(&input.query);
    // A max-heap of the best `limit` so far: its top is the worst kept.
    let mut best: BinaryHeap<Ranked> = BinaryHeap::with_capacity(input.limit + 1);
    let mut matched = 0usize;
    for (order, (path, directory)) in walk(&root).into_iter().enumerate() {
        let wanted = match input.kind.as_deref() {
            Some("file") => !directory,
            Some("directory") => directory,
            _ => true,
        };
        if !wanted || (input.image_only && (directory || !is_image(&path))) {
            continue;
        }
        let candidate = Candidate::new(&if directory { format!("{path}/") } else { path.clone() });
        let Some(score) = score(&terms, &candidate) else { continue };
        matched += 1;
        let ranked = Ranked { score, path, directory, order };
        if best.len() < input.limit {
            best.push(ranked);
        } else if best.peek().is_some_and(|worst| ranked < *worst) {
            best.pop();
            best.push(ranked);
        }
    }
    let entries: Vec<Value> = best
        .into_sorted_vec()
        .into_iter()
        .map(|r| json!({ "path": r.path, "kind": if r.directory { "directory" } else { "file" } }))
        .collect();
    Ok(json!({ "entries": entries, "truncated": matched > input.limit }))
}

// ---- Find in files ----

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The pattern source to search with, and why the query was taken literally when it is not a
/// regex.
fn pattern(input: &ContentsInput) -> (String, Option<String>) {
    let literal = regex::escape(&input.query);
    if !input.use_regex {
        return (literal, None);
    }
    match RegexBuilder::new(&input.query).build() {
        Ok(_) => (input.query.clone(), None),
        Err(error) => {
            let text = error.to_string();
            let reason = text.lines().find_map(|line| line.strip_prefix("error: ")).unwrap_or("Invalid regex").to_owned();
            (literal, Some(reason))
        }
    }
}

/// The matching lines of one file, at most `CONTENT_MAX_MATCHES_PER_FILE`, and whether more
/// were left out.
fn file_matches(path: &str, text: &str, regex: &Regex, whole_word: bool) -> (Vec<Value>, bool) {
    let mut found = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let mut ranges = regex
            .find_iter(line)
            .filter(|m| !m.is_empty())
            .filter(|m| {
                !whole_word
                    || (!line[..m.start()].chars().next_back().is_some_and(is_word_char)
                        && !line[m.end()..].chars().next().is_some_and(is_word_char))
            })
            .peekable();
        if ranges.peek().is_none() {
            continue;
        }
        if found.len() == CONTENT_MAX_MATCHES_PER_FILE {
            return (found, true);
        }
        // Cut at 512 UTF-16 units, never inside a surrogate pair.
        let mut units = 0;
        let cut = line
            .char_indices()
            .find(|(_, c)| {
                units += c.len_utf16();
                units > CONTENT_LINE_MAX_LENGTH
            })
            .map_or(line.len(), |(at, _)| at);
        let content = &line[..cut];
        let shown = utf16_len(content);
        let ranges: Vec<Value> = ranges
            .map(|m| (utf16_len(&line[..m.start()]), utf16_len(&line[..m.end()])))
            .filter(|&(start, _)| start < shown)
            .map(|(start, end)| json!({ "start": start, "end": end.min(shown) }))
            .collect();
        found.push(json!({ "path": path, "lineNumber": index + 1, "lineContent": content, "matchRanges": ranges }));
    }
    (found, false)
}

/// `projects.searchContents`: lines matching `query`, in path order, at most 100 per file,
/// with match ranges in UTF-16 units of the (cut) line. Files are searched on all cores and
/// the search stops once more than `limit` lines matched.
pub fn search_contents(input: &ContentsInput, server_cwd: &Path) -> Result<Value, Value> {
    let root = normalize_root(&input.cwd, server_cwd)
        .map_err(search_error("ProjectSearchContentsError", &input.cwd, &input.query, input.limit, "contents"))?;
    let (source, fallback) = pattern(input);
    let regex = RegexBuilder::new(&source).case_insensitive(!input.case_sensitive).build().expect("checked pattern");
    // Bytes first: most files do not match and are never decoded.
    let quick = regex::bytes::RegexBuilder::new(&source).case_insensitive(!input.case_sensitive).build().expect("checked pattern");
    let found = Mutex::new(Vec::<(String, Vec<Value>)>::new());
    let count = AtomicUsize::new(0);
    let file_capped = AtomicBool::new(false);
    walker(&root).run(|| {
        let (root, regex, quick, found, count, file_capped) = (&root, &regex, &quick, &found, &count, &file_capped);
        Box::new(move |item| {
            if count.load(AtomicOrdering::Relaxed) > input.limit {
                return ignore::WalkState::Quit;
            }
            let Some(item) = item.ok() else { return ignore::WalkState::Continue };
            let Some((path, false)) = walked(root, &item) else { return ignore::WalkState::Continue };
            if item.metadata().is_ok_and(|meta| meta.len() <= CONTENT_MAX_FILE_BYTES) {
                if let Ok(bytes) = fs::read(item.path()) {
                    if !bytes.contains(&0) && quick.is_match(&bytes) {
                        let (lines, capped) = file_matches(&path, &String::from_utf8_lossy(&bytes), regex, input.whole_word);
                        if capped {
                            file_capped.store(true, AtomicOrdering::Relaxed);
                        }
                        if !lines.is_empty() {
                            count.fetch_add(lines.len(), AtomicOrdering::Relaxed);
                            found.lock().unwrap().push((path, lines));
                        }
                    }
                }
            }
            ignore::WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap();
    found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut matches: Vec<Value> = found.into_iter().flat_map(|(_, lines)| lines).collect();
    let truncated = matches.len() > input.limit || file_capped.into_inner();
    matches.truncate(input.limit);
    let mut value = json!({ "matches": matches, "truncated": truncated });
    if let Some(reason) = fallback {
        value["regexFallbackError"] = json!(reason);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn rank(query: &str, files: &[&str]) -> Vec<String> {
        let terms = terms(query);
        let mut scored: Vec<(i64, &str)> = files.iter().filter_map(|f| score(&terms, &Candidate::new(f)).map(|s| (s, *f))).collect();
        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| paths::natural_cmp(a.1, b.1)));
        scored.into_iter().map(|(_, f)| f.to_owned()).collect()
    }

    #[test]
    fn ranks_like_the_source_app() {
        // Exact name first, then a name prefix, then a name hit, then a path-only match.
        let files = ["src/main.rs", "src/main_window.rs", "docs/domain.md", "mx/a/i/n.rs", "app/remain.ts"];
        assert_eq!(rank("main", &files), ["src/main.rs", "src/main_window.rs", "app/remain.ts", "docs/domain.md", "mx/a/i/n.rs"]);
        assert_eq!(rank("env", &[".env", "src/environment.ts"]), [".env", "src/environment.ts"]);
        // Every term must match; `./` and case do not matter.
        assert_eq!(rank("SRC ./main.rs", &files), ["src/main.rs", "src/main_window.rs"]);
        // `-` finds `_`, ranked after a literal match.
        assert_eq!(rank("main-window", &["src/main_window.rs", "src/main-window.rs"]), ["src/main-window.rs", "src/main_window.rs"]);
        assert_eq!(rank("ς", &["ΟΔΟΣ.md"]), ["ΟΔΟΣ.md"]);
    }

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::create_dir_all(root.join("src/ui")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target/\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {\n    let main_value = 1; // Main\r\n}\n").unwrap();
        fs::write(root.join("src/ui/logo.png"), "png").unwrap();
        fs::write(root.join("src/chào.txt"), format!("😀 xin chào\n{}main\n", "x".repeat(600))).unwrap();
        fs::write(root.join("target/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("data.bin"), b"main\0").unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap();
        (dir, root)
    }

    #[test]
    fn searches_entries_with_kind_image_and_limit() {
        let (_dir, root) = project();
        let search = |query: &str, limit: usize, kind: Option<&str>, image_only: bool| {
            let input = EntriesInput { cwd: paths::text(&root), query: query.into(), limit, kind: kind.map(Into::into), image_only };
            search_entries(&input, &root).unwrap()
        };
        assert_eq!(search("main", 10, None, false), json!({ "entries": [{ "path": "src/main.rs", "kind": "file" }], "truncated": false }));
        assert_eq!(search("ui", 10, Some("directory"), false)["entries"], json!([{ "path": "src/ui", "kind": "directory" }]));
        assert_eq!(search("", 10, None, true)["entries"], json!([{ "path": "src/ui/logo.png", "kind": "file" }]));
        let first = search("", 2, None, false);
        assert_eq!((first["entries"].as_array().unwrap().len(), &first["truncated"]), (2, &json!(true)));
        let missing = search_entries(&EntriesInput { cwd: "/no/such".into(), query: "x".into(), limit: 1, kind: None, image_only: false }, &root).unwrap_err();
        assert_eq!((missing["_tag"].as_str(), missing["failure"].as_str(), &missing["queryLength"]), (Some("ProjectSearchEntriesError"), Some("workspace_root_not_found"), &json!(1)));
    }

    #[test]
    fn searches_contents_with_case_word_regex_and_utf16_ranges() {
        let (_dir, root) = project();
        let search = |query: &str, case_sensitive: bool, whole_word: bool, use_regex: bool, limit: usize| {
            let input = ContentsInput { cwd: paths::text(&root), query: query.into(), limit, case_sensitive, whole_word, use_regex };
            search_contents(&input, &root).unwrap()
        };
        let all = search("main", false, false, false, 50);
        let found: Vec<(String, u64)> = all["matches"].as_array().unwrap().iter().map(|m| (m["path"].as_str().unwrap().to_owned(), m["lineNumber"].as_u64().unwrap())).collect();
        // Ignored and binary files are skipped; a match past the cut line still counts.
        assert_eq!(found, [("src/chào.txt".to_owned(), 2), ("src/main.rs".to_owned(), 1), ("src/main.rs".to_owned(), 2)]);
        let long = &all["matches"][0];
        assert_eq!((long["lineContent"].as_str().unwrap().len(), &long["matchRanges"]), (512, &json!([])));
        assert_eq!(all["matches"][2]["lineContent"], "    let main_value = 1; // Main");
        assert_eq!(all["matches"][2]["matchRanges"], json!([{ "start": 8, "end": 12 }, { "start": 27, "end": 31 }]));
        assert_eq!(search("Main", true, false, false, 50)["matches"].as_array().unwrap().len(), 1);
        let words = search("main", false, true, false, 50);
        // `xxxmain` is not the word `main`.
        assert_eq!(words["matches"].as_array().unwrap().len(), 2);
        assert_eq!(words["matches"][1]["matchRanges"], json!([{ "start": 27, "end": 31 }]));
        // Ranges count UTF-16 units: the emoji is two.
        assert_eq!(search("chào", false, false, false, 50)["matches"][0]["matchRanges"], json!([{ "start": 7, "end": 11 }]));
        assert_eq!(search("ma.n\\(", false, false, true, 50)["matches"].as_array().unwrap().len(), 1);
        let invalid = search("main(", false, false, true, 50);
        assert_eq!((invalid["matches"].as_array().unwrap().len(), invalid["regexFallbackError"].is_string()), (1, true));
        let limited = search("main", false, false, false, 1);
        assert_eq!((limited["matches"].as_array().unwrap().len(), &limited["truncated"]), (1, &json!(true)));
    }
}
