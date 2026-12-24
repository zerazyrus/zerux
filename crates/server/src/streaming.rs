//! How an agent's text shows while it writes, as `responseStreamingMode` asks: paragraph by
//! paragraph, or only once it is done. Each change of a
//! thread is stored and sent whole, so holding text back also saves work.

use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

/// Text is shown at most this often.
const EVERY: Duration = Duration::from_millis(400);
/// An agent that pauses for this long shows all it wrote.
const IDLE: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Paragraph,
    Turn,
}

impl Mode {
    pub fn of(setting: &str) -> Mode {
        if setting == "turn" { Mode::Turn } else { Mode::Paragraph }
    }
}

/// An open code fence.
#[derive(Clone, Copy)]
struct Fence {
    marker: u8,
    length: usize,
    indent: usize,
    /// One opened on a list item's line ends with the item, at a line indented less than this.
    least: usize,
}

/// Where a Markdown text can be cut, found line by line as it grows.
#[derive(Default)]
struct Scan {
    /// Every line before this byte was read.
    line: usize,
    fence: Option<Fence>,
    /// The text up to here is made of whole blocks.
    boundary: usize,
    /// The last line is a title, which shows together with what follows it.
    title: bool,
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

/// Skips blanks from byte `at` in column `column`; a tab reaches the next multiple of four.
fn skip(line: &[u8], mut at: usize, mut column: usize) -> (usize, usize) {
    while let Some(byte) = line.get(at).filter(|byte| is_blank(**byte)) {
        column += if *byte == b'\t' { 4 - column % 4 } else { 1 };
        at += 1;
    }
    (at, column)
}

/// The fence `line` starts with: its character and length.
fn fence(line: &[u8]) -> Option<(u8, usize)> {
    let marker = *line.first().filter(|byte| matches!(byte, b'`' | b'~'))?;
    let length = line.iter().take_while(|byte| **byte == marker).count();
    // "```npm test```" is code within a line.
    (length >= 3 && (marker == b'~' || !line[length..].contains(&b'`'))).then_some((marker, length))
}

/// The length of the list marker `line` starts with.
fn marker(line: &[u8]) -> Option<usize> {
    if matches!(line.first(), Some(b'-' | b'*' | b'+')) {
        return Some(1);
    }
    let digits = line.iter().take_while(|byte| byte.is_ascii_digit()).count();
    ((1..=9).contains(&digits) && matches!(line.get(digits), Some(b'.' | b')'))).then_some(digits + 1)
}

/// Whether `line` starts a list item, a blank behind its marker.
fn starts_item(line: &[u8]) -> bool {
    let line = &line[skip(line, 0, 0).0..];
    marker(line).is_some_and(|length| line.get(length).is_some_and(|byte| is_blank(*byte)))
}

/// A fence behind list markers ("1. - ```"), and the column it stands in.
fn item_fence(line: &[u8]) -> Option<Fence> {
    let (mut at, mut column) = skip(line, 0, 0);
    let mut found = false;
    while let Some(length) = marker(&line[at..]) {
        let after = column + length;
        (at, column) = skip(line, at + length, after);
        if column == after || column - after > 4 {
            return None;
        }
        found = true;
    }
    let (marker, length) = fence(&line[at..]).filter(|_| found)?;
    Some(Fence { marker, length, indent: column, least: column })
}

fn is_heading(line: &[u8]) -> bool {
    let hashes = line.iter().take_while(|byte| **byte == b'#').count();
    (1..=6).contains(&hashes) && line.get(hashes).is_none_or(|byte| is_blank(*byte))
}

/// A heading, or a line all in bold.
fn is_title(line: &[u8]) -> bool {
    let spaces = line.iter().take_while(|byte| **byte == b' ').count();
    if spaces > 3 {
        return false;
    }
    let line = &line[spaces..];
    let bold = line.strip_suffix(b":").unwrap_or(line);
    let bold = bold.strip_prefix(b"**").and_then(|rest| rest.strip_suffix(b"**"));
    is_heading(line) || bold.is_some_and(|text| !text.is_empty() && !text.windows(2).any(|pair| pair == b"**"))
}

impl Scan {
    /// Reads the lines `text` completed since the last time.
    fn advance(&mut self, text: &str) {
        let bytes = text.as_bytes();
        while let Some(end) = bytes[self.line..].iter().position(|byte| *byte == b'\n').map(|at| self.line + at) {
            self.read(bytes[self.line..end].trim_ascii_end(), end + 1);
            self.line = end + 1;
        }
    }

    fn read(&mut self, line: &[u8], next: usize) {
        let (at, indent) = skip(line, 0, 0);
        if self.fence.is_some_and(|open| open.least > 0 && !line.is_empty() && indent < open.least) {
            self.fence = None;
        }
        if self.fence.is_none() && !self.title && starts_item(line) {
            self.boundary = self.line;
        }
        let found = fence(&line[at..]);
        match (self.fence, found) {
            (None, Some((marker, length))) => {
                self.fence = Some(Fence { marker, length, indent, least: 0 });
                self.title = false;
            }
            (Some(open), Some((marker, length))) => {
                if marker == open.marker && length >= open.length && indent <= open.indent + 3 && line.len() == at + length {
                    self.fence = None;
                    self.boundary = next;
                }
            }
            (Some(_), None) => {}
            (None, None) => {
                if let Some(open) = item_fence(line) {
                    self.fence = Some(open);
                    self.title = false;
                } else if line.is_empty() {
                    if self.line > 0 && !self.title {
                        self.boundary = next;
                    }
                } else {
                    if !self.title && is_heading(line) {
                        self.boundary = self.line;
                    }
                    self.title = is_title(line);
                }
            }
        }
    }

