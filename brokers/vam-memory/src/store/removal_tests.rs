//! What is gone is gone: the removal of facts and messages (ME-R107 to ME-R110), read from the
//! files themselves.

use std::sync::atomic::Ordering;

use serde_json::json;

use super::tests_support::*;
use super::*;
use crate::erase::{erase, EraseCall};
use crate::error::ToolError;
use crate::gate::Caller;
use crate::ingest::{ingest, IngestCall};
use crate::remember::remember;
use crate::rules::Rules;
use crate::testkit::{call, person};

/// The files at or below `dir` that hold `words`. A file that goes while this reads, such as
/// SQLite's journal under a running store, holds nothing any more.
pub(crate) fn files_with(dir: &Path, words: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_with(&path, words));
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => panic!("{}: {e}", path.display()),
        };
        if bytes.windows(words.len()).any(|w| w == words.as_bytes()) {
            found.push(path);
        }
    }
    found
}

fn me() -> Caller {
    person("u1", "a1", "sp1")
}

fn mine() -> Scope {
    Scope::Personal {
        user_id: "u1".into(),
        agent_urn: "a1".into(),
    }
}

fn save(s: &Store, who: &Caller, text: &str, scope: &str, run: &str) -> String {
    let args = json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
    let answer = remember(s, &Rules::default(), &call(who, &args, run, "")).unwrap();
    answer.split_whitespace().nth(1).unwrap().to_string()
}

fn forget(s: &Store, who: &Caller, id: &str, run: &str) -> Result<String, ToolError> {
    let args = json!({ "forget": id });
    remember(s, &Rules::default(), &call(who, &args, run, ""))
}

fn say(s: &Store, who: &Caller, text: &str, run: &str) -> Result<String, ToolError> {
    let args = json!({"text": text, "said_at": "2025-12-31T23:00:00Z"});
    let call = IngestCall {
        caller: who,
        args: &args,
        run_id: run,
        idempotency_key: "",
    };
    ingest(s, &Rules::default(), &call).map(|a| a.replace("Ingested ", ""))
}

fn is_live(s: &Store, id: &str) -> bool {
    s.get("acme", id).unwrap().is_some()
}

fn with_vector(s: &Store, id: &str) {
    let f = s.get("acme", id).unwrap().unwrap();
    let row = VectorRow {
        fact_id: f.id.clone(),
        scope_key: f.scope_key.clone(),
        record_id: "m1".into(),
        dims: 64,
        text_sha256: sha256_hex(&f.text),
        at: fmt_ts(t0()),
        vector: vec![0.123_456_79; 64],
    };
    s.upsert("acme", &[row]).unwrap();
}

/// Enough rows, of every length, that the file has moved many of them between its pages.
fn fill(s: &Store, n: usize) -> Vec<(String, String)> {
    let one = |i: usize| {
        let word = format!("Marker{i:04}word");
        let text = format!("{word} {}", "and some more of it ".repeat(i % 13));
        let id = if i.is_multiple_of(3) {
            save(s, &me(), text.trim(), "space", "run-of-the-space")
        } else {
            say(s, &me(), text.trim(), &format!("run{i}")).unwrap()
        };
        (id, word)
    };
    (0..n).map(one).collect()
}

#[test]
fn no_file_holds_the_words_after_a_forget() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let all = fill(&s, 240);
    for (id, _) in &all {
        with_vector(&s, id);
    }
    for i in [0, 1, 77, 120, 238, 239] {
        let (id, word) = &all[i];
        let sha = s.get("acme", id).unwrap().map(|f| sha256_hex(&f.text));
        assert_eq!(files_with(d.path(), word).len(), 1, "{word} is there first");
        assert!(forget(&s, &me(), id, "").unwrap().starts_with("Forgot"));
        // At the moment of the answer, with the service still running.
        for gone in [word.as_str(), &word.to_lowercase(), &sha.unwrap()] {
            assert!(files_with(d.path(), gone).is_empty(), "{gone}");
        }
        assert_eq!(s.vector_count("acme", id), 0);
    }
    // Everything else is as it was.
    let found = s.search("acme", &mine(), "Marker0002word", 5).unwrap();
    assert_eq!(found[0].id, all[2].0);
    assert_eq!(s.vector_count("acme", &all[2].0), 1);
    let live = all.iter().filter(|(id, _)| is_live(&s, id)).count();
    assert_eq!(live, all.len() - 6);
}

