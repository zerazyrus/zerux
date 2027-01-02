//! The text that is read: its sentences, its words, and when each word is heard.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use icu_normalizer::DecomposingNormalizerBorrowed;
use regex::Regex;
use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;
use zerux_speech::wire::{Align, Timed};

use super::mp3;

/// A word, by its UTF-16 offsets in the text that is read and its seconds into the audio.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// How loud the audio is around a moment, from 0 to 1.
#[derive(Serialize, Clone, Debug)]
pub struct Level {
    pub seconds: f64,
    pub level: f64,
}

pub fn milliseconds(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

/// Mono samples that speak `span` of the text, in UTF-16 offsets.
pub struct Audio {
    pub pcm: Vec<i16>,
    pub rate: u32,
    /// Seconds of audio before it, without the encoder's delay.
    pub starts: f64,
    pub span: Range<usize>,
}

impl Audio {
    /// Into the MP3 it becomes.
    fn heard_from(&self) -> f64 {
        self.starts + mp3::ENCODER_DELAY / self.rate as f64
    }

    /// The loudness every 50 ms, on the scale players that measure what they play use.
    pub fn levels(&self) -> Vec<Level> {
        let window = (self.rate as usize / 20).max(1);
        let level = |(index, part): (usize, &[i16])| {
            let mean = part.iter().map(|sample| (*sample as f64 / 32768.0).powi(2)).sum::<f64>() / part.len() as f64;
            let middle = index * window + part.len() / 2;
            Level { seconds: milliseconds(self.heard_from() + middle as f64 / self.rate as f64), level: ((mean.sqrt() * 8.0).min(1.0) * 100.0).round() / 100.0 }
        };
        self.pcm.chunks(window).enumerate().map(level).collect()
    }
}

/// A text that can be cut at UTF-16 offsets, which is what the app counts in.
pub struct Text {
    text: String,
    /// Where each UTF-16 unit is in `text`, and its end.
    bytes: Vec<usize>,
}

impl Text {
    pub fn new(text: String) -> Text {
        let mut bytes: Vec<usize> = text.char_indices().flat_map(|(at, c)| std::iter::repeat_n(at, c.len_utf16())).collect();
        bytes.push(text.len());
        Text { text, bytes }
    }

    pub fn len(&self) -> usize {
        self.bytes.len() - 1
    }

    pub fn get(&self, span: &Range<usize>) -> &str {
        let at = |offset: usize| self.bytes[offset.min(self.len())];
        &self.text[at(span.start)..at(span.end)]
    }

    /// The offset of a place in the text.
    fn offset(&self, byte: usize) -> usize {
        self.bytes.partition_point(|at| *at < byte)
    }

    fn span(&self, bytes: Range<usize>) -> Range<usize> {
        self.offset(bytes.start)..self.offset(bytes.end)
    }

    /// Where the sentences of each line are. Each is spoken on its own, so that the first is heard
    /// soon and its words are timed once it is said.
    pub fn sentences(&self) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        let mut line_at = 0;
        for line in self.text.split('\n') {
            for (at, sentence) in line.split_sentence_bound_indices() {
                let start = line_at + at + sentence.len() - sentence.trim_start().len();
                let said = sentence.trim();
                if !said.is_empty() {
                    found.push(self.span(start..start + said.len()));
                }
            }
            line_at += line.len() + 1;
        }
        found
    }

    /// Pieces of at most `limit`, which is more than a character, cut after a sentence if there is one, else at a space.
    pub fn pieces(&self, limit: usize) -> Vec<Range<usize>> {
        // The ends of sentences, as the app tells them too.
        static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| {
            let closing = r#"["'”’“)\]）」』]*(?:[ \u{a0}\u{202f}]*»["'”’)\]]*)?"#;
            Regex::new(&format!(r#"(?:[.!?۔।॥؟]{closing})(?:\s|$)|[。！？]["'”’）」』]*"#)).expect("a fixed pattern")
        });
        let trimmed = |bytes: Range<usize>| {
            let text = &self.text[bytes.clone()];
            let start = bytes.start + text.len() - text.trim_start().len();
            start..start + text.trim().len()
        };
        let mut found = Vec::new();
        let mut rest = trimmed(0..self.text.len());
        while self.offset(rest.end) - self.offset(rest.start) > limit {
            let most = self.bytes[self.offset(rest.start) + limit];
            let text = &self.text[rest.clone()];
            let within = most - rest.start;
            let sentence = SENTENCE_END.find_iter(text).map(|end| end.start() + end.as_str().trim_end().len()).take_while(|end| *end <= within).last();
            let cut = sentence.or_else(|| text[..within].rfind(' ')).filter(|cut| *cut > 0).unwrap_or(within);
            found.push(self.span(trimmed(rest.start..rest.start + cut)));
            rest = trimmed(rest.start + cut..rest.end);
        }
        if !rest.is_empty() {
            found.push(self.span(rest));
        }
        found
    }

    /// What stands between spaces in `span`.
    fn words(&self, span: &Range<usize>) -> Vec<Range<usize>> {
        let text = self.get(span);
        let from = self.bytes[span.start];
        text.split_whitespace().map(|word| from + word.as_ptr() as usize - text.as_ptr() as usize).zip(text.split_whitespace()).map(|(at, word)| self.span(at..at + word.len())).collect()
    }

    /// Spreads words over a time by their length, with a rest after punctuation: for when nothing
    /// better is known.
    fn spread(&self, words: &[Range<usize>], from: f64, until: f64) -> Vec<Word> {
        let weigh = |word: &Range<usize>| {
            let rest = match self.get(word).chars().next_back() {
                Some('.' | '!' | '?' | '。' | '！' | '？') => 4,
                Some(',' | ';' | ':' | '，' | '、' | '；' | '：') => 2,
                _ => 0,
            };
            (word.len() + 1 + rest) as f64
        };
        let whole = words.iter().map(weigh).sum::<f64>().max(1.0);
        let lasts = (until - from).max(0.0);
        let mut passed = 0.0;
        words
            .iter()
            .map(|word| {
                let starts = from + passed / whole * lasts;
                passed += weigh(word);
                Word { start: word.start, end: word.end, start_seconds: starts, end_seconds: from + passed / whole * lasts }
            })
            .collect()
    }

    /// The words of one span as the aligner is asked for them, with the span's audio.
    pub fn to_align(&self, parts: &[Audio], language: &str) -> Option<Stretch> {
        let first = parts.first()?;
        let words = self.words(&first.span);
        let spelled: Vec<_> = words.iter().map(|word| spelling(self.get(word)).filter(|word| !word.is_empty())).collect();
        let pcm: Vec<f32> = parts.iter().flat_map(|part| &part.pcm).map(|sample| *sample as f32 / 32768.0).collect();
        let language = language.split('-').next().unwrap_or_default().to_lowercase();
        // A star before every word lets it pass over speech that is not spelled out, such as
        // "twenty five" for "25".
        let options = BTreeMap::from([("text_normalization".to_owned(), "pre_romanized".to_owned()), ("star_frequency".to_owned(), "segment".to_owned())]);
        let text = spelled.iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" ");
        let (from, lasts) = (first.heard_from(), pcm.len() as f64 / first.rate as f64);
        let request = Align { text, language: if language == "auto" { "und".into() } else { language }, rate: first.rate, options };
        Some(Stretch { words, spelled: spelled.iter().map(Option::is_some).collect(), request, pcm, from, until: from + lasts })
    }

    /// Times the words: those that were `found`, and the others between their neighbors. All are
    /// spread out when the ones found are not the ones asked for.
    pub fn timed(&self, stretch: &Stretch, found: &[Timed]) -> Vec<Word> {
        let complete = found.len() == stretch.spelled.iter().filter(|spelled| **spelled).count();
        let mut found = found.iter().filter(|_| complete);
        let mut timed = Vec::with_capacity(stretch.words.len());
        let (mut waiting, mut passed) = (0, stretch.from);
        for (index, word) in stretch.words.iter().enumerate() {
            let Some(at) = stretch.spelled[index].then(|| found.next()).flatten() else { continue };
            let starts = stretch.from + at.start;
            timed.extend(self.spread(&stretch.words[waiting..index], passed, starts));
            passed = stretch.from + at.end;
            waiting = index + 1;
            timed.push(Word { start: word.start, end: word.end, start_seconds: starts, end_seconds: passed });
        }
        timed.extend(self.spread(&stretch.words[waiting..], passed, stretch.until));
        timed
    }
}

