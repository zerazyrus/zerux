//! What a Claude process does beside its turn: subagents, and commands left running. The CLI
//! tells of both with `system` messages (`task_started`, `task_progress`, `task_notification`),
//! and of what a subagent says with messages that name the tool call that started it.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::turn::{Action, Turn, result_text};
use super::{INSTANCE_ID, workflow};
use crate::State;
use crate::agent::{MAX_OUTPUT, Records};
use crate::live::Report;
use crate::subagents::{Children, Launch, Transcript};
use crate::threads::{array, event, now};

/// How long the CLI gets, once its background work is done, to begin a turn about it.
pub const WAKE_GRACE: Duration = Duration::from_secs(5);

impl Transcript for Turn {
    fn records(&mut self) -> &mut Records {
        &mut self.records
    }
}

/// A shell command of the CLI that has its own task.
struct Command {
    task_id: String,
    description: Option<String>,
    /// The tool call that runs it, and the thread and timeline row that show it.
    tool: Option<String>,
    thread_id: String,
    item: Option<String>,
    run_id: Option<String>,
    monitor: bool,
    /// It goes on after its tool call answered.
    left: bool,
    parent: Option<String>,
}

/// A command left running that has ended: its row is still to be settled.
struct Ended {
    thread_id: String,
    item: String,
    status: &'static str,
    output: Option<PathBuf>,
}

pub struct Background {
    pub children: Children<Turn>,
    thread_id: String,
    commands: Vec<Command>,
    ended: Vec<Ended>,
    /// Work that ended since Claude last said anything itself.
    reports: Vec<Report>,
    pub run_id: String,
    published: Vec<Value>,
}

/// Where a message belongs.
pub enum Handled {
    /// To the turn itself.
    Turn,
    /// It was taken here; `Action` is owed on the thread named.
    Here(Action, String),
}

/// The tools that start a subagent.
pub fn starts_subagent(tool: &str) -> bool {
    matches!(tool, "Agent" | "Task" | "Workflow")
}

/// What a foreground subagent reported, without the CLI's notes to the parent model.
fn report_text(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some((_, rest)) = text.strip_prefix("<tools-used-before-summary>").and_then(|rest| rest.split_once("</tools-used-before-summary>")) {
        text = rest.trim_start();
    }
    if let Some((body, _)) = text.rsplit_once("<usage>").filter(|(_, rest)| rest.trim_end().ends_with("</usage>")) {
        text = body.trim_end();
    }
    if let Some(at) = text.rfind("agentId: ").filter(|at| *at == 0 || text[..*at].ends_with('\n')) {
        if text[at..].contains("(use SendMessage with to:") && !text[at..].contains('\n') {
            text = text[..at].trim_end();
        }
    }
    match text.strip_prefix("[Subagent hand-back]").and_then(|rest| rest.split_once("The report follows:\n")) {
        Some((_, report)) => report.lines().map(|line| line.strip_prefix("  ").unwrap_or(line)).collect::<Vec<_>>().join("\n"),
        None => text.to_owned(),
    }
}

