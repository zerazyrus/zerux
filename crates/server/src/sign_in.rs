//! A provider's sign-in as the UI follows it: one flow at a time
//! per provider instance, streamed through `provider.auth.subscribe`. Each agent runs its own steps and
//! reports them here; the user's answers (a key, a pasted code) reach the step waiting on them.

use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(Clone)]
struct Flow {
    phase: &'static str,
    flow_id: Option<String>,
    url: Option<String>,
    message: Option<String>,
    interaction: Value,
}

impl Flow {
    fn idle(message: Option<String>) -> Flow {
        Flow { phase: "idle", flow_id: None, url: None, message, interaction: Value::Null }
    }

    fn going(&self) -> bool {
        matches!(self.phase, "starting" | "waiting" | "verifying")
    }
}

/// What the user answered to the flow's interaction.
#[derive(Debug)]
pub enum Answer {
    /// `provider.auth.respond`: credentials, or a browser `accept`.
    Response(Value),
    /// `provider.auth.complete`: the pasted code or final URL.
    Callback(String),
}

pub struct Flows {
    instance: String,
    methods: Mutex<Value>,
    flow: Mutex<Flow>,
    pub changes: broadcast::Sender<Value>,
    /// Ends the going flow.
    cancel: Mutex<Option<watch::Sender<bool>>>,
    /// The step of the going flow that waits on the user.
    answer: Mutex<Option<oneshot::Sender<Answer>>>,
    /// The terminal of the going flow, which takes any number of answers.
    input: Mutex<Option<mpsc::UnboundedSender<Value>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Waits until `cancelled` turns true.
pub async fn until_cancelled(cancelled: &mut watch::Receiver<bool>) {
    while !*cancelled.borrow() {
        if cancelled.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

impl Flows {
    pub fn new(instance: &str, methods: Value) -> Flows {
        Flows {
            instance: instance.to_owned(),
            methods: Mutex::new(methods),
            input: Mutex::new(None),
            flow: Mutex::new(Flow::idle(None)),
            changes: broadcast::channel(16).0,
            cancel: Mutex::new(None),
            answer: Mutex::new(None),
        }
    }

    fn wire_of(&self, flow: &Flow) -> Value {
        json!({
            "instanceId": self.instance,
            "phase": flow.phase,
            "flowId": flow.flow_id,
            "authorizationUrl": flow.url,
            "expiresAt": null,
            "message": flow.message,
            "methods": *lock(&self.methods),
            "interaction": flow.interaction,
            "credentialOwner": "provider",
        })
    }

    pub fn wire(&self) -> Value {
        self.wire_of(&lock(&self.flow))
    }

    pub fn active(&self) -> bool {
        lock(&self.flow).going()
    }

    /// The `ProviderSetupError` for this provider.
    pub fn error(&self, operation: &str, detail: &str) -> Value {
        json!({ "_tag": "ProviderSetupError", "instanceId": self.instance, "operation": operation, "detail": detail })
    }

    /// Changes the flow `flow_id`, unless another flow has taken its place.
    fn set(&self, flow_id: &str, change: impl FnOnce(&mut Flow)) -> Option<Value> {
        let mut flow = lock(&self.flow);
        if flow.flow_id.as_deref() != Some(flow_id) {
            return None;
        }
        change(&mut flow);
        let wire = self.wire_of(&flow);
        let _ = self.changes.send(wire.clone());
        Some(wire)
    }

    fn replace(&self, next: Flow) -> Value {
        let wire = self.wire_of(&next);
        *lock(&self.flow) = next;
        let _ = self.changes.send(wire.clone());
        wire
    }

    /// Starts a new flow, ending any still going: its id, the signal that it was cancelled,
    /// and its first state for the UI.
    pub fn begin(&self) -> (String, watch::Receiver<bool>, Value) {
        if let Some(cancel) = lock(&self.cancel).take() {
            let _ = cancel.send(true);
        }
        lock(&self.answer).take();
        let flow_id = uuid::Uuid::new_v4().to_string();
        let (cancel, cancelled) = watch::channel(false);
        *lock(&self.cancel) = Some(cancel);
        let wire = self.replace(Flow { phase: "starting", flow_id: Some(flow_id.clone()), url: None, message: None, interaction: Value::Null });
        (flow_id, cancelled, wire)
    }

    /// The flow shows `interaction` (and the sign-in link) and waits on the user, whose answer
    /// arrives on the receiver.
    pub fn wait(&self, flow_id: &str, url: Option<String>, interaction: Value) -> oneshot::Receiver<Answer> {
        let (sender, answer) = oneshot::channel();
        *lock(&self.answer) = Some(sender);
        self.set(flow_id, |flow| {
            flow.phase = "waiting";
            flow.url = url;
            flow.interaction = interaction;
        });
        answer
    }

    /// The ways to sign in, once the agent told them.
    pub fn set_methods(&self, methods: Value) {
        *lock(&self.methods) = methods;
        let _ = self.changes.send(self.wire());
    }

    /// The flow is a terminal; what the user types there arrives on the receiver.
    pub fn open_terminal(&self) -> mpsc::UnboundedReceiver<Value> {
        let (sender, typed) = mpsc::unbounded_channel();
        *lock(&self.input) = Some(sender);
        typed
    }

    /// The terminal's last output, which ends `offset` UTF-16 units into all it printed: the UI
    /// writes what lies past the offset it had.
    pub fn show_terminal(&self, flow_id: &str, output: &str, offset: usize) {
        self.set(flow_id, |flow| {
            flow.phase = "waiting";
            flow.interaction = json!({ "type": "terminal", "id": "terminal", "output": output, "outputOffset": offset });
        });
    }

    /// The agent says sign-in worked; it is being checked.
    pub fn verifying(&self, flow_id: &str) {
        self.set(flow_id, |flow| flow.phase = "verifying");
    }

    /// The flow ended: `Ok` with the message of a success, `Err` with why it failed.
    pub fn end(&self, flow_id: &str, outcome: Result<String, String>) {
        lock(&self.answer).take();
        lock(&self.input).take();
        self.set(flow_id, |flow| {
            let (phase, message) = match outcome {
                Ok(message) => ("succeeded", message),
                Err(message) => ("failed", message),
            };
            flow.phase = phase;
            flow.interaction = Value::Null;
            flow.message = Some(message);
        });
    }

    fn deliver(&self, flow_id: &str, answer: Answer) -> Result<Value, Value> {
        if lock(&self.flow).flow_id.as_deref() != Some(flow_id) {
            return Err(self.error("respond", "This sign-in has ended. Start again."));
        }
        let sender = lock(&self.answer).take().ok_or_else(|| self.error("respond", "This sign-in is not waiting for an answer."))?;
        let _ = sender.send(answer);
        Ok(self.wire())
    }

    /// `provider.auth.respond`: the user's answer to the flow's interaction.
    pub fn respond(&self, flow_id: &str, response: &Value) -> Result<Value, Value> {
        match response["type"].as_str() {
            Some("browser") if response["action"] == "decline" => Ok(self.cancel(flow_id)),
            // The agent opens the page only once the user agrees.
            Some("browser") if lock(&self.flow).interaction["requiresConsent"] == true => self.deliver(flow_id, Answer::Response(response.clone())),
            // Opening the link needs nothing from the step waiting on the browser.
            Some("browser") => Ok(self.wire()),
            Some("terminal") if lock(&self.flow).flow_id.as_deref() == Some(flow_id) => {
                let sent = lock(&self.input).as_ref().is_some_and(|input| input.send(response.clone()).is_ok());
                if sent { Ok(self.wire()) } else { Err(self.error("respond", "The sign-in terminal has closed.")) }
            }
            Some("credentials") => self.deliver(flow_id, Answer::Response(response.clone())),
            _ => Err(self.error("respond", "This sign-in does not take this answer.")),
        }
    }

    /// `provider.auth.complete`: the code or URL the user pasted.
    pub fn complete(&self, flow_id: &str, callback: &str) -> Result<Value, Value> {
        let callback = callback.trim();
        if callback.is_empty() {
            return Err(self.error("complete", "Paste the code first."));
        }
        self.deliver(flow_id, Answer::Callback(callback.to_owned()))
    }

    pub fn cancel(&self, flow_id: &str) -> Value {
        if lock(&self.flow).flow_id.as_deref() == Some(flow_id) {
            if let Some(cancel) = lock(&self.cancel).take() {
                let _ = cancel.send(true);
            }
            lock(&self.answer).take();
        }
        self.set(flow_id, |flow| {
            if flow.going() {
                flow.phase = "cancelled";
                flow.url = None;
                flow.interaction = Value::Null;
                flow.message = None;
            }
        })
        .unwrap_or_else(|| self.wire())
    }

    /// Signed out: no flow, with `message`.
    pub fn signed_out(&self, message: &str) -> Value {
        self.replace(Flow::idle(Some(message.to_owned())))
    }
}