/// A span with its audio, ready to find its words in.
pub struct Stretch {
    words: Vec<Range<usize>>,
    spelled: Vec<bool>,
    /// Its text is empty when the aligner can spell none of the words.
    pub request: Align,
    pub pcm: Vec<f32>,
    from: f64,
    until: f64,
}

fn decomposed(text: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfkd().normalize(text).into_owned()
}

/// A word in the letters the aligner knows, a to z and the apostrophe; none if it has letters of
/// another script. Digits and signs are left out, which can leave nothing.
fn spelling(word: &str) -> Option<String> {
    static OTHER_LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{L}$").expect("a fixed pattern"));
    let mut spelled = String::new();
    for c in decomposed(&word.to_lowercase()).chars() {
        match c {
            'a'..='z' | '\'' => spelled.push(c),
            'ß' => spelled.push_str("ss"),
            'æ' => spelled.push_str("ae"),
            'œ' => spelled.push_str("oe"),
            'ø' => spelled.push('o'),
            'đ' | 'ð' => spelled.push('d'),
            'þ' => spelled.push_str("th"),
            'ł' => spelled.push('l'),
            'ı' => spelled.push('i'),
            'ŋ' => spelled.push_str("ng"),
            'ħ' => spelled.push('h'),
            _ if OTHER_LETTER.is_match(c.encode_utf8(&mut [0; 4])) => return None,
            _ => {}
        }
    }
    Some(spelled)
}

