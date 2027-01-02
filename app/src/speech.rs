//! Apple's on-device dictation (SpeechAnalyzer, macOS 26), behind `appleSpeech` of `bridge.js`. Its
//! interface is Swift's only, so a helper beside the app (`apple-speech/`, built by `build.rs`) does
//! the work: one run for each question, which it answers on stdout.

use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use objc2::available;
use serde::{Deserialize, Serialize};
use tauri::ipc::{InvokeBody, Request};
use tempfile::NamedTempFile;
use tokio::process::Command;

const SAMPLE_RATE: u32 = 16_000;
const SAMPLE_BYTES: u32 = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// The first use of a language downloads Apple's model for it.
const PREPARE_TIMEOUT: Duration = Duration::from_secs(600);
/// Transcribing is faster than speaking, so a longer recording gets the time it lasted.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(300);

/// As the UI reads it (`DesktopAppleSpeechResultSchema`).
#[derive(Serialize, Debug, PartialEq)]
#[serde(untagged)]
pub enum Reply {
    Done { ok: bool, value: String },
    Failed { ok: bool, code: &'static str },
}

fn failed(code: &'static str) -> Reply {
    Reply::Failed { ok: false, code }
}

fn helper() -> Option<PathBuf> {
    if !available!(macos = 26.0) {
        return None;
    }
    let helper = std::env::current_exe().ok()?.with_file_name("zerux-apple-speech");
    helper.exists().then_some(helper)
}

pub fn is_offered() -> bool {
    helper().is_some()
}

async fn run(args: &[&str], timeout: Duration) -> Reply {
    #[derive(Deserialize)]
    struct Answer {
        value: String,
    }
    let Some(helper) = helper() else { return failed("unavailable") };
    let output = Command::new(helper).args(args).stdin(Stdio::null()).kill_on_drop(true).output();
    let error = match tokio::time::timeout(timeout, output).await {
        Ok(Ok(output)) => match output.status.code() {
            Some(0) => match serde_json::from_slice::<Answer>(&output.stdout) {
                Ok(Answer { value }) => return Reply::Done { ok: true, value },
                Err(error) => error.to_string(),
            },
            Some(2) => return failed("unsupported-locale"),
            Some(3) => return failed("unavailable"),
            _ => format!("{}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()),
        },
        Ok(Err(error)) => error.to_string(),
        Err(_) => "no answer in time".into(),
    };
    eprintln!("[speech] {}: {error}", args[0]);
    failed("failed")
}

#[tauri::command]
pub async fn speech_locales() -> Vec<String> {
    match run(&["available"], PROBE_TIMEOUT).await {
        Reply::Done { value, .. } => value.split(',').filter(|locale| !locale.is_empty()).map(str::to_owned).collect(),
        Reply::Failed { .. } => Vec::new(),
    }
}

#[tauri::command]
pub async fn speech_prepare(locale: String) -> Reply {
    run(&["prepare", &locale], PREPARE_TIMEOUT).await
}

/// The body is the recording, 16 kHz mono Float32; the header `locale` names its language.
#[tauri::command]
pub async fn speech_transcribe(request: Request<'_>) -> Result<Reply, String> {
    let InvokeBody::Raw(pcm) = request.body() else { return Err("Expected audio bytes".into()) };
    let locale = request.headers().get("locale").and_then(|locale| locale.to_str().ok()).ok_or("Expected a language")?;
    if pcm.is_empty() || pcm.len() % SAMPLE_BYTES as usize != 0 {
        return Ok(failed("failed"));
    }
    // Deleted when it goes out of scope.
    let file = recording(pcm).map_err(|error| error.to_string())?;
    let length = Duration::from_secs(pcm.len() as u64 / u64::from(SAMPLE_BYTES * SAMPLE_RATE));
    Ok(run(&["transcribe", locale, &file.path().to_string_lossy()], TRANSCRIBE_TIMEOUT.max(length)).await)
}

/// The samples as a WAV file, which only the user can read.
fn recording(pcm: &[u8]) -> std::io::Result<NamedTempFile> {
    const HEADER: u32 = 44;
    const FLOAT: u16 = 3;
    let bytes = u32::try_from(pcm.len()).ok().filter(|bytes| bytes.checked_add(HEADER).is_some()).ok_or(std::io::ErrorKind::FileTooLarge)?;
    let mut head = Vec::with_capacity(HEADER as usize);
    head.extend(b"RIFF");
    head.extend((bytes + HEADER - 8).to_le_bytes());
    head.extend(b"WAVEfmt ");
    head.extend(16u32.to_le_bytes());
    head.extend(FLOAT.to_le_bytes());
    head.extend(1u16.to_le_bytes());
    head.extend(SAMPLE_RATE.to_le_bytes());
    head.extend((SAMPLE_RATE * SAMPLE_BYTES).to_le_bytes());
    head.extend((SAMPLE_BYTES as u16).to_le_bytes());
    head.extend((SAMPLE_BYTES as u16 * 8).to_le_bytes());
    head.extend(b"data");
    head.extend(bytes.to_le_bytes());
    let mut file = tempfile::Builder::new().prefix("zerux-dictation-").suffix(".wav").tempfile()?;
    file.write_all(&head)?;
    file.write_all(pcm)?;
    Ok(file)
}
