//! Turning speech to text with a model on this computer, a whole recording at once or while it is
//! being spoken. One recording uses the model at a time. The model stays loaded for a while
//! after, in a process of its own ([`super::child`]).

use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use zerux_speech::wire::{self, Device, Engine, Reply, Request, Text};

use super::catalog::{self, MODELS, Model};
use super::child::{self, Worker};
use super::store::{Failure, Progress, Store};
use super::words::{self, Corrector, Word};
use super::{fillers, sound};
use crate::State;
use crate::settings::Object;

#[derive(Clone, Debug)]
pub enum Error {
    InvalidAudio,
    Unsupported,
    Busy,
    NoModel,
    /// Nothing at the path is a model that is not installed yet.
    Unmatched,
    Cancelled,
    Download(Failure),
    Failed(String),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Failed(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Failed(error.to_string())
}

/// How the user wants a recording written down.
#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub speech_language: String,
    pub speech_translate_to_english: bool,
    pub speech_custom_words: Vec<Word>,
    /// Words that are likely to come up, such as the project's name.
    #[serde(default)]
    pub speech_hints: Vec<String>,
    pub speech_remove_filler_words: bool,
    /// The word by which the user takes back what they said. It is kept for the cleanup.
    #[serde(default)]
    pub speech_correction_word: Option<String>,
    #[serde(default = "yes")]
    pub speech_silence_filtering: bool,
}

fn yes() -> bool {
    true
}

impl Options {
    /// The options in `json`, if they are within their limits.
    pub fn parse(json: &[u8]) -> Option<Options> {
        let options: Options = serde_json::from_slice(json).ok()?;
        options.fits().then_some(options)
    }

    pub fn fits(&self) -> bool {
        let length = |text: &str| text.encode_utf16().count();
        let word = |text: &String| (1..=50).contains(&length(text));
        let words = &self.speech_custom_words;
        (2..=16).contains(&length(&self.speech_language))
            && words.len() <= 100
            && words.iter().all(|entry| word(&entry.term) && entry.aliases.len() <= 8 && entry.aliases.iter().all(word))
            && self.speech_hints.len() <= 8
            && self.speech_hints.iter().all(word)
            && self.speech_correction_word.as_deref().is_none_or(|word| length(word) <= 50)
    }
}

/// A model in its worker.
struct Loaded {
    model: &'static Model,
    acceleration: String,
    info: wire::Loaded,
    worker: Worker,
}

