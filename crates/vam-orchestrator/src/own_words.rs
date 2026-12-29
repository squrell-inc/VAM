//! The person's own words of a run: its text without what VAM or the app put around them
//! (spec/features/assistant/5-prepared-threads.md, TM-R510; memory, ME-R402). Memory asks
//! here, and so should each new reader of what the person said.
//!
//! Cut, in this order: the request frame of a colleague's request thread (only from a run VAM
//! put it in), VAM's lines for tagged people at the end, then what the app puts in front of a
//! typed message: its app line and its attached files. All are cut only at the very start or
//! end, so what a person typed further down stays theirs.
//!
//! A run made of several missed steers is one text of several messages, and the parts are not
//! kept. When a line of what is left looks like the app's or a file's, nothing of it is theirs.

use rusqlite::{params, OptionalExtension};

use crate::whose_words::FIRST_RUN_OF_CHAT;
use crate::workflow::SqliteWorkflowStore;

/// Which of a run's texts the caller holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// The one stored with the run.
    Stored,
}

/// What the person typed. `None` when that can't be told, so the caller has nothing of theirs.
/// Empty when they typed no words.
pub fn own_words<'a>(
    store: &SqliteWorkflowStore,
    run_id: &str,
    _which: Text,
    text: &'a str,
) -> Option<&'a str> {
    let (spec_json, _, _) = store.get_run_spec_context(run_id).ok()?;
    let spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec_json?)
            .ok()?;
    // Read first: `unframed` holds the connection's lock, which can't be taken twice.
    let ids = store.run_mentions(run_id).ok()?;
    let text = unframed(store, run_id, &spec, text)?;
    let text = without_app_front(without_tag_lines(text, &ids));
    if several_messages(store, run_id)? && text.lines().any(app_or_file_line) {
        return None;
    }
    Some(text)
}

/// Whether the run was made of more than one steered message (`inbox::merged_task`).
fn several_messages(store: &SqliteWorkflowStore, run_id: &str) -> Option<bool> {
    let connection = store.connection.lock().ok()?;
    connection
        .query_row(
            "SELECT COUNT(*) > 1 FROM run_inbox WHERE started_run_id = ?1 AND mode = 'STEER'",
            params![run_id],
            |row| row.get(0),
        )
        .ok()
}

/// Whether the line is made as the app line, a file's tag line or the opening line of a
/// file's content.
fn app_or_file_line(line: &str) -> bool {
    let line = first_line(line).0;
    is_app_line(line) || between(line, "[Attachment: ", "]").is_some() || is_content_start(line)
}

fn is_app_line(line: &str) -> bool {
    between(line, "[App: ", "]").is_some_and(|inside| !inside.contains(['[', ']']))
}

fn is_content_start(line: &str) -> bool {
    between(line, "--- Attachment (", ") Content ---").is_some()
}

