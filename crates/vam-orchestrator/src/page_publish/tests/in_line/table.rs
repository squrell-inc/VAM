//! Where a publish goes by what is known of the app's data: the table of FA-R73, one test per
//! line, and what goes around it (full-apps FA-R62, FA-R63, FA-R74, FA-R76, FA-R77).

use super::*;

const CHANGE: &str = "alter table snack add column shop text;\n";
const NEXT_CHANGE: &str = "alter table snack add column note text;\n";
const FIRST: &str = "changes/001-shop.sql";
const SECOND: &str = "changes/002-note.sql";

const BUSY: &str = "page_not_saved: the app is busy; publish again in a few seconds";
const CANT_TRY: &str =
    "page_refused: the app's data can't be read now, so the change can't be tried";
const NOT_TRIED: &str = "page_not_saved: the change could not be tried on the app's data; publish \
     again in a few seconds";

impl World {
    fn write_file(&self, file: &str, text: &str) {
        self.chat
            .write(&format!("apps/{SNACKS}/{file}"), text.as_bytes());
    }

    fn remove_file(&self, file: &str) {
        let app = self.chat.node.tree(SESSION).join("apps").join(SNACKS);
        std::fs::remove_file(app.join(file)).unwrap();
    }

    fn old(&self) -> Vec<Option<OldTables>> {
        std::mem::take(&mut self.machine.lock().unwrap().old)
    }
}

/// An app that is published with one change file and has data.
async fn with_a_change() -> World {
    let mut world = World::new().await;
    world.write_small(SNACKS, OTHER_TABLES);
    world.write_file(FIRST, CHANGE);
    world.publish(SNACKS).await.unwrap();
    world.asked();
    world.saves();
    world.old();
    world
}

/// What a publish came to.
struct Outcome {
    /// Its warnings, or why it was refused.
    said: Result<Vec<String>, String>,
    asked: Vec<&'static str>,
    version: i64,
}

/// Publishes such an app again, with a second change file when `new`, on a machine set up by
/// `machine`.
async fn again(new: bool, machine: impl FnOnce(&mut Machine)) -> Outcome {
    let mut world = with_a_change().await;
    if new {
        world.write_file(SECOND, NEXT_CHANGE);
    } else {
        world.write_file("sample.sql", "insert into snack (title) values ('tea');\n");
    }
    world.set(machine);
    let said = world.publish(SNACKS).await.map(|out| warnings(&out));
    assert!(world.line_is_free());
    assert!(world.save_is_refused().await);
    Outcome {
        said,
        asked: world.asked(),
        version: world.version(SNACKS),
    }
}

/// The publish went on to version 2 with these warnings.
#[track_caller]
fn goes_on(outcome: &Outcome, want: &[&str], case: &str) {
    assert_eq!(outcome.said.as_ref().unwrap(), want, "{case}");
    assert_eq!(outcome.version, 2, "{case}");
}

/// The publish was refused with `want`; nothing was stored and nothing prepared.
#[track_caller]
fn refused_with(outcome: &Outcome, want: &str, case: &str) {
    assert_eq!(outcome.said.as_ref().unwrap_err(), want, "{case}");
    assert_eq!(outcome.version, 1, "{case}");
    assert!(!outcome.asked.contains(&"prepare"), "{case}");
}

fn needs(needs: Needs) -> Value {
    says(code::NEEDS_PREPARE, json!({"needs": needs}))
}

/// A machine whose look finds changes to run and whose trial does `trials`.
fn tries(trials: Trials) -> impl FnOnce(&mut Machine) {
    move |machine| {
        machine.look = Some(needs(Needs::Changes));
        machine.trials = trials;
    }
}

fn looks(answer: Value) -> impl FnOnce(&mut Machine) {
    move |machine| machine.look = Some(answer)
}

fn not_tried(why: &str) -> String {
    format!("VAM could not try the app on its data: {why}")
}

// ---- the table (FA-R73), one test per line --------------------------------------------------

