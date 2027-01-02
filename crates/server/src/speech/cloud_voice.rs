//! Reading aloud by xAI, OpenRouter or ElevenLabs, with the user's own key.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{StreamExt, stream};
use reqwest::header::CONTENT_TYPE;
use reqwest::{RequestBuilder, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout};
use tokio_util::task::AbortOnDropHandle;

use super::cloud;
use super::mp3::{Clock, Encoder};
use super::readings::{Part, Parts, Reading, Reason, UNAVAILABLE};
use super::spoken::{Audio, Characters, Text, Word};
use crate::State;
use crate::providers::download;

pub const PROVIDERS: [&str; 3] = ["xai", "openrouter", "elevenlabs"];

/// UTF-16 units that are sent at once: each service and model has a limit, some near 2,000.
const PIECE: usize = 1_000;
const LARGEST_PIECE: usize = 32 << 20;
/// For a service to start to answer: some do once they have spoken all of it.
const ANSWER: Duration = Duration::from_secs(120);
/// Without a byte.
const STALLED: Duration = Duration::from_secs(30);
const CATALOG: Duration = Duration::from_secs(10);
const KEPT: Duration = Duration::from_secs(600);

const XAI_RATE: u32 = 24_000;
const ROUTED_MODEL: &str = "qwen/qwen-audio-3.0-tts-flash";
const ELEVENLABS_MODEL: &str = "eleven_multilingual_v2";
/// George, whom every account has.
const ELEVENLABS_VOICE: &str = "JBFqnCBsd6RMkjVDRZzb";

fn refusal(error: cloud::Error) -> Reason {
    match error {
        cloud::Error::Refused(reason) => reason,
        cloud::Error::InvalidAudio => UNAVAILABLE,
    }
}

fn client() -> Result<reqwest::Client, Reason> {
    // A redirect could carry the key and the text to another site.
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(|_| UNAVAILABLE)
}

fn with_key(provider: &str, request: RequestBuilder, key: String) -> RequestBuilder {
    if provider == "elevenlabs" { request.header("xi-api-key", key) } else { request.bearer_auth(key) }
}

/// Sends a request with the key that is saved now.
async fn send(state: &State, provider: &str, request: RequestBuilder) -> Result<Response, Reason> {
    let source = cloud::credential(state, provider).ok_or("missing-key")?;
    let key = cloud::key(state, provider, &source).await.map_err(refusal)?;
    with_key(provider, request, key).send().await.map_err(|error| {
        eprintln!("[speech] {provider} could not be reached: {}", error.without_url());
        UNAVAILABLE
    })
}

async fn accepted(provider: &str, response: Response) -> Result<Response, Reason> {
    let status = response.status().as_u16();
    if response.status().is_success() {
        return Ok(response);
    }
    // xAI says so of a wrong key where nothing else is asked.
    let lists = response.url().path().ends_with("/tts/voices");
    let body = timeout(Duration::from_secs(2), response.text()).await.ok().and_then(Result::ok).unwrap_or_default();
    eprintln!("[speech] {provider} answered HTTP {status}: {}", body.chars().take(500).collect::<String>());
    Err(match status {
        401 | 403 => "rejected-key",
        400 if lists => "rejected-key",
        429 => "rate-limit",
        _ => UNAVAILABLE,
    })
}

async fn list(state: &State, provider: &str, url: &str) -> Result<Value, Reason> {
    let response = send(state, provider, client()?.get(download::address(state, url))).await?;
    accepted(provider, response).await?.json().await.map_err(|_| UNAVAILABLE)
}

/// OpenRouter's models that speak, as the app lists them, and when they were read.
pub type Routed = tokio::sync::Mutex<Option<(Instant, Arc<Vec<Value>>)>>;