struct Transfer {
    model: &'static Model,
    progress: Arc<Progress>,
    cancel: CancellationToken,
    done: watch::Receiver<Option<Result<()>>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Activity {
    Idle,
    Working,
    Recording,
}

struct Inner {
    loaded: Option<Arc<Loaded>>,
    activity: Activity,
    transfer: Option<Transfer>,
    /// The model that failed on the graphics processor "auto" had picked for it.
    runs_on_cpu: Option<&'static str>,
    /// How long an unused model stays; none for ever.
    keep: Option<Duration>,
    /// Cancelled when the model is unloaded, along with any load under way.
    lifetime: CancellationToken,
    /// When fetching the voice detector may be tried again during a recording.
    detector_retry: Option<Instant>,
}

pub struct Speech {
    pub store: Arc<Store>,
    inner: Mutex<Inner>,
    /// Held while a model is being loaded.
    loading: tokio::sync::Mutex<()>,
    /// Held while the files models need beside their own are fetched.
    helpers: tokio::sync::Mutex<()>,
    /// What was found last and when, or that it failed.
    devices: tokio::sync::Mutex<Option<(Instant, Option<Vec<Device>>)>>,
    unload_at: watch::Sender<Option<Instant>>,
}

const MINUTE: Duration = Duration::from_secs(60);
/// A model made ready for a recording that did not come stays this long if it is not to be kept.
const PREPARED: Duration = Duration::from_secs(5 * 60);

fn keep_time(setting: &str) -> Option<Duration> {
    Some(match setting {
        "never" => return None,
        "immediately" => Duration::ZERO,
        "min_2" => 2 * MINUTE,
        "min_5" => 5 * MINUTE,
        "min_10" => 10 * MINUTE,
        "hour_1" => 60 * MINUTE,
        _ => 15 * MINUTE,
    })
}

const SUPPORTED: bool = cfg!(any(target_os = "macos", all(windows, target_arch = "x86_64"), all(target_os = "linux", target_env = "gnu", any(target_arch = "x86_64", target_arch = "aarch64"))));

fn require_supported() -> Result<()> {
    if SUPPORTED { Ok(()) } else { Err(Error::Unsupported) }
}

/// What the settings say about speech.
#[derive(Clone)]
struct Wanted {
    model: &'static Model,
    acceleration: String,
    keep: Option<Duration>,
    keep_name: String,
}

impl Wanted {
    fn read(state: &State) -> Wanted {
        let settings = state.settings.full();
        let text = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or_default();
        let wanted = Wanted { model: catalog::selected(text("speechModelId")), acceleration: text("speechAcceleration").to_owned(), keep: keep_time(text("speechModelUnloadTimeout")), keep_name: text("speechModelUnloadTimeout").to_owned() };
        let speech = &state.speech;
        let changed = {
            let mut inner = speech.inner();
            if inner.runs_on_cpu != Some(&wanted.model.id) || wanted.acceleration != "auto" {
                inner.runs_on_cpu = None;
            }
            std::mem::replace(&mut inner.keep, wanted.keep) != wanted.keep
        };
        if changed {
            speech.schedule_unload(Duration::ZERO);
        }
        wanted
    }
}

fn save(state: &State, key: &str, value: Value) -> Result<()> {
    let patch = Object::from_iter([(key.to_owned(), value)]);
    state.settings.update(&patch, &Value::Null).map(drop).map_err(failed)
}

/// The right to use the model, until dropped.
struct Slot(Arc<State>);

impl Slot {
    fn record(&self) {
        self.0.speech.inner().activity = Activity::Recording;
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.speech.inner().activity = Activity::Idle;
        self.0.speech.schedule_unload(Duration::ZERO);
    }
}

/// Takes the model for one use. `blocked` by a download: any, or only that of a given model.
fn claim(state: &Arc<State>, blocked: impl Fn(&Transfer) -> bool) -> Result<Slot> {
    let mut inner = state.speech.inner();
    if inner.activity != Activity::Idle || inner.transfer.as_ref().is_some_and(blocked) {
        return Err(Error::Busy);
    }
    inner.activity = Activity::Working;
    Ok(Slot(Arc::clone(state)))
}

enum Purpose {
    Installation,
    Recording,
}

impl Speech {
    pub fn new(data_dir: &std::path::Path, mirror: Option<String>) -> Speech {
        let inner = Inner { loaded: None, activity: Activity::Idle, transfer: None, runs_on_cpu: None, keep: keep_time(""), lifetime: CancellationToken::new(), detector_retry: None };
        Speech {
            store: Arc::new(Store::open(data_dir, mirror)),
            inner: Mutex::new(inner),
            loading: tokio::sync::Mutex::default(),
            helpers: tokio::sync::Mutex::default(),
            devices: tokio::sync::Mutex::default(),
            unload_at: watch::Sender::new(None),
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lifetime(&self) -> CancellationToken {
        self.inner().lifetime.clone()
    }

    /// The model goes when it was not used for as long as the user wants it kept, `least` at least.
    fn schedule_unload(&self, least: Duration) {
        let inner = self.inner();
        let at = inner.keep.filter(|_| inner.loaded.is_some()).map(|keep| Instant::now() + keep.max(least));
        self.unload_at.send_replace(at);
    }

    async fn end_model(&self) {
        let loaded = self.inner().loaded.take();
        if let Some(loaded) = loaded {
            loaded.worker.end().await;
        }
    }

    /// Ends the model and any load under way.
    async fn unload(&self) {
        let lifetime = std::mem::take(&mut self.inner().lifetime);
        lifetime.cancel();
        self.end_model().await;
    }

    /// Stops a model that failed without waiting for it.
    fn drop_model(&self, loaded: &Arc<Loaded>) {
        loaded.worker.stop();
        let mut inner = self.inner();
        if inner.loaded.as_ref().is_some_and(|current| Arc::ptr_eq(current, loaded)) {
            inner.loaded = None;
        }
    }

    async fn model_file(&self, model: &'static Model) -> Result<PathBuf> {
        self.store.installed(model.file()).await.ok_or(Error::NoModel)
    }

    /// The voice detector of GGUF models, fetched if it is missing. Without it recordings are
    /// recognized as they are.
    async fn detector(&self, purpose: Purpose) -> Option<PathBuf> {
        let recording = matches!(purpose, Purpose::Recording);
        if recording {
            let (waits, downloads) = {
                let inner = self.inner();
                (inner.detector_retry.is_some_and(|retry| Instant::now() < retry), inner.transfer.is_some())
            };
            if waits {
                return None;
            }
            // A model's download brings it along.
            if downloads {
                return self.store.installed(catalog::SILERO).await;
            }
        }
        let fetch = async {
            let _turn = self.helpers.lock().await;
            self.store.download(catalog::SILERO, &Arc::default()).await.ok()
        };
        let wait = if recording { Duration::from_secs(15) } else { 2 * MINUTE };
        let path = tokio::time::timeout(wait, fetch).await.ok().flatten();
        if path.is_none() {
            eprintln!("[speech] the voice detector could not be fetched; silence is not filtered");
        }
        self.inner().detector_retry = path.is_none().then(|| Instant::now() + 10 * MINUTE);
        path
    }

    /// What a TinyASR model cannot do without, fetched if it is missing.
    async fn companions(&self) -> Result<[PathBuf; 3]> {
        let _turn = self.helpers.lock().await;
        let [vad, languages, paragraphs] = catalog::COMPANIONS;
        let fetch = async |file| self.store.download(file, &Arc::default()).await.map_err(Error::Download);
        Ok([fetch(vad).await?, fetch(languages).await?, fetch(paragraphs).await?])
    }
}

/// Unloads the model when its time has come.
pub async fn serve(state: Arc<State>) {
    sound::look_for_decoder().await;
    let speech = &state.speech;
    let mut next = speech.unload_at.subscribe();
    loop {
        let at = *next.borrow_and_update();
        let due = async {
            match at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = next.changed() => if changed.is_err() { return },
            () = due => {
                let idle = speech.inner().activity == Activity::Idle;
                match speech.loading.try_lock() {
                    Ok(_turn) if idle => {
                        speech.unload_at.send_replace(None);
                        speech.end_model().await;
                    }
                    _ => {
                        speech.unload_at.send_replace(Some(Instant::now() + Duration::from_secs(1)));
                    }
                }
            }
        }
    }
}

async fn start_worker(state: &State, model: &'static Model, path: PathBuf, acceleration: &str) -> Result<Loaded> {
    let speech = &state.speech;
    let (vad, language_detector, paragraphs) = match model.engine {
        Engine::Gguf => (speech.store.installed(catalog::SILERO).await, None, None),
        Engine::TinyAsr => {
            let [vad, languages, paragraphs] = speech.companions().await?;
            (Some(vad), Some(languages), Some(paragraphs))
        }
    };
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    let load = wire::Load { path, engine: model.engine, acceleration: acceleration.to_owned(), threads: cores.min((cores / 2).max(2)), vad, language_detector, paragraphs };
    let start = async |acceleration: &str| {
        let environment = [("TRANSCRIBE_BACKENDS", OsStr::new("cpu"))];
        let worker = Worker::start(state.options.speech_worker.as_deref(), if acceleration == "cpu" { &environment } else { &[] })?;
        match worker.ask(&Request::Load(wire::Load { acceleration: acceleration.to_owned(), ..load.clone() }), &[]).await.map_err(failed)? {
            Reply::Loaded(info) => Ok(Loaded { model, acceleration: acceleration.to_owned(), info, worker }),
            _ => Err(failed("The speech process gave an unknown answer.")),
        }
    };
    match start(acceleration).await {
        // "auto" may pick a graphics processor the model cannot run on.
        Err(Error::Failed(error)) if acceleration == "auto" && model.engine == Engine::Gguf => {
            eprintln!("[speech] {} did not load, trying the CPU: {error}", model.id);
            start("cpu").await.map(|loaded| Loaded { acceleration: "auto".into(), ..loaded })
        }
        started => started,
    }
}

/// The model `wanted`, loaded now or before. A load under way is waited for first: it may be the
/// same one.
async fn load(state: &State, wanted: &Wanted, path: PathBuf, acceleration: &str, lifetime: &CancellationToken, prepares: bool) -> Result<Arc<Loaded>> {
    let speech = &state.speech;
    let on_cpu = acceleration == "auto" && speech.inner().runs_on_cpu == Some(&wanted.model.id);
    let acceleration = if on_cpu { "cpu" } else { acceleration };
    let _turn = speech.loading.lock().await;
    if lifetime.is_cancelled() {
        return Err(failed("The model was unloaded."));
    }
    let schedule = || {
        let unused = prepares && speech.inner().activity == Activity::Idle;
        speech.schedule_unload(if unused { PREPARED } else { Duration::ZERO });
    };
    let current = speech.inner().loaded.clone();
    if let Some(current) = current.filter(|current| current.model.id == wanted.model.id && current.acceleration == acceleration && current.worker.is_alive()) {
        schedule();
        return Ok(current);
    }
    // Making ready must not take the model from a recording that uses it.
    if prepares && speech.inner().activity != Activity::Idle {
        return Err(Error::Busy);
    }
    speech.end_model().await;
    let loaded = tokio::select! {
        () = lifetime.cancelled() => return Err(failed("The model was unloaded.")),
        loaded = start_worker(state, wanted.model, path, acceleration) => Arc::new(loaded?),
    };
    speech.inner().loaded = Some(Arc::clone(&loaded));
    schedule();
    Ok(loaded)
}

/// Loads the selected model ahead of a recording, which may start meanwhile and shares the load.
pub async fn prepare(state: &Arc<State>) -> Result<()> {
    let speech = &state.speech;
    if speech.inner().activity != Activity::Idle {
        return Err(Error::Busy);
    }
    let lifetime = speech.lifetime();
    let wanted = Wanted::read(state);
    require_supported()?;
    if speech.inner().transfer.as_ref().is_some_and(|transfer| transfer.model.id == wanted.model.id) {
        return Ok(());
    }
    let path = speech.model_file(wanted.model).await?;
    // Goes on when the one who asked leaves: a recording may be waiting for it.
    let (shared, cancelled) = (Arc::clone(state), lifetime.clone());
    let load = tokio::spawn(async move {
        let load = load(&shared, &wanted, path, &wanted.acceleration, &cancelled, true);
        tokio::time::timeout(2 * MINUTE, load).await.map_err(|_| failed("Loading the model took too long."))?
    });
    match load.await.map_err(failed)? {
        Err(_) if lifetime.is_cancelled() => Ok(()),
        loaded => loaded.map(drop),
    }
}

pub async fn unload(state: &Arc<State>) -> Result<()> {
    let _slot = claim(state, |_| false)?;
    require_supported()?;
    state.speech.unload().await;
    Ok(())
}

async fn devices(state: &State) -> Vec<Device> {
    if !SUPPORTED {
        return Vec::new();
    }
    let mut known = state.speech.devices.lock().await;
    match &*known {
        Some((_, Some(devices))) => return devices.clone(),
        Some((at, None)) if at.elapsed() < MINUTE => return Vec::new(),
        _ => {}
    }
    let found = child::devices(state.options.speech_worker.as_deref()).await;
    if let Err(error) = &found {
        eprintln!("[speech] no graphics processors could be listed: {error}");
    }
    let found = found.ok();
    *known = Some((Instant::now(), found.clone()));
    found.unwrap_or_default()
}

pub async fn status(state: &State) -> Value {
    if !SUPPORTED {
        return json!({ "supported": false, "reason": format!("voice transcription is not available on {}-{}", std::env::consts::OS, std::env::consts::ARCH) });
    }
    let wanted = Wanted::read(state);
    let (model, speech) = (wanted.model, &state.speech);
    let gpus = devices(state).await;
    let ready = speech.store.is_ready(&model.file());
    let loading = speech.loading.try_lock().is_err();
    let inner = speech.inner();
    let loaded = inner.loaded.as_ref();
    let found_cpu = || loaded.is_some_and(|loaded| loaded.model.id == model.id && model.engine == Engine::Gguf && loaded.info.backend.eq_ignore_ascii_case("cpu"));
    let on_cpu = match wanted.acceleration.as_str() {
        "cpu" => true,
        "auto" => gpus.is_empty() || inner.runs_on_cpu == Some(&model.id) || found_cpu(),
        _ => false,
    };
    json!({
        "supported": true,
        "state": if inner.activity == Activity::Recording { "transcribing" } else if ready { "ready" } else { "missing-model" },
        "modelId": model.id,
        "model": model.name,
        "size": model.size,
        "supportsStreaming": model.supports_streaming,
        "supportsBufferedStreaming": true,
        "supportsModelLinking": true,
        "supportsStreamPcm16": true,
        "supportsConcurrentPreparation": true,
        "supportsTranslation": model.supports_translation,
        "languages": model.languages,
        "supportsLanguageDetection": model.supports_language_detection,
        "acceleration": wanted.acceleration,
        "benchmarkTier": if on_cpu { "cpu" } else { "accelerated" },
        "modelUnloadTimeout": wanted.keep_name,
        "modelLoadState": if loading || inner.activity != Activity::Idle { "busy" } else if loaded.is_some() { "loaded" } else { "unloaded" },
        "gpuDevices": gpus,
    })
}

pub fn models(state: &State, benchmarks: bool) -> Value {
    let wanted = Wanted::read(state);
    let store = &state.speech.store;
    let transfer = state.speech.inner().transfer.as_ref().map(|transfer| (transfer.model.id.as_str(), Arc::clone(&transfer.progress)));
    let describe = |model: &'static Model| {
        let file = model.file();
        let ready = store.is_ready(&file);
        let progress = transfer.as_ref().filter(|(id, _)| *id == model.id).map(|(_, progress)| progress);
        let mut entry = json!({
            "id": model.id,
            "name": model.name,
            "description": model.description,
            "size": model.size,
            "languages": model.languages,
            "accuracy": 0,
            "speed": 0,
            "recommended": model.recommended,
            "supportsStreaming": model.supports_streaming,
            "supportsLanguageDetection": model.supports_language_detection,
            "supportsTranslation": model.supports_translation,
            "active": ready && wanted.model.id == model.id,
            "state": match progress {
                Some(progress) if progress.verifying.load(Ordering::Relaxed) => "verifying",
                Some(_) => "downloading",
                None if ready => "installed",
                None => "downloadable",
            },
        });
        if let Some(progress) = progress {
            entry["downloaded"] = json!(progress.downloaded.load(Ordering::Relaxed));
        }
        if let Some(from) = store.linked_from(&file).filter(|_| ready) {
            entry["linkedFrom"] = json!(from);
        }
        if benchmarks {
            let times = &model.benchmark["secondsPer30s"];
            entry["benchmark"] = json!({ "accuracy": model.benchmark["accuracy"], "secondsPer30s": times["accelerated"], "cpuSecondsPer30s": times["cpu"] });
        }
        entry
    };
    json!({ "models": MODELS.iter().map(describe).collect::<Vec<_>>() })
}

/// Fetches a model, and waits for it: it goes on when the one who asked leaves. True if it was cancelled.
pub async fn download(state: &Arc<State>, id: &str) -> Result<bool> {
    require_supported()?;
    let model = catalog::find(id).ok_or(Error::NoModel)?;
    let mut done = {
        let mut inner = state.speech.inner();
        match &inner.transfer {
            Some(transfer) if transfer.model.id == id => transfer.done.clone(),
            None if inner.activity == Activity::Idle => {
                let (ended, done) = watch::channel(None);
                let transfer = Transfer { model, progress: Arc::default(), cancel: CancellationToken::new(), done: done.clone() };
                tokio::spawn(transfer_model(Arc::clone(state), model, Arc::clone(&transfer.progress), transfer.cancel.clone(), ended));
                inner.transfer = Some(transfer);
                done
            }
            _ => return Err(Error::Busy),
        }
    };
    let outcome = done.wait_for(Option::is_some).await.map_err(failed)?.clone();
    match outcome {
        Some(Err(Error::Cancelled)) => Ok(true),
        Some(Err(error)) => Err(error),
        _ => Ok(false),
    }
}

async fn transfer_model(state: Arc<State>, model: &'static Model, progress: Arc<Progress>, cancel: CancellationToken, ended: watch::Sender<Option<Result<()>>>) {
    let speech = &state.speech;
    let fetch = async {
        let file = async { speech.store.download(model.file(), &progress).await.map_err(Error::Download) };
        match model.engine {
            Engine::TinyAsr => tokio::try_join!(file, speech.companions()).map(drop),
            Engine::Gguf => tokio::join!(file, speech.detector(Purpose::Installation)).0.map(drop),
        }
    };
    let outcome = tokio::select! {
        () = cancel.cancelled() => Err(Error::Cancelled),
        outcome = fetch => outcome,
    };
    speech.inner().transfer = None;
    speech.schedule_unload(Duration::ZERO);
    ended.send_replace(Some(outcome));
}

pub async fn cancel_download(state: &State, id: &str) {
    let transfer = state.speech.inner().transfer.as_ref().filter(|transfer| transfer.model.id == id).map(|transfer| (transfer.cancel.clone(), transfer.done.clone()));
    if let Some((cancel, mut done)) = transfer {
        cancel.cancel();
        let _ = done.wait_for(Option::is_some).await;
    }
}

pub async fn select(state: &Arc<State>, id: &str) -> Result<()> {
    let _slot = claim(state, |transfer| transfer.model.id == id)?;
    let speech = &state.speech;
    let model = catalog::find(id).filter(|model| speech.store.is_ready(&model.file())).ok_or(Error::NoModel)?;
    speech.unload().await;
    save(state, "speechModelId", json!(model.id))
}

pub async fn remove(state: &Arc<State>, id: &str) -> Result<()> {
    let _slot = claim(state, |_| true)?;
    let wanted = Wanted::read(state);
    let model = catalog::find(id).ok_or(Error::NoModel)?;
    let speech = &state.speech;
    let _turn = speech.loading.lock().await;
    let is_loaded = speech.inner().loaded.as_ref().is_some_and(|loaded| loaded.model.id == id);
    if is_loaded {
        speech.end_model().await;
    }
    speech.store.remove(&model.file())?;
    let next = MODELS.iter().filter(|_| wanted.model.id == id).find(|model| speech.store.is_ready(&model.file()));
    next.map_or(Ok(()), |next| save(state, "speechModelId", json!(next.id)))
}

/// Uses the models found at `path` where they are.
pub async fn link(state: &Arc<State>, path: String) -> Result<()> {
    require_supported()?;
    let wanted = Wanted::read(state);
    let store = &state.speech.store;
    let linked = {
        let _slot = claim(state, |_| true)?;
        store.link(MODELS.iter().map(Model::file).collect(), path).await?
    };
    let first = linked.first().ok_or(Error::Unmatched)?;
    if store.is_ready(&wanted.model.file()) {
        return Ok(());
    }
    let model = MODELS.iter().find(|model| model.file().path == *first).ok_or(Error::NoModel)?;
    save(state, "speechModelId", json!(model.id))
}

pub fn set_acceleration(state: &State, acceleration: &str) -> Result<()> {
    save(state, "speechAcceleration", json!(acceleration))
}

pub fn set_unload_timeout(state: &State, timeout: &str) -> Result<()> {
    save(state, "speechModelUnloadTimeout", json!(timeout))
}

/// What a recording is recognized and written down with.
struct Job {
    wanted: Wanted,
    options: Options,
    /// The user's own words, and those with the hints before them.
    terms: Vec<String>,
    vocabulary: Vec<String>,
    language: String,
    path: PathBuf,
    lifetime: CancellationToken,
}

impl Job {
    async fn new(state: &State, wanted: Wanted, options: Options) -> Result<Job> {
        let terms = words::terms(&options.speech_custom_words);
        let vocabulary = words::vocabulary(&options.speech_hints, &terms, |_| true);
        let language = wanted.model.language(&options.speech_language);
        let (path, lifetime) = (state.speech.model_file(wanted.model).await?, state.speech.lifetime());
        Ok(Job { wanted, options, terms, vocabulary, language, path, lifetime })
    }

