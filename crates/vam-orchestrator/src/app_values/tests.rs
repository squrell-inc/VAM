use serde_json::json;

use super::*;
use crate::app_call::refuse;
use crate::page_calls::{status, Begun, NewCall};
use crate::page_share::Audience;
use crate::pages::NewVersion;
use crate::secrets::{SecretKind, SecretsVault};

const DAY: i64 = 24 * 3600;

struct Node {
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<SecretsVault>,
    app: String,
}

/// A value made at run time, never a literal credential.
fn value(tag: &str) -> String {
    format!("{tag}-{}", "q7Zr0pLm".repeat(3))
}

fn publish(store: &SqliteWorkflowStore, path: &str, kind: &str) -> String {
    store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: "sp_a",
            path,
            kind,
            title: "Snacks",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:x",
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: "h1",
            source_manifest: None,
            run_id: "run-1",
            call_id: path,
            bytes_total: 1,
            asset_count: 0,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id
}

/// An app of alice in its own place, which nobody else has a level on yet.
fn node() -> Node {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    store.set_host_vault(&vault);
    for user in ["alice", "bob", "cat"] {
        let role = crate::users::UserRole::Publisher;
        store.create_user_with_role(user, user, role).unwrap();
    }
    let app = publish(&store, "apps/snacks/app.blocks", "app");
    {
        let conn = store.pages_conn().unwrap();
        crate::app_place::make_place_in(&conn, "sp_place", "alice", &app).unwrap();
        conn.execute(
            "UPDATE pages SET space_id = 'sp_place' WHERE page_id = ?1",
            [&app],
        )
        .unwrap();
    }
    Node { store, vault, app }
}

impl Node {
    fn give(&self, audience: &str, org_level: Option<Level>, people: &[(&str, Level)]) {
        let to = Audience {
            audience: audience.into(),
            org_level,
            people: people
                .iter()
                .map(|(who, level)| (who.to_string(), Some(*level)).into())
                .collect(),
        };
        assert!(self
            .store
            .save_page_audience("alice", &self.app, &to)
            .unwrap());
    }

    fn shared() -> Node {
        let node = node();
        node.give("users", None, &[("bob", Level::Use)]);
        node
    }

    fn secret(&self, owner: Option<&str>, id: &str, value: &str) {
        let kind = SecretKind::Egress;
        match owner {
            None => self.vault.put_secret(id, value, kind, &[], None),
            Some(who) => self
                .vault
                .put_secret_with_owner(id, value, kind, &[], None, who),
        }
        .unwrap();
    }

    /// `person` pressed; without one, an agent of bob, a colleague, did.
    fn keep(&self, call: &str, person: Option<&str>, values: Value) {
        self.press(call, person.unwrap_or("bob"), person.is_some(), values);
    }

    fn press(&self, call: &str, presser: &str, by_person: bool, values: Value) {
        let values = values.as_object().unwrap().clone();
        self.store
            .keep_values(&self.app, call, presser, by_person, &values)
            .unwrap();
    }

    /// The text kept for `typed`, pressed by `presser` or their agent.
    fn typed(&self, call: &str, presser: &str, by_person: bool, typed: &str) -> String {
        self.press(call, presser, by_person, json!({ "t": typed }));
        let (state, values) = self.row(call).expect("a row");
        assert_eq!(state, KEPT, "{call}");
        values.unwrap()["t"].as_str().unwrap().to_string()
    }

    /// A press of bob's on the gate's side: its row, `running`.
    fn call(&self, key: &str) -> String {
        let call = NewCall {
            page_id: &self.app,
            version: 1,
            space_id: "sp_place",
            user_id: "bob",
            action: "add",
            key: Some(key),
            input_sha256: "h",
            input_bytes: 1,
            agent_run: None,
        };
        let Begun::New { call_id } = self.store.begin_app_call(&call).unwrap() else {
            panic!("a new row")
        };
        call_id
    }

    /// The hash of what a call was sent with.
    fn hash(&self, call_id: &str) -> Option<String> {
        self.store.app_call(call_id).unwrap().unwrap().input_sha256
    }

