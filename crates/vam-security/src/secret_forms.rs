//! One redactor for every place a secret could reach the guest.
//!
//! A host tool, an MCP or hosted broker and a vendor's response may echo a credential in
//! more shapes than the raw value. [`SecretRedactor`] removes all of these from a byte
//! string, in one pass:
//!
//! - the raw value, whatever its length;
//! - base64 (standard and URL alphabets, padded and not) of the value alone, and of the
//!   value inside a larger blob at each of the three byte alignments (HTTP Basic auth is
//!   `base64("user:" + secret)`), trimmed to the characters the neighbours cannot change;
//! - hex (lower and upper), percent-encoded (reserved bytes only, every byte, `+` for a
//!   space) and JSON-escaped;
//! - any of the above split by whitespace (a line break, a space, a CRLF, base64 wrapped at
//!   76 columns), for needles of [`MIN_PARTIAL_RUN`] bytes or more;
//! - any run of [`MIN_PARTIAL_RUN`] or more consecutive bytes of the raw value (not with
//!   [`SecretRedactor::whole_forms`]).
//!
//! A secret shorter than [`MIN_PARTIAL_RUN`] bytes is redacted whole and in its encoded
//! forms only, and exactly: no whitespace tolerance, no partial run. An encoded form shorter
//! than [`MIN_ENCODED_NEEDLE`] bytes is not searched for if it is base64 or hex (it would
//! match ordinary text); a percent or JSON form is always exact.
//!
//! The redactor works on bytes: a binary artifact is returned intact apart from the
//! redacted runs. Overlapping and touching matches merge into one replacement.
//!
//! Cost: building is linear in the needle bytes (about 30 times the secret's length, plus
//! one 12-byte window per secret byte); a scan is one Aho-Corasick pass, O(text + matches),
//! plus a second pass over a whitespace-stripped copy of the text (4 extra bytes per text
//! byte) only when the text holds whitespace.
//!
//! Not covered: an encoded form's partial runs, reversed, XOR-ed or multiply-encoded
//! values, and compressed text (`vam-network` unpacks an answer first). Nothing here ever prints a secret.
//!
//! [`RedactStream`] gives the same result for a text that arrives in pieces.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};

/// The shortest run of consecutive secret bytes that is redacted on its own.
pub const MIN_PARTIAL_RUN: usize = 12;
/// The text that replaces a redacted run unless the caller picks another.
pub const DEFAULT_REPLACEMENT: &str = "***";
/// An encoded form shorter than this is not searched for.
pub const MIN_ENCODED_NEEDLE: usize = 8;
/// A 12-byte window with fewer distinct bytes than this ("aaaaaaaaaaaa") is not indexed.
const MIN_DISTINCT_BYTES: usize = 4;
/// Windows are taken over at most this many leading bytes of a secret.
const MAX_WINDOW_SPAN: usize = 16 * 1024;

const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn strip_ws(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().copied().filter(|b| !is_ws(*b)).collect()
}

fn base64(data: &[u8], url: bool, pad: bool) -> Vec<u8> {
    let alphabet = if url { URL } else { STD };
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(alphabet[(n >> 18) as usize & 63]);
        out.push(alphabet[(n >> 12) as usize & 63]);
        if chunk.len() > 1 {
            out.push(alphabet[(n >> 6) as usize & 63]);
        } else if pad {
            out.push(b'=');
        }
        if chunk.len() > 2 {
            out.push(alphabet[n as usize & 63]);
        } else if pad {
            out.push(b'=');
        }
    }
    out
}

/// The base64 text of `username:value` (HTTP Basic, RFC 7617), standard alphabet, padded.
pub fn basic_pair(username: &str, value: &str) -> String {
    let encoded = base64(format!("{username}:{value}").as_bytes(), false, true);
    String::from_utf8(encoded).unwrap_or_default()
}

/// Every base64 spelling of the whole pair: both alphabets, with and without padding, and each one
/// as a service may write it in an address (`%2F`) or in JSON (`\/`).
fn basic_pair_forms(username: &str, value: &str) -> Vec<Vec<u8>> {
    let pair = format!("{username}:{value}");
    let mut forms = Vec::new();
    for url in [false, true] {
        for pad in [true, false] {
            let form = base64(pair.as_bytes(), url, pad);
            for upper in [true, false] {
                forms.push(percent(&form, upper, false, false));
            }
            let text = String::from_utf8_lossy(&form);
            forms.push(text.replace('/', "\\/").into_bytes());
            forms.push(form);
        }
    }
    forms.sort();
    forms.dedup();
    forms
}

fn hex(data: &[u8], upper: bool) -> Vec<u8> {
    let digits: &[u8; 16] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut out = Vec::with_capacity(data.len() * 2);
    for b in data {
        out.push(digits[(b >> 4) as usize]);
        out.push(digits[(b & 15) as usize]);
    }
    out
}

/// Percent-encoding. `all` encodes every byte; otherwise RFC 3986 unreserved bytes stay.
/// `plus_for_space` is the form-encoding of a space.
fn percent(data: &[u8], upper: bool, all: bool, plus_for_space: bool) -> Vec<u8> {
    let digits: &[u8; 16] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut out = Vec::with_capacity(data.len() * 3);
    for &b in data {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if plus_for_space && b == b' ' && !all {
            out.push(b'+');
        } else if unreserved && !all {
            out.push(b);
        } else {
            out.push(b'%');
            out.push(digits[(b >> 4) as usize]);
            out.push(digits[(b & 15) as usize]);
        }
    }
    out
}

/// Every searchable form of `secret` as `(form name, bytes)`. The raw value comes first.
/// Names are for tests and messages; they never carry the value.
pub fn forms_of(secret: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut forms: Vec<(&'static str, Vec<u8>)> = vec![("raw", secret.to_vec())];
    for (name, url) in [("base64", false), ("base64url", true)] {
        for pad in [true, false] {
            forms.push((name, base64(secret, url, pad)));
        }
        // The value inside a larger blob: `k` bytes before it. Characters that mix in the
        // bytes before (the first ceil(8k/6)) or after (the last partial one) are left out.
        for k in 0..3usize {
            let mut blob = vec![0u8; k];
            blob.extend_from_slice(secret);
            let encoded = base64(&blob, url, false);
            let skip = (8 * k).div_ceil(6);
            let end = 8 * (k + secret.len()) / 6;
            if skip < end && end <= encoded.len() {
                forms.push((name, encoded[skip..end].to_vec()));
            }
        }
    }
    forms.push(("hex", hex(secret, false)));
    forms.push(("hex", hex(secret, true)));
    for upper in [true, false] {
        forms.push(("percent", percent(secret, upper, false, false)));
        forms.push(("percent", percent(secret, upper, true, false)));
        if secret.contains(&b' ') {
            forms.push(("percent", percent(secret, upper, false, true)));
        }
    }
    if let Ok(text) = std::str::from_utf8(secret) {
        if let Ok(quoted) = serde_json::to_string(text) {
            if let Some(inner) = quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"')) {
                forms.push(("json", inner.as_bytes().to_vec()));
            }
        }
    }
    let mut seen = HashSet::new();
    forms.retain(|(name, bytes)| {
        // Percent and JSON forms carry `%` or `\` where they differ from the raw value, so
        // even a short one is exact. Base64 and hex of a short value look like ordinary text.
        let exact_form = matches!(*name, "raw" | "json" | "percent");
        let long_enough = exact_form || bytes.len() >= MIN_ENCODED_NEEDLE;
        !bytes.is_empty() && long_enough && seen.insert(bytes.clone())
    });
    forms
}