    async fn load(&self, state: &State, acceleration: &str) -> Result<Arc<Loaded>> {
        load(state, &self.wanted, self.path.clone(), acceleration, &self.lifetime, false).await
    }

    /// "auto" may have picked a graphics processor that fails at work; the CPU then gets one try.
    fn can_retry(&self, loaded: &Loaded) -> bool {
        self.wanted.acceleration == "auto" && self.wanted.model.engine == Engine::Gguf && !loaded.info.backend.eq_ignore_ascii_case("cpu")
    }

    async fn load_on_cpu(&self, state: &State, cause: &Error) -> Result<Arc<Loaded>> {
        eprintln!("[speech] {} failed, trying the CPU: {cause:?}", self.wanted.model.id);
        let loaded = self.load(state, "cpu").await?;
        state.speech.inner().runs_on_cpu = Some(&self.wanted.model.id);
        Ok(loaded)
    }

    /// Where speech is must be known to filter silence, and to cut up a long recording for a model
    /// that takes only short ones.
    async fn detector(&self, state: &State, loaded: &Loaded, live: bool) -> Option<PathBuf> {
        let needed = self.options.speech_silence_filtering || !(live || loaded.info.supports_long_form);
        if needed && self.wanted.model.engine == Engine::Gguf { state.speech.detector(Purpose::Recording).await } else { None }
    }

