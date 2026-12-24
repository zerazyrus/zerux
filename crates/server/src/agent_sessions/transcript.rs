//! Reads one conversation Claude Code or Codex kept in a file: what the user and the agent said,
//! without what the agent's own program wrote in the user's name.

use std::collections::{HashSet, VecDeque};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;

use crate::codex;

/// An imported thread keeps its first request and its last messages.
pub const MAX_MESSAGES: usize = 200;
const MAX_TITLE: usize = 100;
/// The model Claude Code names for errors of its own, such as "Invalid API key".
const SYNTHETIC: &str = "<synthetic>";

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub is_user: bool,
    pub text: String,
    pub at: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Conversation {
    pub session: String,
    pub title: String,
    pub model: Option<String>,
    pub messages: Vec<Message>,
    pub omitted: usize,
}

#[derive(Debug, PartialEq)]
pub enum Read {
    Found(Conversation),
    /// Nothing was said.
    Empty,
    /// It cannot be continued or shown.
    Unusable,
}

/// The end of `<tag>…</tag>` at the start of `text`; with `attributes` the tag may have some.
fn block(text: &str, tag: &str, attributes: bool) -> Option<usize> {
    let rest = text.strip_prefix('<')?.strip_prefix(tag)?;
    let inside = match rest.chars().next()? {
        '>' => 1,
        next if attributes && next.is_whitespace() => rest.find('>')? + 1,
        _ => return None,
    };
    let start = 1 + tag.len() + inside;
    let close = format!("</{tag}>");
    Some(start + text[start..].find(&close)? + close.len())
}

/// `text` after the blocks of `tags` it starts with, and the space after each.
fn after_blocks<'a>(mut text: &'a str, tags: &[&str]) -> &'a str {
    while let Some(end) = tags.iter().find_map(|tag| block(text, tag, false)) {
        text = text[end..].trim_start();
    }
    text
}

/// What is between `<tag>` and the first `</tag>`.
fn inside<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let rest = &text[text.find(&format!("<{tag}>"))? + tag.len() + 2..];
    Some(rest[..rest.find(&format!("</{tag}>"))?].trim())
}

const COMMAND: [&str; 3] = ["command-name", "command-message", "command-args"];

/// A slash command as it was typed, and its arguments, which may name the thread.
fn command(text: &str) -> Option<(String, String)> {
    if !(text.starts_with("<command-name>") || text.starts_with("<command-message>")) || !after_blocks(text, &COMMAND).is_empty() {
        return None;
    }
    let name = inside(text, "command-name").filter(|name| !name.is_empty()).map(str::to_owned);
    let name = name.unwrap_or_else(|| format!("/{}", inside(text, "command-message").unwrap_or_default()));
    let args = inside(text, "command-args").unwrap_or_default().to_owned();
    Some((if args.is_empty() { name } else { format!("{name} {args}") }, args))
}

/// What a user turn of Claude shows the user typed, and the part of it that may name the thread.
/// Claude Code records its own output as user turns too: commands, shell runs, notifications.
fn typed(text: &str) -> (String, String) {
    const OUTPUT: [&str; 5] = ["local-command-stdout", "local-command-stderr", "local-command-caveat", "bash-stdout", "bash-stderr"];
    static SCRATCH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)^<system-reminder>\s*The user started this session without choosing a project folder, so your working directory is a scratch workspace the app created for it:.*?</system-reminder>(?:\r?\n)?").expect("a valid pattern")
    });
    if let Some(reminder) = SCRATCH.find(text) {
        let request = &text[reminder.end()..];
        return (request.to_owned(), request.to_owned());
    }
    let after_output = after_blocks(text, &OUTPUT);
    // Output can hold closing tags of its own, so it is told by its outer ones.
    let is_output = (text.starts_with("<bash-stderr>") || text.starts_with("<bash-stdout>")) && (text.ends_with("</bash-stderr>") || text.ends_with("</bash-stdout>"));
    let is_notice = text.starts_with("<task-notification>") || ["[Request interrupted by user]", "[Request interrupted by user for tool use]"].contains(&text);
    if after_output.is_empty() || is_output || is_notice {
        return (String::new(), String::new());
    }
    if let Some(shell) = text.strip_prefix("<bash-input>").and_then(|rest| rest.strip_suffix("</bash-input>")) {
        return (format!("!{shell}"), String::new());
    }
    command(text).unwrap_or_else(|| {
        let title = if after_output.len() < text.len() { after_output } else { after_blocks(text, &COMMAND) };
        (text.to_owned(), title.to_owned())
    })
}

