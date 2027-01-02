//! Reading aloud with a model on this computer: installing models and what they run on, and
//! speaking. One reading uses the model at a time; the one that finds words in the audio works
//! beside it in a process of its own. Both stay loaded for a while.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zerux_speech::wire::{Align, LoadVoice, Reply, Request, Speak, Timed};

use super::child::Worker;
use super::mp3::Encoder;
use super::readings::{Part, Parts, Reading, Reason, UNAVAILABLE};
use super::service::{Error, Result};
use super::spoken::{self, Audio, Text};
use super::store::{File, Progress, Store};
use super::voices::{self, ALIGNER, Archive, ESPEAK, Espeak, From, MODELS, Model, RUNTIME, UNSUPPORTED, WORD_TIMING};
use crate::State;
use crate::acp::catalog::unpack;

const IDLE: Duration = Duration::from_secs(10 * 60);

struct Transfer {
    model: String,
    /// Of what was missing when it started.
    size: AtomicU64,
    /// Of the files that are done.
    finished: AtomicU64,
    /// Of the file under way.
    progress: Arc<Progress>,
    cancel: CancellationToken,
    done: watch::Receiver<Option<Result<()>>>,
}

#[derive(Default)]
struct Inner {
    transfer: Option<Arc<Transfer>>,
    /// Files are being removed or linked.
    changing: bool,
}

struct Engine {
    model: &'static str,
    worker: Worker,
    languages: Vec<String>,
}

/// Where one model at a time is loaded.
#[derive(Default)]
struct Desk {
    engine: tokio::sync::Mutex<Option<Engine>>,
    uses: AtomicU64,
}

pub struct Voices {
    dir: PathBuf,
    inner: Mutex<Inner>,
    speaker: Desk,
    aligner: Desk,
    /// Held while what the models run on is fetched for a reading.
    renewing: tokio::sync::Mutex<()>,
}

/// Deletes an archive that was not unpacked to its end.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remove_folder(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Voices {
    pub fn new(data_dir: &Path) -> Voices {
        let dir = data_dir.join("speech");
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().ends_with(".unpacking") {
                drop(Staged(entry.path()));
            }
        }
        Voices { dir, inner: Mutex::default(), speaker: Desk::default(), aligner: Desk::default(), renewing: tokio::sync::Mutex::default() }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The name has no version, for eSpeak refuses paths of more than 160 bytes.
    fn folder(&self, archive: &Archive) -> PathBuf {
        self.dir.join(archive.name)
    }

    fn marker(&self, archive: &Archive) -> PathBuf {
        self.folder(archive).join(".complete")
    }

    fn has(&self, archive: &Archive) -> bool {
        std::fs::read_to_string(self.marker(archive)).is_ok_and(|build| build == archive.file.sha256) && self.folder(archive).join(archive.library).is_file()
    }

    async fn install(&self, store: &Arc<Store>, archive: &'static Archive, progress: &Arc<Progress>) -> Result<()> {
        let packed = store.download(archive.file, progress).await.map_err(Error::Download)?;
        progress.verifying.store(true, Ordering::Relaxed);
        let staged = Staged(self.dir.join(format!("{}.{}.unpacking", archive.name, uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&staged.0)?;
        let name = archive.file.name();
        unpack(&packed, &staged.0, name.ends_with(".zip") || name.ends_with(".whl")).await.map_err(Error::Failed)?;
        if !staged.0.join(archive.library).is_file() {
            return Err(Error::Failed(format!("{name} has no {}", archive.library)));
        }
        std::fs::write(staged.0.join(".complete"), archive.file.sha256)?;
        let folder = self.folder(archive);
        remove_folder(&folder)?;
        std::fs::rename(&staged.0, &folder)?;
        Ok(store.remove(&archive.file)?)
    }

    fn missing(&self, espeak: bool) -> Vec<&'static Archive> {
        RUNTIME.iter().chain(ESPEAK.iter().filter(|_| espeak)).filter(|archive| !self.has(archive)).collect()
    }
}

