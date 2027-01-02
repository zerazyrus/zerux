use std::io::{self, Stdin, Stdout};

use crate::gguf::Gguf;
use crate::tiny::Tiny;
use crate::wire::{self, Engine, Load, Options, Reply, Request};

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

/// Serves one parent until it goes away.
pub fn run(discover: bool) -> ! {
    if discover {
        let _ = wire::write_reply(&mut io::stdout(), &crate::gguf::devices());
        leave();
    }
    let mut wire = Wire { from: io::stdin(), to: io::stdout() };
    let mut recognizer: Option<Box<dyn Recognizer>> = None;
    loop {
        let (request, pcm) = wire.next();
        let outcome = match (&request, &mut recognizer) {
            (Request::Load(what), _) => load(what).map(|loaded| Reply::Loaded(recognizer.insert(loaded).loaded())),
            (Request::Reset, _) => Ok(Reply::Done),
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
