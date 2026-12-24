//! How many pages a PDF has, when it says so plainly. Claude refuses a conversation above 100
//! pages for good, so a PDF whose count is not certain (compressed page trees, revisions) is
//! left for Claude to read from its path.

const MAX_BYTES: usize = 20 * 1024 * 1024;

fn is_delimiter(byte: u8) -> bool {
    byte <= 32 || b"()<>[]{}/%".contains(&byte)
}

fn find(bytes: &[u8], what: &[u8], from: usize) -> Option<usize> {
    bytes.get(from..)?.windows(what.len()).position(|window| window == what).map(|at| from + at)
}

/// After any spaces and comments from `at`.
fn skip_blank(bytes: &[u8], mut at: usize) -> usize {
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            while bytes.get(at).is_some_and(|byte| !matches!(byte, b'\n' | b'\r')) {
                at += 1;
            }
        } else if byte <= 32 {
            at += 1;
        } else {
            break;
        }
    }
    at
}

pub fn pages(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > MAX_BYTES || !bytes.starts_with(b"%PDF-") {
        return None;
    }
    find(&bytes[bytes.len().saturating_sub(1024)..], b"%%EOF", 0)?;
    let (mut pages, mut count, mut catalog, mut tree) = (0, 0, false, false);
    let mut previous: &[u8] = b"";
    let mut at = 0;
    loop {
        at = skip_blank(bytes, at);
        let Some(&byte) = bytes.get(at) else { break };
        if previous == b"/Type" && byte != b'/' {
            return None;
        }
        if previous == b"/Kids" {
            if byte != b'[' {
                return None;
            }
            previous = b"";
        }
        if byte == b'(' {
            let mut depth = 1;
            at += 1;
            while depth > 0 {
                match bytes.get(at)? {
                    b'\\' => at += 1,
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                at += 1;
            }
            previous = b"";
            continue;
        }
        if byte == b'<' {
            at = if bytes.get(at + 1) == Some(&b'<') { at + 2 } else { find(bytes, b">", at + 1)? + 1 };
            previous = b"";
            continue;
        }
        if is_delimiter(byte) && byte != b'/' {
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        while bytes.get(at).is_some_and(|byte| !is_delimiter(*byte)) {
            at += 1;
        }
        let token = &bytes[start..at];
        if token.len() > 64 || token.contains(&b'#') || [&b"/ObjStm"[..], b"/XRef", b"/Encrypt", b"/Prev"].contains(&token) {
            return None;
        }
        if token == b"stream" {
            at = find(bytes, b"endstream", at)? + 9;
            previous = b"";
            continue;
        }
        if previous == b"/Type" {
            pages += u64::from(token == b"/Page");
            catalog |= token == b"/Catalog";
            tree |= token == b"/Pages";
        }
        if previous == b"/Count" {
            // Another number after it makes this a reference, not a count.
            if bytes.get(skip_blank(bytes, at)).is_some_and(|byte| !is_delimiter(*byte)) {
                return None;
            }
            let stated = std::str::from_utf8(token).ok()?.parse::<u64>().ok().filter(|count| (1..1_000_000_000).contains(count))?;
            count = count.max(stated);
        }
        previous = token;
    }
    (catalog && tree && pages > 0 && count == pages).then_some(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_a_plain_page_tree() {
        let pdf = |count: &str| format!("%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count {count} >> endobj\n3 0 obj << /Type /Page /T (a \\) /Type /Page) >> endobj\n4 0 obj << /Type /Page >> stream /Type /Page endstream\n%%EOF");
        assert_eq!(pages(pdf("2").as_bytes()), Some(2));
        for unsure in ["3", "5 0 R", "x"] {
            assert_eq!(pages(pdf(unsure).as_bytes()), None, "{unsure}");
        }
        assert_eq!(pages(pdf("2 /Encrypt 9 0 R").as_bytes()), None);
        assert_eq!((pages(b"%PDF-1.4 ( %%EOF"), pages(b"")), (None, None));
    }
}