    fn translates(&self) -> bool {
        self.options.speech_translate_to_english && self.wanted.model.supports_translation && self.language != "en"
    }

    /// Models know words to expect only when they write down what was said, not when they translate.
    fn request(&self, loaded: &Loaded, translate: bool, vad: Option<PathBuf>) -> wire::Options {
        let vocabulary = if loaded.info.supports_vocabulary && !translate { self.vocabulary.clone() } else { Vec::new() };
        wire::Options { language: catalog::native_language(&loaded.info.languages, &self.language), translate, vocabulary, filter_silence: self.options.speech_silence_filtering, vad }
    }

    /// Words the model was told need no looking for where it misheard them.
    fn corrector(&self, request: &wire::Options) -> Corrector {
        Corrector::new(if request.vocabulary.is_empty() { &self.terms } else { &[] }, &self.options.speech_custom_words)
    }

    fn finish(&self, text: &str, translated: bool) -> String {
        if !self.options.speech_remove_filler_words {
            return text.trim().to_owned();
        }
        let language = if translated { Some("en") } else { Some(self.language.as_str()).filter(|language| *language != "auto") };
        fillers::remove(text, language, self.options.speech_correction_word.as_deref())
    }
}

async fn recognize(state: &State, loaded: &Arc<Loaded>, request: &wire::Options, pcm: &[f32]) -> Result<String> {
    let answer = loaded.worker.ask(&Request::Transcribe(request.clone()), pcm).await;
    match answer {
        Ok(Reply::Text { text }) => Ok(text),
        other => {
            state.speech.drop_model(loaded);
            Err(failed(other.err().unwrap_or_else(|| "The speech process gave an unknown answer.".into())))
        }
    }
}

/// Writes down a whole recording.
pub async fn transcribe(state: &Arc<State>, audio: &[u8], encoding: sound::Encoding, options: Options) -> Result<String> {
    let wanted = Wanted::read(state);
    let slot = claim(state, |transfer| transfer.model.id == wanted.model.id)?;
    require_supported()?;
    let job = Job::new(state, wanted, options).await?;
    let pcm = sound::samples(audio, encoding).await.ok_or(Error::InvalidAudio)?;
    slot.record();
    let mut loaded = job.load(state, &job.wanted.acceleration).await?;
    let translate = job.translates();
    let vad = job.detector(state, &loaded, false).await;
    let mut request = job.request(&loaded, translate, vad.clone());
    let text = match recognize(state, &loaded, &request, &pcm).await {
        Err(error) if job.can_retry(&loaded) => {
            loaded = job.load_on_cpu(state, &error).await?;
            request = job.request(&loaded, translate, vad);
            recognize(state, &loaded, &request, &pcm).await?
        }
        outcome => outcome?,
    };
    Ok(job.finish(&job.corrector(&request).correct(&text), translate))
}

/// What is written down so far, and how often that changed.
#[derive(Debug)]
pub struct Update {
    pub revision: u64,
    pub text: Option<Text>,
}

/// A recording that is written down while it is spoken.
pub struct Live {
    state: Arc<State>,
    slot: Option<Slot>,
    job: Job,
    loaded: Arc<Loaded>,
    request: wire::Options,
    corrector: Corrector,
    /// Whether the worker is in the middle of this recording.
    started: bool,
    retried: bool,
    /// The recording so far, while it may have to be heard again.
    received: Vec<Vec<f32>>,
    /// The detector for hearing all of it again at the end.
    final_vad: Option<PathBuf>,
    revision: u64,
    committed: String,
    corrected: String,
}

impl Live {
    pub async fn start(state: &Arc<State>, options: Options) -> Result<Live> {
        require_supported()?;
        let slot = claim(state, |_| false)?;
        slot.record();
        let wanted = Wanted::read(state);
        if state.speech.inner().transfer.as_ref().is_some_and(|transfer| transfer.model.id == wanted.model.id) {
            return Err(Error::Busy);
        }
        let job = Job::new(state, wanted, options).await?;
        let loaded = job.load(state, &job.wanted.acceleration).await?;
        let vad = job.detector(state, &loaded, loaded.info.supports_streaming).await;
        let request = wire::Options { vad, ..wire::Options::default() };
        let mut live = Live { state: Arc::clone(state), slot: Some(slot), corrector: job.corrector(&request), job, loaded, request, started: false, retried: false, received: Vec::new(), final_vad: None, revision: 0, committed: String::new(), corrected: String::new() };
        if live.hears_again() {
            live.final_vad = live.job.detector(state, &live.loaded, false).await;
        }
        if let Err(error) = live.begin().await {
            live.recover(error).await?;
        }
        Ok(live)
    }

