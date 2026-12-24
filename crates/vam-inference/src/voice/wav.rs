//! The recording as the app sends it: a WAV file with one channel of 16 kHz, 16-bit sound (VI-R10).

/// The largest body taken.
pub const MAX_BODY_BYTES: usize = 10_000_000;
/// The longest recording: 5 minutes.
pub const MAX_SECONDS: i32 = 300;
/// Bytes of one second of sound: 16,000 samples of 2 bytes.
pub const BYTES_PER_SECOND: usize = 32_000;
/// The largest sound taken: [`MAX_SECONDS`].
pub const MAX_SOUND_BYTES: usize = MAX_SECONDS as usize * BYTES_PER_SECOND;

const SAMPLE_RATE: u32 = 16_000;
const PCM: u16 = 1;
/// A size a streaming writer leaves when it does not know the length yet.
const UNKNOWN_SIZE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavProblem {
    /// Not a WAV of the one kind taken.
    Bad,
    /// A WAV with no sound in it.
    Empty,
    /// Over [`MAX_BODY_BYTES`] or [`MAX_SOUND_BYTES`].
    TooLong,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let part = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(part.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let part = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(part.try_into().ok()?))
}

/// Whether a `fmt ` part says plain PCM, one channel, 16 kHz, 16 bit.
fn is_our_format(fmt: &[u8]) -> bool {
    u16_at(fmt, 0) == Some(PCM)
        && u16_at(fmt, 2) == Some(1)
        && u32_at(fmt, 4) == Some(SAMPLE_RATE)
        && u16_at(fmt, 14) == Some(16)
}

/// The samples of a recording. The RIFF size is not used, parts other than `fmt ` and `data` are
/// skipped, and a `data` size that is 0, unknown or more than the body holds means "to the end".
pub fn sound(body: &[u8]) -> Result<&[u8], WavProblem> {
    if body.len() > MAX_BODY_BYTES {
        return Err(WavProblem::TooLong);
    }
    if body.get(0..4) != Some(b"RIFF") || body.get(8..12) != Some(b"WAVE") {
        return Err(WavProblem::Bad);
    }
    let mut format_ok = false;
    let mut at = 12;
    loop {
        let (Some(id), Some(size)) = (body.get(at..at + 4), u32_at(body, at + 4)) else {
            return Err(WavProblem::Bad);
        };
        let rest = &body[at + 8..];
        let stated = size as usize;
        if id == b"data" {
            if !format_ok {
                return Err(WavProblem::Bad);
            }
            let held = match size {
                0 | UNKNOWN_SIZE => rest,
                _ => rest.get(..stated).unwrap_or(rest),
            };
            // Whole samples only.
            let sound = &held[..held.len() - held.len() % 2];
            return match sound.len() {
                0 => Err(WavProblem::Empty),
                n if n > MAX_SOUND_BYTES => Err(WavProblem::TooLong),
                _ => Ok(sound),
            };
        }
        let Some(part) = rest.get(..stated) else {
            return Err(WavProblem::Bad);
        };
        if id == b"fmt " {
            if !is_our_format(part) {
                return Err(WavProblem::Bad);
            }
            format_ok = true;
        }
        // A part of odd size is followed by one padding byte.
        at += 8 + stated + stated % 2;
    }
}

/// Seconds of a sound, rounded up.
pub fn seconds(sound: &[u8]) -> i32 {
    i32::try_from(sound.len().div_ceil(BYTES_PER_SECOND)).unwrap_or(i32::MAX)
}