fn push_windows(bytes: &[u8], out: &mut Vec<Vec<u8>>) {
    if bytes.len() <= MIN_PARTIAL_RUN {
        return;
    }
    let span = bytes.len().min(MAX_WINDOW_SPAN + MIN_PARTIAL_RUN - 1);
    for window in bytes[..span].windows(MIN_PARTIAL_RUN) {
        // A run that starts or ends on whitespace ("Bearer token" cut at the space) would
        // eat the separator of ordinary text next to a match; its neighbours cover the rest.
        if is_ws(window[0]) || is_ws(window[MIN_PARTIAL_RUN - 1]) {
            continue;
        }
        let mut seen = [false; 256];
        let mut distinct = 0;
        for &b in window {
            if !seen[b as usize] {
                seen[b as usize] = true;
                distinct += 1;
            }
        }
        if distinct >= MIN_DISTINCT_BYTES {
            out.push(window.to_vec());
        }
    }
}

fn dedup(mut patterns: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut seen = HashSet::new();
    patterns.retain(|p| !p.is_empty() && seen.insert(p.clone()));
    patterns
}

fn build(patterns: &[Vec<u8>]) -> Option<AhoCorasick> {
    if patterns.is_empty() {
        return None;
    }
    // Overlapping search needs the standard match kind; it reports every needle at every
    // position, so a run longer than a window is covered window by window and merged.
    AhoCorasick::builder()
        .match_kind(MatchKind::Standard)
        .build(patterns)
        .ok()
}

