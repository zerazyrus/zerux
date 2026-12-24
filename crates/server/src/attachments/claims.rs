//! Sending a message makes its uploads the thread's own: each is copied under an id that names
//! the thread. The upload itself stays for a retry until the sweep takes it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{prompt, store, upload};
use crate::State;

const MAX_ATTACHMENTS: usize = 100;
const MAX_IMAGE_BYTES: u64 = 80 * 1024 * 1024;

type Command = Map<String, Value>;

/// The copies made for one command. They are removed again unless it was accepted.
#[derive(Default)]
pub struct Claimed(Vec<PathBuf>);

impl Claimed {
    pub fn keep(mut self) {
        self.0.clear();
    }
}

impl Drop for Claimed {
    fn drop(&mut self) {
        self.0.iter().for_each(|path| store::remove(path));
    }
}

/// The size of the stored file. A file above 50 MB is sent with that as its size and its real
/// one beside it, for older clients.
fn size(attachment: &Value) -> Option<u64> {
    attachment["fullSizeBytes"].as_u64().or_else(|| attachment["sizeBytes"].as_u64())
}

fn check_limits(attachments: &[&Value]) -> Result<(), String> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(format!("You can attach up to {MAX_ATTACHMENTS} files per message or question response."));
    }
    let images = attachments.iter().filter(|a| a["type"] == "image" || a["mimeType"].as_str().is_some_and(store::is_provider_image));
    if images.filter_map(|a| a["sizeBytes"].as_u64()).sum::<u64>() > MAX_IMAGE_BYTES {
        return Err("Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once.".to_owned());
    }
    if attachments.iter().map(|a| a["id"].as_str()).collect::<HashSet<_>>().len() != attachments.len() {
        return Err("Duplicate attachment ids are not allowed.".to_owned());
    }
    Ok(())
}

/// Copies the upload `attachment` names into the thread and gives it the copy's id.
fn claim(data_dir: &Path, segment: &str, attachment: &mut Value, claimed: &mut Claimed) -> Result<(), String> {
    let id = attachment["id"].as_str().unwrap_or_default().to_owned();
    let name = attachment["name"].as_str().unwrap_or_default().to_owned();
    let refuse = |reason: &str| format!("Attachment '{name}' cannot be sent: {reason}.");
    if store::id_segment(&id).as_deref() != Some(store::PENDING) {
        return Ok(());
    }
    let current = store::find(data_dir, &id).ok_or_else(|| refuse("attachment not found (removed or expired)"))?;
    let found = fs::metadata(&current).map_err(|_| refuse("attachment not found"))?.len();
    if Some(found) != size(attachment) {
        return Err(refuse("stored size does not match"));
    }
    attachment["name"] = json!(upload::file_name(attachment));
    attachment["mimeType"] = json!(attachment["mimeType"].as_str().unwrap_or_default().to_lowercase());
    attachment["id"] = json!(store::make_id(segment, store::id_extension(&id).as_deref()));
    let path = store::path(data_dir, attachment).filter(|path| path.extension() == current.extension());
    let path = path.ok_or_else(|| refuse("attachment type does not match the upload"))?;
    claimed.0.push(path.clone());
    // On APFS the copy shares the upload's blocks.
    fs::copy(&current, &path).map_err(|error| format!("Failed to claim attachment '{name}' for this thread: {error}"))?;
    Ok(())
}

fn claim_all(data_dir: &Path, thread_id: &str, attachments: &mut [Value], claimed: &mut Claimed) -> Result<(), String> {
    check_limits(&attachments.iter().collect::<Vec<_>>())?;
    let segment = store::thread_segment(thread_id).ok_or("The thread id cannot hold attachments.")?;
    attachments.iter_mut().try_for_each(|attachment| claim(data_dir, &segment, attachment, claimed))
}

/// Claims the uploads of a message (or a queued message's edit), in place; its context records
/// that name them follow.
fn claim_message(data_dir: &Path, thread_id: &str, message: &mut Command) -> Result<Claimed, String> {
    let mut claimed = Claimed::default();
    let Some(attachments) = message.get_mut("attachments").and_then(Value::as_array_mut) else { return Ok(claimed) };
    let before: Vec<Value> = attachments.iter().map(|attachment| attachment["id"].clone()).collect();
    claim_all(data_dir, thread_id, attachments, &mut claimed)?;
    let ids: HashMap<String, Value> = before.iter().zip(attachments.iter()).filter_map(|(old, new)| Some((old.as_str()?.to_owned(), new["id"].clone()))).collect();
    for record in message.get_mut("context").and_then(|context| context["records"].as_array_mut()).into_iter().flatten() {
        if let Some(id) = record["attachmentId"].as_str().and_then(|id| ids.get(id)).filter(|_| matches!(record["kind"].as_str(), Some("image" | "file"))) {
            record["attachmentId"] = id.clone();
        }
    }
    Ok(claimed)
}