/// What a model needs to be installed.
struct Needs {
    files: Vec<File>,
    espeak: bool,
}

fn needs(model: &str) -> Result<Needs> {
    if model == WORD_TIMING {
        return Ok(Needs { files: vec![ALIGNER], espeak: false });
    }
    let model = MODELS.iter().find(|known| known.id == model).ok_or(Error::NoModel)?;
    Ok(Needs { files: model.files(), espeak: model.espeak.is_some() })
}

/// How a model is installed, as the app shows it. `linked` is the file that tells where a model
/// another app has is.
fn installation(state: &State, model: &str, needs: &Needs, linked: Option<File>) -> Value {
    let (voices, store) = (&state.voices, &state.speech.store);
    let transfer = voices.inner().transfer.clone();
    if let Some(transfer) = transfer.filter(|transfer| transfer.model == model) {
        let size = transfer.size.load(Ordering::Relaxed);
        let downloaded = transfer.finished.load(Ordering::Relaxed) + transfer.progress.downloaded.load(Ordering::Relaxed);
        let verifying = transfer.progress.verifying.load(Ordering::Relaxed);
        return json!({ "state": if verifying { "verifying" } else { "downloading" }, "size": size, "downloaded": downloaded.min(size) });
    }
    let missing: u64 = needs.files.iter().filter(|file| !store.is_ready(file)).map(|file| file.size).sum();
    // What it runs on is renewed when it is next used.
    if missing == 0 && UNSUPPORTED.is_none() {
        let mut entry = json!({ "state": "installed", "size": needs.files.iter().map(|file| file.size).sum::<u64>() });
        if let Some(from) = linked.and_then(|file| store.linked_from(&file)) {
            entry["linkedFrom"] = json!(from);
        }
        return entry;
    }
    json!({ "state": "downloadable", "size": missing + voices.missing(needs.espeak).iter().map(|archive| archive.file.size).sum::<u64>() })
}

/// The installation of the model that finds words; none where no model can run.
pub fn word_timing(state: &State) -> Option<Value> {
    UNSUPPORTED.is_none().then(|| installation(state, WORD_TIMING, &Needs { files: vec![ALIGNER], espeak: false }, None))
}

pub fn catalog(state: &State) -> Value {
    let describe = |model: &'static Model| {
        let all = model.voices();
        let names: serde_json::Map<_, _> = all.iter().filter_map(|voice| Some((voice.id.to_owned(), json!(voice.name?)))).collect();
        let needs = Needs { files: model.files(), espeak: model.espeak.is_some() };
        let mut entry = json!({
            "id": model.id,
            "name": model.name,
            "description": model.description,
            "voices": all.iter().map(|voice| voice.id).collect::<Vec<_>>(),
            "languages": model.languages,
            "install": installation(state, model.id, &needs, Some(model.file())),
        });
        if !names.is_empty() {
            entry["voiceNames"] = names.into();
        }
        if model.recommended {
            entry["recommended"] = json!(true);
        }
        if !model.applies_speed {
            entry["speedAppliedByProvider"] = json!(false);
        }
        entry
    };
    let mut catalog = json!({
        "defaultModel": MODELS[0].id,
        "apiKeyProvider": null,
        "supportsModelSelection": true,
        "supportsVoiceSelection": true,
        "speedAppliedByProvider": true,
        "models": MODELS.iter().map(describe).collect::<Vec<_>>(),
    });
    if let Some(reason) = &*UNSUPPORTED {
        catalog["error"] = json!(reason);
    }
    catalog
}

