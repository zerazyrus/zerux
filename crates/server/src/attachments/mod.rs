//! Images and files the user attaches to messages. The UI uploads each to a signed URL while the
//! message is written; sending the message copies the uploads into its thread ([`claims`]), and the
//! agent gets them with the message's text ([`prompt`]).

pub mod claims;
pub mod context;
mod document;
mod pdf;
pub mod prompt;
pub mod store;
pub mod upload;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zerux_protocol::Exit;

use crate::State;
use crate::assets::kinds;
use crate::assets::signer::hex;

pub async fn command(state: Arc<State>, tag: &str, payload: Value) -> Exit {
    let work: fn(&State, &Value) -> Result<Value, Value> = match tag {
        "attachments.createUploadUrl" => |state, payload| Ok(upload::create_url(state, payload)),
        "attachments.delete" => |state, payload| {
            store::delete_pending(&state.options.data_dir, payload["attachmentId"].as_str().unwrap_or_default());
            Ok(Value::Null)
        },
        _ => |state, payload| {
            persist(&state.options.data_dir, payload).map_err(|message| json!({ "_tag": "PersistChatAttachmentsError", "message": message }))
        },
    };
    match tokio::task::spawn_blocking(move || work(&state, &payload)).await {
        Ok(Ok(value)) => Exit::Success { value },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("{tag} failed: {error}")),
    }
}

/// The type and bytes of a `data:<type>;base64,<data>` URL.
fn data_url(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.trim().split_at_checked(5)?;
    let (header, data) = rest.split_once(',')?;
    let is_base64 = header.rsplit(';').next().is_some_and(|last| last.trim().eq_ignore_ascii_case("base64"));
    (scheme.eq_ignore_ascii_case("data:") && is_base64).then(|| (kinds::bare(header), data))
}

/// `assets.persistChatAttachments`: images sent inside the call, stored in their thread. The
/// ids follow from the message and the bytes, so a repeated call gives the same ones.
fn persist(data_dir: &Path, payload: &Value) -> Result<Value, String> {
    let text = |key: &str| payload[key].as_str().unwrap_or_default();
    let (thread_id, message_id) = (text("threadId"), text("messageId"));
    let segment = store::thread_segment(thread_id).ok_or("Could not allocate an attachment identifier.")?;
    fs::create_dir_all(store::folder(data_dir)).map_err(|error| format!("Could not persist attachments: {error}"))?;
    let mut persisted = Vec::new();
    for (index, attachment) in payload["attachments"].as_array().into_iter().flatten().enumerate() {
        let name = attachment["name"].as_str().unwrap_or_default();
        let mime = attachment["mimeType"].as_str().unwrap_or_default();
        let (_, data) = data_url(attachment["dataUrl"].as_str().unwrap_or_default())
            .filter(|(found, _)| *found == mime.to_lowercase())
            .ok_or_else(|| format!("Attachment {name} has an invalid image payload."))?;
        let bytes = STANDARD.decode(data).map_err(|_| format!("Attachment {name} is not valid base64."))?;
        if Some(bytes.len() as u64) != attachment["sizeBytes"].as_u64() {
            return Err(format!("Attachment {name} size does not match its payload."));
        }
        let key = format!("{message_id}:{index}:{}", hex(&Sha256::digest(&bytes)));
        let hash = hex(&Sha256::digest(json!([thread_id, key]).to_string()));
        let uuid = format!("{}-{}-{}-{}-{}", &hash[..8], &hash[8..12], &hash[12..16], &hash[16..20], &hash[20..32]);
        let stored = json!({ "type": "image", "id": format!("{segment}-{uuid}"), "name": name, "mimeType": mime, "sizeBytes": bytes.len() });
        let path = store::path(data_dir, &stored).ok_or("Could not allocate an attachment identifier.")?;
        fs::write(path, bytes).map_err(|error| format!("Could not persist attachment {name}: {error}"))?;
        persisted.push(stored);
    }
    Ok(json!({ "attachments": persisted }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_name_their_type() {
        assert_eq!(data_url("data:image/PNG;base64,AAAA"), Some(("image/png".into(), "AAAA")));
        assert_eq!((data_url("data:image/png,AAAA"), data_url("http://x/,y"), data_url("đ")), (None, None, None));
    }
}
