//! One thread's records as the messages a reader is shown, and their pages (read-threads
//! ET-R14 to ET-R17). A pure function of the records and of what the caller says about each
//! run: who started it and which messages the person sent into it.
//!
//! The wrong author is the worst failure here, so whatever cannot be attributed is left out.

use std::collections::{HashMap, HashSet, VecDeque};
use std::mem;

use serde_json::Value;
use vam_storage::sha256_hex;
use vam_storage::thread_log::{kind, LogMessage, Record, WireMessage, MAIN_LANE};
use vam_storage::TurnRecord;

use crate::memory_tool::{ceil_boundary, floor_boundary};

/// Most bytes of shown text one page holds (ET-R14).
pub const PAGE_BYTES: usize = crate::memory_tool::RUN_PAGE_BYTES;
/// The last line of a thread whose log is broken partway (ET-R17).
pub const BROKEN_LINE: &str = "[the rest of this thread can't be read]";
/// The first line of a page when the older part of the thread was not read (ET-R18).
pub const OLDER_UNREAD_LINE: &str = "[more: true, older messages were not read]";

/// The tool whose `summary` argument is the agent's closing answer.
const TASK_COMPLETE: &str = "task_complete";

/// What only VAM writes at the start of a line, in lower case; `From <name>:` is told apart.
const VAM_LINES: [&str; 7] = [
    "you:",
    "agent:",
    "schedule:",
    "tools used:",
    "[earlier:",
    "[more:",
    "[the rest of this thread",
];
/// What goes before a line of a message that begins like one of those.
const QUOTE: &str = "> ";