fn swap(s: &Store, text: &str, old: &str, run: &str) -> Result<String, ToolError> {
    let args =
        json!({"text": text, "category": "preference", "scope": "personal", "replaces": old});
    remember(s, &Rules::default(), &call(&me(), &args, run, ""))
}

#[test]
fn no_file_holds_the_words_after_a_replace() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    fill(&s, 60);
    say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    let old = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    with_vector(&s, &old);
    let a = swap(&s, "Berth at Ibisfloor", &old, "run2").unwrap();
    assert!(a.contains(", replaced f_"), "{a}");
    for gone in ["Otterriver", "otterriver", "Heronlake", "heronlake"] {
        assert!(files_with(d.path(), gone).is_empty(), "{gone}");
    }
    assert_eq!(s.search("acme", &mine(), "Ibisfloor", 5).unwrap().len(), 1);
}

#[test]
fn replace_is_one_transaction() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let old = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let a = swap(&s, "Berth at Ibisfloor", &old, "run2").unwrap();
    let new = a.split_whitespace().nth(1).unwrap();
    // The old fact's end and the new fact's start are neighbours, with one time. That neither is
    // there without the other: `a_failure_mid_replace_keeps_the_old_fact`.
    let events = s.events("acme").unwrap();
    let [.., end, start] = events.as_slice() else {
        panic!("{events:?}")
    };
    assert_eq!(
        (end.kind.as_str(), end.fact_id.as_str()),
        ("retired", old.as_str())
    );
    assert_eq!(
        (start.kind.as_str(), start.fact_id.as_str()),
        ("added", new)
    );
    assert_eq!(end.recorded, start.recorded);
}

#[test]
fn a_failure_mid_replace_keeps_the_old_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let message = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    let old = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let n = s.events("acme").unwrap().len();
    s.fail_after_event.store(true, Ordering::SeqCst);
    swap(&s, "Berth at Ibisfloor", &old, "run2").unwrap_err();
    s.fail_after_event.store(false, Ordering::SeqCst);
    assert!(is_live(&s, &old) && is_live(&s, &message));
    assert_eq!(s.events("acme").unwrap().len(), n);
    assert!(files_with(d.path(), "Otterriver").len() == 1);
    assert!(s
        .search("acme", &mine(), "Ibisfloor", 5)
        .unwrap()
        .is_empty());
    // Nothing was removed, so there is nothing to finish.
    assert!(s.finish_removals("acme").unwrap());
}

#[test]
fn an_unfinished_replace_is_answered_when_it_is_asked_again() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let old = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    s.fail_rewrite.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        let err = swap(&s, "Berth at Ibisfloor", &old, "run2").unwrap_err();
        assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
        assert!(!is_live(&s, &old));
    }
    s.fail_rewrite.store(false, Ordering::SeqCst);
    // The first call saved the new text, so there is still one of it.
    let a = swap(&s, "Berth at Ibisfloor", &old, "run2").unwrap();
    let end = format!("(personal, already saved), replaced {old} (personal)");
    assert!(a.ends_with(&end), "{a}");
    assert_eq!(s.count_live("acme", &mine()).unwrap().0, 1);
    assert!(files_with(d.path(), "Otterriver").is_empty());
    let err = swap(&s, "Berth at Ibisfloor", &old, "run3").unwrap_err();
    assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
}

