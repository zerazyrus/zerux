//! The size of an image, read from its header (rotated photos included), so the chat keeps room for
//! it before it loads; and the PNG inside an `.icns`.

use serde_json::{Value, json};

/// Room for several 64 KiB JPEG metadata segments before the size.
pub const HEADER_BYTES: usize = 256 * 1024;

type Size = (u32, u32);

fn number(bytes: &[u8], at: usize, len: usize, little: bool) -> Option<u32> {
    let part = bytes.get(at..at.checked_add(len)?)?;
    let fold = |all: u32, byte: &u8| (all << 8) | u32::from(*byte);
    Some(if little { part.iter().rev().fold(0, fold) } else { part.iter().fold(0, fold) })
}

fn big(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    number(bytes, at, len, false)
}

fn little(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    number(bytes, at, len, true)
}

pub fn size(bytes: &[u8]) -> Option<Size> {
    let size = png(bytes).or_else(|| gif(bytes)).or_else(|| webp(bytes)).or_else(|| jpeg(bytes))?;
    (size.0 > 0 && size.1 > 0).then_some(size)
}

pub fn wire(size: Size) -> Value {
    json!({ "width": size.0, "height": size.1 })
}

fn png(bytes: &[u8]) -> Option<Size> {
    if !bytes.starts_with(b"\x89PNG") || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let size = (big(bytes, 16, 4)?, big(bytes, 20, 4)?);
    let mut offset = 8;
    while let (Some(length), Some(kind)) = (big(bytes, offset, 4), bytes.get(offset + 4..offset + 8)) {
        let end = offset + 12 + length as usize;
        if end > bytes.len() || kind == b"IDAT" {
            break;
        }
        if kind == b"eXIf" {
            return Some(if tiff_turns(&bytes[offset + 8..end - 4]) { (size.1, size.0) } else { size });
        }
        offset = end;
    }
    Some(size)
}

fn gif(bytes: &[u8]) -> Option<Size> {
    if !bytes.starts_with(b"GIF8") {
        return None;
    }
    Some((little(bytes, 6, 2)?, little(bytes, 8, 2)?))
}