/// Every character a reader may see as the end of a line.
pub(super) fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// A character that takes no visible room.
fn is_invisible(c: char) -> bool {
    (c.is_control() && !c.is_whitespace())
        || matches!(
            c,
            '\u{AD}'
                | '\u{34F}'
                | '\u{61C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

/// Whether the first line of `text` begins like a speaker label or a marker line, in any letter
/// case, after spaces and with invisible characters left out.
fn reads_as_vam(text: &str) -> bool {
    let line: String = text
        .chars()
        .take_while(|c| !is_line_break(*c))
        .filter(|c| !is_invisible(*c))
        .skip_while(|c| c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    VAM_LINES.iter().any(|start| line.starts_with(start))
        || line
            .strip_prefix("from")
            .is_some_and(|rest| rest.starts_with(char::is_whitespace) && rest.contains(':'))
}

/// A message as it is shown: each line after its first that reads as VAM's is quoted, so that
/// text a message carries never passes for another speaker or a marker. The first line has the
/// message's own label before it.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, c) in text.char_indices().filter(|(_, c)| is_line_break(*c)) {
        let next = at + c.len_utf8();
        if reads_as_vam(&text[next..]) {
            out.push_str(&text[copied..next]);
            out.push_str(QUOTE);
            copied = next;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// A name inside one of VAM's own lines: it never starts a line of its own.
pub(super) fn on_one_line(name: &str) -> String {
    name.replace(|c: char| c.is_control() || is_line_break(c), " ")
}

/// Who an entry of the shown text is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    You,
    Schedule,
    Agent,
    /// Another agent (a report) or a colleague (a reply), by name.
    Named(String),
    /// The `tools used:` line: not a message.
    Tools,
    /// [`BROKEN_LINE`]: not a message.
    Broken,
}

impl Who {
    fn is_message(&self) -> bool {
        !matches!(self, Who::Tools | Who::Broken)
    }

    /// The label a message is shown under.
    fn label(&self) -> Option<String> {
        match self {
            Who::You => Some("You".into()),
            Who::Schedule => Some("Schedule".into()),
            Who::Agent => Some("Agent".into()),
            // "From" so that a name like "You" never reads as the person or the agent.
            Who::Named(name) => Some(format!("From {}", on_one_line(name))),
            Who::Tools | Who::Broken => None,
        }
    }
}

/// One entry of the shown text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub who: Who,
    /// Without the label.
    pub text: String,
    /// RFC 3339, UTC.
    pub at: String,
}

/// What `run_inbox` keeps of a delivered message once its text is cleared: the length and
/// sha256 of the delivered text (with its host lines), and the length of the typed text it
/// starts with. Never the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub len: usize,
    pub typed_len: usize,
    pub sha256: String,
}

impl Fingerprint {
    /// `delivered` starts with `typed`.
    pub fn of(typed: &str, delivered: &str) -> Self {
        Self {
            len: delivered.len(),
            typed_len: typed.len(),
            sha256: sha256_hex(delivered.as_bytes()),
        }
    }

    /// As `run_inbox.log_record_id` holds it.
    pub fn encode(&self) -> String {
        format!("{}:{}:{}", self.len, self.typed_len, self.sha256)
    }

    pub fn parse(stored: &str) -> Option<Self> {
        let mut parts = stored.split(':');
        let len = parts.next()?.parse().ok()?;
        let typed_len = parts.next()?.parse().ok()?;
        let sha256 = parts.next()?.to_string();
        (parts.next().is_none() && sha256.len() == 64 && typed_len <= len && len > 0).then_some(
            Self {
                len,
                typed_len,
                sha256,
            },
        )
    }
}

/// What a run's first message is, by what started the run.
#[derive(Debug, Clone)]
pub enum Opening {
    /// The prompt as typed, from this one.
    Typed(Who),
    /// Sub-agent reports, which vamd words around each child's reply: only the replies, each
    /// under the name held here for its report's `agent` attribute.
    Reports(HashMap<String, String>),
    /// A colleague's reply in vamd's frame: only their words, under this name.
    Reply(String),
}

/// What the caller knows about one run. The default attributes nothing.
#[derive(Debug, Clone, Default)]
pub struct RunFacts {
    /// `None` leaves the run's first message out.
    pub opening: Option<Opening>,
    /// The users the run's messages tag: only their host lines are cut from the first message.
    pub mention_ids: Vec<String>,
    /// The person's delivered messages of the run, in `seq` order.
    pub steers: Vec<Fingerprint>,
}

/// One thread as read from storage.
#[derive(Debug, Clone, Copy)]
pub struct ThreadInput<'a> {
    /// Records in log order: the whole log, or its newest part.
    pub records: &'a [Record],
    /// The log does not check out after `records`.
    pub broken: bool,
    /// The saved timeline: used for the turns from before the log. Empty when only the newest
    /// part of the log was read.
    pub timeline: &'a [TurnRecord],
}

/// The shown text of one thread.
#[derive(Debug, Clone, Default)]
pub struct Transcript {
    entries: Vec<Entry>,
    text: String,
    /// Byte offset in `text` of each message.
    starts: Vec<usize>,
    /// Byte offset in `text` of each entry, VAM's own lines included.
    entry_starts: Vec<usize>,
    /// Set by a caller that stopped reading before the thread's start (ET-R18).
    pub older_unread: bool,
}

