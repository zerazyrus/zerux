//! Replies being read: each is one MP3 that is played while it is made, with the time of its words
//! and its loudness beside it.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::{Body, Bytes};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::mp3::{self, Clock};
use super::spoken::{Audio, Level, Text, Word, milliseconds};
use super::{cloud_voice, local_voice};
use crate::State;

/// Why there is no speech, as the app names it.
pub type Reason = &'static str;
pub const UNAVAILABLE: Reason = "unavailable";

/// One nobody opens is given up.
const UNREAD: Duration = Duration::from_secs(30);
/// Players connect again, such as Safari after a look at the first bytes.
const RECONNECT: Duration = Duration::from_secs(5);
/// What is finished stays for players that ask for it once more.
const FINISHED: Duration = Duration::from_secs(120);
/// The timings are answered by then even if nothing is new, so that a lost client is not waited for.
const TIMINGS_WAIT: Duration = Duration::from_secs(10);

const LARGEST_TEXT: usize = 32_000;

/// What to read, and how.
#[derive(Deserialize, Clone, Debug)]
pub struct Reading {
    pub text: String,
    /// Empty for the default, and so is the voice.
    pub model: String,
    pub voice: String,
    pub speed: f64,
    pub language: String,
    /// The UTF-16 offset of the word to start at. What is before it in its sentence is spoken too,
    /// for the voice to have its tone, and cut off.
    #[serde(default)]
    pub from: usize,
}

impl Reading {
    pub fn fits(&self) -> bool {
        let units = |text: &str| text.encode_utf16().count();
        (1..=LARGEST_TEXT).contains(&units(&self.text)) && units(&self.model) <= 160 && units(&self.voice) <= 160 && (0.7..=1.5).contains(&self.speed) && (2..=16).contains(&units(&self.language))
    }
}

/// What a voice gives, in the order it is heard.
pub enum Part {
    Mp3(Vec<u8>),
    /// The samples of MP3 that comes, to find the words in.
    Speech(Audio),
    /// From a voice that tells the time of its words.
    Words(Vec<Word>),
}

/// Nobody takes them any more once the reading is stopped.
pub type Parts = mpsc::UnboundedSender<Part>;

/// What was made before it is known where the word to start at is.
#[derive(Default)]
struct Held {
    audio: Vec<u8>,
    words: Vec<Word>,
    levels: Vec<Level>,
}

#[derive(Default)]
struct Inner {
    audio: Vec<u8>,
    clock: Clock,
    words: Vec<Word>,
    levels: Vec<Level>,
    from: usize,
    held: Option<Held>,
    /// Seconds that were cut off the start.
    cut: f64,
    /// All audio is there.
    done: bool,
    /// All words are.
    timed: bool,
    failure: Option<Reason>,
    readers: usize,
    ever_read: bool,
    /// Counts the times it was left or opened, to tell whether it was idle all along.
    idle: u64,
}

impl Inner {
    fn add_audio(&mut self, bytes: Vec<u8>) {
        match &mut self.held {
            Some(held) => {
                held.audio.extend(bytes);
                self.release(false);
            }
            None => {
                self.audio.extend(bytes);
                self.clock.advance(&self.audio);
            }
        }
    }

    fn add_words(&mut self, words: Vec<Word>) {
        if let Some(held) = &mut self.held {
            held.words.extend(words);
            return self.release(false);
        }
        let shift = |seconds: f64| milliseconds((seconds - self.cut).max(0.0));
        let kept = words.into_iter().filter(|word| word.end > self.from);
        self.words.extend(kept.map(|word| Word { start_seconds: shift(word.start_seconds), end_seconds: shift(word.end_seconds), ..word }));
    }

    fn add_levels(&mut self, levels: Vec<Level>) {
        if let Some(held) = &mut self.held {
            return held.levels.extend(levels);
        }
        let kept = levels.into_iter().filter(|level| level.seconds >= self.cut);
        self.levels.extend(kept.map(|level| Level { seconds: milliseconds(level.seconds - self.cut), ..level }));
    }

    /// Lets go of what is held once the word to start at is found in it. At the `last` chance it
    /// goes from the start if the word is not.
    fn release(&mut self, last: bool) {
        let Some(held) = &self.held else { return };
        let word = held.words.iter().find(|word| word.end > self.from);
        let frame = word.and_then(|word| mp3::frame_at(&held.audio, word.start_seconds)).or(last.then_some((0, 0.0)));
        let (Some((at, seconds)), None) = (frame, self.failure) else { return };
        let mut held = self.held.take().unwrap_or_default();
        self.cut = seconds;
        self.add_audio(held.audio.split_off(at));
        self.add_words(held.words);
        self.add_levels(held.levels);
    }
}

