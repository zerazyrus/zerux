//! Claude Code's settings files, which users edit by hand: read as Claude reads them, with
//! comments and trailing commas.

use std::path::{Path, PathBuf};

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    User,
    Project,
    Local,
    Managed,
}

/// Where the administrator of this computer puts settings and skills.
pub fn managed_folder() -> &'static Path {
    Path::new(if cfg!(target_os = "macos") { "/Library/Application Support/ClaudeCode" } else { "/etc/claude-code" })
}

/// The settings files for a session in `cwd`, the one with the last word last.
pub fn settings(config: &Path, cwd: Option<&Path>) -> Vec<(Source, PathBuf)> {
    let mut files = vec![(Source::User, config.join("settings.json"))];
    if let Some(cwd) = cwd {
        files.push((Source::Project, cwd.join(".claude/settings.json")));
        files.push((Source::Local, cwd.join(".claude/settings.local.json")));
        if let Some(root) = repository(cwd).filter(|root| root != cwd) {
            files.push((Source::Local, root.join(".claude/settings.local.json")));
        }
    }
    files.push((Source::Managed, managed_folder().join("managed-settings.json")));
    files
}

/// The folder with the `.git` that `folder` is in.
pub fn repository(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|folder| folder.join(".git").exists()).map(Path::to_owned)
}

/// The settings in `path`; null when there are none to read.
pub fn read(path: &Path) -> Value {
    std::fs::read_to_string(path).map(|text| parse(&text)).unwrap_or_default()
}

/// JSON with comments and trailing commas.
pub fn parse(text: &str) -> Value {
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text).or_else(|_| serde_json::from_str(&plain(text))).unwrap_or_default()
}

fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '"' => {
                out.push(c);
                while let Some(c) = rest.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(rest.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if rest.peek() == Some(&'/') => while rest.next_if(|c| *c != '\n').is_some() {},
            '/' if rest.peek() == Some(&'*') => {
                rest.next();
                let mut last = ' ';
                for c in rest.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '}' | ']' => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_edited_by_hand_are_read() {
        let text = "// mine\n{ \"a\": \"// not, }\", /* b */ \"b\": [1, 2, ], // end\n}";
        assert_eq!(parse(text), json!({ "a": "// not, }", "b": [1, 2] }));
        assert_eq!(parse("{ broken"), Value::Null);
    }
}