#[test]
fn a_replace_that_was_answered_later_is_not_done_twice() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    for forget in [false, true] {
        let old = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
        let args = match forget {
            true => json!({ "forget": old }),
            false => json!({"text": "Berth at Ibisfloor", "category": "preference",
                "scope": "personal", "replaces": old}),
        };
        let key = if forget { "k2" } else { "k1" };
        let ask = || remember(&s, &Rules::default(), &call(&me(), &args, "run2", key));
        s.fail_rewrite.store(true, Ordering::SeqCst);
        ask().unwrap_err();
        s.fail_rewrite.store(false, Ordering::SeqCst);
        assert!(ask().unwrap().contains(&old));
        // It was said, so the id is gone like any other.
        let err = swap(&s, "Berth at Egretcorner", &old, "run3").unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
        let err = self::forget(&s, &me(), &old, "run3").unwrap_err();
        assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
    }
}

#[test]
fn a_message_with_an_unfinished_forget_is_not_replaced() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let message = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    s.fail_rewrite.store(true, Ordering::SeqCst);
    forget(&s, &me(), &message, "run2").unwrap_err();
    s.fail_rewrite.store(false, Ordering::SeqCst);
    let err = swap(&s, "Berth at Ibisfloor", &message, "run3").unwrap_err();
    assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
    forget(&s, &me(), &message, "run4").unwrap();
}

#[test]
fn no_file_holds_the_words_of_an_expired_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let kept = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    clock.advance(Duration::days(91));
    assert_eq!(s.retire_unused("acme", &mine()).unwrap(), vec![id]);
    assert!(files_with(d.path(), "Otterriver").is_empty());
    assert!(files_with(d.path(), "otterriver").is_empty());
    // Nobody asked for it, so the message stays.
    assert!(is_live(&s, &kept));
}

#[test]
fn an_idle_scope_is_retired_daily() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let a = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let b = save(&s, &me(), "Desk at Ibisfloor", "space", "run1");
    clock.advance(Duration::days(91));
    let broker = crate::MemoryBroker::new(s, Rules::default());
    crate::cleanup::remove_expired(&broker);
    for id in [&a, &b] {
        let why = gone_why(broker.store(), "acme", id);
        assert_eq!(why.as_deref(), Some("unused"));
    }
    for word in ["Otterriver", "Ibisfloor"] {
        assert!(files_with(d.path(), word).is_empty(), "{word}");
    }
}

#[test]
fn the_word_index_holds_no_word_of_a_gone_fact() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    save(&s, &me(), "Desk at Ibisfloor", "personal", "run2");
    forget(&s, &me(), &id, "run3").unwrap();
    let terms: Vec<String> = s
        .with_conn("acme", |c| {
            c.execute_batch(
                "CREATE VIRTUAL TABLE temp.terms USING fts5vocab(main, facts_fts, row)",
            )?;
            let mut st = c.prepare("SELECT term FROM temp.terms ORDER BY term")?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .unwrap();
    assert_eq!(terms, ["at", "desk", "ibisfloor"]);
}

#[test]
fn a_gone_fact_leaves_ids_and_dates_only() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let before = s.events("acme").unwrap();
    assert!(before[0].text_sha256.is_some());
    forget(&s, &me(), &id, "run2").unwrap();
    let after = s.events("acme").unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].text_sha256, None);
    let detail: serde_json::Value =
        serde_json::from_str(after[0].detail.as_deref().unwrap()).unwrap();
    assert_eq!(
        detail,
        json!({"scope": "personal", "user_id": "u1", "agent_urn": "a1", "space_id": null,
            "source": "said", "run_id": "run1", "thread_id": "th1"})
    );
    assert_eq!(after[0].recorded, before[0].recorded);
    assert_eq!(after[1].why.as_deref(), Some("forgotten"));
}

