//! What Codex does beside a turn: subagents, each a Codex thread of its own on the same process,
//! and commands a turn left running. Codex tells the running turn of a subagent that ended, but
//! nobody once the turn is over: then Zerux starts a turn that says so.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::turn::{Action, Turn};
use super::{AppServer, INSTANCE_ID, Incoming};
use crate::State;
use crate::agent::Records;
use crate::live::Report;
use crate::subagents::{Children, Launch, Transcript};
use crate::threads::{array, event, now};

/// How much of a command and of its output the turn about its end is told.
const COMMAND_CHARS: usize = 200;
const OUTPUT_CHARS: usize = 1000;

impl Transcript for Turn {
    fn records(&mut self) -> &mut Records {
        &mut self.records
    }
}

/// A command left running, with its timeline row.
struct Command {
    native: String,
    process: Option<String>,
    item: Value,
    changed: bool,
    ended: bool,
}

/// Work that ended with no turn there to hear of it.
pub struct Ended {
    pub report: Report,
    /// What Codex is told.
    pub detail: String,
}

pub struct Background {
    pub children: Children<Turn>,
    native: String,
    /// The turn each subagent is on, to stop it.
    turns: HashMap<String, String>,
    commands: Vec<Command>,
    published: Vec<Value>,
    pub ended: Vec<Ended>,
    /// The last turn was stopped or failed: nothing goes on by itself.
    pub quiet: bool,
}

/// Where a message belongs.
pub enum Handled {
    Turn(Incoming),
    /// It was taken here; `Action` is owed on the thread named.
    Here(Action, String),
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars { text.to_owned() } else { format!("{}...", text.chars().take(chars).collect::<String>()) }
}

/// What Codex is told of a command that ended.
fn command_detail(item: &Value) -> String {
    let exit = item["exitCode"].as_i64().map(|code| format!(" (exit {code})")).unwrap_or_default();
    let header = format!("Background command completed{exit}: {}", cut(item["input"].as_str().unwrap_or_default(), COMMAND_CHARS));
    let output = item["output"].as_str().unwrap_or_default().trim_end();
    if output.is_empty() {
        return header;
    }
    let left_out = output.chars().count().saturating_sub(OUTPUT_CHARS);
    let tail: String = output.chars().skip(left_out).collect();
    format!("{header}\n\nOutput tail:\n{}{tail}", if left_out > 0 { "..." } else { "" })
}

fn user_text(item: &Value) -> String {
    item["content"].as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n")
}

impl Background {
    pub fn new(thread_id: &str, native: &str) -> Background {
        Background { children: Children::new(INSTANCE_ID, thread_id), native: native.to_owned(), turns: HashMap::new(), commands: Vec::new(), published: Vec::new(), ended: Vec::new(), quiet: false }
    }

    pub fn working(&self) -> bool {
        !self.commands.is_empty() || !self.children.running().is_empty()
    }

    /// Sorts one message. `turn` is the running turn, if any.
    pub fn handle(&mut self, incoming: Incoming, turn: Option<&mut Turn>, server: &AppServer) -> Handled {
        let params = match &incoming {
            Incoming::Notification { params, .. } | Incoming::Request { params, .. } => params,
            Incoming::Closed => return Handled::Turn(incoming),
        };
        let here = || Handled::Here(Action::None, String::new());
        let child = params["threadId"].as_str().filter(|thread| *thread != self.native).map(str::to_owned);
        if let Incoming::Notification { method, params } = &incoming {
            let item = &params["item"];
            if matches!(method.as_str(), "item/started" | "item/completed") && matches!(item["type"].as_str(), Some("collabAgentToolCall" | "subAgentActivity")) {
                self.collab(item, child.as_deref(), turn, server);
                return here();
            }
        }
        if let Some(key) = child {
            return self.of_child(&key, incoming, turn.is_some(), &server.session_id);
        }
        if let Incoming::Notification { method, params } = &incoming {
            let native = params["itemId"].as_str().or(params["item"]["id"].as_str()).unwrap_or_default();
            if let Some(command) = self.commands.iter_mut().find(|command| command.native == native) {
                match method.as_str() {
                    "item/commandExecution/outputDelta" => {
                        Records::append_capped(&mut command.item, "output", params["delta"].as_str().unwrap_or_default());
                        command.changed = true;
                    }
                    "item/completed" => {
                        command.finish(&params["item"]);
                        if !self.quiet {
                            self.ended.push(command.told());
                        }
                    }
                    _ => {}
                }
                return here();
            }
        }
        Handled::Turn(incoming)
    }

