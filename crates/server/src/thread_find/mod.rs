//! Find in a thread (⌘F): which timeline entries hold the query, how many times, and which hit
//! to show. The UI highlights the text it has rendered, so hits are counted in the text a
//! message shows, not in its Markdown.
//!
//! One pass over the thread is quick enough to send only the count.

mod links;
mod matching;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::State;
use crate::rpc::Reply;
use crate::threads::array;
use links::{Folders, Position};
use matching::{Near, Query};

/// Entries around the active one that the UI can jump between without asking again.
const NAVIGATION: usize = 17;

struct Entry<'a> {
    id: &'a Value,
    run_id: &'a Value,
    segments: Vec<String>,
}

pub async fn command(state: Arc<State>, tag: &str, payload: Value, reply: &Reply) -> Exit {
    let found = tokio::task::spawn_blocking(move || find(&state, &payload)).await;
    match found {
        Ok(Ok(result)) if tag == "orchestration.searchThreadStream" => {
            reply.chunk(vec![result]).await;
            Exit::Success { value: Value::Null }
        }
        Ok(Ok(result)) => Exit::Success { value: result },
        Ok(Err(cause)) => Exit::fail(json!({ "_tag": "OrchestrationV2SearchThreadError", "cause": { "name": "Error", "message": cause } })),
        Err(error) => Exit::die(format!("{tag} failed: {error}")),
    }
}

fn find(state: &State, payload: &Value) -> Result<Value, String> {
    let failed = |error: rusqlite::Error| format!("Thread store failed: {error}");
    let store = &state.projects.store;
    let (projection, sequence) = store.thread(payload["threadId"].as_str().unwrap_or_default()).map_err(failed)?.ok_or("Thread was not found.")?;
    let thread = &projection["thread"];
    let cwd = match thread["worktreePath"].as_str() {
        Some(path) => PathBuf::from(path),
        None => store.project(thread["projectId"].as_str().unwrap_or_default()).map_err(failed)?.map(|project| project.workspace_root.into()).unwrap_or_default(),
    };
    let none_selected = payload["noneSelectedLabel"].as_str().unwrap_or("None selected");
    Ok(select(&entries(&projection, &cwd, none_selected), payload, sequence))
}

/// The timeline entries that show text, in order.
fn entries<'a>(projection: &'a Value, cwd: &Path, none_selected: &str) -> Vec<Entry<'a>> {
    let items = || array(projection, "visibleTurnItems").iter().map(|row| &row["item"]);
    // An answer sent while the run went on shows on its question's card, not as a message.
    let answers: Vec<String> = items().filter_map(|item| Some(format!("async-answer:{}", item["questionAnswer"]["requestId"].as_str()?))).collect();
    items()
        .filter_map(|item| {
            let text = |key: &str| item[key].as_str().unwrap_or_default();
            let (id, segments) = match text("type") {
                "user_message" if answers.iter().any(|answer| item["messageId"] == *answer) => return None,
                "user_message" => (&item["messageId"], shown_text(text("text"), cwd, true)),
                "assistant_message" => (&item["messageId"], shown_text(text("text"), cwd, false)),
                "proposed_plan" => (&item["id"], shown_text(text("markdown"), cwd, false)),
                "user_input_request" if item["questionAnswer"].is_object() => (&item["id"], card_text(item, none_selected)),
                _ => return None,
            };
            Some(Entry { id, run_id: &item["runId"], segments })
        })
        .collect()
}

fn card_text(item: &Value, none_selected: &str) -> Vec<String> {
    let answer = &item["questionAnswer"];
    let mut segments = Vec::new();
    for question in array(item, "questions") {
        let Some(id) = question["id"].as_str() else { continue };
        let Some(value) = answer["answers"].get(id) else { continue };
        segments.extend(answer["questionTextById"][id].as_str().map(str::to_owned));
        let shown = answer_text(value, question);
        segments.push(if shown.is_empty() { none_selected.to_owned() } else { shown });
    }
    segments
}

fn answer_text(value: &Value, question: &Value) -> String {
    match value {
        Value::String(text) => {
            let option = array(question, "options").iter().find(|option| option["value"] == *value);
            option.and_then(|option| option["label"].as_str()).unwrap_or(text).to_owned()
        }
        Value::Array(several) => several.iter().map(|value| answer_text(value, question)).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(", "),
        Value::Object(nested) => nested.get("answers").map(|value| answer_text(value, question)).unwrap_or_default(),
        _ => String::new(),
    }
}

