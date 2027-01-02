//! The server's side of a speech worker: a process that holds one model and answers one request at
//! a time. Stopping it is the one way to end native work that hangs, so a request given up on stops
//! it too.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio_util::sync::CancellationToken;
use zerux_speech::wire::{self, Device, Reply, Request, Speak};

/// As much of what a worker complained about as an error shows.
const COMPLAINT: usize = 2_000;
const LARGEST_REPLY: usize = 64 << 20;

pub struct Worker {
    pipes: tokio::sync::Mutex<(ChildStdin, ChildStdout)>,
    stop: CancellationToken,
    stopped: CancellationToken,
    complaint: Arc<Mutex<String>>,
}

fn command(program: Option<&Path>, mode: &str) -> io::Result<Command> {
    // Not `process::command`: the worker is this program and needs the libraries it came with.
    let mut command = match program {
        Some(program) => Command::new(program),
        None => Command::new(std::env::current_exe()?),
    };
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command.args([zerux_speech::WORKER_ARGUMENT, mode]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    Ok(command)
}

async fn read_reply<T: DeserializeOwned>(from: &mut ChildStdout) -> io::Result<T> {
    let length = from.read_u32_le().await? as usize;
    if length > LARGEST_REPLY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut json = vec![0; length];
    from.read_exact(&mut json).await?;
    Ok(serde_json::from_slice(&json)?)
}

/// The graphics processors a model can run on.
pub async fn devices(program: Option<&Path>) -> Result<Vec<Device>, String> {
    let read = async {
        let mut child = command(program, "discover")?.stderr(Stdio::null()).spawn()?;
        read_reply(child.stdout.as_mut().ok_or(io::ErrorKind::BrokenPipe)?).await
    };
    let read: io::Result<_> = tokio::time::timeout(Duration::from_secs(10), read).await.map_err(|_| "Looking for graphics processors took too long.")?;
    read.map_err(|error| error.to_string())
}

/// Stops the worker unless its answer came: it would be taken for the next one's.
struct Unanswered<'a>(Option<&'a Worker>);

impl Drop for Unanswered<'_> {
    fn drop(&mut self) {
        if let Some(worker) = self.0 {
            worker.stop.cancel();
        }
    }
}

impl Worker {
    pub fn start(program: Option<&Path>, environment: &[(&str, &OsStr)]) -> io::Result<Worker> {
        let mut child = command(program, "model")?.envs(environment.iter().copied()).spawn()?;
        let missing = || io::Error::from(io::ErrorKind::BrokenPipe);
        let pipes = (child.stdin.take().ok_or_else(missing)?, child.stdout.take().ok_or_else(missing)?);
        let mut errors = child.stderr.take().ok_or_else(missing)?;
        let worker = Worker { pipes: pipes.into(), stop: CancellationToken::new(), stopped: CancellationToken::new(), complaint: Arc::default() };
        let complaint = Arc::clone(&worker.complaint);
        tokio::spawn(async move {
            let mut chunk = [0; 4096];
            while let Ok(read @ 1..) = errors.read(&mut chunk).await {
                let mut text = complaint.lock().unwrap_or_else(|p| p.into_inner());
                text.push_str(&String::from_utf8_lossy(&chunk[..read]));
                if let Some((cut, _)) = text.char_indices().rev().nth(COMPLAINT) {
                    text.drain(..cut);
                }
            }
        });
        let (stop, stopped) = (worker.stop.clone(), worker.stopped.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {
                    let _ = child.kill().await;
                }
                _ = child.wait() => {}
            }
            stopped.cancel();
        });
        Ok(worker)
    }

    pub async fn ask(&self, request: &Request, pcm: &[f32]) -> Result<Reply, String> {
        self.converse(request, pcm, |_, _, _| false).await
    }

    /// Hands over the samples of each part that is spoken, with their rate and the line they speak,
    /// until `heard` wants no more.
    pub async fn speak(&self, what: Speak, heard: impl FnMut(Vec<i16>, u32, usize) -> bool) -> Result<(), String> {
        self.converse(&Request::Speak(what), &[], heard).await.map(drop)
    }

    async fn converse(&self, request: &Request, pcm: &[f32], mut heard: impl FnMut(Vec<i16>, u32, usize) -> bool) -> Result<Reply, String> {
        let mut pipes = self.pipes.lock().await;
        if !self.is_alive() {
            return Err("The speech process was stopped.".into());
        }
        let mut guard = Unanswered(Some(self));
        let mut frame = wire::encode_request(request, pcm);
        let (stdin, stdout) = &mut *pipes;
        let exchange = async {
            loop {
                stdin.write_all(&frame).await?;
                stdin.flush().await?;
                let (rate, line, bytes) = match read_reply(stdout).await? {
                    Reply::Sound { rate, line, bytes } if bytes <= LARGEST_REPLY => (rate, line, bytes),
                    reply => return io::Result::Ok(reply),
                };
                let mut samples = vec![0; bytes];
                stdout.read_exact(&mut samples).await?;
                let samples = samples.chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]])).collect();
                frame = wire::encode_request(if heard(samples, rate, line) { &Request::Feed } else { &Request::Reset }, &[]);
            }
        };
        match exchange.await {
            Ok(Reply::Failed { error }) => {
                guard.0 = None;
                Err(error)
            }
            Ok(reply) => {
                guard.0 = None;
                Ok(reply)
            }
            Err(error) => {
                drop(guard);
                self.stopped.cancelled().await;
                let complaint = self.complaint.lock().unwrap_or_else(|p| p.into_inner());
                Err(format!("The speech process ended: {error}. {}", complaint.trim()))
            }
        }
    }

    pub fn is_alive(&self) -> bool {
        !self.stop.is_cancelled() && !self.stopped.is_cancelled()
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }

    /// Stops it and waits until its memory is free again.
    pub async fn end(&self) {
        self.stop();
        self.stopped.cancelled().await;
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}
