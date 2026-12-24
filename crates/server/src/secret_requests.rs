//! Secrets that must not enter a conversation: a key pasted into the
//! composer goes to a file only the user can read, whose path the message names; the answer to an
//! agent's secret card is kept under a one-use reference. Both are deleted after a day.
//!
//! A secret can also be named by where a password manager keeps it; the 1Password CLI reads it.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde_json::{Map, Value, json};
use zerux_protocol::Exit;

use crate::scheduled::{hex, hmac};
use crate::threads::{array, event, is_active_run, new_id, now};
use crate::{State, agent};

const PREFIX: &str = "secret-ref:";
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// Long enough to reach for a fingerprint reader.
const READ_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_PASTED: usize = 4096;

pub struct SecretRequests {
    /// `<data>/secrets`, with the pasted keys in `files/`.
    dir: PathBuf,
    /// Held over a read and its delete, so a reference is used once.
    lock: Mutex<()>,
    /// One answer at a time: two would each keep some of their fields on one card.
    answering: tokio::sync::Mutex<()>,
}

fn failure(reason: &str) -> Value {
    json!({ "_tag": "SecretRequestError", "reason": reason })
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Writes a file only the user can read, whole or not at all.
fn write_private(file: &Path, contents: &[u8]) -> std::io::Result<()> {
    private_dir(file.parent().unwrap_or(Path::new("/")))?;
    let partial = file.with_extension("partial");
    let _ = fs::remove_file(&partial);
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&partial)?.write_all(contents)?;
    fs::rename(partial, file)
}