    /// The state of a call's row and its values, `None` without a row.
    fn row(&self, call: &str) -> Option<(String, Option<Value>)> {
        let conn = self.store.pages_conn().unwrap();
        conn.query_row(
            "SELECT state, values_json FROM app_values WHERE call_id = ?1",
            [call],
            |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .unwrap()
        .map(|(state, json)| (state, json.map(|j| serde_json::from_str(&j).unwrap())))
    }

    /// The text kept for `typed`.
    fn kept(&self, call: &str, typed: &str) -> String {
        self.keep(call, None, json!({ "t": typed }));
        let (state, values) = self.row(call).expect("a row");
        assert_eq!(state, KEPT, "{call}");
        values.unwrap()["t"].as_str().unwrap().to_string()
    }

    fn note(&self, who: &str, level: Option<Level>) -> Option<bool> {
        self.store.typed_values_note(&self.app, who, level).unwrap()
    }
}

/// TA-R183: the presser's own and the company's secrets, in the forms the redactor knows, in a key
/// and in a nested value.
#[test]
fn own_and_company_secrets_are_hidden_in_every_form() {
    let node = Node::shared();
    let (company, own) = (value("company"), "Vn3kTq9wXr5m".repeat(3));
    node.secret(None, "company/key", &company);
    node.secret(Some("bob"), "bob/key", &own);
    for (n, secret) in [&company, &own].into_iter().enumerate() {
        for (form, needle) in vam_security::secret_forms::forms_of(secret.as_bytes()) {
            let typed = format!("see {} now", String::from_utf8_lossy(&needle));
            let got = node.kept(&format!("{n}-{form}-{}", needle.len()), &typed);
            assert!(got.contains(HIDDEN), "{form}: {got}");
            assert!(!got.contains(&*String::from_utf8_lossy(&needle)), "{form}");
        }
        let (a, b) = secret.split_at(10);
        let split = node.kept(&format!("{n}-split"), &format!("{a} \n {b}"));
        assert_eq!(split, HIDDEN);
    }
    // On a press that is not the owner's, a part of either is left as typed.
    let part = format!("ab {}", &own[3..20]);
    assert_eq!(node.kept("own-part", &part), part);
    let part = format!("ab {}", &company[3..20]);
    assert_eq!(node.kept("company-part", &part), part);
    let nested = json!({
        "rows": [{ "name": company, "deep": [{ "x": format!("is {own}") }] }],
        company.clone(): 1,
        own.clone(): true,
        "number": 7,
    });
    node.keep("nested", None, nested);
    let (_, kept) = node.row("nested").unwrap();
    let kept = kept.unwrap();
    assert_eq!(
        kept,
        json!({
            "rows": [{ "name": HIDDEN, "deep": [{ "x": "is [secret]" }] }],
            "[secret]": kept["[secret]"],
            "[secret] 2": kept["[secret] 2"],
            "number": 7,
        })
    );
    for part in ["q7Zr0pLm", "Vn3kTq9w"] {
        assert!(!kept.to_string().contains(part), "{kept}");
    }
}

/// TA-R183: a text that looks like a key, the marketplace's stored key, and an e-mail address,
/// which is no secret.
#[test]
fn keys_are_hidden_and_an_address_is_not() {
    let node = Node::shared();
    let shaped = format!("sk-{}", "a1".repeat(12));
    let got = node.kept("shape", &format!("mail bob@example.com, key {shaped}."));
    assert_eq!(got, "mail bob@example.com, key [secret].");
    let access = value("access");
    let (nonce, sealed) = node.vault.value_lock().seal(&access).unwrap();
    node.store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO node_marketplace_keys VALUES ('m', ?1, ?2, 1, 'alice')",
            params![nonce, sealed],
        )
        .unwrap();
    assert_eq!(node.kept("market", &access), HIDDEN);
}