struct Job {
    inner: Mutex<Inner>,
    /// Told of every change of `inner`.
    changed: watch::Sender<()>,
    stop: CancellationToken,
}

impl Job {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut self.inner());
        self.changed.send_replace(());
    }

    /// What `look` finds, now or after a change.
    async fn when<T>(&self, mut look: impl FnMut(&Inner) -> Option<T>) -> T {
        let mut changed = self.changed.subscribe();
        loop {
            if let Some(found) = look(&self.inner()) {
                return found;
            }
            // The sender is part of the job, which is still here.
            let _ = changed.changed().await;
        }
    }
}

#[derive(Default)]
pub struct Readings {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
}

impl Readings {
    fn jobs(&self) -> MutexGuard<'_, HashMap<String, Arc<Job>>> {
        self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn get(&self, token: &str) -> Option<Arc<Job>> {
        self.jobs().get(token).cloned()
    }

    /// Ends a reading whose player was stopped, which its connections may tell only later.
    pub fn stop(&self, token: &str) {
        if let Some(job) = self.jobs().remove(token) {
            job.stop.cancel();
        }
    }
}

/// Ends the reading if nobody opens it for a while.
fn expire(state: &Arc<State>, token: &str, job: &Job) {
    let (idle, wait) = {
        let mut inner = job.inner();
        inner.idle += 1;
        (inner.idle, if inner.done { FINISHED } else if inner.ever_read { RECONNECT } else { UNREAD })
    };
    let (state, token) = (Arc::downgrade(state), token.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        let Some(state) = state.upgrade() else { return };
        if state.readings.get(&token).is_some_and(|job| job.inner().idle == idle) {
            state.readings.stop(&token);
        }
    });
}

/// Starts to read a text aloud. Answers with the token of its audio once there is some, so that
/// what keeps a voice from speaking is told here; stops if nobody waits for that.
pub async fn start(state: &Arc<State>, provider: &'static str, mut reading: Reading) -> Result<String, Reason> {
    let text = Arc::new(Text::new(std::mem::take(&mut reading.text)));
    let from = if reading.from < text.len() { reading.from } else { 0 };
    let inner = Inner { from, held: (from > 0).then(Held::default), ..Inner::default() };
    let job = Arc::new(Job { inner: inner.into(), changed: watch::channel(()).0, stop: CancellationToken::new() });
    let stops = job.stop.clone().drop_guard();
    tokio::spawn(make(Arc::clone(state), provider, reading, text, Arc::clone(&job)));
    job.when(|inner| match inner.failure {
        Some(reason) => Some(Err(reason)),
        None if !inner.audio.is_empty() => Some(Ok(())),
        None => inner.done.then_some(Err(UNAVAILABLE)),
    })
    .await?;
    stops.disarm();
    let token = uuid::Uuid::new_v4().to_string();
    state.readings.jobs().insert(token.clone(), Arc::clone(&job));
    expire(state, &token, &job);
    Ok(token)
}

async fn make(state: Arc<State>, provider: &'static str, reading: Reading, text: Arc<Text>, job: Arc<Job>) {
    let (parts, mut made) = mpsc::unbounded_channel();
    let (speech, spoken) = mpsc::unbounded_channel();
    let timing = tokio::spawn(time(Arc::clone(&state), reading.language.clone(), Arc::clone(&text), spoken, Arc::clone(&job)));
    // On its own, for it ends in its own time when the reading is stopped.
    let source = tokio::spawn(async move {
        match provider {
            "local" => local_voice::speak(&state, &reading, &text, &parts).await,
            _ => cloud_voice::speak(&state, provider, &reading, &text, &parts).await,
        }
    });
    let collect = async {
        while let Some(part) = made.recv().await {
            match part {
                Part::Mp3(bytes) => job.change(|inner| inner.add_audio(bytes)),
                Part::Words(words) => job.change(|inner| inner.add_words(words)),
                Part::Speech(audio) => {
                    job.change(|inner| inner.add_levels(audio.levels()));
                    let _ = speech.send(audio);
                }
            }
        }
        source.await.unwrap_or(Err(UNAVAILABLE))
    };
    let outcome = tokio::select! {
        outcome = collect => outcome,
        () = job.stop.cancelled() => Err(UNAVAILABLE),
    };
    drop((made, speech));
    job.change(|inner| inner.failure = outcome.err());
    // What is held waits for the last words to be found.
    let _ = timing.await;
    job.change(|inner| inner.done = true);
}

