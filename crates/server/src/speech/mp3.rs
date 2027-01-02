//! MP3 as it is made and as it arrives: encoding speech, and telling when each frame plays.

use rusty_mp3::{Mp3Encoder, Mp3EncoderConfig};

/// Samples the encoder's silence puts before the speech, which players keep.
pub const ENCODER_DELAY: f64 = 1057.0;

const RATES: [u32; 9] = [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000];

/// Encodes mono samples as they come.
pub struct Encoder {
    encoder: Mp3Encoder,
    rate: u32,
    started: bool,
}

impl Encoder {
    /// None for a rate MP3 does not have.
    pub fn new(rate: u32) -> Option<Encoder> {
        let bitrate_kbps = if rate > 32_000 { 64 } else { 48 };
        RATES.contains(&rate).then(|| Encoder { encoder: Mp3Encoder::new(Mp3EncoderConfig { bitrate_kbps, vbr_quality: None }), rate, started: false })
    }

    pub fn push(&mut self, pcm: &[i16]) -> Result<Vec<u8>, String> {
        self.encoder.push_pcm_s16(pcm, 1, self.rate).map_err(|error| error.to_string())?;
        Ok(self.encoded())
    }

    pub fn finish(&mut self) -> Vec<u8> {
        self.encoder.finish();
        self.encoded()
    }

    fn encoded(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        while let Ok(packet) = self.encoder.next_packet() {
            // The first one is room for a description of the whole, which a stream never gets.
            if std::mem::replace(&mut self.started, true) {
                bytes.extend(packet);
            }
        }
        bytes
    }
}

const MPEG1_KBPS: [usize; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const MPEG2_KBPS: [usize; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

/// The length of the frame that starts here, in bytes and seconds.
fn frame(bytes: &[u8]) -> Option<(usize, f64)> {
    let [0xff, flags, info, ..] = *bytes else { return None };
    let version = flags >> 3 & 3;
    if flags & 0xe0 != 0xe0 || version == 1 || flags >> 1 & 3 != 1 {
        return None;
    }
    let first = version == 3;
    let kbps = *(if first { &MPEG1_KBPS } else { &MPEG2_KBPS }).get(info as usize >> 4).filter(|kbps| **kbps > 0)?;
    let rate = [44_100, 48_000, 32_000].get(info as usize >> 2 & 3)? / if first { 1 } else if version == 2 { 2 } else { 4 };
    let samples = if first { 1152 } else { 576 };
    Some((samples / 8 * kbps * 1000 / rate + (info as usize >> 1 & 1), samples as f64 / rate as f64))
}

/// How far a stream's frames are, as its bytes arrive.
#[derive(Default)]
pub struct Clock {
    pub seconds: f64,
    /// Bytes looked at, the start of a frame.
    at: usize,
    begun: bool,
}

impl Clock {
    /// The next whole frame: where it starts and ends, and when it plays.
    fn next(&mut self, stream: &[u8]) -> Option<(usize, f64)> {
        if !self.begun {
            let header = stream.first_chunk::<10>()?;
            self.begun = true;
            // A tag with a title and such; its length is four bytes of seven bits.
            if header.starts_with(b"ID3") {
                self.at = header[6..].iter().fold(0, |length, byte| length << 7 | *byte as usize) + 10;
            }
        }
        while self.at + 4 <= stream.len() {
            let Some((length, lasts)) = frame(&stream[self.at..]) else {
                self.at += 1;
                continue;
            };
            if self.at + length > stream.len() {
                return None;
            }
            let found = (self.at, self.seconds);
            self.at += length;
            self.seconds += lasts;
            return Some(found);
        }
        None
    }

    /// Goes on to the end of `stream`, which starts with what was there before.
    pub fn advance(&mut self, stream: &[u8]) {
        while self.next(stream).is_some() {}
    }
}

/// The frame of `stream` that plays at `seconds`: where it is and when it starts. None before the
/// stream is that long.
pub fn frame_at(stream: &[u8], seconds: f64) -> Option<(usize, f64)> {
    let mut clock = Clock::default();
    while let Some(found) = clock.next(stream) {
        if clock.seconds > seconds {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_is_encoded_in_parts_and_its_frames_are_timed() {
        let tone: Vec<i16> = (0..48_000).map(|at| ((at as f64 * 0.1).sin() * 9_000.0) as i16).collect();
        let mut encoder = Encoder::new(24_000).unwrap();
        let mut stream: Vec<u8> = tone.chunks(1_000).flat_map(|part| encoder.push(part).unwrap()).collect();
        let early = stream.len();
        stream.extend(encoder.finish());
        assert!(early * 10 > stream.len() * 9, "most of it is there before the end");
        let mut clock = Clock::default();
        // As it arrives, cut anywhere.
        (0..stream.len()).step_by(77).for_each(|end| clock.advance(&stream[..end]));
        clock.advance(&stream);
        assert!((2.04..2.15).contains(&clock.seconds), "{}", clock.seconds);
        let (at, starts) = frame_at(&stream, 1.0).unwrap();
        assert!(starts <= 1.0 && starts > 0.97 && frame(&stream[at..]).is_some());
        assert_eq!(frame_at(&stream, 0.0), Some((0, 0.0)));
        assert_eq!(frame_at(&stream, 3.0), None);
        assert!(Encoder::new(23_999).is_none());
    }

    #[test]
    fn a_tag_before_the_frames_is_skipped() {
        let mut encoder = Encoder::new(44_100).unwrap();
        let speech = [encoder.push(&[0; 44_100]).unwrap(), encoder.finish()].concat();
        let tagged = [b"ID3\x04\0\0\0\0\x01\x02".as_slice(), &[0xff; 130], &speech].concat();
        assert_eq!(frame_at(&tagged, 0.0), Some((140, 0.0)));
    }
}