/// A saved title, unless it is markup of a user turn.
fn saved_title(title: &Value) -> Option<String> {
    let title = title.as_str()?.trim();
    (!title.is_empty() && typed(title).0 == title).then(|| title.to_owned())
}

/// `text` after what the agents put ahead of the request: reminders, the open file, instructions.
fn after_preamble(mut text: &str, is_codex: bool) -> &str {
    const CODEX: [&str; 8] = ["recommended_plugins", "environment_context", "user_instructions", "INSTRUCTIONS", "in-app-browser-context", "external_codex_apps_open_page", "image", "user_action"];
    const CLAUDE: [&str; 3] = ["system-reminder", "ide_opened_file", "ide_selection"];
    loop {
        text = text.trim_start();
        let end = if is_codex {
            CODEX.iter().find_map(|tag| block(text, tag, true)).or_else(|| {
                let line = text.find('\n').unwrap_or(text.len());
                (text.starts_with("# AGENTS.md instructions").then_some(line)).or_else(|| text.starts_with("## My request for Codex:").then_some("## My request for Codex:".len()))
            })
        } else {
            CLAUDE.iter().find_map(|tag| block(text, tag, false)).or_else(|| text.starts_with("<project id=\"chan_").then(|| block(text, "project", true).unwrap_or(text.len())))
        };
        match end {
            Some(end) => text = &text[end..],
            None => return text,
        }
    }
}

fn derived_title(text: &str, is_codex: bool) -> Option<String> {
    if is_codex && text.trim_start().starts_with("<user_shell_command>") {
        return None;
    }
    let mut request = after_preamble(text, is_codex).trim_start();
    // A session an agent woke holds its prompt in an envelope.
    if let Some(rest) = request.strip_prefix("<wake").filter(|rest| rest.starts_with(|c: char| c == '>' || c.is_whitespace())) {
        let rest = rest.split_once('>').map_or("", |(_, rest)| rest);
        request = rest.split_once("</wake>").map_or(rest, |(prompt, _)| prompt);
    }
    let line = request.trim().lines().next()?;
    let mut end = 0;
    for (at, part) in line.grapheme_indices(true) {
        if line[..at].chars().count() + part.chars().count() > MAX_TITLE {
            break;
        }
        end = at + part.len();
    }
    Some(line[..end].trim().to_owned()).filter(|title| !title.is_empty())
}

