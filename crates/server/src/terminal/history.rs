//! A terminal's text as kept for replay: PTY bytes decoded to text, queries taken out, and a
//! bounded tail cut at line starts.

/// A terminal keeps at most this much text for replay. The UI keeps 512 KiB.
pub const HISTORY_BYTES: usize = 1024 * 1024;
/// An escape sequence longer than this is dropped from history rather than held.
const MAX_SEQUENCE: usize = 4096;

/// Decodes UTF-8 that arrives in pieces: a code point cut at the end waits for the next piece;
/// invalid bytes become U+FFFD.
#[derive(Default)]
pub struct Utf8 {
    carry: Vec<u8>,
}

impl Utf8 {
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        let mut input = std::mem::take(&mut self.carry);
        input.extend_from_slice(bytes);
        let mut out = String::with_capacity(input.len());
        let mut rest = &input[..];
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    // SAFETY: `valid_up_to` bytes are valid UTF-8.
                    out.push_str(unsafe { std::str::from_utf8_unchecked(valid) });
                    match error.error_len() {
                        Some(len) => {
                            out.push('\u{fffd}');
                            rest = &after[len..];
                        }
                        None => {
                            self.carry = after.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }
}

/// Whether replaying the CSI `ESC [ body final` would make the terminal reply.
fn strip_csi(body: &str, last: char) -> bool {
    let only = |allowed: &str| body.chars().all(|c| c.is_ascii_digit() || allowed.contains(c));
    match last {
        'n' => true,
        'R' => only(";?"),
        'c' => only(">=;?"),
        // DECRQM: the `$` keeps setters.
        'p' | 'y' => body.strip_suffix('$').is_some_and(|b| b.chars().all(|c| c.is_ascii_digit() || ";?".contains(c))),
        // XTVERSION; DECSCUSR (`SP q`) stays.
        'q' => body.strip_prefix('>').is_some_and(|b| b.chars().all(|c| c.is_ascii_digit() || c == ';')),
        // Kitty keyboard query; restore-cursor (bare `u`) stays.
        'u' => body.starts_with('?'),
        _ => false,
    }
}

/// DECRQSS and XTGETTCAP.
fn strip_dcs(content: &str) -> bool {
    let content = content.strip_prefix(['0', '1']).unwrap_or(content);
    let mut chars = content.chars();
    matches!((chars.next(), chars.next()), (Some('$' | '+'), Some('q' | 'r')))
}

/// Colour queries of OSC 10/11/12, and palette queries of OSC 4.
fn strip_osc(content: &str) -> bool {
    if let Some((code, value)) = content.split_once(';') {
        if matches!(code, "10" | "11" | "12") && value.starts_with('?') {
            return true;
        }
        if code == "4" {
            let pairs: Vec<&str> = value.split(';').filter(|f| !f.is_empty()).collect();
            return pairs.len() > 1 && pairs.iter().enumerate().all(|(at, field)| at % 2 == 0 || *field == "?");
        }
    }
    false
}

/// What follows `ESC` at `text[at..]`: the sequence's length, and whether history drops it.
/// None when the text ends before the sequence does.
fn sequence(text: &str, at: usize) -> Option<(usize, bool)> {
    let bytes = text.as_bytes();
    let kind = *bytes.get(at + 1)?;
    match kind {
        b'[' => {
            let end = bytes[at + 2..].iter().position(|b| (0x40..=0x7e).contains(b))? + at + 2;
            let body = &text[at + 2..end];
            Some((end + 1 - at, strip_csi(body, bytes[end] as char)))
        }
        b']' | b'P' | b'_' | b'^' => {
            // A string ends with BEL (OSC only) or ST (`ESC \`).
            let rest = &bytes[at + 2..];
            let (content_end, len) = rest.iter().enumerate().find_map(|(i, b)| match b {
                0x07 if kind == b']' => Some((i, 1)),
                0x1b if rest.get(i + 1) == Some(&b'\\') => Some((i, 2)),
                _ => None,
            })?;
            let content = &text[at + 2..at + 2 + content_end];
            let strip = match kind {
                b']' => strip_osc(content),
                b'P' => strip_dcs(content),
                _ => false,
            };
            Some((2 + content_end + len, strip))
        }
        // Two-byte sequences, and `ESC ( B` style charset picks.
        b'(' | b')' | b'*' | b'+' | b'#' | b'%' => bytes.get(at + 2).map(|_| (3, false)),
        _ => Some((2, false)),
    }
}

/// Text for replay from live output: queries removed, and a sequence cut at the end of one
/// piece held until the next completes it.
#[derive(Default)]
pub struct Sanitizer {
    pending: String,
}

impl Sanitizer {
    pub fn push(&mut self, data: &str) -> String {
        let text = if self.pending.is_empty() { data.to_owned() } else { std::mem::take(&mut self.pending) + data };
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        while let Some(found) = text[from..].find('\u{1b}') {
            let at = from + found;
            out.push_str(&text[from..at]);
            match sequence(&text, at) {
                Some((len, strip)) => {
                    if !strip {
                        out.push_str(&text[at..at + len]);
                    }
                    from = at + len;
                }
                None => {
                    if text.len() - at <= MAX_SEQUENCE {
                        self.pending = text[at..].to_owned();
                    }
                    return out;
                }
            }
        }
        out.push_str(&text[from..]);
        out
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// The last `max` bytes of `text`, starting at a line start when one is in reach so the cut is
/// outside any escape sequence; else at a character boundary.
pub fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut cut = text.len() - max;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    match text[cut..].find('\n') {
        Some(newline) => &text[cut + newline + 1..],
        None => &text[cut..],
    }
}

/// A terminal's replay text, bounded by [`HISTORY_BYTES`].
#[derive(Default)]
pub struct History {
    text: String,
}

impl History {
    pub fn from_text(text: &str) -> History {
        History { text: tail(text, HISTORY_BYTES).to_owned() }
    }

