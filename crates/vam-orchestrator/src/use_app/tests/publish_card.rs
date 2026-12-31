//! The card of a publish to a shared app (team-apps TA-R135 to TA-R137, TA-R145), through the
//! real gate. What the publish does after the yes is in `publish_there.rs`.

use vam_storage::{ChunkStore, ManifestFile, ManifestManager, MerkleManifest};

use super::copy::shared_files;
use super::shared_apps::{crm_actions, give, hers, placed, yes, MIRA, OMAR};
use super::*;
use crate::app_place::Link;
use crate::choice_use::tests::card as card_of;
use crate::page_publish::card::PublishPlan;
use crate::page_publish::TOOL as PUBLISH;
use crate::page_share::{Level, Reach};

const PUBLISH_RULE: &str = "builtin:page_publish";
pub(super) const FOLDER: &str = "apps/harbour-crm";
pub(super) const SCREEN: &str = "root = Page(\"CRM\", [])";

/// mira's run with `page_publish` under `rule`.
pub(super) fn publishing(rule: PermissionDecision) -> World {
    let w = hers(&[(PUBLISH_RULE, rule)]);
    // A publish goes by the owner of the App that the run's workspace is in.
    sql(&w, "UPDATE apps SET owner_user_id = ?1", [MIRA]);
    w
}

/// Saves the workspace with these files, as the end of a step does. Gives the manifest's hash.
pub(super) fn saved(w: &World, files: &[(&str, &str)]) -> String {
    let (space, layout) = (space(w), layout());
    let chunks = ChunkStore::new(layout.clone());
    let mut manifest = MerkleManifest::new(space.clone(), None);
    for (path, text) in files {
        manifest.files.push(ManifestFile {
            path: format!("workspace/{path}"),
            size_bytes: text.len() as u64,
            mode_permissions: 0o100644,
            chunks: vec![chunks.put_chunk(text.as_bytes()).unwrap()],
        });
    }
    let hash = ManifestManager::new(layout, chunks)
        .commit_manifest(&manifest)
        .unwrap();
    let round = count(w, "SELECT COUNT(*) FROM turn_commits") + 1;
    sql(
        w,
        "INSERT INTO turn_commits (run_id, session_id, round, log_seq, log_digest, \
         manifest_hash, state, created_at) VALUES (?1, ?2, ?3, 1, 'x', ?4, 'complete', ?3)",
        rusqlite::params![RUN, SESSION, round, hash],
    );
    hash
}

pub(super) fn link(w: &World, page_id: &str, folder: &str, base: i64) {
    let link = Link {
        space_id: space(w),
        path: folder.to_string(),
        page_id: page_id.to_string(),
        base_version: base,
        made_at: crate::spaces::now(),
    };
    assert!(w.store.begin_copy(&link).unwrap());
    assert!(w.store.end_copy(&link, true).unwrap());
}

/// A linked copy of omar's app, saved, on which mira has "change".
pub(super) fn with_copy(rule: PermissionDecision) -> (World, String) {
    let w = publishing(rule);
    let crm = shared_files(&w, "Harbour CRM", Level::Change);
    link(&w, &crm, FOLDER, 1);
    saved(&w, &[("apps/harbour-crm/app.blocks", SCREEN)]);
    (w, crm)
}

pub(super) fn args(title: &str) -> Value {
    json!({ "path": "apps/harbour-crm/app.blocks", "kind": "app", "title": title })
}

pub(super) fn publish(w: &World, call_id: &str, args: Value) -> ToolIntentResponse {
    w.ctx.handle_tool_intent_request(
        &w.store,
        ToolIntentRequest {
            lease: Some(lease()),
            tool_name: PUBLISH.into(),
            arguments: Some(to_args(&args)),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: vam_spec::validation::host_tool_digest(PUBLISH),
            }),
            call_id: call_id.into(),
        },
    )
}

fn field(w: &World, id: &str, column: &str) -> Option<String> {
    let sql = format!("SELECT {column} FROM approvals WHERE request_id = ?1");
    text(w, &sql, [id])
}

fn message(w: &World, id: &str) -> String {
    field(w, id, "approval_message").unwrap()
}