fn webp(bytes: &[u8]) -> Option<Size> {
    if !bytes.starts_with(b"RIFF") || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    match bytes.get(12..16)? {
        b"VP8 " => Some((little(bytes, 26, 2)? & 0x3fff, little(bytes, 28, 2)? & 0x3fff)),
        b"VP8L" => {
            let packed = little(bytes, 21, 4)?;
            Some(((packed & 0x3fff) + 1, ((packed >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((little(bytes, 24, 3)? + 1, little(bytes, 27, 3)? + 1)),
        _ => None,
    }
}

fn jpeg(bytes: &[u8]) -> Option<Size> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let (mut offset, mut turned, mut frame) = (2, None, None);
    while offset + 9 <= bytes.len() && bytes[offset] == 0xff {
        let marker = bytes[offset + 1];
        match marker {
            0xff => {
                offset += 1;
                continue;
            }
            // The markers of a frame header, without the tables that sit between them.
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) && frame.is_none() => {
                frame = Some((big(bytes, offset + 7, 2)?, big(bytes, offset + 5, 2)?));
            }
            0xd9 | 0xda => break,
            // These stand alone, without a length.
            0x01 | 0xd0..=0xd7 => {
                offset += 2;
                continue;
            }
            _ => {}
        }
        let length = big(bytes, offset + 2, 2)? as usize;
        if length < 2 {
            break;
        }
        let end = offset + 2 + length;
        if marker == 0xe1 && turned != Some(true) {
            let segment = &bytes[(offset + 4).min(bytes.len())..end.min(bytes.len())];
            turned = segment.strip_prefix(b"Exif").and_then(|exif| exif.get(2..)).map(tiff_turns);
        }
        offset = end;
    }
    let (width, height) = frame?;
    Some(if turned == Some(true) { (height, width) } else { (width, height) })
}

/// Whether the EXIF orientation shows the image on its side.
fn tiff_turns(tiff: &[u8]) -> bool {
    let little = match tiff.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return false,
    };
    let read = |at: usize, len: usize| number(tiff, at, len, little);
    let Some((ifd, entries)) = read(4, 4).and_then(|ifd| Some((ifd as usize, read(ifd as usize, 2)?))) else { return false };
    let orientation = (0..entries as usize).map(|index| ifd + 2 + index * 12).take_while(|at| at + 12 <= tiff.len()).find(|at| read(*at, 2) == Some(0x0112));
    orientation.and_then(|at| read(at + 8, 2)).is_some_and(|value| (5..=8).contains(&value))
}

/// Browsers cannot draw `.icns`: its smallest PNG at least `min` wide, else its widest.
pub fn icns_png(bytes: &[u8], min: u32) -> Option<&[u8]> {
    if !bytes.starts_with(b"icns") {
        return None;
    }
    let end = (big(bytes, 4, 4)? as usize).min(bytes.len());
    let mut best: Option<(&[u8], u32)> = None;
    let mut offset = 8;
    while offset + 8 <= end {
        let length = big(bytes, offset + 4, 4)? as usize;
        if length < 8 || offset + length > end {
            break;
        }
        let entry = &bytes[offset + 8..offset + length];
        offset += length;
        let Some((width, _)) = png(entry) else { continue };
        let better = best.is_none_or(|(_, best)| if best < min { width > best } else { width >= min && width < best });
        if better {
            best = Some((entry, width));
        }
    }
    best.map(|(entry, _)| entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_of(width: u32, height: u32, extra: &[u8]) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend(extra);
        bytes
    }

    /// An EXIF block of one entry, the orientation.
    fn exif(orientation: u8) -> Vec<u8> {
        [&b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0"[..], &[orientation, 0, 0]].concat()
    }

    #[test]
    fn sizes_come_from_the_header() {
        assert_eq!(size(&png_of(640, 480, b"")), Some((640, 480)));
        let turned = [&(exif(6).len() as u32).to_be_bytes()[..], b"eXIf", &exif(6), &[0; 4]].concat();
        assert_eq!(size(&png_of(640, 480, &turned)), Some((480, 640)));
        assert_eq!(size(b"GIF89a\x10\x00\x20\x00"), Some((16, 32)));
        let vp8x = [&b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0"[..], &[0x0f, 0, 0, 0x1f, 0, 0]].concat();
        assert_eq!(size(&vp8x), Some((16, 32)));
        assert_eq!((size(b""), size(b"\x89PNG"), size(&png_of(0, 4, b""))), (None, None, None));
    }

    #[test]
    fn a_photo_on_its_side_swaps_width_and_height() {
        let photo = |orientation: u8| {
            let app1 = [&b"Exif\0\0"[..], &exif(orientation)].concat();
            let frame = [0xff, 0xc0, 0, 11, 8, 0, 48, 0, 64, 1, 1, 0x11, 0];
            [&[0xff, 0xd8, 0xff, 0xe1][..], &(app1.len() as u16 + 2).to_be_bytes(), &app1, &frame, &[0xff, 0xd9, 0, 0, 0, 0, 0, 0, 0]].concat()
        };
        assert_eq!((size(&photo(1)), size(&photo(6))), (Some((64, 48)), Some((48, 64))));
    }

    #[test]
    fn an_icns_gives_the_smallest_png_that_is_large_enough() {
        let icns = |widths: &[u32]| {
            let entries: Vec<u8> = widths.iter().map(|w| png_of(*w, *w, b"")).flat_map(|png| [&b"ic07"[..], &(png.len() as u32 + 8).to_be_bytes(), &png].concat()).collect();
            [&b"icns"[..], &(entries.len() as u32 + 8).to_be_bytes(), &entries].concat()
        };
        let width = |widths: &[u32]| icns_png(&icns(widths), 96).and_then(png).map(|size| size.0);
        assert_eq!((width(&[512, 128, 32]), width(&[16, 64]), width(&[])), (Some(128), Some(64), None));
    }
}