/// Finds the words in audio that comes without them, beside its playing. A sentence is looked at
/// once all of it is there.
async fn time(state: Arc<State>, language: String, text: Arc<Text>, mut spoken: mpsc::UnboundedReceiver<Audio>, job: Arc<Job>) {
    let find = async |parts: Vec<Audio>| {
        let Some(mut stretch) = text.to_align(&parts, &language) else { return };
        let pcm = std::mem::take(&mut stretch.pcm);
        let found = if stretch.request.text.is_empty() { None } else { local_voice::align(&state, stretch.request.clone(), pcm).await };
        job.change(|inner| inner.add_words(text.timed(&stretch, &found.unwrap_or_default())));
    };
    let all = async {
        let mut sentence: Vec<Audio> = Vec::new();
        let mut finds = None;
        while let Some(audio) = spoken.recv().await {
            // Looked up at the first audio: some voices tell the words themselves.
            if !*finds.get_or_insert_with(|| local_voice::finds_words(&state)) {
                job.change(|inner| inner.release(true));
                continue;
            }
            if sentence.first().is_some_and(|first| first.span != audio.span) {
                find(std::mem::take(&mut sentence)).await;
            }
            sentence.push(audio);
        }
        if job.inner().failure.is_none() {
            find(sentence).await;
        }
    };
    tokio::select! {
        () = all => {}
        () = job.stop.cancelled() => {}
    }
    job.change(|inner| {
        inner.release(true);
        inner.timed = true;
    });
}

/// A connection that plays a reading.
struct Reader {
    state: Arc<State>,
    token: String,
    job: Arc<Job>,
    changed: watch::Receiver<()>,
    /// Bytes it was given.
    sent: usize,
    broken: bool,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let left = {
            let mut inner = self.job.inner();
            inner.readers -= 1;
            inner.readers == 0
        };
        if left {
            expire(&self.state, &self.token, &self.job);
        }
    }
}

impl Reader {
    async fn next(&mut self) -> Option<io::Result<Bytes>> {
        loop {
            if self.broken {
                return None;
            }
            self.changed.borrow_and_update();
            {
                let inner = self.job.inner();
                if inner.audio.len() > self.sent {
                    let bytes = Bytes::copy_from_slice(&inner.audio[self.sent..]);
                    self.sent = inner.audio.len();
                    return Some(Ok(bytes));
                }
                if inner.done {
                    // Cut short, it must not pass for the whole.
                    self.broken = true;
                    return inner.failure.map(|_| Err(io::Error::other("The reading failed.")));
                }
            }
            let _ = self.changed.changed().await;
        }
    }
}

/// The audio of a reading as it is made, from its start or the frame that plays `at` seconds. None
/// when there is no such reading, or it is not that long yet. One that failed is not played again:
/// players would ask for it forever.
pub fn read(state: &Arc<State>, token: &str, at: Option<f64>) -> Option<Body> {
    let job = state.readings.get(token)?;
    let sent = {
        let mut inner = job.inner();
        if inner.failure.is_some() {
            return None;
        }
        let sent = match at {
            Some(seconds) => mp3::frame_at(&inner.audio, seconds)?.0,
            None => 0,
        };
        inner.readers += 1;
        inner.ever_read = true;
        inner.idle += 1;
        sent
    };
    let reader = Reader { state: Arc::clone(state), token: token.to_owned(), changed: job.changed.subscribe(), job, sent, broken: false };
    Some(Body::from_stream(stream::unfold(reader, async |mut reader| Some((reader.next().await?, reader)))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    pub token: String,
    /// Words that are known already, and levels; without these none are wanted.
    after: usize,
    levels_after: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timings {
    words: Vec<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<Level>>,
    done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<f64>,
}

/// What is new since `known`, once something is.
pub async fn timings(state: &State, known: Known) -> Timings {
    let Some(job) = state.readings.get(&known.token) else { return Timings { words: Vec::new(), levels: None, done: true, duration_seconds: None } };
    let news = |inner: &Inner| (inner.timed || inner.words.len() > known.after || known.levels_after.is_some_and(|after| inner.levels.len() > after)).then_some(());
    let _ = tokio::time::timeout(TIMINGS_WAIT, job.when(news)).await;
    let inner = job.inner();
    Timings {
        words: inner.words.get(known.after..).unwrap_or_default().to_vec(),
        levels: known.levels_after.map(|after| inner.levels.get(after..).unwrap_or_default().to_vec()),
        done: inner.timed,
        duration_seconds: (inner.timed && inner.failure.is_none()).then_some(inner.clock.seconds),
    }
}