pub(super) fn denied(response: &ToolIntentResponse, part: &str) {
    assert!(is(response, Disposition::Denied), "{response:?}");
    let told = &response.error.as_ref().unwrap().message;
    assert!(told.contains(part), "{part}: {told}");
}

fn is(response: &ToolIntentResponse, disposition: Disposition) -> bool {
    response.disposition == disposition as i32
}

fn cards(w: &World) -> i64 {
    count(
        w,
        "SELECT (SELECT COUNT(*) FROM approvals) + (SELECT COUNT(*) FROM hitl_pending)",
    )
}

/// Another person with a level on the app, beside mira.
fn colleague(w: &World, app: &str, names: &[&str]) {
    for name in names {
        w.store
            .create_user_with_role(name, name, crate::users::UserRole::Member)
            .unwrap();
    }
    let conn = w.store.connection.lock().unwrap();
    for name in names {
        conn.execute(
            "INSERT INTO page_audience_users (page_id, user_id, level, added_at) \
             VALUES (?1, ?2, 'look', 0)",
            rusqlite::params![app, name],
        )
        .unwrap();
    }
}

/// The card of a first call, answered with yes.
pub(super) fn allowed_once(w: &World) -> String {
    let id = card_of(w, &publish(w, "c1", args("Harbour CRM")));
    yes(w, &id);
    id
}

fn kept(w: &World) -> PublishPlan {
    w.store.publish_cleared.take(SESSION, "c1").unwrap()
}

#[tokio::test]
async fn an_allow_and_a_saved_always_still_show_the_card() {
    for rule in [Allow, Ask] {
        let (w, crm) = with_copy(rule);
        save(&w, PUBLISH_RULE, "allow");
        let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
        assert_eq!(
            message(&w, &id),
            "Publish a new version of \"Harbour CRM\" (shared by omar)\nFor 1 person\n\
             Made from version 1"
        );
        assert_eq!(
            card_reason(&w, &id),
            "Publishing a shared app asks every time."
        );
        assert_eq!(field(&w, &id, "amendable_schema_json").unwrap(), "{}");
        assert_eq!(cards(&w), 1);
        let plan: PublishPlan =
            serde_json::from_str(&field(&w, &id, "publish_plan").unwrap()).unwrap();
        assert_eq!((plan.page_id.as_str(), plan.base), (crm.as_str(), 1));
        assert_eq!(plan.people, Reach::People(1));

        yes(&w, &id);
        assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
        assert_eq!(kept(&w), plan);
        // One yes is for one call.
        assert_ne!(assert_asks(&publish(&w, "c1", args("Harbour CRM"))), id);
    }
}

#[test]
fn a_rule_that_denies_shows_no_card() {
    let (w, _) = with_copy(Deny);
    let response = publish(&w, "c1", args("Harbour CRM"));
    assert!(is(&response, Disposition::Denied), "{response:?}");
    assert_eq!(cards(&w), 0);
}

#[tokio::test]
async fn a_publish_from_no_linked_folder_goes_as_before() {
    let w = publishing(Allow);
    saved(&w, &[("apps/harbour-crm/app.blocks", SCREEN)]);
    assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
    let (w, _) = with_copy(Allow);
    // A document from the folder of a copy.
    let page = json!({ "path": "apps/harbour-crm/a.html", "kind": "document", "title": "A" });
    assert_allowed(&publish(&w, "c1", page));
    assert_eq!(cards(&w), 0);
    let (w, _) = with_copy(Ask);
    let page = json!({ "path": "apps/other/app.blocks", "kind": "app", "title": "A" });
    let id = card_of(&w, &publish(&w, "c2", page));
    assert_eq!(field(&w, &id, "publish_plan"), None);
    assert!(!message(&w, &id).starts_with("Publish a new version"));
}

#[tokio::test]
async fn the_path_is_cleaned_before_the_link_is_looked_for() {
    let (w, _) = with_copy(Allow);
    let mut tricky = args("Harbour CRM");
    tricky["path"] = json!("./apps/harbour-crm//app.blocks");
    let id = card_of(&w, &publish(&w, "c1", tricky));
    assert!(message(&w, &id).starts_with("Publish a new version"));
}

