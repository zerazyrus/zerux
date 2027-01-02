//! Speaks the lines of a reply one after another, as one even stream of mono samples.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::voice::{Sound, Task, Voice};
use crate::wire::{LoadVoice, Speak};

pub struct Speaker {
    voice: Voice,
    from: LoadVoice,
    clips: HashMap<PathBuf, Sound>,
}

impl Speaker {
    pub fn load(from: &LoadVoice) -> Result<Speaker, String> {
        Ok(Speaker { voice: Voice::load(from, Task::Speak, &from.backend)?, from: from.clone(), clips: HashMap::new() })
    }

    pub fn voice(&self) -> &Voice {
        &self.voice
    }

    /// Hands over the samples of each line, with their rate and the line they speak, until `heard`
    /// says to stop.
    pub fn speak(&mut self, what: &Speak, heard: &mut dyn FnMut(Vec<i16>, u32, usize) -> bool) -> Result<(), String> {
        let clip = match &what.clip {
            Some(path) => {
                if !self.clips.contains_key(path) {
                    self.clips.insert(path.clone(), clip(path)?);
                }
                self.clips.get(path)
            }
            None => None,
        };
        let mut limiter: Option<Limiter> = None;
        let mut pending: Vec<(String, usize, bool)> = what.lines.iter().enumerate().rev().map(|(line, text)| (text.clone(), line, false)).collect();
        let (mut going, mut last) = (true, 0);
        while let Some((text, line, retried)) = pending.pop() {
            last = line;
            let mut spoke = false;
            let outcome = self.voice.speak(&text, what.language.as_deref(), &what.options, clip, &mut |sound| {
                spoke = true;
                let limiter = limiter.get_or_insert_with(|| Limiter::new(sound.rate, sound.channels));
                going = heard(mono(&limiter.limit(&sound.samples, false), sound.channels), sound.rate, line);
                going
            });
            if !going {
                return Ok(());
            }
            let Err(error) = outcome else { continue };
            // A line already partly heard cannot be said again without repeating it.
            if spoke {
                return Err(error);
            }
            // Kitten 2 can fail on just one sentence, on Vulkan more than elsewhere.
            if !retried && error.contains("Kitten TTS 2 sampler has no finite logits") {
                if self.voice.backend == "vulkan" {
                    self.voice = Voice::load(&self.from, Task::Speak, "cpu")?;
                }
                pending.push((text, line, true));
                continue;
            }
            // Supertonic names a character it cannot say; Kokoro refuses text over its limit.
            let unknown = number_after(&error, "no entry for codepoint ").and_then(char::from_u32);
            if let Some(unknown) = unknown.filter(|unknown| text.contains(*unknown)) {
                let skipped = text.replace(unknown, " ");
                if !skipped.trim().is_empty() {
                    pending.push((skipped, line, false));
                }
                continue;
            }
            let halves = (number_after(&error, "exceeds ").is_some() && error.contains(" symbols")).then(|| halves(&text)).flatten();
            let (first, second) = halves.ok_or(error)?;
            pending.push((second, line, false));
            pending.push((first, line, false));
        }
        if let Some(mut limiter) = limiter {
            heard(mono(&limiter.limit(&[], true), limiter.channels), limiter.rate, last);
        }
        Ok(())
    }
}

fn number_after(text: &str, label: &str) -> Option<u32> {
    let rest = &text[text.find(label)? + label.len()..];
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

/// Halves text at a sentence end, else a clause, a comma or a space, before its middle. Text
/// without any, such as Chinese without punctuation, is halved between two characters.
fn halves(text: &str) -> Option<(String, String)> {
    let split = |at: usize| (text[..at].to_owned(), text[at..].to_owned());
    let middle = text.len() / 2;
    for (before_space, alone) in [("!.?…", "。！？"), (":;", "：；"), (",—", "，、"), ("", "")] {
        let mut breaks = text.char_indices().filter_map(|(at, c)| {
            let after = at + c.len_utf8();
            let space = text[after..].chars().next().filter(|next| next.is_whitespace());
            if alone.contains(c) || (alone.is_empty() && c.is_whitespace()) {
                Some(after)
            } else if before_space.contains(c) {
                space.map(|space| after + space.len_utf8())
            } else {
                None
            }
        });
        let first = breaks.next();
        let at = first.filter(|first| *first <= middle).map(|first| breaks.take_while(|at| *at <= middle).last().unwrap_or(first)).or(first);
        if let Some(at) = at.filter(|at| *at < text.len()) {
            return Some(split(at));
        }
    }
    let characters = text.chars().count();
    (characters > 1).then(|| split(text.char_indices().nth(characters / 2).map_or(0, |(at, _)| at)))
}

fn mono(samples: &[f32], channels: usize) -> Vec<i16> {
    samples
        .chunks_exact(channels)
        .map(|frame| {
            let sample = (frame.iter().sum::<f32>() / channels as f32).clamp(-1.0, 1.0);
            // Turns what is not a number into silence.
            (sample * if sample < 0.0 { 32768.0 } else { 32767.0 }) as i16
        })
        .collect()
}

/// A recording of the voice to speak in, 16-bit WAV.
fn clip(path: &Path) -> Result<Sound, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let number = |at: usize, length: usize| bytes.get(at..at + length).map(|bytes| bytes.iter().rev().fold(0usize, |sum, byte| sum << 8 | *byte as usize));
    let (mut at, mut format) = (12, None);
    while let (Some(id), Some(size)) = (bytes.get(at..at + 4), number(at + 4, 4)) {
        if id == b"fmt " {
            format = number(at + 10, 2).zip(number(at + 12, 4)).zip(number(at + 22, 2));
        } else if id == b"data" {
            let Some(((channels @ 1.., rate), 16)) = format else { break };
            let end = (at + 8 + size).min(bytes.len());
            let samples = bytes[at + 8..end].chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0).collect();
            return Ok(Sound { samples, rate: rate as u32, channels });
        }
        at += 8 + size + (size & 1);
    }
    Err("The voice's recording is not 16-bit WAV.".into())
}

