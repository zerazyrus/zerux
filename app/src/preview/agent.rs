//! The tabs as an agent drives them (`preview_*`): the server's [`Browser`] over the views of
//! [`super`]. `agent.js` acts in the page, in the world it shares with `isolated.js`.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use block2::RcBlock;
use objc2_foundation::{NSError, NSString, ns_string};
use objc2_web_kit::WKContentWorld;
use serde_json::{Value, json};
use tauri::AppHandle;
use tokio::sync::oneshot;
use uuid::Uuid;
use zerux_server::{Answer, Browser, Ran};

use super::*;

pub struct Driver(pub AppHandle);

/// The recordings the page was asked to start or end, by the id it answers with.
static RECORDS: LazyLock<Mutex<HashMap<String, oneshot::Sender<Value>>>> = LazyLock::new(Mutex::default);

/// The page's answer to `preview-record`.
#[tauri::command]
pub fn preview_recorded(id: String, result: Value) {
    if let Some(call) = RECORDS.lock().unwrap_or_else(|p| p.into_inner()).remove(&id) {
        let _ = call.send(result);
    }
}

/// `body` as a function whose outcome is text, so that a failure of the page's own code is
/// told from code that does not parse: WebKit reports that one itself.
fn wrap(body: &str) -> String {
    format!("try {{ return JSON.stringify({{ value: (await (async () => {{\n{body}\n}})()) ?? null }}); }} catch (error) {{ return JSON.stringify({{ error: `${{error}}` }}); }}")
}

fn error_text(error: &NSError) -> String {
    let said = error.userInfo().objectForKey(ns_string!("WKJavaScriptExceptionMessage")).and_then(|said| said.downcast::<NSString>().ok());
    said.map_or_else(|| "The page changed before it answered.".to_owned(), |said| said.to_string())
}

impl Driver {
    async fn run(&self, tab: &str, code: String, isolated: bool, limit: Duration) -> Result<Ran, String> {
        let (asks, mut dialog) = oneshot::channel();
        let id = tab.to_owned();
        let ran = on_main(&self.0, move |done: oneshot::Sender<Result<String, String>>| {
            let done = Cell::new(Some(done));
            let answer = move |result| drop(done.take().map(|done| done.send(result)));
            let Some(tab) = find(&id).filter(|tab| tab.guest.borrow().is_some()) else { return answer(Err("The tab's page is not there. Try again.".into())) };
            if let Some(open) = &*tab.dialog.borrow() {
                let _ = asks.send(open.describe());
                return;
            }
            tab.waiting.borrow_mut().retain(|call| !call.is_closed());
            tab.waiting.borrow_mut().push(asks);
            let block = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
                // SAFETY: WebKit passes objects that live as long as the call, or null.
                let (value, error) = unsafe { (value.as_ref(), error.as_ref()) };
                answer(match value.and_then(|value| value.downcast_ref::<NSString>()) {
                    Some(text) => Ok(text.to_string()),
                    None => Err(error.map_or_else(|| "The page gave no answer.".into(), error_text)),
                });
            });
            tab.with(|web| {
                let main = web.mtm();
                // SAFETY: on the main thread, without arguments whose types could be wrong.
                unsafe {
                    let world = if isolated { world(main) } else { WKContentWorld::pageWorld(main) };
                    web.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(&NSString::from_str(&code), None, None, &world, Some(&block));
                }
            });
        });
        let ran = tokio::select! {
            biased;
            Ok(open) = &mut dialog => return Ok(Ran::Dialog(open)),
            ran = tokio::time::timeout(limit, ran) => ran.map_err(|_| "The page did not answer in time.")?,
        };
        let text = match (ran, dialog.try_recv()) {
            (_, Ok(open)) => return Ok(Ran::Dialog(open)),
            (ran, _) => ran??,
        };
        let mut result: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        match result["error"].as_str() {
            Some(error) if isolated => Err(error.trim_start_matches("Error: ").to_owned()),
            Some(error) => Err(format!("Uncaught {error}")),
            None => Ok(Ran::Done(result["value"].take())),
        }
    }
}

impl Browser for Driver {
    fn state<'a>(&'a self, tab: &'a str) -> Answer<'a, Option<Value>> {
        let id = tab.to_owned();
        Box::pin(on_main(&self.0, move |done| {
            let state = find(&id).filter(|tab| tab.guest.borrow().is_some()).map(|tab| {
                let mut state = tab.state();
                let zoom = tab.zoom.get() * tab.scale.get();
                let size = tab.with(|web| web.frame().size).unwrap_or(NSSize::ZERO);
                state["viewport"] = json!({ "width": (size.width / zoom).round(), "height": (size.height / zoom).round() });
                state["visible"] = json!(tab.on_screen());
                state["committed"] = json!(tab.committed.get());
                state["dialog"] = tab.dialog.borrow().as_ref().map_or(Value::Null, view::Dialog::describe);
                state
            });
            let _ = done.send(state);
        }))
    }

    fn action<'a>(&'a self, tab: &'a str, action: Value) -> Answer<'a, ()> {
        let (app, id) = (self.0.clone(), tab.to_owned());
        Box::pin(async move {
            let action: Action = serde_json::from_value(action).map_err(|e| e.to_string())?;
            let handle = app.clone();
            on_main(&app, move |done| {
                preview_tab(handle, id, action);
                let _ = done.send(());
            })
            .await
        })
    }

    fn operate<'a>(&'a self, tab: &'a str, operation: &'a str, input: Value, limit: Duration) -> Answer<'a, Ran> {
        let body = format!("const operation = {}; const input = {input};\n{}", json!(operation), include_str!("agent.js"));
        Box::pin(self.run(tab, wrap(&body), true, limit))
    }

    fn evaluate<'a>(&'a self, tab: &'a str, body: &'a str, limit: Duration) -> Answer<'a, Ran> {
        Box::pin(self.run(tab, wrap(body), false, limit))
    }

    fn picture<'a>(&'a self, tab: &'a str) -> Answer<'a, Vec<u8>> {
        Box::pin(async move { picture(&self.0, tab.to_owned(), None, false).await.map(|picture| picture.bytes).map_err(|reason| format!("Could not take a picture of the page ({reason}).")) })
    }

    fn answer<'a>(&'a self, tab: &'a str, accept: bool, text: Option<String>) -> Answer<'a, bool> {
        let id = tab.to_owned();
        Box::pin(on_main(&self.0, move |done| {
            let _ = done.send(find(&id).is_some_and(|tab| tab.answer(accept, text.as_deref())));
        }))
    }

    fn record<'a>(&'a self, tab: &'a str, on: bool) -> Answer<'a, Value> {
        Box::pin(async move {
            let id = Uuid::new_v5(&Uuid::NAMESPACE_URL, format!("{tab}{on}{}", Utc::now()).as_bytes()).to_string();
            let (done, answer) = oneshot::channel();
            RECORDS.lock().unwrap_or_else(|p| p.into_inner()).insert(id.clone(), done);
            let (app, event) = (self.0.clone(), json!({ "id": id, "tabId": tab, "on": on }));
            on_main(&self.0, move |sent| {
                emit(&app, "preview-record", event);
                let _ = sent.send(());
            })
            .await?;
            let mut result = answer.await.map_err(|_| "The app closed.")?;
            result["error"].as_str().map_or(Ok(()), |error| Err(error.to_owned()))?;
            Ok(result["value"].take())
        })
    }
}
