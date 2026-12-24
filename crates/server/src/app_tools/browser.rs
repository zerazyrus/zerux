//! `preview_*`: the thread's browser tabs, driven by its agent. The tabs are those the user sees
//! ([`crate::preview`]); their pages are the desktop shell's, reached through [`Browser`].

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use tokio::time::Instant;
use zerux_protocol::Exit;

use super::{Caller, Output, required, text};
use crate::State;
use crate::threads::new_id;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TIMEOUT: Duration = Duration::from_secs(60);
/// A new tab's page is there once the UI has made its view.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(15);
const RECORDING_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(100);
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_UPLOAD_BYTES: u64 = 20 * 1024 * 1024;

pub type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// What a script in the page came to.
pub enum Ran {
    Done(Value),
    /// The page asks something and stands still until that is answered.
    Dialog(Value),
}

/// The desktop shell's side: the pages behind the tabs, by the id the UI gives them.
pub trait Browser: Send + Sync {
    /// The tab as the UI shows it, with `dialog` and `viewport`; None before its page is there.
    fn state<'a>(&'a self, tab: &'a str) -> Answer<'a, Option<Value>>;
    /// A command the UI also gives (`navigate`, `colorScheme`...), or `layout`, which sizes a
    /// tab that is not on screen.
    fn action<'a>(&'a self, tab: &'a str, action: Value) -> Answer<'a, ()>;
    /// One of `agent.js`'s operations.
    fn operate<'a>(&'a self, tab: &'a str, operation: &'a str, input: Value, limit: Duration) -> Answer<'a, Ran>;
    /// JavaScript of the agent's own, as the page's scripts run.
    fn evaluate<'a>(&'a self, tab: &'a str, body: &'a str, limit: Duration) -> Answer<'a, Ran>;
    /// A PNG of what the tab shows.
    fn picture<'a>(&'a self, tab: &'a str) -> Answer<'a, Vec<u8>>;
    /// Answers the page's dialog; false when it has none.
    fn answer<'a>(&'a self, tab: &'a str, accept: bool, text: Option<String>) -> Answer<'a, bool>;
    /// Starts or ends a recording, which the UI makes.
    fn record<'a>(&'a self, tab: &'a str, on: bool) -> Answer<'a, Value>;
}

/// The tab each thread's agent used last.
#[derive(Default)]
pub struct Tabs(Mutex<HashMap<String, String>>);

impl Tabs {
    fn used(&self, thread_id: &str, tab_id: &str) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).insert(thread_id.to_owned(), tab_id.to_owned());
    }

    fn last(&self, thread_id: &str) -> Option<String> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).get(thread_id).cloned()
    }
}

struct Page<'a> {
    state: &'a State,
    shell: Arc<dyn Browser>,
    thread_id: &'a str,
    tab_id: String,
    /// The tab's id in the desktop shell (the UI's `previewRuntimeTabId`).
    runtime: String,
}

fn preview(state: &State, tag: &str, payload: Value) -> Result<Value, String> {
    match state.previews.command(tag, &payload) {
        Exit::Success { value } => Ok(value),
        failed => Err(match json!(failed).pointer("/cause/0/error/_tag").and_then(Value::as_str) {
            Some("PreviewInvalidUrlError") => "This is not an http(s) address.".to_owned(),
            Some("PreviewSessionLookupError") => "This tab was closed.".to_owned(),
            _ => "The browser refused.".to_owned(),
        }),
    }
}

fn tabs(state: &State, thread_id: &str) -> Result<Vec<Value>, String> {
    Ok(preview(state, "preview.list", json!({ "threadId": thread_id }))?["sessions"].as_array().cloned().unwrap_or_default())
}

fn timeout(input: &Value) -> Duration {
    input["timeoutMs"].as_u64().map_or(DEFAULT_TIMEOUT, Duration::from_millis).min(MAX_TIMEOUT)
}

