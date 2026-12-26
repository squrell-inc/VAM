//! Fixing heard words (`spec/features/voice-input/2-fix-the-words.md`): what a model gets from the
//! thread (VI-R203), and whether what it gives back is still what the person said (VI-R206).

use std::sync::LazyLock;

use regex::Regex;
use secrecy::{ExposeSecret, SecretString};
use vam_security::secret_forms::SecretRedactor;
use vam_storage::thread_log::{kind, records_without_rollbacks, Part, Record, MAIN_LANE};
use vam_storage::vam_dir::TurnRecord;

use crate::api::threads::{live_plan_in, load_thread};
use crate::error::OrchestratorError;
use crate::secrets::SecretsVault;
use crate::spaces::space_for_thread_read;
use crate::workflow::SqliteWorkflowStore;

/// The longest text a person may have fixed, in Unicode code points.
pub const MAX_TEXT_CHARS: usize = 8_000;
/// What a model gets from the thread at most.
const THREAD_MESSAGES: usize = 10;
const THREAD_CHARS: usize = 6_000;
/// A known secret shorter than this, such as a region or a name, does not stop a fix.
const SECRET_CHARS: usize = 8;

/// A thread the caller may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPlace {
    space_id: String,
    thread_id: String,
}

/// The thread, checked as `GET /v1/workspaces/{id}/threads/{thread}` does; `NotFound` for one that
/// is missing or not the caller's. Reads files, so not for an async thread.
pub fn readable_thread(
    store: &SqliteWorkflowStore,
    owner: &str,
    space_id: &str,
    thread_id: &str,
) -> Result<ThreadPlace, OrchestratorError> {
    let space_id = space_for_thread_read(store, owner, space_id)?;
    match store.get_thread(owner, &space_id, thread_id) {
        Ok(_) => {}
        // A thread from before the table of threads is known by its log only.
        Err(OrchestratorError::NotFound(why)) => {
            let plan = live_plan_in(store, &space_id)?;
            let known = load_thread(plan, space_id.clone(), thread_id.to_string());
            if !matches!(known, Ok(Some(_))) {
                return Err(OrchestratorError::NotFound(why));
            }
        }
        Err(e) => return Err(e),
    }
    Ok(ThreadPlace {
        space_id,
        thread_id: thread_id.to_string(),
    })
}

/// Every value in the vault of the organization and of one person.
pub struct KnownSecrets(Vec<SecretString>);

impl KnownSecrets {
    pub fn of(vault: &SecretsVault, owner: &str) -> Result<Self, OrchestratorError> {
        Ok(Self(vault.known_values(owner)?))
    }

    fn redactor(&self, at_least: usize) -> SecretRedactor {
        let values: Vec<&str> = self
            .0
            .iter()
            .map(|s| s.expose_secret().as_str())
            .filter(|s| s.chars().count() >= at_least)
            .collect();
        SecretRedactor::new(&values)
    }

    /// True when `text` holds a secret that must not be sent.
    pub fn stop(&self, text: &str) -> bool {
        matches!(
            self.redactor(SECRET_CHARS).redact_str(text),
            std::borrow::Cow::Owned(_)
        )
    }
}

/// What the model gets from `place`: its last messages, one a line, with known secrets masked.
/// Empty for a thread with no messages, or with a log that can't be read. Reads files, so not for
/// an async thread.
pub fn thread_material(
    store: &SqliteWorkflowStore,
    place: &ThreadPlace,
    secrets: &KnownSecrets,
) -> String {
    let loaded = live_plan_in(store, &place.space_id).ok().and_then(|plan| {
        load_thread(plan, place.space_id.clone(), place.thread_id.clone())
            .ok()
            .flatten()
    });
    loaded.map_or_else(String::new, |l| material(&l.records, &l.turns, secrets))
}

