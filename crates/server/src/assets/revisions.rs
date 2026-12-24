//! Tells an unchanged HTML preview from an edited one. A page's revision covers the page and the
//! files it asked for, so an edit elsewhere in the project does not reload it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::access;

const MAX_PAGES: usize = 64;
const MAX_FILES: usize = 256;

struct Page {
    version: u64,
    /// What each file looked like when last compared; None while it is missing.
    files: HashMap<PathBuf, Option<String>>,
    /// It loads more files than are followed, so no revision speaks for it.
    overflowed: bool,
    used: u64,
}

#[derive(Default)]
struct Pages {
    pages: HashMap<PathBuf, Page>,
    /// One count for all pages, so a page followed again never repeats a revision.
    count: u64,
}

/// Followed pages, by the page's path.
pub struct Revisions {
    process: String,
    pages: Mutex<Pages>,
}

fn look(path: &Path) -> Option<String> {
    std::fs::metadata(path).ok().map(|meta| access::revision(&meta))
}

impl Page {
    /// Notes what `path` looks like now; true when that changed.
    fn note(&mut self, path: PathBuf, seen: Option<String>) -> bool {
        if self.overflowed {
            return false;
        }
        if !self.files.contains_key(&path) && self.files.len() >= MAX_FILES {
            self.overflowed = true;
            self.files.clear();
            return false;
        }
        self.files.insert(path, seen.clone()).is_some_and(|before| before != seen)
    }
}

impl Revisions {
    pub fn new() -> Revisions {
        // Pages are forgotten on restart, so an earlier process's revisions must not match.
        Revisions { process: crate::threads::new_id(), pages: Mutex::default() }
    }

    /// The page's revision; None when it cannot be followed, and the UI then reloads it on any
    /// change of the project.
    pub fn of(&self, page: &Path) -> Option<String> {
        let mut state = self.pages.lock().unwrap_or_else(|p| p.into_inner());
        state.count += 1;
        let count = state.count;
        let entry = state.pages.entry(page.to_path_buf()).or_insert_with(|| Page { version: count, files: HashMap::new(), overflowed: false, used: count });
        entry.used = count;
        let mut files: Vec<PathBuf> = entry.files.keys().cloned().collect();
        if !entry.files.contains_key(page) {
            files.push(page.to_path_buf());
        }
        let changed = files.into_iter().fold(false, |changed, file| {
            let seen = look(&file);
            entry.note(file, seen) || changed
        });
        if changed {
            entry.version = count;
        }
        let revision = (!entry.overflowed).then(|| format!("{}:{}", self.process, entry.version));
        if state.pages.len() > MAX_PAGES {
            let oldest = state.pages.iter().min_by_key(|(_, page)| page.used).map(|(path, _)| path.clone());
            oldest.and_then(|path| state.pages.remove(&path));
        }
        revision
    }

    /// Records `file`, found or not, as part of `page`, which asked for it.
    pub fn observe(&self, page: &Path, file: PathBuf) {
        let mut state = self.pages.lock().unwrap_or_else(|p| p.into_inner());
        state.count += 1;
        let count = state.count;
        if let Some(entry) = state.pages.get_mut(page) {
            let seen = look(&file);
            if entry.note(file, seen) {
                entry.version = count;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_page_changes_with_the_files_it_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        fs::write(file("index.html"), "1").unwrap();
        fs::write(file("a.css"), "1").unwrap();
        let revisions = Revisions::new();
        let page = file("index.html");
        let first = revisions.of(&page);
        assert!(first.is_some());
        fs::write(file("a.css"), "22").unwrap();
        assert_eq!(revisions.of(&page), first);

        revisions.observe(&page, file("a.css"));
        revisions.observe(&page, file("missing.js"));
        assert_eq!(revisions.of(&page), first);
        fs::write(file("a.css"), "333").unwrap();
        let second = revisions.of(&page);
        assert_ne!(second, first);
        fs::write(file("missing.js"), "").unwrap();
        assert_ne!(revisions.of(&page), second);
    }
}
