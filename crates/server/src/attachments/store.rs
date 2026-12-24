//! Where attachments are kept: `attachments/<id>.<extension>` in the data folder. An id names
//! its thread (`pending` until the message is sent) and, for a file, its extension, so a file
//! is found by its id alone and never by a name the client gives.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde_json::Value;

use crate::State;
use crate::assets::kinds;
use crate::mcp_apps::page::OUTPUT_KEY;
use crate::threads::{array, new_id};

pub const PENDING: &str = "pending";
const PENDING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const PART_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const MAX_SEGMENT: usize = 80;
const IMAGE_EXTENSIONS: &[&str] = &["avif", "bmp", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "svg", "tiff", "webp", "bin"];

static ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^([a-z0-9_]+(?:-[a-z0-9_]+)*)-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?:-([a-z0-9]{1,10}))?$").expect("a valid pattern")
});

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("attachments")
}

/// The image types agents take.
pub fn is_provider_image(mime: &str) -> bool {
    matches!(mime.to_lowercase().as_str(), "image/gif" | "image/jpeg" | "image/png" | "image/webp")
}

/// The part of an id that names its thread.
pub fn id_segment(id: &str) -> Option<String> {
    Some(ID.captures(id)?[1].to_lowercase())
}

pub fn id_extension(id: &str) -> Option<String> {
    Some(ID.captures(id)?.get(2)?.as_str().to_lowercase())
}

pub fn thread_segment(thread_id: &str) -> Option<String> {
    let plain = thread_id.trim().to_lowercase();
    let mut segment = String::new();
    for c in plain.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' };
        if c != '-' || !segment.ends_with('-') {
            segment.push(c);
        }
    }
    let mut segment = segment.trim_matches(['-', '_']).to_owned();
    segment.truncate(MAX_SEGMENT);
    let segment = segment.trim_end_matches(['-', '_']);
    match segment {
        "" => None,
        PENDING => Some("_pending".to_owned()),
        _ => Some(segment.to_owned()),
    }
}

/// An id of thread `segment`; a file's carries its extension.
pub fn make_id(segment: &str, extension: Option<&str>) -> String {
    let suffix = extension.map(|extension| format!("-{extension}")).unwrap_or_default();
    format!("{segment}-{}{suffix}", new_id())
}

/// The extension a file is kept under. `.part` marks an unfinished upload.
pub fn file_extension(name: &str) -> String {
    let extension = kinds::extension(Path::new(name));
    let is_plain = (1..=10).contains(&extension.len()) && extension.chars().all(|c| c.is_ascii_alphanumeric());
    if is_plain && extension != "part" { extension } else { "bin".to_owned() }
}

pub fn image_extension(mime: &str, name: &str) -> String {
    let known = match mime.to_lowercase().as_str() {
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "image/webp" => "webp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let extension = kinds::extension(Path::new(name.trim()));
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) { extension } else { "bin".to_owned() }
}

/// Where a message's attachment is kept. None for a kind this server does not store, or an id
/// that is none.
pub fn path(data_dir: &Path, attachment: &Value) -> Option<PathBuf> {
    let text = |key: &str| attachment[key].as_str().unwrap_or_default();
    let id = text("id");
    let extension = match text("type") {
        "image" => image_extension(text("mimeType"), text("name")),
        "file" => file_extension(text("name")),
        _ => return None,
    };
    ID.is_match(id).then(|| folder(data_dir).join(format!("{id}.{extension}")))
}

/// The stored file of attachment `id`.
pub fn find(data_dir: &Path, id: &str) -> Option<PathBuf> {
    if !ID.is_match(id) {
        return None;
    }
    let named = |extension: &str| Some(folder(data_dir).join(format!("{id}.{extension}"))).filter(|path| path.is_file());
    match id_extension(id) {
        Some(extension) => named(&extension),
        None => IMAGE_EXTENSIONS.iter().find_map(|extension| named(extension)),
    }
}

/// The text of a document, kept beside it for the agent (see [`super::document`]).
pub fn text_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".txt");
    name.into()
}

pub fn remove(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(text_path(path));
}

/// Removes an upload that was not sent. One that was belongs to its thread and stays.
pub fn delete_pending(data_dir: &Path, id: &str) {
    if id_segment(id).as_deref() == Some(PENDING) {
        find(data_dir, id).iter().for_each(|path| remove(path));
    }
}

/// Removes uploads nobody sent within a day, and unfinished ones after an hour.
pub fn sweep(data_dir: &Path) {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder(data_dir)).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_part = name.ends_with(".part");
        let id = name.split('.').next().unwrap_or_default();
        if !is_part && id_segment(id).as_deref() != Some(PENDING) {
            continue;
        }
        let age = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|modified| now.duration_since(modified).ok());
        if age.is_some_and(|age| age > if is_part { PART_MAX_AGE } else { PENDING_MAX_AGE }) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The attachments the thread's messages and answers hold, and the pages of its MCP apps.
pub fn of_thread(projection: &Value) -> HashSet<String> {
    let messages = array(projection, "messages").iter().flat_map(|message| array(message, "attachments"));
    let answers = array(projection, "turnItems").iter().filter_map(|item| item["questionAnswer"]["attachmentsByQuestionId"].as_object());
    let answers = answers.flat_map(|by_question| by_question.values().filter_map(Value::as_array).flatten());
    let pages = array(projection, "turnItems").iter().map(|item| &item["output"][OUTPUT_KEY]["attachmentId"]);
    messages.chain(answers).map(|attachment| &attachment["id"]).chain(pages).filter_map(|id| id.as_str().map(str::to_owned)).collect()
}

/// Removes the files of `ids`, but for those a thread that is left still shows: a fork keeps
/// its source's messages.
pub fn release(state: &State, ids: impl IntoIterator<Item = String>) {
    for id in ids {
        let Some(path) = find(&state.options.data_dir, &id) else { continue };
        match state.projects.store.is_mentioned(&id) {
            Ok(false) => remove(&path),
            Ok(true) => {}
            Err(error) => eprintln!("[attachments] {id}: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ids_name_their_thread_and_extension() {
        let id = make_id("my-thread", Some("pdf"));
        assert_eq!((id_segment(&id).as_deref(), id_extension(&id).as_deref()), (Some("my-thread"), Some("pdf")));
        assert_eq!(id_extension(&make_id(PENDING, None)), None);
        for bad in ["", "x", "../x", "pending-1", &format!("{id}/../../y"), &format!("{id}.png")] {
            assert_eq!(id_segment(bad), None, "{bad}");
        }
        assert_eq!(thread_segment(" Đ/Thread:1_ ").as_deref(), Some("thread-1"));
        assert_eq!((thread_segment("pending").as_deref(), thread_segment("--")), (Some("_pending"), None));
    }

    #[test]
    fn extensions_are_the_servers_choice() {
        assert_eq!((file_extension("a.PDF"), file_extension("a.part"), file_extension("a.t t"), file_extension("a")), ("pdf".into(), "bin".into(), "bin".into(), "bin".into()));
        assert_eq!((image_extension("image/JPG", "x.png"), image_extension("image/x", "a.html")), ("jpg".into(), "bin".into()));
        assert_eq!(path(Path::new("/d"), &json!({ "type": "file", "id": "../../x", "name": "a.txt" })), None);
    }
}