#[tokio::test]
async fn line_1_a_busy_app_refuses_the_publish() {
    for new in [false, true] {
        let looked = again(new, looks(says(code::BUSY, json!({})))).await;
        refused_with(&looked, BUSY, "look");
        assert_eq!(looked.asked, ["check", "look"]);
        let tried = again(new, tries(Trials::Says(says(code::BUSY, json!({}))))).await;
        refused_with(&tried, BUSY, "trial");
        assert_eq!(tried.asked, ["check", "look", "trial"]);
    }
}

#[tokio::test]
async fn line_2_without_tables_the_comparison_is_enough() {
    for new in [false, true] {
        let looked = again(new, looks(needs(Needs::Tables))).await;
        goes_on(&looked, &[], "look");
        assert_eq!(looked.asked, ["check", "look", "prepare"]);
        let tried = again(new, tries(Trials::Says(needs(Needs::Tables)))).await;
        goes_on(&tried, &[], "trial");
    }
}

#[tokio::test]
async fn line_3_data_that_cant_be_read_refuses_only_new_changes() {
    let words = "the core's words";
    let lost = "the data is missing from the agent's machine";
    type Set = Box<dyn FnOnce(&mut Machine)>;
    let cases = || -> Vec<(&'static str, Set, &'static str)> {
        let look = |code: &'static str| -> Set { Box::new(looks(says(code, json!({})))) };
        let trial = |trials: Trials| -> Set { Box::new(tries(trials)) };
        vec![
            ("damaged", look(code::DAMAGED), words),
            ("refused", look(code::REFUSED), words),
            ("lost", Box::new(|m: &mut Machine| m.lost = true), lost),
            (
                "damaged in a trial",
                trial(Trials::Says(says(code::DAMAGED, json!({})))),
                words,
            ),
            (
                "refused in a trial",
                trial(Trials::Says(says(code::REFUSED, json!({})))),
                words,
            ),
            (
                "lost before the trial",
                trial(Trials::Fails(crate::small_app::NO_DATA)),
                lost,
            ),
        ]
    };
    for (new, want_refused) in [(false, false), (true, true)] {
        for (case, set, why) in cases() {
            let outcome = again(new, set).await;
            if want_refused {
                refused_with(&outcome, CANT_TRY, case);
            } else {
                goes_on(&outcome, &[&not_tried(why)], case);
                // Nothing is prepared on a machine that has lost the data.
                assert_eq!(outcome.asked.contains(&"prepare"), why != lost, "{case}");
            }
        }
    }

    // It needs a repair: without new changes there is no trial, with them there is one.
    let repair = again(false, looks(needs(Needs::Repair))).await;
    goes_on(&repair, &[&not_tried(words)], "repair");
    assert_eq!(repair.asked, ["check", "look", "prepare"]);
    let repair = again(true, |m| {
        m.look = Some(needs(Needs::Repair));
        m.trials = Trials::Says(says(code::DAMAGED, json!({})));
    })
    .await;
    refused_with(&repair, CANT_TRY, "repair");
    assert_eq!(repair.asked, ["check", "look", "trial"]);

    // What vamd can't read is not looked at.
    for new in [false, true] {
        let mut world = with_a_change().await;
        let data = world.chat.node.data_session(SESSION);
        let mut held = data.held().unwrap();
        held.sets[0].version = None;
        write_held_data(world.chat.node.wm.layout(), SESSION, &held).unwrap();
        if new {
            world.write_file(SECOND, NEXT_CHANGE);
        }
        let out = world.publish(SNACKS).await;
        if new {
            assert_eq!(out.unwrap_err(), CANT_TRY);
        } else {
            assert_eq!(
                warnings(&out.unwrap()),
                [not_tried("the data can't be read")]
            );
        }
        assert_eq!(world.asked(), ["check"]);
    }
}

