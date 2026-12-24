//! Messages sent while a run is going: queued behind it, or steered into it. A queued message is a
//! run with status `queued`, whose user message stays off the timeline until the run starts; a
//! steered one joins the running turn, and one the agent never read becomes the next queued run.
//! Stop and a failed agent hold the queue until the user resumes it or sends one of its messages.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::State;
use crate::attachments::prompt::Prompt;
use crate::threads::{Message, array, event, is_active_run, latest_run, message_records, new_id, next_ordinal, next_run_ordinal, now, selection_event};

/// A message on its way into the running turn. Its record is made already.
#[derive(Debug)]
pub struct Steer {
    pub message_id: String,
    pub prompt: Prompt,
}

/// The messages a turn was sent while it ran, by the id the agent knows each by, until the
/// agent has read them.
#[derive(Default)]
pub struct Steers {
    pending: Vec<(String, Steer)>,
    /// Read since last recorded, with their new place on the timeline.
    read: Vec<(String, Option<u64>)>,
    dropped: Vec<Steer>,
}

impl Steers {
    pub fn sent(&mut self, id: String, steer: Steer) {
        self.pending.push((id, steer));
    }

    pub fn waits_on(&self, id: &str) -> bool {
        self.pending.iter().any(|(pending, _)| pending == id)
    }

    pub fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    fn take(&mut self, id: &str) -> Option<Steer> {
        let index = self.pending.iter().position(|(pending, _)| pending == id)?;
        Some(self.pending.remove(index).1)
    }

    /// The agent read `id`; what it does next comes after `ordinal`, when known.
    pub fn read(&mut self, id: &str, ordinal: Option<u64>) {
        let steer = self.take(id);
        self.read.extend(steer.map(|steer| (steer.message_id, ordinal)));
    }

    /// The agent will not read `id`.
    pub fn dropped(&mut self, id: &str) {
        let steer = self.take(id);
        self.dropped.extend(steer);
    }

    pub fn events(&mut self, projection: &Value, at: &str) -> Vec<Value> {
        let read = std::mem::take(&mut self.read);
        let items = read.into_iter().filter_map(|(id, ordinal)| Some((item_of(projection, &json!(id))?, ordinal)));
        items
            .map(|(item, ordinal)| {
                changed("turn-item.updated", item, at, |item| {
                    if let Some(ordinal) = ordinal {
                        item["ordinal"] = json!(ordinal);
                    }
                    item["status"] = json!("completed");
                    item["completedAt"] = json!(at);
                    item["updatedAt"] = json!(at);
                })
            })
            .collect()
    }

    pub fn unread(self) -> Vec<Steer> {
        self.dropped.into_iter().chain(self.pending.into_iter().map(|(_, steer)| steer)).collect()
    }
}

fn position(run: &Value) -> (u64, u64) {
    let ordinal = run["ordinal"].as_u64().unwrap_or(0);
    (run["queuePosition"].as_u64().unwrap_or(ordinal), ordinal)
}

/// The queued runs, next one first.
pub fn queued(projection: &Value) -> Vec<&Value> {
    let mut runs: Vec<&Value> = array(projection, "runs").iter().filter(|run| run["status"] == "queued").collect();
    runs.sort_by_key(|run| position(run));
    runs
}

fn find<'a>(projection: &'a Value, run_id: &str) -> Result<&'a Value, String> {
    queued(projection).into_iter().find(|run| run["id"] == run_id).ok_or_else(|| format!("Run {run_id} is not queued."))
}

fn message_of<'a>(projection: &'a Value, message_id: &Value) -> Option<&'a Value> {
    array(projection, "messages").iter().find(|m| m["id"] == *message_id)
}

fn item_of<'a>(projection: &'a Value, message_id: &Value) -> Option<&'a Value> {
    array(projection, "turnItems").iter().find(|i| i["type"] == "user_message" && i["messageId"] == *message_id)
}

/// `record`, an entity of the thread, changed by `change`.
fn changed(kind: &str, record: &Value, at: &str, change: impl FnOnce(&mut Value)) -> Value {
    let mut record = record.clone();
    change(&mut record);
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
    let run_id = if kind.starts_with("run.") { text("id") } else { text("runId") };
    event(kind, &text("threadId"), Some(&run_id), record, at)
}

