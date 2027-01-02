//! Which stretches of a recording the recognizer hears, and where a long one is cut.

pub const RATE: usize = 16_000;
/// Samples the voice detector scores at once (32 ms).
pub const FRAME: usize = 512;

pub struct Shape {
    pub filter_silence: bool,
    /// The model takes audio as it comes, so nothing needs cutting.
    pub streaming: bool,
    /// The model takes audio of any length.
    pub long_form: bool,
    /// The longest audio the model takes; 0 for no limit.
    pub max_audio_ms: i64,
}

pub struct Audio {
    shape: Shape,
    pcm: Vec<f32>,
    /// How sure the detector was of speech, and whether the recognizer hears it, per frame.
    probs: Vec<f32>,
    keep: Vec<bool>,
    tail: usize,
    maximum: usize,
    minimum: usize,
    start: usize,
    stream_at: usize,
    in_speech: bool,
    onset: usize,
    hangover: usize,
}

const fn frames(ms: usize) -> usize {
    (ms * RATE / 1000).div_ceil(FRAME)
}

/// Kept before speech is noticed, and how much speech it takes to notice it.
const PREFILL: usize = frames(450);
const ONSET: usize = frames(60);

struct Pause {
    cut: usize,
    gap: f64,
}

impl Audio {
    pub fn new(shape: Shape) -> Self {
        let most = 40 * RATE;
        // Half the model's limit leaves room for its output.
        let maximum = if shape.max_audio_ms > 0 { most.min(((shape.max_audio_ms as usize * RATE) / 2000).max(1)) } else { most };
        Audio {
            tail: frames(if shape.streaming { 1650 } else { 450 }),
            maximum,
            minimum: (5 * RATE).min(maximum / 4),
            shape,
            pcm: Vec::new(),
            probs: Vec::new(),
            keep: Vec::new(),
            start: 0,
            stream_at: 0,
            in_speech: false,
            onset: 0,
            hangover: 0,
        }
    }

    pub fn append(&mut self, pcm: &[f32]) {
        self.pcm.extend_from_slice(pcm);
    }

    pub fn samples(&self) -> usize {
        self.pcm.len()
    }

    pub fn into_pcm(self) -> Vec<f32> {
        self.pcm
    }

    pub fn scored(&self) -> usize {
        self.probs.len()
    }

    pub fn score(&mut self, scores: impl IntoIterator<Item = f32>) {
        for probability in scores {
            let at = self.probs.len();
            self.probs.push(probability);
            self.keep.push(false);
            let voiced = probability > 0.3;
            if !self.in_speech && voiced {
                self.onset += 1;
                if self.onset >= ONSET {
                    self.in_speech = true;
                    self.hangover = self.tail;
                    self.onset = 0;
                    self.keep[at.saturating_sub(PREFILL)..=at].fill(true);
                }
            } else if self.in_speech && voiced {
                self.hangover = self.tail;
                self.keep[at] = true;
            } else if self.in_speech && self.hangover > 0 {
                self.hangover -= 1;
                self.keep[at] = true;
            } else {
                self.in_speech = false;
                self.onset = 0;
            }
        }
    }

    /// The audio of a stretch without its silence.
    fn read(&self, from: usize, to: usize) -> Vec<f32> {
        if from >= to {
            return Vec::new();
        }
        if !self.shape.filter_silence {
            return self.pcm[from..to].to_vec();
        }
        let mut heard = Vec::new();
        for frame in from / FRAME..=(to - 1) / FRAME {
            if self.keep.get(frame).copied().unwrap_or(false) {
                heard.extend_from_slice(&self.pcm[from.max(frame * FRAME)..to.min((frame + 1) * FRAME)]);
            }
        }
        heard
    }

    /// Where the speaker paused. Stricter about speech than the filter above.
    fn pauses(&self, samples: usize, last: bool) -> Vec<Pause> {
        let mut segments: Vec<(usize, usize)> = Vec::new();
        let (mut speech, mut silence) = (None, None);
        for (index, probability) in self.probs.iter().enumerate() {
            let at = index * FRAME;
            if *probability >= 0.5 {
                silence = None;
                speech.get_or_insert(at);
            } else if *probability < 0.35 && let Some(begun) = speech {
                let quiet = *silence.get_or_insert(at);
                if at - quiet >= RATE / 10 {
                    if quiet - begun > RATE / 4 {
                        segments.push((begun, quiet));
                    }
                    (speech, silence) = (None, None);
                }
            }
        }
        if let Some(begun) = speech
            && samples.saturating_sub(begun) > RATE / 4
        {
            segments.push((begun, samples));
        }
        let mut pauses = Vec::new();
        let mut end = 0;
        let mut pause = |end: usize, next: usize| pauses.push(Pause { cut: (end + next) / 2, gap: (next - end) as f64 / RATE as f64 });
        for (start, stop) in segments {
            if start > end {
                pause(end, start);
            }
            end = stop;
        }
        // The middle of a pause that is not over can still move.
        if last && samples > end {
            pause(end, samples);
        }
        pauses
    }