#[tokio::test]
async fn line_4_a_look_or_a_trial_that_was_fine_goes_on() {
    for new in [false, true] {
        let looked = again(new, looks(json!({"ok": true, "state": state()}))).await;
        goes_on(&looked, &[], "look");
        assert_eq!(looked.asked, ["check", "look", "prepare"]);
        let tried = again(new, tries(Trials::Passes)).await;
        goes_on(&tried, &[], "trial");
        assert_eq!(tried.asked, ["check", "look", "trial", "prepare"]);
    }
    let repaired = again(true, looks(needs(Needs::Repair))).await;
    goes_on(&repaired, &[], "repair");
    assert_eq!(repaired.asked, ["check", "look", "trial", "prepare"]);
}

#[tokio::test]
async fn line_5_a_failing_question_or_a_wrong_number_refuses_the_publish() {
    let words = "page_refused: the core's words";
    let fault = Fault {
        file: "queries.sql".into(),
        line: Some(1),
        place: Some(Place::Question("items".into())),
        wrong: "there is no such column".into(),
        fix: "Check the name.".into(),
    };
    let with_fault = says(code::APP_FAULTS, json!({"faults": [fault.clone()]}));
    let named = format!("page_refused: {fault}");
    // A wrong number of changes is said in the words, with no fault (FA-R66).
    let number = says(code::APP_FAULTS, json!({}));
    let much = says(code::TOO_MUCH_DATA, json!({}));
    let slow = says(code::TOO_SLOW, json!({}));
    let slow_after = says(code::TOO_SLOW, json!({"changes": [FIRST]}));
    for new in [false, true] {
        for (look, trial, want) in [
            (&with_fault, &with_fault, named.as_str()),
            (&number, &number, words),
            (&much, &much, words),
            (&slow, &slow_after, words),
        ] {
            let looked = again(new, looks(look.clone())).await;
            refused_with(&looked, want, "look");
            let tried = again(new, tries(Trials::Says(trial.clone()))).await;
            refused_with(&tried, want, "trial");
        }
    }
}

/// A change that failed, with the fault in `file`.
fn failed_in(file: &str) -> Value {
    let fault = Fault {
        file: file.into(),
        line: Some(1),
        place: None,
        wrong: "NOT NULL constraint failed".into(),
        fix: String::new(),
    };
    says(code::CHANGE_FAILED, json!({"faults": [fault]}))
}

#[tokio::test]
async fn line_6_a_change_that_fails_refuses_only_new_changes() {
    let words = "the core's words";
    let plain = "page_refused: the core's words";
    let stays = "page_refused: the core's words The old app stays.";
    for (case, trial, want) in [
        ("a fault", failed_in(SECOND), plain),
        ("no room", says(code::CHANGE_FAILED, json!({})), stays),
        ("too slow", says(code::TOO_SLOW, json!({})), plain),
    ] {
        let new = again(true, tries(Trials::Says(trial.clone()))).await;
        refused_with(&new, want, case);
        let published = again(false, tries(Trials::Says(trial))).await;
        goes_on(&published, &[&not_tried(words)], case);
        assert_eq!(published.asked, ["check", "look", "trial", "prepare"]);
    }
}

#[tokio::test]
async fn line_6_a_published_file_that_fails_before_a_new_one_asks_for_newer_data() {
    let outcome = again(true, tries(Trials::Says(failed_in(FIRST)))).await;
    refused_with(
        &outcome,
        "page_refused: the core's words\ngo to newer data in the history first",
        "published",
    );
    // Without a new file the publish goes on, and nothing is asked for.
    let outcome = again(false, tries(Trials::Says(failed_in(FIRST)))).await;
    goes_on(&outcome, &[&not_tried("the core's words")], "no new file");
}

#[tokio::test]
async fn line_7_anything_else_refuses_only_new_changes() {
    type Set = Box<dyn FnOnce(&mut Machine)>;
    let cases = || -> Vec<(&'static str, Set)> {
        let trial = |trials: Trials| -> Set { Box::new(tries(trials)) };
        vec![
            (
                "silent look",
                Box::new(|m: &mut Machine| m.silent_look = true),
            ),
            (
                "an unknown code",
                Box::new(looks(says("something_new", json!({})))),
            ),
            ("silent trial", trial(Trials::Closes)),
            ("a machine that can't", trial(Trials::Fails(12))),
            (
                "an unknown code of a trial",
                trial(Trials::Says(says("something_new", json!({})))),
            ),
        ]
    };
    for (case, set) in cases() {
        refused_with(&again(true, set).await, NOT_TRIED, case);
    }
    for (case, set) in cases() {
        goes_on(&again(false, set).await, &[], case);
    }
}