impl Transcript {
    /// The messages, oldest first: what is counted and searched.
    pub fn messages(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.who.is_message())
    }

    /// The whole shown text. An offset is a byte position in it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The page that starts at `offset`, or the newest page. `None`: the offset is past the end.
    pub fn page(&self, offset: Option<usize>) -> Option<Page<'_>> {
        let text = self.text.as_str();
        let len = text.len();
        let (start, end) = match offset {
            Some(at) if at >= len => return None,
            Some(at) => {
                let start = floor_boundary(text, at);
                let end = if len - start <= PAGE_BYTES {
                    len
                } else {
                    floor_boundary(text, start + PAGE_BYTES)
                };
                (start, end)
            }
            None if len <= PAGE_BYTES => (0, len),
            None => {
                let start = self
                    .starts
                    .iter()
                    .copied()
                    .find(|s| len - s <= PAGE_BYTES)
                    .unwrap_or_else(|| ceil_boundary(text, len - PAGE_BYTES));
                (start, len)
            }
        };
        Some(Page {
            text: &text[start..end],
            // The page from here reaches `start` or beyond, so nothing falls between.
            earlier: (start > 0).then(|| ceil_boundary(text, start.saturating_sub(PAGE_BYTES))),
            more: (end < len).then_some(end),
            older_unread: self.older_unread,
            // A page cut inside a message may open on what reads as VAM's.
            quote_first: !self.entry_starts.contains(&start) && reads_as_vam(&text[start..end]),
        })
    }

    fn push(&mut self, who: Who, text: String, at: &str) {
        if text.trim().is_empty() {
            return;
        }
        if !self.text.is_empty() {
            self.text.push_str("\n\n");
        }
        let text = if who.is_message() {
            self.starts.push(self.text.len());
            quoted(&text)
        } else {
            text
        };
        self.entry_starts.push(self.text.len());
        if let Some(label) = who.label() {
            self.text.push_str(&label);
            self.text.push_str(": ");
        }
        self.text.push_str(&text);
        self.entries.push(Entry {
            who,
            text,
            at: at.to_string(),
        });
    }
}

/// One page of a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<'a> {
    pub text: &'a str,
    pub earlier: Option<usize>,
    pub more: Option<usize>,
    pub older_unread: bool,
    /// `text` starts inside a message with a line that reads as VAM's.
    pub quote_first: bool,
}

impl Page<'_> {
    /// The page with its marker lines.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if self.older_unread {
            out.push_str(OLDER_UNREAD_LINE);
            out.push('\n');
        }
        if let Some(offset) = self.earlier {
            out.push_str(&format!("[earlier: offset {offset}]\n"));
        }
        if self.quote_first {
            out.push_str(QUOTE);
        }
        out.push_str(self.text);
        if let Some(offset) = self.more {
            out.push_str(&format!("\n[more: offset {offset}]"));
        }
        out
    }
}

/// The shown text of a thread. `facts` is asked once for each run.
pub fn transcript(input: ThreadInput<'_>, facts: impl FnMut(&str) -> RunFacts) -> Transcript {
    let mut reader = Reader {
        out: Transcript::default(),
        tools: Vec::new(),
        tools_at: String::new(),
        runs: HashMap::new(),
        facts,
    };
    reader.timeline(&input);
    reader.log(input.records);
    reader.flush_tools();
    if input.broken && reader.out.messages().next().is_some() {
        reader.out.push(Who::Broken, BROKEN_LINE.to_string(), "");
    }
    reader.out
}

struct Run {
    facts: RunFacts,
    /// Parallel to `facts.steers`: each delivered message is shown once.
    used: Vec<bool>,
    started: bool,
    /// The run's `task_start.prompt`, until the run's first user record is seen.
    prompt: Option<String>,
}

struct Reader<F> {
    out: Transcript,
    /// Tool names called since the last message, and when the first call was.
    tools: Vec<String>,
    tools_at: String,
    runs: HashMap<String, Run>,
    facts: F,
}

impl<F: FnMut(&str) -> RunFacts> Reader<F> {
    fn run(&mut self, run_id: &str) -> &mut Run {
        let facts = &mut self.facts;
        self.runs.entry(run_id.to_string()).or_insert_with(|| {
            let facts = facts(run_id);
            Run {
                used: vec![false; facts.steers.len()],
                facts,
                started: false,
                prompt: None,
            }
        })
    }

    fn flush_tools(&mut self) {
        if self.tools.is_empty() {
            return;
        }
        let names: Vec<String> = mem::take(&mut self.tools)
            .iter()
            .map(|name| on_one_line(name))
            .collect();
        let line = format!("tools used: {}", names.join(", "));
        let at = mem::take(&mut self.tools_at);
        self.out.push(Who::Tools, line, &at);
    }

