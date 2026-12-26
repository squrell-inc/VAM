//! Pieces: locked files of records, written as they are read.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::lists::{FilesPiece, ListedVersion, Piece};
use super::lock::{unlock, LockKey, LockWriter, RecoveryKey};
use super::{hex, unhex, CopyError, FORMAT};
use crate::history_file::build::NewHistory;
use crate::history_file::copy::{checksum_of, CopySink, SummedVersion};
use crate::history_file::{Cause, Version, VersionFacts};
use crate::image_read::valid_component;

/// The largest part of a file in one record.
pub const PART_BYTES: usize = 1024 * 1024;
const MAX_JSON_BYTES: usize = 256 * 1024;
const BLOCK_BYTES: u64 = 4096;

#[derive(Serialize, Deserialize)]
struct Head {
    format: u32,
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionRecord {
    n: u64,
    at_ms: i64,
    cause: String,
    who: String,
    press: Option<String>,
    app_version: Option<String>,
    total_bytes: u64,
    checksum: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRecord {
    path: String,
    from_n: u64,
    size: u64,
    mode: u32,
    gone: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaceRecord {
    path: String,
    idx: u64,
    from_n: u64,
    block: String,
}

#[derive(Serialize, Deserialize)]
struct NameRecord {
    path: String,
    mode: u32,
    size: u64,
}

#[derive(Serialize, Deserialize)]
struct EndRecord {
    counts: BTreeMap<String, u64>,
}

/// Writes the records of one piece, locked.
pub struct PieceWriter<W: Write> {
    out: LockWriter<W>,
    counts: BTreeMap<String, u64>,
}

impl<W: Write> PieceWriter<W> {
    /// Everything of a history after version `from`, up to `to`.
    pub fn history(key: &LockKey, out: W, from: u64, to: u64) -> io::Result<Self> {
        Self::begin(key, out, "history", Some(from), Some(to))
    }

    /// An app's published files.
    pub fn files(key: &LockKey, out: W) -> io::Result<Self> {
        Self::begin(key, out, "files", None, None)
    }

    fn begin(
        key: &LockKey,
        out: W,
        kind: &str,
        from: Option<u64>,
        to: Option<u64>,
    ) -> io::Result<Self> {
        let mut piece = Self {
            out: LockWriter::new(key, out)?,
            counts: BTreeMap::new(),
        };
        let head = Head {
            format: FORMAT,
            kind: kind.to_string(),
            from,
            to,
        };
        piece.record(b'H', &serde_json::to_vec(&head)?)?;
        Ok(piece)
    }

    fn record(&mut self, kind: u8, content: &[u8]) -> io::Result<()> {
        let len = u32::try_from(content.len()).map_err(io::Error::other)?;
        self.out.write_all(&[kind])?;
        self.out.write_all(&len.to_be_bytes())?;
        self.out.write_all(content)
    }

    fn counted(&mut self, kind: u8, content: &[u8]) -> io::Result<()> {
        *self.counts.entry(char::from(kind).to_string()).or_default() += 1;
        self.record(kind, content)
    }

    fn json(&mut self, kind: u8, content: &impl Serialize) -> io::Result<()> {
        self.counted(kind, &serde_json::to_vec(content)?)
    }

    /// One published file.
    pub fn whole_file(&mut self, path: &str, mode: u32, bytes: &[u8]) -> io::Result<()> {
        let name = NameRecord {
            path: path.to_string(),
            mode,
            size: bytes.len() as u64,
        };
        self.json(b'N', &name)?;
        bytes
            .chunks(PART_BYTES)
            .try_for_each(|part| self.counted(b'B', part))
    }

    /// Ends the piece. Without this it can't be opened.
    pub fn finish(mut self) -> io::Result<W> {
        let end = EndRecord {
            counts: std::mem::take(&mut self.counts),
        };
        self.record(b'E', &serde_json::to_vec(&end)?)?;
        self.out.finish()
    }
}

impl<W: Write> CopySink for PieceWriter<W> {
    fn version(&mut self, v: &SummedVersion) -> io::Result<()> {
        let (version, facts) = (&v.version, &v.version.facts);
        let record = VersionRecord {
            n: version.number,
            at_ms: facts.at_ms,
            cause: facts.cause.as_str().to_string(),
            who: facts.who.clone(),
            press: facts.press.clone(),
            app_version: facts.app_version.clone(),
            total_bytes: version.total_bytes,
            checksum: hex(&v.checksum),
        };
        self.json(b'V', &record)
    }

    fn file(&mut self, path: &str, from: u64, state: Option<(u64, u32)>) -> io::Result<()> {
        let (size, mode) = state.unwrap_or_default();
        let record = FileRecord {
            path: path.to_string(),
            from_n: from,
            size,
            mode,
            gone: state.is_none(),
        };
        self.json(b'F', &record)
    }

    fn place(&mut self, path: &str, idx: u64, from: u64, block: &[u8; 32]) -> io::Result<()> {
        let record = PlaceRecord {
            path: path.to_string(),
            idx,
            from_n: from,
            block: hex(block),
        };
        self.json(b'P', &record)
    }

    fn block(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.counted(b'B', bytes)
    }
}

/// Checks a locked file against its list before anything in it is opened, then hands out its
/// records. Answers only when the last record says that all are there.
fn read_records<R: Read + Seek>(
    mut locked: R,
    (bytes, sha256): (u64, &str),
    key: &RecoveryKey,
    kind: &str,
    range: Option<(u64, u64)>,
    take: &mut dyn FnMut(u8, Vec<u8>) -> Result<(), CopyError>,
) -> Result<(), CopyError> {
    const STEP: &str = "read a piece";
    let damaged = || CopyError::Damaged(STEP);
    let mut sum = Sha256::new();
    let read = io::copy(&mut (&mut locked).take(bytes.saturating_add(1)), &mut sum)?;
    if read != bytes || hex(&sum.finalize()) != sha256 {
        return Err(damaged());
    }
    locked.seek(SeekFrom::Start(0))?;
    let mut input = io::BufReader::new(unlock(key, locked)?);
    // A cut or changed locked file shows only here. Which error it is doesn't matter.
    let mut fill = |buf: &mut [u8]| input.read_exact(buf).map_err(|_| damaged());

    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut first = true;
    loop {
        let mut head = [0u8; 5];
        fill(&mut head)?;
        let record = head[0];
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let most = if record == b'B' {
            PART_BYTES
        } else {
            MAX_JSON_BYTES
        };
        if len > most {
            return Err(damaged());
        }
        let mut content = vec![0u8; len];
        fill(&mut content)?;
        if first != (record == b'H') {
            return Err(damaged());
        }
        first = false;
        match record {
            b'H' => {
                let head: Head = parse(&content)?;
                if head.format > FORMAT {
                    return Err(CopyError::NewerFormat {
                        format: head.format,
                        vam_version: String::new(),
                    });
                }
                if head.kind != kind || head.from.zip(head.to) != range {
                    return Err(damaged());
                }
            }
            b'E' => {
                let end: EndRecord = parse(&content)?;
                if end.counts != counts || fill(&mut [0u8]).is_ok() {
                    return Err(damaged());
                }
                return Ok(());
            }
            _ => {
                *counts.entry(char::from(record).to_string()).or_default() += 1;
                take(record, content)?;
            }
        }
    }
}

fn parse<'a, T: Deserialize<'a>>(content: &'a [u8]) -> Result<T, CopyError> {
    serde_json::from_slice(content).map_err(|_| CopyError::Damaged("read a record"))
}

/// Refuses absolute paths, `..`, and names that can't be a plain file on every machine.
pub(super) fn check_path(path: &str) -> Result<(), CopyError> {
    match path.split('/').all(valid_component) {
        true => Ok(()),
        false => Err(CopyError::BadPath),
    }
}

/// A file out of a files piece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedFile {
    pub path: String,
    pub mode: u32,
    pub bytes: Vec<u8>,
}

/// Reads the published files of an app.
pub fn read_files<R: Read + Seek>(
    piece: &FilesPiece,
    locked: R,
    key: &RecoveryKey,
) -> Result<Vec<CopiedFile>, CopyError> {
    let damaged = || CopyError::Damaged("read the files of an app");
    let mut files: Vec<CopiedFile> = Vec::new();
    let mut missing = 0u64;
    let of_list = (piece.bytes, piece.sha256.as_str());
    read_records(locked, of_list, key, "files", None, &mut |kind, content| {
        match kind {
            b'N' if missing == 0 => {
                let name: NameRecord = parse(&content)?;
                check_path(&name.path)?;
                if !matches!(name.mode, 0o644 | 0o755) {
                    return Err(damaged());
                }
                missing = name.size;
                files.push(CopiedFile {
                    path: name.path,
                    mode: name.mode,
                    bytes: Vec::new(),
                });
            }
            b'B' if content.len() as u64 <= missing && !content.is_empty() => {
                missing -= content.len() as u64;
                let file = files.last_mut().ok_or_else(damaged)?;
                file.bytes.extend_from_slice(&content);
            }
            _ => return Err(damaged()),
        }
        Ok(())
    })?;
    let mut paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    if missing > 0 || clash(&paths) {
        return Err(damaged());
    }
    Ok(files)
}

/// Whether sorted paths name one twice, or one as both a file and a folder.
fn clash(sorted: &[&str]) -> bool {
    let known: std::collections::HashSet<&str> = sorted.iter().copied().collect();
    known.len() != sorted.len()
        || sorted.iter().any(|path| {
            path.match_indices('/')
                .any(|(at, _)| known.contains(&path[..at]))
        })
}

/// One file of a version that came back. `blocks` are the checksums of its blocks, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedVersionFile {
    pub path: String,
    pub size: u64,
    pub mode: u32,
    pub blocks: Vec<[u8; 32]>,
}

/// Takes the bytes of each block as they come out of the pieces.
pub type OnBlock<'a> = dyn FnMut(&[u8; 32], &[u8]) -> io::Result<()> + 'a;

/// Size and rights, or `None` for "gone".
type FileState = Option<(u64, u32)>;

/// Puts the pieces of a history together, in the order of the list.
#[derive(Debug, Default)]
pub struct HistoryReader {
    versions: BTreeMap<u64, SummedVersion>,
    /// By path, then by the version it holds from.
    files: BTreeMap<String, BTreeMap<u64, FileState>>,
    /// By path and position, then by version.
    places: BTreeMap<String, BTreeMap<u64, BTreeMap<u64, [u8; 32]>>>,
    /// The length of every block that came out of a piece.
    blocks: std::collections::HashMap<[u8; 32], u32>,
    at: u64,
}

impl HistoryReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next piece. After an error, the versions of the earlier pieces are still good.
    pub fn add<R: Read + Seek>(
        &mut self,
        piece: &Piece,
        locked: R,
        key: &RecoveryKey,
        on_block: &mut OnBlock<'_>,
    ) -> Result<(), CopyError> {
        let damaged = || CopyError::Damaged("read a history piece");
        if piece.from != self.at || piece.to <= piece.from {
            return Err(damaged());
        }
        let mut new = HistoryReader::default();
        let known = &self.blocks;
        let of_list = (piece.bytes, piece.sha256.as_str());
        let range = Some((piece.from, piece.to));
        let inside = |n: u64| {
            if n > piece.from && n <= piece.to {
                Ok(())
            } else {
                Err(damaged())
            }
        };
        read_records(
            locked,
            of_list,
            key,
            "history",
            range,
            &mut |kind, content| {
                match kind {
                    b'V' => {
                        let v: VersionRecord = parse(&content)?;
                        inside(v.n)?;
                        let summed = SummedVersion {
                            version: Version {
                                number: v.n,
                                facts: VersionFacts {
                                    at_ms: v.at_ms,
                                    cause: Cause::parse(&v.cause).ok_or_else(damaged)?,
                                    who: v.who,
                                    press: v.press,
                                    app_version: v.app_version,
                                },
                                total_bytes: v.total_bytes,
                            },
                            checksum: unhex(&v.checksum).ok_or_else(damaged)?,
                        };
                        new.versions.insert(v.n, summed);
                    }
                    b'F' => {
                        let f: FileRecord = parse(&content)?;
                        inside(f.from_n)?;
                        check_path(&f.path)?;
                        let state = (!f.gone).then_some((f.size, f.mode));
                        if state.is_some_and(|(_, mode)| !matches!(mode, 0o644 | 0o755)) {
                            return Err(damaged());
                        }
                        let twice = new.files.entry(f.path).or_default().insert(f.from_n, state);
                        if twice.is_some() {
                            return Err(damaged());
                        }
                    }
                    b'P' => {
                        let p: PlaceRecord = parse(&content)?;
                        inside(p.from_n)?;
                        check_path(&p.path)?;
                        let block = unhex(&p.block).ok_or_else(damaged)?;
                        if !known.contains_key(&block) && !new.blocks.contains_key(&block) {
                            return Err(damaged());
                        }
                        let twice = new
                            .places
                            .entry(p.path)
                            .or_default()
                            .entry(p.idx)
                            .or_default()
                            .insert(p.from_n, block);
                        if twice.is_some() {
                            return Err(damaged());
                        }
                    }
                    b'B' if !content.is_empty() && content.len() as u64 <= BLOCK_BYTES => {
                        let sha: [u8; 32] = Sha256::digest(&content).into();
                        new.blocks.insert(sha, content.len() as u32);
                        on_block(&sha, &content)?;
                    }
                    _ => return Err(damaged()),
                }
                Ok(())
            },
        )?;
        self.versions.append(&mut new.versions);
        for (path, mut states) in new.files {
            self.files.entry(path).or_default().append(&mut states);
        }
        for (path, places) in new.places {
            let of_path = self.places.entry(path).or_default();
            for (idx, mut blocks) in places {
                of_path.entry(idx).or_default().append(&mut blocks);
            }
        }
        self.blocks.extend(new.blocks);
        self.at = piece.to;
        Ok(())
    }