fn remove(file: &Path) -> std::io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl SecretRequests {
    pub fn new(data_dir: &Path) -> SecretRequests {
        SecretRequests { dir: data_dir.join("secrets"), lock: Mutex::default(), answering: Default::default() }
    }

    /// Deletes what is older than a day: as the server starts, and a day after each write.
    pub fn sweep(&self) {
        let old = |entry: &fs::DirEntry| entry.metadata().and_then(|m| m.modified()).is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > KEPT));
        let answers = fs::read_dir(&self.dir).into_iter().flatten().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("secret-request-") && entry.path().extension().is_some());
        let files = fs::read_dir(self.dir.join("files")).into_iter().flatten().flatten();
        for entry in answers.chain(files).filter(old) {
            if let Err(error) = fs::remove_file(entry.path()) {
                eprintln!("[secrets] could not delete an expired secret: {error}");
            }
        }
    }

    /// The reference of a card's answer. It follows from the card, so its asker finds it again,
    /// and nobody else can work it out.
    fn reference(&self, thread_id: &str, item_id: &str, field: Option<&str>) -> std::io::Result<String> {
        let salt_file = self.dir.join("secret-request-salt");
        let salt = match fs::read(&salt_file) {
            Ok(salt) if !salt.is_empty() => salt,
            _ => {
                let mut salt = [0u8; 32];
                getrandom::fill(&mut salt).map_err(std::io::Error::other)?;
                write_private(&salt_file, &salt)?;
                salt.to_vec()
            }
        };
        let name = [Some(thread_id), Some(item_id), field].into_iter().flatten().collect::<Vec<_>>().join("\0");
        Ok(format!("{PREFIX}{}", &hex(&hmac(&salt, name.as_bytes()))[..32]))
    }

    fn file_of(&self, reference: &str) -> Option<PathBuf> {
        let id = reference.strip_prefix(PREFIX).filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))?;
        Some(self.dir.join(format!("secret-request-{id}.bin")))
    }

    /// The value behind a reference of the project, which is then gone.
    pub fn consume(&self, reference: &str, project_id: &str) -> Result<String, String> {
        const UNAVAILABLE: &str = "That secretRef was already used or does not exist. Ask the user again with request_secret.";
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let file = self.file_of(reference).ok_or("That secretRef is not valid.")?;
        let stored: Value = fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(UNAVAILABLE)?;
        let value = stored["value"].as_str().filter(|_| stored["projectId"] == project_id).ok_or(UNAVAILABLE)?;
        // One that cannot be deleted is not handed out, or it could be used twice.
        remove(&file).map_err(|_| "Could not use that secretRef. Try again.")?;
        Ok(value.to_owned())
    }

    fn paste(&self, value: &str) -> std::io::Result<PathBuf> {
        let file = self.dir.join("files").join(new_id().replace('-', ""));
        write_private(&file, value.as_bytes())?;
        Ok(file)
    }

    /// Keeps the values of a card's fields and forgets those left out.
    fn keep(&self, thread_id: &str, item: &Value, project_id: &Value, values: &[(Option<&str>, String)]) -> std::io::Result<()> {
        let item_id = item["id"].as_str().unwrap_or_default();
        for field in fields(item) {
            let file = self.file_of(&self.reference(thread_id, item_id, field)?).ok_or(std::io::ErrorKind::InvalidData)?;
            match values.iter().find(|(name, _)| *name == field) {
                Some((_, value)) => write_private(&file, json!({ "projectId": project_id, "value": value }).to_string().as_bytes())?,
                None => remove(&file)?,
            }
        }
        Ok(())
    }

    /// What the asker of a saved card gets: files its commands can read, or the reference.
    pub fn hand_out(&self, thread_id: &str, item: &Value, project_id: &Value, file: bool) -> Result<Value, String> {
        let failed = |error: std::io::Error| format!("Could not store the secret: {error}");
        let item_id = item["id"].as_str().unwrap_or_default();
        if !file {
            return Ok(json!({ "status": "saved", "secretRef": self.reference(thread_id, item_id, None).map_err(failed)? }));
        }
        let mut files = Map::new();
        for field in fields(item) {
            let reference = self.reference(thread_id, item_id, field).map_err(failed)?;
            // An optional field left empty has no value.
            match self.consume(&reference, project_id.as_str().unwrap_or_default()) {
                Ok(value) => files.insert(field.unwrap_or_default().to_owned(), json!(self.paste(&value).map_err(failed)?)),
                Err(_) => continue,
            };
        }
        match files.remove("") {
            Some(file) => Ok(json!({ "status": "saved", "file": file })),
            None if files.is_empty() => Err("That answer was already handed out. Ask again if it is still needed.".to_owned()),
            None => Ok(json!({ "status": "saved", "files": files })),
        }
    }

    /// Keeps a value the user already typed into the chat.
    pub fn keep_for_agent(&self, thread_id: &str, item: &Value, project_id: &Value, value: &str, file: bool) -> Result<Value, String> {
        self.keep(thread_id, item, project_id, &[(None, value.to_owned())]).map_err(|error| format!("Could not store the secret: {error}"))?;
        self.hand_out(thread_id, item, project_id, file)
    }
}

/// The names of what a card asks for; None is the value of a card without fields.
fn fields(item: &Value) -> Vec<Option<&str>> {
    match item["fields"].as_array() {
        Some(fields) => fields.iter().map(|field| field["name"].as_str()).collect(),
        None => vec![None],
    }
}

/// The answer per field; None when it does not fit what the card asks for.
fn answer_values<'a>(item: &'a Value, answer: &Value) -> Option<Vec<(Option<&'a str>, String)>> {
    let text = |value: &Value| value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
    let Some(fields) = item["fields"].as_array() else { return Some(vec![(None, text(&answer["secret"])?)]) };
    let given: &Map<String, Value> = answer["values"].as_object()?;
    let mut values = Vec::new();
    for field in fields {
        let name = field["name"].as_str()?;
        match given.get(name) {
            Some(value) => values.push((Some(name), text(value)?)),
            None if field["optional"] == true => {}
            None => return None,
        }
    }
    (!values.is_empty() && values.len() == given.len()).then_some(values)
}

/// The name the user gave the password manager of `reference`.
fn provider_label(state: &State, reference: &Value) -> String {
    let id = reference["provider"].as_str().unwrap_or_default();
    let settings = state.settings.full();
    settings.get("secretProviders").and_then(|all| all[id]["label"].as_str()).map(str::trim).filter(|label| !label.is_empty()).unwrap_or(id).to_owned()
}