    pub fn push(&mut self, text: &str) {
        self.text.push_str(text);
        // Trimmed to three quarters, so a long stream does not move the text on every piece.
        if self.text.len() > HISTORY_BYTES {
            let keep = tail(&self.text, HISTORY_BYTES * 3 / 4).len();
            self.text.drain(..self.text.len() - keep);
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
    }
}

/// Whether the text leaves the terminal on the alternate screen.
fn in_alternate_screen(text: &str) -> bool {
    let last = |modes: &[&str], end: char| modes.iter().filter_map(|m| text.rfind(&format!("\u{1b}[?{m}{end}"))).max();
    let modes = ["1049", "1047", "47"];
    match (last(&modes, 'h'), last(&modes, 'l')) {
        (Some(on), Some(off)) => on > off,
        (on, _) => on.is_some(),
    }
}

/// History of an earlier run shown above a new shell: whatever modes its programs left on (the
/// alternate screen, mouse reports, bracketed paste, kitty keys, colours) are switched off so
/// the new shell starts from a plain terminal.
pub fn inherited(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = text.to_owned();
    if in_alternate_screen(text) {
        out.push_str("\u{1b}[?1049l");
    }
    out.push_str("\u{1b}[0m\u{1b}[?2004l\u{1b}[?1000l\u{1b}[?1002l\u{1b}[?1003l\u{1b}[?1006l\u{1b}[?25h\u{1b}[<100u");
    if !out.ends_with('\n') {
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_points_cut_between_pieces_are_joined() {
        let mut utf8 = Utf8::default();
        let bytes = "xin chào".as_bytes();
        let (a, b) = bytes.split_at(7); // inside "à"
        assert_eq!(utf8.decode(a) + &utf8.decode(b), "xin chào");
        assert_eq!(utf8.decode(&[b'a', 0xff, b'b']), "a\u{fffd}b");
    }

    #[test]
    fn replay_leaves_out_queries_and_keeps_the_rest() {
        let mut s = Sanitizer::default();
        let out = s.push("a\u{1b}[6nb\u{1b}[>c\u{1b}[31mred\u{1b}[0m\u{1b}]11;?\u{7}\u{1b}]0;title\u{7}\u{1b}P$qm\u{1b}\\\u{1b}[?u\u{1b}[2 q");
        assert_eq!(out, "ab\u{1b}[31mred\u{1b}[0m\u{1b}]0;title\u{7}\u{1b}[2 q");
        // A query split across pieces is still recognised.
        assert_eq!(s.push("x\u{1b}["), "x");
        assert_eq!(s.push("c y"), " y");
        assert_eq!(s.push("\u{1b}]4;1;?;2;?\u{1b}\\z"), "z");
    }

    #[test]
    fn the_tail_starts_at_a_line() {
        assert_eq!(tail("one\ntwo\nthree", 9), "three");
        assert_eq!(tail("short", 10), "short");
        assert_eq!(tail("ààààà", 3), "à");
        let mut history = History::default();
        let line = "x".repeat(1023) + "\n";
        for _ in 0..1100 {
            history.push(&line);
        }
        assert!(history.text().len() <= HISTORY_BYTES && history.text().starts_with('x'));
    }

    #[test]
    fn an_earlier_run_ends_on_a_plain_screen() {
        let vim = inherited("$ vim\r\n\u{1b}[?1049h\u{1b}[?1000hediting");
        assert!(vim.contains("editing\u{1b}[?1049l\u{1b}[0m") && vim.ends_with("\r\n"));
        assert!(!inherited("$ ls\r\n\u{1b}[?1049h\u{1b}[?1049l").contains("[?1049l\u{1b}[0m\u{1b}[?1049l"));
        assert_eq!(inherited(""), "");
    }
}
