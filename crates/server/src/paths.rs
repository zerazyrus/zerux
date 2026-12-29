//! Path helpers that behave like Node's `path.resolve` and expand `~`, so paths the UI sends mean
//! the same thing here.

use std::cmp::Ordering;
use std::path::{Component, Path, PathBuf};

/// Replaces `path` whole or not at all: the bytes go to a file beside it, are flushed to disk,
/// then renamed over it, so a crash never leaves half a file.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The `zerux` command that ships beside the running app, which a server on its own lacks.
pub fn own_cli() -> Option<PathBuf> {
    let name = format!("zerux-cli{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe().ok().map(|exe| exe.with_file_name(name)).filter(|path| path.is_file())
}

pub fn home() -> PathBuf {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).filter(|home| !home.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// `~` and `~/rest` name the home folder; anything else is left as written.
pub fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with(std::path::is_separator) => home().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// `path` made absolute against `base` with `.` and `..` folded away, without touching the disk.
pub fn resolve(base: &Path, path: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    for component in base.join(path).components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            // The drive on Windows, then its root.
            Component::Prefix(_) | Component::RootDir => out.push(component),
        }
    }
    out
}

/// A path as git prints it, in the system's own separators.
pub fn native(path: &str) -> String {
    if cfg!(windows) { path.replace('/', "\\") } else { path.to_owned() }
}

/// The path with `/` between its parts, as the UI and git name files of a project.
pub fn slashed(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() }
}

/// Whether a program or file is named by where it is, not only by its name.
pub fn is_path(text: &str) -> bool {
    text.contains(std::path::is_separator)
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Names in the order `Intl.Collator(undefined, { numeric: true })` puts them: case folded
/// first, digit runs compared by value (`file2` before `file10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = chars.next_if(char::is_ascii_digit) {
                        digits.push(c);
                    }
                    digits
                };
                let (x, y) = (take(&mut left), take(&mut right));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let order = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                left.next();
                right.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_like_node() {
        let base = Path::new("/work/app");
        assert_eq!(resolve(base, Path::new("../lib/./x")), PathBuf::from("/work/lib/x"));
        assert_eq!(resolve(base, Path::new("/etc/")), PathBuf::from("/etc"));
        assert_eq!(resolve(base, Path::new("../../../..")), PathBuf::from("/"));
        assert_eq!(expand_home("~"), home());
        assert_eq!(expand_home("~/a"), home().join("a"));
        assert_eq!(expand_home("~a"), PathBuf::from("~a"));
    }

    #[test]
    fn sorts_names_naturally() {
        let mut names = vec!["file10", "File2", "b", "a", "file1", "_x"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["_x", "a", "b", "file1", "File2", "file10"]);
    }
}