    fn cut(&self, pauses: &[Pause], samples: usize) -> usize {
        let target = (30 * RATE) as f64;
        let target = target.min(self.maximum as f64 * 0.75);
        let (mut best, mut fallback): (Option<(usize, f64)>, Option<(usize, f64)>) = (None, None);
        for pause in pauses {
            let Some(position) = pause.cut.checked_sub(self.start).filter(|position| (self.minimum..=self.maximum).contains(position)) else { continue };
            let off = (position as f64 - target) / RATE as f64;
            let score = pause.gap.min(1.0) - off.abs() * if off > 0.0 { 0.1 } else { 0.05 };
            if fallback.is_none_or(|(_, other)| score > other) {
                fallback = Some((pause.cut, score));
            }
            if samples - pause.cut >= self.minimum && best.is_none_or(|(_, other)| score > other) {
                best = Some((pause.cut, score));
            }
        }
        let left = samples - self.start;
        let hard = self.start + if left < self.maximum + self.minimum { left / 2 } else { self.maximum };
        best.or(fallback).map_or(hard, |(cut, _)| cut)
    }

    /// What the recognizer should hear next, in pieces it can take.
    pub fn take(&mut self, last: bool) -> Vec<Vec<f32>> {
        let samples = self.pcm.len().min(self.probs.len() * FRAME);
        // A word stopped before it counted as speech.
        if last && self.onset > 0 {
            let from = (self.probs.len() - 1).saturating_sub(PREFILL);
            self.keep[from..].fill(true);
        }
        if self.shape.streaming {
            let heard = self.read(self.stream_at, samples);
            let first = self.stream_at / FRAME;
            let kept = (first..self.probs.len()).rev().find(|frame| !self.shape.filter_silence || self.keep[*frame]);
            let kept = kept.map_or(self.stream_at, |frame| samples.min((frame + 1) * FRAME));
            self.stream_at = kept.max(samples.saturating_sub(PREFILL * FRAME));
            return if heard.is_empty() { Vec::new() } else { vec![heard] };
        }
        let mut chunks = Vec::new();
        let ahead = if last { 0 } else { self.minimum.max((PREFILL + ONSET) * FRAME) };
        if !self.shape.long_form && samples - self.start > self.maximum + ahead {
            let pauses = self.pauses(samples, last);
            while samples - self.start > self.maximum + ahead {
                let cut = self.cut(&pauses, samples);
                chunks.push(self.read(self.start, cut));
                self.start = cut;
            }
        }
        if last && samples > self.start {
            chunks.push(self.read(self.start, samples));
            self.start = samples;
        }
        chunks.retain(|chunk| !chunk.is_empty());
        chunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(filter_silence: bool, streaming: bool) -> Audio {
        Audio::new(Shape { filter_silence, streaming, long_form: false, max_audio_ms: 0 })
    }

    fn hear(audio: &mut Audio, seconds: f64, probability: f32) {
        let frames = (seconds * RATE as f64 / FRAME as f64) as usize;
        audio.append(&vec![probability; frames * FRAME]);
        audio.score(std::iter::repeat_n(probability, frames));
    }

    #[test]
    fn silence_is_left_out_around_speech() {
        let mut audio = audio(true, false);
        hear(&mut audio, 5.0, 0.0);
        hear(&mut audio, 2.0, 0.9);
        hear(&mut audio, 5.0, 0.0);
        let chunks = audio.take(true);
        assert_eq!(chunks.len(), 1);
        let seconds = chunks[0].len() as f64 / RATE as f64;
        assert!((2.8..3.0).contains(&seconds), "{seconds}");
    }

    #[test]
    fn nothing_is_heard_in_silence() {
        let mut audio = audio(true, true);
        hear(&mut audio, 3.0, 0.1);
        assert!(audio.take(true).is_empty());
    }

    #[test]
    fn a_word_too_short_to_count_as_speech_is_kept() {
        let mut audio = audio(true, false);
        hear(&mut audio, 1.0, 0.0);
        audio.append(&[0.5; FRAME]);
        audio.score([0.9]);
        assert_eq!(audio.take(true).len(), 1);
    }

    #[test]
    fn a_long_recording_is_cut_at_a_pause() {
        let mut audio = audio(false, false);
        hear(&mut audio, 25.0, 0.9);
        hear(&mut audio, 1.0, 0.0);
        hear(&mut audio, 30.0, 0.9);
        let chunks = audio.take(true);
        assert_eq!(chunks.len(), 2);
        let first = chunks[0].len() as f64 / RATE as f64;
        assert!((25.0..26.0).contains(&first), "{first}");
        assert_eq!(chunks.iter().map(Vec::len).sum::<usize>(), audio.samples());
    }

    #[test]
    fn a_recording_without_pauses_is_still_cut() {
        let mut audio = audio(true, false);
        hear(&mut audio, 130.0, 0.9);
        let chunks = audio.take(true);
        assert!(chunks.len() >= 4 && chunks.iter().all(|chunk| chunk.len() <= 40 * RATE));
        assert_eq!(chunks.iter().map(Vec::len).sum::<usize>(), audio.samples());
    }

    #[test]
    fn streamed_audio_is_heard_once() {
        let mut audio = audio(true, true);
        let mut heard = 0;
        hear(&mut audio, 2.0, 0.0);
        heard += audio.take(false).iter().map(Vec::len).sum::<usize>();
        assert_eq!(heard, 0);
        for _ in 0..4 {
            hear(&mut audio, 0.512, 0.9);
            heard += audio.take(false).iter().map(Vec::len).sum::<usize>();
        }
        let speech = 4 * 16 * FRAME;
        assert!((speech..=speech + PREFILL * FRAME).contains(&heard), "{heard} of {speech}");
        assert!(audio.take(true).is_empty());
    }
}