#[tokio::test]
async fn each_refusal_shows_no_card_and_stores_nothing() {
    let refused = |change: &dyn Fn(&World, &str), args: Value, part: &str| {
        let (w, crm) = with_copy(Allow);
        change(&w, &crm);
        denied(&publish(&w, "c1", args), part);
        assert_eq!(cards(&w), 0, "{part}");
        assert_eq!(count(&w, "SELECT COUNT(*) FROM pages"), 1, "{part}");
    };
    let title = || args("Harbour CRM");
    refused(
        &|w, crm| give(w, OMAR, crm, Some(Level::Use)),
        title(),
        "level_too_low: ",
    );
    refused(
        &|w, crm| give(w, OMAR, crm, None),
        title(),
        "app_not_found: ",
    );
    refused(
        &|w, _| sql(w, "UPDATE app_copies SET state = 'being_made'", []),
        title(),
        "the folder may be there",
    );
    refused(
        &|w, _| {
            sql(
                w,
                "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
                 main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
                 base_manifest, state, created_at) \
                 VALUES ('j', ?1, '', 'sp_main', '', '', ?2, '', 'r', '', '', 'running', 1)",
                [MIRA, &space(w)],
            )
        },
        title(),
        "publish it from the chat, after you applied the job",
    );
    // The job's copy finds the link of its main workspace.
    refused(
        &|w, _| {
            sql(w, "UPDATE app_copies SET space_id = 'sp_main'", []);
            sql(
                w,
                "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
                 main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
                 base_manifest, state, created_at) \
                 VALUES ('j', ?1, '', 'sp_main', '', '', ?2, '', 'r', '', '', 'running', 1)",
                [MIRA, &space(w)],
            );
        },
        title(),
        "publish it from the chat",
    );
    let newer = |w: &World, by: Option<&str>| {
        sql(w, "UPDATE pages SET current_version = 2", []);
        sql(
            w,
            "INSERT INTO page_versions (page_id, version, manifest_hash, run_id, call_id, \
             bytes_total, asset_count, clean_report, created_at, published_by) \
             SELECT page_id, 2, manifest_hash, '', '', 0, 0, '{}', 1, ?1 FROM page_versions",
            [by],
        );
    };
    refused(
        &|w, _| newer(w, Some(OMAR)),
        title(),
        "version 2 was published by omar since you took your copy (version 1). Take a new copy \
         with use_app and make your change there. Your folder stays as it is",
    );
    refused(
        &|w, _| newer(w, None),
        title(),
        "version 2 was published since you took your copy (version 1)",
    );
    refused(
        &|_, _| {},
        json!({ "path": "apps/harbour-crm/page.json", "kind": "app", "title": "A" }),
        "published from its app.blocks",
    );
    refused(
        &|w, _| sql(w, "DELETE FROM turn_commits", []),
        title(),
        "is not saved yet",
    );
    refused(
        &|w, _| {
            saved(w, &[("apps/harbour-crm/notes.txt", "x")]);
        },
        title(),
        "apps/harbour-crm/app.blocks",
    );
}

#[tokio::test]
async fn what_the_card_says() {
    let w = publishing(Allow);
    let own = placed(
        &w,
        MIRA,
        "apps/own",
        "Line\none \"x\"",
        &manifest(crm_actions()),
    );
    link(&w, &own, FOLDER, 1);
    saved(&w, &[("apps/harbour-crm/app.blocks", SCREEN)]);
    let id = card_of(&w, &publish(&w, "c1", args("Two")));
    assert_eq!(
        message(&w, &id),
        "Publish a new version of \"Line one 'x'\" (your shared app)\nOnly you have it\n\
         Made from version 1\nNew title: \"Two\""
    );

    // Five people, one of them gone.
    let (w, crm) = with_copy(Allow);
    colleague(&w, &crm, &["a", "b", "c", "d", "e"]);
    sql(
        &w,
        "UPDATE users SET deactivated_at = 1 WHERE user_id = 'e'",
        [],
    );
    let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
    assert!(
        message(&w, &id).contains("\nFor 5 people\n"),
        "{}",
        message(&w, &id)
    );

    let (w, _) = with_copy(Allow);
    sql(
        &w,
        "UPDATE pages SET audience = 'org', org_level = 'use'",
        [],
    );
    let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
    assert!(message(&w, &id).contains("\nFor everyone in your company\n"));
}

