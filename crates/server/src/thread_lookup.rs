//! What the UI looks up about threads besides the shell stream: a thread's family, titles and
//! projects of linked threads, the threads of a worktree, archived and older settled threads,
//! and one whole timeline item.
//!
//! The shell snapshot carries every active thread, settled ones too: Zerux advertises neither
//! `shellOlderSettled` nor `shellThreadFamilies`, so the UI never waits on these reads for a row.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::DateTime;
use serde_json::{Map, Value, json};
use zerux_protocol::Exit;

use crate::threads::array;
use crate::{State, paths};

const MAX_PAGE: usize = 50;

pub async fn command(state: Arc<State>, tag: &str, payload: Value) -> Exit {
    let name = tag.to_owned();
    match tokio::task::spawn_blocking(move || answer(&state, &name, &payload)).await {
        Ok(Ok(value)) => Exit::Success { value },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("{tag} failed: {error}")),
    }
}

fn answer(state: &State, tag: &str, payload: &Value) -> Result<Value, Value> {
    if tag == "orchestration.getTurnItem" {
        return turn_item(state, payload);
    }
    let failed = |error: rusqlite::Error| json!({ "_tag": "OrchestrationV2GetShellSnapshotError", "message": format!("Thread store failed: {error}") });
    let (projects, active, archived, sequence) = state.projects.store.shell().map_err(failed)?;
    let wanted = |thread: &&Value| array(payload, "threadIds").contains(&thread["id"]);
    let named = |value: &dyn Fn(&Value) -> Value| -> Map<String, Value> {
        active.iter().chain(&archived).filter(wanted).filter_map(|thread| Some((thread["id"].as_str()?.to_owned(), value(thread)))).collect()
    };
    Ok(match tag {
        "orchestration.getThreadFamily" => {
            // A deleted thread still names its root.
            let root = match state.projects.store.thread(payload["threadId"].as_str().unwrap_or_default()).map_err(failed)? {
                Some((projection, _)) => projection["thread"]["lineage"]["rootThreadId"].clone(),
                None => Value::Null,
            };
            let family: Vec<Value> = active.into_iter().filter(|thread| !root.is_null() && thread["lineage"]["rootThreadId"] == root).collect();
            json!({ "snapshotSequence": sequence, "threads": family })
        }
        "orchestration.getThreadTitles" => Value::Object(named(&|thread| thread["title"].clone())),
        "orchestration.getThreadLinkMetadata" => Value::Object(named(&|thread| json!({ "title": thread["title"], "projectId": thread["projectId"] }))),
        "orchestration.getWorktreeThreadIds" => {
            let real = |path: &str| -> PathBuf {
                let path = paths::resolve(&state.options.cwd, &paths::expand_home(path.trim()));
                dunce::canonicalize(&path).unwrap_or(path)
            };
            let folder = real(payload["worktreePath"].as_str().unwrap_or_default());
            let is_inside = |thread: &&Value| thread["worktreePath"].as_str().is_some_and(|path| Path::new(path).starts_with(&folder) || real(path).starts_with(&folder));
            let ids: Vec<&Value> = active.iter().chain(&archived).filter(is_inside).map(|thread| &thread["id"]).collect();
            json!({ "threadIds": ids })
        }
        "orchestration.getOlderSettledThreads" => older_settled(active, payload, sequence),
        _ => {
            let projects: Vec<Value> = projects.iter().map(crate::store::Project::shell).collect();
            json!({ "schemaVersion": 2, "snapshotSequence": sequence, "projects": projects, "threads": archived })
        }
    })
}

/// When a settled thread the sidebar lists by itself was settled, in milliseconds.
pub fn settled_at(thread: &Value) -> Option<i64> {
    let lineage = &thread["lineage"];
    let is_listed = lineage["relationshipToParent"] != "subagent" && lineage["sideChat"] != true && lineage["workflowStep"] != true;
    if !is_listed || !thread["delegatedFrom"].is_null() || thread["settledOverride"] != "settled" {
        return None;
    }
    millis(&thread["settledAt"])
}