// ---- published change files (FA-R62) --------------------------------------------------------

fn published_and_cant_change(file: &str) -> String {
    format!(
        "page_refused: {file} is published and can't change. Put it back, and add a new file for \
         a new change"
    )
}

#[tokio::test]
async fn a_published_change_file_that_is_gone_renamed_or_edited_is_refused() {
    type Change = fn(&World);
    let cases: [(&str, Change); 3] = [
        ("removed", |world| world.remove_file(FIRST)),
        ("renamed", |world| {
            world.remove_file(FIRST);
            world.write_file("changes/001-store.sql", CHANGE);
        }),
        ("edited", |world| {
            world.write_file(FIRST, "alter table snack add column shop integer;\n")
        }),
    ];
    let mut world = with_a_change().await;
    for (case, change) in cases {
        world.write_file(FIRST, CHANGE);
        let _ = std::fs::remove_file(
            world
                .chat
                .node
                .tree(SESSION)
                .join("apps/snacks/changes/001-store.sql"),
        );
        change(&world);
        let text = world.publish(SNACKS).await.unwrap_err();
        let want = format!("{}\n{}", published_and_cant_change(FIRST), CHANGE.trim());
        assert_eq!(text, want, "{case}");
        assert_eq!(world.version(SNACKS), 1, "{case}");
        // Nothing was asked of the machine.
        assert_eq!(world.asked(), Vec::<&str>::new(), "{case}");
    }
}

/// The reader would ask to rename the files after the gap, which are published too.
#[tokio::test]
async fn a_published_change_file_that_is_removed_before_another_is_told_to_be_put_back() {
    let mut world = with_a_change().await;
    world.write_file(SECOND, NEXT_CHANGE);
    world.publish(SNACKS).await.unwrap();
    world.remove_file(FIRST);
    let text = world.publish(SNACKS).await.unwrap_err();
    let want = format!("{}\n{}", published_and_cant_change(FIRST), CHANGE.trim());
    assert_eq!(text, want);
    assert_eq!(world.version(SNACKS), 2);
}

#[tokio::test]
async fn only_comments_and_spaces_of_a_published_change_file_may_change() {
    let mut world = with_a_change().await;
    world.write_file(
        FIRST,
        "-- where it was bought\nalter table snack\n  add column shop /* a name */ text ;\n",
    );
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 2);
}

#[tokio::test]
async fn a_published_text_of_more_than_4000_characters_is_not_shown() {
    for (length, shown) in [(4000, true), (4001, false)] {
        let mut world = World::new().await;
        world.write_small(SNACKS, OTHER_TABLES);
        // Two bytes each, so that it is characters that are counted.
        let filler = "é".repeat(length - CHANGE.len() - 3);
        let long = format!("{CHANGE}--{filler}\n");
        assert_eq!(long.chars().count(), length);
        world.write_file(FIRST, &long);
        world.publish(SNACKS).await.unwrap();

        world.write_file(FIRST, "alter table snack add column shop integer;\n");
        let text = world.publish(SNACKS).await.unwrap_err();
        let mut want = published_and_cant_change(FIRST);
        if shown {
            want = format!("{want}\n{}", long.trim_end());
        }
        assert_eq!(text, want, "{length}");
    }
}

#[tokio::test]
async fn a_published_change_file_stays_after_the_owner_deleted_the_data() {
    let mut world = with_a_change().await;
    let page = world.page(SNACKS).page_id;
    let facts = vam_storage::VersionFacts {
        at_ms: 9,
        cause: Cause::NewApp,
        who: "alice".into(),
        press: None,
        app_version: None,
    };
    let layout = world.chat.node.wm.layout();
    crate::data_sets::histories(layout)
        .clear(&page, &facts, crate::data_sets::HISTORY_WAIT)
        .unwrap();
    std::fs::remove_dir_all(world.chat.node.tree(SESSION).join("apps/snacks/data")).unwrap();
    world.remove_file(FIRST);
    let text = world.publish(SNACKS).await.unwrap_err();
    assert!(
        text.starts_with(&published_and_cant_change(FIRST)),
        "{text}"
    );
    assert_eq!(world.version(SNACKS), 1);
}