    /// A tool call about subagents: one that starts them, or that tells how they are.
    fn collab(&mut self, item: &Value, owner: Option<&str>, turn: Option<&mut Turn>, server: &AppServer) {
        let mut turn = turn;
        let text = |value: &Value| value.as_str().filter(|text| !text.trim().is_empty()).map(str::to_owned);
        if item["type"] == "subAgentActivity" {
            let Some(key) = item["agentThreadId"].as_str().filter(|key| *key != self.native) else { return };
            match item["kind"].as_str().unwrap_or_default() {
                "started" | "interacted" => {
                    let launch = Launch { title: text(&item["agentPath"]), model: text(&item["model"]), owner: owner.map(str::to_owned), ..Launch::default() };
                    self.start(key, launch, turn, server);
                }
                "interrupted" => self.children.settle(key, "interrupted", None),
                "completed" => self.children.settle(key, "completed", None),
                _ => {}
            }
            return;
        }
        if item["tool"] == "spawnAgent" {
            for key in item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let launch = Launch { prompt: text(&item["prompt"]).unwrap_or_default(), model: text(&item["model"]), owner: owner.map(str::to_owned), title: None };
                self.start(key, launch, turn.as_deref_mut(), server);
            }
            return;
        }
        for (key, agent) in item["agentsStates"].as_object().into_iter().flatten() {
            let status = match agent["status"].as_str() {
                Some("completed") => "completed",
                Some("interrupted") => "interrupted",
                Some("shutdown") => "cancelled",
                Some("errored" | "notFound") => "failed",
                _ => continue,
            };
            self.children.settle(key, status, text(&agent["message"]));
        }
    }

    fn start(&mut self, key: &str, launch: Launch, turn: Option<&mut Turn>, server: &AppServer) {
        if self.children.get(key).is_some() {
            return;
        }
        let full_access = turn.as_ref().is_some_and(|turn| turn.full_access);
        let ordinal = turn.map(|turn| turn.records.take_ordinal());
        self.children.start(key, launch, ordinal, |records| {
            let mut turn = Turn::of(records);
            turn.full_access = full_access;
            turn
        });
        server.follow(key, &self.native);
    }

    fn of_child(&mut self, key: &str, incoming: Incoming, turn_runs: bool, session_id: &str) -> Handled {
        let here = || Handled::Here(Action::None, String::new());
        let Some(child) = self.children.get(key) else { return here() };
        let (running, thread_id) = (child.running(), child.thread_id.clone());
        let direct = child.task["parentNodeId"].as_str().is_some_and(|node| node.starts_with("turn-node:"));
        if let Incoming::Notification { method, params } = &incoming {
            let item = &params["item"];
            match (method.as_str(), item["type"].as_str()) {
                ("turn/started", _) => {
                    self.turns.insert(key.to_owned(), params["turn"]["id"].as_str().unwrap_or_default().to_owned());
                    if !running {
                        self.children.reopen(key);
                    }
                    return here();
                }
                ("turn/completed", _) => {
                    self.turns.remove(key);
                    let failure = params["turn"]["error"]["message"].as_str().map(str::to_owned);
                    let status = match params["turn"]["status"].as_str() {
                        Some("interrupted") => "interrupted",
                        Some("failed") => "failed",
                        _ => "completed",
                    };
                    self.children.settle(key, status, failure);
                    if running && direct && !turn_runs && !self.quiet && status != "interrupted" {
                        self.ended.extend(self.told(key, status));
                    }
                    return here();
                }
                ("item/completed", Some("userMessage")) => {
                    let text = user_text(item);
                    let first = !child.spoken_to;
                    let known = first && !child.task["prompt"].as_str().unwrap_or_default().trim().is_empty();
                    if !known && !text.trim().is_empty() {
                        self.children.hear(key, text);
                    }
                    if let Some(child) = self.children.transcript(key) {
                        child.spoken_to = true;
                    }
                    return here();
                }
                _ => {}
            }
        }
        let said = match &incoming {
            Incoming::Notification { method, params } if method == "item/completed" && params["item"]["type"] == "agentMessage" => params["item"]["text"].as_str().map(str::to_owned),
            _ => None,
        };
        let Some(child) = self.children.transcript(key) else { return here() };
        if said.as_ref().is_some_and(|text| !text.trim().is_empty()) {
            child.said = said;
        }
        Handled::Here(child.turn.handle(incoming, session_id), thread_id)
    }

    /// What to tell Codex of subagent `key`, which ended.
    fn told(&self, key: &str, outcome: &'static str) -> Option<Ended> {
        let child = self.children.get(key)?;
        let named = |field: &str| child.task[field].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
        let label = named("title").or_else(|| named("prompt"));
        let header = format!("Subagent {outcome}: {}", label.as_deref().unwrap_or(key));
        let detail = named("result").map_or_else(|| header.clone(), |result| format!("{header}\n\nResult:\n{result}"));
        Some(Ended { report: Report { kind: "subagent", label, outcome, child_thread: Some(child.thread_id.clone()), exit_code: None }, detail })
    }

    /// Takes over the commands the ended turn left running: those whose process still lives.
    /// Codex may end a turn without a word on a command that is done, which then ends as
    /// cancelled, its result unknown.
    pub async fn leave(&mut self, turn: &mut Turn, server: &AppServer) {
        let open = turn.records.open_commands();
        if open.is_empty() {
            return;
        }
        let mut live: Vec<String> = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let mut params = json!({ "threadId": self.native });
            if !cursor.is_null() {
                params["cursor"] = cursor;
            }
            // A Codex without the method has no command outlive its turn.
            let Ok(page) = server.request("thread/backgroundTerminals/list", params).await else { break };
            live.extend(page["data"].as_array().into_iter().flatten().filter_map(|terminal| terminal["processId"].as_str().map(str::to_owned)));
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                break;
            }
        }
        for (native, item) in open {
            let process = turn.processes.get(&native).cloned();
            if process.as_ref().is_some_and(|process| live.contains(process)) {
                self.commands.push(Command { native, process, item, changed: false, ended: false });
            } else {
                Records::settle(turn.records.item(&native, "command_execution", json!({})), "cancelled");
            }
        }
    }

    fn pending(&self) -> Vec<Value> {
        let task = |command: &Command| {
            let mut task = json!({
                "taskId": command.process.as_deref().unwrap_or(&command.native), "kind": "command", "description": command.item["input"], "command": command.item["input"],
                "itemId": command.item["id"], "nativeItemId": command.native, "runId": command.item["runId"],
            });
            if command.item["input"].as_str().is_none_or(|text| text.trim().is_empty()) {
                task["description"] = json!("Command");
            }
            task
        };
        self.commands.iter().filter(|command| !command.ended).map(task).collect()
    }

    /// Records what changed. `turn_ended` shows the subagents too as work that goes on.
    pub async fn record(&mut self, state: &State, turn_ended: bool) {
        let pending = self.pending();
        if turn_ended || pending != self.published {
            self.children.publish(&pending, turn_ended);
            self.published = pending;
        }
        self.children.record(state).await;
        for command in self.commands.iter_mut().filter(|command| command.changed) {
            command.changed = false;
            let at = now();
            command.item["updatedAt"] = json!(at);
            let item = &command.item;
            let thread_id = item["threadId"].as_str().unwrap_or_default();
            let written = state.threads.write(state, thread_id, None, |projection| {
                let open = projection.is_some_and(|p| array(p, "turnItems").iter().any(|stored| stored["id"] == item["id"] && stored["status"] == "running"));
                Ok(open.then(|| event("turn-item.updated", thread_id, item["runId"].as_str(), item.clone(), &at)).into_iter().collect())
            });
            if let Err(error) = written.await {
                eprintln!("[codex] {thread_id}: {error}");
            }
        }
        self.commands.retain(|command| !command.ended);
    }

    /// Ends the work: asks Codex to stop it, and records it as interrupted.
    pub async fn stop(&mut self, state: &State, server: &AppServer) {
        for (thread, turn) in std::mem::take(&mut self.turns) {
            if let Err(error) = server.request("turn/interrupt", json!({ "threadId": thread, "turnId": turn })).await {
                eprintln!("[codex] interrupt subagent {thread}: {error}");
            }
        }
        for command in &mut self.commands {
            if let Some(process) = &command.process {
                if let Err(error) = server.request("thread/backgroundTerminals/terminate", json!({ "threadId": self.native, "processId": process })).await {
                    eprintln!("[codex] stop command {process}: {error}");
                }
            }
            Records::settle(&mut command.item, "interrupted");
            (command.changed, command.ended) = (true, true);
        }
        for key in self.children.running() {
            self.children.settle(&key, "interrupted", None);
        }
        self.record(state, true).await;
    }
}

