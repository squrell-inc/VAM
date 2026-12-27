//! Finds what is removed from an answer also when the answer is packed or only a part of one
//! (KT-R340 to KT-R346).
//!
//! The redactors look at plain bytes, and at twelve bytes of a secret in a row. So before a
//! request leaves for a website that a secret may go to, [`AskedAnswer::prepare`] asks for packings
//! that can be read and for some more on each side of a part. [`AskedAnswer::clean`] then looks at
//! all of that, and gives the agent what it asked for.

use std::collections::HashMap;
use std::io::Read;

use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use vam_spec::v1::EgressResponse;

/// How much more is asked for on each open side of a part: longer than a secret in any form.
const MARGIN: u64 = 8 * 1024;
/// How far an answer is unpacked.
const MAX_UNPACKED: usize = 64 * 1024 * 1024;
/// How often one answer may be packed.
const MAX_LAYERS: usize = 3;

const ACCEPT_ENCODING: &str = "Accept-Encoding";
/// The headers that ask for a part. Azure's comes first: with both, Azure goes by its own. The last
/// is an old name that some servers still take.
const PART_HEADERS: [&str; 3] = ["x-ms-range", "Range", "Request-Range"];
/// Azure's wish for a checksum of the part. It would be of the larger one, for which Azure may
/// refuse it.
const PART_CHECKSUMS: [&str; 2] = ["x-ms-range-get-content-md5", "x-ms-range-get-content-crc64"];

const UNPACKS_TOO_LARGE: &str = "VAM refused this answer: it unpacks to more than 64 MiB, so it \
     can't be checked for stored secrets. Ask for less, or with `Accept-Encoding: identity`.";
const PART_NOT_READABLE: &str = "VAM refused this answer: the service sent another part than the \
     one asked for, so it can't be checked for stored secrets. Ask for a larger part, or for \
     everything.";
const PACKED_KEY_IN_PART: &str =
    "VAM refused this answer: it is part of a packed text that holds a \
     stored secret. Ask for everything instead of a part.";
const NOTHING_THERE: &str = "The part asked for is not there.";

/// The part that the agent asked for, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// From the first number up to and with the second, or to the end.
    From(u64, Option<u64>),
    /// The last bytes.
    Last(u64),
}

impl Part {
    /// `None` for anything but one part.
    fn parse(value: &str) -> Option<Self> {
        let (unit, range) = value.split_once('=')?;
        if !unit.trim().eq_ignore_ascii_case("bytes") {
            return None;
        }
        let (from, to) = range.trim().split_once('-')?;
        let number = |text: &str| {
            let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| text.parse::<u64>().ok()).flatten()
        };
        match (from, to) {
            ("", last) => number(last).map(Self::Last),
            (from, "") => Some(Self::From(number(from)?, None)),
            (from, to) => {
                let (from, to) = (number(from)?, number(to)?);
                (from <= to).then_some(Self::From(from, Some(to)))
            }
        }
    }

    fn widened(self) -> Self {
        match self {
            Self::From(from, to) => Self::From(
                from.saturating_sub(MARGIN),
                to.map(|to| to.saturating_add(MARGIN)),
            ),
            Self::Last(count) => Self::Last(count.saturating_add(MARGIN)),
        }
    }

    fn header(self) -> String {
        match self {
            Self::From(from, Some(to)) => format!("bytes={from}-{to}"),
            Self::From(from, None) => format!("bytes={from}-"),
            Self::Last(count) => format!("bytes=-{count}"),
        }
    }
}

/// `bytes 0-7/41` of an answer: the first and the last byte, and the length of the whole.
#[derive(Debug, Clone, Copy)]
struct ContentRange {
    first: u64,
    last: u64,
    whole: Option<u64>,
}

impl ContentRange {
    fn parse(value: &str) -> Option<Self> {
        let (unit, rest) = value.trim().split_once(' ')?;
        let (range, whole) = rest.trim().split_once('/')?;
        let (first, last) = range.split_once('-')?;
        let whole = match whole.trim() {
            "*" => None,
            number => Some(number.parse().ok()?),
        };
        let found = Self {
            first: first.trim().parse().ok()?,
            last: last.trim().parse().ok()?,
            whole,
        };
        let fits = found.first <= found.last && whole.is_none_or(|whole| found.last < whole);
        (unit.eq_ignore_ascii_case("bytes") && fits).then_some(found)
    }

