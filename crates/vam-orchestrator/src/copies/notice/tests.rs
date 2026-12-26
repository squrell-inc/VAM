use vam_e2e::object_storage::Fault;
use vam_storage::copy_format::TakeOver;

use super::super::round::Ended;
use super::super::test_lab::{CopiesLab, BUCKET, FOLDER};
use super::*;
use crate::data_sets::removals::RemovalKind::Data;

const MINUTE: i64 = 60_000;

/// One record: for whom, its text, how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    user: String,
    title: String,
    body: String,
    severity: String,
    action: serde_json::Value,
    resolved: Option<String>,
}

/// Without those of VAM's built-in operator, who gets each one too.
fn told(lab: &CopiesLab) -> Vec<Told> {
    let conn = lab.store.connection.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT user_id, title, body, severity, action, resolved_reason, resolved_at
             FROM notifications
             WHERE kind = 'copies.stopped' AND user_id <> 'operator' ORDER BY rowid",
        )
        .unwrap();
    let rows = stmt.query_map([], |r| {
        Ok(Told {
            user: r.get(0)?,
            title: r.get(1)?,
            body: r.get(2)?,
            severity: r.get(3)?,
            action: serde_json::from_str(&r.get::<_, String>(4)?).unwrap(),
            resolved: r.get::<_, Option<i64>>(6)?.and(r.get(5)?),
        })
    });
    rows.unwrap().map(Result::unwrap).collect()
}

fn open(lab: &CopiesLab) -> Vec<Told> {
    let all = told(lab).into_iter();
    all.filter(|told| told.resolved.is_none()).collect()
}

/// A node with an operator, an admin, one of each that is switched off, and somebody else.
fn staffed() -> (CopiesLab, String) {
    let lab = CopiesLab::with_copies();
    for (name, role, off) in [
        ("olga", "operator", "NULL"),
        ("adam", "org_admin", "NULL"),
        ("gone", "operator", "5"),
    ] {
        lab.add_user(name);
        lab.sql(&format!(
            "UPDATE users SET role = '{role}', deactivated_at = {off} WHERE user_id = '{name}'"
        ));
    }
    let page = lab.app("secret-app-name", &[("a", b"1")]);
    lab.good_round();
    (lab, page)
}

fn fail(lab: &CopiesLab) {
    lab.storage
        .before(|_| Some(Fault::Answer(403, "AccessDenied".into())));
    assert!(matches!(lab.round(), Ended::Failed(_)));
}

fn minutes(lab: &CopiesLab, n: i64) {
    for _ in 0..n {
        look(&lab.store, MINUTE);
    }
}

#[test]
fn one_hour_then_once_a_day() {
    let (lab, _) = staffed();
    fail(&lab);
    assert_eq!(lab.view()["state"], "failing");
    minutes(&lab, 59);
    assert_eq!(told(&lab), []);
    assert_eq!(lab.view()["state"], "failing");
    minutes(&lab, 1);
    assert_eq!(lab.view()["state"], "stopped");
    let first = told(&lab);
    let users: Vec<&str> = first.iter().map(|told| told.user.as_str()).collect();
    assert_eq!(users, ["adam", "olga"], "only active operators and admins");
    assert!(first.iter().all(|told| told.severity == "warn"));

    // More failed rounds and a whole day add nothing, and then there is one more.
    for _ in 0..23 {
        fail(&lab);
        minutes(&lab, 60);
    }
    minutes(&lab, 59);
    assert_eq!(told(&lab).len(), 2);
    minutes(&lab, 1);
    assert_eq!(told(&lab).len(), 4);
    assert_eq!(open(&lab).len(), 2, "the older ones are closed");
    minutes(&lab, 24 * 60);
    assert_eq!(told(&lab).len(), 6);
}

/// The hour also counts for one app of many, while the storage works.
#[test]
fn one_app_that_waits_an_hour_counts() {
    let (lab, page) = staffed();
    // An owner of data that can't be read was told already.
    std::fs::write(lab.history_path(&page), b"not a history").unwrap();
    assert!(matches!(lab.round(), Ended::Done));
    minutes(&lab, 120);
    assert_eq!(told(&lab), []);
    assert_eq!(lab.view()["state"], "working");
    assert_eq!(lab.view()["problems"][0]["code"], "data_unreadable");

    let other = lab.app("other", &[("a", b"1")]);
    lab.good_other(&other);
    let folder = lab.copy(&other).folder.unwrap();
    let list = format!("{}/{folder}/list", CopiesLab::path(&lab.current()));
    lab.storage.place(&list, b"another's", Some("aa"));
    lab.save(&other, &[("a", b"2")]);
    lab.round();
    minutes(&lab, 59);
    assert_eq!(told(&lab), []);
    minutes(&lab, 1);
    let body = open(&lab)[0].body.clone();
    assert!(body.contains("something other than this machine"), "{body}");
    assert!(body.contains("1 app waits"), "{body}");
}

impl CopiesLab {
    fn good_other(&self, page: &str) {
        self.round();
        self.round();
        self.assert_copied(page);
    }
}