/// Starts to install a model, or what it runs on alone, or joins in if that is under way.
fn reserve(state: &Arc<State>, model: &str, renews: bool) -> Result<watch::Receiver<Option<Result<()>>>> {
    let needs = needs(model)?;
    if UNSUPPORTED.is_some() {
        return Err(Error::Unsupported);
    }
    let mut inner = state.voices.inner();
    match &inner.transfer {
        _ if inner.changing => return Err(Error::Busy),
        Some(transfer) if transfer.model == model => return Ok(transfer.done.clone()),
        Some(_) => return Err(Error::Busy),
        None => {}
    }
    let (ended, done) = watch::channel(None);
    let size = needs.files.iter().map(|file| file.size).sum::<u64>();
    let transfer = Arc::new(Transfer { model: model.to_owned(), size: size.into(), finished: 0.into(), progress: Arc::default(), cancel: CancellationToken::new(), done: done.clone() });
    inner.transfer = Some(Arc::clone(&transfer));
    drop(inner);
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let outcome = tokio::select! {
            () = transfer.cancel.cancelled() => Err(Error::Cancelled),
            outcome = fetch(&state, &transfer, needs, renews) => outcome,
        };
        state.voices.inner().transfer = None;
        ended.send_replace(Some(outcome));
    });
    Ok(done)
}

async fn fetch(state: &State, transfer: &Transfer, needs: Needs, renews: bool) -> Result<()> {
    let (voices, store, progress) = (&state.voices, &state.speech.store, &transfer.progress);
    let archives = voices.missing(needs.espeak);
    let files = if renews { Vec::new() } else { needs.files };
    let missing: HashSet<_> = files.iter().filter(|file| !store.is_ready(file)).map(File::name).collect();
    let size = archives.iter().map(|archive| archive.file.size).chain(files.iter().filter(|file| missing.contains(file.name())).map(|file| file.size)).sum();
    transfer.size.store(size, Ordering::Relaxed);
    let finish = |size: u64| {
        progress.downloaded.store(0, Ordering::Relaxed);
        progress.verifying.store(false, Ordering::Relaxed);
        transfer.finished.fetch_add(size, Ordering::Relaxed);
    };
    for archive in archives {
        voices.install(store, archive, progress).await?;
        finish(archive.file.size);
    }
    for file in files {
        // Those that are there are checked.
        store.download(file, progress).await.map_err(Error::Download)?;
        finish(if missing.contains(file.name()) { file.size } else { 0 });
    }
    Ok(())
}

async fn end(mut done: watch::Receiver<Option<Result<()>>>) -> Result<()> {
    let outcome = done.wait_for(Option::is_some).await.map_err(|error| Error::Failed(error.to_string()))?;
    outcome.clone().unwrap_or(Ok(()))
}

/// Installs a model and waits for it: it goes on when the one who asked leaves.
pub async fn download(state: &Arc<State>, model: &str) -> Result<()> {
    match end(reserve(state, model, false)?).await {
        Err(Error::Cancelled) => Ok(()),
        outcome => outcome,
    }
}

pub async fn cancel(state: &State, model: &str) {
    let transfer = state.voices.inner().transfer.clone();
    if let Some(transfer) = transfer.filter(|transfer| transfer.model == model) {
        transfer.cancel.cancel();
        let _ = end(transfer.done.clone()).await;
    }
}

/// The right to change files, until dropped.
struct Change(Arc<State>);

impl Drop for Change {
    fn drop(&mut self) {
        self.0.voices.inner().changing = false;
    }
}

fn change(state: &Arc<State>) -> Result<Change> {
    let mut inner = state.voices.inner();
    if inner.changing || inner.transfer.is_some() {
        return Err(Error::Busy);
    }
    inner.changing = true;
    Ok(Change(Arc::clone(state)))
}

async fn unload(engine: &mut Option<Engine>) {
    if let Some(engine) = engine.take() {
        engine.worker.end().await;
    }
}

