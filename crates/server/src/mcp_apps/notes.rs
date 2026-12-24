//! What apps want the model to know (`ui/update-model-context`): one note for each app in a
//! thread, told with the user's next message.

use serde_json::{Map, Value, json};

use crate::State;
use crate::agent::is_slash_command;
use crate::store::AppNote;
use crate::threads::array;

/// The notes the thread's agent is to know: not those of runs that were undone, or from before
/// the conversation was cleared.
fn current(state: &State, thread_id: &str) -> Vec<AppNote> {
    let store = &state.projects.store;
    let read = || -> rusqlite::Result<Vec<AppNote>> {
        let mut notes = store.app_notes(thread_id)?;
        // Most threads have none, and are not read for it.
        if notes.is_empty() {
            return Ok(notes);
        }
        let Some((projection, _)) = store.thread(thread_id)? else { return Ok(Vec::new()) };
        let runs = array(&projection, "runs");
        let cleared = runs.iter().filter(|run| run["freshContext"] == true && run["status"] != "rolled_back" && run["status"] != "queued").filter_map(|run| run["ordinal"].as_u64()).max();
        notes.retain(|note| {
            let item = array(&projection, "turnItems").iter().find(|item| item["id"] == note.item_id.as_str());
            // An app of the thread this one was forked from has no run here.
            let run = item.and_then(|item| runs.iter().find(|run| run["id"] == item["runId"]));
            match run {
                Some(run) => run["status"] != "rolled_back" && cleared.is_none_or(|cleared| run["ordinal"].as_u64() >= Some(cleared)),
                None => cleared.is_none(),
            }
        });
        Ok(notes)
    };
    read().unwrap_or_else(|error| {
        eprintln!("[mcp-apps] notes of {thread_id}: {error}");
        Vec::new()
    })
}

/// The item's id needs no quoting; the names of servers and tools are anyone's text.
fn key(item_id: &str) -> String {
    let plain: String = item_id.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') { c } else { '_' }).collect();
    format!("mcp_app_{plain}")
}

/// The notes as Codex takes them, which tells only what changed. All of them, as those left
/// out are dropped.
pub fn codex(state: &State, thread_id: &str) -> Value {
    current(state, thread_id).into_iter().map(|note| (key(&note.item_id), json!({ "kind": "untrusted", "value": note.text }))).collect::<Map<_, _>>().into()
}

/// Notes on their way to an agent that is told them in the message.
#[derive(Default)]
pub struct Unsaid(Vec<AppNote>);

impl Unsaid {
    /// What the agent's conversation `native` was not told yet, or with `again` all of it. A
    /// slash command must be alone, so the notes wait for the next message.
    pub fn new(state: &State, thread_id: &str, native: &str, again: bool, text: &str) -> Unsaid {
        if is_slash_command(text) {
            return Unsaid::default();
        }
        Unsaid(current(state, thread_id).into_iter().filter(|note| again || note.told.as_deref() != Some(native)).collect())
    }

    /// `content` with the notes ahead, quoted as something other than the user's words.
    pub fn ahead_of(&self, content: Value) -> Value {
        let quoted = self.0.iter().map(|note| {
            let key = key(&note.item_id);
            json!({ "type": "text", "text": format!("<external_{key} updated_at=\"{}\">{}</external_{key}>", note.updated_at, note.text) })
        });
        let Value::Array(blocks) = content else { return content };
        quoted.chain(blocks).collect()
    }

    pub fn told(&self, state: &State, thread_id: &str, native: &str) {
        for note in &self.0 {
            if let Err(error) = state.projects.store.told_app_note(thread_id, note, native) {
                eprintln!("[mcp-apps] notes of {thread_id}: {error}");
            }
        }
    }
}