    /// A GGUF model that writes as it hears does not use the vocabulary, so the user's own words
    /// are worth hearing the finished recording once more. Hints alone are not.
    fn hears_again(&self) -> bool {
        let info = &self.loaded.info;
        self.job.wanted.model.engine == Engine::Gguf && info.supports_streaming && info.supports_vocabulary && !self.job.terms.is_empty()
    }

    async fn begin(&mut self) -> Result<()> {
        let info = &self.loaded.info;
        let translate = self.job.translates() && !info.supports_streaming && info.supports_translation;
        self.request = self.job.request(&self.loaded, translate, self.request.vad.take());
        self.loaded.worker.ask(&Request::Begin(self.request.clone()), &[]).await.map_err(failed)?;
        self.corrector = self.job.corrector(&self.request);
        self.started = true;
        Ok(())
    }

    async fn hear(&self, pcm: &[f32]) -> Result<Option<Text>> {
        match self.loaded.worker.ask(&Request::Feed, pcm).await.map_err(failed)? {
            Reply::Heard { preview } => Ok(preview),
            _ => Err(failed("The speech process gave an unknown answer.")),
        }
    }

    /// Starts over on the CPU with what was heard so far, or fails with `cause`.
    async fn recover(&mut self, cause: Error) -> Result<Option<Text>> {
        self.started = false;
        if self.retried || !self.job.can_retry(&self.loaded) {
            return Err(cause);
        }
        self.retried = true;
        self.loaded = self.job.load_on_cpu(&self.state, &cause).await?;
        self.begin().await?;
        let heard = std::mem::take(&mut self.received);
        let mut text = None;
        for pcm in &heard {
            text = self.hear(pcm).await?.or(text);
        }
        if self.hears_again() {
            self.received = heard;
        }
        Ok(text)
    }