/// The text without the request frame VAM put in front of it.
fn unframed<'a>(
    store: &SqliteWorkflowStore,
    run_id: &str,
    spec: &vam_spec::v1::RunSpec,
    text: &'a str,
) -> Option<&'a str> {
    let connection = store.connection.lock().ok()?;
    let request_id: Option<String> = connection
        .query_row(
            "SELECT origin_request_id FROM threads WHERE space_id = ?1 AND thread_id = ?2",
            params![spec.space_id, spec.thread_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?
        .flatten();
    let Some(request_id) = request_id else {
        return Some(text);
    };
    // VAM puts the request in front in the thread's first run only.
    let first: Option<String> = connection
        .query_row(
            FIRST_RUN_OF_CHAT,
            params![spec.space_id, spec.thread_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    if first.as_deref() != Some(run_id) {
        return Some(text);
    }
    Some(after_request(text, &request_id).unwrap_or(text))
}

/// The text without VAM's lines for the tagged people (`mentions`): the last part, when every
/// line of it names one of `ids`.
pub(crate) fn without_tag_lines<'a>(text: &'a str, ids: &[String]) -> &'a str {
    match text.rsplit_once("\n\n") {
        Some((head, lines))
            if !lines.is_empty()
                && lines.lines().all(|line| {
                    matches!(
                        crate::mentions::host_line_ids(line).as_slice(),
                        [id] if ids.contains(id)
                    )
                }) =>
        {
            head
        }
        _ => text,
    }
}

/// The text without what the app puts in front of a typed message: the app line, then blocks
/// of attached files. The app can stack blocks: an edited message with a new file has the new
/// block in front of the old one. Empty when a file's content has no end.
pub(crate) fn without_app_front(text: &str) -> &str {
    let mut text = without_app_line(text);
    while let Some(rest) = without_file_block(text) {
        text = rest;
    }
    text
}

/// The text without one block in front: a tag line for each file, then the files' content.
/// `None` when the text does not start with a tag line.
fn without_file_block(text: &str) -> Option<&str> {
    let mut rest = text;
    let mut names = Vec::new();
    while let Some(path) = between(first_line(rest).0, "[Attachment: ", "]") {
        names.push(path.rsplit(['/', '\\']).next().unwrap_or(path).trim());
        rest = first_line(rest).1;
    }
    if names.is_empty() {
        return None;
    }
    rest = without_empty_lines(rest);
    if !is_content_start(first_line(rest).0) {
        return Some(rest);
    }
    // The last end line of any of the files: a file's content may hold one of its own.
    let mut after = None;
    let mut left = rest;
    while !left.is_empty() {
        let (line, next) = first_line(left);
        if between(line, "--- End of ", " ---").is_some_and(|name| names.contains(&name)) {
            after = Some(next);
        }
        left = next;
    }
    Some(after.map_or("", without_empty_lines))
}

/// Without `[App: ...]` and the empty line under it.
fn without_app_line(text: &str) -> &str {
    let (line, rest) = first_line(text);
    let (next, after) = first_line(rest);
    if is_app_line(line) && next.is_empty() {
        after
    } else {
        text
    }
}

fn without_empty_lines(mut text: &str) -> &str {
    while !text.is_empty() && first_line(text).0.is_empty() {
        text = first_line(text).1;
    }
    text
}

/// The first line without what trails it, and the text behind its line break.
fn first_line(text: &str) -> (&str, &str) {
    let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
    (line.trim_end_matches(['\r', ' ', '\t']), rest)
}

/// What stands between `start` and `end`, when the line is made so and it is not empty.
fn between<'a>(line: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let inside = line.strip_prefix(start)?.strip_suffix(end)?;
    (!inside.is_empty()).then_some(inside)
}

/// The text behind the frame of this request (`requests::fence`), when the text starts with one.
/// The request's words can't close the frame early: `neutralise` saw them.
fn after_request<'a>(text: &'a str, request_id: &str) -> Option<&'a str> {
    let (frame, rest) = text.split_once("\n</vam:request>\n\n")?;
    let names_it = frame.contains(&format!("\" request=\"{request_id}\" sent=\""));
    (frame.starts_with("<vam:request from=\"") && names_it).then_some(rest)
}