#[test]
fn events_change_in_no_other_way() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let live = save(&s, &me(), "Desk at Ibisfloor", "personal", "run1");
    let gone = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    s.with_conn("acme", |c| {
        let clear = "UPDATE events SET text_sha256 = NULL, \
                     detail = json_remove(detail, '$.category', '$.lobe')";
        let refused = |sql: String| {
            let e = c.execute(&sql, []).unwrap_err().to_string();
            assert!(e.contains("append-only"), "{sql}: {e}");
        };
        // Not for a live fact, not even this change.
        refused(format!("{clear} WHERE fact_id = '{live}'"));
        c.execute(
            "INSERT INTO events (id, tenant, scope_key, kind, fact_id, why, valid_from, recorded) \
             VALUES ('e1', 'acme', 'k', 'retired', ?1, 'forgotten', 't', 't')",
            [&gone],
        )?;
        let added = format!("WHERE kind = 'added' AND fact_id = '{gone}'");
        for set in [
            "id = 'x'",
            "tenant = 'x'",
            "scope_key = 'x'",
            "kind = 'pinned'",
            "fact_id = 'x'",
            "why = 'x'",
            "valid_from = 'x'",
            "recorded = 'x'",
            "detail = NULL",
            "detail = json_set(detail, '$.run_id', 'x')",
            "text_sha256 = 'x'",
            "rowid = 99",
        ] {
            refused(format!("UPDATE events SET {set} {added}"));
            // Nor together with the change that is allowed.
            if !set.starts_with("detail") && !set.starts_with("text") {
                refused(format!("{clear}, {set} {added}"));
            }
        }
        refused("DELETE FROM events".into());
        assert_eq!(c.execute(&format!("{clear} {added}"), [])?, 1);
        Ok(())
    })
    .unwrap();
}

// ---- unfinished removals (ME-R108) ----

#[test]
fn an_unfinished_removal_is_finished_at_the_next_call() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    save(&s, &me(), "Desk at Ibisfloor", "personal", "run1");
    s.fail_rewrite.store(true, Ordering::SeqCst);
    let err = forget(&s, &me(), &id, "run2").unwrap_err();
    assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
    // It is in no answer, and other calls go on.
    assert!(s
        .search("acme", &mine(), "Otterriver", 5)
        .unwrap()
        .is_empty());
    save(&s, &me(), "Lunch at noon", "personal", "run3");
    // Asking again says the same as long as it is not done.
    let err = forget(&s, &me(), &id, "run3").unwrap_err();
    assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
    s.fail_rewrite.store(false, Ordering::SeqCst);
    save(&s, &me(), "Tea at four", "personal", "run4");
    assert!(files_with(d.path(), "otterriver").is_empty());
    assert!(files_with(d.path(), "Otterriver").is_empty());
}

#[test]
fn an_unfinished_removal_is_finished_at_start() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    s.fail_rewrite.store(true, Ordering::SeqCst);
    forget(&s, &me(), &id, "run2").unwrap_err();
    drop(s);
    let (s, _) = store(d.path());
    let broker = crate::MemoryBroker::new(s, Rules::default());
    let owing = crate::cleanup::find(&broker).unwrap();
    assert_eq!(owing, ["acme"]);
    crate::cleanup::clean(&broker, &owing);
    assert!(broker.at_work().is_empty());
    assert!(files_with(d.path(), "otterriver").is_empty());
    assert!(crate::cleanup::find(&broker).unwrap().is_empty());
}

#[test]
fn a_second_forget_finishes_the_first() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    s.fail_rewrite.store(true, Ordering::SeqCst);
    forget(&s, &me(), &id, "run2").unwrap_err();
    s.fail_rewrite.store(false, Ordering::SeqCst);
    // Not for somebody else, and not for a pin.
    let other = person("u2", "a1", "sp1");
    let err = forget(&s, &other, &id, "run9").unwrap_err();
    assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
    let answer = forget(&s, &me(), &id, "run3").unwrap();
    assert_eq!(answer, format!("Forgot {id} (personal)"));
    assert!(files_with(d.path(), "otterriver").is_empty());
    // Now it was said, so it is gone like any other.
    let err = forget(&s, &me(), &id, "run4").unwrap_err();
    assert!(err.message.starts_with("memory_not_found:"), "{err:?}");
}

