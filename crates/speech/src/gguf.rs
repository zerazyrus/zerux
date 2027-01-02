//! Models in the GGUF format, on the CPU or a GPU.

use std::path::Path;

use transcribe_cpp::{
    Backend, DeviceType, Error, ExtSlot, Feature, Model, ModelOptions, ParakeetBufferedStreamOptions, RunOptions, Session, SessionOptions, Stream, StreamExtension, StreamOptions, Task,
    TimestampKind, VadSession, VadSessionOptions,
};

use crate::audio::{Audio, FRAME, RATE, Shape};
use crate::wire::{Device, Load, Loaded, Options, Reply, Request, Text};
use crate::worker::{Recognizer, Wire};

/// The kind of `ParakeetBuffered` among stream extensions (`TRANSCRIBE_EXT_KIND_PARAKEET_BUFFERED_STREAM`).
const PARAKEET_BUFFERED: u32 = 0x5342_4B50;

fn gpus() -> impl Iterator<Item = (String, transcribe_cpp::Device)> {
    let id = |device: &transcribe_cpp::Device| serde_json::json!([device.kind, device.device_id.as_ref().unwrap_or(&device.name)]).to_string();
    transcribe_cpp::devices().into_iter().filter(|device| matches!(device.device_type, DeviceType::Gpu | DeviceType::Igpu)).map(move |device| (id(&device), device))
}

pub fn devices() -> Vec<Device> {
    gpus().map(|(id, device)| Device { id, name: if device.description.is_empty() { device.name } else { device.description } }).collect()
}

fn text(error: Error) -> String {
    error.to_string()
}

pub struct Gguf {
    model: Model,
    threads: SessionOptions,
    streaming: bool,
    long_form: bool,
    max_audio_ms: i64,
    loaded: Loaded,
    /// A shorter wait for final words, which only a GPU of its own is fast enough for.
    low_latency: bool,
    vad: Option<VadSession>,
}

fn load_vad(path: &Path) -> Result<VadSession, String> {
    let model = Model::load_with(path, &ModelOptions { backend: Backend::Cpu, ..ModelOptions::default() }).map_err(text)?;
    let info = model.vad_info().map_err(text)?;
    if info.sample_rate as usize != RATE || info.frame_samples as usize != FRAME {
        return Err("The voice detector takes other frames.".into());
    }
    model.vad_session_with(&VadSessionOptions { n_threads: 1 }).map_err(text)
}

/// The audio of one recording and what the detector says of it.
struct Recording<'a> {
    audio: Audio,
    vad: Option<&'a mut VadSession>,
}

impl Recording<'_> {
    /// Scores what was added. False when the detector failed: the recording then starts over, heard
    /// whole, so the recognizer must too.
    fn add(&mut self, pcm: &[f32], last: bool, plain: impl Fn() -> Audio) -> bool {
        self.audio.append(pcm);
        let heard = match &mut self.vad {
            Some(vad) => detect(vad, &mut self.audio, pcm, last),
            None => {
                let frames = if last { self.audio.samples().div_ceil(FRAME) } else { self.audio.samples() / FRAME };
                let new = frames - self.audio.scored();
                self.audio.score(std::iter::repeat_n(1.0, new));
                return true;
            }
        };
        if heard {
            return true;
        }
        eprintln!("The voice detector failed; the recording is used whole.");
        self.vad = None;
        let whole = std::mem::replace(&mut self.audio, plain()).into_pcm();
        self.add(&whole, last, plain);
        false
    }
}

fn detect(vad: &mut VadSession, audio: &mut Audio, pcm: &[f32], last: bool) -> bool {
    let mut score = |result: transcribe_cpp::Result<transcribe_cpp::VadResult>| {
        let Ok(result) = result else { return false };
        let sane = result.first_frame == audio.scored() as i64 && result.probs.iter().all(|probability| (0.0..=1.0).contains(probability));
        if sane {
            audio.score(result.probs);
        }
        sane
    };
    (pcm.is_empty() || score(vad.stream_feed(pcm)))
        && (!last || score(vad.stream_flush()))
        && audio.scored() == if last { audio.samples().div_ceil(FRAME) } else { audio.samples() / FRAME }
}

/// The recognizer's side of a recording.
trait Ear {
    /// The text so far, if it changed.
    fn hear(&mut self, pcm: &[f32]) -> Result<Option<Text>, String>;
    fn finish(&mut self) -> Result<String, String>;
}

struct StreamEar<'a> {
    stream: Stream<'a>,
    heard: bool,
}

