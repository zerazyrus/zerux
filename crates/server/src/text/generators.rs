//! Text generators: model APIs the user added in settings, which write texts but cannot run as
//! agents. OpenAI's chat API, spoken by many, and Anthropic's.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::{Method, Url};
use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::State;
use crate::secrets::REDACTED;

const GENERATE_TIMEOUT: Duration = Duration::from_secs(120);
const LIST_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_PAGES: usize = 10;
const MAX_DETAIL: usize = 300;

/// The models each saved generator listed, with the settings they were asked with.
#[derive(Default)]
pub struct Cache(Mutex<HashMap<String, (Value, Vec<Value>)>>);

/// The settings of the generator `id`.
pub fn configured(state: &State, id: &str) -> Option<Value> {
    state.settings.sparse().get("textGenerators").and_then(|all| all.get(id)).cloned()
}

fn label(config: &Value) -> String {
    let host = || config["baseUrl"].as_str().and_then(|url| Url::parse(url).ok()).and_then(|url| url.host_str().map(str::to_owned));
    config["label"].as_str().map(str::trim).filter(|label| !label.is_empty()).map(str::to_owned).or_else(host).unwrap_or_else(|| "The text generator".to_owned())
}

struct Api {
    anthropic: bool,
    base: Url,
    key: String,
    label: String,
}

impl Api {
    fn new(config: &Value, key: String) -> Result<Api, String> {
        let label = label(config);
        let base = config["baseUrl"].as_str().and_then(|url| Url::parse(url.trim()).ok()).filter(|url| matches!(url.scheme(), "http" | "https"));
        Ok(Api { anthropic: config["kind"] == "anthropic", base: base.ok_or_else(|| format!("{label} has no usable base URL."))?, key, label })
    }

    /// Sends a request and reads the JSON of a 2xx answer; anything else is a readable error.
    async fn send(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>, timeout: Duration) -> Result<Value, String> {
        let mut url = self.base.clone();
        url.set_fragment(None);
        url.set_query(None);
        url.set_path(&format!("{}{path}", self.base.path().trim_end_matches('/')));
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        // A redirect could carry the key to another site.
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(timeout).build().map_err(|error| error.to_string())?;
        let mut request = client.request(method, url);
        if self.anthropic {
            request = request.header("x-api-key", &self.key).header("anthropic-version", "2023-06-01");
        } else if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let failed = |error: reqwest::Error| {
            if error.is_timeout() { format!("{} took too long to respond.", self.label) } else { format!("Couldn't reach {}. Check the base URL and your connection.", self.label) }
        };
        let response = request.send().await.map_err(failed)?;
        let status = response.status();
        let body = response.bytes().await.map_err(failed)?;
        let body = serde_json::from_slice::<Value>(&body).ok();
        if !status.is_success() {
            let message = body.as_ref().and_then(|body| body["error"]["message"].as_str());
            return Err(refusal(&self.label, status.as_u16(), message));
        }
        body.ok_or_else(|| self.unreadable())
    }

    fn unreadable(&self) -> String {
        format!("{} returned a reply Zerux couldn't read.", self.label)
    }

    async fn generate(&self, model: &str, prompt: &str) -> Result<String, String> {
        let mut body = json!({ "model": model, "messages": [{ "role": "user", "content": prompt }] });
        if self.anthropic {
            body["max_tokens"] = json!(8192);
        }
        let answer = self.send(Method::POST, if self.anthropic { "/messages" } else { "/chat/completions" }, &[], Some(body), GENERATE_TIMEOUT).await?;
        let (text, cut) = if self.anthropic {
            let blocks = answer["content"].as_array().ok_or_else(|| self.unreadable())?;
            let text = blocks.iter().filter(|block| block["type"] == "text").filter_map(|block| block["text"].as_str()).collect::<String>();
            (text, answer["stop_reason"] == "max_tokens")
        } else {
            let choice = answer["choices"].as_array().ok_or_else(|| self.unreadable())?.first().cloned().unwrap_or_default();
            (choice["message"]["content"].as_str().unwrap_or_default().to_owned(), choice["finish_reason"] == "length")
        };
        if cut {
            return Err(format!("{} reached its output limit.", self.label));
        }
        Some(text.trim().to_owned()).filter(|text| !text.is_empty()).ok_or_else(|| format!("{} returned no text.", self.label))
    }

    async fn models(&self) -> Result<Vec<Value>, String> {
        let mut models = BTreeMap::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = if self.anthropic { vec![("limit", "1000")] } else { Vec::new() };
            query.extend(after.as_deref().map(|id| ("after_id", id)));
            let page = self.send(Method::GET, "/models", &query, None, LIST_TIMEOUT).await?;
            for entry in page["data"].as_array().ok_or_else(|| self.unreadable())? {
                let Some(id) = entry["id"].as_str().map(str::trim).filter(|id| !id.is_empty()) else { continue };
                let name = entry[if self.anthropic { "display_name" } else { "name" }].as_str().map(str::trim).filter(|name| !name.is_empty());
                models.insert(id.to_owned(), json!({ "id": id, "name": name.unwrap_or(id) }));
            }
            let last = page["last_id"].as_str().map(str::to_owned).filter(|_| self.anthropic && page["has_more"] == true);
            if last.is_none() || last == after {
                break;
            }
            after = last;
        }
        Ok(models.into_values().collect())
    }
}