/// Reads a secret from the password manager that holds it.
pub async fn read_reference(state: &State, reference: &Value) -> Option<String> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        let name = r"[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?";
        Regex::new(&format!(r"^op://{name}(?:/{name}){{2,3}}(?:\?[a-z-]+=[A-Za-z0-9_-]+)?$")).expect("a valid pattern")
    });
    let settings = state.settings.full();
    let provider = &settings.get("secretProviders")?[reference["provider"].as_str()?];
    let account = provider["config"]["account"].as_str().filter(|account| account.starts_with(|c: char| c.is_ascii_alphanumeric()))?;
    let path = reference["reference"].as_str().map(str::trim).filter(|path| path.len() <= 1024 && PATH.is_match(path))?;
    if provider["kind"] != "one_password" {
        return None;
    }
    let mut command = tokio::process::Command::new("op");
    // Its cache is a daemon that hangs on a prompt a background server cannot show.
    command.args(["--cache=false", "read", &format!("--account={account}"), "--no-newline", path]).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    if let Some(path) = agent::login_path().await {
        command.env("PATH", path);
    }
    let output = tokio::time::timeout(READ_TIMEOUT, command.output()).await.ok()?.ok()?;
    let value = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !value.trim().is_empty()).then_some(value)
}

fn sweep_later(state: &Arc<State>) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        tokio::time::sleep(KEPT + Duration::from_secs(60)).await;
        state.secret_requests.sweep();
    });
}

fn unreadable(state: &State, reference: &Value) -> Value {
    json!({ "_tag": "SecretRequestError", "reason": "reference_unreadable", "provider": provider_label(state, reference) })
}

/// `server.checkSecretSource`: whether the secret can be read, never the secret itself.
async fn check(state: &State, reference: &Value) -> Value {
    match read_reference(state, reference).await {
        Some(_) => json!({ "_tag": "Resolved" }),
        None => json!({
            "_tag": "Failed",
            "detail": format!("Could not read this secret from \"{}\". Check the provider's settings and that its store is unlocked.", provider_label(state, reference)),
        }),
    }
}

async fn store_pasted(state: &Arc<State>, payload: &Value) -> Result<Value, Value> {
    let value = if payload["reference"].is_object() {
        read_reference(state, &payload["reference"]).await.ok_or_else(|| unreadable(state, &payload["reference"]))?
    } else {
        payload["value"].as_str().map(str::trim).filter(|value| !value.is_empty() && value.len() <= MAX_PASTED).ok_or_else(|| failure("store_failed"))?.to_owned()
    };
    let file = state.secret_requests.paste(&value).map_err(|_| failure("store_failed"))?;
    sweep_later(state);
    Ok(json!({ "file": file }))
}

/// The card `kind` the payload names, with its run still going.
fn card(state: &State, payload: &Value, kind: &str) -> Result<(Value, Value), &'static str> {
    let (projection, _) = state.projects.store.thread(payload["threadId"].as_str().unwrap_or_default()).map_err(|_| "load_failed")?.ok_or("load_failed")?;
    let item = array(&projection, "turnItems").iter().find(|item| item["id"] == payload["turnItemId"] && item["type"] == kind).cloned().ok_or("not_found")?;
    Ok((projection, item))
}

/// Records how a pending card ended; false when it had ended already.
pub async fn record(state: &State, payload: &Value, status_field: &str, status: &str) -> Result<bool, String> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let mut recorded = false;
    let plan = |projection: Option<&Value>| {
        let pending = |item: &&Value| item["id"] == payload["turnItemId"] && item[status_field] == "pending";
        let Some(item) = projection.and_then(|p| array(p, "turnItems").iter().find(pending)) else { return Ok(Vec::new()) };
        let (at, mut item) = (now(), item.clone());
        item[status_field] = json!(status);
        item["status"] = json!("completed");
        item["completedAt"] = json!(at);
        item["updatedAt"] = json!(at);
        recorded = true;
        let run = item["runId"].as_str().map(str::to_owned);
        Ok(vec![event("turn-item.updated", thread_id, run.as_deref(), item, &at)])
    };
    state.threads.write(state, thread_id, None, plan).await?;
    Ok(recorded)
}

