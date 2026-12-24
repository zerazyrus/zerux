//! A message as its agent gets it: the text with its context, where each attached file is, and the
//! images (for Claude also PDFs) themselves.

use std::fs;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde_json::{Value, json};

use super::{context, document, pdf, store};
use crate::assets::kinds;
use crate::threads::array;
use crate::{State, handoff};

/// What one Claude conversation may hold: below the API's 32 MB a request, with room for the
/// rest, and its 100 pages.
const CLAUDE_BYTES: u64 = 28 * 1024 * 1024;
const CLAUDE_PAGES: u64 = 100;
const CLAUDE_PDF_BYTES: u64 = 20 * 1024 * 1024;

/// A skill named with any currency sign, which the composer takes.
static SKILL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|[\s\x{3001}-\x{303F}\x{FF00}-\x{FFEF}])([*~]*)[\p{Sc}--$]([a-zA-Z0-9][a-zA-Z0-9_-]*(?::[a-zA-Z0-9_-]+)*)").expect("a valid pattern")
});
/// Amounts of money: `€20k`, `€50-100`.
static AMOUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9][0-9_]*([kK]|[mMbBtT]n?|[eE][0-9]+)?(-[0-9][0-9_]*([kK]|[mMbBtT]n?|[eE][0-9]+)?)?$").expect("a valid pattern"));

/// A user's message on its way to an agent, as recorded.
#[derive(Clone, Debug, Default)]
pub struct Prompt {
    message_id: String,
    pub text: String,
    attachments: Vec<Value>,
    records: Vec<Value>,
}

/// The line that tells the agent where an attached file is.
fn line(data_dir: &Path, attachment: &Value) -> String {
    let field = |key: &str| attachment[key].as_str().unwrap_or_default();
    let (kind, name) = (field("type"), field("name"));
    match store::path(data_dir, attachment) {
        Some(path) => {
            let extracted = document::text_of(&path).map(|text| format!(" (text extracted to: {})", text.display())).unwrap_or_default();
            format!("[Attached {kind} \"{name}\" is saved at: {}{extracted}]", path.display())
        }
        None => format!("[Attached {kind} \"{name}\" is unavailable: could not resolve a saved path for attachment '{}'.]", field("id")),
    }
}

/// The same for a file attached to the answer of a question. The UI takes these lines off
/// again to show the answer, so their form is fixed.
pub fn answer_line(data_dir: &Path, attachment: &Value) -> Result<String, String> {
    let name = attachment["name"].as_str().unwrap_or_default();
    let path = store::path(data_dir, attachment).filter(|path| path.is_file()).ok_or_else(|| format!("Attachment '{name}' is no longer available. Attach it again."))?;
    let quoted = |path: &Path| json!(path.to_string_lossy()).to_string();
    let extracted = document::text_of(&path).map(|text| format!(" (text extracted to: {})", quoted(&text))).unwrap_or_default();
    Ok(format!("Attached {} {}: {}{extracted}", attachment["type"].as_str().unwrap_or_default(), json!(name), quoted(&path)))
}

/// Providers refuse an image whose named type is not that of its bytes, and it stays in the
/// conversation: the bytes decide.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

fn is_image(attachment: &Value) -> bool {
    attachment["type"] == "image" && attachment["mimeType"].as_str().is_some_and(store::is_provider_image)
}

fn is_pdf(attachment: &Value) -> bool {
    attachment["type"] == "file" && kinds::bare(attachment["mimeType"].as_str().unwrap_or_default()) == "application/pdf" && attachment["source"]["_tag"] != "pasted-text"
}

fn read_image(data_dir: &Path, attachment: &Value) -> Result<(String, Vec<u8>), String> {
    let name = attachment["name"].as_str().unwrap_or_default();
    let path = store::path(data_dir, attachment).ok_or_else(|| format!("The attached image '{name}' has an invalid id."))?;
    let bytes = fs::read(path).map_err(|error| format!("The attached image '{name}' could not be read: {error}"))?;
    let mime = image_type(&bytes).map_or_else(|| attachment["mimeType"].as_str().unwrap_or_default().to_owned(), str::to_owned);
    Ok((mime, bytes))
}