impl Ear for StreamEar<'_> {
    fn hear(&mut self, pcm: &[f32]) -> Result<Option<Text>, String> {
        self.heard = true;
        let update = self.stream.feed(pcm).map_err(text)?;
        Ok((update.committed_changed || update.tentative_changed).then(|| {
            let text = self.stream.text();
            Text { committed: text.committed, tentative: text.tentative }
        }))
    }

    fn finish(&mut self) -> Result<String, String> {
        if !self.heard {
            return Ok(String::new());
        }
        self.stream.finalize().map_err(text)?;
        Ok(self.stream.text().full)
    }
}

/// Recognizes each piece of a recording by itself, for models that cannot stream.
struct PieceEar<'a> {
    model: &'a Model,
    threads: &'a SessionOptions,
    options: RunOptions,
    session: Option<Session>,
    texts: Vec<String>,
}

impl PieceEar<'_> {
    fn joined(&self) -> String {
        self.texts.join(" ").trim().to_owned()
    }

    fn recognize(&mut self, pcm: &[f32]) -> Result<(), String> {
        let session = match &mut self.session {
            Some(session) => session,
            none => none.insert(self.model.session_with(self.threads).map_err(text)?),
        };
        match session.run(pcm, &self.options) {
            Ok(transcript) => self.texts.push(transcript.text),
            Err(error) => {
                // A session that failed once is not trusted with the next piece.
                self.session = None;
                if !matches!(error, Error::OutputTruncated { .. } | Error::InputTooLong(..)) || pcm.len() <= 4000 {
                    return Err(text(error));
                }
                let (first, second) = pcm.split_at(pcm.len() / 2);
                self.recognize(first)?;
                self.recognize(second)?;
            }
        }
        Ok(())
    }
}

impl Ear for PieceEar<'_> {
    fn hear(&mut self, pcm: &[f32]) -> Result<Option<Text>, String> {
        self.recognize(pcm)?;
        Ok(Some(Text { committed: self.joined(), tentative: String::new() }))
    }

    fn finish(&mut self) -> Result<String, String> {
        Ok(self.joined())
    }
}

fn hear_all(ear: &mut dyn Ear, audio: &mut Audio, last: bool) -> Result<Option<Text>, String> {
    let mut preview = None;
    for pcm in audio.take(last) {
        preview = ear.hear(&pcm)?.or(preview);
    }
    Ok(preview)
}

/// Where a live recording stands when [`follow`] returns.
enum Turn {
    Over,
    /// The recognizer must hear the recording from the start, then answer a `Feed` or a `Finish`.
    Again { last: bool },
}

/// Answers requests until the recording ends or has to start over.
fn follow(ear: &mut dyn Ear, recording: &mut Recording, plain: impl Fn() -> Audio, mut unanswered: Option<bool>, wire: &mut Wire) -> Result<Turn, String> {
    loop {
        let last = match unanswered.take() {
            Some(last) => last,
            None => {
                let (last, pcm) = match wire.next() {
                    (Request::Feed, pcm) => (false, pcm),
                    (Request::Finish, _) => (true, Vec::new()),
                    (Request::Reset, _) => {
                        wire.answer(&Reply::Done);
                        return Ok(Turn::Over);
                    }
                    _ => return Err("A recording is running.".into()),
                };
                if !recording.add(&pcm, last, &plain) {
                    return Ok(Turn::Again { last });
                }
                last
            }
        };
        let preview = hear_all(ear, &mut recording.audio, last)?;
        if last {
            wire.answer(&Reply::Text { text: ear.finish()? });
            return Ok(Turn::Over);
        }
        wire.answer(&Reply::Heard { preview });
    }
}

impl Gguf {
    pub fn load(request: &Load) -> Result<Self, String> {
        let options = match request.acceleration.strip_prefix("gpu:") {
            Some(wanted) => {
                let (_, device) = gpus().find(|(id, _)| id == wanted).ok_or("The selected speech GPU is unavailable.")?;
                ModelOptions { device: Some(device), ..ModelOptions::default() }
            }
            None => ModelOptions { backend: if request.acceleration == "cpu" { Backend::Cpu } else { Backend::Auto }, ..ModelOptions::default() },
        };
        let model = Model::load_with(&request.path, &options).map_err(text)?;
        let capabilities = model.capabilities().map_err(text)?;
        let dedicated = model.device().is_ok_and(|device| device.device_type == DeviceType::Gpu);
        Ok(Gguf {
            threads: SessionOptions { n_threads: request.threads as i32, ..SessionOptions::default() },
            streaming: capabilities.supports_streaming,
            long_form: model.supports(Feature::LongForm),
            max_audio_ms: capabilities.max_audio_ms,
            loaded: Loaded {
                backend: model.backend(),
                languages: capabilities.languages,
                supports_streaming: capabilities.supports_streaming,
                supports_long_form: model.supports(Feature::LongForm),
                supports_translation: capabilities.supports_translate,
                supports_vocabulary: model.supports(Feature::Vocabulary),
            },
            low_latency: dedicated && capabilities.supports_streaming && model.accepts_ext(ExtSlot::Stream, PARAKEET_BUFFERED),
            // Loaded now, the first recording does not wait for it.
            vad: request.vad.as_deref().and_then(|path| load_vad(path).ok()),
            model,
        })
    }