    fn header(&self) -> String {
        let whole = self.whole.map_or("*".into(), |whole| whole.to_string());
        format!("bytes {}-{}/{whole}", self.first, self.last)
    }
}

/// What a part of an answer comes to.
enum Cut {
    Part(ContentRange),
    NothingThere,
    NotReadable,
}

/// How the agent asked for an answer, so that its answer can be cleaned.
#[derive(Debug, Clone, Default)]
pub struct AskedAnswer {
    /// A secret may go to the website. Answers of others are not looked into.
    bound: bool,
    part: Option<Part>,
    decided: Vec<&'static str>,
}

impl AskedAnswer {
    /// Changes the headers of a request to a website that a secret may go to. Call it before the
    /// request is signed. `repeated` holds further lines of headers in `headers`.
    ///
    /// Only a request that reads asks for a part: with `PUT`, the same headers say what is written
    /// or erased, and stay as they are.
    pub fn prepare(
        method: &str,
        headers: &mut HashMap<String, String>,
        repeated: &[(String, String)],
    ) -> Self {
        let reads = ["GET", "POST"]
            .iter()
            .any(|one| one.eq_ignore_ascii_case(method.trim()));
        let mut asked = Self {
            bound: true,
            ..Default::default()
        };
        let mut any_part = false;
        for name in PART_HEADERS.into_iter().filter(|_| reads) {
            let lines = lines_of(headers, repeated, name);
            // Rows, as some database services count, are no bytes.
            if !lines.iter().any(|line| counts_bytes(line)) {
                continue;
            }
            remove(headers, name);
            asked.decided.push(name);
            if any_part {
                continue;
            }
            any_part = true;
            // Several parts can't be checked at their edges. Without the header the service sends
            // everything.
            asked.part = match &lines[..] {
                [line] => Part::parse(line),
                _ => None,
            };
            if let Some(part) = asked.part {
                headers.insert(name.to_string(), part.widened().header());
                for checksum in PART_CHECKSUMS {
                    remove(headers, checksum);
                    asked.decided.push(checksum);
                }
            }
        }

        let encodings = lines_of(headers, repeated, ACCEPT_ENCODING);
        if any_part || !encodings.is_empty() {
            asked.decided.push(ACCEPT_ENCODING);
        }
        if any_part {
            ask_for_plain(headers);
        } else if !encodings.is_empty() {
            let readable = encodings
                .iter()
                .flat_map(|line| line.split(','))
                .filter_map(readable_encoding)
                .collect::<Vec<_>>()
                .join(", ");
            ask_for_plain(headers);
            if !readable.is_empty() {
                headers.insert(ACCEPT_ENCODING.to_string(), readable);
            }
        }
        asked
    }

    /// The headers that [`Self::prepare`] wrote or took out. Each leaves at most once.
    pub(crate) fn header_names(&self) -> impl Iterator<Item = String> + '_ {
        self.decided.iter().map(|name| name.to_string())
    }

    /// How many bytes more than the agent asked for can come.
    pub(crate) fn margin(&self) -> usize {
        if self.part.is_some() {
            2 * MARGIN as usize
        } else {
            0
        }
    }

    /// The answer without what `scrub` removes. `scrub` must cover what it finds in the body of a
    /// 206 answer without changing its length.
    pub fn clean(
        &self,
        mut answer: EgressResponse,
        scrub: impl Fn(&mut EgressResponse),
    ) -> EgressResponse {
        let asked_part = self.part.is_some() && answer.status_code == 206;
        if self.bound
            && answer.status_code == 206
            && !asked_part
            && !answer.body.is_empty()
            && is_part_in_bytes(&answer)
        {
            return refusal(502, PART_NOT_READABLE);
        }
        if self.bound {
            let Ok(layers) = unpacked(&answer) else {
                return refusal(502, UNPACKS_TOO_LARGE);
            };
            // From the inside out: what is found furthest in is what a reader gets to.
            for plain in layers.into_iter().rev() {
                let mut copy = EgressResponse {
                    status_code: answer.status_code,
                    body: plain.clone(),
                    ..Default::default()
                };
                scrub(&mut copy);
                if copy.body != plain {
                    // Its positions count in the packed text, which can't be cleaned in place.
                    if asked_part {
                        return refusal(502, PACKED_KEY_IN_PART);
                    }
                    answer.body = copy.body;
                    remove_lines(&mut answer.headers, "content-encoding");
                    body_changed(&mut answer.headers);
                    break;
                }
            }
        }
        scrub(&mut answer);
        match self.part {
            Some(part) if asked_part => cut(answer, part),
            _ => answer,
        }
    }
}

