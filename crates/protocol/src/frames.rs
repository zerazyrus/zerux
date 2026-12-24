//! Large frames in parts: a client that connects with `?frameParts=1` reads a frame longer than one
//! part as consecutive text frames, each but the last prefixed with `\u{1e}`, and joins them back.

/// Wire size of one part, prefix included.
pub const PART_BYTES: usize = 48 * 1024;
const PREFIX: char = '\u{1e}';

/// Splits `frame` into parts of at most `part_bytes` UTF-8 bytes, filling each part as far as it
/// goes and never cutting inside a character. Every part reserves room for the prefix, the last
/// one included, so a frame stays whole only while it fits beside the prefix.
pub fn split(frame: String, part_bytes: usize) -> Vec<String> {
    let room = part_bytes - PREFIX.len_utf8();
    if frame.len() <= room {
        return vec![frame];
    }
    let mut parts = Vec::with_capacity(frame.len() / room + 1);
    let mut rest = frame.as_str();
    while rest.len() > room {
        let mut cut = room;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let mut part = String::with_capacity(cut + PREFIX.len_utf8());
        part.push(PREFIX);
        part.push_str(&rest[..cut]);
        parts.push(part);
        rest = &rest[cut..];
    }
    parts.push(rest.to_owned());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the client's `joinSocketFrameParts` rebuilds.
    fn join(parts: &[String]) -> String {
        parts.iter().map(|p| p.strip_prefix(PREFIX).unwrap_or(p)).collect()
    }

    #[test]
    fn small_frames_stay_whole() {
        assert_eq!(split("{}".into(), PART_BYTES), ["{}"]);
        let edge = "a".repeat(PART_BYTES - 1);
        assert_eq!(split(edge.clone(), PART_BYTES).len(), 1);
        assert_eq!(split(format!("{edge}a"), PART_BYTES).len(), 2);
    }

    #[test]
    fn parts_fit_and_join_back() {
        let frame = format!("{}é😀{}", "x".repeat(70_000), "ộ".repeat(40_000));
        let parts = split(frame.clone(), PART_BYTES);
        assert!(parts.iter().all(|p| p.len() <= PART_BYTES));
        assert!(parts[..parts.len() - 1].iter().all(|p| p.starts_with(PREFIX)));
        assert!(!parts.last().unwrap().starts_with(PREFIX));
        assert_eq!(join(&parts), frame);
    }
}