/// TA-R183: hidden first, then cut after 2,000 characters.
#[test]
fn a_secret_across_the_cut_is_hidden_and_then_cut() {
    let node = Node::shared();
    let secret = value("company");
    node.secret(None, "k", &secret);
    let got = node.kept("across", &format!("{}{secret}", "é".repeat(1995)));
    assert_eq!(got, format!("{}[secr…", "é".repeat(1995)));
    let exact = "é".repeat(CUT_AFTER);
    assert_eq!(node.kept("exact", &exact), exact);
    let long = node.kept("long", &"é".repeat(CUT_AFTER + 1));
    assert_eq!(long, format!("{exact}…"));
}

/// The search is made again after a secret is added, changed or deleted.
#[test]
fn the_search_follows_the_stored_secrets() {
    let node = Node::shared();
    // No run of one is in the other.
    let (first, second) = (value("first"), "Vn3kTq9w".repeat(3));
    assert_eq!(node.kept("none", &first), first);
    node.secret(None, "k", &first);
    assert_eq!(node.kept("added", &first), HIDDEN);
    node.secret(None, "k", &second);
    assert_eq!(node.kept("changed", &second), HIDDEN);
    assert_eq!(node.kept("old", &first), first);
    node.vault.delete_secret("k").unwrap();
    assert_eq!(node.kept("deleted", &second), second);
}

/// TA-R183: the press is kept and "not kept" in place of its values, never the raw text.
#[test]
fn secrets_that_cannot_be_read_keep_no_value() {
    let node = Node::shared();
    node.secret(None, "good", &value("good"));
    node.secret(None, "broken", &value("broken"));
    node.store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE host_secrets SET ciphertext = x'00' WHERE binding_id = 'broken'",
            [],
        )
        .unwrap();
    let typed = json!({ "t": "lunch" });
    node.keep("broken", Some("bob"), typed.clone());
    assert_eq!(node.row("broken"), Some((NOT_KEPT.into(), None)));
    // Not told: nothing of theirs was kept.
    assert_eq!(node.note("bob", Some(Level::Use)), Some(true));
    // No vault while rows exist.
    node.vault.delete_secret("broken").unwrap();
    let Node { store, vault, app } = node;
    drop(vault);
    let node = Node {
        vault: SecretsVault::for_tests(store.clone()),
        store,
        app,
    };
    node.keep("no-vault", Some("bob"), typed.clone());
    assert_eq!(node.row("no-vault"), Some((NOT_KEPT.into(), None)));
    // No stored secret at all: nothing to hide, and no vault is needed.
    node.vault.delete_secret("good").unwrap();
    node.keep("empty", Some("bob"), typed.clone());
    assert_eq!(node.row("empty"), Some((KEPT.into(), Some(typed))));
    assert_eq!(node.note("bob", Some(Level::Use)), Some(false));
}

/// TA-R182: only an app that someone else has a level on now.
#[test]
fn only_an_app_shared_with_someone_keeps_values() {
    let node = node();
    let shared = || shared_with_anyone_in(&node.store.pages_conn().unwrap(), &node.app).unwrap();
    let typed = json!({ "t": "x" });
    node.keep("private", Some("alice"), typed.clone());
    assert!(!shared() && node.row("private").is_none());
    node.give("users", None, &[("bob", Level::Look)]);
    assert!(shared(), "a person with look");
    node.give("org", Some(Level::Look), &[]);
    assert!(shared(), "the company");
    node.store.put_node_org_sharing(false).unwrap();
    assert!(!shared(), "the switch is off");
    node.give("org", Some(Level::Use), &[("bob", Level::Use)]);
    assert!(shared(), "a name counts with the switch off");
    node.store.deactivate_user("bob").unwrap();
    assert!(!shared(), "a closed account");
    node.store.put_node_org_sharing(true).unwrap();
    assert!(shared(), "cat has the company's level");
    node.store.deactivate_user("cat").unwrap();
    assert!(!shared(), "nobody but the owner is there");
    node.give("owner", None, &[]);
    node.keep("gone", Some("alice"), typed.clone());
    assert!(node.row("gone").is_none());

    // An app in a workspace and a document keep none, whatever their rows say.
    let role = crate::users::UserRole::Publisher;
    node.store
        .create_user_with_role("dan", "dan", role)
        .unwrap();
    for (path, kind) in [("apps/b/app.blocks", "app"), ("r.html", "document")] {
        let page = publish(&node.store, path, kind);
        node.store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE pages SET audience = 'org', org_level = 'use' WHERE page_id = ?1",
                [&page],
            )
            .unwrap();
        let values = typed.as_object().unwrap();
        node.store
            .keep_values(&page, path, "alice", true, values)
            .unwrap();
        assert!(node.row(path).is_none(), "{path}");
    }
}