/// Text as Supertonic can say it: it refuses a whole sentence over one sign it does not know.
pub fn for_supertonic(text: &str) -> String {
    static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\x{1F600}-\x{1F64F}\x{1F300}-\x{1F5FF}\x{1F680}-\x{1F8FF}\x{1F900}-\x{1FAFF}\x{2600}-\x{27BF}\x{1F1E6}-\x{1F1FF}\x{FE0F}\x{200D}♥☆♡©\\]").expect("a fixed pattern")
    });
    static SPACED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+([,.!?;:'])").expect("a fixed pattern"));
    static EXAMPLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:(e\.g\.,)|i\.e\.,)").expect("a fixed pattern"));
    let text = decomposed(text);
    let mut clean = String::with_capacity(text.len());
    for c in EMOJI.replace_all(&text, "").chars() {
        match c {
            '–' | '‑' | '—' => clean.push('-'),
            '“' | '”' => clean.push('"'),
            '‘' | '’' | '´' | '`' => clean.push('\''),
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' => clean.push(' '),
            '@' => clean.push_str(" at "),
            _ => clean.push(c),
        }
    }
    let clean = EXAMPLE.replace_all(&clean, |found: &regex::Captures| if found.get(1).is_some() { "for example," } else { "that is," });
    SPACED.replace_all(&clean, "$1").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Puts words together from the times of their characters, as ElevenLabs gives them. Once those are
/// not the characters of the text no more words come: a wrong one is worse than none.
pub struct Characters<'a> {
    rest: &'a str,
    offset: usize,
    matching: bool,
    open: Option<Word>,
    voiced: bool,
}

