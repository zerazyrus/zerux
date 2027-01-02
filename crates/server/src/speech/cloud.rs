//! Transcription by OpenAI, xAI, OpenRouter or ElevenLabs, with the user's own key. A recording
//! goes only to the service the user chose, and only while its key is the one it started with.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::catalog::effective_language;
use super::service::Options;
use super::sound::{self, Encoding};
use super::{fillers, words};
use crate::State;
use crate::providers::download;
use crate::secrets::REDACTED;
use crate::settings::Object;

pub const PROVIDERS: [&str; 4] = ["openai", "xai", "openrouter", "elevenlabs"];

const LANGUAGES: [&str; 34] = [
    "ar", "bg", "ca", "cs", "da", "de", "el", "en", "es", "fa", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja", "ko", "mk", "ms", "nl", "pl", "pt", "ro", "ru", "sk", "sv", "th", "tr", "uk", "ur",
    "vi", "zh",
];

static MODEL_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?i)[a-z\d][a-z\d.-]*/[a-z\d][a-z\d._-]*$").expect("a fixed pattern"));
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?i)[a-z][a-z\d+.-]*://").expect("a fixed pattern"));

fn is_model_id(id: &str) -> bool {
    (3..=160).contains(&id.len()) && MODEL_ID.is_match(id) && !id.to_ascii_lowercase().starts_with("openrouter/")
}

/// An address is no key, though it is often pasted for one.
pub fn is_key(key: &str) -> bool {
    (1..=4096).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_graphic()) && !ADDRESS.is_match(key)
}