/// TA-R184, TA-R202: the row of a press is written after the app was passed on.
#[test]
fn a_press_checked_under_the_earlier_owner_follows_the_change() {
    let node = node();
    node.give("users", None, &[("bob", Level::Use), ("cat", Level::Use)]);
    // Checked while bob owned the app, which is alice's when the row is written.
    let begin = |user: &str, key: &str, checked: &str| {
        let call = NewCall {
            page_id: &node.app,
            version: 1,
            space_id: "sp_place",
            user_id: user,
            action: "add",
            key: Some(key),
            input_sha256: "h",
            input_bytes: 1,
            agent_run: None,
        };
        let begun = node.store.begin_checked_app_call(&call, Some(checked));
        let Begun::New { call_id } = begun.unwrap() else {
            panic!("a new row")
        };
        node.press(&call_id, user, true, json!({ "t": key }));
        (node.hash(&call_id), node.row(&call_id).unwrap().0)
    };
    assert_eq!(begin("bob", "theirs", "bob"), (None, GONE.to_string()));
    let kept = (Some("h".to_string()), KEPT.to_string());
    // Somebody else's press, and one of an owner who still is.
    assert_eq!(begin("cat", "other", "bob"), kept);
    assert_eq!(begin("alice", "same", "alice"), kept);
}

/// TA-R185: each level, an app that isn't shared, and after the first kept press.
#[test]
fn the_note_is_said_until_the_first_kept_press_of_a_person() {
    let node = node();
    assert_eq!(node.note("alice", None), Some(false), "not shared");
    node.give(
        "users",
        None,
        &[("bob", Level::Use), ("cat", Level::Change)],
    );
    assert_eq!(node.note("alice", None), Some(true));
    assert_eq!(node.note("bob", Some(Level::Use)), Some(true));
    assert_eq!(node.note("cat", Some(Level::Change)), Some(true));
    assert_eq!(node.note("bob", Some(Level::Look)), None);
    // An agent's press is kept and tells nobody.
    node.keep("agent", None, json!({ "t": "x" }));
    assert_eq!(node.note("alice", None), Some(true));
    node.keep("bob", Some("bob"), json!({ "t": "x" }));
    assert_eq!(node.note("bob", Some(Level::Use)), Some(false));
    assert_eq!(node.note("alice", None), Some(true));
    // It stays told when the app is shared again.
    node.give("owner", None, &[]);
    node.give("users", None, &[("bob", Level::Use)]);
    assert_eq!(node.note("bob", Some(Level::Use)), Some(false));
}

/// TA-R184: 90 days, the owner's delete of the data, and the delete of the app.
#[test]
fn values_go_with_their_age_the_data_and_the_app() {
    let node = Node::shared();
    let now = 1_000 * DAY;
    for (call, age) in [("young", 89), ("old", 91), ("on the day", 90)] {
        node.keep(call, Some("alice"), json!({ "t": call }));
        node.store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE app_values SET created_at = ?2 WHERE call_id = ?1",
                params![call, now - age * DAY],
            )
            .unwrap();
    }
    node.store.sweep_app_call_retention(now).unwrap();
    let gone = Some((GONE.to_string(), None));
    assert_eq!(node.row("young").unwrap().0, KEPT);
    assert_eq!(node.row("old"), gone);
    assert_eq!(node.row("on the day"), gone);

    crate::page_calls::forget_calls_in(&node.store.pages_conn().unwrap(), &node.app).unwrap();
    assert_eq!(node.row("young"), gone);

    assert!(node
        .store
        .delete_page("alice", &node.app)
        .unwrap()
        .is_some());
    let conn = node.store.pages_conn().unwrap();
    for table in ["app_values", "app_told"] {
        let left: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "{table}");
    }
}