impl<'a> Page<'a> {
    fn of(state: &'a State, thread_id: &'a str, tab_id: &str) -> Result<Page<'a>, String> {
        let shell = Arc::clone(state.app_tools.shell.get().ok_or("The browser needs the desktop app.")?);
        let runtime = json!([state.environment.id, thread_id, state.previews.epoch(), tab_id]).to_string();
        Ok(Page { state, shell, thread_id, tab_id: tab_id.to_owned(), runtime })
    }

    /// The tab the call names, else the agent's last one, else the thread's newest.
    fn find(state: &'a State, thread_id: &'a str, input: &Value) -> Result<Option<Page<'a>>, String> {
        let open = tabs(state, thread_id)?;
        let is_open = |id: &str| open.iter().any(|tab| tab["tabId"] == id);
        let id = match text(input, "tabId") {
            Some(id) if is_open(id) => id.to_owned(),
            Some(id) => return Err(format!("This thread has no tab {id}. See `preview_status`.")),
            None => match state.app_tools.tabs.last(thread_id).filter(|id| is_open(id)).or_else(|| open.last()?["tabId"].as_str().map(str::to_owned)) {
                Some(id) => id,
                None => return Ok(None),
            },
        };
        state.app_tools.tabs.used(thread_id, &id);
        Page::of(state, thread_id, &id).map(Some)
    }

    async fn now(&self) -> Result<Value, String> {
        self.shell.state(&self.runtime).await?.ok_or_else(|| "The tab's page is not there yet. Try again.".to_owned())
    }

    /// Waits for the UI to make the page of a new tab.
    async fn attached(&self) -> Result<Value, String> {
        let deadline = Instant::now() + ATTACH_TIMEOUT;
        loop {
            if let Some(state) = self.shell.state(&self.runtime).await? {
                return Ok(state);
            }
            if Instant::now() >= deadline {
                return Err("The app did not show the tab. Is its window still loading?".to_owned());
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Waits until the page has loaded; gives the tab as it then is.
    async fn loaded(&self, readiness: &str, limit: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + limit;
        loop {
            let state = self.now().await?;
            let loading = state["navStatus"]["kind"] == "Loading";
            if !loading || readiness == "none" || !state["dialog"].is_null() {
                return Ok(state);
            }
            // The address changes as the new document begins, so this is not the old one's word.
            if readiness == "domContentLoaded" && state["committed"] == true {
                if let Ok(Ran::Done(ready)) = self.shell.operate(&self.runtime, "ready", json!({}), Duration::from_secs(2)).await {
                    if ready == true {
                        return Ok(state);
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(format!("The page is still loading after {} s. It stays open; use `preview_wait_for` or `preview_snapshot`.", limit.as_secs()));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    fn describe(&self, state: &Value) -> Result<Value, String> {
        let open = tabs(self.state, self.thread_id)?;
        let session = open.iter().find(|tab| tab["tabId"] == self.tab_id.as_str());
        let nav = &state["navStatus"];
        let url = |nav: &Value| nav["url"].as_str().map(str::to_owned);
        let mut status = json!({
            "available": true, "visible": state["visible"] == true, "tabId": self.tab_id, "url": url(nav), "title": nav["title"].as_str(),
            "loading": nav["kind"] == "Loading", "viewport": state["viewport"], "viewportSetting": session.map(|tab| &tab["viewport"]),
            "tabs": open.iter().map(|tab| json!({ "tabId": tab["tabId"], "url": url(&tab["navStatus"]) })).collect::<Vec<_>>(),
        });
        if nav["kind"] == "LoadFailed" {
            status["loadError"] = json!({ "url": nav["url"], "code": nav["code"], "description": nav["description"] });
        }
        if !state["dialog"].is_null() {
            status["dialog"] = state["dialog"].clone();
        }
        Ok(status)
    }

    /// What an operation in the page came to, with the dialog that stopped it.
    async fn operate(&self, operation: &str, input: Value, limit: Duration) -> Result<Value, String> {
        // The page gives up first, so that it says why.
        match self.shell.operate(&self.runtime, operation, input, limit + Duration::from_secs(3)).await? {
            Ran::Done(value) => Ok(value),
            Ran::Dialog(dialog) => Ok(json!({ "dialog": dialog, "next": "Answer it with `preview_dialog`." })),
        }
    }
}

/// The address a call asks for: `url`, or a port of this computer.
fn address(input: &Value) -> Result<Option<String>, String> {
    let target = &input["target"];
    match (text(input, "url").or_else(|| text(target, "url")), target["port"].as_u64()) {
        (Some(url), None) => Ok(Some(url.to_owned())),
        (None, Some(port @ 1..=65_535)) => {
            let path = target["path"].as_str().unwrap_or_default().trim_start_matches('/');
            Ok(Some(format!("{}://localhost:{port}/{path}", if target["protocol"] == "https" { "https" } else { "http" })))
        }
        (None, None) => Ok(None),
        _ => Err("Give one of `url` and `target` with a valid `port`.".to_owned()),
    }
}

async fn open(state: &State, thread_id: &str, input: &Value) -> Result<Value, String> {
    let url = address(input)?.map(|url| crate::preview::normalize_url(&url).map_err(|_| "This is not an http(s) address.")).transpose()?;
    let show = input["open"].as_bool().unwrap_or(true);
    let known = if input["reuseExistingTab"] == false { None } else { Page::find(state, thread_id, input)? };
    let page = match known {
        Some(page) => {
            if show {
                state.previews.reveal(thread_id, &page.tab_id);
            }
            page.attached().await?;
            if let Some(url) = url {
                page.shell.action(&page.runtime, json!({ "do": "navigate", "url": url })).await?;
            }
            page
        }
        None => {
            let mut wanted = json!({ "threadId": thread_id, "reveal": show });
            if show {
                wanted["revealRequest"] = json!({ "id": new_id(), "force": false });
            }
            if let Some(url) = url {
                wanted["url"] = json!(url);
            }
            let tab = preview(state, "preview.open", wanted)?;
            let page = Page::of(state, thread_id, tab["tabId"].as_str().unwrap_or_default())?;
            state.app_tools.tabs.used(thread_id, &page.tab_id);
            page.attached().await?;
            page
        }
    };
    let now = page.loaded("load", timeout(input)).await?;
    page.describe(&now)
}

/// Sizes of the presets, upright.
const PRESETS: [(&str, u32, u32); 17] = include!("presets.rs");
const MAX_AREA: u64 = 3840 * 2160;

/// The tab's viewport as the UI keeps it.
fn viewport(input: &Value) -> Result<Value, String> {
    let size = |key: &str| input[key].as_u64().filter(|size| (240..=3840).contains(size));
    match input["mode"].as_str() {
        Some("fill") => Ok(json!({ "_tag": "fill" })),
        Some("freeform") => {
            let (width, height) = size("width").zip(size("height")).filter(|(width, height)| width * height <= MAX_AREA).ok_or("`width` and `height` must be 240 to 3840, and no more than 3840 × 2160 in all.")?;
            Ok(json!({ "_tag": "freeform", "width": width, "height": height }))
        }
        Some("preset") => {
            let preset = input["preset"].as_str().unwrap_or_default();
            let (id, width, height) = PRESETS.iter().find(|(id, _, _)| *id == preset).ok_or_else(|| format!("Presets: {}.", PRESETS.map(|(id, _, _)| id).join(", ")))?;
            let turned = match input["orientation"].as_str() {
                Some("portrait") => width > height,
                Some("landscape") => height > width,
                _ => false,
            };
            let (width, height) = if turned { (height, width) } else { (width, height) };
            Ok(json!({ "_tag": "preset", "presetId": id, "width": width, "height": height }))
        }
        _ => Err("`mode` is fill, freeform or preset.".to_owned()),
    }
}

/// The files of an upload, read here as the page cannot.
fn files(input: &Value) -> Result<Value, String> {
    let paths = input["paths"].as_array().filter(|paths| paths.len() <= 20).ok_or("`paths` takes up to 20 files.")?;
    let mut total = 0;
    let mut files = Vec::new();
    for path in paths.iter().filter_map(Value::as_str) {
        let failed = |error: std::io::Error| format!("Could not read {path}: {error}");
        if !Path::new(path).is_absolute() {
            return Err(format!("{path} is not an absolute path."));
        }
        total += std::fs::metadata(path).map_err(failed)?.len();
        if total > MAX_UPLOAD_BYTES {
            return Err("These files are over 20 MB in all.".to_owned());
        }
        let bytes = std::fs::read(path).map_err(failed)?;
        let name = Path::new(path).file_name().unwrap_or_default().to_string_lossy();
        files.push(json!({ "name": name, "type": mime_guess::from_path(path).first_or_octet_stream().to_string(), "data": BASE64.encode(bytes) }));
    }
    Ok(files.into())
}

async fn act(page: &Page<'_>, input: &Value) -> Result<Value, String> {
    let action = required(input, "action")?;
    let named = ["selector", "locator"].iter().filter(|key| text(input, key).is_some()).count();
    let at = usize::from(input["x"].is_number() && input["y"].is_number());
    match action {
        "click" | "hover" if named + at != 1 => return Err("Give one target: `locator`, or `x` with `y`.".to_owned()),
        "select" if named != 1 || !input["values"].is_array() => return Err("`select` needs a `locator` and `values`.".to_owned()),
        "drag" if text(input, "source").is_none() || text(input, "target").is_none() => return Err("`drag` needs `source` and `target`.".to_owned()),
        "type" if !input["text"].is_string() => return Err("`text` is missing.".to_owned()),
        "press" if input["key"].as_str().is_none_or(str::is_empty) => return Err("`key` is missing.".to_owned()),
        "scroll" if !input["deltaX"].is_number() && !input["deltaY"].is_number() => return Err("Give `deltaX` or `deltaY`.".to_owned()),
        "click" | "hover" | "select" | "drag" | "type" | "press" | "scroll" | "upload" => {}
        _ => return Err(format!("There is no action {action}.")),
    }
    let mut given = input.clone();
    given["timeoutMs"] = json!(timeout(input).as_millis() as u64);
    if action == "upload" {
        given["files"] = files(input)?;
    }
    let result = page.operate(action, given, timeout(input)).await?;
    Ok(if result.is_null() { json!({}) } else { result })
}

async fn snapshot(page: &Page<'_>, input: &Value) -> Result<Output, String> {
    let now = page.now().await?;
    let mut value = page.describe(&now)?;
    let Some(fields) = value.as_object_mut() else { return Ok(value.into()) };
    fields.remove("tabs");
    if now["dialog"].is_null() {
        if let Value::Object(seen) = page.operate("snapshot", json!({}), DEFAULT_TIMEOUT).await? {
            fields.extend(seen);
        }
        if let Ran::Done(entries @ Value::Array(_)) = page.shell.evaluate(&page.runtime, "return window.__zeruxConsole?.() ?? []", Duration::from_secs(5)).await? {
            fields.insert("consoleEntries".into(), entries);
        }
    }
    let (show, save) = (input["includeImage"] == true, input["save"] == true);
    let mut output = Output { value, png: None };
    if show || save {
        let png = page.shell.picture(&page.runtime).await?;
        if save {
            let dir = page.state.options.data_dir.join("browser-captures");
            let path = dir.join(format!("Screenshot {}.png", new_id()));
            std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &png)).map_err(|e| format!("Could not save the screenshot: {e}"))?;
            output.value["screenshotPath"] = json!(path);
        }
        output.png = show.then(|| BASE64.encode(&png));
    }
    Ok(output)
}

/// Runs the agent's `code`: an expression, or the body of a function when it is not one.
async fn evaluate(page: &Page<'_>, code: &str, limit: Duration) -> Result<Ran, String> {
    let result = |value: &str| format!("const value = await ({value}); return JSON.parse(JSON.stringify(value) ?? 'null');");
    let expression = code.trim().trim_end_matches(';');
    // Not through `eval`, which a page may forbid. Code that does not parse has not run.
    match page.shell.evaluate(&page.runtime, &result(&format!("\n{expression}\n")), limit).await {
        Err(error) if error.starts_with("SyntaxError") => page.shell.evaluate(&page.runtime, &result(&format!("(async () => {{\n{code}\n}})()")), limit).await,
        ran => ran,
    }
}

pub async fn run(state: &Arc<State>, caller: &Caller, name: &str, input: &Value) -> Result<Output, String> {
    let thread_id = &caller.id;
    if name == "preview_open" {
        return open(state, thread_id, input).await.map(Output::from);
    }
    let Some(page) = Page::find(state, thread_id, input)? else {
        if name == "preview_status" {
            return Ok(json!({ "available": true, "visible": false, "tabId": null, "url": null, "title": null, "loading": false, "tabs": [] }).into());
        }
        return Err("This thread has no browser tab. Open one with `preview_open`.".to_owned());
    };
    page.attached().await?;
    let value = match name {
        "preview_status" => page.describe(&page.now().await?)?,
        "preview_navigate" => {
            let url = address(input)?.ok_or("Give one of `url` and `target`.")?;
            let url = crate::preview::normalize_url(&url).map_err(|_| "This is not an http(s) address.")?;
            page.shell.action(&page.runtime, json!({ "do": "navigate", "url": url })).await?;
            page.describe(&page.loaded(input["readiness"].as_str().unwrap_or("load"), timeout(input)).await?)?
        }
        "preview_dialog" => {
            let accept = input["accept"].as_bool().ok_or("`accept` is missing.")?;
            if !page.shell.answer(&page.runtime, accept, input["promptText"].as_str().map(str::to_owned)).await? {
                return Err("The page has no dialog open.".to_owned());
            }
            json!({})
        }
        "preview_resize" => {
            let setting = viewport(input)?;
            preview(state, "preview.resize", json!({ "threadId": thread_id, "tabId": page.tab_id, "viewport": setting }))?;
            page.shell.action(&page.runtime, json!({ "do": "layout", "width": setting["width"], "height": setting["height"] })).await?;
            // The UI lays a tab on screen out again by itself.
            let deadline = Instant::now() + Duration::from_secs(2);
            let viewport = loop {
                tokio::time::sleep(POLL).await;
                let viewport = page.now().await?["viewport"].take();
                let fits = |key: &str| setting[key].as_f64().is_none_or(|wanted| viewport[key].as_f64().is_some_and(|now| (now - wanted).abs() <= 1.0));
                if (fits("width") && fits("height")) || Instant::now() >= deadline {
                    break viewport;
                }
            };
            json!({ "tabId": page.tab_id, "setting": setting, "viewport": viewport })
        }
        "preview_set_appearance" => {
            let scheme = input["colorScheme"].as_str().filter(|scheme| ["system", "light", "dark"].contains(scheme)).ok_or("`colorScheme` is system, light or dark.")?;
            page.shell.action(&page.runtime, json!({ "do": "colorScheme", "scheme": scheme })).await?;
            json!({ "tabId": page.tab_id, "colorScheme": scheme })
        }
        "preview_snapshot" => return snapshot(&page, input).await,
        "preview_act" => act(&page, input).await?,
        "preview_evaluate" => {
            match evaluate(&page, required(input, "expression")?, timeout(input)).await? {
                Ran::Done(value) if value.to_string().len() > MAX_VALUE_BYTES => return Err("The value is over 64 KB. Return less.".to_owned()),
                Ran::Done(value) => json!({ "value": value }),
                Ran::Dialog(dialog) => json!({ "value": null, "dialog": dialog, "next": "Answer it with `preview_dialog`." }),
            }
        }
        "preview_wait_for" => wait_for(&page, input).await?,
        "preview_recording_start" | "preview_recording_stop" => {
            let on = name.ends_with("start");
            let done = page.shell.record(&page.runtime, on);
            tokio::time::timeout(RECORDING_TIMEOUT, done).await.map_err(|_| "The app did not answer in time.")??
        }
        _ => return Err(format!("There is no tool {name}.")),
    };
    Ok(value.into())
}

/// Asked again and again from here: the page may be replaced while it waits.
async fn wait_for(page: &Page<'_>, input: &Value) -> Result<Value, String> {
    let wanted: Map<String, Value> = ["selector", "locator", "text", "urlIncludes"].iter().filter_map(|key| Some(((*key).to_owned(), json!(text(input, key)?)))).collect();
    if wanted.is_empty() {
        return Err("Give `locator`, `text` or `urlIncludes` to wait for.".to_owned());
    }
    let wanted = Value::Object(wanted);
    let deadline = Instant::now() + timeout(input);
    loop {
        // A page on its way out cannot answer.
        let seen = page.operate("matches", wanted.clone(), Duration::from_secs(5)).await;
        match &seen {
            Ok(value) if value == true => return Ok(json!({})),
            Ok(value) if value.is_object() => return Ok(value.clone()),
            Err(error) if error.contains("locator") => return seen,
            _ => {}
        }
        if Instant::now() >= deadline {
            return Err(format!("Nothing matched {wanted} in time."));
        }
        tokio::time::sleep(POLL * 2).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_an_address_or_a_port_here() {
        let at = |input: Value| address(&input);
        assert_eq!(at(json!({ "url": " x.dev " })), Ok(Some("x.dev".into())));
        assert_eq!(at(json!({ "target": { "kind": "environment-port", "port": 5173, "path": "/a?b=1" } })), Ok(Some("http://localhost:5173/a?b=1".into())));
        assert_eq!(at(json!({})), Ok(None));
        assert!(at(json!({ "url": "x.dev", "target": { "port": 1 } })).is_err() && at(json!({ "target": { "port": 70_000 } })).is_err());
    }

    #[test]
    fn a_viewport_fits_the_screen_it_names() {
        assert_eq!(viewport(&json!({ "mode": "freeform", "width": 800, "height": 600 })).unwrap(), json!({ "_tag": "freeform", "width": 800, "height": 600 }));
        assert!(viewport(&json!({ "mode": "freeform", "width": 800 })).is_err());
        let (id, width, height) = PRESETS[0];
        let turned = viewport(&json!({ "mode": "preset", "preset": id, "orientation": "landscape" })).unwrap();
        assert_eq!((turned["width"].as_u64(), turned["height"].as_u64()), (Some(u64::from(width.max(height))), Some(u64::from(width.min(height)))));
    }
}
