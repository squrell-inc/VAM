//! Finding the names of pieces in what a node wrote about its runs (DS-R426).
//!
//! The records name pieces in many shapes: a digest with or without `sha256:`, in upper or lower
//! case, inside JSON inside JSON, and inside signed envelopes, which hold base64. So nothing here
//! knows a shape: every run of 64 hex digits counts as a name, also in what base64 decodes to. A
//! name too many only keeps a piece.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::Path;

use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::Engine;

const NAME: usize = 64;
/// The shortest base64 that can hold a name: a plain digest has 32 bytes.
const LEAST_BASE64: usize = 43;
/// How often base64 is looked for inside base64.
const DEPTH: usize = 3;

const LENIENT: GeneralPurposeConfig = GeneralPurposeConfig::new()
    .with_decode_padding_mode(DecodePaddingMode::Indifferent)
    .with_decode_allow_trailing_bits(true);
const BASE64: [GeneralPurpose; 2] = [
    GeneralPurpose::new(&base64::alphabet::STANDARD, LENIENT),
    GeneralPurpose::new(&base64::alphabet::URL_SAFE, LENIENT),
];

fn runs(bytes: &[u8], least: usize, of: fn(&u8) -> bool) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(move |b| !of(b))
        .filter(move |run| run.len() >= least)
}

/// Calls `found` with everything in `bytes` that looks like the name of a piece or a file list, in
/// lower case.
pub(super) fn hex_names(bytes: &[u8], found: &mut dyn FnMut(&str)) {
    for run in runs(bytes, NAME, u8::is_ascii_hexdigit) {
        let run = String::from_utf8_lossy(run).to_ascii_lowercase();
        for start in 0..=run.len() - NAME {
            found(&run[start..start + NAME]);
        }
    }
}

/// [`hex_names`], also inside base64.
fn all_names(bytes: &[u8], depth: usize, found: &mut dyn FnMut(&str)) {
    hex_names(bytes, found);
    if depth == 0 {
        return;
    }
    let is_base64 = |b: &u8| b.is_ascii_alphanumeric() || b"+/-_".contains(b);
    for run in runs(bytes, LEAST_BASE64, is_base64) {
        // Something before it may belong to the same run: each of the four starts is tried.
        for start in 0..4 {
            let run = &run[start..];
            // One digit alone at the end says nothing.
            let run = &run[..run.len() - usize::from(run.len() % 4 == 1)];
            let Some(inside) = BASE64.iter().find_map(|b| b.decode(run).ok()) else {
                continue;
            };
            if inside.len() == NAME / 2 {
                let name: String = inside.iter().map(|b| format!("{b:02x}")).collect();
                found(&name);
            }
            // What is no text and no bytes with text in it decodes to noise, which holds no names.
            all_names(&inside, depth - 1, found);
        }
    }
}

/// The names in `wanted` that the records name.
pub(super) struct Search<'a> {
    pub wanted: &'a HashSet<String>,
    pub found: HashSet<String>,
}

impl Search<'_> {
    pub fn look_in(&mut self, bytes: &[u8]) {
        let (wanted, found) = (self.wanted, &mut self.found);
        all_names(bytes, DEPTH, &mut |name| {
            if wanted.contains(name) {
                found.insert(name.to_string());
            }
        });
    }

    /// Looks in every file at or under `path`. One that goes meanwhile is left out; one that can't
    /// be read is an error.
    pub fn look_in_files(&mut self, path: &Path) -> std::io::Result<()> {
        let gone = |e: std::io::Error| match e.kind() {
            ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        };
        // Links are followed: the folder may be one. A circle of them ends in an error.
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            Err(e) => return gone(e),
        };
        if meta.is_dir() {
            for entry in std::fs::read_dir(path)? {
                self.look_in_files(&entry?.path())?;
            }
            return Ok(());
        }
        if !meta.is_file() {
            return Ok(());
        }
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) => return gone(e),
        };
        let mut lines = BufReader::new(file);
        let mut line = Vec::new();
        while lines.read_until(b'\n', &mut line)? > 0 {
            self.look_in(&line);
            line.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(text: &[u8], name: &str) -> bool {
        let wanted = HashSet::from([name.to_string()]);
        let mut search = Search {
            wanted: &wanted,
            found: HashSet::new(),
        };
        search.look_in(text);
        !search.found.is_empty()
    }

    #[test]
    fn a_name_is_found_in_every_shape() {
        let name = vam_storage::sha256_hex(b"a piece");
        let other = vam_storage::sha256_hex(b"another");
        let raw: Vec<u8> = (0..32)
            .map(|n| u8::from_str_radix(&name[n * 2..n * 2 + 2], 16).unwrap())
            .collect();
        let inside = format!("{{\"digest\":\"sha256:{name}\"}}");
        let envelope =
            |b: &GeneralPurpose, text: &[u8]| format!("{{\"c\":\"{}\"}}", b.encode(text));
        let [plain, url] = &BASE64;
        for text in [
            name.clone(),
            name.to_ascii_uppercase(),
            format!("sha256:{name}"),
            format!("ab{name}cd"),
            serde_json::json!({ "a": inside }).to_string(),
            envelope(plain, inside.as_bytes()),
            envelope(url, inside.as_bytes()),
            envelope(plain, envelope(plain, inside.as_bytes()).as_bytes()),
            envelope(plain, &raw),
            format!("x/{}", plain.encode(&inside)),
        ] {
            assert!(finds(text.as_bytes(), &name), "{text}");
            assert!(!finds(text.as_bytes(), &other), "{text}");
        }
        assert!(!finds(&name.as_bytes()[1..], &name));
    }
}
