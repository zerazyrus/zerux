//! `orchestration.subscribeCommandOutput`: the output of one command while the UI shows it. What
//! an agent streams is on the command's timeline row already. Claude reports a command's output
//! only at its end but writes it to a file as it comes, so that file is followed while someone
//! watches.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use zerux_protocol::Exit;

use crate::State;
use crate::rpc::Reply;
use crate::threads::array;

/// The UI shows the last part of an output.
const TAIL: usize = 64 * 1024;
/// Output that comes faster is sent together.
const FRAME_INTERVAL: Duration = Duration::from_millis(100);
const FILE_POLL: Duration = Duration::from_millis(250);

/// The end of `output` the UI shows, from a line's start where possible, so no escape sequence
/// is cut; and whether anything was left out.
fn tail(output: &str) -> (&str, bool) {
    if output.len() <= TAIL {
        return (output, false);
    }
    let mut start = output.len() - TAIL;
    while !output.is_char_boundary(start) {
        start += 1;
    }
    let cut = &output[start..];
    (cut.split_once('\n').map_or(cut, |(_, rest)| rest), true)
}

fn replace(output: &str, running: bool) -> Value {
    let (text, truncated) = tail(output);
    json!({ "kind": "replace", "text": text, "truncated": truncated, "running": running })
}

fn is_running(item: &Value) -> bool {
    matches!(item["status"].as_str(), Some("pending" | "running" | "waiting"))
}

/// Where Claude keeps the output of its running commands.
fn output_root() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir().join("claude");
    }
    let base = std::env::var("CLAUDE_CODE_TMPDIR").ok().filter(|dir| !dir.trim().is_empty());
    let base = base.or_else(|| if cfg!(target_os = "macos") { None } else { std::env::var("TMPDIR").ok().filter(|dir| !dir.is_empty()) });
    #[cfg(unix)]
    let user = std::fs::metadata(crate::paths::home()).map(|home| std::os::unix::fs::MetadataExt::uid(&home)).unwrap_or_default();
    #[cfg(windows)]
    let user = 0;
    Path::new(base.as_deref().unwrap_or("/tmp")).join(format!("claude-{user}"))
}

/// The output file of task `task` in Claude's session `session`, in whichever project's folder.
fn locate(session: &str, task: &str) -> Option<PathBuf> {
    let file: PathBuf = [session, "tasks", &format!("{task}.output")].iter().collect();
    std::fs::read_dir(output_root()).ok()?.flatten().map(|project| project.path().join(&file)).find(|path| path.is_file())
}

/// A file read as it grows.
struct Follow {
    path: PathBuf,
    offset: u64,
}

impl Follow {
    /// What was added since the last read, as a frame.
    fn next(&mut self) -> Option<Value> {
        let mut file = File::open(&self.path).ok()?;
        let size = file.metadata().ok()?.len();
        if size == self.offset {
            return None;
        }
        // Only the end shows, so a fast writer is skipped ahead of.
        let skips = self.offset == 0 || size < self.offset || size - self.offset > TAIL as u64;
        let start = if skips { size.saturating_sub(TAIL as u64) } else { self.offset };
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take(size - start).read_to_end(&mut bytes).ok()?;
        // A character written halfway waits for its rest.
        let whole = match std::str::from_utf8(&bytes) {
            Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => error.valid_up_to(),
            _ => bytes.len(),
        };
        self.offset = start + whole as u64;
        let text = String::from_utf8_lossy(&bytes[..whole]);
        if !skips {
            return Some(json!({ "kind": "append", "text": text, "truncated": false, "running": true }));
        }
        let text = if start > 0 { text.split_once('\n').map_or(&*text, |(_, rest)| rest) } else { &*text };
        Some(json!({ "kind": "replace", "text": text, "truncated": start > 0, "running": true }))
    }
}