pub async fn remove(state: &Arc<State>, model: &str) -> Result<()> {
    let needs = needs(model)?;
    let _change = change(state)?;
    let (voices, store) = (&state.voices, &state.speech.store);
    let mut engine = if model == WORD_TIMING { &voices.aligner } else { &voices.speaker }.engine.lock().await;
    if engine.as_ref().is_some_and(|engine| engine.model == model) {
        unload(&mut engine).await;
    }
    let others: Vec<_> = MODELS.iter().filter(|other| other.id != model && store.is_ready(&other.file())).collect();
    // Several models imitate the same recordings.
    let shared: HashSet<_> = others.iter().flat_map(|other| other.files()).map(|file| file.name()).collect();
    for file in needs.files.iter().filter(|file| !shared.contains(file.name())) {
        store.remove(file)?;
    }
    let unused = |archive: &&Archive| match archive.name == ESPEAK.as_ref().map_or("", |espeak| espeak.name) {
        true => others.iter().all(|other| other.espeak.is_none()),
        false => others.is_empty() && !store.is_ready(&ALIGNER),
    };
    for archive in RUNTIME.iter().chain(&ESPEAK).filter(unused) {
        remove_folder(&voices.folder(archive))?;
    }
    Ok(())
}

/// Uses the models found at `path` where they are, and fetches what else the first one needs.
pub async fn link(state: &Arc<State>, path: String) -> Result<()> {
    if UNSUPPORTED.is_some() {
        return Err(Error::Unsupported);
    }
    let store = &state.speech.store;
    let linked = {
        let _change = change(state)?;
        store.link(MODELS.iter().flat_map(Model::files).collect(), path).await?
    };
    let is_linked = |file: &File| linked.contains(&file.path);
    let owner = MODELS.iter().find(|model| is_linked(&model.file())).or_else(|| MODELS.iter().find(|model| model.files().iter().any(is_linked)));
    let model = owner.ok_or(Error::NoModel)?;
    if model.files().iter().all(|file| store.is_ready(file)) && state.voices.missing(model.espeak.is_some()).is_empty() {
        return Ok(());
    }
    download(state, model.id).await
}

/// Fetches what `model` runs on if a new version of Zerux wants another build of it.
async fn renew(state: &Arc<State>, model: &str, espeak: bool) -> Result<()> {
    if state.voices.missing(espeak).is_empty() {
        return Ok(());
    }
    let _turn = state.voices.renewing.lock().await;
    // It may fetch the same.
    let other = state.voices.inner().transfer.clone().filter(|transfer| transfer.model != model);
    if let Some(other) = other {
        let _ = end(other.done.clone()).await;
    }
    if state.voices.missing(espeak).is_empty() { Ok(()) } else { end(reserve(state, model, true)?).await }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from).saturating_sub(1).clamp(1, 8)
}

/// Loads a model at a desk unless it is there, in place of the one that is.
async fn seat<'a>(state: &State, desk: &'a mut Option<Engine>, model: &'static str, load: impl FnOnce(LoadVoice) -> Request, voice: LoadVoice, environment: &[(&str, &OsStr)]) -> std::result::Result<&'a Engine, String> {
    if desk.as_ref().is_none_or(|engine| engine.model != model || !engine.worker.is_alive()) {
        unload(desk).await;
        let worker = Worker::start(state.options.speech_worker.as_deref(), environment).map_err(|error| error.to_string())?;
        let Reply::Ready { backend, languages } = worker.ask(&load(voice), &[]).await? else { return Err("The speech process gave an unknown answer.".into()) };
        eprintln!("[speech] {model} is loaded on {backend}");
        *desk = Some(Engine { model, worker, languages });
    }
    desk.as_ref().ok_or_else(|| "No model is loaded.".to_owned())
}

/// Unloads what is at a desk when it was not used for a while. Called while the desk is held.
fn rest(state: &Arc<State>, desk: fn(&Voices) -> &Desk) {
    let uses = desk(&state.voices).uses.fetch_add(1, Ordering::Relaxed) + 1;
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
        tokio::time::sleep(IDLE).await;
        let Some(state) = state.upgrade() else { return };
        let desk = desk(&state.voices);
        let unused = || desk.uses.load(Ordering::Relaxed) == uses;
        if unused() {
            let mut engine = desk.engine.lock().await;
            if unused() {
                unload(&mut engine).await;
            }
        }
    });
}