/// Claims the files of an answer to questions. The agent reads answers as text, so each
/// answer names its files.
fn claim_answers(data_dir: &Path, thread_id: &str, command: &mut Command) -> Result<Claimed, String> {
    let mut claimed = Claimed::default();
    let Some(Value::Object(mut by_question)) = command.remove("attachmentsByQuestionId") else { return Ok(claimed) };
    check_limits(&by_question.values().filter_map(Value::as_array).flatten().collect::<Vec<_>>())?;
    let mut answers = command.get("answers").and_then(Value::as_object).cloned().unwrap_or_default();
    for (question, attachments) in &mut by_question {
        let Some(attachments) = attachments.as_array_mut().filter(|attachments| !attachments.is_empty()) else { continue };
        claim_all(data_dir, thread_id, attachments, &mut claimed)?;
        let lines = attachments.iter().map(|attachment| prompt::answer_line(data_dir, attachment)).collect::<Result<Vec<_>, _>>()?.join("\n");
        let answer = match answers.remove(question) {
            Some(Value::Array(mut chosen)) => {
                chosen.push(json!(lines));
                Value::Array(chosen)
            }
            Some(Value::String(text)) if !text.is_empty() => json!(format!("{text}\n\n{lines}")),
            _ => json!(lines),
        };
        answers.insert(question.clone(), answer);
    }
    command.insert("answers".into(), Value::Object(answers));
    command.insert("attachmentsByQuestionId".into(), Value::Object(by_question));
    Ok(claimed)
}

fn check_kept(data_dir: &Path, command: &Command) -> Result<(), String> {
    // A window that is behind can keep a file another one's edit dropped.
    let kept = command.get("attachments").and_then(Value::as_array).into_iter().flatten();
    match kept.into_iter().find(|attachment| store::path(data_dir, attachment).is_some_and(|path| !path.exists()) && store::find(data_dir, attachment["id"].as_str().unwrap_or_default()).is_none()) {
        Some(gone) => Err(format!("Attachment '{}' cannot be sent: attachment not found.", gone["name"].as_str().unwrap_or_default())),
        None => Ok(()),
    }
}

/// Claims whatever uploads `command` of kind `kind` carries for `thread_id`, in place.
pub async fn take(state: &Arc<State>, kind: &str, command_id: &str, thread_id: &str, command: Command) -> Result<(Command, Claimed), String> {
    let has_files = |command: &Command| ["attachments", "attachmentsByQuestionId"].iter().any(|key| command.get(*key).is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty())))
        || command.get("initialMessage").is_some_and(|m| m["attachments"].as_array().is_some_and(|a| !a.is_empty()));
    if !has_files(&command) {
        return Ok((command, Claimed::default()));
    }
    let (state, kind, command_id, thread_id) = (Arc::clone(state), kind.to_owned(), command_id.to_owned(), thread_id.to_owned());
    let work = move || {
        let mut taken = command.clone();
        let data_dir = &state.options.data_dir;
        let claimed = match kind.as_str() {
            "queued-run.edit" => check_kept(data_dir, &taken).and_then(|()| claim_message(data_dir, &thread_id, &mut taken)),
            "runtime-request.respond" => claim_answers(data_dir, &thread_id, &mut taken),
            _ => match taken.get_mut("initialMessage").and_then(Value::as_object_mut) {
                Some(initial) => claim_message(data_dir, &thread_id, initial),
                None => claim_message(data_dir, &thread_id, &mut taken),
            },
        };
        match claimed {
            Ok(claimed) => Ok((taken, claimed)),
            // A command sent again gets its first outcome, though the uploads are gone by now.
            Err(_) if state.projects.store.thread_receipt(&command_id).is_ok_and(|receipt| receipt.is_some()) => Ok((command, Claimed::default())),
            Err(error) => Err(error),
        }
    };
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|error| Err(format!("Attachments failed: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_message_leaves_no_copies() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(store::folder(dir.path())).unwrap();
        let id = store::make_id(store::PENDING, Some("txt"));
        let upload = store::folder(dir.path()).join(format!("{id}.txt"));
        fs::write(&upload, "hello").unwrap();
        let count = || fs::read_dir(store::folder(dir.path())).unwrap().count();
        let message = |size: u64| {
            json!({ "attachments": [{ "type": "file", "id": id, "name": "a.txt", "mimeType": "Text/Plain", "sizeBytes": size }], "context": { "records": [{ "kind": "file", "attachmentId": id }] } })
                .as_object()
                .cloned()
                .unwrap()
        };
        assert!(claim_message(dir.path(), "t1", &mut message(4)).is_err());
        assert_eq!(count(), 1);

        let mut sent = message(5);
        let claimed = claim_message(dir.path(), "t1", &mut sent).unwrap();
        let attachment = &sent["attachments"][0];
        assert_eq!(store::id_segment(attachment["id"].as_str().unwrap()).as_deref(), Some("t1"));
        assert_eq!((&attachment["mimeType"], &sent["context"]["records"][0]["attachmentId"]), (&json!("text/plain"), &attachment["id"]));
        assert_eq!(count(), 2);
        drop(claimed);
        assert_eq!(count(), 1);
        claim_message(dir.path(), "t1", &mut message(5)).unwrap().keep();
        assert_eq!(count(), 2);
    }
}
