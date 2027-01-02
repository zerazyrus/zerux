//! TinyASR: very small models that run well on any CPU. Each knows a few related languages and has
//! to be told which one it hears.

use std::io::Read;
use std::path::Path;

use tinyasr::{Event, Files, Models, Session, Transcription, Word, lid};

use crate::audio::RATE;
use crate::wire::{Load, Loaded, Options, Reply, Request, Text};
use crate::worker::{Recognizer, Wire};

/// More threads than this gain nothing on models this small.
const THREADS: usize = 4;

pub struct Tiny {
    models: Models,
    detector: Option<lid::Model>,
}

fn unpacked(path: &Path) -> Result<Vec<u8>, String> {
    let read = || {
        let mut bytes = Vec::new();
        flate2::read::GzDecoder::new(std::io::BufReader::new(std::fs::File::open(path)?)).read_to_end(&mut bytes)?;
        std::io::Result::Ok(bytes)
    };
    read().map_err(|error| format!("{}: {error}", path.display()))
}

fn append(text: &mut String, words: &[Word]) {
    for word in words {
        let spaced = !word.join && !word.text.starts_with('\n') && !text.is_empty() && !text.ends_with('\n');
        if spaced {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
}

fn base(code: &str) -> &str {
    code.split(['-', '_']).next().unwrap_or(code)
}

/// The languages a recording may be in, among the codes of a model: those of `language`, or all. Ways
/// to write or speak one language sound alike to the detector, except Kurdish ones, so only the first
/// of them is listed.
fn candidates<'a>(codes: &[&'a str], language: Option<&str>) -> Vec<&'a str> {
    let mut listed: Vec<&str> = Vec::new();
    for code in codes {
        let wanted = language.is_none_or(|language| language == *code || language.eq_ignore_ascii_case(base(code)));
        if wanted && (base(code) == "ku" || !listed.iter().any(|other| base(other) == base(code))) {
            listed.push(code);
        }
    }
    listed
}

/// Seconds of speech after which the language is judged again, and how sure a change must be.
const CHECKS: [(usize, f32); 5] = [(1, 0.85), (2, 0.85), (5, 0.75), (10, 0.6), (20, 0.6)];
/// Less sure than this, the first language is as good a guess.
const GUESS: f32 = 0.4;

/// A live recording in a language that is known or still being found out.
struct Live<'m> {
    models: &'m Models,
    detector: Option<&'m lid::Model>,
    candidates: Vec<&'m str>,
    vocabulary: Vec<String>,
    session: Option<Session<'m>>,
    /// The recording from its start, while the language may still change.
    audio: Vec<f32>,
    checked_at: usize,
    checks: usize,
    committed: String,
    tentative: String,
}

impl<'m> Live<'m> {
    fn start(&mut self, language: &str) -> Result<(), String> {
        let mut session = Session::new(self.models, language, tinyasr::Options::default())?;
        session.set_context_phrases(&self.vocabulary.iter().map(String::as_str).collect::<Vec<_>>(), 0.0);
        self.session = Some(session);
        self.committed.clear();
        self.tentative.clear();
        Ok(())
    }

    fn apply(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Commit(words) => {
                    append(&mut self.committed, &words);
                    self.tentative.clear();
                }
                Event::Replace(words) => {
                    self.committed.clear();
                    append(&mut self.committed, &words);
                }
                Event::Partial { open, tail } => {
                    let mut whole = self.committed.clone();
                    append(&mut whole, &open);
                    append(&mut whole, &tail);
                    self.tentative = whole.split_off(self.committed.len());
                }
                Event::Eou { .. } => {}
            }
        }
    }

    fn push(&mut self, pcm: &[f32]) {
        if let Some(session) = &mut self.session {
            let events = session.push(pcm);
            self.apply(events);
        }
    }

    /// Judges the language once enough new speech was heard; true if recognition starts over in it.
    fn judge(&mut self) -> Result<bool, String> {
        let (Some(detector), Some((seconds, sure))) = (self.detector, CHECKS.get(self.checks).copied()) else { return Ok(false) };
        if self.audio.len() < self.checked_at + RATE || self.audio.len() < seconds * RATE {
            return Ok(false);
        }
        self.checked_at = self.audio.len();
        if detector.speech(&self.audio).map_or(self.audio.len(), |speech| speech.len()) < seconds * RATE {
            return Ok(false);
        }
        self.checks += 1;
        let Some((language, probability)) = detector.detect(&self.audio, &self.candidates) else { return Ok(false) };
        // After two checks any text is better than none; a later check can still change it.
        let sure = if self.session.is_none() && self.checks >= 2 { 0.0 } else { sure };
        if probability < sure || self.session.as_ref().is_some_and(|session| session.lang() == language) {
            return Ok(false);
        }
        self.start(&language)?;
        Ok(true)
    }

    fn hear(&mut self, pcm: &[f32]) -> Result<Option<Text>, String> {
        let before = (self.committed.clone(), self.tentative.clone());
        if self.detector.is_some() {
            self.audio.extend_from_slice(pcm);
            if self.judge()? {
                let audio = std::mem::take(&mut self.audio);
                self.push(&audio);
                self.audio = audio;
            } else {
                self.push(pcm);
            }
            if self.checks == CHECKS.len() && self.session.is_some() {
                self.detector = None;
                self.audio = Vec::new();
            }
        } else {
            self.push(pcm);
        }
        let changed = before.0 != self.committed || before.1 != self.tentative;
        Ok(changed.then(|| Text { committed: self.committed.clone(), tentative: self.tentative.clone() }))
    }

    fn finish(&mut self) -> Result<String, String> {
        // Too short or unclear for a check to settle it.
        if self.session.is_none() {
            let language = guess(self.detector, &self.audio, &self.candidates).to_owned();
            self.start(&language)?;
            let audio = std::mem::take(&mut self.audio);
            self.push(&audio);
        }
        let events = self.session.as_mut().expect("just started").finish();
        self.apply(events);
        // Everything is final now.
        Ok(format!("{}{}", self.committed, self.tentative).trim().to_owned())
    }
}

