//! `filesystem.*`: the folder picker of "Add project" and the metadata of paths the UI shows.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::paths::{self, expand_home, resolve};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseInput {
    pub partial_path: String,
    #[serde(default)]
    pub cwd: Option<String>,
}

fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
        || path.starts_with("\\\\")
}

fn is_explicit_relative(path: &str) -> bool {
    matches!(path, "." | "..") || ["./", "../", ".\\", "..\\"].iter().any(|prefix| path.starts_with(prefix))
}

/// Folders whose names start with what was typed after the last separator: hidden ones only when
/// asked for, links followed to folders, sorted naturally.
pub fn browse(input: &BrowseInput, server_cwd: &Path) -> Result<Value, Value> {
    let fail = |failure: &str, extra: Value| {
        let cwd = input.cwd.as_ref().map(|cwd| format!(" from '{cwd}'")).unwrap_or_default();
        let mut error = json!({
            "_tag": "FilesystemBrowseError",
            "partialPath": input.partial_path,
            "failure": failure,
            "message": format!("Failed to browse filesystem path '{}'{cwd}.", input.partial_path),
        });
        if let Some(cwd) = &input.cwd {
            error["cwd"] = json!(cwd);
        }
        for (key, value) in extra.as_object().into_iter().flatten() {
            error[key] = value.clone();
        }
        error
    };
    let partial = input.partial_path.as_str();
    if !cfg!(windows) && is_windows_absolute(partial) {
        return Err(fail("windows_path_unsupported", json!({ "platform": std::env::consts::OS })));
    }
    let target = if !is_explicit_relative(partial) {
        resolve(server_cwd, &expand_home(partial))
    } else {
        let Some(cwd) = input.cwd.as_deref().filter(|cwd| !cwd.is_empty()) else {
            return Err(fail("current_project_required", json!({})));
        };
        resolve(&resolve(server_cwd, &expand_home(cwd)), Path::new(partial))
    };
    let ends_with_separator = partial.ends_with('/') || partial.ends_with('\\') || partial == "~";
    let (parent, prefix) = if ends_with_separator {
        (target.clone(), String::new())
    } else {
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        (target.parent().map(Path::to_path_buf).unwrap_or_else(|| target.clone()), name)
    };
    let dir = match fs::read_dir(&parent) {
        Ok(dir) => Some(dir),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => None,
        Err(error) => {
            let mut extra = json!({ "parentPath": paths::text(&parent) });
            if error.kind() == io::ErrorKind::NotFound {
                extra["pathMissing"] = json!(true);
            }
            return Err(fail("read_directory_failed", extra));
        }
    };
    let show_hidden = ends_with_separator || prefix.starts_with('.');
    let lower_prefix = prefix.to_lowercase();
    let mut entries: Vec<(String, String)> = Vec::new();
    for entry in dir.into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Project roots are trimmed, so a trailing-space folder would add a different path.
        if !name.to_lowercase().starts_with(&lower_prefix) || (!show_hidden && name.starts_with('.')) || name.trim_end() != name {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        let full = parent.join(&name);
        let is_dir = kind.is_dir() || (kind.is_symlink() && fs::metadata(&full).is_ok_and(|meta| meta.is_dir()));
        if is_dir {
            entries.push((name, paths::text(&full)));
        }
    }
    entries.sort_by(|a, b| paths::natural_cmp(&a.0, &b.0));
    let entries: Vec<Value> = entries.into_iter().map(|(name, full)| json!({ "name": name, "fullPath": full })).collect();
    Ok(json!({ "parentPath": paths::text(&parent), "entries": entries }))
}

/// What a file's first bytes say it is, for files without an extension.
pub fn header_mime_type(bytes: &[u8]) -> Option<&'static str> {
    let starts = |signature: &[u8], offset: usize| bytes.get(offset..offset + signature.len()) == Some(signature);
    if starts(b"\x89PNG\r\n\x1a\n", 0) {
        return Some("image/png");
    }
    if starts(&[0xff, 0xd8, 0xff], 0) {
        return Some("image/jpeg");
    }
    if starts(b"GIF87a", 0) || starts(b"GIF89a", 0) {
        return Some("image/gif");
    }
    if starts(b"RIFF", 0) && starts(b"WEBP", 8) {
        return Some("image/webp");
    }
    if starts(b"PK\x03\x04", 0) || starts(b"PK\x05\x06", 0) {
        return Some("application/zip");
    }
    if starts(b"%PDF-", 0) {
        return Some("application/pdf");
    }
    if starts(b"SQLite format 3\0", 0) {
        return Some("application/vnd.sqlite3");
    }
    let header = String::from_utf8_lossy(bytes);
    let first = header.split('\n').next().unwrap_or("").trim_end_matches('\r');
    let shebang = first.strip_prefix("#!")?.trim_start_matches([' ', '\t']);
    let (command, args) = shebang.split_once([' ', '\t']).unwrap_or((shebang, ""));
    let mut interpreter = command.rsplit('/').next().unwrap_or(command).to_owned();
    if interpreter == "env" {
        // env runs its first operand; options and NAME=value come before it.
        let words: Vec<String> = args.split_whitespace().map(|word| word.replace(['"', '\''], "")).collect();
        let mut program = "";
        for word in &words {
            let word = word.strip_prefix("-S").or_else(|| word.strip_prefix("--split-string=")).filter(|w| !w.is_empty()).unwrap_or(word);
            if word.starts_with('-') || word.contains('=') {
                continue;
            }
            program = word;
            break;
        }
        interpreter = program.rsplit('/').next().unwrap_or(program).to_owned();
    }
    let base = interpreter.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    match base {
        "python" => Some("text/x-python"),
        "node" | "nodejs" => Some("text/javascript"),
        "ruby" => Some("text/x-ruby"),
        "sh" | "bash" | "zsh" | "fish" | "ash" | "dash" | "ksh" | "mksh" => Some("text/x-shellscript"),
        _ if interpreter == "ksh88" || interpreter == "ksh93" => Some("text/x-shellscript"),
        _ => None,
    }
}