/// The queue waits for the user.
pub fn hold(projection: &Value, at: &str) -> Vec<Value> {
    queued(projection).into_iter().filter(|run| run["queueHeld"] != true).map(|run| changed("run.updated", run, at, |run| run["queueHeld"] = json!(true))).collect()
}

fn cancelled(run: &Value, at: &str) -> Value {
    changed("run.updated", run, at, |run| {
        run["status"] = json!("cancelled");
        run["queuePosition"] = Value::Null;
        run["completedAt"] = json!(at);
    })
}

pub fn cancel(projection: &Value, run_id: &str, at: &str) -> Result<Vec<Value>, String> {
    Ok(vec![cancelled(find(projection, run_id)?, at)])
}

pub fn cancel_all(projection: &Value, at: &str) -> Vec<Value> {
    queued(projection).into_iter().map(|run| cancelled(run, at)).collect()
}

/// Moves a queued run before `before`, or to the end.
pub fn reorder(projection: &Value, run_id: &str, before: Option<&str>, at: &str) -> Result<Vec<Value>, String> {
    let moving = find(projection, run_id)?;
    let mut runs: Vec<&Value> = queued(projection).into_iter().filter(|run| run["id"] != run_id).collect();
    let index = match before {
        Some(before) => runs.iter().position(|run| run["id"] == before).ok_or_else(|| format!("Queue target {before} is not queued."))?,
        None => runs.len(),
    };
    runs.insert(index, moving);
    let moved = runs.into_iter().zip(1u64..).filter(|(run, place)| run["queuePosition"] != *place);
    Ok(moved.map(|(run, place)| changed("run.updated", run, at, |run| run["queuePosition"] = json!(place))).collect())
}

pub fn edit(projection: &Value, command: &Map<String, Value>, run_id: &str, at: &str) -> Result<Vec<Value>, String> {
    let text = command.get("text").and_then(Value::as_str).unwrap_or_default();
    if text.trim().is_empty() {
        return Err(format!("Queued run {run_id} cannot be edited to an empty message."));
    }
    let run = find(projection, run_id)?;
    let message = message_of(projection, &run["userMessageId"]).ok_or_else(|| format!("Queued run {run_id} has no user message."))?;
    let mut events = Vec::new();
    if let Some(selection) = command.get("modelSelection").filter(|s| !s.is_null()) {
        events.push(changed("run.updated", run, at, |run| {
            run["modelSelection"] = selection.clone();
            run["providerInstanceId"] = selection["instanceId"].clone();
        }));
    }
    let rewrite = |record: &mut Value| {
        record["text"] = json!(text);
        for key in ["attachments", "context"] {
            if let Some(value) = command.get(key) {
                record[key] = value.clone();
            }
        }
        record["updatedAt"] = json!(at);
    };
    events.push(changed("message.updated", message, at, rewrite));
    events.extend(item_of(projection, &run["userMessageId"]).map(|item| changed("turn-item.updated", item, at, rewrite)));
    Ok(events)
}

/// Starts queued run `run`: its message joins the timeline at its end.
pub fn start(projection: &Value, run: &Value, at: &str) -> Vec<Value> {
    // Runs that started while this one waited come before it.
    let overtaken = array(projection, "runs").iter().any(|other| other["ordinal"].as_u64() > run["ordinal"].as_u64() && !other["startedAt"].is_null());
    let mut events: Vec<Value> = item_of(projection, &run["userMessageId"])
        .map(|item| changed("turn-item.updated", item, at, |item| item["ordinal"] = json!(next_ordinal(projection))))
        .into_iter()
        .collect();
    events.push(changed("run.updated", run, at, |run| {
        run["status"] = json!("starting");
        run["queuePosition"] = Value::Null;
        run["queueHeld"] = json!(false);
        if overtaken {
            run["ordinal"] = json!(next_run_ordinal(projection));
        }
    }));
    events
}