const CEILING: f32 = 0.89;

/// Turns peaks down smoothly instead of cutting them off, which sounds like a pop: several models
/// go over full scale, most of all where a line starts. Holds back the last few milliseconds of
/// each part to see the peaks ahead.
struct Limiter {
    rate: u32,
    channels: usize,
    span: usize,
    release: f32,
    held: Vec<f32>,
    /// What the last frames out were aimed at, so that a ramp goes on across parts.
    recent: Vec<f32>,
    gain: f32,
}

impl Limiter {
    fn new(rate: u32, channels: usize) -> Limiter {
        let span = ((rate as f32 * 0.005).round() as usize).max(1);
        // Starts with a span of silence, so that a peak at the very start ramps down in time.
        Limiter { rate, channels, span, release: 1.0 - (-1.0 / (rate as f32 * 0.15)).exp(), held: vec![0.0; span * channels], recent: vec![1.0; span], gain: 1.0 }
    }

    fn limit(&mut self, input: &[f32], last: bool) -> Vec<f32> {
        let mut samples = std::mem::take(&mut self.held);
        samples.extend_from_slice(input);
        let frames = samples.len() / self.channels;
        let ready = if last { frames } else { frames.saturating_sub(self.span) };
        // The least gain due within the next span, averaged over the last one: down by the time
        // the peak plays.
        let mut ahead = vec![1.0f32; frames];
        let mut lowest: std::collections::VecDeque<(usize, f32)> = Default::default();
        for frame in (0..frames).rev() {
            let peak = samples[frame * self.channels..(frame + 1) * self.channels].iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            let needed = if peak > CEILING { CEILING / peak } else { 1.0 };
            while lowest.back().is_some_and(|(_, gain)| *gain >= needed) {
                lowest.pop_back();
            }
            lowest.push_back((frame, needed));
            if lowest.front().is_some_and(|(at, _)| *at >= frame + self.span) {
                lowest.pop_front();
            }
            ahead[frame] = lowest.front().map_or(1.0, |(_, gain)| *gain);
        }
        let mut sum: f64 = self.recent.iter().map(|gain| *gain as f64).sum();
        for frame in 0..ready {
            sum += (ahead[frame] - if frame < self.span { self.recent[frame] } else { ahead[frame - self.span] }) as f64;
            let ramp = (sum / self.span as f64) as f32;
            self.gain = if ramp < self.gain { ramp } else { self.gain + (ramp - self.gain) * self.release };
            samples[frame * self.channels..(frame + 1) * self.channels].iter_mut().for_each(|sample| *sample *= self.gain);
        }
        self.recent.extend_from_slice(&ahead[..ready]);
        self.recent.drain(..ready);
        self.held = samples.split_off(ready * self.channels);
        samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_halved_at_the_best_break_before_its_middle() {
        let halved = |text| halves(text).map(|(first, second)| format!("{first}|{second}"));
        assert_eq!(halved("One. Two, three. Four five six seven.").as_deref(), Some("One. Two, three. |Four five six seven."));
        assert_eq!(halved("a long start without an end: then the rest").as_deref(), Some("a long start without an end: |then the rest"));
        assert_eq!(halved("没有标点").as_deref(), Some("没有|标点"));
        assert_eq!(halved("x"), None);
    }

    #[test]
    fn peaks_are_turned_down_and_nothing_is_lost() {
        let mut limiter = Limiter::new(16_000, 1);
        let input: Vec<f32> = (0..16_000).map(|at| if (4_000..4_100).contains(&at) { 1.6 } else { 0.5 * (at as f32 * 0.2).sin() }).collect();
        let mut out = Vec::new();
        for part in input.chunks(37) {
            out.extend(limiter.limit(part, false));
        }
        out.extend(limiter.limit(&[], true));
        assert_eq!(out.len(), input.len() + 80, "the span of silence comes first");
        assert!(out.iter().all(|sample| sample.abs() <= CEILING + 1e-3));
        assert!((out[1_080] - input[1_000]).abs() < 1e-6, "quiet parts stay as they are");
    }
}