    fn run_options(options: &Options) -> RunOptions {
        RunOptions {
            task: if options.translate { Task::Translate } else { Task::Transcribe },
            timestamps: TimestampKind::None,
            language: options.language.clone(),
            target_language: options.translate.then(|| "en".into()),
            vocabulary: options.vocabulary.clone(),
            ..RunOptions::default()
        }
    }

    fn shape(&self, filter_silence: bool, streaming: bool) -> Shape {
        Shape { filter_silence, streaming, long_form: self.long_form, max_audio_ms: self.max_audio_ms }
    }

    /// Takes the detector for a recording that needs it: to leave out silence, or to find pauses to cut at.
    fn take_vad(&mut self, options: &Options, streaming: bool) -> Option<VadSession> {
        let path = options.vad.as_deref().filter(|_| options.filter_silence || (!streaming && !self.long_form))?;
        let vad = self.vad.take().map_or_else(|| load_vad(path), Ok);
        vad.inspect_err(|error| eprintln!("No voice detector: {error}")).ok().map(|mut vad| {
            vad.stream_reset();
            vad
        })
    }

    fn pieces(&self, options: &Options) -> PieceEar<'_> {
        PieceEar { model: &self.model, threads: &self.threads, options: Self::run_options(options), session: None, texts: Vec::new() }
    }

    fn follow_all(&self, options: &Options, recording: &mut Recording, wire: &mut Wire) -> Result<(), String> {
        let plain = || Audio::new(self.shape(false, self.streaming));
        let mut answered = false;
        let mut unanswered = None;
        loop {
            let mut begun = |wire: &mut Wire| {
                if !std::mem::replace(&mut answered, true) {
                    wire.answer(&Reply::Done);
                }
            };
            let turn = if self.streaming {
                let family = self.low_latency.then(|| StreamExtension::ParakeetBuffered(ParakeetBufferedStreamOptions { chunk_ms: Some(560), right_ms: Some(560), ..Default::default() }));
                let mut session = self.model.session_with(&self.threads).map_err(text)?;
                let stream = session.stream(&Self::run_options(options), &StreamOptions { family, ..StreamOptions::default() }).map_err(text)?;
                begun(wire);
                follow(&mut StreamEar { stream, heard: false }, recording, plain, unanswered, wire)?
            } else {
                begun(wire);
                follow(&mut self.pieces(options), recording, plain, unanswered, wire)?
            };
            match turn {
                Turn::Over => return Ok(()),
                Turn::Again { last } => unanswered = Some(last),
            }
        }
    }
}

impl Recognizer for Gguf {
    fn loaded(&self) -> Loaded {
        self.loaded.clone()
    }

    fn listen(&mut self, options: &Options, wire: &mut Wire) -> Result<(), String> {
        let mut vad = self.take_vad(options, self.streaming);
        let audio = Audio::new(self.shape(options.filter_silence && vad.is_some(), self.streaming));
        let mut recording = Recording { audio, vad: vad.as_mut() };
        let outcome = self.follow_all(options, &mut recording, wire);
        let works = recording.vad.is_some();
        self.vad = vad.filter(|_| works);
        outcome
    }

    fn transcribe(&mut self, options: &Options, pcm: &[f32]) -> Result<String, String> {
        let mut vad = self.take_vad(options, false);
        let audio = Audio::new(self.shape(options.filter_silence && vad.is_some(), false));
        let mut recording = Recording { audio, vad: vad.as_mut() };
        recording.add(pcm, true, || Audio::new(self.shape(false, false)));
        let mut ear = self.pieces(options);
        let outcome = hear_all(&mut ear, &mut recording.audio, true).and_then(|_| ear.finish());
        drop(ear);
        let works = recording.vad.is_some();
        self.vad = vad.filter(|_| works);
        outcome
    }
}
