//! Recordings as they come from the apps: 16 kHz mono samples, or M4A from a phone.

use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;

use crate::{agent, process};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Float32,
    Pcm16,
    M4a,
}

/// As long as the longest recording that can be sent as 32-bit samples.
const LONGEST_DECODED: u64 = 512 << 20;

/// 32-bit samples of audio that is not M4A; none if it is not what it should be.
pub fn decode(audio: &[u8], encoding: Encoding) -> Option<Vec<f32>> {
    let width = if encoding == Encoding::Pcm16 { 2 } else { 4 };
    if audio.is_empty() || audio.len() % width != 0 {
        return None;
    }
    if encoding == Encoding::Pcm16 {
        return Some(audio.chunks_exact(2).map(|sample| f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0).collect());
    }
    // A NaN is outside of it too.
    let sample = |bytes: &[u8]| Some(f32::from_le_bytes(bytes.try_into().ok()?)).filter(|sample| (-1.0..=1.0).contains(sample));
    audio.chunks_exact(4).map(sample).collect()
}

pub async fn samples(audio: &[u8], encoding: Encoding) -> Option<Vec<f32>> {
    if encoding == Encoding::M4a { decode(&decode_m4a(audio).await?, Encoding::Pcm16) } else { decode(audio, encoding) }
}

pub fn is_m4a(audio: &[u8]) -> bool {
    audio.len() >= 12 && &audio[4..8] == b"ftyp"
}

async fn decoder() -> Option<std::path::PathBuf> {
    agent::find_program(agent::login_path().await.as_ref(), "ffmpeg")
}

static DECODES: OnceLock<bool> = OnceLock::new();

/// Finds out whether [`decodes_m4a`].
pub async fn look_for_decoder() {
    let found = decoder().await.is_some();
    DECODES.get_or_init(|| found);
}

/// Whether recordings in M4A can be decoded here; cloud services take them as they are.
pub fn decodes_m4a() -> bool {
    DECODES.get().copied().unwrap_or_default()
}

async fn decode_m4a(audio: &[u8]) -> Option<Vec<u8>> {
    static TURNS: Semaphore = Semaphore::const_new(2);
    if !is_m4a(audio) {
        return None;
    }
    let program = decoder().await?;
    let _turn = TURNS.acquire().await.ok()?;
    // The index may come after the audio, so a file it can seek in is needed.
    let path = std::env::temp_dir().join(format!("zerux-voice-{}.m4a", uuid::Uuid::new_v4()));
    let decode = async {
        crate::os::write_private(&path, audio).ok()?;
        let mut command = process::background(program);
        command.args(["-nostdin", "-v", "error", "-xerror", "-protocol_whitelist", "file", "-f", "mov", "-enable_drefs", "0", "-codec_whitelist", "aac", "-threads", "1", "-i"]);
        command.arg(&path).args(["-map", "0:a:0", "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1"]);
        let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().ok()?;
        let mut pcm = Vec::new();
        child.stdout.take()?.take(LONGEST_DECODED + 1).read_to_end(&mut pcm).await.ok()?;
        (pcm.len() as u64 <= LONGEST_DECODED && child.wait().await.ok()?.success()).then_some(pcm)
    };
    let pcm = tokio::time::timeout(Duration::from_secs(30), decode).await.ok().flatten();
    let _ = std::fs::remove_file(&path);
    pcm
}

/// A WAV file of 16-bit samples.
pub fn wav(pcm16: &[u8]) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let mut file = Vec::with_capacity(44 + pcm16.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + pcm16.len() as u32).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    for field in [1u16, 1] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    for field in [2u16, 16] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(b"data");
    file.extend_from_slice(&(pcm16.len() as u32).to_le_bytes());
    file.extend_from_slice(pcm16);
    file
}

/// [`samples`] the other way round.
pub fn to_pcm16(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|sample| ((sample * if *sample < 0.0 { 32768.0 } else { 32767.0 }).round() as i16).to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_read_and_checked() {
        assert_eq!(decode(&[0, 0x40, 0, 0x80], Encoding::Pcm16), Some(vec![0.5, -1.0]));
        assert_eq!(decode(&0.25f32.to_le_bytes(), Encoding::Float32), Some(vec![0.25]));
        assert_eq!(decode(&1.5f32.to_le_bytes(), Encoding::Float32), None);
        assert_eq!(decode(&f32::NAN.to_le_bytes(), Encoding::Float32), None);
        assert_eq!(decode(&[1, 2, 3], Encoding::Pcm16), None);
        assert_eq!(decode(&[], Encoding::Float32), None);
        let file = wav(&to_pcm16(&[0.0, -1.0, 1.0]));
        assert_eq!((file.len(), &file[44..]), (50, &[0, 0, 0, 0x80, 0xff, 0x7f][..]));
    }
}