/// The text of a message's content, a string or blocks of which some are text.
fn content(content: &Value) -> String {
    let tidy = |text: &str| {
        // Without the blank lines around it; the first line keeps its indent.
        let lead = text.len() - text.trim_start().len();
        text[..lead].rfind('\n').map_or(text, |end| &text[end + 1..]).trim_end().to_owned()
    };
    match content {
        Value::String(text) => tidy(text),
        Value::Array(blocks) => {
            let texts = blocks.iter().filter(|block| matches!(block["type"].as_str(), Some("text" | "input_text" | "output_text")));
            texts.map(|block| tidy(block["text"].as_str().unwrap_or_default())).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// The messages so far: the first request and the last ones.
#[derive(Default)]
struct Window {
    first: Option<Message>,
    last: VecDeque<Message>,
    count: usize,
    title: Option<String>,
    /// Names a conversation of a bare command only, such as `/review`.
    command_title: Option<String>,
    answered: bool,
}

impl Window {
    fn push(&mut self, message: Message, title_text: &str, is_codex: bool) {
        if message.is_user {
            self.first.get_or_insert_with(|| message.clone());
            if self.title.is_none() {
                self.title = derived_title(title_text, is_codex);
                if self.command_title.is_none() {
                    self.command_title = derived_title(&message.text, is_codex);
                }
            }
        }
        self.answered |= !message.is_user;
        self.count += 1;
        self.last.push_back(message);
        if self.last.len() > MAX_MESSAGES {
            self.last.pop_front();
        }
    }

    fn into_conversation(mut self, session: String, title: Option<String>, model: Option<String>) -> Read {
        let Some(first) = self.first else { return if self.count == 0 { Read::Empty } else { Read::Unusable } };
        if session.trim().is_empty() {
            return Read::Unusable;
        }
        if self.count > self.last.len() && !self.last.contains(&first) {
            self.last.pop_front();
            self.last.push_front(first);
        }
        let omitted = self.count - self.last.len();
        let title = title.or(self.title).or(self.command_title).unwrap_or_else(|| "Imported thread".to_owned());
        Read::Found(Conversation { session, title, model, messages: self.last.into(), omitted })
    }
}

/// Reads a transcript a record at a time.
#[derive(Default)]
pub struct Reader {
    is_codex: bool,
    session: Option<String>,
    window: Window,
    model: Option<String>,
    /// The folder the conversation began in.
    pub cwd: Option<String>,
    title: Option<String>,
    /// Outer None: never renamed.
    renamed: Option<Option<String>>,
    answered_by: (bool, bool),
    /// Codex: what the user said since the last answer. Codex writes a prompt both as an event
    /// and as an item of the model's input, along with context of its own.
    said: Vec<Said>,
    /// Codex: the start of another file this one continues.
    pub base: Option<(String, u64)>,
    began: bool,
}

struct Said {
    message: Message,
    is_event: bool,
    turn: Option<String>,
}

fn named(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

impl Reader {
    /// `session` is the id to use when the records tell none.
    pub fn new(driver: &str, session: Option<String>) -> Reader {
        Reader { is_codex: driver == codex::INSTANCE_ID, session, ..Reader::default() }
    }

    pub fn read(&mut self, record: &Value) {
        if self.cwd.is_none() {
            self.cwd = cwd(record);
        }
        if self.is_codex { self.read_codex(record) } else { self.read_claude(record) }
    }

    /// Takes what an earlier file said, but not whose conversation that was.
    pub fn read_inherited(&mut self, record: &Value) {
        if record["type"] != "session_meta" {
            self.read_codex(record);
        }
    }

    fn read_claude(&mut self, record: &Value) {
        let attachment = &record["attachment"];
        if [&record["isSidechain"], &record["isMeta"], &record["isCompactSummary"], &attachment["isMeta"]].iter().any(|hidden| **hidden == true) {
            return;
        }
        if let Some(session) = named(&record["sessionId"]) {
            self.session = Some(session);
        }
        if let Some(title) = saved_title(&record["aiTitle"]) {
            self.title = Some(title);
        }
        if record["customTitle"].is_string() {
            self.renamed = Some(saved_title(&record["customTitle"]));
        }
        let model = named(&record["message"]["model"]);
        let is_synthetic = model.as_deref() == Some(SYNTHETIC);
        if model.is_some() && !is_synthetic {
            self.model = model;
        }
        let (is_user, said) = match record["type"].as_str() {
            Some("user") => (true, &record["message"]["content"]),
            Some("assistant") => (false, &record["message"]["content"]),
            // A prompt sent during a turn.
            Some("attachment") if attachment["type"] == "queued_command" && attachment["commandMode"] == "prompt" => (true, &attachment["prompt"]),
            _ => return,
        };
        let text = content(said);
        let (text, title) = if is_user { typed(&text) } else { (text, String::new()) };
        if text.is_empty() {
            return;
        }
        if !is_user {
            self.answered_by.0 |= is_synthetic;
            self.answered_by.1 |= !is_synthetic;
        }
        self.window.push(Message { is_user, text, at: named(&record["timestamp"]) }, &title, false);
    }

    fn read_codex(&mut self, record: &Value) {
        let payload = &record["payload"];
        let at = named(&record["timestamp"]);
        match (record["type"].as_str(), payload["type"].as_str(), payload["role"].as_str()) {
            (Some("session_meta"), ..) if !self.began => {
                self.session = named(&payload["id"]).or_else(|| named(&payload["session_id"]));
                self.began = self.session.is_some();
                self.base = base(payload);
            }
            (Some("turn_context"), ..) => self.model = named(&payload["model"]).or(self.model.take()),
            (Some("event_msg"), Some("user_message"), _) => {
                if let Some(text) = payload["message"].as_str().filter(|text| !text.trim().is_empty()) {
                    self.said.push(Said { message: Message { is_user: true, text: text.to_owned(), at }, is_event: true, turn: None });
                }
            }
            (Some("response_item"), Some("message"), Some(role @ ("user" | "assistant"))) => {
                let text = content(&payload["content"]);
                let is_user = role == "user";
                if !is_user {
                    self.finish_turn();
                }
                if text.is_empty() {
                    return;
                }
                let message = Message { is_user, text, at };
                if is_user {
                    let turn = named(&payload["internal_chat_message_metadata_passthrough"]["turn_id"]);
                    self.said.push(Said { message, is_event: false, turn });
                } else {
                    self.window.push(message, "", true);
                }
            }
            _ => {}
        }
    }

    /// Keeps what the user said in the turn once, without the items that came with a prompt.
    fn finish_turn(&mut self) {
        let said = std::mem::take(&mut self.said);
        let events: HashSet<&str> = said.iter().filter(|said| said.is_event).map(|said| said.message.text.trim()).collect();
        let is_told = |said: &Said| events.contains(said.message.text.trim());
        let turns: HashSet<&str> = said.iter().filter(|said| !said.is_event && is_told(said)).filter_map(|said| said.turn.as_deref()).collect();
        for one in &said {
            if one.is_event || !(is_told(one) || one.turn.as_deref().is_some_and(|turn| turns.contains(turn))) {
                self.window.push(one.message.clone(), &one.message.text, true);
            }
        }
    }

    pub fn finish(mut self) -> Read {
        self.finish_turn();
        let session = self.session.unwrap_or_default();
        if !self.is_codex && self.window.count > 0 {
            let only_commands = self.window.title.is_none() && !self.window.answered;
            let only_errors = self.answered_by == (true, false);
            if only_commands || only_errors {
                return Read::Unusable;
            }
        }
        let title = self.renamed.flatten().or(self.title);
        self.window.into_conversation(session, title, self.model)
    }
}

fn base(payload: &Value) -> Option<(String, u64)> {
    let base = &payload["history_base"];
    Some((base["thread_id"].as_str()?.to_owned(), base["end_byte_offset"].as_u64()?))
}

fn cwd(record: &Value) -> Option<String> {
    [&record["cwd"], &record["payload"]["cwd"]].into_iter().filter_map(Value::as_str).find(|cwd| !cwd.trim().is_empty()).map(str::to_owned)
}

/// Whether a Codex conversation belongs to a subagent.
pub fn is_subagent(record: &Value) -> bool {
    let source = &record["payload"]["source"];
    record["type"] == "session_meta" && (source.get("subagent").is_some() || source.get("subAgent").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(driver: &str, records: &[Value]) -> Read {
        let mut reader = Reader::new(driver, Some("file".to_owned()));
        records.iter().for_each(|record| reader.read(record));
        reader.finish()
    }

    fn texts(read: &Read) -> Vec<&str> {
        let Read::Found(found) = read else { panic!("{read:?}") };
        found.messages.iter().map(|message| message.text.as_str()).collect()
    }

    fn claude(kind: &str, text: &str) -> Value {
        json!({ "type": kind, "cwd": "/w", "sessionId": "s", "message": { "role": kind, "content": text, "model": if kind == "assistant" { json!("claude-x") } else { Value::Null } } })
    }

    #[test]
    fn claudes_own_output_is_not_what_the_user_said() {
        let command = "<command-name>/fix</command-name>\n<command-message>fix</command-message>\n<command-args>the bug</command-args>";
        let mut hidden = claude("user", "hidden");
        hidden["isMeta"] = json!(true);
        let found = read("claudeAgent", &[
            claude("user", "<local-command-stdout>noise</local-command-stdout>"),
            hidden,
            claude("user", command),
            claude("assistant", "done"),
            claude("user", "<bash-input>ls</bash-input>"),
            claude("user", "<bash-stdout>a </bash-stdout> b</bash-stdout><bash-stderr></bash-stderr>"),
            claude("user", "[Request interrupted by user]"),
        ]);
        assert_eq!(texts(&found), ["/fix the bug", "done", "!ls"]);
        let Read::Found(found) = found else { unreachable!() };
        assert_eq!((found.title.as_str(), found.model.as_deref(), found.session.as_str()), ("the bug", Some("claude-x"), "s"));
    }

    #[test]
    fn a_conversation_without_work_is_left_out() {
        assert_eq!(read("claudeAgent", &[json!({ "type": "summary" })]), Read::Empty);
        assert_eq!(read("claudeAgent", &[claude("user", "<command-name>/clear</command-name>")]), Read::Unusable);
        let mut error = claude("assistant", "Invalid API key");
        error["message"]["model"] = json!(SYNTHETIC);
        assert_eq!(read("claudeAgent", &[claude("user", "hello"), error]), Read::Unusable);
    }

    #[test]
    fn a_long_conversation_keeps_its_first_request_and_its_end() {
        let mut records = vec![claude("user", "<system-reminder>x</system-reminder>\nfirst\nmore")];
        records.extend((0..300).map(|n| claude("assistant", &format!("a{n}"))));
        let Read::Found(found) = read("claudeAgent", &records) else { panic!() };
        assert_eq!((found.messages.len(), found.omitted, found.title.as_str()), (200, 101, "first"));
        assert_eq!((found.messages[1].text.as_str(), found.messages[199].text.as_str()), ("a101", "a299"));
        records[0]["customTitle"] = json!("Named");
        let Read::Found(found) = read("claudeAgent", &records) else { panic!() };
        assert_eq!(found.title, "Named");
    }

    #[test]
    fn codexs_two_copies_of_a_prompt_are_one_message() {
        let item = |role: &str, text: &str, turn: Value| json!({ "type": "response_item", "payload": { "type": "message", "role": role, "content": [{ "type": "input_text", "text": text }], "internal_chat_message_metadata_passthrough": { "turn_id": turn } } });
        let event = |text: &str| json!({ "type": "event_msg", "payload": { "type": "user_message", "message": text } });
        let meta = |id: &str| json!({ "type": "session_meta", "payload": { "id": id, "cwd": "/w" } });
        let found = read(codex::INSTANCE_ID, &[
            meta("c1"),
            meta("parent"),
            item("user", "<environment_context>x</environment_context>", json!("t")),
            item("user", "fix it", json!("t")),
            event("fix it"),
            item("assistant", "ok", Value::Null),
            item("user", "only here", Value::Null),
            json!({ "type": "turn_context", "payload": { "model": "gpt" } }),
        ]);
        assert_eq!(texts(&found), ["fix it", "ok", "only here"]);
        let Read::Found(found) = found else { unreachable!() };
        assert_eq!((found.session.as_str(), found.title.as_str(), found.model.as_deref()), ("c1", "fix it", Some("gpt")));
    }

    #[test]
    fn titles_skip_what_comes_before_the_request() {
        assert_eq!(derived_title("# AGENTS.md instructions for /w\n<INSTRUCTIONS a=\"1\">x</INSTRUCTIONS>\n## My request for Codex:\nDo it\nnow", true).as_deref(), Some("Do it"));
        assert_eq!(derived_title("<user_shell_command>ls</user_shell_command>", true), None);
        assert_eq!(derived_title("<wake reason=\"x\">Check mail</wake>", false).as_deref(), Some("Check mail"));
        assert_eq!(derived_title(&"é".repeat(150), false).map(|title| title.chars().count()), Some(100));
    }
}
