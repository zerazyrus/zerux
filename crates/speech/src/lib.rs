//! Speech recognition and synthesis in a process of its own: a model holds hundreds of megabytes and native code
//! that can crash or never return, so Zerux runs it in a child it can stop at any time.
//!
//! The child is the same program started with [`WORKER_ARGUMENT`]; see [`wire`] for what they say.

mod audio;
mod gguf;
mod speak;
mod tiny;
mod voice;
pub mod wire;
mod worker;

pub use worker::run;

/// The hidden first argument that makes a program a speech worker.
pub const WORKER_ARGUMENT: &str = "__speech-worker";

/// Runs the worker if the program was started as one; never returns then.
pub fn run_if_asked() {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_some_and(|first| first == WORKER_ARGUMENT) {
        run(arguments.next().is_some_and(|mode| mode == "discover"));
    }
}