#[test]
fn a_restart_neither_repeats_nor_forgets() {
    let (lab, _) = staffed();
    fail(&lab);
    minutes(&lab, 40);
    let lab = lab.restarted();
    assert_eq!(told(&lab), []);
    // The time vamd didn't run doesn't count.
    lab.time_passes(super::super::test_lab::DAY);
    minutes(&lab, 19);
    assert_eq!(told(&lab), []);
    minutes(&lab, 1);
    assert_eq!(told(&lab).len(), 2);

    let lab = lab.restarted();
    fail(&lab);
    minutes(&lab, 60 * 24 - 1);
    assert_eq!(told(&lab).len(), 2);
    assert_eq!(lab.view()["state"], "stopped");
    minutes(&lab, 1);
    assert_eq!(told(&lab).len(), 4);
}

#[test]
fn the_notice_says_why_and_that_deletions_wait() {
    let (lab, page) = staffed();
    lab.app("another", &[("a", b"1")]);
    lab.good_round();
    lab.delete(&page, Data);
    fail(&lab);
    minutes(&lab, 60);
    let told = open(&lab).remove(0);
    let text = format!("{} {}", told.title, told.body);
    assert!(
        text.contains("refuses VAM's access key or password"),
        "{text}"
    );
    assert!(
        text.contains("Deleted app data is still in the copies"),
        "{text}"
    );
    let target = serde_json::json!({ "kind": "node_setting", "id": "copies" });
    assert_eq!(told.action["target"], target);
    let all = format!("{text} {}", told.action);
    for word in [
        "secret-app-name",
        "AccessDenied",
        "127.0.0.1",
        BUCKET,
        FOLDER,
        &page,
    ] {
        assert!(!all.contains(word), "{word} in {all}");
    }

    // Another machine took over: at once, with its own words.
    let (lab, _) = staffed();
    let set = lab.current().name;
    let code = lab.key.check_code();
    let by = "cd".repeat(16);
    let note = vam_storage::copy_format::TakeOver::new(&set, &by, "2026-12-25T00:00:00Z", &code);
    let name = format!("{}/taken-over", CopiesLab::path(&lab.current()));
    lab.storage
        .place(&name, &serde_json::to_vec(&note).unwrap(), None);
    assert!(matches!(lab.round(), Ended::TakenOver));
    let told = open(&lab);
    assert_eq!(told.len(), 2);
    let body = &told[0].body;
    assert!(body.contains("restored on another machine") && body.contains("turn copies off"));
    minutes(&lab, 60);
    assert_eq!(open(&lab).len(), 2, "not twice in a day");
}

#[test]
fn working_again_clears_the_notice() {
    let (lab, page) = staffed();
    lab.save(&page, &[("a", b"2")]);
    fail(&lab);
    minutes(&lab, 60);
    assert_eq!(open(&lab).len(), 2);
    lab.storage.no_hook();
    lab.good_round();
    minutes(&lab, 1);
    assert_eq!(open(&lab), []);
    assert_eq!(lab.view()["state"], "working");
    // The next failure starts its own hour.
    fail(&lab);
    minutes(&lab, 59);
    assert_eq!(open(&lab), []);
    minutes(&lab, 1);
    assert_eq!(open(&lab).len(), 2);
    // Turned off: nobody has to do anything.
    lab.turn_off();
    assert_eq!(open(&lab), []);
    assert_eq!(lab.view()["state"], "off");
    minutes(&lab, 120);
    assert_eq!(open(&lab), []);
}

/// A take-over is told at once, also while a notice about something else is open (DS-R637).
#[test]
fn a_take_over_is_told_although_a_notice_is_open() {
    let (lab, _) = staffed();
    fail(&lab);
    minutes(&lab, 60);
    assert_eq!(open(&lab).len(), 2);
    lab.storage.no_hook();
    let set = lab.current();
    let note = TakeOver::new(
        &set.name,
        &"cd".repeat(16),
        "2026-12-25T00:00:00Z",
        &lab.key.check_code(),
    );
    let name = format!("{}/taken-over", CopiesLab::path(&set));
    lab.storage
        .place(&name, &serde_json::to_vec(&note).unwrap(), None);
    assert!(matches!(lab.round(), Ended::TakenOver));
    let now = open(&lab);
    assert_eq!(now.len(), 2);
    assert!(
        now.iter().all(|told| told.body.contains("another")),
        "{now:?}"
    );
    // Once, and not again with every look.
    minutes(&lab, 60);
    assert_eq!(open(&lab), now);
}

/// The new list is there, and the storage keeps the piece with the deleted data (DS-R641).
#[test]
fn a_piece_with_deleted_data_that_stays_is_a_waiting_deletion() {
    let (lab, page) = staffed();
    lab.storage.before(|r| {
        let piece = r.method == "DELETE" && !r.key.contains("vam-test");
        piece.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
    lab.delete(&page, Data);
    lab.round();
    assert_eq!(lab.copy(&page).removal, None);
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    minutes(&lab, 60);
    let body = open(&lab)[0].body.clone();
    assert!(body.contains("Deleted app data is still"), "{body}");
    lab.storage.no_hook();
    lab.good_round();
    assert_eq!(open(&lab), []);
}