/// The bytes and pages of a PDF that Claude may be given.
fn read_pdf(data_dir: &Path, attachment: &Value, left: u64) -> Option<(Vec<u8>, u64)> {
    let path = store::path(data_dir, attachment)?;
    if fs::metadata(&path).ok()?.len() > left.min(CLAUDE_PDF_BYTES) {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let pages = pdf::pages(&bytes)?;
    Some((bytes, pages))
}

fn encoded_len(bytes: u64) -> u64 {
    bytes.div_ceil(3) * 4 + 128
}

/// Codex reads only `$name` as a skill.
fn codex_skills(text: &str) -> String {
    let replaced = SKILL.replace_all(text, |found: &regex::Captures<'_>| {
        let name = &found[3];
        let end = found.get(0).map_or(0, |whole| whole.end());
        let is_end = text[end..].chars().next().is_none_or(|next| next.is_whitespace() || !(next.is_alphanumeric() || matches!(next, '/' | '\\' | '$' | '@' | '=' | '&')));
        if is_end && name.contains(|c: char| c.is_ascii_alphabetic()) && !AMOUNT.is_match(name) {
            format!("{}{}${name}", &found[1], &found[2])
        } else {
            found[0].to_owned()
        }
    });
    replaced.into_owned()
}

/// What a Claude conversation still has room for.
struct Room {
    bytes: u64,
    pages: u64,
}

impl Room {
    /// After the messages of the thread, but for `message_id`. The conversation carries their
    /// images and PDFs with every request.
    fn left(state: &State, thread_id: &str, message_id: &str) -> Room {
        let mut room = Room { bytes: CLAUDE_BYTES, pages: CLAUDE_PAGES };
        let Ok(Some((projection, _))) = state.projects.store.thread(thread_id) else { return room };
        let data_dir = &state.options.data_dir;
        let sent = array(&projection, "messages").iter().chain(array(&projection, "visibleTurnItems").iter().filter(|row| row["visibility"] == "inherited").map(|row| &row["item"]));
        for attachment in sent.filter(|message| message["id"] != message_id).flat_map(|message| array(message, "attachments")) {
            if is_image(attachment) {
                room.bytes = room.bytes.saturating_sub(encoded_len(attachment["sizeBytes"].as_u64().unwrap_or(0)));
            } else if is_pdf(attachment) {
                if let Some((bytes, pages)) = read_pdf(data_dir, attachment, CLAUDE_PDF_BYTES) {
                    room.bytes = room.bytes.saturating_sub(encoded_len(bytes.len() as u64));
                    room.pages = room.pages.saturating_sub(pages);
                }
            }
        }
        room
    }

    fn take(&mut self, bytes: usize, pages: u64) -> bool {
        let size = encoded_len(bytes as u64);
        let fits = size <= self.bytes && pages <= self.pages;
        if fits {
            self.bytes -= size;
            self.pages -= pages;
        }
        fits
    }
}

impl Prompt {
    /// Of a message record, or the item that shows it.
    pub fn of(message: &Value) -> Prompt {
        Prompt {
            message_id: message["id"].as_str().unwrap_or_default().to_owned(),
            text: crate::scheduled::prompt_text(message),
            attachments: array(message, "attachments").to_vec(),
            records: array(&message["context"], "records").to_vec(),
        }
    }