#[derive(Debug)]
pub enum Error {
    InvalidAudio,
    /// Why, as the app names it.
    Refused(&'static str),
}

const UNAVAILABLE: Error = Error::Refused("unavailable");

/// OpenRouter's list of transcription models, each `(id, name)`, and when it was read.
type Models = Arc<Vec<(String, String)>>;

#[derive(Default)]
pub struct Cloud {
    models: Mutex<Option<(Instant, Models)>>,
    pub voices: super::cloud_voice::Routed,
}

pub fn client(timeout: Duration) -> Result<reqwest::Client, Error> {
    // A redirect could carry the key and the recording to another site.
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(timeout).build().map_err(|_| UNAVAILABLE)
}

/// What is saved as the key of `provider`: nothing, the key, or where a password manager has it.
pub fn credential(state: &State, provider: &str) -> Option<Value> {
    let saved = state.settings.full().get("cloudSpeechCredentials").map(|all| all[provider].clone())?;
    match saved {
        Value::String(mark) if mark == REDACTED => state.settings.cloud_speech_key(provider).map(Value::String),
        Value::String(text) => Some(Value::String(text)).filter(|text| text != ""),
        Value::Null => None,
        reference => Some(reference),
    }
}

/// The key that `source` stands for, if that is still what is saved once it is read: a password
/// manager may take longer than the user keeps the key.
pub async fn key(state: &State, provider: &str, source: &Value) -> Result<String, Error> {
    let key = match source {
        Value::String(key) => Some(key.clone()),
        reference => crate::secret_requests::read_reference(state, reference).await,
    };
    let key = key.filter(|key| is_key(key)).ok_or(Error::Refused("unreadable-key"))?;
    match credential(state, provider) {
        None => Err(Error::Refused("missing-key")),
        Some(now) if now != *source => Err(Error::Refused("key-changed")),
        Some(_) => Ok(key),
    }
}

pub fn set_key(state: &State, provider: &str, key: Value) -> Result<(), Value> {
    let key = if key.is_null() { json!("") } else { key };
    let patch = Object::from_iter([("cloudSpeechCredentials".to_owned(), json!({ provider: key }))]);
    state.settings.update(&patch, &Value::Null).map(drop)
}

pub fn configured(state: &State) -> Value {
    PROVIDERS.iter().map(|provider| ((*provider).to_owned(), json!(credential(state, provider).is_some()))).collect::<Object>().into()
}

/// OpenRouter's transcription models that keep nothing of what they are sent.
pub async fn models(state: &State) -> Result<Models, Error> {
    let mut known = state.cloud_speech.models.lock().await;
    if let Some((at, models)) = &*known {
        if at.elapsed() < Duration::from_secs(600) {
            return Ok(Arc::clone(models));
        }
    }
    let url = download::address(state, "https://openrouter.ai/api/v1/models?output_modalities=transcription&zdr=true");
    let response = client(Duration::from_secs(10))?.get(url).send().await.and_then(reqwest::Response::error_for_status).map_err(|_| UNAVAILABLE)?;
    let list: Value = response.json().await.map_err(|_| UNAVAILABLE)?;
    let model = |entry: &Value| {
        let id = entry["id"].as_str().filter(|id| is_model_id(id))?;
        let name = entry["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(id);
        Some((id.to_owned(), name.to_owned()))
    };
    let models = Arc::new(list["data"].as_array().ok_or(UNAVAILABLE)?.iter().filter_map(model).collect::<Vec<_>>());
    *known = Some((Instant::now(), Arc::clone(&models)));
    Ok(models)
}

/// The fields of a multipart request before its file. xAI ignores what comes after it.
fn fields(provider: &str, language: &str, options: &Options) -> Vec<(&'static str, String)> {
    let terms: Vec<_> = options.speech_custom_words.iter().map(|word| word.term.clone()).collect();
    let known = (language != "auto").then(|| language.to_owned());
    let vocabulary = |field: &'static str, accepts: fn(&str) -> bool| words::vocabulary(&options.speech_hints, &terms, accepts).into_iter().map(move |term| (field, term));
    let mut fields = Vec::new();
    match provider {
        "openai" => {
            fields.push(("model", "gpt-transcribe".to_owned()));
            fields.extend(known.map(|language| ("languages[]", language)));
            fields.extend(vocabulary("keywords[]", |term| !term.contains(['<', '>', '\r', '\n'])));
        }
        "xai" => {
            fields.push(("model", "grok-voice-transcribe-2.0".to_owned()));
            let formats = known.is_some();
            fields.extend(known.map(|language| ("language", language)));
            fields.extend(vocabulary("keyterm", |_| true));
            if formats {
                fields.push(("format", "true".to_owned()));
            }
            // The word for corrections may be one it takes for a filler.
            let keeps = !options.speech_remove_filler_words || options.speech_correction_word.as_deref().is_some_and(|word| !word.is_empty());
            fields.push(("filler_words", keeps.to_string()));
            if !options.speech_silence_filtering {
                fields.push(("vad_threshold", "0".to_owned()));
            }
        }
        _ => {
            fields.push(("model_id", "scribe_v3".to_owned()));
            fields.extend(known.map(|language| ("language_code", language)));
            fields.extend(vocabulary("keyterms", |term| term.encode_utf16().count() <= 50 && term.split_whitespace().count() <= 5));
            fields.push(("tag_audio_events", "false".to_owned()));
        }
    }
    fields
}

pub async fn transcribe(state: &State, provider: &str, model: Option<&str>, audio: &[u8], encoding: Encoding, options: &Options) -> Result<String, Error> {
    let limit = Duration::from_secs(120);
    tokio::time::timeout(limit, send(state, provider, model, audio, encoding, options)).await.map_err(|_| UNAVAILABLE)?
}

async fn send(state: &State, provider: &str, model: Option<&str>, audio: &[u8], encoding: Encoding, options: &Options) -> Result<String, Error> {
    let source = credential(state, provider).ok_or(Error::Refused("missing-key"))?;
    let routed = provider == "openrouter";
    let model = model.filter(|model| is_model_id(model));
    if routed && model.is_none() {
        return Err(Error::Refused("model-unavailable"));
    }
    let audio = match encoding {
        Encoding::M4a if sound::is_m4a(audio) => audio.to_vec(),
        Encoding::Pcm16 if !audio.is_empty() && audio.len() % 2 == 0 => sound::wav(audio),
        Encoding::Float32 => sound::wav(&sound::to_pcm16(&sound::decode(audio, encoding).ok_or(Error::InvalidAudio)?)),
        _ => return Err(Error::InvalidAudio),
    };
    let (format, mime) = if encoding == Encoding::M4a { ("m4a", "audio/mp4") } else { ("wav", "audio/wav") };
    let language = effective_language(&LANGUAGES, true, &options.speech_language);
    if routed && !models(state).await?.iter().any(|(id, _)| Some(id.as_str()) == model) {
        return Err(Error::Refused("model-unavailable"));
    }
    let key = key(state, provider, &source).await?;
    let url = match provider {
        "openai" => "https://api.openai.com/v1/audio/transcriptions",
        "xai" => "https://api.x.ai/v1/stt",
        "openrouter" => "https://openrouter.ai/api/v1/audio/transcriptions",
        _ => "https://api.elevenlabs.io/v1/speech-to-text",
    };
    let request = client(Duration::from_secs(120))?.post(download::address(state, url));
    let request = if provider == "elevenlabs" { request.header("xi-api-key", key) } else { request.bearer_auth(key) };
    let request = if routed {
        let mut body = json!({ "model": model, "input_audio": { "data": STANDARD.encode(&audio), "format": format }, "provider": { "zdr": true } });
        if language != "auto" {
            body["language"] = json!(language);
        }
        request.json(&body)
    } else {
        let form = fields(provider, &language, options).into_iter().fold(Form::new(), |form, (name, value)| form.text(name, value));
        let file = Part::bytes(audio).file_name(format!("dictation.{format}")).mime_str(mime).map_err(|_| UNAVAILABLE)?;
        request.multipart(form.part("file", file))
    };
    let response = request.send().await.map_err(|_| UNAVAILABLE)?;
    let status = response.status();
    if !status.is_success() {
        let body = tokio::time::timeout(Duration::from_secs(2), response.text()).await.ok().and_then(Result::ok).unwrap_or_default();
        eprintln!("[speech] {provider} answered HTTP {}: {}", status.as_u16(), body.chars().take(500).collect::<String>());
        return Err(Error::Refused(match status.as_u16() {
            429 => "rate-limit",
            401..=403 => "rejected-key",
            404 if routed => "model-unavailable",
            _ => "unavailable",
        }));
    }
    let answer: Value = response.json().await.map_err(|_| UNAVAILABLE)?;
    let text = words::apply_aliases(answer["text"].as_str().ok_or(UNAVAILABLE)?, &options.speech_custom_words);
    Ok(if options.speech_remove_filler_words { fillers::remove(&text, Some(&language), options.speech_correction_word.as_deref()) } else { text.trim().to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_models_are_told_from_other_text() {
        assert!(is_key("sk-abc_123") && !is_key("https://openai.com/key") && !is_key("two words") && !is_key("") && !is_key("khoá"));
        assert!(is_model_id("openai/whisper-1") && !is_model_id("openrouter/auto") && !is_model_id("whisper") && !is_model_id("../x"));
    }

    #[test]
    fn each_service_is_asked_in_its_own_words() {
        let options = Options::parse(
            json!({ "speechLanguage": "vi", "speechTranslateToEnglish": false, "speechCustomWords": [{ "term": "a b c d e f", "aliases": [] }, { "term": "<b>", "aliases": [] }], "speechHints": ["Zerux"],
                "speechRemoveFillerWords": true, "speechSilenceFiltering": false })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let of = |provider: &str, language: &str| fields(provider, language, &options).iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("&");
        assert_eq!(of("openai", "vi"), "model=gpt-transcribe&languages[]=vi&keywords[]=Zerux&keywords[]=a b c d e f");
        assert_eq!(of("xai", "vi"), "model=grok-voice-transcribe-2.0&language=vi&keyterm=Zerux&keyterm=a b c d e f&keyterm=<b>&format=true&filler_words=false&vad_threshold=0");
        assert_eq!(of("elevenlabs", "auto"), "model_id=scribe_v3&keyterms=Zerux&keyterms=<b>&tag_audio_events=false");
    }
}