async fn seat_speaker<'a>(state: &State, desk: &'a mut Option<Engine>, model: &'static Model, path: PathBuf) -> std::result::Result<&'a Engine, String> {
    let voices = &state.voices;
    let runtime = RUNTIME.as_ref().ok_or("No model can run here.")?;
    let mut options = BTreeMap::new();
    let mut environment = Vec::new();
    let espeak = model.espeak.zip(ESPEAK.as_ref()).map(|(how, archive)| (how, voices.folder(archive).join(archive.library), voices.folder(archive).join(voices::ESPEAK_DATA)));
    if let Some((how, library, data)) = &espeak {
        environment.extend([("AUDIOCPP_ESPEAK_LIBRARY", library.as_os_str()), ("AUDIOCPP_ESPEAK_DATA", data.as_os_str())]);
        if *how == Espeak::Option {
            options.extend([("espeak_library_path", library), ("espeak_data_path", data)].map(|(name, path)| (name.to_owned(), path.to_string_lossy().into_owned())));
        }
    }
    if model.plain_vulkan {
        environment.push(("GGML_VK_DISABLE_MMVQ", OsStr::new("1")));
    }
    let backend = if model.cpu_only { "cpu" } else { voices::BACKEND };
    let voice = LoadVoice { library: voices.folder(runtime).join(runtime.library), path, backend: backend.into(), threads: threads(), options };
    seat(state, desk, model.id, Request::LoadSpeaker, voice, &environment).await
}

/// Loads a model before it is asked to read, so that the first reply is heard sooner.
pub async fn prepare(state: &Arc<State>, model: &str) {
    let Some(model) = voices::find(model).filter(|model| state.voices.missing(model.espeak.is_some()).is_empty()) else { return };
    let Some(path) = state.speech.store.installed(model.file()).await else { return };
    let state = Arc::clone(state);
    // Goes on when the one who asked leaves: a reading may be waiting for it.
    let load = tokio::spawn(async move {
        let mut desk = state.voices.speaker.engine.lock().await;
        if let Err(error) = seat_speaker(&state, &mut desk, model, path).await {
            eprintln!("[speech] {} did not load: {error}", model.id);
        }
        rest(&state, |voices| &voices.speaker);
    });
    let _ = load.await;
}