/// `turns` are those of a thread from before the log; such a thread has no records.
fn material(records: &[Record], turns: &[TurnRecord], secrets: &KnownSecrets) -> String {
    let mut messages: Vec<(&str, String)> = Vec::new();
    for turn in turns {
        messages.push(("Person", turn.prompt.clone()));
        messages.push(("Agent", turn.answer.clone()));
    }
    for record in records_without_rollbacks(records, MAIN_LANE) {
        if record.kind != kind::MESSAGE {
            continue;
        }
        let Some(message) = record.message() else {
            continue;
        };
        let who = match message.role.as_str() {
            "user" => "Person",
            "assistant" => "Agent",
            _ => continue,
        };
        let texts: Vec<&str> = message
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        messages.push((who, texts.join("\n")));
    }
    messages.retain(|(_, text)| !text.trim().is_empty());

    // Masked before the cut: a cut could leave half a secret, which nothing would find.
    let redactor = secrets.redactor(1);
    let mut left = THREAD_CHARS;
    let mut lines = Vec::new();
    for (who, text) in messages.iter().rev().take(THREAD_MESSAGES) {
        let line = one_line(&redactor.redact_str(text));
        let length = line.chars().count();
        let kept: String = line.chars().skip(length.saturating_sub(left)).collect();
        lines.push(format!("{who}: {kept}"));
        if length >= left {
            break;
        }
        left -= length;
    }
    lines.reverse();
    lines.join("\n")
}

fn one_line(text: &str) -> String {
    text.trim().replace("\r\n", " ").replace(
        [
            '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ],
        " ",
    )
}

/// A word: a letter of a script written without spaces, or else a run of letters and numbers. A
/// mark belongs to the character before it, so one after a space or a sign is in no word.
static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let alone = r"[\p{L}&&[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Thai}\p{scx=Lao}\p{scx=Khmer}\p{scx=Myanmar}]]";
    Regex::new(&format!(
        r"{alone}\p{{M}}*|(?:[[\p{{L}}\p{{N}}]--{alone}]\p{{M}}*)+"
    ))
    .ok()
});
/// Apostrophes and characters nobody sees, such as the joiners in Hindi.
static IGNORED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"['’\p{Cf}]").ok());

/// The words of `text` in lower case, each as its characters.
fn words(text: &str) -> Vec<Vec<char>> {
    let (Some(word), Some(ignored)) = (WORD.as_ref(), IGNORED.as_ref()) else {
        return Vec::new();
    };
    let text = text.to_lowercase();
    word.find_iter(&ignored.replace_all(&text, ""))
        .map(|w| w.as_str().chars().collect())
        .collect()
}

pub fn has_a_word(text: &str) -> bool {
    !words(text).is_empty()
}

/// Whether `fixed` still is what the person said (VI-R206). It takes a step per pair of characters
/// of both texts, so not for an async thread.
pub fn still_your_words(said: &str, fixed: &str) -> bool {
    let (said, fixed) = (words(said), words(fixed));
    let characters = |words: &[Vec<char>]| words.iter().map(Vec::len).sum::<usize>();
    let before = characters(&said);
    let change = before.abs_diff(characters(&fixed));
    if change > 6 && 4 * change > before {
        return false;
    }
    let change = said.len().abs_diff(fixed.len());
    if change > 2 && 10 * change > said.len() {
        return false;
    }
    2 * longest_common(&said, &fixed, |a, b| same_word(a, b)) > said.len()
}

/// Equal, or with half of the longer word's characters in common and in order: `Seraphs` and
/// `Cerebras`.
fn same_word(a: &[char], b: &[char]) -> bool {
    let longer = a.len().max(b.len());
    a == b
        // Two single characters, as in Japanese, are equal or have nothing in common.
        || (longer > 1
            && 2 * a.len().min(b.len()) >= longer
            && 2 * longest_common(a, b, |x, y| x == y) >= longer)
}