    /// The text with its context, then a line for each attached file.
    fn text(&self, state: &State, tidy: fn(&str) -> String) -> String {
        let conversation = |thread_id: &str| handoff::conversation(state, thread_id);
        let text = tidy(&context::render(&self.text, &self.records, &conversation));
        let lines = self.attachments.iter().map(|attachment| line(&state.options.data_dir, attachment));
        [text].into_iter().chain(lines).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// The input items of a Codex turn. `around` puts what else the agent is told to the text.
    pub async fn codex(&self, state: &Arc<State>, around: impl FnOnce(&str) -> String) -> Result<Value, String> {
        let (prompt, state) = (self.clone(), Arc::clone(state));
        let read = move || {
            let mut items = vec![json!({ "type": "text", "text": prompt.text(&state, codex_skills), "text_elements": [] })];
            for attachment in prompt.attachments.iter().filter(|attachment| is_image(attachment)) {
                let (mime, bytes) = read_image(&state.options.data_dir, attachment)?;
                items.push(json!({ "type": "image", "url": format!("data:{mime};base64,{}", STANDARD.encode(bytes)) }));
            }
            Ok::<_, String>(items)
        };
        let mut items = tokio::task::spawn_blocking(read).await.map_err(|error| error.to_string())??;
        let text = around(items[0]["text"].as_str().unwrap_or_default());
        items[0]["text"] = json!(text);
        Ok(Value::Array(items))
    }

    pub fn has_files(&self) -> bool {
        !self.attachments.is_empty()
    }

    /// The content blocks of an ACP prompt. An agent that takes no images reads them from their
    /// paths.
    pub async fn acp(&self, state: &Arc<State>, images: bool, around: impl FnOnce(&str) -> String) -> Result<Value, String> {
        let (prompt, state) = (self.clone(), Arc::clone(state));
        let read = move || {
            let mut blocks = Vec::new();
            for attachment in prompt.attachments.iter().filter(|attachment| images && is_image(attachment)) {
                let (mime, bytes) = read_image(&state.options.data_dir, attachment)?;
                blocks.push(json!({ "type": "image", "mimeType": mime, "data": STANDARD.encode(bytes) }));
            }
            Ok::<_, String>((prompt.text(&state, str::to_owned), blocks))
        };
        let (text, blocks) = tokio::task::spawn_blocking(read).await.map_err(|error| error.to_string())??;
        Ok([json!({ "type": "text", "text": around(&text) })].into_iter().chain(blocks).collect())
    }

    /// The content blocks of a Claude message in `thread_id`; `is_new` when Claude's
    /// conversation holds nothing of the thread yet. What does not fit is left to be read from
    /// its path.
    pub async fn claude(&self, state: &Arc<State>, thread_id: &str, is_new: bool, around: impl FnOnce(&str) -> String) -> Result<Value, String> {
        let (prompt, state, thread_id) = (self.clone(), Arc::clone(state), thread_id.to_owned());
        let read = move || {
            let data_dir = &state.options.data_dir;
            let text = prompt.text(&state, str::to_owned);
            let mut blocks = Vec::new();
            if !prompt.attachments.is_empty() {
                let mut room = if is_new { Room { bytes: CLAUDE_BYTES, pages: CLAUDE_PAGES } } else { Room::left(&state, &thread_id, &prompt.message_id) };
                room.bytes = room.bytes.saturating_sub(text.len() as u64);
                // Images first: a PDF gets the room they leave.
                let source = |mime: &str, bytes: &[u8]| json!({ "type": "base64", "media_type": mime, "data": STANDARD.encode(bytes) });
                for (index, attachment) in prompt.attachments.iter().enumerate().filter(|(_, attachment)| is_image(attachment)) {
                    let (mime, bytes) = read_image(data_dir, attachment)?;
                    if room.take(bytes.len(), 0) {
                        blocks.push((index, json!({ "type": "image", "source": source(&mime, &bytes) })));
                    }
                }
                for (index, attachment) in prompt.attachments.iter().enumerate().filter(|(_, attachment)| is_pdf(attachment)) {
                    let Some((bytes, pages)) = read_pdf(data_dir, attachment, room.bytes / 4 * 3) else { continue };
                    if room.take(bytes.len(), pages) {
                        blocks.push((index, json!({ "type": "document", "source": source("application/pdf", &bytes) })));
                    }
                }
                blocks.sort_by_key(|(index, _)| *index);
            }
            Ok::<_, String>((text, blocks.into_iter().map(|(_, block)| block).collect::<Vec<_>>()))
        };
        let (text, mut blocks) = tokio::task::spawn_blocking(read).await.map_err(|error| error.to_string())??;
        blocks.push(json!({ "type": "text", "text": around(&text) }));
        Ok(Value::Array(blocks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_gets_skills_by_dollar() {
        assert_eq!(codex_skills("€review this, **£a:b** €fix."), "$review this, **$a:b** $fix.");
        for same in ["$review", "costs €20k or €50-100", "a€review", "€a/b", "€ x"] {
            assert_eq!(codex_skills(same), same);
        }
    }

    #[test]
    fn the_bytes_say_what_an_image_is() {
        assert_eq!((image_type(b"\xff\xd8\xff\xe0"), image_type(b"GIF89a.."), image_type(b"RIFF1234WEBPVP8"), image_type(b"<svg")), (Some("image/jpeg"), Some("image/gif"), Some("image/webp"), None));
    }
}