/// Kind and size of each absolute path; None for relative, missing, or the server's own files.
pub fn metadata(paths_in: &[String], data_dir: &Path) -> Value {
    let one = |requested: &str| -> Value {
        let path = expand_home(requested);
        if !path.is_absolute() || crate::workspace::is_internal(&path, data_dir) {
            return Value::Null;
        }
        let Ok(meta) = fs::metadata(&path) else { return Value::Null };
        if meta.is_dir() {
            return json!({ "kind": "directory" });
        }
        if !meta.is_file() {
            return json!({ "kind": "other" });
        }
        let mut entry = json!({ "kind": "file", "byteLength": meta.len() });
        if path.extension().is_none() && meta.len() > 0 {
            let mut head = Vec::with_capacity(512);
            if fs::File::open(&path).and_then(|file| file.take(512).read_to_end(&mut head)).is_ok() {
                if let Some(mime) = header_mime_type(&head) {
                    entry["mimeType"] = json!(mime);
                }
            }
        }
        entry
    };
    json!({ "entries": paths_in.iter().map(|path| one(path)).collect::<Vec<_>>() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_lists_matching_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        for name in ["app10", "App2", ".hidden", "apple"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        // Windows itself drops the space.
        #[cfg(unix)]
        fs::create_dir(root.join("trail ")).unwrap();
        fs::write(root.join("app-file"), "").unwrap();
        crate::os::symlink(&root.join("apple"), &root.join("app-link")).unwrap();
        let names = |partial: &str| -> Vec<String> {
            let out = browse(&BrowseInput { partial_path: partial.into(), cwd: None }, Path::new("/")).unwrap();
            out["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_owned()).collect()
        };
        let base = paths::text(&root);
        assert_eq!(names(&format!("{base}/app")), ["app-link", "App2", "app10", "apple"]);
        assert_eq!(names(&format!("{base}/")), [".hidden", "app-link", "App2", "app10", "apple"]);
        assert_eq!(names(&format!("{base}/.h")), [".hidden"]);

        let relative = browse(&BrowseInput { partial_path: "./a".into(), cwd: Some(base.clone()) }, Path::new("/")).unwrap();
        assert_eq!(relative["parentPath"], json!(base));
        let missing = browse(&BrowseInput { partial_path: "./a".into(), cwd: None }, Path::new("/")).unwrap_err();
        assert_eq!(missing["failure"], "current_project_required");
        let gone = browse(&BrowseInput { partial_path: format!("{base}/nope/x"), cwd: None }, Path::new("/")).unwrap_err();
        assert_eq!((gone["failure"].as_str(), gone["pathMissing"].as_bool()), (Some("read_directory_failed"), Some(true)));
        if !cfg!(windows) {
            let windows = browse(&BrowseInput { partial_path: "C:\\Users".into(), cwd: None }, Path::new("/")).unwrap_err();
            assert_eq!(windows["failure"], "windows_path_unsupported");
        }
    }

    #[test]
    fn metadata_answers_per_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("script"), "#!/usr/bin/env -S python3 -u\nprint()").unwrap();
        fs::write(root.join("a.txt"), "hello").unwrap();
        let data = root.join("data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("zerux.sqlite"), "").unwrap();
        let ask: Vec<String> = ["script", "a.txt", "", "data/zerux.sqlite", "missing"].iter().map(|n| paths::text(&root.join(n))).chain(["rel".into()]).collect();
        assert_eq!(
            metadata(&ask, &data)["entries"],
            json!([
                { "kind": "file", "byteLength": 36, "mimeType": "text/x-python" },
                { "kind": "file", "byteLength": 5 },
                { "kind": "directory" },
                null,
                null,
                null,
            ])
        );
    }

    #[test]
    fn mime_from_header() {
        assert_eq!(header_mime_type(b"#!/bin/bash\n"), Some("text/x-shellscript"));
        assert_eq!(header_mime_type(b"#!/usr/bin/env node\r\n"), Some("text/javascript"));
        assert_eq!(header_mime_type(b"#!/usr/bin/python3.12\n"), Some("text/x-python"));
        assert_eq!(header_mime_type(b"%PDF-1.7"), Some("application/pdf"));
        assert_eq!(header_mime_type(b"plain"), None);
    }
}