/// The language a recording is most likely in.
fn guess<'a>(detector: Option<&lid::Model>, audio: &[f32], candidates: &[&'a str]) -> &'a str {
    if candidates.len() > 1
        && let Some((language, probability)) = detector.and_then(|detector| detector.detect(audio, candidates))
        && probability >= GUESS
        && let Some(listed) = candidates.iter().find(|code| **code == language)
    {
        return listed;
    }
    candidates[0]
}

impl Tiny {
    pub fn load(request: &Load) -> Result<Self, String> {
        let vad = unpacked(request.vad.as_deref().ok_or("TinyASR needs its voice detector.")?)?;
        let mut models = Models::load(Files { asr: &unpacked(&request.path)?, vad: &vad })?;
        let threads = request.threads.min(THREADS);
        models.set_threads(threads);
        if let Some(path) = &request.paragraphs {
            models.set_para(Some(&unpacked(path)?))?;
        }
        let detector = match &request.language_detector {
            Some(path) if candidates(&models.langs(), None).len() > 1 => {
                let mut detector = lid::Model::from_bytes(&unpacked(path)?)?;
                detector.set_vad(&vad)?;
                detector.set_threads(threads);
                Some(detector)
            }
            _ => None,
        };
        Ok(Tiny { models, detector })
    }

    fn candidates(&self, options: &Options) -> Result<Vec<&str>, String> {
        let listed = candidates(&self.models.langs(), options.language.as_deref());
        if listed.is_empty() { Err("The model does not know this language.".into()) } else { Ok(listed) }
    }
}

impl Recognizer for Tiny {
    fn loaded(&self) -> Loaded {
        let mut languages: Vec<String> = Vec::new();
        for code in self.models.langs() {
            if !languages.iter().any(|known| known == base(code)) {
                languages.push(base(code).to_owned());
            }
        }
        Loaded { backend: "cpu".into(), languages, supports_streaming: true, supports_long_form: true, supports_translation: false, supports_vocabulary: true }
    }

    fn listen(&mut self, options: &Options, wire: &mut Wire) -> Result<(), String> {
        let candidates = self.candidates(options)?;
        let mut live = Live {
            models: &self.models,
            detector: self.detector.as_ref().filter(|_| candidates.len() > 1),
            candidates,
            vocabulary: options.vocabulary.clone(),
            session: None,
            audio: Vec::new(),
            checked_at: 0,
            checks: 0,
            committed: String::new(),
            tentative: String::new(),
        };
        if live.detector.is_none() {
            let language = live.candidates[0];
            live.start(language)?;
        }
        wire.answer(&Reply::Done);
        loop {
            match wire.next() {
                (Request::Feed, pcm) => {
                    let preview = live.hear(&pcm)?;
                    wire.answer(&Reply::Heard { preview });
                }
                (Request::Finish, _) => {
                    let text = live.finish()?;
                    wire.answer(&Reply::Text { text });
                    return Ok(());
                }
                (Request::Reset, _) => {
                    wire.answer(&Reply::Done);
                    return Ok(());
                }
                _ => return Err("A recording is running.".into()),
            }
        }
    }

    fn transcribe(&mut self, options: &Options, pcm: &[f32]) -> Result<String, String> {
        let language = guess(self.detector.as_ref(), pcm, &self.candidates(options)?);
        let mut transcription = Transcription::new(&self.models, language, tinyasr::DEFAULT_BEAM)?;
        transcription.set_context_phrases(&options.vocabulary.iter().map(String::as_str).collect::<Vec<_>>(), 0.0);
        transcription.push(pcm);
        transcription.finish();
        let mut text = String::new();
        for words in transcription {
            append(&mut text, &words);
        }
        Ok(text.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::candidates;

    #[test]
    fn one_way_to_write_a_language_stands_for_all() {
        let codes = ["bg", "sr", "sr-Latn", "hr"];
        assert_eq!(candidates(&codes, None), ["bg", "sr", "hr"]);
        assert_eq!(candidates(&codes, Some("sr")), ["sr"]);
        assert_eq!(candidates(&codes, Some("sr-Latn")), ["sr-Latn"]);
        assert!(candidates(&codes, Some("vi")).is_empty());
        assert_eq!(candidates(&["ku-Kurmanji", "ku-Sorani"], Some("ku")), ["ku-Kurmanji", "ku-Sorani"]);
    }
}