/// A new WAV file: a plain 44-byte header and the sound, nothing else of the caller's file (VI-R13).
pub fn file(sound: &[u8]) -> Vec<u8> {
    let size = sound.len() as u32;
    let mut out = Vec::with_capacity(44 + sound.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + size).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&PCM.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(BYTES_PER_SECOND as u32).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(sound);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(id: &[u8; 4], size: u32, bytes: &[u8]) -> Vec<u8> {
        [id.as_slice(), &size.to_le_bytes(), bytes].concat()
    }

    fn format(kind: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&kind.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&rate.to_le_bytes());
        f.extend_from_slice(&[0; 6]);
        f.extend_from_slice(&bits.to_le_bytes());
        part(b"fmt ", 16, &f)
    }

    fn wav(parts: &[Vec<u8>]) -> Vec<u8> {
        // The RIFF size is false on purpose.
        [b"RIFF\x07\0\0\0WAVE".to_vec(), parts.concat()].concat()
    }

    fn ours() -> Vec<u8> {
        format(1, 1, 16_000, 16)
    }

    #[test]
    fn the_sound_is_what_the_body_holds() {
        use WavProblem::{Bad, Empty, TooLong};
        let s = [1u8, 2, 3, 4];
        let list = part(b"LIST", 4, b"INFO");
        let odd = part(b"note", 3, b"abc\0");
        let mut extensible = ours();
        extensible[8] = 0xfe;
        extensible[9] = 0xff;
        let long_format = {
            let mut f = ours();
            f[4] = 18;
            f.extend_from_slice(&[0, 0]);
            f
        };
        type Case<'a> = (&'a str, Vec<u8>, Result<&'a [u8], WavProblem>);
        let cases: Vec<Case> = vec![
            ("plain", wav(&[ours(), part(b"data", 4, &s)]), Ok(&s)),
            (
                "parts before, one of odd size",
                wav(&[list.clone(), ours(), odd, part(b"data", 4, &s)]),
                Ok(&s),
            ),
            (
                "a longer format part",
                wav(&[long_format, part(b"data", 4, &s)]),
                Ok(&s),
            ),
            (
                "a part after the sound is not sound",
                wav(&[ours(), part(b"data", 4, &s), list.clone()]),
                Ok(&s),
            ),
            ("size 0", wav(&[ours(), part(b"data", 0, &s)]), Ok(&s)),
            (
                "size unknown",
                wav(&[ours(), part(b"data", u32::MAX, &s)]),
                Ok(&s),
            ),
            (
                "size over the body",
                wav(&[ours(), part(b"data", 900, &s)]),
                Ok(&s),
            ),
            (
                "odd last byte",
                wav(&[ours(), part(b"data", 0, &[1, 2, 3])]),
                Ok(&s[..2]),
            ),
            (
                "odd stated size",
                wav(&[ours(), part(b"data", 3, &s)]),
                Ok(&s[..2]),
            ),
            (
                "no sound",
                wav(&[ours(), part(b"data", 0, &[])]),
                Err(Empty),
            ),
            (
                "half a sample",
                wav(&[ours(), part(b"data", 1, &[1])]),
                Err(Empty),
            ),
            ("empty body", Vec::new(), Err(Bad)),
            ("not a WAV", b"hello, this is text".to_vec(), Err(Bad)),
            ("no data part", wav(&[ours()]), Err(Bad)),
            ("no format part", wav(&[part(b"data", 4, &s)]), Err(Bad)),
            (
                "format after the sound",
                wav(&[part(b"data", 4, &s), ours()]),
                Err(Bad),
            ),
            (
                "a cut-off format part",
                wav(&[ours()[..14].to_vec()]),
                Err(Bad),
            ),
            (
                "a format part too short",
                wav(&[part(b"fmt ", 4, &[1, 0, 1, 0]), part(b"data", 4, &s)]),
                Err(Bad),
            ),
            (
                "a cut-off part",
                wav(&[ours(), part(b"LIST", 99, b"INFO")]),
                Err(Bad),
            ),
            (
                "a cut-off part header",
                wav(&[ours(), b"dat".to_vec()]),
                Err(Bad),
            ),
            (
                "two channels",
                wav(&[format(1, 2, 16_000, 16), part(b"data", 4, &s)]),
                Err(Bad),
            ),
            (
                "another rate",
                wav(&[format(1, 1, 48_000, 16), part(b"data", 4, &s)]),
                Err(Bad),
            ),
            (
                "8 bit",
                wav(&[format(1, 1, 16_000, 8), part(b"data", 4, &s)]),
                Err(Bad),
            ),
            (
                "not plain PCM",
                wav(&[extensible, part(b"data", 4, &s)]),
                Err(Bad),
            ),
        ];
        for (name, body, want) in &cases {
            assert_eq!(sound(body), *want, "{name}");
        }

        // The exact bounds: 300 seconds pass, one sample more does not.
        for (len, want) in [
            (MAX_SOUND_BYTES, Ok(MAX_SOUND_BYTES)),
            (MAX_SOUND_BYTES + 1, Ok(MAX_SOUND_BYTES)),
            (MAX_SOUND_BYTES + 2, Err(TooLong)),
        ] {
            let body = wav(&[ours(), part(b"data", len as u32, &vec![0; len])]);
            assert_eq!(sound(&body).map(<[u8]>::len), want, "{len}");
        }
        // The body bound counts everything in the file.
        let mut body = wav(&[ours(), part(b"data", 4, &s)]);
        body.resize(MAX_BODY_BYTES, 0);
        assert_eq!(sound(&body), Ok(&s[..]));
        body.push(0);
        assert_eq!(sound(&body), Err(TooLong));
    }

    #[test]
    fn seconds_round_up_and_a_new_file_reads_back() {
        for (bytes, want) in [(2, 1), (32_000, 1), (32_002, 2), (MAX_SOUND_BYTES, 300)] {
            assert_eq!(seconds(&vec![0; bytes]), want, "{bytes}");
        }
        let s = [9u8, 8, 7, 6];
        let made = file(&s);
        assert_eq!(made.len(), 48);
        assert_eq!(sound(&made), Ok(&s[..]));
        assert_eq!(u32_at(&made, 4), Some(40));
        assert_eq!(u32_at(&made, 28), Some(32_000));
        assert_eq!(u16_at(&made, 32), Some(2));
    }
}