/// Asks for an answer that isn't packed.
fn ask_for_plain(headers: &mut HashMap<String, String>) {
    remove(headers, ACCEPT_ENCODING);
    headers.insert(ACCEPT_ENCODING.to_string(), "identity".to_string());
}

/// One entry of `Accept-Encoding`, written anew when VAM can unpack it. Only a weight is kept of
/// what follows the name.
fn readable_encoding(entry: &str) -> Option<String> {
    let mut words = entry.split(';').map(str::trim);
    let name = words.next()?.to_ascii_lowercase();
    if !["gzip", "x-gzip", "deflate", "identity"].contains(&name.as_str()) {
        return None;
    }
    let weight = words.find_map(|word| {
        let (key, weight) = word.split_once('=')?;
        let weight = weight.trim().parse::<f32>().ok()?;
        (key.trim().eq_ignore_ascii_case("q") && (0.0..=1.0).contains(&weight)).then_some(weight)
    });
    Some(match weight {
        Some(weight) => format!("{name};q={weight:.3}"),
        None => name,
    })
}

/// Whether a server may read it as a range in bytes. Some find `bytes=` anywhere in the text.
fn counts_bytes(value: &str) -> bool {
    value.to_ascii_lowercase().contains("bytes")
}

/// A 206 answer with pieces of a text, not with rows.
fn is_part_in_bytes(answer: &EgressResponse) -> bool {
    answer.headers.iter().any(|(key, value)| {
        let value = value.trim().to_ascii_lowercase();
        is_line_of(key, "content-range") && value.starts_with("bytes")
            || is_line_of(key, "content-type") && value.starts_with("multipart/byteranges")
    })
}