#[test]
fn a_forget_still_removes_its_fact_while_another_removal_is_unfinished() {
    let d = tempfile::tempdir().unwrap();
    let (s, clock) = store(d.path());
    let expired = save(&s, &me(), "Desk at Ibisfloor", "personal", "run0");
    clock.advance(Duration::days(91));
    let a = save(&s, &me(), "Berth at Otterriver", "space", "run1");
    let b = save(&s, &me(), "Lunch at Egretcorner", "space", "run1");
    // `save` looks at the Space only, so the first forget meets the expired fact.
    assert!(is_live(&s, &expired));
    s.fail_rewrite.store(true, Ordering::SeqCst);
    for id in [&a, &b] {
        let err = forget(&s, &me(), id, "run2").unwrap_err();
        assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
        assert!(!is_live(&s, id));
    }
    assert!(!is_live(&s, &expired));
    s.fail_rewrite.store(false, Ordering::SeqCst);
    for id in [&a, &b] {
        let answer = forget(&s, &me(), id, "run3").unwrap();
        assert_eq!(answer, format!("Forgot {id} (space)"));
    }
    for word in ["Otterriver", "Egretcorner", "Ibisfloor"] {
        assert!(files_with(d.path(), word).is_empty(), "{word}");
    }
}

#[test]
fn a_retried_forget_answers_only_when_the_words_are_gone() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let args = json!({ "forget": id });
    let again = |key: &str| remember(&s, &Rules::default(), &call(&me(), &args, "run2", key));
    s.fail_rewrite.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        let err = again("k1").unwrap_err();
        assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
    }
    s.fail_rewrite.store(false, Ordering::SeqCst);
    // Another key, then both keys again: each gets the answer.
    for key in ["k2", "k2", "k1"] {
        assert_eq!(again(key).unwrap(), format!("Forgot {id} (personal)"));
    }
    assert!(files_with(d.path(), "Otterriver").is_empty());
}

// ---- the messages of a run (ME-R109) ----

#[test]
fn forget_removes_the_runs_messages() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let first = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    let second = say(&s, &me(), "It is a Plovership", "run1").unwrap();
    let later = say(&s, &me(), "Boats are fun", "run2").unwrap();
    // The run that asks need not have a name for this.
    forget(&s, &me(), &id, "").unwrap();
    for message in [&first, &second] {
        let why = gone_why(&s, "acme", message);
        assert_eq!(why.as_deref(), Some("forgotten"));
    }
    for word in ["Otterriver", "Heronlake", "Plovership"] {
        assert!(files_with(d.path(), word).is_empty(), "{word}");
    }
    assert!(is_live(&s, &later));
}

#[test]
fn a_fact_with_no_run_removes_no_message() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "");
    let message = say(&s, &me(), "My boat is the Heronlake", "").unwrap();
    forget(&s, &me(), &id, "run3").unwrap();
    assert!(is_live(&s, &message));
}

#[test]
fn the_other_facts_of_the_run_stay() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let other = save(&s, &me(), "Desk at Ibisfloor", "personal", "run1");
    let shared = save(&s, &me(), "Standup at nine", "space", "run1");
    forget(&s, &me(), &id, "run2").unwrap();
    assert!(is_live(&s, &other) && is_live(&s, &shared));
}

#[test]
fn a_message_that_arrives_after_the_forget_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    forget(&s, &me(), &id, "run2").unwrap();
    let err = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap_err();
    assert!(err.message.starts_with("memory_refused:"), "{err:?}");
    assert!(files_with(d.path(), "Heronlake").is_empty());
    assert!(say(&s, &me(), "Boats are fun", "run5").is_ok());
}

