//! `orchestration.searchThreads`: the threads whose messages hold every word of a query, best
//! match first. Case and accents do not matter ("viet" finds "Việt"). The store keeps each
//! message's text once more in that plain form, so a search reads nothing else. Titles are
//! matched by the UI, which has them all.

use std::collections::HashMap;
use std::sync::Arc;

use icu_normalizer::DecomposingNormalizer;
use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::State;

const MAX_MATCHES: usize = 50;
const MAX_WORDS: usize = 8;
const SNIPPET: usize = 236;
/// Characters shown before the match.
const LEAD: usize = 24;

/// A message holding every word of the query.
pub struct Found {
    pub thread_id: String,
    pub project_id: String,
    pub message_id: String,
    pub role: String,
    pub created_at: Option<String>,
    pub text: String,
    pub plain: String,
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
}

/// Text as it is compared: lowercase, without accents.
pub fn plain(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let decomposed = DecomposingNormalizer::new_nfd().normalize(text);
    let letters = decomposed.chars().filter(|c| !is_mark(*c)).flat_map(char::to_lowercase).filter(|c| !is_mark(*c));
    letters.map(|c| match c {
        'đ' => 'd',
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        other => other,
    }).collect()
}

pub fn words(query: &str) -> Vec<String> {
    let mut words: Vec<String> = plain(query).split_whitespace().map(str::to_owned).collect();
    words.truncate(MAX_WORDS);
    words
}

pub async fn command(state: Arc<State>, payload: Value) -> Exit {
    if payload["titlesOnly"] == true {
        return Exit::Success { value: json!({ "matches": [] }) };
    }
    let search = move || {
        let words = words(payload["query"].as_str().unwrap_or_default());
        let limit = payload["limit"].as_u64().map_or(MAX_MATCHES, |limit| (limit as usize).clamp(1, MAX_MATCHES));
        let mut found = state.projects.store.search_messages(&words)?;
        if let Some(projects) = payload["projectIds"].as_array() {
            found.retain(|message| projects.iter().any(|id| id == message.project_id.as_str()));
        }
        Ok::<_, rusqlite::Error>(rank(found, &words, limit))
    };
    match tokio::task::spawn_blocking(search).await {
        Ok(Ok(matches)) => Exit::Success { value: json!({ "matches": matches }) },
        Ok(Err(error)) => Exit::fail(json!({ "_tag": "OrchestrationSearchThreadsError", "message": format!("Could not search messages: {error}") })),
        Err(error) => Exit::die(format!("Message search failed: {error}")),
    }
}

/// One match per thread, from its best message; `found` is newest first, which breaks ties.
fn rank(found: Vec<Found>, words: &[String], limit: usize) -> Vec<Value> {
    let mut best: HashMap<String, (f64, usize, u64)> = HashMap::new();
    for (index, message) in found.iter().enumerate() {
        let quality = quality(&message.plain, words);
        let entry = best.entry(message.thread_id.clone()).or_insert((quality, index, 0));
        entry.2 += 1;
        if quality > entry.0 {
            (entry.0, entry.1) = (quality, index);
        }
    }
    let mut best: Vec<(f64, usize, u64)> = best.into_values().collect();
    best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    best.truncate(limit);
    best.into_iter()
        .map(|(quality, index, hits)| {
            let message = &found[index];
            json!({
                "threadId": message.thread_id,
                "projectId": message.project_id,
                "source": message.role,
                "snippet": snippet(&message.text, words),
                "messageCreatedAt": message.created_at,
                "quality": quality,
                "hits": hits,
                "messageId": message.message_id,
            })
        })
        .collect()
}

/// 1 for whole words, 0.8 when one only starts a word, 0.3 when one is only inside words, and
/// more when they are written together, as the contract describes.
fn quality(text: &str, words: &[String]) -> f64 {
    let word_quality = |word: &String| {
        let mut best = 0.3f64;
        for (at, _) in text.match_indices(word.as_str()) {
            let starts = !text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
            let ends = !text[at + word.len()..].chars().next().is_some_and(char::is_alphanumeric);
            if starts && ends {
                return 1.0;
            }
            if starts {
                best = 0.8;
            }
        }
        best
    };
    let base = words.iter().map(word_quality).fold(1.0, f64::min);
    let together = words.len() > 1 && text.contains(&words.join(" "));
    base + if together { 0.25 } else { 0.0 }
}

/// Up to 240 characters around the first word found, on one line.
fn snippet(text: &str, words: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let phrase = words.join(" ");
    let start = locate(&chars, &phrase).or_else(|| words.first().and_then(|word| locate(&chars, word))).unwrap_or(0);
    let mut from = start.saturating_sub(LEAD);
    if from > 0 && let Some(space) = chars[from..start].iter().position(|c| c.is_whitespace()) {
        from += space + 1;
    }
    let line = chars[from..chars.len().min(from + SNIPPET * 2)].iter().collect::<String>().replace("**", "").replace('`', "");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut shown = String::new();
    if from > 0 {
        shown.push('…');
    }
    // The contract counts UTF-16 units.
    let mut units = 0;
    let mut is_cut = from + SNIPPET * 2 < chars.len();
    for c in line.chars() {
        units += c.len_utf16();
        if units > SNIPPET {
            is_cut = true;
            break;
        }
        shown.push(c);
    }
    if is_cut {
        shown.push('…');
    }
    shown
}

/// The character where `word` starts in the text.
fn locate(text: &[char], word: &str) -> Option<usize> {
    let mut folded = String::new();
    let mut starts = Vec::new();
    for (index, c) in text.iter().enumerate() {
        starts.push((folded.len(), index));
        folded.push_str(&plain(c.encode_utf8(&mut [0; 4])));
    }
    let at = folded.find(word)?;
    let after = starts.partition_point(|(offset, _)| *offset <= at);
    Some(starts[after - 1].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(thread: &str, text: &str) -> Found {
        Found { thread_id: thread.into(), project_id: "p".into(), message_id: format!("m-{text}"), role: "user".into(), created_at: None, text: text.into(), plain: plain(text) }
    }

    #[test]
    fn accents_and_case_do_not_matter() {
        assert_eq!(plain("Tiếng VIỆT Đỏ"), "tieng viet do");
        assert_eq!(plain("e\u{301}t"), "et");
    }

    #[test]
    fn whole_words_come_first_and_threads_appear_once() {
        let ranked = rank(vec![found("a", "reporter"), found("a", "a port here"), found("b", "ports open"), found("c", "import")], &words("port"), 9);
        let seen: Vec<_> = ranked.iter().map(|m| (m["threadId"].as_str().unwrap(), m["hits"].as_u64().unwrap())).collect();
        assert_eq!(seen, [("a", 2), ("b", 1), ("c", 1)]);
        assert_eq!(ranked[0]["snippet"], "a port here");
    }

    #[test]
    fn snippets_start_near_the_match_and_stay_short() {
        let text = format!("{} cần **sửa** lỗi {}", "đầu ".repeat(50), "đuôi 🙂 ".repeat(200));
        let shown = snippet(&text, &words("sua loi"));
        assert!(shown.starts_with('…') && shown.contains("sửa lỗi") && shown.ends_with('…'), "{shown}");
        assert!(shown.encode_utf16().count() <= 240);
    }
}