impl Command {
    fn finish(&mut self, item: &Value) {
        if let Some(output) = item["aggregatedOutput"].as_str() {
            self.item["output"] = json!(output);
        }
        let code = item["exitCode"].as_i64();
        if let Some(code) = code {
            self.item["exitCode"] = json!(code);
            self.item["outputIndicatesFailure"] = json!(code != 0);
        }
        Records::settle(&mut self.item, if code.is_some_and(|code| code != 0) || item["status"] == "failed" { "failed" } else { "completed" });
        (self.changed, self.ended) = (true, true);
    }

    fn told(&self) -> Ended {
        let exit_code = self.item["exitCode"].as_i64();
        let outcome = match exit_code {
            Some(0) => "completed",
            Some(_) => "failed",
            None => "unknown",
        };
        let label = self.item["input"].as_str().map(str::to_owned);
        Ended { report: Report { kind: "command", label, outcome, child_thread: None, exit_code }, detail: command_detail(&self.item) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_hears_the_end_of_a_long_output() {
        let item = json!({ "input": "make", "exitCode": 2, "output": format!("{}end\n", "x".repeat(OUTPUT_CHARS)) });
        let detail = command_detail(&item);
        assert!(detail.starts_with("Background command completed (exit 2): make\n\nOutput tail:\n...xxx") && detail.ends_with("xend"), "{detail}");
        assert_eq!(command_detail(&json!({ "input": "true", "output": "" })), "Background command completed: true");
    }
}