#[tokio::test]
async fn a_yes_holds_after_a_restart_for_the_save_of_its_card() {
    let (mut w, _) = with_copy(Allow);
    let first = text(&w, "SELECT manifest_hash FROM turn_commits", []).unwrap();
    allowed_once(&w);
    // A later step saved other files, and vamd started again.
    saved(
        &w,
        &[("apps/harbour-crm/app.blocks", "root = Page(\"Other\", [])")],
    );
    w.ctx = context(&w.store);
    assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
    assert_eq!(kept(&w).save.hash, first);
}

#[tokio::test]
async fn a_yes_counts_only_while_what_the_card_said_holds() {
    let after = |change: &dyn Fn(&World, &str), part: &str| {
        let (w, crm) = with_copy(Allow);
        colleague(&w, &crm, &["a"]);
        allowed_once(&w);
        change(&w, &crm);
        denied(&publish(&w, "c1", args("Harbour CRM")), part);
        assert!(w.store.publish_cleared.take(SESSION, "c1").is_none());
        assert!(grants(&w).is_empty(), "{part}: the yes is spent");
        assert_eq!(cards(&w), 1, "{part}");
    };
    after(
        &|w, crm| colleague(w, crm, &["b"]),
        "not as it was when the person was asked",
    );
    after(
        &|w, _| sql(w, "UPDATE pages SET title = 'Renamed'", []),
        "not as it was when the person was asked",
    );
    after(
        &|w, _| {
            let other = shared_files(w, "Harbour CRM", Level::Change);
            sql(w, "UPDATE app_copies SET page_id = ?1", [other]);
        },
        "not as it was when the person was asked",
    );
    after(
        &|w, _| {
            sql(w, "UPDATE pages SET current_version = 2", []);
            sql(w, "UPDATE app_copies SET base_version = 2", []);
        },
        "not as it was when the person was asked",
    );
    after(
        &|w, _| {
            let hash = text(w, "SELECT manifest_hash FROM turn_commits", []).unwrap();
            std::fs::remove_file(layout().manifest_path(&space(w), &hash)).unwrap();
        },
        "files the person was asked about are gone, publish again",
    );
    after(
        &|w, crm| give(w, OMAR, crm, Some(Level::Look)),
        "level_too_low",
    );
    // The app is gone, and the folder is nobody's: the yes was not for an app of one's own.
    after(
        &|w, _| sql(w, "DELETE FROM app_copies", []),
        "not as it was when the person was asked",
    );

    after(
        &|w, _| {
            sql(
                w,
                "UPDATE pages SET audience = 'org', org_level = 'use'",
                [],
            )
        },
        "not as it was when the person was asked",
    );

    // Fewer people need no new card.
    let (w, crm) = with_copy(Allow);
    colleague(&w, &crm, &["a", "b"]);
    allowed_once(&w);
    sql(
        &w,
        "DELETE FROM page_audience_users WHERE user_id = 'b'",
        [],
    );
    assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
    assert_eq!(kept(&w).people, Reach::People(3));
}

#[tokio::test]
async fn a_yes_without_a_plan_asks_again() {
    let (w, _) = with_copy(Allow);
    let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
    sql(&w, "UPDATE approvals SET publish_plan = 'nonsense'", []);
    yes(&w, &id);
    assert_ne!(assert_asks(&publish(&w, "c1", args("Harbour CRM"))), id);
}

#[tokio::test]
async fn of_two_cards_each_yes_is_for_its_own_call() {
    let (w, _) = with_copy(Allow);
    let one = card_of(&w, &publish(&w, "c1", args("One")));
    let two = card_of(&w, &publish(&w, "c2", args("Two")));
    yes(&w, &one);
    assert_ne!(assert_asks(&publish(&w, "c2", args("Two"))), two);
    assert_allowed(&publish(&w, "c1", args("One")));
}