pub async fn subscribe(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let (thread_id, item_id) = (payload["threadId"].as_str().unwrap_or_default(), payload["itemId"].as_str().unwrap_or_default());
    let failed = |message: &str| Exit::fail(json!({ "_tag": "OrchestrationV2CommandOutputError", "threadId": thread_id, "message": message }));
    let read = || {
        let (projection, _) = state.projects.store.thread(thread_id).ok()??;
        array(&projection, "turnItems").iter().find(|item| item["id"] == item_id && item["type"] == "command_execution").cloned()
    };
    // Subscribed before reading, so no change falls between.
    let mut changes = state.threads.changes.subscribe();
    let Some(mut item) = read() else { return failed("No such command.") };
    let text = |item: &Value| item["output"].as_str().unwrap_or_default().to_owned();
    let mut shown = text(&item);
    reply.chunk(vec![replace(&shown, is_running(&item))]).await;
    let mut file: Option<Follow> = None;
    let mut poll = tokio::time::interval(FILE_POLL);
    while is_running(&item) {
        tokio::select! {
            change = changes.recv() => match change {
                Ok(change) if change.thread_id == thread_id && change.event["type"] == "turn-item.updated" && change.event["payload"]["id"] == item_id => {
                    item = change.event["payload"].clone();
                    if is_running(&item) {
                        tokio::time::sleep(FRAME_INTERVAL).await;
                        while let Ok(change) = changes.try_recv() {
                            if change.event["type"] == "turn-item.updated" && change.event["payload"]["id"] == item_id {
                                item = change.event["payload"].clone();
                            }
                        }
                    }
                }
                Ok(_) => continue,
                Err(RecvError::Lagged(_)) => match read() {
                    Some(current) => item = current,
                    None => return failed("The command is gone."),
                },
                Err(RecvError::Closed) => return failed("Lost the thread's event stream."),
            },
            _ = poll.tick() => {
                // Only Claude's commands have a file; its row stays empty until the end.
                if file.is_none() {
                    let Some((session, task)) = state.claude.command_task(item_id) else { continue };
                    let found = tokio::task::spawn_blocking(move || locate(&session, &task)).await.ok().flatten();
                    file = found.map(|path| Follow { path, offset: 0 });
                }
                let Some(mut follow) = file.take() else { continue };
                if let Ok((follow, frame)) = tokio::task::spawn_blocking(move || { let frame = follow.next(); (follow, frame) }).await {
                    file = Some(follow);
                    if let Some(frame) = frame {
                        reply.chunk(vec![frame]).await;
                    }
                }
                continue;
            }
        }
        let output = text(&item);
        let frame = if !is_running(&item) {
            Some(replace(&output, false))
        } else if output == shown {
            None
        } else {
            Some(match output.strip_prefix(shown.as_str()).filter(|added| added.len() <= TAIL) {
                Some(added) => json!({ "kind": "append", "text": added, "truncated": output.len() > TAIL, "running": true }),
                None => replace(&output, true),
            })
        };
        shown = output;
        if let Some(frame) = frame {
            reply.chunk(vec![frame]).await;
        }
    }
    Exit::Success { value: Value::Null }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_shows_its_end_from_a_whole_line() {
        let output = format!("{}\nlast đ", "đ".repeat(TAIL));
        assert_eq!(tail(&output), ("last đ", true));
        assert_eq!(tail("short"), ("short", false));
    }

    #[test]
    fn a_followed_file_gives_its_additions_and_no_half_characters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.output");
        std::fs::write(&path, "one\n").unwrap();
        let mut follow = Follow { path: path.clone(), offset: 0 };
        let frame = follow.next().unwrap();
        assert_eq!((frame["kind"].as_str(), frame["text"].as_str()), (Some("replace"), Some("one\n")));
        assert!(follow.next().is_none());
        std::fs::write(&path, [b"one\nt" as &[u8], &"đ".as_bytes()[..1]].concat()).unwrap();
        let frame = follow.next().unwrap();
        assert_eq!((frame["kind"].as_str(), frame["text"].as_str()), (Some("append"), Some("t")));
        std::fs::write(&path, "one\ntđ").unwrap();
        assert_eq!(follow.next().unwrap()["text"], "đ");
    }
}