// ---- what the check compares with (FA-R63) --------------------------------------------------

#[tokio::test]
async fn the_check_is_told_the_published_tables_and_how_many_changes_they_have() {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    world.publish(SNACKS).await.unwrap();
    // A first publish has nothing to compare with.
    assert_eq!(world.old(), [None, None]);
    let old = |tables: &str, changes| {
        Some(OldTables {
            tables: tables.to_string(),
            changes,
        })
    };
    world.write_small(SNACKS, OTHER_TABLES);
    world.write_file(FIRST, CHANGE);
    world.publish(SNACKS).await.unwrap();
    assert_eq!(world.old(), [old(TABLES, 0)]);
    world.publish(SNACKS).await.unwrap();
    assert_eq!(world.old(), [old(OTHER_TABLES, 1)]);
}

#[tokio::test]
async fn of_two_publishes_at_once_the_second_is_told_to_publish_again() {
    let mut world = published().await;
    world.write_small(SNACKS, &format!("{TABLES}-- twice\n"));
    world.chat.turn();
    let held = queues().try_idle_turn(SPACE).unwrap();
    let release = async {
        while queues().waiting(SPACE) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        drop(held);
    };
    let (first, second, ()) = tokio::join!(
        world.publish_the_turn(SNACKS),
        world.publish_the_turn(SNACKS),
        release
    );
    let (out, text) = match (first, second) {
        (Ok(out), Err(text)) | (Err(text), Ok(out)) => (out, text),
        other => panic!("one of the two goes on: {other:?}"),
    };
    assert_eq!(out["version"], 2);
    assert_eq!(
        text,
        "page_not_saved: the app was published meanwhile; publish again"
    );
    assert_eq!(world.version(SNACKS), 2);
    assert!(world.line_is_free());
}

// ---- the prepare (FA-R74, FA-R76) -----------------------------------------------------------

fn ran() -> Value {
    json!({"ok": true, "state": state(), "core": {"changes": [FIRST]}})
}

#[tokio::test]
async fn a_prepare_of_missing_changes_is_saved_as_changed_tables_by_the_run() {
    type Set = Box<dyn FnOnce(&mut Machine)>;
    let failed = Trials::Says(failed_in(FIRST));
    let cases: [(&str, bool, Set, Cause); 5] = [
        (
            "passed",
            false,
            Box::new(tries(Trials::Passes)),
            Cause::TablesChanged,
        ),
        // Also when the trial of a published change failed and the publish went on.
        (
            "failed",
            false,
            Box::new(tries(failed)),
            Cause::TablesChanged,
        ),
        (
            "repair and new",
            true,
            Box::new(looks(needs(Needs::Repair))),
            Cause::TablesChanged,
        ),
        // Nobody knows of missing changes then.
        (
            "repair",
            false,
            Box::new(looks(needs(Needs::Repair))),
            Cause::AgentEdit,
        ),
        (
            "none missing",
            true,
            Box::new(looks(json!({"ok": true, "state": state()}))),
            Cause::AgentEdit,
        ),
    ];
    for (case, new, set, cause) in cases {
        let mut world = with_a_change().await;
        if new {
            world.write_file(SECOND, NEXT_CHANGE);
        }
        world.set(set);
        world.set(|m| m.prepares = Prepares::Runs(ran()));
        world.publish(SNACKS).await.unwrap();
        let run = world.chat.run.clone();
        assert_eq!(world.newest_data(SNACKS), (3, cause, run), "{case}");
    }
}