/// TA-R183: what the owner or their agent typed is searched for the owner's own secrets only.
#[test]
fn the_owners_press_is_searched_for_the_owners_secrets_only() {
    let node = Node::shared();
    // No run of one is in another.
    let (company, third) = (value("company"), "Vn3kTq9w".repeat(3));
    let own = "Xm4pZs8d".repeat(3);
    node.secret(None, "company/key", &company);
    node.secret(Some("alice"), "alice/key", &own);
    node.secret(Some("cat"), "cat/key", &third);
    for by_person in [true, false] {
        let call = |what: &str| format!("{what}-{by_person}");
        assert_eq!(node.typed(&call("own"), "alice", by_person, &own), HIDDEN);
        let part = node.typed(&call("part"), "alice", by_person, &own[..14]);
        assert_eq!(part, HIDDEN);
        for (what, other) in [("company", &company), ("third", &third)] {
            assert_eq!(node.typed(&call(what), "alice", by_person, other), *other);
        }
        // Anybody else's press is searched for the company's.
        let got = node.typed(&call("colleague"), "bob", by_person, &company);
        assert_eq!(got, HIDDEN);
    }
}

/// TA-R183: the owner's own at any length on their own press, all others from 16 characters on.
#[test]
fn a_secret_is_looked_for_from_16_characters_on() {
    let node = Node::shared();
    let (short, long) = ("co7#kq2Lm9$xT4v", "ei8ht$xyPq2!Ws6z");
    assert_eq!((short.len(), long.len()), (15, 16));
    node.secret(None, "company/short", short);
    node.secret(None, "company/long", long);
    node.secret(Some("bob"), "bob/pin", "bb8?wd3");
    node.secret(Some("alice"), "alice/pin", "al5%tj6");
    let of_bob = "Zp3#vN8qLd5!rT2m";
    node.secret(Some("bob"), "bob/long", of_bob);
    for by_person in [true, false] {
        let call = |what: &str| format!("{what}-{by_person}");
        assert_eq!(node.typed(&call("short"), "bob", by_person, short), short);
        assert_eq!(node.typed(&call("long"), "bob", by_person, long), HIDDEN);
        let pin = node.typed(&call("bob-pin"), "bob", by_person, "bb8?wd3");
        assert_eq!(pin, "bb8?wd3");
        let got = node.typed(&call("bob-long"), "bob", by_person, of_bob);
        assert_eq!(got, HIDDEN);
        let pin = node.typed(&call("alice-pin"), "alice", by_person, "al5%tj6");
        assert_eq!(pin, HIDDEN);
    }
}

/// TA-R183: whitespace in a secret does not count towards the 16 characters.
#[test]
fn whitespace_in_a_secret_does_not_count_towards_its_length() {
    let node = Node::shared();
    let (spaced, joined) = ("co7# kq2L m9$x T4vq", "co7#kq2Lm9$xT4vq");
    let (short, short_joined) = ("ei8h t$xy Pq2! Ws6", "ei8ht$xyPq2!Ws6");
    assert_eq!((joined.len(), short_joined.len()), (16, 15));
    assert!(short.len() >= 16);
    node.secret(None, "company/long", spaced);
    node.secret(None, "company/short", short);
    // A space in what was typed has both compared with their whitespace taken out.
    let typed = |joined: &str| format!("key {joined}");
    let got = node.typed("long", "bob", true, &typed(joined));
    assert_eq!(got, format!("key {HIDDEN}"));
    let short_typed = typed(short_joined);
    assert_eq!(node.typed("short", "bob", true, &short_typed), short_typed);
}

/// TA-R183: a value that comes with the button, not typed, is matched the same way.
#[test]
fn a_hidden_button_value_is_matched_as_a_whole_only() {
    let node = Node::shared();
    let own = "Vn3kTq9wXr5mJc7hBd2s";
    node.secret(Some("bob"), "bob/key", own);
    node.secret(Some("bob"), "bob/pin", "bb8?wd3");
    let sent = json!({
        "note": "lunch",
        "part": own[..14],
        "short": "bb8?wd3",
        "whole": own,
    });
    node.keep("button", Some("bob"), sent);
    let (_, kept) = node.row("button").unwrap();
    assert_eq!(
        kept.unwrap(),
        json!({ "note": "lunch", "part": own[..14], "short": "bb8?wd3", "whole": HIDDEN })
    );
}