/// The text a message shows, one string per block: a phrase is not found across two blocks.
/// Links to files and code spans that are paths show as chips with a label of their own.
fn shown_text(markdown: &str, cwd: &Path, keeps_breaks: bool) -> Vec<String> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let events: Vec<Event> = Parser::new_ext(markdown, options).collect();
    let resolve = |address: &str| links::parse(address).map(|file| links::resolve(file, cwd));
    let files = events.iter().filter_map(|event| match event {
        Event::Start(Tag::Link { dest_url, .. }) => resolve(dest_url),
        Event::Code(code) => resolve(&links::code_path(code)?),
        _ => None,
    });
    let folders = Folders::new(files.map(|file| file.path));

    let mut segments = Vec::new();
    let mut text = String::new();
    // The open link: its file and where its text starts.
    let mut link: Option<(Option<(Position, Position)>, usize)> = None;
    fn flush(text: &mut String, segments: &mut Vec<String>) {
        let block = std::mem::take(text);
        if !block.trim().is_empty() {
            segments.push(block);
        }
    }
    for event in events {
        match event {
            Event::Text(part) => text.push_str(&part),
            Event::Code(code) => {
                let file = if link.is_none() { links::code_path(&code).and_then(|path| resolve(&path)) } else { None };
                match file {
                    Some(file) => text.push_str(&folders.label(&file)),
                    None => text.push_str(&code),
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => link = Some((links::parse(&dest_url).map(|file| (file.clone(), links::resolve(file, cwd))), text.len())),
            Event::End(TagEnd::Link) => {
                if let Some((Some((file, resolved)), start)) = link.take()
                    && start <= text.len()
                    && links::is_label(&text[start..], &file)
                {
                    text.truncate(start);
                    text.push_str(&folders.label(&resolved));
                }
            }
            Event::SoftBreak if !keeps_breaks => text.push(' '),
            // A user's Markdown keeps its raw HTML as typed.
            Event::Html(html) | Event::InlineHtml(html) if keeps_breaks => text.push_str(&html),
            Event::SoftBreak | Event::HardBreak | Event::Rule => flush(&mut text, &mut segments),
            Event::Start(tag) if is_block(&tag.to_end()) => flush(&mut text, &mut segments),
            Event::End(tag) if is_block(&tag) => flush(&mut text, &mut segments),
            _ => {}
        }
    }
    flush(&mut text, &mut segments);
    segments
}

fn is_block(tag: &TagEnd) -> bool {
    !matches!(tag, TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image | TagEnd::Superscript | TagEnd::Subscript)
}

fn select(entries: &[Entry], payload: &Value, sequence: u64) -> Value {
    let query = Query::new(payload["query"].as_str().unwrap_or_default());
    // Entries with hits, and the number of hits before each.
    let mut hits: Vec<(&Entry, u64, u64)> = Vec::new();
    let mut total = 0;
    let start = &payload["start"];
    let mut wanted = payload["index"].as_u64().unwrap_or(0);
    for entry in entries {
        let count = entry.segments.iter().map(|text| query.count(text)).sum::<u64>();
        if payload["index"].is_null() && start.is_object() && *entry.id == start["entryId"] {
            let near = &start["near"];
            let side = |key: &str| near[key].as_str().unwrap_or_default();
            let occurrence = match near.is_object() {
                true => query.nearest(&entry.segments, &Near { before: matching::fold(side("before")).chars().collect(), after: matching::fold(side("after")).chars().collect() }),
                false => start["occurrence"].as_u64().unwrap_or(0),
            };
            wanted = total + occurrence.min(count);
        }
        if count > 0 {
            hits.push((entry, total, count));
            total += count;
        }
    }
    let active = match payload["index"].as_u64() {
        _ if total == 0 => 0,
        Some(index) => index.min(total - 1),
        None => {
            let from = if wanted >= total { 0 } else { wanted };
            (from as i64 + payload["offset"].as_i64().unwrap_or(0)).rem_euclid(total as i64) as u64
        }
    };
    let at = hits.iter().position(|(_, before, count)| active < before + count);
    let shown: Vec<&(&Entry, u64, u64)> = match at {
        Some(at) if hits.len() > NAVIGATION => (0..NAVIGATION).map(|i| &hits[(at + hits.len() + i - NAVIGATION / 2) % hits.len()]).collect(),
        _ => hits.iter().collect(),
    };
    let navigation: Vec<Value> = shown.iter().map(|(entry, before, count)| json!({ "entryId": entry.id, "runId": entry.run_id, "startIndex": before, "count": count })).collect();
    let found = at.map(|at| &hits[at]).map(|(entry, before, _)| json!({ "entryId": entry.id, "runId": entry.run_id, "occurrence": active - before }));
    json!({ "snapshotSequence": sequence, "totalMatches": total, "activeIndex": active, "navigation": navigation, "match": found })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(markdown: &str) -> Vec<String> {
        shown_text(markdown, Path::new("/w"), false)
    }

    #[test]
    fn text_is_what_the_page_shows() {
        assert_eq!(shown("# Hi\n\nsome **bold\ntext** here\n- one\n- two"), ["Hi", "some bold text here", "one", "two"]);
        assert_eq!(shown("see [main.rs](src/main.rs:4) and `lib/a.rs`, [the docs](docs/a.md)"), ["see main.rs · L4 and a.rs, the docs"]);
        assert_eq!(shown_text("a\nb", Path::new("/w"), true), ["a", "b"]);
    }

    #[test]
    fn hits_are_numbered_through_the_thread() {
        let message = |id: &str, text: &str| json!({ "item": { "type": "assistant_message", "messageId": id, "runId": "r", "text": text } });
        let projection = json!({ "visibleTurnItems": [message("a", "cat cat"), message("b", "dog"), message("c", "a **cat**")] });
        let entries = entries(&projection, Path::new("/w"), "None");
        let find = |mut input: Value| {
            input["query"] = json!("cat");
            let found = select(&entries, &input, 1);
            (found["activeIndex"].as_u64().unwrap(), found["match"]["entryId"].as_str().unwrap().to_owned(), found["match"]["occurrence"].as_u64().unwrap())
        };
        assert_eq!(find(json!({})), (0, "a".into(), 0));
        assert_eq!(find(json!({ "index": 9 })), (2, "c".into(), 0));
        assert_eq!(find(json!({ "offset": -1 })), (2, "c".into(), 0));
        assert_eq!(find(json!({ "start": { "entryId": "b", "occurrence": 0 } })), (2, "c".into(), 0));
        assert_eq!(find(json!({ "start": { "entryId": "a", "occurrence": 1 }, "offset": 1 })), (2, "c".into(), 0));
        let none = select(&entries, &json!({ "query": "bird" }), 1);
        assert_eq!((none["totalMatches"].as_u64(), &none["match"]), (Some(0), &Value::Null));
    }
}