#[tokio::test]
async fn a_prepare_that_fails_after_a_passed_trial_says_that_the_change_worked_on_a_copy() {
    let not_yet = "The change worked on a copy, but not yet on the app's data:";
    let next = "VAM tries again at the next press.";
    for (prepares, why) in [
        (
            Prepares::Says(says(code::CHANGE_FAILED, json!({}))),
            "the core's words.",
        ),
        (Prepares::Closes, "the machine gave no answer."),
        (
            Prepares::Says(json!({"ok": true})),
            "its data was not saved.",
        ),
    ] {
        let outcome = again(true, |m| {
            tries(Trials::Passes)(m);
            m.prepares = prepares;
        })
        .await;
        goes_on(&outcome, &[&format!("{not_yet} {why} {next}")], why);
    }
}

#[tokio::test]
async fn after_a_failed_trial_of_a_published_change_there_is_one_warning() {
    let saved = again(false, |m| {
        tries(Trials::Says(failed_in(FIRST)))(m);
        m.prepares = Prepares::Runs(ran());
    })
    .await;
    goes_on(
        &saved,
        &[&not_tried("the core's words")],
        "the prepare works",
    );

    let failed = again(false, |m| {
        tries(Trials::Says(failed_in(FIRST)))(m);
        m.prepares = Prepares::Says(says(code::CHANGE_FAILED, json!({})));
    })
    .await;
    let own =
        "The app is published, but VAM could not make its tables and screen: the core's words";
    goes_on(&failed, &[own], "the prepare fails too");
}

#[tokio::test]
async fn a_question_that_fails_after_the_changes_are_saved_is_warned_of() {
    let fault = Fault {
        file: "queries.sql".into(),
        line: Some(1),
        place: Some(Place::Question("items".into())),
        wrong: vam_spec::app_core::LATE.into(),
        fix: String::new(),
    };
    let unseen = json!({"ok": true, "core": {"changes": [FIRST], "faults": [fault]}});
    let outcome = again(true, |m| {
        tries(Trials::Passes)(m);
        m.prepares = Prepares::Runs(unseen);
    })
    .await;
    goes_on(
        &outcome,
        &["Saved, but the screen could not be updated: items took too long"],
        "late",
    );
}

#[tokio::test]
async fn vamd_stopped_before_the_prepare_of_a_change_leaves_the_version_and_the_old_data() {
    let mut world = with_a_change().await;
    world.write_file(SECOND, NEXT_CHANGE);
    world.set(|m| {
        tries(Trials::Passes)(m);
        m.prepares = Prepares::Hangs;
    });
    world.chat.turn();
    let asked = async {
        while !world.machine.lock().unwrap().asked.contains(&"prepare") {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        out = world.publish_the_turn(SNACKS) => panic!("the publish ended: {out:?}"),
        () = asked => {}
    }
    assert_eq!(world.version(SNACKS), 2);
    assert_eq!(world.newest_data(SNACKS).0, 2);
    assert!(world.line_is_free());
    assert!(world.save_is_refused().await);
}

// ---- a background job's copy (FA-R77) -------------------------------------------------------

/// An app with a change file in a workspace that is a background job's copy: it has no page yet,
/// so every change file counts as new.
async fn in_a_copy() -> World {
    let world = World::new().await;
    world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
             state, created_at) \
             VALUES ('j', 'alice', 'a', 'main', 't', 'p', ?1, 't', 'r', 't', 'running', 0)",
            [SPACE],
        )
        .unwrap();
    world.write_small(SNACKS, OTHER_TABLES);
    world.write_file(FIRST, CHANGE);
    world
}

#[tokio::test]
async fn a_background_copy_tries_the_change_on_its_data_and_gets_no_prepare() {
    let mut world = in_a_copy().await;
    world.set(tries(Trials::Passes));
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 1);
    assert_eq!(world.asked(), ["check", "check", "look", "trial"]);
    drop(world);

    let mut world = in_a_copy().await;
    world.set(tries(Trials::Says(failed_in(FIRST))));
    let text = world.publish(SNACKS).await.unwrap_err();
    assert_eq!(text, "page_refused: the core's words");
}
