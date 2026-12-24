//! `subscribeHtmlPreviewTheme`: the colours of the windows looking at each thread, held while
//! they look, for whatever renders a page for that thread.

use std::collections::HashMap;
use std::future::pending;
use std::sync::Mutex;

use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::State;
use crate::rpc::Reply;

#[derive(Default)]
pub struct PreviewThemes {
    /// By thread, the windows' themes in the order they came.
    themes: Mutex<HashMap<String, Vec<(u64, Value)>>>,
}

/// One window's theme; it goes when the window's subscription does.
struct Watch<'a> {
    themes: &'a PreviewThemes,
    thread_id: String,
    id: u64,
}

impl PreviewThemes {
    fn watch(&self, thread_id: &str, theme: Value) -> Watch<'_> {
        let mut themes = self.themes.lock().unwrap_or_else(|p| p.into_inner());
        let of_thread = themes.entry(thread_id.to_owned()).or_default();
        let id = of_thread.last().map_or(0, |(id, _)| id + 1);
        of_thread.push((id, theme));
        Watch { themes: self, thread_id: thread_id.to_owned(), id }
    }

    /// The theme of the window that came to the thread last.
    // Read by the tool that lets an agent show a page, which Zerux does not have yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn current(&self, thread_id: &str) -> Option<Value> {
        let themes = self.themes.lock().unwrap_or_else(|p| p.into_inner());
        themes.get(thread_id)?.last().map(|(_, theme)| theme.clone())
    }
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        let mut themes = self.themes.themes.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(of_thread) = themes.get_mut(&self.thread_id) {
            of_thread.retain(|(id, _)| *id != self.id);
            if of_thread.is_empty() {
                themes.remove(&self.thread_id);
            }
        }
    }
}

pub async fn subscribe(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let _watch = state.preview_themes.watch(payload["threadId"].as_str().unwrap_or_default(), payload["theme"].clone());
    reply.chunk(vec![json!(true)]).await;
    pending().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_before_counts_again_when_the_last_one_leaves() {
        let themes = PreviewThemes::default();
        let first = themes.watch("t", json!("light"));
        let second = themes.watch("t", json!("dark"));
        assert_eq!(themes.current("t"), Some(json!("dark")));
        drop(second);
        assert_eq!(themes.current("t"), Some(json!("light")));
        drop(first);
        assert_eq!(themes.current("t"), None);
        assert!(themes.themes.lock().unwrap().is_empty());
    }
}