pub fn millis(time: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(time.as_str()?).ok().map(|time| time.timestamp_millis())
}

/// The settled threads below the cursor, newest first. A page of none counts them instead.
fn older_settled(threads: Vec<Value>, payload: &Value, sequence: u64) -> Value {
    let before = millis(&payload["before"]["settledAt"]).unwrap_or(i64::MIN);
    let after_id = payload["before"]["threadId"].as_str();
    let in_scope = |thread: &Value| payload["projectIds"].as_array().is_none_or(|ids| ids.contains(&thread["projectId"]));
    let mut older: Vec<(i64, Value)> = threads
        .into_iter()
        .filter(in_scope)
        .filter_map(|thread| {
            let at = settled_at(&thread)?;
            let is_below = at < before || (at == before && after_id.is_some_and(|id| thread["id"].as_str() > Some(id)));
            is_below.then_some((at, thread))
        })
        .collect();
    let limit = payload["limit"].as_u64().map_or(MAX_PAGE, |limit| (limit as usize).min(MAX_PAGE));
    if limit == 0 {
        let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
        older.iter().filter_map(|(_, thread)| thread["projectId"].as_str()).for_each(|project| *counts.entry(project).or_default() += 1);
        let counts: Vec<Value> = counts.iter().map(|(project, count)| json!({ "projectId": project, "count": count })).collect();
        return json!({ "snapshotSequence": sequence, "threads": [], "counts": counts });
    }
    older.sort_by(|(a_at, a), (b_at, b)| b_at.cmp(a_at).then_with(|| a["id"].as_str().cmp(&b["id"].as_str())));
    let page: Vec<Value> = older.into_iter().take(limit).map(|(_, thread)| thread).collect();
    json!({ "snapshotSequence": sequence, "threads": page, "counts": [] })
}

fn turn_item(state: &State, payload: &Value) -> Result<Value, Value> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let failed = |message: String| json!({ "_tag": "OrchestrationV2GetThreadProjectionError", "threadId": thread_id, "message": message });
    let found = state.projects.store.thread(thread_id).map_err(|error| failed(format!("Thread store failed: {error}")))?;
    let item = found.as_ref().and_then(|(projection, _)| array(projection, "turnItems").iter().find(|item| item["id"] == payload["itemId"]));
    Ok(json!({ "item": item }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settled_threads_come_in_pages_below_the_cursor() {
        let thread = |id: &str, day: u8, lineage: Value| json!({ "id": id, "projectId": "p", "settledOverride": "settled", "settledAt": format!("2026-01-0{day}T00:00:00.000Z"), "lineage": lineage });
        let threads = vec![thread("a", 1, json!({})), thread("c", 2, json!({})), thread("b", 2, json!({})), thread("d", 3, json!({})), thread("side", 1, json!({ "sideChat": true }))];
        let page = |payload: Value| -> Vec<String> {
            let page = older_settled(threads.clone(), &payload, 7);
            array(&page, "threads").iter().map(|t| t["id"].as_str().unwrap().to_owned()).collect()
        };
        let day_two = "2026-01-02T00:00:00.000Z";
        assert_eq!(page(json!({ "before": { "settledAt": "2026-01-09T00:00:00Z" }, "limit": 3 })), ["d", "b", "c"]);
        assert_eq!(page(json!({ "before": { "settledAt": day_two, "threadId": "b" }, "limit": 9 })), ["c", "a"]);
        assert_eq!(page(json!({ "before": { "settledAt": day_two }, "limit": 9 })), ["a"]);
        let counted = older_settled(threads.clone(), &json!({ "before": { "settledAt": day_two }, "limit": 0 }), 7);
        assert_eq!(counted["counts"], json!([{ "projectId": "p", "count": 1 }]));
    }
}