/// The run to start for `queue.resume` (no `run_id`) or `queued-run.start`, with its events.
pub fn resume(projection: &Value, run_id: Option<&str>, at: &str) -> Result<(Option<String>, Vec<Value>), String> {
    let busy = array(projection, "runs").iter().any(is_active_run);
    let run = match run_id {
        Some(_) if busy => return Err("A queued user message can only be sent now while the thread is stopped.".to_owned()),
        Some(run_id) => Some(find(projection, run_id)?),
        None => queued(projection).first().copied().filter(|_| !busy),
    };
    let mut events: Vec<Value> = Vec::new();
    // Sending one message leaves the rest as they were.
    if run_id.is_none() {
        let held = queued(projection).into_iter().filter(|other| other["queueHeld"] == true && run.is_none_or(|run| run["id"] != other["id"]));
        events.extend(held.map(|other| changed("run.updated", other, at, |other| other["queueHeld"] = json!(false))));
    }
    events.extend(run.into_iter().flat_map(|run| start(projection, run, at)));
    Ok((run.and_then(|run| run["id"].as_str()).map(str::to_owned), events))
}

/// The user message of queued run `run_id`.
pub fn message_of_run<'a>(projection: &'a Value, run_id: &str) -> Option<&'a Value> {
    find(projection, run_id).ok().and_then(|run| message_of(projection, &run["userMessageId"]))
}

/// A message that waits behind the running turn, at the end of the queue.
pub fn queue_events(projection: &Value, message: &Message, run_id: &str, explicit: bool, at: &str) -> Vec<Value> {
    let waiting = queued(projection);
    let mut events: Vec<Value> = selection_event(projection, message.model_selection, at).into_iter().collect();
    let (user, item, mut run) = message_records(projection, message, run_id, "queued_turn", at);
    run["status"] = json!("queued");
    run["queuePosition"] = json!(waiting.last().map_or(0, |run| position(run).0) + 1);
    if waiting.iter().any(|run| run["queueHeld"] == true) {
        run["queueHeld"] = json!(true);
    }
    if explicit {
        run["explicitQueue"] = json!(true);
    }
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    // The run first: until it is known as queued, its message would show on the timeline.
    events.push(event("run.created", thread_id, Some(run_id), run, at));
    events.push(event("message.updated", thread_id, Some(run_id), user, at));
    events.push(event("turn-item.updated", thread_id, Some(run_id), item, at));
    events
}

/// A message that joins the running turn of `run_id`; pending until the agent has read it.
pub fn steer_events(projection: &Value, message: &Message, run_id: &str, at: &str) -> Vec<Value> {
    let mut events: Vec<Value> = selection_event(projection, message.model_selection, at).into_iter().collect();
    let (user, mut item, _) = message_records(projection, message, run_id, "steer", at);
    item["status"] = json!("pending");
    item["completedAt"] = Value::Null;
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    events.push(event("message.updated", thread_id, Some(run_id), user, at));
    events.push(event("turn-item.updated", thread_id, Some(run_id), item, at));
    events
}

/// Takes a queued message out of the queue and into the running turn of `target`.
pub fn promote(projection: &Value, run_id: &str, target: &str, at: &str) -> Result<(Steer, Vec<Value>), String> {
    let run = find(projection, run_id)?;
    if !array(projection, "runs").iter().any(|run| run["id"] == target && is_active_run(run)) {
        return Err("The turn has ended; the message stays queued.".to_owned());
    }
    let missing = || format!("Queued run {run_id} has no user message.");
    let message = message_of(projection, &run["userMessageId"]).ok_or_else(missing)?;
    let item = item_of(projection, &run["userMessageId"]).ok_or_else(missing)?;
    let steer = Steer { message_id: message["id"].as_str().unwrap_or_default().to_owned(), prompt: Prompt::of(message) };
    let events = vec![
        cancelled(run, at),
        changed("message.updated", message, at, |message| {
            message["runId"] = json!(target);
            message["updatedAt"] = json!(at);
        }),
        changed("turn-item.updated", item, at, |item| {
            item["runId"] = json!(target);
            item["ordinal"] = json!(next_ordinal(projection));
            item["inputIntent"] = json!("promoted_queued_to_steer");
            item["status"] = json!("pending");
            item["completedAt"] = Value::Null;
            item["updatedAt"] = json!(at);
        }),
    ];
    Ok((steer, events))
}