/// Speaks a text. It ends early when nobody takes the parts any more, but only after the model has
/// stopped, so the next reading finds it ready. Must not be dropped before.
pub async fn speak(state: &Arc<State>, reading: &Reading, text: &Text, parts: &Parts) -> std::result::Result<(), Reason> {
    if UNSUPPORTED.is_some() {
        return Err(UNAVAILABLE);
    }
    let failed = |error: String| {
        eprintln!("[speech] reading aloud failed: {error}");
        UNAVAILABLE
    };
    let model = voices::find(&reading.model).ok_or("model-unavailable")?;
    let all = model.voices();
    let voice = all.iter().find(|voice| voice.id == reading.voice).or(all.first()).ok_or(UNAVAILABLE)?;
    let store = &state.speech.store;
    let voice_file = match voice.file() {
        Some(file) => Some(store.installed(file).await.ok_or("missing-model")?),
        None => None,
    };
    let path = store.installed(model.file()).await.ok_or("missing-model")?;
    renew(state, model.id, model.espeak.is_some()).await.map_err(|error| failed(format!("{error:?}")))?;
    let lines: Vec<(Range<usize>, String)> = text
        .sentences()
        .into_iter()
        .map(|span| {
            let said = text.get(&span);
            let said = if model.id == "supertonic-3" { spoken::for_supertonic(said) } else { said.to_owned() };
            (span, said)
        })
        .filter(|(_, said)| !said.trim().is_empty())
        .collect();
    let mut options = model.options.clone();
    let mut clip = None;
    match (voice.from, voice_file) {
        (From::Clip(_), file) => {
            clip = file;
            options.extend(model.clip_text.map(|option| (option.to_owned(), voices::CLIP_TEXT.to_owned())));
        }
        (From::File(_), Some(file)) => {
            options.insert("voice_embedding_file".into(), file.to_string_lossy().into_owned());
        }
        _ if !model.one_voice => {
            options.insert("voice_id".into(), voice.id.into());
        }
        _ => {}
    }
    if model.applies_speed {
        options.insert("speed".into(), reading.speed.to_string());
    }
    let mut desk = tokio::select! {
        desk = state.voices.speaker.engine.lock() => desk,
        () = parts.closed() => return Ok(()),
    };
    let engine = seat_speaker(state, &mut desk, model, path).await.map_err(failed)?;
    let language = if model.guesses_language { None } else { voices::language(&reading.language, &engine.languages) };
    let what = Speak { lines: lines.iter().map(|(_, said)| said.clone()).collect(), language, options, clip };
    // One encoder for all of it, so that the time in the samples is the time in the MP3.
    let (mut encoder, mut starts, mut refused) = (None, 0.0, None);
    let outcome = engine.worker.speak(what, |pcm, rate, line| {
        let Some(encoder) = encoder.get_or_insert_with(|| Encoder::new(rate)) else {
            refused = Some(format!("{} speaks at {rate} Hz", model.id));
            return false;
        };
        let Some((span, _)) = lines.get(line) else { return false };
        let encoded = match encoder.push(&pcm) {
            Ok(encoded) => encoded,
            Err(error) => {
                refused = Some(error);
                return false;
            }
        };
        let audio = Audio { pcm, rate, starts, span: span.clone() };
        starts += audio.pcm.len() as f64 / rate as f64;
        parts.send(Part::Speech(audio)).is_ok() && parts.send(Part::Mp3(encoded)).is_ok()
    });
    let outcome = outcome.await;
    rest(state, |voices| &voices.speaker);
    drop(desk);
    outcome.and(refused.map_or(Ok(()), Err)).map_err(failed)?;
    if let Some(Some(mut encoder)) = encoder {
        let _ = parts.send(Part::Mp3(encoder.finish()));
    }
    Ok(())
}

pub fn finds_words(state: &State) -> bool {
    UNSUPPORTED.is_none() && state.speech.store.is_ready(&ALIGNER)
}

/// Finds the words of a text in the audio that speaks it; none if that did not work.
pub async fn align(state: &Arc<State>, request: Align, pcm: Vec<f32>) -> Option<Vec<Timed>> {
    let state = Arc::clone(state);
    // Goes on when the reading is stopped: a question given up on would stop the process.
    let found = tokio::spawn(async move {
        let path = state.speech.store.installed(ALIGNER).await.ok_or("The model is not installed.")?;
        renew(&state, WORD_TIMING, false).await.map_err(|error| format!("{error:?}"))?;
        let runtime = RUNTIME.as_ref().ok_or("No model can run here.")?;
        let voice = LoadVoice { library: state.voices.folder(runtime).join(runtime.library), path, backend: voices::BACKEND.into(), threads: threads(), options: BTreeMap::new() };
        let mut desk = state.voices.aligner.engine.lock().await;
        let engine = seat(&state, &mut desk, WORD_TIMING, Request::LoadAligner, voice, &[]).await?;
        let answer = engine.worker.ask(&Request::Align(request), &pcm).await;
        rest(&state, |voices| &voices.aligner);
        match answer? {
            Reply::Aligned { words } => Ok(words),
            _ => Err("The speech process gave an unknown answer.".to_owned()),
        }
    });
    let found = found.await.unwrap_or_else(|error| Err(error.to_string()));
    found.inspect_err(|error| eprintln!("[speech] the words could not be timed: {error}")).ok()
}