fn merge(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// What is searched for, for one set of secrets. [`SecretRedactor`] and [`StreamPatterns`]
/// both take their patterns from here, so the two cannot drift.
struct Needles {
    /// Matched against the text as it is.
    exact: Vec<Vec<u8>>,
    /// Matched against the text without its whitespace, when the text holds any.
    tolerant: Vec<Vec<u8>>,
    /// The whole forms only (no partial runs).
    whole: Vec<Vec<u8>>,
}

/// `pieces` adds the runs of [`MIN_PARTIAL_RUN`] bytes of each value.
fn needles<S: AsRef<[u8]>>(secrets: &[S], pieces: bool) -> Needles {
    let mut exact: Vec<Vec<u8>> = Vec::new();
    let mut tolerant: Vec<Vec<u8>> = Vec::new();
    let mut whole: Vec<Vec<u8>> = Vec::new();
    for secret in secrets.iter().map(AsRef::as_ref).filter(|s| !s.is_empty()) {
        for (_, needle) in forms_of(secret) {
            let stripped = strip_ws(&needle);
            if stripped.len() >= MIN_PARTIAL_RUN {
                tolerant.push(stripped);
            }
            whole.push(needle.clone());
            exact.push(needle);
        }
        if pieces {
            push_windows(secret, &mut exact);
            push_windows(&strip_ws(secret), &mut tolerant);
        }
    }
    Needles {
        exact: dedup(exact),
        tolerant: dedup(tolerant),
        whole: dedup(whole),
    }
}

/// Removes every form of a set of secrets from text and bytes. See the module docs.
pub struct SecretRedactor {
    exact: Option<AhoCorasick>,
    tolerant: Option<AhoCorasick>,
    /// Whole needles, searched by hand if the automaton could not be built.
    whole: Vec<Vec<u8>>,
    replacement: Vec<u8>,
}

impl SecretRedactor {
    /// A redactor for `secrets` that replaces each run with `***`. Empty values are skipped.
    pub fn new<S: AsRef<[u8]>>(secrets: &[S]) -> Self {
        Self::with_replacement(secrets, DEFAULT_REPLACEMENT)
    }

    pub fn with_replacement<S: AsRef<[u8]>>(secrets: &[S], replacement: &str) -> Self {
        Self::from_needles(needles(secrets, true), replacement)
    }

    /// A redactor that removes the forms of whole values only, never a run of a part. It is for
    /// where the writer of the text may not learn whether a guess is a part of a secret.
    pub fn whole_forms<S: AsRef<[u8]>>(secrets: &[S], replacement: &str) -> Self {
        Self::from_needles(needles(secrets, false), replacement)
    }

    /// A redactor for a password, that also removes the whole base64 text of `username:value`,
    /// however short the password is. The user name alone stays.
    pub fn for_basic(username: &str, value: &str, replacement: &str) -> Self {
        let mut needles = needles(&[value.as_bytes()], true);
        for form in basic_pair_forms(username, value) {
            if form.len() >= MIN_PARTIAL_RUN {
                needles.tolerant.push(form.clone());
            }
            needles.whole.push(form.clone());
            needles.exact.push(form);
        }
        Self::from_needles(needles, replacement)
    }

    fn from_needles(needles: Needles, replacement: &str) -> Self {
        let Needles {
            exact,
            tolerant,
            whole,
        } = needles;
        Self {
            exact: build(&exact),
            tolerant: build(&tolerant),
            whole,
            replacement: replacement.as_bytes().to_vec(),
        }
    }

    /// True when there is nothing to redact (no non-empty secret).
    pub fn is_empty(&self) -> bool {
        self.exact.is_none() && self.whole.is_empty()
    }

    fn ranges(&self, input: &[u8]) -> Vec<(usize, usize)> {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        match &self.exact {
            Some(ac) => {
                ranges.extend(
                    ac.find_overlapping_iter(input)
                        .map(|m| (m.start(), m.end())),
                );
            }
            None => {
                for needle in &self.whole {
                    let mut from = 0;
                    while let Some(at) = find(&input[from..], needle) {
                        ranges.push((from + at, from + at + needle.len()));
                        from += at + 1;
                    }
                }
            }
        }
        if let Some(ac) = &self.tolerant {
            if input.len() <= u32::MAX as usize && input.iter().any(|b| is_ws(*b)) {
                let mut view = Vec::with_capacity(input.len());
                let mut origin: Vec<u32> = Vec::with_capacity(input.len());
                for (at, &b) in input.iter().enumerate() {
                    if !is_ws(b) {
                        view.push(b);
                        origin.push(at as u32);
                    }
                }
                for m in ac.find_overlapping_iter(&view) {
                    ranges.push((origin[m.start()] as usize, origin[m.end() - 1] as usize + 1));
                }
            }
        }
        merge(ranges)
    }

    /// `input` with every redacted run replaced. Borrowed when nothing matched.
    pub fn redact_bytes<'a>(&self, input: &'a [u8]) -> Cow<'a, [u8]> {
        let ranges = self.ranges(input);
        if ranges.is_empty() {
            return Cow::Borrowed(input);
        }
        let mut out = Vec::with_capacity(input.len());
        let mut at = 0;
        for (start, end) in ranges {
            out.extend_from_slice(&input[at..start]);
            out.extend_from_slice(&self.replacement);
            at = end;
        }
        out.extend_from_slice(&input[at..]);
        Cow::Owned(out)
    }

    /// Covers every redacted run with `*`, so that all positions stay.
    pub fn cover_bytes(&self, bytes: &mut [u8]) {
        for (start, end) in self.ranges(bytes) {
            bytes[start..end].fill(b'*');
        }
    }

    /// The byte ranges of `input` that are redacted, in order and apart from each other. A run
    /// that starts or ends inside a multi-byte character takes the whole character.
    pub fn ranges_str(&self, input: &str) -> Vec<(usize, usize)> {
        let widened = self
            .ranges(input.as_bytes())
            .into_iter()
            .map(|(mut start, mut end)| {
                while !input.is_char_boundary(start) {
                    start -= 1;
                }
                while !input.is_char_boundary(end) {
                    end += 1;
                }
                (start, end)
            })
            .collect();
        merge(widened)
    }

    /// [`Self::redact_bytes`] for text. A run that starts or ends inside a multi-byte
    /// character takes the whole character, so the result is valid UTF-8.
    pub fn redact_str<'a>(&self, input: &'a str) -> Cow<'a, str> {
        let ranges = self.ranges_str(input);
        if ranges.is_empty() {
            return Cow::Borrowed(input);
        }
        let mut out = String::with_capacity(input.len());
        let mut at = 0;
        for (start, end) in ranges {
            out.push_str(&input[at..start]);
            out.push_str(&String::from_utf8_lossy(&self.replacement));
            at = end;
        }
        out.push_str(&input[at..]);
        Cow::Owned(out)
    }

    /// The names of the forms of `secret` found in `input`: for tests and messages, never
    /// the bytes.
    pub fn leaked_forms(secret: &[u8], input: &[u8]) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        for (name, needle) in forms_of(secret) {
            if find(input, &needle).is_some() && !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The patterns of one view in sorted order: a trie that is walked, never built. The patterns
/// that start with a prefix are one run of the list, and a longer prefix is a part of that run.
struct Table {
    bytes: Vec<u8>,
    /// `(offset, length)` into `bytes`, in the byte order of the patterns.
    items: Vec<(u32, u32)>,
    /// The patterns that start with byte `b` are `items[first[b]..first[b + 1]]`.
    first: [u32; 257],
}

impl Table {
    fn new(mut patterns: Vec<Vec<u8>>) -> Option<Self> {
        patterns.sort_unstable();
        let total: usize = patterns.iter().map(Vec::len).sum();
        u32::try_from(total).ok()?;
        let mut bytes = Vec::with_capacity(total);
        let mut items = Vec::with_capacity(patterns.len());
        let mut first = [0u32; 257];
        for pattern in patterns {
            // Never empty: `dedup` drops empty patterns.
            first[usize::from(pattern[0]) + 1] += 1;
            items.push((bytes.len() as u32, pattern.len() as u32));
            bytes.extend_from_slice(&pattern);
        }
        for b in 1..first.len() {
            first[b] += first[b - 1];
        }
        Some(Self {
            bytes,
            items,
            first,
        })
    }

    fn len_of(&self, item: u32) -> u32 {
        self.items[item as usize].1
    }

    /// The patterns of `node` whose next byte is `byte`, as `(from, to)`.
    fn child(&self, node: Node, byte: u8) -> Option<(u32, u32)> {
        let (from, to) = if node.depth == 0 {
            let b = usize::from(byte);
            (self.first[b], self.first[b + 1])
        } else {
            let run = &self.items[node.from as usize..node.to as usize];
            let next = |&(at, len): &(u32, u32)| {
                (len > node.depth).then(|| self.bytes[(at + node.depth) as usize])
            };
            let below = run.partition_point(|item| next(item) < Some(byte));
            let upto = below + run[below..].partition_point(|item| next(item) == Some(byte));
            (node.from + below as u32, node.from + upto as u32)
        };
        (from < to).then_some((from, to))
    }
}

/// One prefix of some pattern, reached by the text.
#[derive(Clone, Copy)]
struct Node {
    from: u32,
    to: u32,
    depth: u32,
    /// The node of the longest proper suffix of this prefix that is also a prefix.
    fail: u32,
    /// The length of the longest pattern that ends here (0: none).
    hit: u32,
    /// The length of the longest suffix here that a longer pattern starts with (0: none).
    open: u32,
}

const ROOT: u32 = 0;
/// Nodes a walker keeps before it forgets the ones it is not on (a few MB).
const KEPT_NODES: usize = 64 * 1024;

/// An Aho-Corasick search over a [`Table`] that makes a node, and its fail link, the first
/// time the text reaches it. Linear in the text. Its memory is bounded: past a limit it starts
/// again from the nodes of the prefix it is on.
struct Walker {
    nodes: Vec<Node>,
    next: HashMap<u64, u32>,
    at: u32,
    keep: usize,
    limit: usize,
}

impl Walker {
    fn new(table: &Table) -> Self {
        Self {
            nodes: vec![Node {
                from: 0,
                to: table.items.len() as u32,
                depth: 0,
                fail: ROOT,
                hit: 0,
                open: 0,
            }],
            next: HashMap::new(),
            at: ROOT,
            keep: KEPT_NODES,
            limit: KEPT_NODES,
        }
    }

    fn step(&mut self, table: &Table, byte: u8) -> Node {
        if self.nodes.len() > self.limit {
            self.forget(table);
        }
        self.advance(table, byte)
    }

    /// Drops every node, then reaches the current one again: the first pattern of a node
    /// spells its prefix. The next limit is well above what that takes, so this stays rare.
    fn forget(&mut self, table: &Table) {
        let node = self.node();
        self.nodes.truncate(1);
        self.next.clear();
        self.at = ROOT;
        if node.depth > 0 {
            let from = table.items[node.from as usize].0 as usize;
            for &byte in &table.bytes[from..from + node.depth as usize] {
                self.advance(table, byte);
            }
        }
        self.limit = self.keep.max(4 * self.nodes.len());
    }

    fn advance(&mut self, table: &Table, byte: u8) -> Node {
        let key = |node: u32| (u64::from(node) << 8) | u64::from(byte);
        // Walk down the fail links until the step is known, then make the missing nodes.
        let mut unknown: Vec<(u32, Option<(u32, u32)>)> = Vec::new();
        let mut node = self.at;
        let mut target = loop {
            if let Some(&known) = self.next.get(&key(node)) {
                break known;
            }
            unknown.push((node, table.child(self.nodes[node as usize], byte)));
            if node == ROOT {
                break ROOT;
            }
            node = self.nodes[node as usize].fail;
        };
        for (parent, child) in unknown.into_iter().rev() {
            if let Some((from, to)) = child {
                let depth = self.nodes[parent as usize].depth + 1;
                let fail = if parent == ROOT { ROOT } else { target };
                let below = self.nodes[fail as usize];
                // In sorted order the prefix itself comes first and a longer one last.
                let hit = if table.len_of(from) == depth {
                    depth
                } else {
                    below.hit
                };
                let open = if table.len_of(to - 1) > depth {
                    depth
                } else {
                    below.open
                };
                target = self.nodes.len() as u32;
                self.nodes.push(Node {
                    from,
                    to,
                    depth,
                    fail,
                    hit,
                    open,
                });
            }
            self.next.insert(key(parent), target);
        }
        self.at = target;
        self.nodes[target as usize]
    }

    fn node(&self) -> Node {
        self.nodes[self.at as usize]
    }
}

/// A set of secrets prepared for texts that arrive in pieces ([`RedactStream`]). It holds the
/// values: share it, and never print it.
pub struct StreamPatterns {
    exact: Table,
    tolerant: Table,
    replacement: String,
}

impl StreamPatterns {
    /// The patterns of `secrets`, replaced by `***`. `None` when they are too large to index:
    /// then nothing of a text may be sent.
    pub fn new<S: AsRef<[u8]>>(secrets: &[S]) -> Option<Self> {
        let Needles {
            exact,
            tolerant,
            whole: _,
        } = needles(secrets, true);
        Some(Self {
            exact: Table::new(exact)?,
            tolerant: Table::new(tolerant)?,
            replacement: DEFAULT_REPLACEMENT.to_string(),
        })
    }
}

impl std::fmt::Debug for StreamPatterns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamPatterns").finish_non_exhaustive()
    }
}

