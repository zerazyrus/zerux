//! Subagents: each has a row, a node and a `subagents` record on the thread that started it, and a
//! thread of its own with its transcript, which the UI opens from the row. The agents map what a
//! subagent says with the same code as their main conversation; [`Children`] keeps those threads
//! and writes both sides.

use std::collections::HashMap;

use serde_json::{Value, json};
use tokio::time::Instant;

use crate::State;
use crate::agent::Records;
use crate::streaming::Mode;
use crate::threads::{array, event, is_active_run, is_delegated, new_id, next_ordinal, now};

/// Titles longer than this are cut.
const TITLE_CHARS: usize = 72;

/// What maps a subagent's messages onto its thread's records.
pub trait Transcript {
    fn records(&mut self) -> &mut Records;
}

/// How a subagent was started, as far as its agent says.
#[derive(Clone, Default)]
pub struct Launch {
    pub prompt: String,
    pub title: Option<String>,
    pub model: Option<String>,
    /// The key of the subagent that started this one.
    pub owner: Option<String>,
}

pub struct Child<T> {
    pub turn: T,
    /// The `subagents` record.
    pub task: Value,
    pub thread_id: String,
    root: String,
    /// Its place on the timeline, or none until recorded when no run is there to give one.
    ordinal: Option<u64>,
    item: String,
    created: bool,
    /// The record changed, not only the transcript.
    changed: bool,
    /// The subagent just stopped: what is still open on its thread settles with it.
    closing: bool,
    /// What it was told since last recorded, with the places on its timeline.
    heard: Vec<(u64, String)>,
    /// Its first message came, which is the prompt that started it.
    pub spoken_to: bool,
    /// The last thing it said, its report when the agent gives none.
    pub said: Option<String>,
}

impl<T> Child<T> {
    pub fn running(&self) -> bool {
        self.task["status"] == "running"
    }
}

/// The subagents of one conversation.
pub struct Children<T> {
    driver: &'static str,
    thread_id: String,
    run_id: String,
    provider_thread: Option<String>,
    list: HashMap<String, Child<T>>,
    /// Other ids the agent uses for a subagent, such as the tool call that started it.
    aliases: HashMap<String, String>,
    dirty: Vec<String>,
    /// The thread's background work to publish, when it changed.
    pending: Option<Vec<Value>>,
    streaming: Option<Mode>,
    /// Background work is published, so it must be taken back when it ends.
    published: bool,
}

fn title(launch: &Launch, number: usize) -> String {
    let text = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
    let Some(detail) = launch.title.as_deref().and_then(text).or_else(|| text(&launch.prompt)) else { return format!("Subagent {number}") };
    if detail.chars().count() <= TITLE_CHARS {
        return detail;
    }
    format!("{}...", detail.chars().take(TITLE_CHARS - 3).collect::<String>())
}

/// The thread of a subagent: it works where its parent does.
fn child_thread(parent: &Value, id: &str, node: &str, title: &str, task: &Value, at: &str) -> Value {
    let mut thread = parent.clone();
    if let Some(fields) = thread.as_object_mut() {
        for key in ["delegatedFrom", "handoff", "group", "historyOrigin", "limitRecovery"] {
            fields.remove(key);
        }
    }
    let changed = json!({
        "createdBy": "agent", "creationSource": "provider", "id": id, "title": title, "titleRenamed": false,
        "providerInstanceId": task["providerInstanceId"], "modelSelection": task["modelSelection"],
        "activeProviderThreadId": null,
        "lineage": { "parentThreadId": parent["id"], "relationshipToParent": "subagent", "rootThreadId": parent["lineage"]["rootThreadId"] },
        "forkedFrom": { "type": "node", "nodeId": node }, "createdAt": at, "updatedAt": at,
    });
    for (key, value) in changed.as_object().into_iter().flatten() {
        thread[key] = value.clone();
    }
    for key in ["archivedAt", "settledOverride", "settledAt", "snoozedUntil", "snoozedAt", "pinnedAt", "pinOrderKey", "autoSettleDisabledAt", "guestShare", "lastVisitedAt", "deletedAt"] {
        if thread.get(key).is_some() {
            thread[key] = Value::Null;
        }
    }
    thread
}

