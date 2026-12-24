//! Uploads: `attachments.createUploadUrl` signs what will be sent into a URL, and the route
//! stores exactly that, once.

use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use axum::body::Body;
use axum::extract::{Path as UrlPath, State as Extract};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::store;
use crate::State;
use crate::assets::kinds;
use crate::assets::signer::now_ms;
use crate::threads::new_id;

const URL_TTL_MS: i64 = 10 * 60 * 1000;
const SWEEP_EVERY_MS: i64 = 15 * 60 * 1000;

/// An SVG is a document that can hold scripts: it is kept as a file under its own extension.
pub fn is_svg(attachment: &Value) -> bool {
    let mime = kinds::bare(attachment["mimeType"].as_str().unwrap_or_default());
    mime == "image/svg+xml" || (kinds::is_generic(&mime) && kinds::extension(Path::new(attachment["name"].as_str().unwrap_or_default())) == "svg")
}

/// The name of a file as it is stored.
pub fn file_name(attachment: &Value) -> String {
    let name = attachment["name"].as_str().unwrap_or_default();
    let is_named = kinds::extension(Path::new(name)) == "svg";
    if attachment["type"] == "file" && is_svg(attachment) && !is_named { format!("{name}.svg") } else { name.to_owned() }
}

pub fn create_url(state: &State, payload: &Value) -> Value {
    static SWEPT: AtomicI64 = AtomicI64::new(0);
    let now = now_ms();
    if now - SWEPT.load(Ordering::Relaxed) >= SWEEP_EVERY_MS {
        SWEPT.store(now, Ordering::Relaxed);
        store::sweep(&state.options.data_dir);
    }
    let mime = payload["mimeType"].as_str().unwrap_or_default();
    let name = file_name(payload);
    let (id, extension) = if payload["type"] == "file" {
        let extension = store::file_extension(&name);
        (store::make_id(store::PENDING, Some(&extension)), extension)
    } else {
        (store::make_id(store::PENDING, None), store::image_extension(mime, &name))
    };
    let expires = now + URL_TTL_MS;
    let claims = json!({ "kind": "attachment-upload", "file": format!("{id}.{extension}"), "size": payload["sizeBytes"], "expiresAt": expires });
    json!({ "attachmentId": id, "relativeUrl": format!("/api/attachments/upload/{}", state.assets.signer.token(&claims)), "expiresAt": expires })
}

/// `POST /api/attachments/upload/<token>`: the file itself as the body.
pub async fn post(Extract(state): Extract<Arc<State>>, UrlPath(token): UrlPath<String>, headers: HeaderMap, body: Body) -> Response {
    let Some(claims) = state.assets.signer.open(&token).filter(|claims| claims["kind"] == "attachment-upload") else {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };
    let (file, size) = (claims["file"].as_str().unwrap_or_default(), claims["size"].as_u64().unwrap_or_default());
    let length = headers.get(header::CONTENT_LENGTH).map(|value| value.to_str().ok().and_then(|value| value.parse::<u64>().ok()));
    if length.is_some_and(|length| length != Some(size)) {
        return (StatusCode::BAD_REQUEST, "Content-Length must match the upload size.").into_response();
    }
    let folder = store::folder(&state.options.data_dir);
    let part = folder.join(format!("{file}.{}.part", new_id()));
    let stored = match receive(&folder, &part, body, size).await {
        Ok(true) => {
            let (part, path) = (part.clone(), folder.join(file));
            tokio::task::spawn_blocking(move || publish(&part, &path)).await.unwrap_or_else(|error| Err(io::Error::other(error)))
        }
        Ok(false) => {
            let _ = tokio::fs::remove_file(&part).await;
            return (StatusCode::BAD_REQUEST, format!("Body was not {size} bytes.")).into_response();
        }
        Err(error) => Err(error),
    };
    let _ = tokio::fs::remove_file(&part).await;
    match stored {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => (StatusCode::CONFLICT, "Attachment already uploaded.").into_response(),
        Err(error) if matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) => {
            (StatusCode::INSUFFICIENT_STORAGE, "Not enough disk space for this file.").into_response()
        }
        Err(error) => {
            eprintln!("[attachments] upload {file}: {error}");
            (StatusCode::INTERNAL_SERVER_ERROR, "Failed to persist upload.").into_response()
        }
    }
}

/// Writes the body to `part`; false when it is not `size` bytes long.
async fn receive(folder: &Path, part: &Path, body: Body, size: u64) -> io::Result<bool> {
    tokio::fs::create_dir_all(folder).await?;
    let mut file = tokio::fs::File::create(part).await?;
    let mut body = body.into_data_stream();
    let mut received = 0;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(io::Error::other)?;
        received += chunk.len() as u64;
        if received > size {
            return Ok(false);
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(received == size)
}

/// Puts the finished `part` at `path` without replacing what is there; false when that is
/// another file. A repeated upload of the same bytes is fine.
fn publish(part: &Path, path: &Path) -> io::Result<bool> {
    match std::fs::hard_link(part, path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => same_bytes(part, path),
        // A disk without links.
        Err(_) => std::fs::rename(part, path).map(|()| true),
    }
}

fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut left, mut right) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
    loop {
        let read = a.read(&mut left)?;
        if read == 0 {
            return Ok(true);
        }
        b.read_exact(&mut right[..read])?;
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}