    /// How much of `text` can show. The line being written may already start a list item.
    fn ready(&self, text: &str) -> usize {
        let line = &text.as_bytes()[self.line..];
        let begins = self.fence.is_none() && !self.title && starts_item(line) && {
            let line = &line[skip(line, 0, 0).0..];
            !line[marker(line).unwrap_or(0)..].trim_ascii().is_empty()
        };
        if begins { self.line } else { self.boundary }
    }
}

struct Track {
    scan: Scan,
    /// Bytes shown, and when.
    shown: usize,
    at: Option<Instant>,
    /// When the rest shows as it is, if any is held back.
    due: Option<Instant>,
}

/// The texts being written, by record.
pub struct Gate {
    mode: Mode,
    tracks: HashMap<String, Track>,
}

impl Gate {
    pub fn new(mode: Mode) -> Gate {
        Gate { mode, tracks: HashMap::new() }
    }

    /// How much of record `id`, now `text`, is to show; None to wait. `steady`: later text does
    /// not put off showing all, for a text that may never pause or reach a paragraph's end.
    pub fn pass(&mut self, id: &str, text: &str, steady: bool, now: Instant) -> Option<usize> {
        if self.mode == Mode::Turn {
            return None;
        }
        if !self.tracks.contains_key(id) {
            self.tracks.insert(id.to_owned(), Track { scan: Scan::default(), shown: 0, at: None, due: None });
        }
        let track = self.tracks.get_mut(id)?;
        if text.len() < track.shown || !text.is_char_boundary(track.scan.line) {
            // Written anew.
            (track.scan, track.shown) = (Scan::default(), 0);
        }
        let waits = track.at.is_some_and(|at| now - at < EVERY);
        if !waits {
            track.scan.advance(text);
            let ready = track.scan.ready(text);
            if ready > track.shown {
                (track.shown, track.at) = (ready, Some(now));
                track.due = (ready < text.len()).then(|| now + IDLE);
                return Some(ready);
            }
        }
        track.due = (text.len() > track.shown).then(|| track.due.filter(|_| steady).unwrap_or(now + IDLE));
        None
    }

    /// Record `id` is written.
    pub fn forget(&mut self, id: &str) {
        self.tracks.remove(id);
    }

    /// When held text next shows by itself.
    pub fn next_due(&self) -> Option<Instant> {
        self.tracks.values().filter_map(|track| track.due).min()
    }

    /// The records whose held text shows now, as `length` says how long each is.
    pub fn take_due(&mut self, now: Instant, length: impl Fn(&str) -> usize) -> Vec<String> {
        let mut due = Vec::new();
        for (id, track) in self.tracks.iter_mut().filter(|(_, track)| track.due.is_some_and(|due| due <= now)) {
            (track.shown, track.at, track.due) = (length(id), Some(now), None);
            due.push(id.clone());
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(text: &str) -> &str {
        let mut scan = Scan::default();
        // As it streams: a cut may never move back.
        let mut last = 0;
        for end in (1..=text.len()).filter(|end| text.is_char_boundary(*end)) {
            scan.advance(&text[..end]);
            let ready = scan.ready(&text[..end]);
            assert!(ready >= last, "{:?}", &text[..end]);
            last = ready;
        }
        &text[..last]
    }

    #[test]
    fn text_is_cut_between_blocks() {
        assert_eq!(ready("Một đoạn\nchưa hết"), "");
        assert_eq!(ready("Một\n\nHai"), "Một\n\n");
        assert_eq!(ready("a\n\n```rs\nlet a;\n\nlet b;"), "a\n\n", "a fence shows whole");
        assert_eq!(ready("```rs\nlet a;\n```\nnext"), "```rs\nlet a;\n```\n");
        assert_eq!(ready("```npm test``` runs\n\nx"), "```npm test``` runs\n\n");
        assert_eq!(ready("- one\n- two"), "- one\n");
        assert_eq!(ready("- one\n- "), "", "maybe a rule or a dash");
        assert_eq!(ready("- ```\n  code\n\n  more\nout\n\nx"), "- ```\n  code\n\n  more\nout\n\n", "ends with its item");
        assert_eq!(ready("a\n\n## Title\n\nText"), "a\n\n", "a title waits for its text");
        assert_eq!(ready("a\n\n**Title**\n\nText\n\n"), "a\n\n**Title**\n\nText\n\n");
        assert_eq!(ready("a\r\n\r\nb"), "a\r\n\r\n");
    }

    #[test]
    fn held_text_shows_after_a_pause() {
        let mut gate = Gate::new(Mode::Paragraph);
        let start = Instant::now();
        assert_eq!(gate.pass("m", "", false, start), None);
        assert_eq!(gate.next_due(), None, "nothing is held");
        assert_eq!(gate.pass("m", "a\n\nb", false, start), Some(3));
        assert_eq!(gate.pass("m", "a\n\nb\n\nc", false, start + EVERY / 2), None, "too soon");
        let due = gate.next_due().unwrap();
        assert_eq!(due, start + EVERY / 2 + IDLE);
        assert_eq!(gate.take_due(due - EVERY, |_| 7), Vec::<String>::new());
        assert_eq!(gate.take_due(due, |_| 7), ["m"]);
        assert_eq!(gate.next_due(), None);
        assert_eq!(gate.pass("m", "a\n\nb\n\nc", false, due + EVERY), None, "never less than was shown");
        gate.pass("m", "a\n\nb\n\ncd", true, due + EVERY);
        gate.pass("m", "a\n\nb\n\ncde", true, due + EVERY * 2);
        assert_eq!(gate.next_due(), Some(due + EVERY + IDLE), "a steady one keeps its time");
        gate.forget("m");
        assert_eq!(gate.next_due(), None);
        assert_eq!(Gate::new(Mode::Turn).pass("m", "a\n\nb", false, start), None);
    }
}
