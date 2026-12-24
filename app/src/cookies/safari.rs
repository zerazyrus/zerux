//! Safari's cookies: `Cookies.binarycookies`, pages of records with offsets into themselves.

use std::path::Path;

use super::sources::is_denied;
use super::{Cookie, Found, Refusal, SameSite};

/// Seconds from 1970 to 2001, where Apple counts from.
const EPOCH: i64 = 978_307_200;
const PAGE_HEADER: usize = 12;
const RECORD_HEADER: usize = 56;

pub fn read(file: &Path) -> Result<Found, Refusal> {
    let bytes = std::fs::read(file).map_err(|e| if is_denied(&e) { Refusal::NeedsFullDiskAccess } else { Refusal::ReadFailed })?;
    parse(&bytes).map(|cookies| Found { cookies, unreadable: Vec::new() }).ok_or(Refusal::ReadFailed)
}

fn big(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn little(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The text at an offset the record names, up to its zero byte.
fn text(record: &[u8], field: usize) -> Option<String> {
    let start = little(record, field).filter(|start| *start >= RECORD_HEADER)?;
    let rest = record.get(start..).filter(|rest| !rest.is_empty())?;
    Some(String::from_utf8_lossy(rest.split(|byte| *byte == 0).next()?).into_owned())
}

/// `None` for a file that contradicts itself: a wrong guess would make up cookies.
fn parse(bytes: &[u8]) -> Option<Vec<Cookie>> {
    if !bytes.starts_with(b"cook") {
        return None;
    }
    let pages = big(bytes, 4)?;
    let mut at = 8 + pages * 4;
    let mut cookies = Vec::new();
    for page in 0..pages {
        let end = at + big(bytes, 8 + page * 4)?;
        read_page(bytes.get(at..end)?, &mut cookies)?;
        at = end;
    }
    // A checksum, then maybe a property list with its length.
    let rest = bytes.len() - at;
    (matches!(rest, 0 | 8) || (rest >= 12 && rest == 12 + big(bytes, at + 8)?)).then_some(cookies)
}

fn read_page(page: &[u8], cookies: &mut Vec<Cookie>) -> Option<()> {
    let count = little(page, 4)?;
    let table = PAGE_HEADER + count * 4;
    if table > page.len() {
        return None;
    }
    let mut records = Vec::with_capacity(count);
    for index in 0..count {
        let start = little(page, 8 + index * 4)?;
        let end = start + little(page, start)?;
        if start < table || end - start < RECORD_HEADER || end > page.len() {
            return None;
        }
        records.push((start, end));
    }
    let mut sorted = records.clone();
    sorted.sort_unstable();
    if sorted.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return None;
    }
    for (start, end) in records {
        let record = &page[start..end];
        let (host, name, path, value) = (text(record, 16)?, text(record, 20)?, text(record, 24)?, text(record, 28)?);
        if host.is_empty() || name.is_empty() {
            continue;
        }
        let flags = little(record, 8)?;
        let expires = f64::from_le_bytes(record[40..48].try_into().ok()?);
        cookies.push(Cookie {
            host,
            name,
            value,
            path: if path.is_empty() { "/".into() } else { path },
            secure: flags & 1 != 0,
            http_only: flags & 4 != 0,
            expires: (expires > 0.0).then(|| expires as i64 + EPOCH),
            // How Safari writes it is not documented; the open kind would be the wider guess.
            same_site: SameSite::Lax,
        });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(host: &str, name: &str) -> Vec<u8> {
        let mut texts = Vec::new();
        let mut offsets = Vec::new();
        for text in [host, name, "/", "value"] {
            offsets.push((RECORD_HEADER + texts.len()) as u32);
            texts.extend(text.bytes().chain([0]));
        }
        let mut out = Vec::new();
        for field in [(RECORD_HEADER + texts.len()) as u32, 0, 5, 0].into_iter().chain(offsets) {
            out.extend(field.to_le_bytes());
        }
        out.extend([0; 8]);
        out.extend(1000.5_f64.to_le_bytes());
        out.extend([0; 8]);
        out.extend(texts);
        out
    }

    fn file(records: &[Vec<u8>]) -> Vec<u8> {
        let mut page = vec![0, 0, 1, 0];
        page.extend((records.len() as u32).to_le_bytes());
        let mut at = PAGE_HEADER + records.len() * 4;
        for record in records {
            page.extend((at as u32).to_le_bytes());
            at += record.len();
        }
        page.extend([0; 4]);
        page.extend(records.concat());
        let mut out = b"cook".to_vec();
        out.extend(1_u32.to_be_bytes());
        out.extend((page.len() as u32).to_be_bytes());
        out.extend(page);
        out.extend([0; 8]);
        out
    }

    #[test]
    fn a_file_is_read_whole_or_not_at_all() {
        let good = file(&[record(".a.com", "one"), record("b.com", "two")]);
        let cookies = parse(&good).unwrap();
        assert_eq!(cookies.len(), 2);
        let expected = Cookie {
            host: ".a.com".into(),
            name: "one".into(),
            value: "value".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: Some(EPOCH + 1000),
            same_site: SameSite::Lax,
        };
        assert_eq!(cookies[0], expected);
        // Every cut that leaves part of a page or of the trailer.
        let cut: Vec<usize> = (0..good.len()).filter(|end| parse(&good[..*end]).is_some()).collect();
        assert_eq!(cut, [good.len() - 8]);
        // Two entries on one record.
        let mut twice = good.clone();
        twice.copy_within(20..24, 24);
        assert_eq!(parse(&twice), None);
    }
}