/// Adds `[start, end)` to a sorted list of separate ranges. No range in it ends after `end`.
fn add_range(ranges: &mut VecDeque<(usize, usize)>, mut start: usize, end: usize) {
    while let Some(&(from, to)) = ranges.back() {
        if to < start {
            break;
        }
        start = start.min(from);
        ranges.pop_back();
    }
    ranges.push_back((start, end));
}

/// True when one range of the sorted, separate `ranges` holds all of `[start, end)`.
fn covers(ranges: &VecDeque<(usize, usize)>, start: usize, end: usize) -> bool {
    let after = ranges.partition_point(|r| r.0 <= start);
    after > 0 && end <= ranges[after - 1].1
}

/// [`SecretRedactor::redact_str`] for a text that arrives in pieces. However the text is cut,
/// what [`Self::release`] and [`Self::finish`] return, joined, is exactly what `redact_str`
/// gives for the whole text, and nothing returned is ever taken back.
///
/// Held back: the longest end of the text that could still begin a match, in either view; and,
/// until the text holds whitespace, anything from a match that only the whitespace-free view
/// finds (the redactor uses that view only for a text with whitespace).
///
/// Offsets are bytes of the whole text. Each piece costs its own length, whatever came before.
pub struct RedactStream {
    patterns: Arc<StreamPatterns>,
    exact: Walker,
    tolerant: Walker,
    /// The text from `done` on.
    text: String,
    /// Everything before this offset is decided: returned, or under a returned replacement.
    done: usize,
    /// The offsets of the last bytes of the whitespace-free view that a match can still reach.
    origin: VecDeque<usize>,
    /// Ranges to replace, not yet returned.
    certain: VecDeque<(usize, usize)>,
    /// Ranges to replace only if the text turns out to hold whitespace.
    uncertain: VecDeque<(usize, usize)>,
    spaced: bool,
    /// Where the last returned replacement ends: a match that reaches back to it is part of it.
    masked_to: Option<usize>,
}

impl std::fmt::Debug for RedactStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedactStream")
            .field("done", &self.done)
            .field("held", &self.text.len())
            .finish_non_exhaustive()
    }
}

impl RedactStream {
    pub fn new(patterns: Arc<StreamPatterns>) -> Self {
        Self {
            exact: Walker::new(&patterns.exact),
            tolerant: Walker::new(&patterns.tolerant),
            patterns,
            text: String::new(),
            done: 0,
            origin: VecDeque::new(),
            certain: VecDeque::new(),
            uncertain: VecDeque::new(),
            spaced: false,
            masked_to: None,
        }
    }

    /// Takes the next piece of the text. Returns nothing: see [`Self::release`].
    pub fn push(&mut self, piece: &str) {
        let from = self.done + self.text.len();
        self.text.push_str(piece);
        for (i, &byte) in piece.as_bytes().iter().enumerate() {
            let end = from + i + 1;
            let node = self.exact.step(&self.patterns.exact, byte);
            if node.hit > 0 {
                let (start, end) = self.whole_characters(end - node.hit as usize, end);
                add_range(&mut self.certain, start, end);
            }
            if is_ws(byte) {
                if !self.spaced {
                    self.spaced = true;
                    self.confirm_uncertain();
                }
                continue;
            }
            self.origin.push_back(end - 1);
            let node = self.tolerant.step(&self.patterns.tolerant, byte);
            if node.hit > 0 {
                let first = self.origin[self.origin.len() - node.hit as usize];
                let (start, end) = self.whole_characters(first, end);
                if self.spaced {
                    add_range(&mut self.certain, start, end);
                } else if !covers(&self.certain, start, end) {
                    add_range(&mut self.uncertain, start, end);
                }
            }
            while self.origin.len() > node.depth as usize {
                self.origin.pop_front();
            }
        }
    }

    /// The newly clear part of the redacted text, for offsets below `upto` (`usize::MAX`: no
    /// limit). A replacement that starts below `upto` is returned even if it ends after it.
    pub fn release(&mut self, upto: usize) -> String {
        let len = self.done + self.text.len();
        // A match that is not complete yet starts at or after `clear`.
        let mut clear = len - self.exact.node().open as usize;
        let open = self.tolerant.node().open as usize;
        if open > 0 {
            clear = clear.min(self.origin[self.origin.len() - open]);
        }
        while let Some(&(start, end)) = self.uncertain.front() {
            if end <= self.done || covers(&self.certain, start, end) {
                self.uncertain.pop_front();
            } else {
                clear = clear.min(start);
                break;
            }
        }
        self.take(clear, upto)
    }

    /// The rest of the redacted text for offsets below `upto`, when no more text will come.
    pub fn finish(mut self, upto: usize) -> String {
        // Whitespace would already have moved them: without it they are no matches.
        self.uncertain.clear();
        let len = self.done + self.text.len();
        self.take(len, upto)
    }

    /// Widens a range to whole characters, as `redact_str` does. The part before `done` is
    /// decided already and stays as it is.
    fn whole_characters(&self, mut start: usize, mut end: usize) -> (usize, usize) {
        while start > self.done && !self.text.is_char_boundary(start - self.done) {
            start -= 1;
        }
        while end > self.done && !self.text.is_char_boundary(end - self.done) {
            end += 1;
        }
        (start, end)
    }

    fn confirm_uncertain(&mut self) {
        if self.uncertain.is_empty() {
            return;
        }
        let mut all: Vec<(usize, usize)> = self
            .certain
            .drain(..)
            .chain(self.uncertain.drain(..))
            .collect();
        all.sort_unstable();
        self.certain = merge(all).into();
    }