    /// Takes in the next piece of the recording.
    pub async fn feed(&mut self, pcm: Vec<f32>) -> Result<Update> {
        if !self.started {
            return Err(failed("The recording has ended."));
        }
        let heard = self.hear(&pcm).await;
        if self.hears_again() || !self.retried && self.job.can_retry(&self.loaded) {
            self.received.push(pcm);
        }
        let text = match heard {
            Ok(text) => text,
            Err(error) => self.recover(error).await?,
        };
        let text = text.map(|text| {
            self.revision += 1;
            if text.committed != self.committed {
                self.corrected = self.corrector.correct(&text.committed);
                self.committed = text.committed;
            }
            Text { committed: self.corrected.clone(), tentative: self.corrector.correct(&text.tentative) }
        });
        Ok(Update { revision: self.revision, text })
    }

    async fn last_text(&self) -> Result<String> {
        match self.loaded.worker.ask(&Request::Finish, &[]).await.map_err(failed)? {
            Reply::Text { text } => Ok(text),
            _ => Err(failed("The speech process gave an unknown answer.")),
        }
    }

    /// Ends the recording and gives its text.
    pub async fn finish(mut self) -> Result<String> {
        let mut text = match self.last_text().await {
            Ok(text) => text,
            Err(error) => {
                self.recover(error).await?;
                self.last_text().await?
            }
        };
        self.started = false;
        if !text.is_empty() && self.hears_again() {
            let recording = std::mem::take(&mut self.received).concat();
            let request = wire::Options { vad: self.final_vad.take(), ..self.request.clone() };
            // If this fails the text that is there stands.
            match recognize(&self.state, &self.loaded, &request, &recording).await {
                Ok(again) if !again.is_empty() => text = again,
                _ => {}
            }
        }
        let text = self.job.finish(&self.corrector.correct(&text), self.request.translate);
        self.slot = None;
        Ok(text)
    }
}

impl Drop for Live {
    /// A recording that was given up leaves the model ready for the next one, or is stopped with it.
    fn drop(&mut self) {
        let Some(slot) = self.slot.take() else { return };
        let (loaded, started) = (Arc::clone(&self.loaded), self.started);
        tokio::spawn(async move {
            let reset = tokio::time::timeout(Duration::from_millis(2500), loaded.worker.ask(&Request::Reset, &[]));
            if !started || !matches!(reset.await, Ok(Ok(_))) {
                slot.0.speech.drop_model(&loaded);
                loaded.worker.end().await;
            }
            drop(slot);
        });
    }
}