fn trimmed(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

impl Background {
    pub fn new(thread_id: &str) -> Background {
        Background {
            children: Children::new(INSTANCE_ID, thread_id),
            thread_id: thread_id.to_owned(),
            commands: Vec::new(),
            ended: Vec::new(),
            reports: Vec::new(),
            run_id: String::new(),
            published: Vec::new(),
        }
    }

    /// Whether anything still runs that would be lost with the process.
    pub fn working(&self) -> bool {
        self.commands.iter().any(|command| command.left) || !self.children.running().is_empty()
    }

    /// Work ended that Claude has not taken up: it is about to begin a turn about it.
    pub fn owes_turn(&self) -> bool {
        !self.reports.is_empty()
    }

    pub fn take_reports(&mut self) -> Vec<Report> {
        std::mem::take(&mut self.reports)
    }

    /// Sorts one message from the CLI. `turn` is the running turn, if any.
    pub fn handle(&mut self, message: &Value, turn: Option<&mut Turn>, process_id: &str) -> Handled {
        let here = || Handled::Here(Action::None, String::new());
        if message["type"] == "system" {
            match message["subtype"].as_str().unwrap_or_default() {
                "task_started" => self.started(message, turn),
                "task_progress" => self.progress(message),
                "task_notification" => self.notified(message),
                "background_tasks_changed" => self.roster(message),
                _ => return Handled::Turn,
            }
            return here();
        }
        let agent = message["request"]["agent_id"].as_str().and_then(|id| self.children.key(id));
        let parent = message["parent_tool_use_id"].as_str();
        if agent.is_some() || parent.is_some() {
            let key = agent.unwrap_or_else(|| {
                let parent = parent.unwrap_or_default();
                self.children.key(parent).unwrap_or_else(|| {
                    // Its launch was not seen: an agent inside a skill, say.
                    self.start(parent, Launch::default(), turn);
                    parent.to_owned()
                })
            });
            return self.of_child(&key, message, process_id);
        }
        match message["type"].as_str() {
            Some("assistant") => {
                self.reports.clear();
                self.launches(message, None, turn);
            }
            Some("stream_event") => self.reports.clear(),
            Some("user") => self.results(message, turn),
            _ => {}
        }
        Handled::Turn
    }

    fn start(&mut self, key: &str, launch: Launch, turn: Option<&mut Turn>) {
        let ordinal = turn.map(|turn| turn.records.take_ordinal());
        self.children.start(key, launch, ordinal, Turn::of);
    }

    /// Records the subagents an assistant message starts.
    fn launches(&mut self, message: &Value, owner: Option<&str>, mut turn: Option<&mut Turn>) {
        for block in message["message"]["content"].as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else { continue };
            if block["type"] != "tool_use" || !starts_subagent(name) || self.children.key(id).is_some() {
                continue;
            }
            let input = &block["input"];
            let prompt = trimmed(&input["prompt"]).or_else(|| trimmed(&input["script"])).unwrap_or_default();
            let title = trimmed(&input["description"]).or_else(|| trimmed(&input["name"]));
            let launch = Launch { prompt, title, model: trimmed(&input["model"]), owner: owner.map(str::to_owned) };
            self.start(id, launch, turn.as_deref_mut());
            if name == "Workflow" {
                self.children.update(id, |task| task["workflow"] = workflow::merge(None, &Value::Null));
            }
        }
    }

    /// The results that settle a subagent, or say its command goes on.
    fn results(&mut self, message: &Value, mut turn: Option<&mut Turn>) {
        let structured = &message["tool_use_result"];
        for block in message["message"]["content"].as_array().into_iter().flatten() {
            let Some(id) = block["tool_use_id"].as_str().filter(|_| block["type"] == "tool_result") else { continue };
            let text = result_text(&block["content"]);
            if let Some(key) = self.children.key(id) {
                let handles = workflow::handles(structured);
                let acknowledged = structured["isAsync"] == true || structured["status"] == "async_launched" || text.starts_with("Async agent launched successfully.");
                if block["is_error"] == true {
                    self.children.settle(&key, "failed", Some(text));
                } else if let Some(handles) = handles {
                    self.children.update(&key, |task| {
                        let mut workflow = workflow::merge(task.get("workflow"), &Value::Null);
                        workflow["runHandles"] = handles;
                        task["workflow"] = workflow;
                    });
                } else if !acknowledged {
                    self.children.settle(&key, "completed", Some(report_text(&text)));
                }
                continue;
            }
            let task_id = structured["backgroundTaskId"].as_str();
            if let Some(command) = self.commands.iter_mut().find(|command| command.tool.as_deref() == Some(id) || Some(command.task_id.as_str()) == task_id) {
                command.left |= task_id.is_some();
                if command.left {
                    if let Some(turn) = turn.as_deref_mut() {
                        turn.leave(id);
                    }
                } else {
                    let task_id = command.task_id.clone();
                    self.commands.retain(|command| command.task_id != task_id);
                }
            }
        }
    }

    fn of_child(&mut self, key: &str, message: &Value, process_id: &str) -> Handled {
        if message["type"] == "assistant" {
            self.launches(message, Some(key), None);
        } else if message["type"] == "user" {
            self.results(message, None);
        }
        let left: Vec<String> = self.commands.iter().filter(|command| command.left).filter_map(|command| command.tool.clone()).collect();
        let Some(child) = self.children.transcript(key) else { return Handled::Here(Action::None, String::new()) };
        left.iter().for_each(|tool| child.turn.leave(tool));
        let mut message = message.clone();
        if let Some(message) = message.as_object_mut() {
            message.remove("parent_tool_use_id");
        }
        if message["type"] == "assistant" {
            let said = result_text(&message["message"]["content"]);
            if !said.trim().is_empty() {
                child.said = Some(said);
            }
            // Each block comes as a message of its own, under the id of the whole.
            if message["uuid"].is_string() {
                message["message"]["id"] = message["uuid"].clone();
            }
        }
        let action = child.turn.handle(super::cli::Incoming::Message(message.clone()), process_id);
        let thread_id = child.thread_id.clone();
        let model = trimmed(&message["message"]["model"]).filter(|model| child.task["executedModel"] != model.as_str() && !model.starts_with('<'));
        if let Some(model) = model {
            self.children.update(key, |task| task["executedModel"] = json!(model));
        }
        Handled::Here(action, thread_id)
    }

    fn started(&mut self, message: &Value, turn: Option<&mut Turn>) {
        let Some(task_id) = message["task_id"].as_str() else { return };
        let tool = message["tool_use_id"].as_str();
        if message["task_type"] == "local_bash" {
            let mut command = Command {
                task_id: task_id.to_owned(),
                description: trimmed(&message["description"]),
                tool: tool.map(str::to_owned),
                thread_id: self.thread_id.clone(),
                item: None,
                run_id: Some(self.run_id.clone()).filter(|id| !id.is_empty()),
                monitor: false,
                left: message["is_backgrounded"] == true,
                parent: None,
            };
            if let Some(tool) = tool {
                let item = |turn: &Turn| turn.records.get(tool).and_then(|item| item["id"].as_str()).map(str::to_owned);
                if let Some(turn) = &turn {
                    command.item = item(turn);
                    command.monitor = turn.tool_name(tool) == Some("Monitor");
                }
                if command.item.is_none() {
                    let owner = self.children.iter().find_map(|(key, child)| Some((key.clone(), child.thread_id.clone(), item(&child.turn)?)));
                    if let Some((key, thread_id, item)) = owner {
                        (command.parent, command.thread_id, command.item) = (Some(key), thread_id, Some(item));
                    }
                }
            }
            self.commands.retain(|other| other.task_id != task_id);
            self.commands.push(command);
            return;
        }
        let known = self.children.key(task_id).or_else(|| tool.and_then(|tool| self.children.key(tool)));
        let key = known.unwrap_or_else(|| {
            let key = tool.unwrap_or(task_id);
            let prompt = trimmed(&message["prompt"]).unwrap_or_default();
            self.start(key, Launch { prompt, title: trimmed(&message["description"]), ..Launch::default() }, turn);
            key.to_owned()
        });
        self.children.alias(task_id, &key);
        if let Some(tool) = tool {
            self.children.alias(tool, &key);
        }
        if self.children.get(&key).is_some_and(|child| !child.running()) {
            self.children.reopen(&key);
        }
        self.children.update(&key, |task| {
            task["nativeTaskRef"]["nativeId"] = json!(task_id);
            if let Some(title) = trimmed(&message["description"]) {
                task["title"] = json!(title);
            }
            if workflow::is_of(message) {
                task["workflow"] = workflow::merge(task.get("workflow"), message);
            }
        });
    }

    fn progress(&mut self, message: &Value) {
        let Some(key) = message["task_id"].as_str().and_then(|id| self.children.key(id)) else { return };
        self.children.update(&key, |task| {
            let is_workflow = task.get("workflow").is_some() || workflow::is_of(message);
            if is_workflow {
                task["workflow"] = workflow::merge(task.get("workflow"), message);
            } else if let Some(progress) = trimmed(&message["description"]) {
                task["progress"] = json!(progress);
            }
        });
    }

    fn notified(&mut self, message: &Value) {
        let Some(task_id) = message["task_id"].as_str() else { return };
        let outcome = match message["status"].as_str() {
            Some("completed") => "completed",
            Some("stopped" | "killed") => "cancelled",
            _ => "failed",
        };
        if let Some(index) = self.commands.iter().position(|command| command.task_id == task_id) {
            let command = self.commands.remove(index);
            if !command.left {
                return;
            }
            let kind = if command.monitor { "monitor" } else { "command" };
            self.reports.push(Report { kind, label: command.description, outcome, child_thread: None, exit_code: None });
            if let Some(item) = command.item {
                self.ended.push(Ended { thread_id: command.thread_id, item, status: outcome, output: message["output_file"].as_str().map(PathBuf::from) });
            }
            return;
        }
        let Some(key) = self.children.key(task_id) else { return };
        if workflow::is_of(message) {
            self.children.update(&key, |task| task["workflow"] = workflow::merge(task.get("workflow"), message));
        }
        let Some(child) = self.children.get(&key) else { return };
        let was_running = child.running();
        let label = trimmed(&child.task["title"]);
        // Only the last message is a report; the summary of some tasks repeats their title.
        let summary = trimmed(&message["summary"]).filter(|summary| Some(summary) != label.as_ref());
        let result = child.said.clone().or(summary);
        // A foreground subagent's tool call has its answer, which the turn goes on from.
        if was_running && child.task["parentNodeId"].as_str().is_some_and(|node| node.starts_with("turn-node:")) {
            self.reports.push(Report { kind: "subagent", label, outcome, child_thread: Some(child.thread_id.clone()), exit_code: None });
        }
        self.children.settle(&key, outcome, result.filter(|_| was_running));
    }

    /// The commands the CLI counts as left running.
    fn roster(&mut self, message: &Value) {
        let listed = |id: &str| message["tasks"].as_array().into_iter().flatten().any(|task| task["task_id"] == id);
        for command in self.commands.iter_mut().filter(|command| listed(&command.task_id)) {
            command.left = true;
        }
    }

    /// The commands left running, as the UI's pending background tasks.
    fn pending(&self) -> Vec<Value> {
        let left = self.commands.iter().filter(|command| command.left);
        left.map(|command| {
            let mut task = json!({ "taskId": command.task_id, "kind": if command.monitor { "monitor" } else { "command" } });
            for (key, value) in [("description", &command.description), ("itemId", &command.item), ("nativeItemId", &command.tool), ("runId", &command.run_id), ("parentTaskId", &command.parent)] {
                if let Some(value) = value {
                    task[key] = json!(value);
                }
            }
            if command.thread_id != self.thread_id {
                task["sourceThreadId"] = json!(command.thread_id);
            }
            task
        })
        .collect()
    }

    /// The running commands: timeline row and task id.
    pub fn commands(&self) -> Vec<(String, String)> {
        self.commands.iter().filter_map(|command| Some((command.item.clone()?, command.task_id.clone()))).collect()
    }

    /// Records what changed. `turn_ended` shows the subagents too as work that goes on.
    pub async fn record(&mut self, state: &State, turn_ended: bool) {
        let pending = self.pending();
        if turn_ended || pending != self.published {
            self.children.publish(&pending, turn_ended);
            self.published = pending;
        }
        self.children.record(state).await;
        for ended in std::mem::take(&mut self.ended) {
            settle_command(state, ended).await;
        }
    }

    /// The process is gone, and what it ran with it.
    pub async fn lose(&mut self, state: &State) {
        for key in self.children.running() {
            self.children.settle(&key, "interrupted", None);
        }
        for command in std::mem::take(&mut self.commands).into_iter().filter(|command| command.left) {
            if let Some(item) = command.item {
                self.ended.push(Ended { thread_id: command.thread_id, item, status: "interrupted", output: None });
            }
        }
        self.record(state, true).await;
    }
}