    /// The version that the pieces reach.
    pub fn reached(&self) -> u64 {
        self.at
    }

    /// The versions that come out as the list names them, up to the first one that doesn't.
    pub fn good_versions(&self, listed: &[ListedVersion]) -> Vec<SummedVersion> {
        let good = listed.iter().map_while(|listed| {
            let (version, _) = self.version(listed).ok()?;
            let checksum = unhex(&listed.checksum)?;
            Some(SummedVersion { version, checksum })
        });
        good.collect()
    }

    /// Everything a history with these versions is made of, apart from the blocks, which went to
    /// `on_block`.
    pub fn into_history(self, versions: Vec<SummedVersion>) -> NewHistory {
        let files = self.files.into_iter().flat_map(|(path, states)| {
            let states = states.into_iter();
            states.map(move |(from, state)| (path.clone(), from, state))
        });
        let mut places = Vec::new();
        for (path, of_path) in self.places {
            for (idx, blocks) in of_path {
                let blocks = blocks.into_iter();
                places.extend(blocks.map(|(from, sha)| (path.clone(), idx, from, sha)));
            }
        }
        NewHistory {
            versions,
            files: files.collect(),
            places,
        }
    }

    /// One version as the list names it, if it comes out with that checksum.
    pub fn version(
        &self,
        listed: &ListedVersion,
    ) -> Result<(Version, Vec<CopiedVersionFile>), CopyError> {
        let n = listed.n;
        let damaged = || CopyError::DamagedVersion(n);
        let summed = self.versions.get(&n).ok_or_else(damaged)?;
        let mut files = Vec::new();
        for (path, states) in &self.files {
            let Some((_, Some((size, mode)))) = states.range(..=n).next_back() else {
                continue;
            };
            let count = usize::try_from(size.div_ceil(BLOCK_BYTES)).map_err(|_| damaged())?;
            let places = self.places.get(path);
            if places.map_or(0, BTreeMap::len) < count {
                return Err(damaged());
            }
            let mut blocks = Vec::with_capacity(count);
            let mut left = *size;
            for (idx, by_version) in places.into_iter().flatten().take(count) {
                let (_, block) = by_version.range(..=n).next_back().ok_or_else(damaged)?;
                let len = left.min(BLOCK_BYTES);
                let fits = self.blocks.get(block).copied().map(u64::from) == Some(len);
                if *idx != blocks.len() as u64 || !fits {
                    return Err(damaged());
                }
                blocks.push(*block);
                left -= len;
            }
            files.push(CopiedVersionFile {
                path: path.clone(),
                size: *size,
                mode: *mode,
                blocks,
            });
        }
        let total: u64 = files.iter().map(|f| f.size).sum();
        let of_files = files
            .iter()
            .map(|f| (f.path.as_str(), f.size, f.mode, f.blocks.as_slice()));
        let checksum = checksum_of(&summed.version, of_files);
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        if total != summed.version.total_bytes
            || checksum != summed.checksum
            || hex(&checksum) != listed.checksum
            || clash(&paths)
        {
            return Err(damaged());
        }
        Ok((summed.version.clone(), files))
    }
}