fn refusal(label: &str, status: u16, message: Option<&str>) -> String {
    let reason = match status {
        401 | 403 => "rejected the API key".to_owned(),
        404 => "couldn't find that model or endpoint".to_owned(),
        429 => "is rate-limiting requests".to_owned(),
        _ => format!("returned HTTP {status}"),
    };
    match message.map(str::trim).filter(|message| !message.is_empty()) {
        Some(message) => format!("{label} {reason}: {}", message.chars().take(MAX_DETAIL).collect::<String>()),
        None => format!("{label} {reason}."),
    }
}

/// The key saved for the generator `id`, which its settings only mark.
fn key_of(state: &State, id: &str, config: &Value) -> Result<String, String> {
    match &config["apiKey"] {
        Value::String(key) if key == REDACTED => Ok(state.settings.generator_key(id).unwrap_or_default()),
        Value::String(key) => Ok(key.clone()),
        Value::Null => Ok(String::new()),
        _ => Err(format!("The API key of {} is kept in a secret provider, which Zerux cannot read. Type the key instead.", label(config))),
    }
}

/// Asks the generator `id` and reads the JSON object in its answer.
pub async fn generate(state: &State, id: &str, model: &str, prompt: &str) -> Result<Value, String> {
    let config = configured(state, id).ok_or("That text generator no longer exists.")?;
    if config["enabled"] == false {
        return Err(format!("{} is off. Turn it on in Settings → Providers.", label(&config)));
    }
    let api = Api::new(&config, key_of(state, id, &config)?)?;
    let text = api.generate(model, prompt).await?;
    json_in(&text).ok_or_else(|| format!("{} returned invalid structured output.", api.label))
}

/// The JSON object in an answer that may have words or a code fence around it.
fn json_in(text: &str) -> Option<Value> {
    let starts = text.match_indices('{').map(|(start, _)| start);
    starts.take(20).find_map(|start| serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>().next()?.ok())
}

/// `server.listTextGeneratorModels`: what a saved or edited generator offers, and with `test`
/// whether a model answers.
pub async fn list_models(state: &State, payload: &Value) -> Exit {
    match list(state, payload).await {
        Ok(value) => Exit::Success { value },
        Err(detail) => Exit::fail(json!({ "_tag": "TextGeneratorError", "detail": detail })),
    }
}

async fn list(state: &State, payload: &Value) -> Result<Value, String> {
    let id = payload["id"].as_str().unwrap_or_default();
    let saved = configured(state, id);
    let edited = payload.get("config").filter(|config| !config.is_null());
    let mut config = edited.cloned().or_else(|| saved.clone()).ok_or("That text generator no longer exists.")?;
    // The saved key goes only to the address it was saved for.
    if edited.is_some() && config["apiKey"] == REDACTED && saved.is_none_or(|saved| saved["baseUrl"] != config["baseUrl"]) {
        config["apiKey"] = json!("");
    }
    let test = payload["test"] == true;
    let cacheable = edited.is_none() && !test;
    let cache = || state.generators.0.lock().unwrap_or_else(|p| p.into_inner());
    // The key itself is part of what was asked, as it is only marked in the settings.
    let key = key_of(state, id, &config)?;
    let asked = json!([config, key]);
    if cacheable && payload["refresh"] != true {
        if let Some((_, models)) = cache().get(id).filter(|(known, _)| *known == asked) {
            return Ok(json!({ "models": models }));
        }
    }
    let api = Api::new(&config, key)?;
    let models = api.models().await?;
    if test {
        let named = |model: &&Value| {
            let id = model["id"].as_str().unwrap_or_default().to_lowercase();
            id.split(|c: char| !c.is_ascii_alphabetic()).any(|word| matches!(word, "haiku" | "mini" | "flash" | "nano"))
        };
        let cheap = models.iter().find(named).or(models.first()).and_then(|model| model["id"].as_str());
        let model = payload["model"].as_str().or(cheap).ok_or_else(|| format!("{} lists no models to test with.", api.label))?;
        api.generate(model, "Reply with OK.").await?;
        return Ok(json!({ "models": models, "testedModel": model }));
    }
    if cacheable {
        cache().insert(id.to_owned(), (asked, models.clone()));
    }
    Ok(json!({ "models": models }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_may_have_words_around_its_json() {
        assert_eq!(json_in("Sure {ok}:\n```json\n{\"title\": \"A {b}\"}\n```").unwrap()["title"], "A {b}");
        assert_eq!(json_in("no"), None);
    }

    #[test]
    fn refusals_say_what_to_fix() {
        assert_eq!(refusal("X", 401, None), "X rejected the API key.");
        assert_eq!(refusal("X", 500, Some(" busy ")), "X returned HTTP 500: busy");
    }
}
