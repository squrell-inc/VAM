//! One thread's files for `read_threads` (ET-R17, ET-R18): from the run's own session tree, else
//! the Space's committed head, the newest part first and within the call's limits.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use vam_storage::thread_log::{
    kind, Integrity, Record, SegmentInfo, SegmentSource, ThreadLogError, ThreadLogReader,
    TreeThreadStore, LOG_DIR, MAIN_LANE,
};
use vam_storage::vam_dir::{THREADS_DIR, TIMELINE_JSONL, VAM_DIR};
use vam_storage::{
    ChunkStore, Drive9Layout, ManifestFile, ManifestManager, ThreadMeta, TurnRecord,
};

/// What one call may read (ET-R18).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub log_bytes: u64,
    pub read_for: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            log_bytes: 64 * 1024 * 1024,
            read_for: Duration::from_secs(15),
        }
    }
}

/// What is left of one call's limits.
#[derive(Debug, Clone, Copy)]
pub(super) struct Budget {
    left: u64,
    pub(super) deadline: Instant,
}

impl Budget {
    pub(super) fn new(limits: Limits) -> Self {
        Self {
            left: limits.log_bytes,
            deadline: Instant::now() + limits.read_for,
        }
    }

    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    fn take(&mut self, bytes: u64) -> Result<(), ReadError> {
        if self.expired() {
            return Err(ReadError::Stopped);
        }
        self.left = self.left.checked_sub(bytes).ok_or(ReadError::Stopped)?;
        Ok(())
    }

