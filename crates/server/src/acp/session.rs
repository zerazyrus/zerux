//! Opening an ACP agent and a session in it: `initialize`, then a new session or the one an
//! earlier run had.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::config::Setup;
use super::rpc::{Connection, Failure, Incoming, Launch, NO_METHOD};

/// A package may still be fetched as the agent starts.
pub const START_WAIT: Duration = Duration::from_secs(120);
pub const CALL_WAIT: Duration = Duration::from_secs(60);

pub struct Agent {
    pub connection: Arc<Connection>,
    pub incoming: mpsc::UnboundedReceiver<Incoming>,
    /// The `initialize` answer.
    pub init: Value,
}

/// An open session.
pub struct Opened {
    pub id: String,
    pub setup: Setup,
    /// The conversation is the one asked for, not a new one.
    pub resumed: bool,
    /// What the agent reported while it opened; for `session/load` the whole conversation.
    pub updates: Vec<Value>,
}

impl Agent {
    pub async fn start(launch: &Launch, cwd: &Path) -> Result<Agent, Failure> {
        let (connection, incoming) = Connection::start(launch, cwd)?;
        let mut agent = Agent { connection, incoming, init: Value::Null };
        let hello = json!({
            "protocolVersion": 1,
            "clientInfo": { "name": "zerux", "title": "Zerux", "version": *crate::environment::SERVER_VERSION },
            "clientCapabilities": { "fs": { "readTextFile": true, "writeTextFile": false }, "terminal": true, "elicitation": { "form": {}, "url": {} }, "_meta": { "terminal-auth": true } },
        });
        let (init, _) = agent.call("initialize", hello, START_WAIT).await?;
        if init["protocolVersion"] != 1 {
            return Err(Failure::local(format!("The agent speaks version {} of the Agent Client Protocol; Zerux speaks version 1.", init["protocolVersion"])));
        }
        agent.init = init;
        Ok(agent)
    }

    /// A request answered with nobody watching: what the agent asks meanwhile is refused.
    /// Returns the updates that came before the answer too.
    pub async fn call(&mut self, method: &str, params: Value, wait: Duration) -> Result<(Value, Vec<Value>), Failure> {
        let mut answer = self.connection.request(method, params).await?;
        let mut updates = Vec::new();
        let deadline = tokio::time::sleep(wait);
        tokio::pin!(deadline);
        let result = loop {
            tokio::select! {
                result = &mut answer => break result.unwrap_or_else(|_| Err(self.connection.stopped()))?,
                message = self.incoming.recv() => match message {
                    Some(Incoming::Notification { method, params }) if method == "session/update" => updates.push(params["update"].clone()),
                    Some(Incoming::Notification { .. }) => {}
                    Some(Incoming::Request { id, method, .. }) => self.connection.respond(&id, Err(Failure { code: NO_METHOD, message: format!("{method} is not available now.") })).await,
                    Some(Incoming::Closed) | None => return Err(self.connection.stopped()),
                },
                () = &mut deadline => return Err(Failure::local(format!("The agent did not answer {method} within {} seconds.", wait.as_secs()))),
            }
        };
        updates.extend(self.waiting());
        Ok((result, updates))
    }

    /// The updates that already arrived.
    pub fn waiting(&mut self) -> Vec<Value> {
        let next = || self.incoming.try_recv().ok();
        std::iter::from_fn(next).filter_map(|message| match message {
            Incoming::Notification { method, params } if method == "session/update" => Some(params["update"].clone()),
            _ => None,
        }).collect()
    }

    fn capability(&self) -> &Value {
        &self.init["agentCapabilities"]
    }

    /// Whether the agent has `session/<name>` (`list`, `resume`, `delete`, `close`).
    pub fn can(&self, name: &str) -> bool {
        self.capability()["sessionCapabilities"][name].is_object()
    }

    pub fn can_load(&self) -> bool {
        self.capability()["loadSession"] == true
    }

    pub fn can_configure_providers(&self) -> bool {
        self.capability()["providers"].is_object()
    }

    pub fn can_log_out(&self) -> bool {
        self.capability()["auth"]["logout"].is_object()
    }

    pub fn takes_images(&self) -> bool {
        self.capability()["promptCapabilities"]["image"] == true
    }

    pub fn takes_http_servers(&self) -> bool {
        self.capability()["mcpCapabilities"]["http"] == true
    }

    /// Opens session `earlier`, or a new one where the agent cannot go back to it.
    pub async fn open(&mut self, cwd: &str, servers: Value, earlier: Option<&str>) -> Result<Opened, Failure> {
        let way = if self.can("resume") { Some("session/resume") } else { self.can_load().then_some("session/load") };
        if let (Some(id), Some(way)) = (earlier, way) {
            match self.call(way, json!({ "sessionId": id, "cwd": cwd, "mcpServers": servers }), START_WAIT).await {
                Ok((reply, updates)) => {
                    let mut setup = Setup::open(&reply);
                    for update in &updates { setup.update(update); }
                    return Ok(Opened { id: id.to_owned(), setup, resumed: true, updates });
                }
                Err(failure) if failure.needs_sign_in() || !self.connection.alive() => return Err(failure),
                Err(failure) => eprintln!("[acp] {way}: {}", failure.message),
            }
        }
        let (reply, updates) = self.call("session/new", json!({ "cwd": cwd, "mcpServers": servers }), START_WAIT).await?;
        let id = reply["sessionId"].as_str().filter(|id| !id.is_empty()).ok_or_else(|| Failure::local("The agent opened no session."))?.to_owned();
        let mut setup = Setup::open(&reply);
        for update in &updates { setup.update(update); }
        Ok(Opened { id, setup, resumed: false, updates })
    }
}

/// The last list of commands among `updates`.
pub fn commands_in(updates: &[Value]) -> Option<&Value> {
    updates.iter().rev().find(|update| update["sessionUpdate"] == "available_commands_update").map(|update| &update["availableCommands"])
}