/// Steered messages the turn ended without reading become the next queued runs; after a Stop
/// they are held.
fn unread_events(projection: &Value, unread: &[Steer], at: &str) -> Vec<Value> {
    let count = unread.len() as u64;
    let last = latest_run(projection);
    let stopped = last.is_some_and(|run| run["status"] == "interrupted") || queued(projection).iter().any(|run| run["queueHeld"] == true);
    let mut events: Vec<Value> =
        queued(projection).into_iter().zip(count + 1..).map(|(run, place)| changed("run.updated", run, at, |run| run["queuePosition"] = json!(place))).collect();
    let ordinal = next_run_ordinal(projection);
    for (index, steer) in unread.iter().enumerate() {
        let id = json!(steer.message_id);
        let (Some(message), Some(item)) = (message_of(projection, &id), item_of(projection, &id)) else { continue };
        let run_id = new_id();
        let selection = &projection["thread"]["modelSelection"];
        let mut run = json!({
            "id": run_id, "threadId": projection["thread"]["id"], "ordinal": ordinal + index as u64, "providerInstanceId": selection["instanceId"],
            "modelSelection": selection, "providerThreadId": null, "userMessageId": id, "rootNodeId": null, "activeAttemptId": null, "status": "queued",
            "queuePosition": index + 1, "requestedAt": at, "startedAt": null, "completedAt": null, "checkpointId": null, "contextHandoffId": null,
        });
        if stopped {
            run["queueHeld"] = json!(true);
        }
        events.push(changed("run.created", &run, at, |_| {}));
        events.push(changed("message.updated", message, at, |message| message["runId"] = json!(run_id)));
        events.push(changed("turn-item.updated", item, at, |item| {
            item["runId"] = json!(run_id);
            item["inputIntent"] = json!("queued_turn");
            item["status"] = json!("completed");
            item["completedAt"] = json!(at);
        }));
    }
    events
}

/// Queues again what the turn was sent but did not read, with what still waits in its mailbox.
/// Called before the run is recorded as ended, so these go ahead of the queue.
pub async fn give_back(state: &State, thread_id: &str, mut unread: Vec<Steer>, mailbox: &mut mpsc::UnboundedReceiver<Steer>) {
    mailbox.close();
    while let Ok(steer) = mailbox.try_recv() {
        unread.push(steer);
    }
    if unread.is_empty() {
        return;
    }
    let written = state
        .threads
        .write(state, thread_id, None, |projection| Ok(projection.filter(|p| p["thread"]["deletedAt"].is_null()).map(|p| unread_events(p, &unread, &now())).unwrap_or_default()))
        .await;
    match written {
        Ok(_) => state.threads.run_next(thread_id),
        Err(error) => eprintln!("[queue] {thread_id}: {error}"),
    }
}

/// What follows once no run is going: the next queued run, unless the queue is held. A Stop and
/// a failure of the agent it needs hold it.
fn next(projection: &Value, at: &str) -> (Option<String>, Vec<Value>) {
    let thread = &projection["thread"];
    let idle = thread["deletedAt"].is_null() && thread["archivedAt"].is_null() && !array(projection, "runs").iter().any(is_active_run);
    let Some(run) = queued(projection).first().copied().filter(|run| idle && run["queueHeld"] != true) else { return (None, Vec::new()) };
    let holds = |last: &Value| last["status"] == "interrupted" || (last["status"] == "failed" && last["providerInstanceId"] == run["providerInstanceId"]);
    if latest_run(projection).is_some_and(holds) {
        return (None, hold(projection, at));
    }
    (run["id"].as_str().map(str::to_owned), start(projection, run, at))
}