    fn why(&self) -> ReadError {
        if self.expired() {
            ReadError::Stopped
        } else {
            ReadError::Unreadable
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadError {
    /// A limit of the call was reached.
    Stopped,
    Unreadable,
}

/// One thread as read.
pub(super) struct Loaded {
    pub records: Vec<Record>,
    /// Empty when only the newest part of the log was read.
    pub timeline: Vec<TurnRecord>,
    pub broken: bool,
    /// Older messages were not read.
    pub partial: bool,
    /// The run that started the thread; `None` for a thread that holds nothing.
    pub opener: Option<String>,
}

/// The committed head of the Space, its manifest read once per call.
struct Head {
    chunks: ChunkStore,
    files: HashMap<String, ManifestFile>,
}

impl Head {
    fn open(layout: &Drive9Layout, space_id: &str) -> Option<Self> {
        let chunks = ChunkStore::new(layout.clone());
        let manifests = ManifestManager::new(layout.clone(), chunks.clone());
        let files = match manifests.read_head(space_id).ok()? {
            Some(head) => manifests.get_manifest(space_id, &head).ok()?.files,
            None => Vec::new(),
        };
        let files = files.into_iter().map(|f| (f.path.clone(), f)).collect();
        Some(Self { chunks, files })
    }

    fn bytes(&self, path: &str) -> Result<Vec<u8>, ThreadLogError> {
        let file = self
            .files
            .get(path)
            .ok_or_else(|| ThreadLogError::NotFound(path.to_string()))?;
        let mut data = Vec::new();
        for hash in &file.chunks {
            let chunk = self
                .chunks
                .get_chunk(hash)
                .map_err(|e| ThreadLogError::Corrupt(e.to_string()))?;
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
}

enum Place<'a> {
    Live(TreeThreadStore, PathBuf),
    Head(&'a Head),
}

/// Where one thread is read from. Reading stops between segments at the deadline.
struct Source<'a> {
    place: Place<'a>,
    deadline: Instant,
}

fn thread_path(thread: &str, rest: &str) -> String {
    format!("{VAM_DIR}/{THREADS_DIR}/{thread}/{rest}")
}

impl Source<'_> {
    fn timeline(&self, thread: &str, budget: &mut Budget) -> Result<Vec<TurnRecord>, ReadError> {
        let path = thread_path(thread, TIMELINE_JSONL);
        let size = match &self.place {
            Place::Live(_, root) => std::fs::metadata(root.join(&path)).map_or(0, |m| m.len()),
            Place::Head(head) => head.files.get(&path).map_or(0, |f| f.size_bytes),
        };
        budget.take(size)?;
        match &self.place {
            Place::Live(tree, _) => tree.timeline(thread).map_err(|_| budget.why()),
            Place::Head(head) if head.files.contains_key(&path) => head
                .bytes(&path)
                .ok()
                .and_then(|b| vam_storage::parse_timeline(&String::from_utf8_lossy(&b)).ok())
                .ok_or_else(|| budget.why()),
            Place::Head(_) => Ok(Vec::new()),
        }
    }
}

impl SegmentSource for Source<'_> {
    // A call names the threads it reads; nothing lists them or their `thread.json`.
    fn thread_ids(&self) -> Result<Vec<String>, ThreadLogError> {
        Ok(Vec::new())
    }

    fn thread_meta(&self, _thread: &str) -> Result<Option<ThreadMeta>, ThreadLogError> {
        Ok(None)
    }

    fn segments(&self, thread: &str) -> Result<Vec<SegmentInfo>, ThreadLogError> {
        let head = match &self.place {
            Place::Live(tree, _) => return tree.segments(thread),
            Place::Head(head) => head,
        };
        let prefix = thread_path(thread, &format!("{LOG_DIR}/"));
        let mut segments: Vec<SegmentInfo> = head
            .files
            .values()
            .filter_map(|f| {
                let stem = f.path.strip_prefix(&prefix)?.strip_suffix(".jsonl")?;
                let first_seq = stem.parse().ok().filter(|n| *n >= 1)?;
                (stem.len() >= 8).then_some(SegmentInfo {
                    first_seq,
                    len: f.size_bytes,
                })
            })
            .collect();
        segments.sort_by_key(|s| s.first_seq);
        Ok(segments)
    }

    fn read_segment(&self, thread: &str, first_seq: u64) -> Result<Vec<u8>, ThreadLogError> {
        if Instant::now() >= self.deadline {
            return Err(ThreadLogError::Io(std::io::ErrorKind::TimedOut.into()));
        }
        match &self.place {
            Place::Live(tree, _) => tree.read_segment(thread, first_seq),
            Place::Head(head) => head.bytes(&thread_path(
                thread,
                &format!("{LOG_DIR}/{first_seq:08}.jsonl"),
            )),
        }
    }
}

/// The run that started a thread: its first turn from before the log, else its first record's.
fn opener(timeline: &[TurnRecord], first: Option<&Record>) -> Option<String> {
    let turn = timeline.first();
    match (turn, first) {
        (Some(turn), _) if turn.log_seq_from.is_none() => Some(turn.run_id.clone()),
        (_, Some(record)) => Some(record.run.clone()),
        (turn, None) => turn.map(|t| t.run_id.clone()),
    }
}

/// The files of one Space's threads, for one call.
pub(super) struct Files {
    layout: Drive9Layout,
    space_id: String,
    /// The `materialized` folder of the run's own session: newer than the head.
    live: Option<PathBuf>,
    head: OnceLock<Option<Head>>,
}

impl Files {
    pub(super) fn new(layout: Drive9Layout, space_id: &str, session: Option<&str>) -> Self {
        let live = session
            .map(|s| layout.session_dir(s).join("materialized"))
            .filter(|dir| dir.is_dir());
        Self {
            layout,
            space_id: space_id.to_string(),
            live,
            head: OnceLock::new(),
        }
    }

    fn source(&self, thread: &str, budget: &Budget) -> Result<Source<'_>, ReadError> {
        let deadline = budget.deadline;
        if let Some(root) = &self.live {
            let tree = TreeThreadStore::new(root);
            let segments = tree.segments(thread).map_err(|_| budget.why())?;
            if !segments.is_empty() || root.join(thread_path(thread, TIMELINE_JSONL)).exists() {
                return Ok(Source {
                    place: Place::Live(tree, root.clone()),
                    deadline,
                });
            }
        }
        let head = self
            .head
            .get_or_init(|| Head::open(&self.layout, &self.space_id))
            .as_ref()
            .ok_or_else(|| budget.why())?;
        Ok(Source {
            place: Place::Head(head),
            deadline,
        })
    }

    /// The run that started `thread`, from as little of it as will tell.
    pub(super) fn started_by(
        &self,
        thread: &str,
        budget: &mut Budget,
    ) -> Result<Option<String>, ReadError> {
        let source = self.source(thread, budget)?;
        let timeline = source.timeline(thread, budget)?;
        let page = source.read(thread, 0, 1).map_err(|_| budget.why())?;
        let opener = opener(&timeline, page.records.first());
        if opener.is_none() && page.integrity != Integrity::Ok {
            return Err(ReadError::Unreadable);
        }
        Ok(opener)
    }

    /// `thread`, whole when it fits in what is left, else its newest segments that do.
    pub(super) fn load(&self, thread: &str, budget: &mut Budget) -> Result<Loaded, ReadError> {
        let source = self.source(thread, budget)?;
        let mut timeline = source.timeline(thread, budget)?;
        let segments = source.segments(thread).map_err(|_| budget.why())?;
        let total: u64 = segments.iter().map(|s| s.len).sum();
        let partial = total > budget.left;
        let (after, first) = if partial {
            // Who started the thread is at its start.
            budget.take(segments.first().map_or(0, |s| s.len))?;
            let first = source.read(thread, 0, 1).map_err(|_| budget.why())?;
            let (mut from, mut bytes) = (segments.len(), 0);
            while from > 0 && bytes + segments[from - 1].len <= budget.left {
                from -= 1;
                bytes += segments[from].len;
            }
            let start = segments.get(from).ok_or(ReadError::Stopped)?.first_seq;
            budget.take(bytes)?;
            (start.saturating_sub(1), first.records.into_iter().next())
        } else {
            budget.take(total)?;
            (0, None)
        };
        let page = source
            .read(thread, after, usize::MAX)
            .map_err(|_| budget.why())?;
        let broken = page.integrity != Integrity::Ok;
        let mut records = page.records;
        let opener = opener(&timeline, first.as_ref().or_else(|| records.first()));
        if opener.is_none() && broken {
            return Err(ReadError::Unreadable);
        }
        if partial {
            timeline = Vec::new();
            // Start at a run's start where there is one, so that its first message is shown.
            let start = records.iter().position(|r| {
                r.lane == MAIN_LANE
                    && r.kind == kind::TASK_START
                    && r.body.as_ref().is_some_and(|b| b["resumed"] != true)
            });
            records.drain(..start.unwrap_or(0));
        }
        Ok(Loaded {
            records,
            timeline,
            broken,
            partial,
            opener,
        })
    }
}