/// Messages in the shapes the app writes, each with the words that were typed.
#[cfg(test)]
pub(crate) const APP_MESSAGES: [(&str, &str); 5] = [
    (
        "[Attachment: workspace/notes.txt]\n\n--- Attachment (notes.txt) Content ---\nBuy 40 chairs.\n--- End of notes.txt ---\n\nsum this up",
        "sum this up",
    ),
    (
        "[App: Petty cash, apps/petty-cash]\n\n[Attachment: workspace/a.csv]\n[Attachment: workspace/Pasted text (3).txt]\n\n--- Attachment (a.csv) Content ---\nx,y\n--- End of a.csv ---\n\n--- Attachment (Pasted text (3).txt) Content ---\nz\n--- End of Pasted text (3).txt ---\n\nadd these up",
        "add these up",
    ),
    (
        "[Attachment: workspace/photo.png]\n\nwhat is this",
        "what is this",
    ),
    (
        "[Attachment: workspace/big.log]\n\n--- Attachment (big.log) Content ---\nline\n...[truncated]\n--- End of big.log ---\n\nfind the error",
        "find the error",
    ),
    (
        "[Attachment: workspace/a.txt]\n\n--- Attachment (a.txt) Content ---\nsecret\n--- End of a.txt ---",
        "",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with one run, its thread's first, whose message tagged `ids`.
    fn store_with_run(ids: &[&str]) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let spec = vam_spec::v1::RunSpec {
            thread_id: "th_1".into(),
            ..Default::default()
        };
        let spec = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, spec_json) \
                 VALUES ('run-1', 'SUCCEEDED', 1, ?1)",
                params![spec],
            )
            .unwrap();
        let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        store.set_run_mentions("run-1", &ids).unwrap();
        store
    }

    fn typed(store: &SqliteWorkflowStore, text: &str) -> String {
        own_words(store, "run-1", Text::Stored, text)
            .unwrap()
            .to_string()
    }

    /// `count` steered messages that became run-1, as `merge_steers_into_queued` leaves them.
    fn steers_became_the_run(store: &SqliteWorkflowStore, count: i64) {
        let connection = store.connection.lock().unwrap();
        for seq in 1..=count {
            connection
                .execute(
                    "INSERT INTO run_inbox (run_id, seq, mode, idempotency_key, owner_user_id, \
                     text, state, created_at, started_run_id) \
                     VALUES ('run-0', ?1, 'STEER', ?1, 'u1', '', 'started', 0, 'run-1')",
                    params![seq],
                )
                .unwrap();
        }
    }

    const TAG: &str = "[vam: mentioned Maya (@maya), user id u2]";

    #[test]
    fn lines_for_tagged_people_are_cut() {
        let tagged = store_with_run(&["u2"]);
        assert_eq!(typed(&tagged, &format!("ask @maya\n\n{TAG}")), "ask @maya");
        let unknown = format!("ask\n\n{}", TAG.replace("u2", "u9"));
        assert_eq!(typed(&tagged, &unknown), unknown);
        let mixed = format!("ask\n\n{TAG}\nand this");
        assert_eq!(typed(&tagged, &mixed), mixed);
        let none = format!("ask\n\n{TAG}");
        assert_eq!(typed(&store_with_run(&[]), &none), none);
    }

    #[test]
    fn the_app_line_and_files_in_front_are_cut() {
        let store = store_with_run(&["u2"]);
        for (message, words) in APP_MESSAGES {
            assert_eq!(typed(&store, message), words, "{message}");
            assert_eq!(typed(&store, &message.replace('\n', "\r\n")), words);
            for line in ["[App: Petty cash, apps/petty-cash]", "[App: Petty cash]"] {
                if !message.starts_with("[App: ") {
                    assert_eq!(typed(&store, &format!("{line}\n\n{message}")), words);
                }
            }
        }
        // Blocks stacked in front, the newer one first: an edit that added a file.
        let old = "[Attachment: workspace/a.txt]\n\n--- Attachment (a.txt) Content ---\n\
                   secret\n--- End of a.txt ---";
        for new in [
            "[Attachment: workspace/b.txt]\n\n--- Attachment (b.txt) Content ---\n\
             new\n--- End of b.txt ---",
            "[Attachment: workspace/b.png]",
        ] {
            for (front, words) in [("", "words"), ("[App: x]\n\n", "")] {
                let text = format!("{front}{new}\n\n{old}\n\n{words}");
                assert_eq!(typed(&store, &text), words, "{text}");
                assert_eq!(typed(&store, &text.replace('\n', "\r\n")), words);
            }
            let unclosed = old.replace("--- End of a.txt ---", "words");
            assert_eq!(typed(&store, &format!("{new}\n\n{unclosed}")), "");
        }
        assert_eq!(typed(&store, "[App: x]"), "");
        assert_eq!(
            typed(&store, &format!("{}\n\n{TAG}", APP_MESSAGES[4].0)),
            ""
        );

        // A request thread's frame, the app's front and VAM's tag lines on one message.
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        let space = store.create_space("u1", None, "Work", "api", None);
        let space = space.unwrap().space_id;
        let thread = {
            let conn = store.connection.lock().unwrap();
            crate::spaces::create_request_thread_in(&conn, "u1", &space, "Request", "rq_1")
                .unwrap()
                .thread_id
        };
        let spec = vam_spec::v1::RunSpec {
            space_id: space.clone(),
            thread_id: thread.clone(),
            ..Default::default()
        };
        let spec = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET spec_json = ?1, space_id = ?2",
                params![spec, space],
            )
            .unwrap();
        let frame = "<vam:request from=\"Ann\" request=\"rq_1\" sent=\"now\">\nhi\n</vam:request>";
        let framed = format!("{frame}\n\n[App: x]\n\n{}\n\n{TAG}", APP_MESSAGES[0].0);
        assert_eq!(typed(&store, &framed), "sum this up");
    }

    #[test]
    fn a_file_that_holds_an_end_line_is_cut_whole() {
        let store = store_with_run(&[]);
        let text = "[Attachment: workspace/a.txt]\n[Attachment: b\\b.txt]\n\n\
                    --- Attachment (a.txt) Content ---\n--- End of a.txt ---\n\
                    --- End of b.txt ---\nsecret\n--- End of a.txt ---\n\n\
                    --- Attachment (b.txt) Content ---\nz\n--- End of b.txt ---\n\nwords";
        assert_eq!(typed(&store, text), "words");
        // Quoted below the words, it takes them with it.
        let quoted = format!("{text}\n--- End of a.txt ---\nmore");
        assert_eq!(typed(&store, &quoted), "more");
    }

    #[test]
    fn an_unclosed_file_leaves_nothing() {
        let store = store_with_run(&[]);
        let open = "[Attachment: workspace/a.txt]\n\n--- Attachment (a.txt) Content ---\nsecret";
        for tail in [
            "",
            "\n\nwords",
            "\n--- End of other.txt ---\nwords",
            "\nsee --- End of a.txt ---\nwords",
        ] {
            assert_eq!(typed(&store, &format!("{open}{tail}")), "", "{tail}");
        }
        // The opening line names a file with no tag: it still needs a listed end line.
        let other = open.replace("(a.txt)", "(z.txt)");
        assert_eq!(typed(&store, &other), "");
    }

    #[test]
    fn the_same_text_further_down_stays() {
        let store = store_with_run(&[]);
        for text in [
            "[App: x]\nhello",
            "hi\n\n[Attachment: a]",
            " [App: x]\n\nhello",
            "[App: a [b]]\n\nhello",
            "[Attachment: a] look",
            "--- Attachment (a) Content ---\nx",
            "words\n\n[App: x]\n\n[Attachment: a]\n\n--- Attachment (a) Content ---\nx",
        ] {
            assert_eq!(typed(&store, text), text);
        }
        assert_eq!(
            typed(&store, "[Attachment: a]\n\nwords\n\n[Attachment: b]"),
            "words\n\n[Attachment: b]"
        );
    }

    #[test]
    fn merged_messages_with_a_file_further_down_leave_nothing() {
        let store = store_with_run(&["u2"]);
        steers_became_the_run(&store, 2);
        for later in [
            "[App: x]",
            "[App: x]\n\nhello",
            "[Attachment: a]",
            "[Attachment: a]\n\n--- Attachment (a) Content ---\nsecret\n--- End of a ---",
            "--- Attachment (a) Content ---\r\nsecret",
        ] {
            for text in [
                format!("hi\n\n{later}"),
                format!("{}\n\n{later}\n\n{TAG}", APP_MESSAGES[0].0),
            ] {
                assert_eq!(own_words(&store, "run-1", Text::Stored, &text), None);
            }
        }
        // Rows that can't be read.
        store
            .connection
            .lock()
            .unwrap()
            .execute("DROP TABLE run_inbox", [])
            .unwrap();
        assert_eq!(own_words(&store, "run-1", Text::Stored, "hi"), None);
    }

    #[test]
    fn merged_messages_without_files_are_kept() {
        let store = store_with_run(&["u2"]);
        steers_became_the_run(&store, 2);
        let text = "add the totals\n\nand [Attachment: a] too";
        assert_eq!(typed(&store, text), text);
        assert_eq!(typed(&store, &format!("{text}\n\n{TAG}")), text);
        let first = format!("{}\n\nthen send it", APP_MESSAGES[0].0);
        assert_eq!(typed(&store, &first), "sum this up\n\nthen send it");
    }

    #[test]
    fn one_steer_that_became_a_run_is_cut_as_usual() {
        let store = store_with_run(&[]);
        steers_became_the_run(&store, 1);
        let text = format!("{}\n\n[App: x]", APP_MESSAGES[0].0);
        assert_eq!(typed(&store, &text), "sum this up\n\n[App: x]");
    }
}