/// Starts the next queued run of each thread named on `ended`.
pub async fn serve(state: Arc<State>, mut ended: mpsc::UnboundedReceiver<String>) {
    while let Some(thread_id) = ended.recv().await {
        let mut starting = None;
        let written = state
            .threads
            .write(&state, &thread_id, None, |projection| {
                let Some(projection) = projection.filter(|_| !state.threads.rewinding(&thread_id)) else { return Ok(Vec::new()) };
                let (run_id, events) = next(projection, &now());
                starting = run_id;
                Ok(events)
            })
            .await;
        match (written, starting) {
            (Ok(written), Some(run_id)) => crate::orchestration::start_run(&state, &written, &thread_id, &run_id),
            (Err(error), _) => eprintln!("[queue] {thread_id}: {error}"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::threads::apply;

    fn thread() -> Value {
        let selection = json!({ "instanceId": "codex", "model": "m" });
        json!({
            "thread": { "id": "t", "deletedAt": null, "archivedAt": null, "modelSelection": selection },
            "runs": [{ "id": "a", "threadId": "t", "ordinal": 1, "status": "running", "startedAt": "x", "providerInstanceId": "codex", "userMessageId": "m0" }],
            "messages": [], "turnItems": [{ "id": "i0", "runId": "a", "ordinal": 0, "type": "user_message", "messageId": "m0", "inputIntent": "turn_start" }],
        })
    }

    fn fold(projection: &mut Value, events: Vec<Value>) {
        events.iter().for_each(|event| apply(projection, event));
    }

    fn add(projection: &mut Value, id: &str) {
        let selection = projection["thread"]["modelSelection"].clone();
        let message = Message { message_id: id, text: id, attachments: &json!([]), context: None, created_by: "user", creation_source: "web", model_selection: &selection };
        let events = queue_events(projection, &message, &format!("r-{id}"), false, "x");
        fold(projection, events);
    }

    fn end(projection: &mut Value, status: &str) {
        let ended = changed("run.updated", &latest_run(projection).unwrap().clone(), "x", |run| run["status"] = json!(status));
        apply(projection, &ended);
    }

    fn order(projection: &Value) -> Vec<&str> {
        queued(projection).iter().map(|run| run["userMessageId"].as_str().unwrap()).collect()
    }

    fn timeline(projection: &Value) -> Vec<&str> {
        projection["visibleTurnItems"].as_array().unwrap().iter().map(|row| row["item"]["messageId"].as_str().unwrap()).collect()
    }

    #[test]
    fn queued_messages_stay_off_the_timeline_and_run_in_their_order() {
        let mut projection = thread();
        ["m1", "m2", "m3"].iter().for_each(|id| add(&mut projection, id));
        assert_eq!((order(&projection), timeline(&projection)), (vec!["m1", "m2", "m3"], vec!["m0"]));
        let moved = reorder(&projection, "r-m3", Some("r-m1"), "x").unwrap();
        fold(&mut projection, moved);
        assert_eq!(order(&projection), ["m3", "m1", "m2"]);
        // Nothing starts under a run that is still going.
        assert!(next(&projection, "x").1.is_empty());
        end(&mut projection, "completed");
        let (run_id, events) = next(&projection, "x");
        fold(&mut projection, events);
        assert_eq!((run_id.as_deref(), timeline(&projection)), (Some("r-m3"), vec!["m0", "m3"]));
        // m3 ran ahead of m1, so m1 now comes after it.
        projection["runs"].as_array_mut().unwrap().iter_mut().find(|run| run["id"] == "r-m3").unwrap()["startedAt"] = json!("x");
        end(&mut projection, "completed");
        let events = next(&projection, "x").1;
        fold(&mut projection, events);
        assert_eq!((latest_run(&projection).unwrap()["id"].as_str(), timeline(&projection)), (Some("r-m1"), vec!["m0", "m3", "m1"]));
        let events = cancel(&projection, "r-m2", "x").unwrap();
        fold(&mut projection, events);
        assert_eq!((order(&projection).len(), timeline(&projection)), (0, vec!["m0", "m3", "m1"]));
    }

    #[test]
    fn a_failed_agent_holds_the_queue_until_it_is_resumed() {
        let mut projection = thread();
        add(&mut projection, "m1");
        end(&mut projection, "failed");
        let (run_id, events) = next(&projection, "x");
        fold(&mut projection, events);
        assert_eq!((run_id, queued(&projection)[0]["queueHeld"].clone()), (None, json!(true)));
        add(&mut projection, "m2");
        assert_eq!(queued(&projection)[1]["queueHeld"], true);
        let (run_id, events) = resume(&projection, None, "x").unwrap();
        fold(&mut projection, events);
        assert_eq!((run_id.as_deref(), queued(&projection)[0]["queueHeld"].clone()), (Some("r-m1"), json!(false)));
    }

    #[test]
    fn a_promoted_message_the_turn_never_read_is_queued_first_again() {
        let mut projection = thread();
        ["m1", "m2"].iter().for_each(|id| add(&mut projection, id));
        let (steer, events) = promote(&projection, "r-m2", "a", "x").unwrap();
        fold(&mut projection, events);
        assert_eq!((order(&projection), timeline(&projection)), (vec!["m1"], vec!["m0", "m2"]));
        end(&mut projection, "interrupted");
        let events = unread_events(&projection, &[steer], "x");
        fold(&mut projection, events);
        assert_eq!((order(&projection), timeline(&projection)), (vec!["m2", "m1"], vec!["m0"]));
        assert_eq!(queued(&projection)[0]["queueHeld"], true);
    }
}