/// TA-R183: another person's own secret is not looked for, whole or short, typed by a person or
/// by their agent.
#[test]
fn another_persons_secret_is_left_as_typed() {
    let node = Node::shared();
    let (long, short) = (value("of cat"), "ct4!mz9");
    node.secret(Some("cat"), "cat/key", &long);
    node.secret(Some("cat"), "cat/pin", short);
    node.secret(Some("alice"), "alice/key", "h3Jq8Lw2Nf5Rt9Yb4Ck7");
    for by_person in [true, false] {
        for (n, other) in [&long, short, "h3Jq8Lw2Nf5Rt9Yb4Ck7"]
            .into_iter()
            .enumerate()
        {
            let got = node.typed(&format!("{n}-{by_person}"), "bob", by_person, other);
            assert_eq!(got, other);
        }
    }
}

/// TA-R183: a part of a secret that is not the presser's own is left as typed.
#[test]
fn parts_of_secrets_of_others_are_left_as_typed() {
    let node = Node::shared();
    let (cats, company) = ("h3Jq8Lw2Nf5Rt9Yb4Ck7Md1Px6Sv0Ga", value("company"));
    node.secret(Some("cat"), "cat/key", cats);
    node.secret(None, "company/key", &company);
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for presser in ["alice", "bob"] {
        for (of, secret) in [cats, company.as_str()].into_iter().enumerate() {
            // The first 11 characters and each possible 12th, then one more each time.
            let mut typed: Vec<String> = alphabet
                .chars()
                .map(|c| format!("{}{c}", &secret[..11]))
                .collect();
            typed.extend((12..secret.len()).map(|to| secret[..to].to_string()));
            // Every 12 characters of it.
            typed.extend((0..=secret.len() - 12).map(|at| secret[at..at + 12].to_string()));
            for (n, part) in typed.iter().enumerate() {
                let got = node.typed(&format!("{presser}-{of}-{n}"), presser, true, part);
                assert_eq!(got, *part, "{presser}");
            }
        }
    }
    assert_eq!(node.typed("whole", "bob", true, cats), cats);
    assert_eq!(node.typed("company", "bob", true, &company), HIDDEN);
}

/// A press refused after its values were written keeps none (TA-R172), also one over the limit,
/// which leaves no row.
#[test]
fn a_refused_press_keeps_no_values() {
    let node = Node::shared();
    let mut dropped = false;
    for n in 0..=40 {
        let call_id = node.call(&format!("k{n}"));
        node.keep(&call_id, Some("bob"), json!({ "t": "x" }));
        assert!(node.row(&call_id).is_some(), "{n}");
        let reply = Reply::error(403, "PermissionDenied", "approvers_only", "no");
        refuse(&node.store, &call_id, reply);
        assert_eq!(node.row(&call_id), None, "{n}");
        match node.store.app_call(&call_id).unwrap() {
            Some(row) => assert_eq!(row.status, status::REFUSED, "{n}"),
            None => dropped = true,
        }
    }
    assert!(dropped, "the limit was never reached");
}

/// The hash of what was sent goes where the values go: it would confirm a guess.
#[test]
fn the_hash_of_what_was_sent_goes_with_the_values() {
    let node = Node::shared();
    let now = 1_000 * DAY;
    let [young, old] = [("young", 89), ("old", 91)].map(|(key, age)| {
        let call_id = node.call(key);
        node.store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE page_app_calls SET created_at = ?2 WHERE call_id = ?1",
                params![call_id, now - age * DAY],
            )
            .unwrap();
        call_id
    });
    node.store.sweep_app_call_retention(now).unwrap();
    assert_eq!(node.hash(&old), None);
    assert_eq!(node.hash(&young).as_deref(), Some("h"));
    crate::page_calls::forget_calls_in(&node.store.pages_conn().unwrap(), &node.app).unwrap();
    assert_eq!(node.hash(&young), None);
}