#[test]
fn another_persons_message_stays() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let other = person("u2", "a1", "sp1");
    // A Space fact that u2 saved and u1 has forgotten: u2's own message is u2's.
    let id = save(&s, &other, "Standup at nine", "space", "run1");
    let message = say(&s, &other, "Remember the standup", "run1").unwrap();
    forget(&s, &me(), &id, "run2").unwrap();
    assert!(is_live(&s, &message));
    // Forgotten by the one who saved it, the message goes along.
    let id = save(&s, &other, "Standup at ten", "space", "run1");
    forget(&s, &other, &id, "run3").unwrap();
    assert!(!is_live(&s, &message));
}

#[test]
fn forgetting_a_message_keeps_its_facts() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let fact = save(&s, &me(), "Berth at Otterriver", "personal", "run1");
    let message = say(&s, &me(), "My boat is the Heronlake", "run1").unwrap();
    let second = say(&s, &me(), "It is a Plovership", "run1").unwrap();
    forget(&s, &me(), &message, "run2").unwrap();
    assert!(!is_live(&s, &message));
    assert!(is_live(&s, &fact) && is_live(&s, &second));
}

/// How long a forget takes with as many messages as one person and agent may have, each with a
/// vector (goal: 2 s). Run it with `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn the_time_of_a_forget_at_the_message_cap() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = store(d.path());
    let id = say(&s, &me(), "My boat is the Heronlake", "run0").unwrap();
    s.with_conn("acme", |c| {
        let tx = c.transaction()?;
        for i in 1..EPISODE_CAP {
            let id = format!("f_{i:026}");
            let words = (0..35).map(|w| format!("w{}", (i * 31 + w * 977) % 9000));
            let text = words.collect::<Vec<_>>().join(" ");
            insert_fact_rows(
                &tx,
                &FactRows {
                    tenant: "acme",
                    fact_id: &id,
                    scope_key: &mine().key(),
                    scope_kind: "personal",
                    user_id: Some("u1"),
                    agent_urn: Some("a1"),
                    space_id: None,
                    text: &text,
                    category: EPISODE,
                    lobe: EPISODE,
                    pinned: false,
                    source: SOURCE_SAID,
                    run_id: Some(&format!("run{i}")),
                    thread_id: None,
                    valid_from: "t",
                    recorded: "t",
                },
            )?;
            tx.execute(
                "INSERT INTO fact_vectors VALUES (?1, ?2, 'm1', 1536, 'h', 't', randomblob(6144))",
                [&id, &mine().key()],
            )?;
        }
        Ok(tx.commit()?)
    })
    .unwrap();
    let size = std::fs::metadata(tenant_db_path(d.path(), "acme")).unwrap();
    let started = std::time::Instant::now();
    forget(&s, &me(), &id, "run-of-the-forget").unwrap();
    println!("{} MB: {:?}", size.len() >> 20, started.elapsed());
    assert!(files_with(d.path(), "Heronlake").is_empty());
}

// ---- a file of version 6 ----