fn lines_of(
    headers: &HashMap<String, String>,
    repeated: &[(String, String)],
    name: &str,
) -> Vec<String> {
    let first = headers.iter().map(|(sent, value)| (sent, value));
    let more = repeated.iter().map(|(sent, value)| (sent, value));
    first
        .chain(more)
        .filter(|(sent, _)| sent.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
        .collect()
}

fn remove(headers: &mut HashMap<String, String>, name: &str) {
    headers.retain(|sent, _| !sent.trim().eq_ignore_ascii_case(name));
}

/// Whether `key` stands for a line of the header `name`. The TLS proxy numbers further lines:
/// `<name> <number>`.
fn is_line_of(key: &str, name: &str) -> bool {
    let key = key.split(' ').next().unwrap_or_default();
    key.eq_ignore_ascii_case(name)
}

fn remove_lines(headers: &mut HashMap<String, String>, name: &str) {
    headers.retain(|key, _| !is_line_of(key, name));
}

/// Takes out the checksums of a body that isn't the one the service sent.
fn body_changed(headers: &mut HashMap<String, String>) {
    for name in ["content-md5", "content-digest", "digest"] {
        remove_lines(headers, name);
    }
}

fn refusal(status_code: u32, text: &str) -> EgressResponse {
    EgressResponse {
        status_code,
        headers: HashMap::from([("content-type".into(), "text/plain; charset=utf-8".into())]),
        body: text.as_bytes().to_vec(),
        error: None,
    }
}

/// The body without its packing, as far as it can be unpacked: one text for each layer, from the
/// outside in. Plain text can look like one more layer, so each of them counts.
fn unpacked(answer: &EgressResponse) -> Result<Vec<Vec<u8>>, TooLarge> {
    let encodings = answer
        .headers
        .iter()
        .filter(|(key, _)| is_line_of(key, "content-encoding"))
        .flat_map(|(_, value)| value.split(','))
        .map(|one| one.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let packed_as = |names: &[&str]| encodings.iter().any(|one| names.contains(&one.as_str()));
    let (gzip, deflate) = (packed_as(&["gzip", "x-gzip"]), packed_as(&["deflate"]));
    let mut layers: Vec<Vec<u8>> = Vec::new();
    if !gzip && !deflate {
        return Ok(layers);
    }
    // The order of the lines is lost in a map, so each layer says by its first bytes what it is.
    for _ in 0..MAX_LAYERS {
        let body = layers.last().unwrap_or(&answer.body).as_slice();
        let next = if body.starts_with(&[0x1f, 0x8b]) {
            read_out(MultiGzDecoder::new(body))?
        } else if deflate {
            let found = read_out(ZlibDecoder::new(body))?;
            if found.is_empty() {
                // Some services leave out the zlib header.
                read_out(DeflateDecoder::new(body))?
            } else {
                found
            }
        } else {
            break;
        };
        if next.is_empty() {
            break;
        }
        layers.push(next);
    }
    Ok(layers)
}

struct TooLarge;

/// Everything up to the end or the first damage.
fn read_out(mut packed: impl Read) -> Result<Vec<u8>, TooLarge> {
    let mut out = Vec::new();
    let mut piece = [0u8; 16 * 1024];
    loop {
        match packed.read(&mut piece) {
            Ok(0) => return Ok(out),
            Ok(count) => out.extend_from_slice(&piece[..count]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Ok(out),
        }
        if out.len() > MAX_UNPACKED {
            return Err(TooLarge);
        }
    }
}

/// The part that the agent asked for, out of the larger one that came.
fn cut(mut answer: EgressResponse, part: Part) -> EgressResponse {
    let range = answer
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-range"))
        .and_then(|(_, value)| ContentRange::parse(value));
    let Some(came) = range else {
        return refusal(502, PART_NOT_READABLE);
    };
    let steps = (answer.body.len() as u64).checked_sub(1);
    if steps != Some(came.last - came.first) {
        return refusal(502, PART_NOT_READABLE);
    }
    let given = match what_was_asked(part, came) {
        Cut::Part(given) => given,
        Cut::NothingThere => {
            let mut nothing = refusal(416, NOTHING_THERE);
            if let Some(whole) = came.whole {
                let range = format!("bytes */{whole}");
                nothing.headers.insert("content-range".into(), range);
            }
            return nothing;
        }
        Cut::NotReadable => return refusal(502, PART_NOT_READABLE),
    };
    answer.body.truncate((given.last - came.first + 1) as usize);
    answer.body.drain(..(given.first - came.first) as usize);
    remove_lines(&mut answer.headers, "content-range");
    let range = given.header();
    answer.headers.insert("content-range".into(), range);
    body_changed(&mut answer.headers);
    answer
}

fn what_was_asked(part: Part, came: ContentRange) -> Cut {
    let end_of_all = came.whole.map(|whole| whole - 1);
    let (first, last) = match part {
        Part::From(first, last) => (first, last),
        // The last bytes: only the length of the whole says which ones they are.
        Part::Last(count) => {
            let Some(whole) = came.whole else {
                return Cut::NotReadable;
            };
            if count == 0 {
                return Cut::NothingThere;
            }
            (whole.saturating_sub(count), None)
        }
    };
    if end_of_all.is_some_and(|end| first > end) {
        return Cut::NothingThere;
    }
    if came.first != first.saturating_sub(MARGIN) {
        return Cut::NotReadable;
    }
    // A service may stop early. What follows its last byte is not known then, so the margin is
    // taken from what came.
    let complete = end_of_all == Some(came.last)
        || last.is_some_and(|last| came.last >= last.saturating_add(MARGIN));
    let seen_to = if complete {
        Some(came.last)
    } else {
        came.last.checked_sub(MARGIN)
    };
    let last = seen_to.map(|seen| last.map_or(seen, |last| last.min(seen)));
    match last {
        Some(last) if first <= last => Cut::Part(ContentRange {
            first,
            last,
            whole: came.whole,
        }),
        _ => Cut::NotReadable,
    }
}

#[cfg(test)]
#[path = "answer_cleaning_tests.rs"]
mod tests;