/// What is open on a subagent's thread, settled as the subagent ended. Also for a thread whose
/// agent is gone, after a restart.
pub fn settle_child(projection: &Value, status: &str, at: &str) -> Vec<Value> {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let is_open = |record: &&Value| matches!(record["status"].as_str(), Some("pending" | "running" | "waiting")) && !is_delegated(projection, record);
    let mut events = Vec::new();
    for request in array(projection, "runtimeRequests").iter().filter(|r| r["status"] == "pending") {
        let mut request = request.clone();
        request["status"] = json!("cancelled");
        request["resolvedAt"] = json!(at);
        events.push(event("runtime-request.updated", thread_id, None, request, at));
    }
    for message in array(projection, "messages").iter().filter(|m| m["streaming"] == true) {
        let mut message = message.clone();
        message["streaming"] = json!(false);
        message["updatedAt"] = json!(at);
        events.push(event("message.updated", thread_id, None, message, at));
    }
    for (kind, list) in [("node.updated", "nodes"), ("turn-item.updated", "turnItems"), ("subagent.updated", "subagents")] {
        for record in array(projection, list).iter().filter(is_open) {
            let mut record = record.clone();
            record["status"] = json!(status);
            record["completedAt"] = json!(at);
            if record.get("updatedAt").is_some() {
                record["updatedAt"] = json!(at);
            }
            if record.get("streaming").is_some() {
                record["streaming"] = json!(false);
            }
            events.push(event(kind, thread_id, None, record, at));
        }
    }
    events
}

/// Takes back the background work a thread shows, and ends its subagents that still run.
pub fn settle_background(projection: &Value, status: &str, at: &str) -> Vec<Value> {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let shown = array(projection, "providerThreads").iter().filter(|thread| !array(thread, "pendingBackgroundTasks").is_empty());
    let mut events: Vec<Value> = shown
        .map(|thread| {
            let mut thread = thread.clone();
            thread["pendingBackgroundTasks"] = json!([]);
            thread["updatedAt"] = json!(at);
            event("provider-thread.updated", thread_id, None, thread, at)
        })
        .collect();
    let running: Vec<&Value> = array(projection, "subagents").iter().filter(|task| task["status"] == "running" && task["origin"] != "app_owned").collect();
    let ids: Vec<&Value> = running.iter().map(|task| &task["id"]).collect();
    let mut close = |kind: &str, record: &Value| {
        let mut record = record.clone();
        record["status"] = json!(status);
        record["completedAt"] = json!(at);
        if record.get("updatedAt").is_some() {
            record["updatedAt"] = json!(at);
        }
        events.push(event(kind, thread_id, None, record, at));
    };
    running.iter().for_each(|task| close("subagent.updated", task));
    let is_open = |record: &Value| matches!(record["status"].as_str(), Some("pending" | "running" | "waiting"));
    array(projection, "nodes").iter().filter(|node| ids.contains(&&node["id"]) && is_open(node)).for_each(|node| close("node.updated", node));
    let active = array(projection, "runs").iter().any(is_active_run);
    let row = |item: &&Value| is_open(item) && (ids.contains(&&item["subagentId"]) || (item["type"] == "command_execution" && !active));
    array(projection, "turnItems").iter().filter(row).for_each(|item| close("turn-item.updated", item));
    events
}

impl<T: Transcript> Children<T> {
    pub fn new(driver: &'static str, thread_id: &str) -> Children<T> {
        Children {
            driver,
            thread_id: thread_id.to_owned(),
            run_id: String::new(),
            provider_thread: None,
            list: HashMap::new(),
            aliases: HashMap::new(),
            dirty: Vec::new(),
            pending: None,
            streaming: None,
            published: false,
        }
    }