async fn answer(state: &Arc<State>, payload: &Value) -> Result<Value, Value> {
    let secrets = &state.secret_requests;
    let _one = secrets.answering.lock().await;
    let (projection, item) = card(state, payload, "secret_request").map_err(failure)?;
    if item["secretStatus"] != "pending" {
        return Err(failure("already_answered"));
    }
    if !array(&projection, "runs").iter().any(|run| run["id"] == item["runId"] && is_active_run(run)) {
        return Err(failure("agent_stopped"));
    }
    let answer = &payload["answer"];
    let values = match answer["type"].as_str() {
        Some("decline") => Vec::new(),
        Some("reference") if item["fields"].is_null() => {
            vec![(None, read_reference(state, &answer["reference"]).await.ok_or_else(|| unreadable(state, &answer["reference"]))?)]
        }
        _ => answer_values(&item, answer).ok_or_else(|| failure("fields_mismatch"))?,
    };
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let project_id = &projection["thread"]["projectId"];
    let forget = || {
        if let Err(error) = secrets.keep(thread_id, &item, project_id, &[]) {
            eprintln!("[secrets] could not delete a secret: {error}");
        }
    };
    if secrets.keep(thread_id, &item, project_id, &values).is_err() {
        forget();
        return Err(failure("store_failed"));
    }
    sweep_later(state);
    match record(state, payload, "secretStatus", if values.is_empty() { "declined" } else { "saved" }).await {
        Ok(true) => Ok(Value::Null),
        // The card closed meanwhile, so nobody would ask for what was kept.
        Ok(false) => {
            forget();
            Err(failure("agent_stopped"))
        }
        Err(_) => {
            forget();
            Err(failure("record_failed"))
        }
    }
}

/// `agentFeedback.answerRequest`: Zerux sends no feedback anywhere, so a report can only be
/// declined.
async fn answer_feedback(state: &State, payload: &Value) -> Result<Value, Value> {
    let failure = |reason: &str| json!({ "_tag": "AgentFeedbackRequestError", "reason": reason });
    let (_, item) = card(state, payload, "feedback_request").map_err(failure)?;
    if item["feedbackStatus"] != "pending" {
        return Err(failure("already_answered"));
    }
    if payload["answer"] != "decline" {
        return Err(failure("feedback_off"));
    }
    match record(state, payload, "feedbackStatus", "declined").await {
        Ok(true) => Ok(Value::Null),
        Ok(false) => Err(failure("already_answered")),
        Err(_) => Err(failure("record_failed")),
    }
}

/// `server.checkSecretSource`, `secrets.*` and `agentFeedback.answerRequest`.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let result = match tag {
        "server.checkSecretSource" => Ok(check(state, &payload["source"]).await),
        "secrets.storePasted" => store_pasted(state, payload).await,
        "secrets.answerRequest" => answer(state, payload).await,
        "agentFeedback.answerRequest" => answer_feedback(state, payload).await,
        _ => return Exit::die(format!("Unknown request tag: {tag}")),
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_used_once_and_by_its_project_only() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = SecretRequests::new(dir.path());
        let card = json!({ "id": "i1", "fields": [{ "name": "user" }, { "name": "pin", "optional": true }] });
        let values = answer_values(&card, &json!({ "values": { "user": " me " } })).unwrap();
        assert_eq!(values, [(Some("user"), "me".to_owned())]);
        assert!(answer_values(&card, &json!({ "values": { "pin": "1" } })).is_none(), "a required field is missing");
        assert!(answer_values(&card, &json!({ "values": { "user": "me", "other": "1" } })).is_none());

        secrets.keep("t1", &card, &json!("p1"), &values).unwrap();
        let reference = secrets.reference("t1", "i1", Some("user")).unwrap();
        let mode = fs::metadata(secrets.file_of(&reference).unwrap()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(secrets.consume(&reference, "p2").is_err());
        assert_eq!(secrets.consume(&reference, "p1").unwrap(), "me");
        assert!(secrets.consume(&reference, "p1").is_err());
        assert!(secrets.consume("secret-ref:../../etc/passwd", "p1").unwrap_err().contains("not valid"));
    }
}