    /// Returns what is decided: text before `clear`, and replacements that start there or before.
    fn take(&mut self, clear: usize, upto: usize) -> String {
        let mut out = String::new();
        while let Some(&(start, end)) = self.certain.front() {
            if end > self.done {
                if self.masked_to.is_some_and(|to| start <= to) {
                    self.drop_to(end);
                    self.masked_to = Some(end);
                } else if start <= clear && start < upto {
                    out.push_str(&self.text[..start - self.done]);
                    out.push_str(&self.patterns.replacement);
                    self.drop_to(end);
                    self.masked_to = Some(end);
                } else {
                    break;
                }
            }
            self.certain.pop_front();
        }
        let mut to = clear.min(upto).min(self.done + self.text.len());
        while to > self.done && !self.text.is_char_boundary(to - self.done) {
            to -= 1;
        }
        if to > self.done {
            out.push_str(&self.text[..to - self.done]);
            self.drop_to(to);
        }
        out
    }

    fn drop_to(&mut self, offset: usize) {
        self.text.drain(..offset - self.done);
        self.done = offset;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    use base64::Engine as _;

    /// A generated value (never a literal credential): letters and digits, plus the bytes
    /// that percent and JSON encodings change.
    fn secret(seed: u64, len: usize) -> String {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let alphabet = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                alphabet[(state % alphabet.len() as u64) as usize] as char
            })
            .collect()
    }

    fn special(seed: u64) -> String {
        format!("tok-{}/+=&\"z", secret(seed, 24))
    }

    /// True when any form, or any 12-byte run, of `value` is still in `text`.
    fn leaks(value: &str, text: &[u8]) -> bool {
        if !SecretRedactor::leaked_forms(value.as_bytes(), text).is_empty() {
            return true;
        }
        value
            .as_bytes()
            .windows(MIN_PARTIAL_RUN)
            .any(|w| find(text, w).is_some())
    }

    fn redacted(value: &str, text: &str) -> String {
        SecretRedactor::new(&[value]).redact_str(text).into_owned()
    }

    #[test]
    fn every_form_is_removed_alone_and_embedded() {
        let value = special(1);
        let hex_lower: String = value.bytes().map(|b| format!("{b:02x}")).collect();
        let encoded: Vec<(&str, String)> = vec![
            ("raw", value.clone()),
            ("base64", STANDARD.encode(&value)),
            ("base64 unpadded", STANDARD_NO_PAD.encode(&value)),
            ("base64url", URL_SAFE.encode(&value)),
            ("base64url unpadded", URL_SAFE_NO_PAD.encode(&value)),
            ("hex lower", hex_lower.clone()),
            ("hex upper", hex_lower.to_uppercase()),
            (
                "percent",
                String::from_utf8(percent(value.as_bytes(), true, false, false)).unwrap(),
            ),
            (
                "percent lower",
                String::from_utf8(percent(value.as_bytes(), false, false, false)).unwrap(),
            ),
            (
                "json",
                serde_json::to_string(&value)
                    .unwrap()
                    .trim_matches('"')
                    .to_string(),
            ),
        ];
        for (form, text) in &encoded {
            let out = redacted(&value, &format!("before {text} after"));
            assert!(!leaks(&value, out.as_bytes()), "form {form} survived");
            assert!(
                out.starts_with("before ") && out.ends_with(" after"),
                "{form}"
            );
            assert!(
                out.contains(DEFAULT_REPLACEMENT),
                "form {form} not replaced"
            );
        }
    }

    #[test]
    fn a_secret_inside_a_larger_base64_blob_is_removed_at_every_alignment() {
        let value = special(2);
        for prefix in ["", "a", "us", "user:", "Basic user:", "x"] {
            for suffix in ["", "!", "tail"] {
                let blob = format!("{prefix}{value}{suffix}");
                for (form, text) in [
                    ("base64", STANDARD.encode(&blob)),
                    ("base64 unpadded", STANDARD_NO_PAD.encode(&blob)),
                    ("base64url", URL_SAFE.encode(&blob)),
                    ("base64url unpadded", URL_SAFE_NO_PAD.encode(&blob)),
                ] {
                    let out = redacted(&value, &format!("Authorization: {text}\n"));
                    // The characters that depend on the neighbours may stay; the ones the
                    // secret alone decides may not. Independent check: any 4-char group
                    // fully inside the secret must be gone.
                    let k = prefix.len();
                    let enc = base64_chars(&blob, form);
                    let skip = (8 * k).div_ceil(6);
                    let end = 8 * (k + value.len()) / 6;
                    let decided = &enc[skip..end];
                    assert!(
                        !out.contains(decided),
                        "form {form} prefix {k} suffix {} survived",
                        suffix.len()
                    );
                }
            }
        }
    }

    fn base64_chars(blob: &str, form: &str) -> String {
        match form {
            "base64" | "base64 unpadded" => STANDARD_NO_PAD.encode(blob),
            _ => URL_SAFE_NO_PAD.encode(blob),
        }
    }

    #[test]
    fn a_secret_split_by_whitespace_is_removed() {
        let value = special(3);
        let mid = value.len() / 2;
        for sep in ["\n", " ", "\r\n", "\t", "  \n  "] {
            let text = format!("x {}{sep}{} y", &value[..mid], &value[mid..]);
            let out = redacted(&value, &text);
            assert!(!leaks(&value, out.as_bytes()), "split by {sep:?} survived");
            assert!(out.starts_with("x ") && out.ends_with(" y"));
        }
    }

    #[test]
    fn base64_wrapped_at_a_column_is_removed() {
        let value = special(4);
        let encoded = STANDARD.encode(format!("user:{value}"));
        let wrapped: Vec<&str> = encoded
            .as_bytes()
            .chunks(10)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        let text = wrapped.join("\n");
        let out = redacted(&value, &text);
        let squeezed: String = out.chars().filter(|c| !c.is_whitespace()).collect();
        let decided = &STANDARD_NO_PAD.encode(format!("user:{value}"))[7..40];
        assert!(!squeezed.contains(decided), "wrapped base64 survived");
    }

    #[test]
    fn a_partial_run_of_twelve_bytes_or_more_is_removed_and_eleven_is_not() {
        let value = secret(5, 40);
        let bytes = value.as_bytes();
        let run15 = &value[7..22];
        let out = redacted(&value, &format!("<{run15}>"));
        assert_eq!(out, "<***>", "a 15-byte run leaves no tail");
        let run12 = &value[0..12];
        assert_eq!(redacted(&value, &format!("<{run12}>")), "<***>");
        let run11 = &value[0..11];
        assert_eq!(
            redacted(&value, &format!("<{run11}>")),
            format!("<{run11}>")
        );
        assert!(bytes.len() >= 40);
    }

    #[test]
    fn a_short_secret_is_handled_exactly() {
        let value = secret(6, 4);
        // Whole value, anywhere, even inside a longer word.
        assert_eq!(redacted(&value, &format!("a{value}b")), "a***b");
        // Not a prefix, not with whitespace in the middle (no tolerance below 12 bytes).
        assert_eq!(redacted(&value, &value[..3]), value[..3]);
        let spaced = format!("{} {}", &value[..2], &value[2..]);
        assert_eq!(redacted(&value, &spaced), spaced);
        // Encoded forms of eight characters or more are still found.
        let b64 = STANDARD.encode(&value);
        assert_eq!(redacted(&value, &format!("[{b64}]")), "[***]");
        let hexed: String = value.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(redacted(&value, &format!("[{hexed}]")), "[***]");
    }

    #[test]
    fn an_eleven_byte_secret_is_whole_only() {
        let value = secret(7, 11);
        assert_eq!(redacted(&value, &format!("x{value}x")), "x***x");
        let half = &value[..8];
        assert_eq!(redacted(&value, half), half);
        let spaced = format!("{}\n{}", &value[..5], &value[5..]);
        assert_eq!(redacted(&value, &spaced), spaced);
    }

    #[test]
    fn ordinary_text_is_untouched() {
        let value = special(8);
        let prose = "The quick brown fox jumps over the lazy dog.\n\
             Authorization: Bearer redacted-by-someone-else\n\
             https://example.com/api/v1/items?id=12345&sort=asc\n\
             {\"name\": \"report\", \"rows\": [1, 2, 3], \"ok\": true}\n\
             fn main() { println!(\"hello\"); }\n";
        assert_eq!(redacted(&value, prose), prose);
        let other = special(9);
        assert_eq!(redacted(&value, &other), other);
        let text = STANDARD.encode(&other);
        assert_eq!(redacted(&value, &text), text);
    }

    #[test]
    fn a_window_of_one_repeated_byte_is_not_indexed_but_the_whole_value_is() {
        let value = format!("{}XYZ!", "a".repeat(20));
        let filler = "a".repeat(30);
        assert_eq!(redacted(&value, &filler), filler);
        assert_eq!(redacted(&value, &format!("<{value}>")), "<***>");
    }

    #[test]
    fn binary_bytes_stay_intact_around_a_redacted_run() {
        let value = secret(10, 30);
        let mut data = vec![0xff, 0x00, 0xfe, 0x80, 0x01];
        data.extend_from_slice(value.as_bytes());
        data.extend_from_slice(&[0xc3, 0x28, 0x00, 0xff]);
        let out = SecretRedactor::new(&[&value])
            .redact_bytes(&data)
            .into_owned();
        let mut want = vec![0xff, 0x00, 0xfe, 0x80, 0x01];
        want.extend_from_slice(b"***");
        want.extend_from_slice(&[0xc3, 0x28, 0x00, 0xff]);
        assert_eq!(out, want);
        // No match: borrowed, the same bytes.
        let clean = [0u8, 1, 2, 255];
        assert!(matches!(
            SecretRedactor::new(&[&value]).redact_bytes(&clean),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn text_stays_valid_utf8_when_a_run_starts_inside_a_character() {
        // U+4E2D (e4 b8 ad) in the secret, U+5E2D (e5 b8 ad) in the text: a window that
        // starts at the shared continuation bytes matches inside the text's character.
        let tail = secret(17, 8);
        let value = format!("\u{4e2d}\u{6587}{tail}");
        let text = format!("\u{5e2d}\u{6587}{tail}x");
        assert_eq!(redacted(&value, &text), "***x");
    }

    #[test]
    fn overlapping_and_touching_matches_become_one_replacement() {
        let a = secret(11, 20);
        let b = secret(12, 20);
        let redactor = SecretRedactor::new(&[&a, &b]);
        assert_eq!(redactor.redact_str(&format!("{a}{b}")), "***");
        assert_eq!(redactor.redact_str(&format!("{a} {b}")), "*** ***");
        let overlap = format!("{}{}", &a[..16], &a[4..]);
        assert_eq!(redactor.redact_str(&overlap), "***");
    }

    #[test]
    fn several_secrets_and_a_custom_replacement() {
        let a = special(13);
        let b = secret(14, 16);
        let redactor = SecretRedactor::with_replacement(&[&a, &b], "{{SECRET}}");
        let text = format!("one {} two {} three", STANDARD.encode(&a), b);
        assert_eq!(
            redactor.redact_str(&text),
            "one {{SECRET}} two {{SECRET}} three"
        );
    }

    #[test]
    fn a_secret_with_a_space_leaves_the_separators_of_the_text_around_it() {
        let a = "Bearer expired-access";
        let b = "Bearer fresh-access";
        let redactor = SecretRedactor::new(&[a, b, "expired-access", "fresh-access"]);
        assert_eq!(
            redactor.redact_str("create_issue expired-access fresh-access"),
            "create_issue *** ***"
        );
    }

    #[test]
    fn no_secret_means_no_change() {
        let none: [&str; 0] = [];
        let redactor = SecretRedactor::new(&none);
        assert!(redactor.is_empty());
        assert_eq!(redactor.redact_str("anything"), "anything");
        let empty = SecretRedactor::new(&[""]);
        assert!(empty.is_empty());
        assert_eq!(empty.redact_str("anything"), "anything");
    }

    #[test]
    fn a_large_secret_and_a_large_text_stay_linear() {
        let value = secret(15, 20 * 1024);
        let line = "bulk-output-line 0123456789abcdef0123456789abcdef\n";
        let mut text = line.repeat(4000);
        text.push_str(&format!("[{value}]"));
        text.push_str(&line.repeat(1000));
        let redactor = SecretRedactor::new(&[&value]);
        let out = redactor.redact_str(&text);
        assert!(!out.contains(&value[..64]));
        assert!(out.contains("[***]"));
        assert!(out.len() < text.len());
    }

    #[test]
    fn forms_of_never_includes_a_form_shorter_than_the_floor() {
        for (name, needle) in forms_of(secret(16, 4).as_bytes()) {
            if matches!(name, "base64" | "base64url" | "hex") {
                assert!(needle.len() >= MIN_ENCODED_NEEDLE, "form {name} too short");
            }
        }
    }

    /// A seeded xorshift generator: the same cases on every run.
    struct Seeded(u64);

    impl Seeded {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n.max(1) as u64) as usize
        }

        fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
            &of[self.below(of.len())]
        }
    }

    /// `text` cut at random character boundaries into pieces of at most `most` characters.
    fn cut<'a>(rng: &mut Seeded, text: &'a str, most: usize) -> Vec<&'a str> {
        let ends: Vec<usize> = text.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
        let mut pieces = Vec::new();
        let (mut from, mut at) = (0, 0);
        while at < ends.len() {
            at = (at + 1 + rng.below(most)).min(ends.len());
            pieces.push(&text[from..ends[at - 1]]);
            from = ends[at - 1];
        }
        pieces
    }

    /// Streams `pieces` and checks every step: what was returned so far is always the start
    /// of `want`, and the end of it is all of `want`. `limits` moves an upper limit about.
    fn check_stream(
        patterns: &Arc<StreamPatterns>,
        pieces: &[&str],
        want: &str,
        mut limits: Option<&mut Seeded>,
        case: &str,
    ) {
        let mut stream = RedactStream::new(patterns.clone());
        // The cases with a limit also forget the walked nodes all the time.
        if limits.is_some() {
            for walker in [&mut stream.exact, &mut stream.tolerant] {
                (walker.keep, walker.limit) = (1, 1);
            }
        }
        let mut got = String::new();
        let (mut len, mut upto) = (0, 0);
        for piece in pieces {
            stream.push(piece);
            len += piece.len();
            let limit = match limits.as_deref_mut() {
                None => usize::MAX,
                Some(rng) => {
                    if rng.below(3) == 0 {
                        upto += rng.below(len - upto + 1);
                    }
                    upto
                }
            };
            got.push_str(&stream.release(limit));
            assert!(
                want.starts_with(&got),
                "{case}: text was returned that has to be taken back\n got {got:?}\nwant {want:?}\npieces {pieces:?}"
            );
        }
        got.push_str(&stream.finish(usize::MAX));
        assert_eq!(got, want, "{case}: pieces {pieces:?}");
    }

    /// Every way `value` can be written that the redactor knows, and near misses.
    fn written(rng: &mut Seeded, value: &str) -> Vec<(&'static str, String)> {
        let mut out: Vec<(&'static str, String)> = forms_of(value.as_bytes())
            .into_iter()
            .filter_map(|(name, bytes)| Some((name, String::from_utf8(bytes).ok()?)))
            .collect();
        // Inside a larger base64 blob, at each alignment and in both alphabets.
        for prefix in ["a", "us", "usr"] {
            let blob = format!("{prefix}{value}!x");
            out.push(("base64 blob", STANDARD.encode(&blob)));
            out.push(("base64url blob", URL_SAFE.encode(&blob)));
        }
        let chars: Vec<char> = value.chars().collect();
        for _ in 0..4 {
            // A part of 8 to 20 characters: around the shortest run that is redacted.
            let len = (8 + rng.below(13)).min(chars.len());
            let from = rng.below(chars.len() - len + 1);
            out.push(("part", chars[from..from + len].iter().collect()));
        }
        // A form split by whitespace, and one that stops short.
        for _ in 0..6 {
            let mut split: Vec<char> = rng.pick(&out).1.chars().collect();
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(split.len() + 1);
                let sep = rng.pick(&[" ", "\n", "\r\n", "\t", "   "]);
                split.splice(at..at, sep.chars());
            }
            out.push(("split", split.into_iter().collect()));
            let near: Vec<char> = rng.pick(&out).1.chars().collect();
            out.push(("short", near[..rng.below(near.len())].iter().collect()));
        }
        // Without its whitespace: a match only for a text that has whitespace elsewhere.
        let squeezed: String = value.chars().filter(|c| !c.is_whitespace()).collect();
        out.push(("squeezed", squeezed));
        // Overlapping itself.
        let half = chars.len() / 2;
        let overlap: String = chars[..chars.len() - 2]
            .iter()
            .chain(&chars[half..])
            .collect();
        out.push(("overlap", overlap));
        out
    }

    /// A few secrets of every shape that changes how matching goes.
    fn secret_set(rng: &mut Seeded) -> Vec<String> {
        let seed = 100 + rng.below(1_000_000) as u64;
        let shapes = [
            secret(seed, 30),
            special(seed + 1),
            format!("Bearer {} {}", secret(seed + 2, 9), secret(seed + 3, 14)),
            format!(
                "\u{4e2d}\u{6587}{}\u{e9}\u{1f511}{}",
                secret(seed + 4, 10),
                secret(seed + 5, 6)
            ),
            secret(seed + 6, 4),
            secret(seed + 7, 11),
            format!("https://{}.example.net", secret(seed + 8, 6)),
            "abcd".repeat(8),
            format!("{}\n{}", secret(seed + 9, 13), secret(seed + 10, 13)),
        ];
        let mut set: Vec<String> = Vec::new();
        for _ in 0..1 + rng.below(4) {
            set.push(rng.pick(&shapes).clone());
        }
        set
    }

    #[test]
    fn any_cut_gives_the_same_masked_text() {
        let mut rng = Seeded(0x5EED_1234_ABCD);
        let plain = [
            "the",
            "a",
            "Bear",
            "er",
            "https://",
            "example",
            "x",
            "0",
            "4e",
            "%",
            "\\",
            "\"",
            "/",
            "+",
            "=",
            "\u{e9}",
            "\u{4e2d}",
            "\u{6587}",
            "\u{5e2d}",
            "\u{1f511}",
            ".",
            "abc",
        ];
        let spaces = [" ", " ", "\n", "\t", "\r\n"];
        let mut seen: HashSet<&'static str> = HashSet::new();
        let mut masked_cases = 0;
        for round in 0..30 {
            let set = secret_set(&mut rng);
            let redactor = SecretRedactor::new(&set);
            let patterns = Arc::new(StreamPatterns::new(&set).unwrap());
            let forms: Vec<(&'static str, String)> = set
                .iter()
                .flat_map(|value| written(&mut rng, value))
                .collect();

            // Every form on its own, in text with and without whitespace.
            for (n, (name, form)) in forms.iter().enumerate() {
                seen.insert(name);
                let text = match n % 4 {
                    0 => format!("see {form} there"),
                    1 => format!("see{form}there"),
                    2 => format!("\u{5e2d}{form}\u{4e2d}"),
                    _ => format!("{form}{} end", rng.pick(&forms).1),
                };
                let want = redactor.redact_str(&text);
                let pieces = cut(&mut rng, &text, 1);
                check_stream(&patterns, &pieces, &want, None, name);
                let pieces = cut(&mut rng, &text, 40);
                check_stream(&patterns, &pieces, &want, None, name);
                // Cut once, inside the form.
                let mut at = rng.below(text.len() + 1);
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                let two = [&text[..at], &text[at..]];
                check_stream(&patterns, &two, &want, None, name);
            }

            // Forms, ordinary text and (sometimes) whitespace, in any order.
            for case in 0..60 {
                let spaced = case % 3 != 0;
                let late_space = case % 6 == 3;
                let mut text = String::new();
                for _ in 0..1 + rng.below(8) {
                    match rng.below(5) {
                        0 | 1 => {
                            let form = &rng.pick(&forms).1;
                            if spaced || !form.contains(char::is_whitespace) {
                                text.push_str(form);
                            }
                        }
                        2 if spaced => text.push_str(rng.pick(&spaces)),
                        _ => text.push_str(rng.pick(&plain)),
                    }
                }
                if late_space {
                    text.push_str(" end");
                }
                let want = redactor.redact_str(&text);
                masked_cases += usize::from(want != text.as_str());
                let label = format!("round {round} case {case}");
                let most = 1 + rng.below(12);
                let pieces = cut(&mut rng, &text, most);
                check_stream(&patterns, &pieces, &want, None, &label);
                let pieces = cut(&mut rng, &text, 1);
                check_stream(&patterns, &pieces, &want, None, &label);
                // With a limit that lags behind, as a held-back part of a reply gives.
                let pieces = cut(&mut rng, &text, most);
                let mut limits = Seeded(rng.0 ^ 0xA5A5);
                check_stream(&patterns, &pieces, &want, Some(&mut limits), &label);
            }
        }
        for form in [
            "raw",
            "base64",
            "base64url",
            "base64 blob",
            "base64url blob",
            "hex",
            "percent",
            "json",
            "part",
            "split",
            "squeezed",
            "overlap",
        ] {
            assert!(seen.contains(form), "no case wrote the form {form}");
        }
        assert!(
            masked_cases > 500,
            "only {masked_cases} cases masked anything"
        );
    }

    #[test]
    fn a_match_that_needs_later_whitespace_waits_for_it() {
        let value = format!("Bearer {}", secret(31, 20));
        let squeezed = value.replace(' ', "");
        let patterns = Arc::new(StreamPatterns::new(&[&value]).unwrap());
        // `Bearer<token>` alone holds no whitespace: the redactor masks only the runs of the
        // token; with whitespace anywhere later it masks the whole of it.
        for tail in ["", "x", " x"] {
            let text = format!("<{squeezed}>{tail}");
            let want = SecretRedactor::new(&[&value])
                .redact_str(&text)
                .into_owned();
            let pieces: Vec<&str> = text.split_inclusive(|_| true).collect();
            check_stream(&patterns, &pieces, &want, None, tail);
        }
    }

    #[test]
    fn a_limit_keeps_the_text_after_it_back_and_masks_across_it() {
        let value = secret(32, 24);
        let patterns = Arc::new(StreamPatterns::new(&[&value]).unwrap());
        let text = format!("say {value} and {value} done");
        let inside = 4 + value.len() / 2;
        let mut stream = RedactStream::new(patterns.clone());
        stream.push(&text);
        // The limit falls inside the first secret: its replacement is returned once.
        assert_eq!(stream.release(inside), "say ***");
        assert_eq!(stream.finish(inside), "");
        let mut stream = RedactStream::new(patterns);
        stream.push(&text);
        // A replacement that would start at the limit is beyond it.
        assert_eq!(stream.release(4), "say ");
        assert_eq!(stream.release(4), "");
        assert_eq!(stream.finish(usize::MAX), "*** and *** done");
    }

    /// Secrets of the usual shapes: provider keys, a header, an address, a password.
    fn typical_secrets() -> Vec<String> {
        vec![
            format!("sk-ant-{}", secret(40, 90)),
            format!("sk-proj-{}", secret(41, 48)),
            format!(
                "Basic {}",
                STANDARD.encode(format!("bot@acme.test:{}", secret(42, 24)))
            ),
            "https://acme.atlassian.net".to_string(),
            format!("xoxb-{}-{}", secret(43, 12), secret(44, 24)),
            "correct horse battery staple".to_string(),
            format!("ghp_{}", secret(45, 36)),
            secret(46, 8),
        ]
    }

    const PROSE: &str = "I looked at the report and found three things. First, the total for \
        March is higher than the sum of its rows, because one refund was counted twice. Second, \
        the basic plan has no entry at all. Third, see the notes at https://example.com/docs and \
        tell me if the battery horse figures are correct; I can fix them today.\n\n\
        | Month | Total |\n|---|---|\n| March | 4,210 |\n\n```sh\ncat report.csv | sort -u\n```\n";

    #[test]
    fn ordinary_text_is_released_promptly() {
        let patterns = Arc::new(StreamPatterns::new(&typical_secrets()).unwrap());
        let mut stream = RedactStream::new(patterns);
        let (mut fed, mut out, mut worst) = (0, 0, 0);
        for c in PROSE.chars().map(String::from) {
            stream.push(&c);
            fed += c.len();
            out += stream.release(usize::MAX).len();
            worst = worst.max(fed - out);
        }
        // `https://` is the start of the stored address; nothing else makes text wait long.
        assert!(worst <= 16, "{worst} bytes of ordinary text were held");
        assert_eq!(out + stream.finish(usize::MAX).len(), PROSE.len());
    }

    #[test]
    fn a_long_reply_in_tiny_pieces_is_not_read_again_and_again() {
        let set = typical_secrets();
        let mut rng = Seeded(77);
        let mut text = String::new();
        while text.len() < 256 * 1024 {
            text.push_str(PROSE);
            text.push_str(rng.pick(&set));
        }
        let want = SecretRedactor::new(&set).redact_str(&text).into_owned();
        let patterns = Arc::new(StreamPatterns::new(&set).unwrap());
        let pieces = cut(&mut rng, &text, 3);
        let mut stream = RedactStream::new(patterns);
        let mut got = String::new();
        let from = std::time::Instant::now();
        for piece in &pieces {
            stream.push(piece);
            got.push_str(&stream.release(usize::MAX));
        }
        got.push_str(&stream.finish(usize::MAX));
        let took = from.elapsed();
        assert_eq!(got, want);
        // Over 100,000 pieces: reading the whole text again for each would take minutes.
        assert!(took.as_secs() < 30, "{} pieces took {took:?}", pieces.len());
        println!("{} pieces, {} bytes: {took:?}", pieces.len(), text.len());
    }

    #[test]
    fn a_stream_of_no_secret_changes_nothing_and_prints_nothing() {
        let none: [&str; 0] = [];
        let patterns = Arc::new(StreamPatterns::new(&none).unwrap());
        let mut stream = RedactStream::new(patterns);
        stream.push("anything \u{4e2d}");
        assert_eq!(stream.release(usize::MAX), "anything \u{4e2d}");
        let value = secret(50, 30);
        let patterns = Arc::new(StreamPatterns::new(&[&value]).unwrap());
        let mut stream = RedactStream::new(patterns.clone());
        stream.push(&value[..20]);
        let shown = format!("{patterns:?} {stream:?}");
        assert!(!shown.contains(&value[..8]), "{shown}");
    }

    /// KT-R115: a service may repeat the pair in an address or in JSON.
    #[test]
    fn a_pair_is_removed_in_its_escaped_spellings_too() {
        // `?>?` gives a pair with `/` and `=`.
        let redactor = SecretRedactor::for_basic("a", "?>?", "***");
        let pair = basic_pair("a", "?>?");
        assert!(pair.contains('/') && pair.contains('='), "{pair}");
        for text in [
            pair.clone(),
            pair.replace('/', "\\/"),
            pair.replace('/', "%2F").replace('=', "%3D"),
            pair.replace('/', "%2f").replace('=', "%3d"),
        ] {
            assert_eq!(
                redactor.redact_str(&format!("got {text}.")),
                "got ***.",
                "{text}"
            );
        }
    }

    /// Whole values only: a part of one, however long, stays.
    #[test]
    fn whole_forms_leave_a_part_and_take_every_form() {
        let secret = "Zk4qWm9tPa2sLd7vXc1e".repeat(2);
        let redactor = SecretRedactor::whole_forms(&[secret.as_bytes()], "***");
        for (form, needle) in forms_of(secret.as_bytes()) {
            let text = String::from_utf8_lossy(&needle).into_owned();
            assert_ne!(redactor.redact_str(&text), text, "{form}");
        }
        let (a, b) = secret.split_at(17);
        assert_eq!(redactor.redact_str(&format!("{a}\n{b}")), "***");
        for part in [&secret[..secret.len() - 1], &secret[1..], &secret[3..15]] {
            assert_eq!(redactor.redact_str(part), part);
        }
    }
}