    /// Subagents started from now on belong to run `run_id`.
    pub fn enter(&mut self, run_id: &str, provider_thread: Option<String>, streaming: Mode) {
        self.streaming = Some(streaming);
        self.run_id = run_id.to_owned();
        self.provider_thread = provider_thread;
    }

    /// The key of the subagent the agent calls `id`.
    pub fn key(&self, id: &str) -> Option<String> {
        if self.list.contains_key(id) { Some(id.to_owned()) } else { self.aliases.get(id).cloned() }
    }

    pub fn alias(&mut self, id: &str, key: &str) {
        self.aliases.insert(id.to_owned(), key.to_owned());
    }

    pub fn get(&self, key: &str) -> Option<&Child<T>> {
        self.list.get(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Child<T>)> {
        self.list.iter()
    }

    /// The subagent `key`, whose transcript is about to change.
    pub fn transcript(&mut self, key: &str) -> Option<&mut Child<T>> {
        self.touch(key);
        self.list.get_mut(key)
    }

    fn touch(&mut self, key: &str) {
        if self.list.contains_key(key) && !self.dirty.iter().any(|dirty| dirty == key) {
            self.dirty.push(key.to_owned());
        }
    }

    /// The subagents that still work, by key.
    pub fn running(&self) -> Vec<String> {
        self.list.iter().filter(|(_, child)| child.running()).map(|(key, _)| key.clone()).collect()
    }

    /// Records a new subagent `key`. `turn` makes the mapper of its transcript from the
    /// records of its thread. `ordinal` is its place on the timeline of the running turn.
    pub fn start(&mut self, key: &str, launch: Launch, ordinal: Option<u64>, turn: impl FnOnce(Records) -> T) {
        let at = now();
        let (id, thread_id, root) = (new_id(), new_id(), new_id());
        let owner = launch.owner.as_ref().and_then(|owner| self.list.get(owner));
        let parent_node = owner.map_or_else(|| json!(format!("turn-node:{}", self.run_id)), |owner| owner.task["id"].clone());
        let task = json!({
            "id": id, "threadId": self.thread_id, "runId": Some(&self.run_id).filter(|id| !id.is_empty()), "parentNodeId": parent_node,
            "origin": "provider_native", "createdBy": "agent", "driver": self.driver, "providerInstanceId": self.driver,
            "providerThreadId": null, "childThreadId": thread_id,
            "nativeTaskRef": { "driver": self.driver, "nativeId": key, "strength": "strong" },
            "prompt": launch.prompt, "title": launch.title, "model": launch.model, "status": "running", "result": null,
            "startedAt": at, "completedAt": null, "updatedAt": at,
        });
        let mut turn = turn(Records::of_subagent(self.driver, &thread_id, &root));
        turn.records().take_ordinal();
        if let Some(mode) = self.streaming {
            turn.records().stream_as(mode);
        }
        let child =
            Child { turn, task, thread_id, root, ordinal, item: new_id(), created: false, changed: true, closing: false, heard: Vec::new(), spoken_to: false, said: None };
        self.list.insert(key.to_owned(), child);
        self.touch(key);
    }

    /// Subagent `key` was told `text` after its start.
    pub fn hear(&mut self, key: &str, text: String) {
        self.touch(key);
        if let Some(child) = self.list.get_mut(key) {
            child.heard.push((child.turn.records().take_ordinal(), text));
        }
    }

    /// Changes the record of subagent `key`.
    pub fn update(&mut self, key: &str, change: impl FnOnce(&mut Value)) {
        self.touch(key);
        if let Some(child) = self.list.get_mut(key) {
            change(&mut child.task);
            child.task["updatedAt"] = json!(now());
            child.changed = true;
        }
    }

    /// A finished subagent works again, now for the running turn.
    pub fn reopen(&mut self, key: &str) {
        let run_id = self.run_id.clone();
        self.update(key, |task| {
            task["status"] = json!("running");
            task["result"] = Value::Null;
            task["startedAt"] = json!(now());
            task["completedAt"] = Value::Null;
            if !run_id.is_empty() {
                task["runId"] = json!(run_id);
            }
            if let Some(task) = task.as_object_mut() {
                task.remove("progress");
            }
        });
    }

    /// Subagent `key` ended as `status`. A later `result` completes an earlier one.
    pub fn settle(&mut self, key: &str, status: &str, result: Option<String>) {
        let Some(child) = self.list.get_mut(key) else { return };
        let was_running = child.running();
        let result = result.filter(|text| !text.trim().is_empty()).or_else(|| child.said.clone().filter(|_| was_running && status == "completed"));
        if !was_running && result.is_none() {
            return;
        }
        child.closing |= was_running;
        self.update(key, |task| {
            if was_running {
                task["status"] = json!(status);
                task["completedAt"] = json!(now());
            }
            if let Some(result) = result {
                task["result"] = json!(result);
            }
        });
    }

    /// The background work the thread shows: the commands `tasks`, and with `subagents` the
    /// subagents that outlive the turn.
    pub fn publish(&mut self, tasks: &[Value], subagents: bool) {
        let mut pending = tasks.to_vec();
        if subagents {
            for child in self.list.values().filter(|child| child.running()) {
                let mut task = json!({ "taskId": child.task["nativeTaskRef"]["nativeId"], "kind": "subagent", "providerInstanceId": self.driver, "childThreadId": child.thread_id });
                if let Some(title) = child.task["title"].as_str().map(str::trim).filter(|title| !title.is_empty()) {
                    task["description"] = json!(title);
                }
                if !child.task["runId"].is_null() {
                    task["runId"] = child.task["runId"].clone();
                }
                pending.push(task);
            }
        }
        if !pending.is_empty() || self.published {
            self.published = !pending.is_empty();
            self.pending = Some(pending);
        }
    }

    /// When [`Self::record`] has held text of a subagent to show.
    pub fn due(&mut self) -> Option<Instant> {
        self.list.values_mut().filter_map(|child| child.turn.records().due()).min()
    }

    /// Records what changed, on the parent thread and on each subagent's own.
    pub async fn record(&mut self, state: &State) {
        let now_due = Instant::now();
        let due: Vec<String> = self.list.iter_mut().filter_map(|(key, child)| child.turn.records().due().is_some_and(|due| due <= now_due).then(|| key.clone())).collect();
        due.iter().for_each(|key| self.touch(key));
        let dirty = std::mem::take(&mut self.dirty);
        let pending = self.pending.take();
        if dirty.is_empty() && pending.is_none() {
            return;
        }
        let at = now();
        let changed: Vec<&String> = dirty.iter().filter(|key| self.list[*key].changed).collect();
        let mut parent = Value::Null;
        let mut list = std::mem::take(&mut self.list);
        if !changed.is_empty() || pending.is_some() {
            let written = state
                .threads
                .write(state, &self.thread_id, None, |projection| {
                    let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
                    parent = projection["thread"].clone();
                    let mut events = Vec::new();
                    let mut free = next_ordinal(projection);
                    for key in changed {
                        let Some(child) = list.get_mut(key) else { continue };
                        let ordinal = *child.ordinal.get_or_insert_with(|| {
                            free += 1;
                            free - 1
                        });
                        if child.task.get("modelSelection").is_none() {
                            // The run's model, or the one the subagent was started on.
                            let mut selection = array(projection, "runs").iter().find(|run| run["id"] == child.task["runId"]).map_or_else(|| parent["modelSelection"].clone(), |run| run["modelSelection"].clone());
                            if let Some(model) = child.task["model"].as_str() {
                                selection = json!({ "instanceId": self.driver, "model": model });
                            }
                            child.task["modelSelection"] = selection;
                        }
                        let run = child.task["runId"].as_str().map(str::to_owned);
                        events.extend(self.parent_records(child, ordinal).into_iter().map(|(kind, record)| event(kind, &self.thread_id, run.as_deref(), record, &at)));
                    }
                    if let Some(pending) = &pending {
                        let owner = array(projection, "providerThreads").iter().find(|thread| self.provider_thread.as_deref().is_some_and(|id| thread["id"] == id));
                        if let Some(mut owner) = owner.cloned() {
                            owner["pendingBackgroundTasks"] = json!(pending);
                            owner["updatedAt"] = json!(at);
                            events.push(event("provider-thread.updated", &self.thread_id, None, owner, &at));
                        }
                    }
                    Ok(events)
                })
                .await;
            if let Err(error) = written {
                eprintln!("[subagents] {}: {error}", self.thread_id);
            }
        }
        for (index, key) in dirty.iter().enumerate() {
            if let Some(child) = list.get_mut(key).filter(|child| child.created || !parent.is_null()) {
                self.record_child(state, child, &parent, index + 1, &at).await;
            }
        }
        self.list = list;
    }

    /// The node, the record and the timeline row of a subagent.
    fn parent_records(&self, child: &Child<T>, ordinal: u64) -> [(&'static str, Value); 3] {
        let task = &child.task;
        let node = json!({
            "id": task["id"], "threadId": self.thread_id, "runId": task["runId"], "parentNodeId": task["parentNodeId"], "rootNodeId": task["parentNodeId"],
            "kind": "subagent", "status": task["status"], "countsForRun": false, "providerThreadId": self.provider_thread, "providerTurnId": null,
            "nativeItemRef": task["nativeTaskRef"], "runtimeRequestId": null, "checkpointScopeId": null,
            "startedAt": task["startedAt"], "completedAt": task["completedAt"],
        });
        let mut item = json!({
            "id": child.item, "threadId": self.thread_id, "runId": task["runId"], "nodeId": task["id"], "providerThreadId": self.provider_thread,
            "providerTurnId": null, "nativeItemRef": task["nativeTaskRef"], "parentItemId": null, "ordinal": ordinal, "status": task["status"],
            "title": task["title"], "startedAt": task["startedAt"], "completedAt": task["completedAt"], "updatedAt": task["updatedAt"],
            "type": "subagent", "subagentId": task["id"], "origin": "provider_native", "driver": self.driver, "providerInstanceId": self.driver,
            "childThreadId": child.thread_id, "prompt": task["prompt"], "result": task["result"],
        });
        if let Some(progress) = task.get("progress") {
            item["progress"] = progress.clone();
        }
        [("node.updated", node), ("subagent.updated", task.clone()), ("turn-item.updated", item)]
    }

    async fn record_child(&self, state: &State, child: &mut Child<T>, parent: &Value, number: usize, at: &str) {
        let task = child.task.clone();
        let written = state
            .threads
            .write(state, &child.thread_id, None, |projection| {
                let mut events = Vec::new();
                let none = Value::Null;
                let projection = match projection {
                    None if !child.created => {
                        let launch = Launch { prompt: task["prompt"].as_str().unwrap_or_default().to_owned(), title: task["title"].as_str().map(str::to_owned), ..Launch::default() };
                        let thread = child_thread(parent, &child.thread_id, task["id"].as_str().unwrap_or_default(), &title(&launch, number), &task, at);
                        events.push(event("thread.created", &child.thread_id, None, thread, at));
                        if !launch.prompt.trim().is_empty() {
                            events.extend(prompt_events(&child.thread_id, &self.thread_id, &child.root, &launch.prompt, 100, task.get("workflow").is_some(), at));
                        }
                        &none
                    }
                    Some(projection) if projection["thread"]["deletedAt"].is_null() => projection,
                    _ => return Ok(Vec::new()),
                };
                child.created = true;
                if child.changed {
                    let node = json!({
                        "id": child.root, "threadId": child.thread_id, "runId": null, "parentNodeId": null, "rootNodeId": child.root, "kind": "root_turn",
                        "status": task["status"], "countsForRun": false, "providerThreadId": task["providerThreadId"], "providerTurnId": null,
                        "nativeItemRef": task["nativeTaskRef"], "runtimeRequestId": null, "checkpointScopeId": null,
                        "startedAt": task["startedAt"], "completedAt": task["completedAt"],
                    });
                    events.push(event("node.updated", &child.thread_id, None, node, at));
                }
                for (ordinal, text) in child.heard.drain(..) {
                    events.extend(prompt_events(&child.thread_id, &self.thread_id, &child.root, &text, ordinal, false, at));
                }
                if child.closing {
                    child.turn.records().show_all();
                }
                events.extend(child.turn.records().changes(projection, at));
                if child.closing {
                    let mut after = projection.clone();
                    events.iter().for_each(|event| crate::threads::apply(&mut after, event));
                    events.extend(settle_child(&after, task["status"].as_str().unwrap_or("completed"), at));
                }
                Ok(events)
            })
            .await;
        if let Err(error) = written {
            eprintln!("[subagents] {}: {error}", child.thread_id);
        }
        (child.changed, child.closing) = (false, false);
    }
}

/// What the subagent was told, as a message of its thread.
fn prompt_events(thread_id: &str, sender: &str, root: &str, prompt: &str, ordinal: u64, script: bool, at: &str) -> [Value; 2] {
    let message_id = new_id();
    let message = json!({
        "createdBy": "agent", "creationSource": "provider", "id": message_id, "threadId": thread_id, "runId": null, "nodeId": root, "role": "user",
        "senderThreadId": sender, "workflowScript": script, "text": prompt, "attachments": [], "streaming": false, "createdAt": at, "updatedAt": at,
    });
    let item = json!({
        "id": new_id(), "threadId": thread_id, "runId": null, "nodeId": root, "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": ordinal, "status": "completed", "title": null, "startedAt": at, "completedAt": at, "updatedAt": at,
        "createdBy": "agent", "creationSource": "provider", "type": "user_message", "senderThreadId": sender, "workflowScript": script,
        "messageId": message_id, "inputIntent": "turn_start", "text": prompt, "attachments": [],
    });
    [event("message.updated", thread_id, None, message, at), event("turn-item.updated", thread_id, None, item, at)]
}

/// The subagents and side chats below `thread_id`, nearest first.
pub fn below(state: &State, thread_id: &str) -> Result<Vec<String>, String> {
    let mut found = vec![thread_id.to_owned()];
    let mut next = 0;
    while next < found.len() {
        found.extend(state.projects.store.nested_threads(&found[next]).map_err(|e| format!("Thread store failed: {e}"))?);
        next += 1;
    }
    Ok(found.split_off(1))
}

/// Background work of the last session is gone with its agent: ends what the threads still show.
pub async fn recover(state: &State) -> Result<(), String> {
    for thread_id in state.projects.store.threads_with_background_work().map_err(|e| format!("Thread store failed: {e}"))? {
        let at = now();
        state
            .threads
            .write(state, &thread_id, None, |projection| {
                let Some(projection) = projection else { return Ok(Vec::new()) };
                let is_child = projection["thread"]["lineage"]["relationshipToParent"] == "subagent" && projection["thread"]["creationSource"] != "mcp";
                Ok(if is_child { settle_child(projection, "interrupted", &at) } else { settle_background(projection, "interrupted", &at) })
            })
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_is_cut_and_a_missing_one_numbered() {
        let named = Launch { title: Some(" Find it ".into()), prompt: "x".into(), ..Launch::default() };
        assert_eq!(title(&named, 1), "Find it");
        assert_eq!(title(&Launch::default(), 2), "Subagent 2");
        let long = title(&Launch { prompt: "đ".repeat(100), ..Launch::default() }, 1);
        assert_eq!((long.chars().count(), long.ends_with("đ...")), (TITLE_CHARS, true));
    }
}
