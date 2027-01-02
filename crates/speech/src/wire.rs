//! What the server and its speech worker say to each other over the worker's stdin and stdout.
//!
//! A request is two little-endian `u32` lengths (JSON, audio), the JSON and the audio (32-bit float
//! samples, at 16 kHz to be recognized). Its one reply is a `u32` length and JSON.
//!
//! `Speak` is the exception: each part of its audio is a `Sound` followed by the samples (16-bit,
//! mono), answered by `Feed` to hear more or `Reset` to stop; `Done` or `Failed` ends it.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Gguf,
    TinyAsr,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Load {
    pub path: PathBuf,
    pub engine: Engine,
    /// `auto`, `cpu` or `gpu:<id>` with an id of [`Device`].
    pub acceleration: String,
    pub threads: usize,
    /// Hears speech in the audio. TinyASR cannot run without its own.
    pub vad: Option<PathBuf>,
    /// TinyASR: tells which language is spoken.
    pub language_detector: Option<PathBuf>,
    /// TinyASR: splits long text into paragraphs.
    pub paragraphs: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    /// As the model spells it; none to detect it.
    pub language: Option<String>,
    /// Into English.
    pub translate: bool,
    pub vocabulary: Vec<String>,
    pub filter_silence: bool,
    pub vad: Option<PathBuf>,
}

/// A model that speaks, or that finds words in audio.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoadVoice {
    pub library: PathBuf,
    pub path: PathBuf,
    /// `cpu`, `metal` or `vulkan`; the processor when that one does not work.
    pub backend: String,
    pub threads: usize,
    /// For as long as it is loaded, as the model names them.
    pub options: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Speak {
    pub lines: Vec<String>,
    pub language: Option<String>,
    /// As the model names them, such as `voice_id`.
    pub options: BTreeMap<String, String>,
    /// A recording of the voice to speak in.
    pub clip: Option<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Align {
    pub text: String,
    pub language: String,
    pub rate: u32,
    pub options: BTreeMap<String, String>,
}

/// A word with the seconds it lasts.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Timed {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Request {
    Load(Load),
    /// Starts a live recording, which `Feed` continues and `Finish` or `Reset` ends.
    Begin(Options),
    Feed,
    Finish,
    Reset,
    /// A whole recording at once.
    Transcribe(Options),
    LoadSpeaker(LoadVoice),
    Speak(Speak),
    LoadAligner(LoadVoice),
    /// Finds the words of a text in the audio that speaks it.
    Align(Align),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    pub committed: String,
    pub tentative: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Loaded {
    pub backend: String,
    pub languages: Vec<String>,
    pub supports_streaming: bool,
    pub supports_long_form: bool,
    pub supports_translation: bool,
    pub supports_vocabulary: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "reply", rename_all = "lowercase")]
pub enum Reply {
    Done,
    Loaded(Loaded),
    Heard { preview: Option<Text> },
    Text { text: String },
    Failed { error: String },
    /// The languages are spelled as the model takes them.
    Ready { backend: String, languages: Vec<String> },
    /// `line` is the one of `Speak` it speaks, `bytes` the length of the samples that follow.
    Sound { rate: u32, line: usize, bytes: usize },
    Aligned { words: Vec<Timed> },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

pub fn encode_request(request: &Request, pcm: &[f32]) -> Vec<u8> {
    let json = serde_json::to_vec(request).expect("a request is plain data");
    let mut frame = Vec::with_capacity(8 + json.len() + pcm.len() * 4);
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(&((pcm.len() * 4) as u32).to_le_bytes());
    frame.extend_from_slice(&json);
    frame.extend(pcm.iter().flat_map(|sample| sample.to_le_bytes()));
    frame
}

/// The next request with its audio; none once the other side is gone.
pub fn read_request(from: &mut impl Read) -> io::Result<Option<(Request, Vec<f32>)>> {
    let mut lengths = [0; 8];
    if let Err(error) = from.read_exact(&mut lengths) {
        return if error.kind() == io::ErrorKind::UnexpectedEof { Ok(None) } else { Err(error) };
    }
    let length = |at: usize| u32::from_le_bytes(lengths[at..at + 4].try_into().expect("four bytes")) as usize;
    let mut json = vec![0; length(0)];
    from.read_exact(&mut json)?;
    let mut audio = vec![0; length(4)];
    from.read_exact(&mut audio)?;
    let pcm = audio.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().expect("four bytes"))).collect();
    Ok(Some((serde_json::from_slice(&json)?, pcm)))
}

pub fn write_reply(to: &mut impl Write, reply: &impl Serialize) -> io::Result<()> {
    let json = serde_json::to_vec(reply)?;
    to.write_all(&(json.len() as u32).to_le_bytes())?;
    to.write_all(&json)?;
    to.flush()
}