impl<'a> Characters<'a> {
    pub fn new(text: &'a str) -> Characters<'a> {
        Characters { rest: text, offset: 0, matching: true, open: None, voiced: false }
    }

    fn close(&mut self) -> Option<Word> {
        // Emoji take no time, for they are not spoken.
        let voiced = std::mem::take(&mut self.voiced);
        self.open.take().filter(|_| voiced)
    }

    pub fn push(&mut self, characters: &[String], starts: &[f64], ends: &[f64]) -> Vec<Word> {
        let mut words = Vec::new();
        for (index, character) in characters.iter().enumerate() {
            let times = starts.get(index).zip(ends.get(index));
            let (Some((starts, ends)), Some(rest), true) = (times, self.rest.strip_prefix(character.as_str()), self.matching) else {
                self.matching = false;
                self.open = None;
                break;
            };
            let end = self.offset + character.encode_utf16().count();
            if character.trim().is_empty() {
                words.extend(self.close());
            } else {
                let word = self.open.get_or_insert(Word { start: self.offset, end, start_seconds: 0.0, end_seconds: 0.0 });
                word.end = end;
                if !self.voiced {
                    word.start_seconds = milliseconds(*starts);
                }
                if ends > starts || word.end_seconds == 0.0 {
                    word.end_seconds = milliseconds(*ends);
                }
                self.voiced |= ends > starts;
            }
            (self.rest, self.offset) = (rest, end);
        }
        words
    }

    pub fn finish(mut self) -> Option<Word> {
        if self.matching && self.rest.is_empty() { self.close() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &Text, spans: &[Range<usize>]) -> Vec<String> {
        spans.iter().map(|span| text.get(span).to_owned()).collect()
    }

    #[test]
    fn a_text_is_cut_into_sentences_by_the_offsets_of_the_app() {
        let text = Text::new("Xong rồi 😀. Anh thử nhé!\n\n  Cảm ơn.  ".into());
        let sentences = text.sentences();
        assert_eq!(cut(&text, &sentences), ["Xong rồi 😀.", "Anh thử nhé!", "Cảm ơn."]);
        assert_eq!(sentences[1], 13..25, "the emoji counts as two");
    }

    #[test]
    fn a_long_text_is_cut_where_a_sentence_ends() {
        let pieces = |text: &str, limit| {
            let text = Text::new(text.into());
            cut(&text, &text.pieces(limit))
        };
        assert_eq!(pieces("One two. Three four. Five", 21), ["One two. Three four.", "Five"]);
        assert_eq!(pieces("one two three four", 9), ["one two", "three", "four"]);
        assert_eq!(pieces("一二三。四五六", 5), ["一二三。", "四五六"]);
        assert_eq!(pieces("😀😀😀", 3), ["😀", "😀", "😀"]);
        assert_eq!(pieces("  short ", 99), ["short"]);
    }

    fn timed(word: &str, start: f64, end: f64) -> Timed {
        Timed { word: word.into(), start, end }
    }

    #[test]
    fn words_are_timed_from_the_audio_and_the_rest_between_them() {
        let text = Text::new("Đã sửa 25 lỗi.".into());
        let audio = Audio { pcm: vec![0; 24_000], rate: 24_000, starts: 2.0, span: 0..14 };
        let stretch = text.to_align(&[audio], "vi-VN").unwrap();
        assert_eq!((stretch.request.text.as_str(), stretch.request.language.as_str()), ("da sua loi", "vi"));
        let from = 2.0 + 1057.0 / 24_000.0;
        let words = text.timed(&stretch, &[timed("da", 0.1, 0.2), timed("sua", 0.2, 0.4), timed("loi", 0.8, 0.9)]);
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert_eq!(words.iter().map(|word| text.get(&(word.start..word.end))).collect::<Vec<_>>(), ["Đã", "sửa", "25", "lỗi."]);
        assert!(close(words[2].start_seconds, from + 0.4) && close(words[2].end_seconds, from + 0.8) && close(words[3].end_seconds, from + 0.9));
        // One word short, so none can be trusted.
        let guessed = text.timed(&stretch, &[timed("da", 0.1, 0.2)]);
        assert!(close(guessed[0].start_seconds, from) && close(guessed[3].end_seconds, from + 1.0) && guessed.windows(2).all(|pair| close(pair[0].end_seconds, pair[1].start_seconds)));
    }

    #[test]
    fn a_word_is_spelled_for_the_aligner() {
        assert_eq!(spelling("Nghỉ,").as_deref(), Some("nghi"));
        assert_eq!(spelling("Straße").as_deref(), Some("strasse"));
        assert_eq!(spelling("25%").as_deref(), Some(""));
        assert_eq!(spelling("привет"), None);
    }

    #[test]
    fn supertonic_gets_no_sign_it_refuses() {
        assert_eq!(for_supertonic("Done ✅ — see `a_b/c` , e.g., “x” @home 🎉!"), "Done - see'a b c', for example, \"x\" at home!");
        assert_eq!(for_supertonic("đã sửa"), "đa\u{303} su\u{31b}\u{309}a");
    }

    #[test]
    fn words_come_from_the_times_of_characters() {
        let characters = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        let mut words = Characters::new("Hi 😀 you");
        let heard = words.push(&characters("Hi 😀"), &[0.0, 0.1, 0.2, 0.3], &[0.1, 0.2, 0.3, 0.3]);
        assert_eq!(heard, [Word { start: 0, end: 2, start_seconds: 0.0, end_seconds: 0.2 }]);
        assert!(words.push(&characters(" you"), &[0.3, 0.4, 0.5, 0.6], &[0.4, 0.5, 0.6, 0.7]).is_empty(), "the emoji is not said");
        assert_eq!(words.finish(), Some(Word { start: 6, end: 9, start_seconds: 0.4, end_seconds: 0.7 }));
        let mut other = Characters::new("Hi you");
        assert!(other.push(&characters("Ho "), &[0.0; 3], &[0.1; 3]).is_empty());
        assert_eq!(other.finish(), None);
    }
}
