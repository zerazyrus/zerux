use std::io::{self, Stdin, Stdout, Write};

use crate::gguf::Gguf;
use crate::speak::Speaker;
use crate::tiny::Tiny;
use crate::voice::{Task, Voice};
use crate::wire::{self, Align, Engine, Load, Options, Reply, Request, Timed};

/// The worker's side of the conversation: each request taken from it is answered once.
pub struct Wire {
    from: Stdin,
    to: Stdout,
}

impl Wire {
    pub fn next(&mut self) -> (Request, Vec<f32>) {
        match wire::read_request(&mut self.from) {
            Ok(Some(request)) => request,
            _ => leave(),
        }
    }

    pub fn answer(&mut self, reply: &Reply) {
        if wire::write_reply(&mut self.to, reply).is_err() {
            leave();
        }
    }

    /// Whether the other side wants to hear more.
    fn sound(&mut self, pcm: &[i16], rate: u32, line: usize) -> bool {
        if pcm.is_empty() {
            return true;
        }
        let samples: Vec<u8> = pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        self.answer(&Reply::Sound { rate, line, bytes: samples.len() });
        if self.to.write_all(&samples).and_then(|()| self.to.flush()).is_err() {
            leave();
        }
        matches!(self.next().0, Request::Feed)
    }
}

/// Ends the process without unwinding native code, which can crash on its way out.
fn leave() -> ! {
    #[cfg(unix)]
    // SAFETY: ends the process at once.
    unsafe {
        libc::_exit(0)
    }
    #[cfg(not(unix))]
    std::process::exit(0)
}

pub trait Recognizer {
    fn loaded(&self) -> wire::Loaded;
    /// Answers `Begin`, then every request up to the one that ends the recording. An error answers
    /// the request it happened in and ends the recording too.
    fn listen(&mut self, options: &Options, wire: &mut Wire) -> Result<(), String>;
    fn transcribe(&mut self, options: &Options, pcm: &[f32]) -> Result<String, String>;
}

fn load(request: &Load) -> Result<Box<dyn Recognizer>, String> {
    Ok(match request.engine {
        Engine::Gguf => Box::new(Gguf::load(request)?),
        Engine::TinyAsr => Box::new(Tiny::load(request)?),
    })
}

fn align(aligner: &Voice, what: &Align, pcm: &[f32]) -> Result<Reply, String> {
    let seconds = |sample: i64| sample as f64 / what.rate as f64;
    let words = aligner.align(pcm, what.rate, &what.text, &what.language, &what.options)?;
    Ok(Reply::Aligned { words: words.into_iter().map(|timed| Timed { word: timed.word, start: seconds(timed.start), end: seconds(timed.end) }).collect() })
}

fn ready(voice: &Voice) -> Reply {
    Reply::Ready { backend: voice.backend.to_owned(), languages: voice.languages() }
}

/// Serves one parent until it goes away.
pub fn run(discover: bool) -> ! {
    if discover {
        let _ = wire::write_reply(&mut io::stdout(), &crate::gguf::devices());
        leave();
    }
    let mut wire = Wire { from: io::stdin(), to: io::stdout() };
    let mut recognizer: Option<Box<dyn Recognizer>> = None;
    let mut speaker: Option<Speaker> = None;
    let mut aligner: Option<Voice> = None;
    loop {
        let (request, pcm) = wire.next();
        let outcome = match (&request, &mut recognizer) {
            (Request::Load(what), _) => load(what).map(|loaded| Reply::Loaded(recognizer.insert(loaded).loaded())),
            (Request::Reset, _) => Ok(Reply::Done),
            (Request::LoadSpeaker(what), _) => Speaker::load(what).map(|loaded| ready(speaker.insert(loaded).voice())),
            (Request::LoadAligner(what), _) => Voice::load(what, Task::Align, &what.backend).map(|loaded| ready(aligner.insert(loaded))),
            (Request::Speak(what), _) => match &mut speaker {
                Some(speaker) => speaker.speak(what, &mut |pcm, rate, line| wire.sound(&pcm, rate, line)).map(|()| Reply::Done),
                None => Err("No voice is loaded.".into()),
            },
            (Request::Align(what), _) => aligner.as_ref().ok_or("No model is loaded.".to_owned()).and_then(|aligner| align(aligner, what, &pcm)),
            (Request::Begin(options), Some(recognizer)) => match recognizer.listen(options, &mut wire) {
                Ok(()) => continue,
                Err(error) => Err(error),
            },
            (Request::Transcribe(options), Some(recognizer)) => recognizer.transcribe(options, &pcm).map(|text| Reply::Text { text }),
            (Request::Feed | Request::Finish, Some(_)) => Err("No recording was started.".into()),
            (_, None) => Err("No model is loaded.".into()),
        };
        wire.answer(&outcome.unwrap_or_else(|error| Reply::Failed { error }));
    }
}