    fn say(&mut self, who: Who, text: String, at: &str) {
        if !text.trim().is_empty() {
            self.flush_tools();
            self.out.push(who, text, at);
        }
    }

    /// The first message of a run, from the prompt it was started with.
    fn first_message(&mut self, run_id: &str, prompt: &str, at: &str) {
        // vamd's own words for a run that was given none.
        if prompt == crate::run_context::DEFAULT_RUN_PROMPT {
            return;
        }
        let facts = &self.run(run_id).facts;
        let said = match &facts.opening {
            None => Vec::new(),
            Some(Opening::Typed(who)) => {
                vec![(who.clone(), typed_prompt(prompt, &facts.mention_ids))]
            }
            // Only the replies: the rest of a report is vamd's and the parent's words.
            Some(Opening::Reports(names)) => crate::delegation::report_replies(prompt)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(agent, reply)| Some((Who::Named(names.get(agent)?.clone()), reply?)))
                .collect(),
            Some(Opening::Reply(name)) => crate::requests::reply_words(prompt)
                .map(|words| (Who::Named(name.clone()), words))
                .into_iter()
                .collect(),
        };
        for (who, text) in said {
            self.say(who, text.to_string(), at);
        }
    }

    /// The timeline's turns of a thread with no log, or those from before its log (ET-R17).
    fn timeline(&mut self, input: &ThreadInput<'_>) {
        // A log whose first record does not check out shows nothing, not an older copy.
        if input.records.is_empty() && input.broken {
            return;
        }
        let logged: HashSet<&str> = input.records.iter().map(|r| r.run.as_str()).collect();
        let before_the_log = input.timeline.iter().take_while(|turn| {
            input.records.is_empty()
                || (turn.log_seq_from.is_none() && !logged.contains(turn.run_id.as_str()))
        });
        for turn in before_the_log {
            let at = chrono::DateTime::from_timestamp(turn.timestamp, 0)
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                .unwrap_or_default();
            self.first_message(&turn.run_id, &turn.prompt, &at);
            if turn.answer != crate::api::TURN_STOPPED_ANSWER
                && turn.answer != crate::api::TURN_UNFINISHED_ANSWER
            {
                self.say(Who::Agent, turn.answer.clone(), &at);
            }
        }
    }

    fn log(&mut self, records: &[Record]) {
        // Read ahead: what a later record says about an earlier one.
        let redacted: HashSet<&str> = records
            .iter()
            .filter(|r| r.kind == kind::REDACT)
            .filter_map(|r| r.body.as_ref()?.get("target")?.as_str())
            .collect();
        let discarded: HashSet<u64> = records
            .iter()
            .filter(|r| r.lane == MAIN_LANE && r.kind == kind::ROLLBACK)
            .filter_map(|r| r.body.as_ref())
            .filter(|b| b["reason"] == vam_spec::compaction::REASON_RESAMPLE)
            .filter_map(|b| b["discarded_seq"].as_u64())
            .collect();
        // Runs whose first message was removed: their prompt is that same text.
        let mut seen: HashSet<&str> = HashSet::new();
        let removed_prompts: HashSet<&str> = records
            .iter()
            .filter(|r| r.lane == MAIN_LANE && r.kind == kind::MESSAGE)
            .filter(|r| seen.insert(r.run.as_str()))
            .filter(|r| body_of(r, &redacted).is_none())
            .map(|r| r.run.as_str())
            .collect();

        let mut context = Context::default();
        for record in records.iter().filter(|r| r.lane == MAIN_LANE) {
            let Some(body) = body_of(record, &redacted) else {
                continue;
            };
            // A record saved again by the host names where it came from (run names).
            let named_copy = !body["origin"].is_null() || !body["msg"]["origin"].is_null();
            match record.kind.as_str() {
                kind::TASK_START if body["resumed"] != true => {
                    // A new run's own messages are not turns saved again.
                    context.aside.clear();
                    self.flush_tools();
                    let run = self.run(&record.run);
                    if mem::replace(&mut run.started, true) || named_copy {
                        continue;
                    }
                    let Some(prompt) = body["prompt"].as_str() else {
                        continue;
                    };
                    run.prompt = Some(prompt.to_string());
                    if !removed_prompts.contains(record.run.as_str()) {
                        self.first_message(&record.run, prompt, &record.ts);
                    }
                }
                kind::ROLLBACK => context.rollback(body),
                kind::COMPACTION => context.compaction(record.seq, body),
                kind::MESSAGE => {
                    let Some(message) = record.message() else {
                        continue;
                    };
                    let message = message.to_wire();
                    // The host only writes results of its own and calls it saves again.
                    if record.src == "host" {
                        context.live.push((record.seq, message));
                        continue;
                    }
                    // A reply that came with its usage is the model's, not a saved turn.
                    if body.get("usage").is_some() {
                        context.aside.clear();
                    }
                    let copy = context.save(record.seq, message.clone());
                    if copy || named_copy || discarded.contains(&record.seq) {
                        continue;
                    }
                    match message.role.as_str() {
                        "user" => self.user(record, &message.content),
                        "assistant" => self.assistant(record, &message),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// A user record: the run's prompt (already shown), a message the person sent during the
    /// run, or one VAM wrote (left out).
    fn user(&mut self, record: &Record, content: &str) {
        let run = self.run(&record.run);
        if run
            .prompt
            .take()
            .is_some_and(|prompt| content.contains(&prompt))
        {
            return;
        }
        let Some(typed) = delivered_messages(content, &run.facts.steers, &mut run.used) else {
            return;
        };
        for text in typed {
            self.say(Who::You, text.to_string(), &record.ts);
        }
    }

    fn assistant(&mut self, record: &Record, message: &WireMessage) {
        self.say(Who::Agent, message.content.clone(), &record.ts);
        for (_, name, arguments) in &message.tool_calls {
            if name == TASK_COMPLETE {
                let summary = serde_json::from_str::<Value>(arguments)
                    .ok()
                    .and_then(|a| a["summary"].as_str().map(str::to_string));
                if let Some(summary) = summary {
                    self.say(Who::Agent, summary, &record.ts);
                }
                continue;
            }
            if self.tools.is_empty() {
                self.tools_at = record.ts.clone();
            }
            if !self.tools.contains(name) {
                self.tools.push(name.clone());
            }
        }
    }
}

/// A record's body, unless it was removed.
fn body_of<'a>(record: &'a Record, redacted: &HashSet<&str>) -> Option<&'a Value> {
    record
        .body
        .as_ref()
        .filter(|_| !redacted.contains(record.id.as_str()))
}

/// What the model holds, followed as the recorder follows it, to tell a turn saved again from a
/// new one (ET-R16).
#[derive(Default)]
struct Context {
    /// `(seq, message)` of the turns in the model's context.
    live: Vec<(u64, WireMessage)>,
    /// Turns set aside and not yet matched by one saved again.
    aside: VecDeque<(u64, WireMessage)>,
    compaction_seq: Option<u64>,
}

impl Context {
    /// Adds a saved message; `true` when it is the next of the set-aside turns saved again.
    /// The first difference ends the matching.
    fn save(&mut self, seq: u64, message: WireMessage) -> bool {
        let copy = self
            .aside
            .front()
            .is_some_and(|(_, old)| same_turn(old, &message));
        if copy {
            self.aside.pop_front();
        } else {
            self.aside.clear();
        }
        self.live.push((seq, message));
        copy
    }

    fn rollback(&mut self, body: &Value) {
        if body["reason"] == vam_spec::compaction::REASON_RESAMPLE {
            let discarded = body["discarded_seq"].as_u64();
            self.live.retain(|(seq, _)| Some(*seq) != discarded);
            self.aside.clear();
            return;
        }
        let Some(to) = body["to"].as_u64() else {
            return;
        };
        let (kept, cut): (Vec<_>, Vec<_>) = mem::take(&mut self.live)
            .into_iter()
            .partition(|(seq, _)| *seq <= to);
        self.live = kept;
        for turn in cut.into_iter().rev() {
            self.aside.push_front(turn);
        }
    }

    fn compaction(&mut self, seq: u64, body: &Value) {
        let summary = serde_json::from_value::<LogMessage>(body["summary"].clone())
            .ok()
            .map(|m| m.to_wire());
        if body["reason"] == vam_spec::compaction::REASON_REBASE {
            // The whole context is saved again, its first message as the summary.
            for turn in mem::take(&mut self.live).into_iter().rev() {
                self.aside.push_front(turn);
            }
            if let Some(summary) = summary {
                self.save(seq, summary);
            }
        } else {
            self.aside.clear();
            let keep_from = body["keep_from"].as_u64().unwrap_or(seq);
            let earlier = self.compaction_seq;
            self.live
                .retain(|(s, _)| *s >= keep_from && Some(*s) != earlier);
            if let Some(summary) = summary {
                self.live.insert(0, (seq, summary));
            }
        }
        self.compaction_seq = Some(seq);
    }
}

/// Same tool call id, or the same content.
fn same_turn(a: &WireMessage, b: &WireMessage) -> bool {
    let ids = |m: &WireMessage| -> Vec<String> {
        m.tool_calls.iter().map(|(id, _, _)| id.clone()).collect()
    };
    if a.role != b.role {
        false
    } else if !a.tool_call_id.is_empty() || !b.tool_call_id.is_empty() {
        a.tool_call_id == b.tool_call_id
    } else if !a.tool_calls.is_empty() || !b.tool_calls.is_empty() {
        ids(a) == ids(b)
    } else {
        a.content == b.content && a.images == b.images
    }
}

/// A run's prompt as the person typed it: without the request fence before it and the host
/// lines for its tags after it.
fn typed_prompt<'a>(prompt: &'a str, mention_ids: &[String]) -> &'a str {
    let mut text = prompt;
    if text.starts_with("<vam:request ") {
        match text.split_once("\n</vam:request>\n\n") {
            Some((_, rest)) => text = rest,
            None => return "",
        }
    }
    match text.rsplit_once("\n\n") {
        Some((head, lines))
            if !lines.is_empty()
                && lines.lines().all(|line| {
                    matches!(
                        crate::mentions::host_line_ids(line).as_slice(),
                        [id] if mention_ids.contains(id)
                    )
                }) =>
        {
            head
        }
        _ => text,
    }
}

/// Cuts a user record into the delivered messages the guest joined (a blank line between, as
/// `inbox::join_steers`), by their lengths, and checks each hash. `Some` only when the whole
/// record is accounted for; the typed text of each is returned and marked used.
fn delivered_messages<'a>(
    content: &'a str,
    steers: &[Fingerprint],
    used: &mut [bool],
) -> Option<Vec<&'a str>> {
    for first in 0..steers.len() {
        let mut at = 0_usize;
        let mut typed = Vec::new();
        for (i, steer) in steers.iter().enumerate().skip(first) {
            let end = at.saturating_add(steer.len);
            let Some(piece) = content.get(at..end) else {
                break;
            };
            if used.get(i) != Some(&false) || sha256_hex(piece.as_bytes()) != steer.sha256 {
                break;
            }
            let Some(text) = piece.get(..steer.typed_len) else {
                break;
            };
            typed.push(text);
            if end == content.len() {
                for taken in used.iter_mut().skip(first).take(typed.len()) {
                    *taken = true;
                }
                return Some(typed);
            }
            if !content.get(end..).is_some_and(|s| s.starts_with("\n\n")) {
                break;
            }
            at = end + 2;
        }
    }
    None
}