/// The most pairs that match, with both sides in order.
fn longest_common<T>(a: &[T], b: &[T], matches: impl Fn(&T, &T) -> bool) -> usize {
    let mut row = vec![0_usize; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if matches(x, y) {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vam_storage::thread_log::{
        message_body, read_all_records, LogMessage, NewRecord, ThreadStore, TreeThreadStore,
    };

    fn none() -> KnownSecrets {
        KnownSecrets(Vec::new())
    }

    fn says(role: &str, parts: Vec<Part>) -> NewRecord {
        let message = LogMessage {
            role: role.into(),
            parts,
        };
        NewRecord::new(kind::MESSAGE, "broker", message_body(&message, None))
    }

    fn text(role: &str, text: &str) -> NewRecord {
        says(role, vec![Part::Text { text: text.into() }])
    }

    fn logged(batch: Vec<NewRecord>) -> Vec<Record> {
        let dir = tempfile::tempdir().unwrap();
        let store = TreeThreadStore::new(dir.path());
        store.append("main", batch).unwrap();
        read_all_records(&store, "main").unwrap().0
    }

    #[test]
    fn the_material_is_ten_messages_six_thousand_characters_and_no_tools() {
        let call = Part::ToolUse {
            id: "c1".into(),
            name: "read_file".into(),
            arguments: "{\"path\":\"TOOL-CALL\"}".into(),
        };
        let result = Part::ToolResult {
            tool_use_id: "c1".into(),
            content: vec![Part::Text {
                text: "TOOL-RESULT".into(),
            }],
        };
        let thought = Part::Reasoning {
            text: "REASONING".into(),
            signature: None,
        };
        let hello = Part::Text {
            text: "On it.".into(),
        };
        let mut side = text("user", "SIDE-LANE");
        side.lane = "judge".into();
        // The rollback goes back to the second record and takes the third away.
        let records = logged(vec![
            text("user", "Deploy it\r\nto\nCerebras. "),
            says("assistant", vec![thought, hello, call.clone()]),
            text("user", "ROLLED-BACK"),
            NewRecord::new(kind::ROLLBACK, "host", json!({ "to": 2 })),
            says("tool", vec![result]),
            says("assistant", vec![call]),
            text("system", "SYSTEM"),
            text("user", " \n"),
            side,
            NewRecord::new(
                kind::COMPACTION,
                "host",
                json!({ "summary": { "role": "user", "parts": [{"type": "text", "text": "SUMMARY"}] }, "keep_from": 2 }),
            ),
            text("assistant", "Done."),
        ]);
        assert_eq!(
            material(&records, &[], &none()),
            "Person: Deploy it to Cerebras.\nAgent: On it.\nAgent: Done."
        );
        assert_eq!(material(&[], &[], &none()), "");

        // Ten messages with text, and the newest ones.
        let records = logged((0..12).map(|i| text("user", &format!("m{i}"))).collect());
        let want: Vec<String> = (2..12).map(|i| format!("Person: m{i}")).collect();
        assert_eq!(material(&records, &[], &none()), want.join("\n"));

        // 6,000 characters without the labels: the message that does not fit keeps its end.
        let records = logged(vec![
            text("user", "too old"),
            text("assistant", &format!("{}TAIL", "é".repeat(4_000))),
            text("user", &"b".repeat(5_990)),
        ]);
        let want = format!(
            "Agent: {}TAIL\nPerson: {}",
            "é".repeat(6),
            "b".repeat(5_990)
        );
        assert_eq!(material(&records, &[], &none()), want);

        // A thread from before the log: each turn is two messages.
        let turn: TurnRecord = serde_json::from_value(json!({
            "seq": 1, "prev_hash": "", "run_id": "r", "prompt": "Ask Cerebras", "answer": "Asked",
            "model": "m", "manifest_hash": "", "timestamp": 0,
        }))
        .unwrap();
        assert_eq!(
            material(&[], &[turn], &none()),
            "Person: Ask Cerebras\nAgent: Asked"
        );
    }

    #[test]
    fn a_secret_is_masked_before_the_cut() {
        let secret = "sk-0123456789-abcdefghij";
        let secrets = KnownSecrets(
            [secret, "eu-1"]
                .map(|s| SecretString::new(s.into()))
                .into_iter()
                .collect(),
        );
        // Cut first, only the last 4 characters of the secret would be left, and nothing finds them.
        let records = logged(vec![
            text("user", &format!("{secret} is the key")),
            text("user", &"b".repeat(THREAD_CHARS - 15)),
        ]);
        let got = material(&records, &[], &secrets);
        assert!(got.starts_with("Person: *** is the key\n"), "{got:.60}");
        // A short value is masked in the thread, but does not stop a fix.
        let records = logged(vec![text("user", "Run it in eu-1")]);
        assert_eq!(material(&records, &[], &secrets), "Person: Run it in ***");
        assert!(!secrets.stop("Run it in eu-1"));
        assert!(secrets.stop(&format!("Use {secret} now")));
        assert!(!none().stop("Anything"));
    }

    #[test]
    fn still_your_words() {
        let long = "please ask the team to test the new moon shine model for us today";
        for (said, fixed, want) in [
            (
                "Please check the deploy for Seraphs today.",
                "Please check the deploy for Cerebras today.",
                true,
            ),
            ("Seraphs", "Cerebras", true),
            ("ask Seraphs", "Ask Cerebras", true),
            ("What is the total?", "The total is 42", false),
            ("What is the total?", "What is the total? It is 42", false),
            ("yes", "Yes, please do that", false),
            ("moon shine", "Moonshine", false),
            (
                long,
                "Please ask the team to test the new Moonshine model for us today.",
                true,
            ),
            (
                "the call with the whole team starts at nine thirty in the morning today",
                "The call with the whole team starts at 9:30 in the morning today.",
                true,
            ),
            ("मुझे कल की रिपोर्ट भेज दो", "Send me yesterday's report", false),
            // Wrong, and let through: only the change line and Undo catch these.
            ("deploy it", "do not deploy it", true),
            ("Go", "No", true),
            ("合計はいくらです", "合計は42です", true),
            // One word more was said, so three are gone: over the limit.
            ("合計はいくらですか", "合計は42です", false),
            // Case, apostrophes, punctuation and characters nobody sees change nothing.
            ("dont stop, please", "Don’t stop – please!", true),
            ("क्\u{200d}ष ठीक है", "क्ष ठीक है", true),
            // Another order is another text.
            ("one two three four", "four three two one", false),
            // Length: 7 characters more on a short text, a quarter more on a long one.
            ("abcdefgh", "abcdefghabcdefg", false),
            ("abcdefgh", "abcdefghabcdef", true),
            ("one two three", "one two three four five six", false),
        ] {
            assert_eq!(
                super::still_your_words(said, fixed),
                want,
                "{said} -> {fixed}"
            );
        }
        // A tenth of the words may come or go in a long text: 3 of 30, not 4.
        let thirty = vec!["word"; 30].join(" ");
        assert!(super::still_your_words(&thirty, &format!("{thirty} a a a")));
        assert!(!super::still_your_words(
            &thirty,
            &format!("{thirty} a a a a")
        ));
        // Exactly half of the words is not enough.
        assert!(!super::still_your_words("alpha beta", "alpha zzzz"));
    }

    #[test]
    fn words_of_every_script() {
        let of = |t: &str| -> Vec<String> {
            words(t)
                .into_iter()
                .map(|w| w.into_iter().collect())
                .collect()
        };
        assert_eq!(of("It's 9:30, OK?"), ["its", "9", "30", "ok"]);
        assert_eq!(of("スーパーへ"), ["ス", "ー", "パ", "ー", "へ"]);
        assert_eq!(of("第3回GPU"), ["第", "3", "回", "gpu"]);
        assert_eq!(of("ที่นี่"), ["ที่", "นี่"]);
        assert_eq!(of("कल की रिपोर्ट"), ["कल", "की", "रिपोर्ट"]);
        assert_eq!(of("안녕하세요 여러분"), ["안녕하세요", "여러분"]);
        for empty in ["", " \n", "... !?", "❤\u{fe0f}", "\u{200d}"] {
            assert!(!has_a_word(empty), "{empty:?}");
        }
        assert!(has_a_word("7"));
    }

    #[test]
    fn the_longest_texts_are_checked_in_time() {
        let said = "計".repeat(MAX_TEXT_CHARS);
        let other = "算".repeat(MAX_TEXT_CHARS);
        let started = std::time::Instant::now();
        assert!(super::still_your_words(&said, &said));
        assert!(!super::still_your_words(&said, &other));
        // A debug build; a release build is many times faster.
        assert!(started.elapsed().as_secs() < 60);
    }
}