/// One agent's list of `u1`, as version 6 kept it. `rows` adds what a test needs.
fn version_6_file(dir: &Path, rows: &str) {
    std::fs::create_dir_all(dir.join("tenants")).unwrap();
    let conn = Connection::open(tenant_db_path(dir, "acme")).unwrap();
    for sql in &MIGRATIONS[..6] {
        conn.execute_batch(sql).unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 6").unwrap();
    let rows = rows.replace("MINE", &mine().key());
    conn.execute_batch(&rows).unwrap();
}

/// A live row of the list: `(id, lobe, run)`.
fn kept(id: &str, lobe: &str, run: &str) -> String {
    format!(
        "INSERT INTO facts (id, tenant, scope_key, scope, user_id, agent_urn, text, category, \
         lobe, source, run_id, valid_from, recorded) VALUES ('{id}', 'acme', 'MINE', 'personal', \
         'u1', 'a1', 'text of {id}', 'preference', '{lobe}', 'said', '{run}', \
         '2025-12-31T00:00:00.000Z', '2025-12-31T00:00:00.000Z');"
    )
}

/// A row of the list that was forgotten and that nobody was told of.
fn untold(id: &str, scope_key: &str, message: u8) -> String {
    format!(
        "INSERT INTO events (id, tenant, scope_key, kind, fact_id, why, valid_from, recorded) \
         VALUES ('gone-{id}', 'acme', '{scope_key}', 'retired', '{id}', 'forgotten', \
         '2025-12-31T00:00:00.000Z', '2025-12-31T00:00:00.000Z'); \
         INSERT INTO unconfirmed (fact_id, scope_key, message) \
         VALUES ('{id}', '{scope_key}', {message});"
    )
}

fn delete_agent_list(s: &Store, agent: &str, key: &str) -> serde_json::Value {
    let mut who = person("u1", agent, "");
    who.thread.clear();
    let args = json!({"all": "agent"});
    let call = EraseCall {
        caller: &who,
        args: &args,
        idempotency_key: key,
    };
    erase(s, &call).unwrap()
}

#[test]
fn a_delete_counts_no_message_that_went_long_ago() {
    let d = tempfile::tempdir().unwrap();
    let other = Scope::Personal {
        user_id: "u1".into(),
        agent_urn: "a2".into(),
    };
    // `f_old` and `f_older` went in an earlier cleanup. Another one is still owed: the run of the
    // forgotten `f_gone` has a message.
    let rows = [
        kept("f_live", "profile", "run1"),
        untold("f_old", "MINE", 1),
        untold("f_older", &other.key(), 1),
        kept("f_said", EPISODE, "run2"),
        "INSERT INTO events (id, tenant, scope_key, kind, fact_id, why, detail, valid_from, \
         recorded) VALUES \
         ('e1', 'acme', 'MINE', 'added', 'f_gone', NULL, \
          json_object('scope', 'personal', 'lobe', 'profile', 'run_id', 'run2', 'user_id', 'u1'), \
          'at', 'at'), \
         ('e2', 'acme', 'MINE', 'retired', 'f_gone', 'forgotten', NULL, 'at', 'at'); \
         INSERT INTO upkeep (task) VALUES ('earlier-file');"
            .to_string(),
    ];
    version_6_file(d.path(), &rows.concat());
    let (s, _) = store(d.path());
    assert_eq!(delete_agent_list(&s, "a1", "k1"), json!({"deleted": 1}));
    assert_eq!(delete_agent_list(&s, "a2", "k2"), json!({"deleted": 0}));
}

#[test]
fn migration_7_keeps_keys_and_unanswered_facts() {
    let d = tempfile::tempdir().unwrap();
    let rows = [
        untold("f_fact", "MINE", 0),
        untold("f_message", "MINE", 1),
        "INSERT INTO idempotency (scope_key, key, result, event_id, recorded) \
         VALUES ('MINE', 'k0', 'Forgot f_fact', 'gone-f_fact', 'at');"
            .to_string(),
    ];
    version_6_file(d.path(), &rows.concat());
    let (s, _) = store(d.path());
    let rows = |sql: &str| {
        s.with_conn("acme", |c| {
            let mut st = c.prepare(sql)?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<Result<Vec<String>, _>>()?)
        })
        .unwrap()
    };
    assert_eq!(
        rows("SELECT CAST(user_version AS TEXT) FROM pragma_user_version"),
        ["7"]
    );
    assert_eq!(
        rows("SELECT key || ' ' || result || ' ' || COALESCE(gone, '-') FROM idempotency"),
        ["k0 Forgot f_fact -"]
    );
    assert_eq!(
        rows("SELECT fact_id || ' ' || COALESCE(batch, '-') FROM unconfirmed"),
        ["f_fact -"]
    );
    // The fact was not answered, so the next delete of its list counts it.
    assert_eq!(delete_agent_list(&s, "a1", "k1"), json!({"deleted": 1}));
}