async fn routed(state: &State) -> Result<Arc<Vec<Value>>, Reason> {
    let mut known = state.cloud_speech.voices.lock().await;
    if let Some((_, models)) = known.as_ref().filter(|(at, _)| at.elapsed() < KEPT) {
        return Ok(Arc::clone(models));
    }
    let request = client()?.get(download::address(state, "https://openrouter.ai/api/v1/models?output_modalities=speech"));
    let read = async { request.send().await?.error_for_status()?.json::<Value>().await };
    let list = timeout(CATALOG, read).await.map_err(|_| UNAVAILABLE)?.map_err(|_| UNAVAILABLE)?;
    let model = |entry: &Value| {
        let id = entry["id"].as_str()?;
        let voices = entry["supported_voices"].as_array().cloned().unwrap_or_default();
        Some(json!({ "id": id, "name": entry["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(id), "voices": voices }))
    };
    let models = Arc::new(list["data"].as_array().ok_or(UNAVAILABLE)?.iter().filter_map(model).collect::<Vec<_>>());
    *known = Some((Instant::now(), Arc::clone(&models)));
    Ok(models)
}

async fn models(state: &State, provider: &str) -> Result<Vec<Value>, Reason> {
    match provider {
        "xai" => {
            let list = list(state, provider, "https://api.x.ai/v1/tts/voices").await?;
            let voices: Vec<_> = list["voices"].as_array().ok_or(UNAVAILABLE)?.iter().filter_map(|voice| voice["voice_id"].as_str()).collect();
            Ok(vec![json!({ "id": "grok-tts", "name": "Grok TTS", "voices": voices })])
        }
        "openrouter" => Ok(routed(state).await?.to_vec()),
        _ => {
            let (models, voices) = tokio::try_join!(list(state, provider, "https://api.elevenlabs.io/v1/models"), list(state, provider, "https://api.elevenlabs.io/v2/voices?page_size=100"))?;
            let voices: Vec<_> = voices["voices"].as_array().ok_or(UNAVAILABLE)?.iter().filter_map(|voice| Some((voice["voice_id"].as_str()?, voice["name"].as_str()?))).collect();
            let ids: Vec<_> = voices.iter().map(|(id, _)| id).collect();
            let names: serde_json::Map<_, _> = voices.iter().map(|(id, name)| ((*id).to_owned(), json!(name))).collect();
            let model = |entry: &Value| {
                let id = entry["model_id"].as_str().filter(|_| entry["can_do_text_to_speech"] != false)?;
                Some(json!({ "id": id, "name": entry["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(id), "voices": ids, "voiceNames": names }))
            };
            Ok(models.as_array().ok_or(UNAVAILABLE)?.iter().filter_map(model).collect())
        }
    }
}

/// What the app says about a list it cannot show.
fn message(provider: &str, reason: Reason) -> String {
    let name = match provider {
        "xai" => "Grok TTS",
        "openrouter" => "OpenRouter",
        _ => "ElevenLabs",
    };
    match reason {
        "missing-key" => format!("Add your {name} API key in Settings → Voice."),
        "unreadable-key" => format!("Unlock the API key vault on the selected environment. No text was sent to {name}."),
        "key-changed" => format!("The {name} API key changed. Start reading again."),
        "rejected-key" => format!("{name} rejected the API key. Check its permissions and billing."),
        "rate-limit" => format!("{name} reached a usage limit. Try again later."),
        _ => format!("{name} could not generate speech. Try again later."),
    }
}

pub async fn catalog(state: &State, provider: &str) -> Value {
    let found = timeout(CATALOG, models(state, provider)).await.unwrap_or(Err(UNAVAILABLE));
    let first = |models: &[Value]| {
        let routed = models.iter().find(|model| model["id"] == ROUTED_MODEL).or(models.first());
        routed.map_or(json!(""), |model| model["id"].clone())
    };
    let default = match provider {
        "xai" => json!("grok-tts"),
        "elevenlabs" => json!(ELEVENLABS_MODEL),
        _ => first(found.as_deref().unwrap_or_default()),
    };
    let mut catalog = json!({
        "defaultModel": default,
        "apiKeyProvider": provider,
        "supportsModelSelection": true,
        "supportsVoiceSelection": true,
        // ElevenLabs' newest model has no speed, and few of OpenRouter's do: the app plays them faster.
        "speedAppliedByProvider": provider == "xai",
    });
    if tells_words(provider) {
        catalog["wordTimings"] = json!("provider");
    }
    match found {
        Ok(models) => catalog["models"] = models.into(),
        Err(reason) => {
            catalog["models"] = json!([]);
            catalog["error"] = json!(message(provider, reason));
        }
    }
    catalog
}

/// Whether the service says when each word is heard.
pub fn tells_words(provider: &str) -> bool {
    provider == "elevenlabs"
}

/// How the sound of an answer comes.
enum Form {
    /// Little-endian samples of 16 bits.
    Samples { rate: u32, channels: usize },
    /// Ready to play.
    Mp3,
    /// A line of JSON for each part of an MP3, with the time of its characters.
    Lines,
}

/// The sample rate and channels a content type names; none if it is of no samples.
fn samples(content_type: &str) -> Option<Form> {
    let mut parts = content_type.split(';').map(str::trim);
    let kind = parts.next()?.to_ascii_lowercase();
    if kind != "audio/pcm" && kind != "audio/l16" {
        return None;
    }
    let (mut rate, mut channels) = (24_000, 1);
    for (name, value) in parts.filter_map(|part| part.split_once('=')) {
        let value = value.trim().parse().unwrap_or(0);
        match name.trim().to_ascii_lowercase().as_str() {
            "rate" => rate = value,
            "channels" => channels = value as usize,
            _ => {}
        }
    }
    Some(Form::Samples { rate, channels })
}

async fn begin(state: Arc<State>, provider: &'static str, reading: Reading, text: String) -> Result<(Response, Form), Reason> {
    let or = |given: &str, default: &str| if given.is_empty() { default.to_owned() } else { given.to_owned() };
    let post = |url: &str, body: Value| Ok::<_, Reason>(client()?.post(download::address(&state, url)).json(&body));
    let request = match provider {
        "xai" => {
            let format = json!({ "codec": "pcm", "sample_rate": XAI_RATE });
            post("https://api.x.ai/v1/tts", json!({ "text": text, "voice_id": or(&reading.voice, "eve"), "language": reading.language, "speed": reading.speed, "output_format": format }))?
        }
        "openrouter" => {
            if reading.model.is_empty() {
                return Err("model-unavailable");
            }
            let mut body = json!({ "input": text, "model": reading.model, "response_format": "pcm" });
            if !reading.voice.is_empty() {
                body["voice"] = json!(reading.voice);
            } else if let Some(voice) = routed(&state).await?.iter().find(|model| model["id"] == *reading.model).and_then(|model| model["voices"].get(0)) {
                body["voice"] = voice.clone();
            }
            post("https://openrouter.ai/api/v1/audio/speech", body)?
        }
        _ => {
            let mut url = reqwest::Url::parse("https://api.elevenlabs.io/v1/text-to-speech").map_err(|_| UNAVAILABLE)?;
            url.path_segments_mut().map_err(|()| UNAVAILABLE)?.extend([or(&reading.voice, ELEVENLABS_VOICE).as_str(), "stream", "with-timestamps"]);
            url.set_query(Some("output_format=mp3_44100_64"));
            post(url.as_str(), json!({ "text": text, "model_id": or(&reading.model, ELEVENLABS_MODEL) }))?
        }
    };
    let response = accepted(provider, send(&state, provider, request).await?).await?;
    let form = match provider {
        "xai" => Form::Samples { rate: XAI_RATE, channels: 1 },
        "openrouter" => response.headers().get(CONTENT_TYPE).and_then(|kind| samples(kind.to_str().ok()?)).unwrap_or(Form::Mp3),
        _ => Form::Lines,
    };
    Ok((response, form))
}

#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    audio_base64: Option<String>,
    /// Of the text as it was sent; another field has it as it was rewritten.
    #[serde(default)]
    alignment: Option<Alignment>,
}

#[derive(Deserialize)]
struct Alignment {
    characters: Vec<String>,
    character_start_times_seconds: Vec<f64>,
    character_end_times_seconds: Vec<f64>,
}

/// The body of an answer, within its limits.
struct Body {
    response: Response,
    size: usize,
}

impl Body {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, Reason> {
        let Some(chunk) = timeout(STALLED, self.response.chunk()).await.map_err(|_| UNAVAILABLE)?.map_err(|_| UNAVAILABLE)? else { return Ok(None) };
        self.size += chunk.len();
        if self.size > LARGEST_PIECE { Err(UNAVAILABLE) } else { Ok(Some(chunk.into())) }
    }
}

/// Where the pieces that were heard leave off.
struct Mouth<'a> {
    parts: &'a Parts,
    span: Range<usize>,
    /// Seconds before this piece.
    starts: f64,
    mp3: Vec<u8>,
    clock: Clock,
}

impl Mouth<'_> {
    fn play(&mut self, bytes: Vec<u8>) {
        self.mp3.extend(&bytes);
        self.clock.advance(&self.mp3);
        let _ = self.parts.send(Part::Mp3(bytes));
    }

    fn time(&self, words: impl IntoIterator<Item = Word>) {
        let place = |word: Word| Word { start: word.start + self.span.start, end: word.end + self.span.start, start_seconds: word.start_seconds + self.starts, end_seconds: word.end_seconds + self.starts };
        let words: Vec<_> = words.into_iter().map(place).collect();
        if !words.is_empty() {
            let _ = self.parts.send(Part::Words(words));
        }
    }
}

async fn encode(mut body: Body, rate: u32, channels: usize, mouth: &mut Mouth<'_>) -> Result<(), Reason> {
    let mut encoder = Encoder::new(rate).filter(|_| matches!(channels, 1 | 2)).ok_or(UNAVAILABLE)?;
    let mut seconds = 0.0;
    let mut waiting = Vec::new();
    while let Some(chunk) = body.next().await? {
        waiting.extend(chunk);
        // A part can end within a sample.
        let rest = waiting.split_off(waiting.len() - waiting.len() % (channels * 2));
        let whole = std::mem::replace(&mut waiting, rest);
        let mono = |frame: &[u8]| (frame.chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as i32).sum::<i32>() / channels as i32) as i16;
        let pcm: Vec<i16> = whole.chunks_exact(channels * 2).map(mono).collect();
        if pcm.is_empty() {
            continue;
        }
        let encoded = encoder.push(&pcm).map_err(|_| UNAVAILABLE)?;
        let lasts = pcm.len() as f64 / rate as f64;
        let _ = mouth.parts.send(Part::Speech(Audio { pcm, rate, starts: mouth.starts + seconds, span: mouth.span.clone() }));
        seconds += lasts;
        mouth.play(encoded);
    }
    mouth.play(encoder.finish());
    Ok(())
}

async fn read_lines(mut body: Body, said: &str, mouth: &mut Mouth<'_>) -> Result<(), Reason> {
    let mut words = Characters::new(said);
    let mut waiting = Vec::new();
    loop {
        let chunk = body.next().await?;
        let ended = chunk.is_none();
        waiting.extend(chunk.unwrap_or_else(|| b"\n".to_vec()));
        let Some(end) = waiting.iter().rposition(|byte| *byte == b'\n') else { continue };
        let rest = waiting.split_off(end + 1);
        for line in std::mem::replace(&mut waiting, rest).split(|byte| *byte == b'\n').filter(|line| !line.trim_ascii().is_empty()) {
            let line: Line = serde_json::from_slice(line).map_err(|_| UNAVAILABLE)?;
            if let Some(times) = line.alignment {
                mouth.time(words.push(&times.characters, &times.character_start_times_seconds, &times.character_end_times_seconds));
            }
            if let Some(audio) = line.audio_base64.filter(|audio| !audio.is_empty()) {
                mouth.play(STANDARD.decode(audio).map_err(|_| UNAVAILABLE)?);
            }
        }
        if ended {
            mouth.time(words.finish());
            return Ok(());
        }
    }
}

/// Speaks a text piece by piece. The next one is asked for while one plays, as some services send
/// nothing before all of it is spoken.
pub async fn speak(state: &Arc<State>, provider: &'static str, reading: &Reading, text: &Text, parts: &Parts) -> Result<(), Reason> {
    let all = async {
        let begun = stream::iter(text.pieces(PIECE)).map(|span| {
            let begin = begin(Arc::clone(state), provider, reading.clone(), text.get(&span).to_owned());
            let task = AbortOnDropHandle::new(tokio::spawn(timeout(ANSWER, begin)));
            async move { Ok::<_, Reason>((span, task.await.map_err(|_| UNAVAILABLE)?.map_err(|_| UNAVAILABLE)??)) }
        });
        let mut begun = std::pin::pin!(begun.buffered(2));
        let mut starts = 0.0;
        while let Some(piece) = begun.next().await {
            let (span, (response, form)) = piece?;
            let said = text.get(&span);
            let mut mouth = Mouth { parts, span, starts, mp3: Vec::new(), clock: Clock::default() };
            let mut body = Body { response, size: 0 };
            match form {
                Form::Samples { rate, channels } => encode(body, rate, channels, &mut mouth).await?,
                Form::Lines => read_lines(body, said, &mut mouth).await?,
                Form::Mp3 => {
                    while let Some(chunk) = body.next().await? {
                        mouth.play(chunk);
                    }
                }
            }
            starts += mouth.clock.seconds;
        }
        Ok(())
    };
    tokio::select! {
        outcome = all => outcome,
        () = parts.closed() => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_of_an_answer_is_told_by_its_type() {
        let read = |kind: &str| samples(kind).map(|form| if let Form::Samples { rate, channels } = form { (rate, channels) } else { (0, 0) });
        assert_eq!(read("audio/pcm"), Some((24_000, 1)));
        assert_eq!(read("audio/L16; rate=44100 ;channels = 2"), Some((44_100, 2)));
        assert_eq!(read("audio/pcm;rate=fast"), Some((0, 1)));
        assert_eq!(read("audio/mpeg"), None);
    }
}