async fn settle_command(state: &State, ended: Ended) {
    let output = match ended.output {
        Some(path) => tokio::task::spawn_blocking(move || tail(&path)).await.ok().flatten(),
        None => None,
    };
    let at = now();
    let written = state.threads.write(state, &ended.thread_id, None, |projection| {
        let item = projection.and_then(|p| array(p, "turnItems").iter().find(|item| item["id"] == ended.item.as_str() && item["status"] == "running"));
        Ok(item
            .map(|item| {
                let mut item = item.clone();
                item["status"] = json!(ended.status);
                item["completedAt"] = json!(at);
                item["updatedAt"] = json!(at);
                item["outputIndicatesFailure"] = json!(ended.status == "failed");
                if let Some(output) = output {
                    item["output"] = json!(output);
                }
                let run = item["runId"].as_str().map(str::to_owned);
                event("turn-item.updated", &ended.thread_id, run.as_deref(), item, &at)
            })
            .into_iter()
            .collect())
    });
    if let Err(error) = written.await {
        eprintln!("[claude] {}: {error}", ended.thread_id);
    }
}

/// The end of a command's output file.
fn tail(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(MAX_OUTPUT as u64))).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_OUTPUT as u64).read_to_end(&mut bytes).ok()?;
    let cut = if size > MAX_OUTPUT as u64 { bytes.iter().take(4).position(|byte| byte & 0xc0 != 0x80).unwrap_or(0) } else { 0 };
    Some(String::from_utf8_lossy(&bytes[cut..]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_use(parent: Option<&str>, id: &str, name: &str, input: Value) -> Value {
        json!({ "type": "assistant", "uuid": format!("u-{id}"), "parent_tool_use_id": parent, "message": { "id": "m", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } })
    }

    fn result(parent: Option<&str>, id: &str, text: &str, structured: Value) -> Value {
        json!({ "type": "user", "parent_tool_use_id": parent, "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": text }] }, "tool_use_result": structured })
    }

    fn system(subtype: &str, fields: Value) -> Value {
        let mut message = json!({ "type": "system", "subtype": subtype });
        fields.as_object().unwrap().iter().for_each(|(key, value)| message[key] = value.clone());
        message
    }

    #[test]
    fn a_foreground_subagent_ends_with_its_tool_result() {
        let mut background = Background::new("t");
        let mut turn = Turn::new("t", "r", None, 0);
        background.handle(&tool_use(None, "a1", "Agent", json!({ "description": "Find", "prompt": "Find it" })), Some(&mut turn), "p");
        background.handle(&system("task_started", json!({ "task_id": "k1", "tool_use_id": "a1", "description": "Find", "task_type": "local_agent" })), Some(&mut turn), "p");
        assert_eq!(background.children.get("a1").unwrap().task["nativeTaskRef"]["nativeId"], "k1");
        background.handle(&json!({ "type": "assistant", "uuid": "x", "parent_tool_use_id": "a1", "message": { "id": "m", "model": "claude-x", "content": [{ "type": "text", "text": "Found" }] } }), Some(&mut turn), "p");
        assert!(background.working());
        background.handle(&result(None, "a1", "Done\nagentId: k1 (use SendMessage with to: 'k1' to go on)\n<usage>x</usage>", Value::Null), Some(&mut turn), "p");
        let task = &background.children.get("a1").unwrap().task;
        assert_eq!((task["status"].as_str(), task["result"].as_str(), task["executedModel"].as_str()), (Some("completed"), Some("Done"), Some("claude-x")));
        assert!(!background.working() && !background.owes_turn());
    }

    #[test]
    fn a_background_subagent_waits_for_its_notification() {
        let mut background = Background::new("t");
        background.handle(&tool_use(None, "a1", "Agent", json!({ "description": "Find", "prompt": "p" })), None, "p");
        background.handle(&system("task_started", json!({ "task_id": "k1", "tool_use_id": "a1", "task_type": "local_agent" })), None, "p");
        background.handle(&result(None, "a1", "Async agent launched successfully.", json!({ "isAsync": true })), None, "p");
        assert!(background.working());
        background.handle(&system("task_notification", json!({ "task_id": "k1", "status": "completed", "summary": "Report" })), None, "p");
        assert_eq!(background.children.get("a1").unwrap().task["result"], "Report");
        assert!(!background.working() && background.owes_turn());
        background.handle(&json!({ "type": "stream_event", "parent_tool_use_id": null, "event": {} }), None, "p");
        assert!(!background.owes_turn());
    }

    #[test]
    fn a_command_left_running_is_pending_until_it_ends() {
        let mut background = Background::new("t");
        let mut turn = Turn::new("t", "r", None, 0);
        let call = tool_use(None, "b1", "Bash", json!({ "command": "sleep 9" }));
        background.handle(&call, Some(&mut turn), "p");
        turn.handle(super::super::cli::Incoming::Message(call), "p");
        background.handle(&system("task_started", json!({ "task_id": "k1", "tool_use_id": "b1", "task_type": "local_bash", "description": "Wait" })), Some(&mut turn), "p");
        assert!(!background.working());
        let answer = result(None, "b1", "Command running in background with ID: k1", json!({ "backgroundTaskId": "k1" }));
        background.handle(&answer, Some(&mut turn), "p");
        turn.handle(super::super::cli::Incoming::Message(answer), "p");
        assert_eq!(turn.records.get("b1").unwrap()["status"], "running");
        let pending = background.pending();
        assert_eq!((pending[0]["kind"].as_str(), pending[0]["itemId"] == turn.records.get("b1").unwrap()["id"]), (Some("command"), true));
        background.handle(&system("task_notification", json!({ "task_id": "k1", "status": "failed" })), None, "p");
        assert!(!background.working() && background.ended[0].status == "failed");
    }
}
