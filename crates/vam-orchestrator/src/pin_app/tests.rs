use std::sync::Arc;

use vam_spec::v1::{PermissionDecision, ToolDefault};

use super::*;
use crate::api::run_start::{RunCaller, RunSource};
use crate::chores::tests::{caller, run_of, sql, started_by};
use crate::outbox::tests::{Fx, SESSION};
use crate::pages::NewVersion;
use crate::users::UserRole;

const RULE: (&str, PermissionDecision) = (TARGET, PermissionDecision::Allow);

/// A run of `ada` with their chosen assistant, whose rules name the tool.
fn assistant() -> Fx {
    run_of("ada", vec![RULE], "{}")
}

fn space(fx: &Fx, owner: &str, label: &str) -> String {
    let made = fx.store.create_space(owner, None, label, "api", None);
    made.unwrap().space_id
}

/// Publishes a page of `kind` and gives its id.
fn page(fx: &Fx, owner: &str, space: &str, kind: &str, title: &str) -> String {
    let path = format!("{kind}/{title}");
    let made = fx.store.publish_page_version(&NewVersion {
        owner_user_id: owner,
        space_id: space,
        path: &path,
        kind,
        title,
        size: None,
        refresh_note: None,
        agent_urn: "urn:vam:agent:x",
        agent_version: "1.0.0",
        thread_id: "th_1",
        manifest_hash: "hash",
        source_manifest: None,
        run_id: "run-1",
        call_id: "call-1",
        bytes_total: 10,
        asset_count: 0,
        clean_report: "[]",
        published_by: None,
        made_from: None,
    });
    made.unwrap().page_id
}

/// The assistant with an app "Sales" of ada; gives the app's id.
fn with_sales() -> (Fx, String) {
    let fx = assistant();
    let work = space(&fx, "ada", "Work");
    let id = page(&fx, "ada", &work, "app", "Sales");
    (fx, id)
}

fn call(store: &SqliteWorkflowStore, id: &str, args: Value) -> Result<Value, String> {
    let args = vam_spec::harness::json_to_struct(&args).unwrap();
    run(store, SESSION, id, &args).map(|text| serde_json::from_str(&text).unwrap())
}

/// A call that must work, with an id of its own.
fn done(fx: &Fx, args: Value) -> Value {
    let id = crate::spaces::mint_id("call_");
    call(&fx.store, &id, args).unwrap()
}

fn refusal(fx: &Fx, args: Value) -> String {
    call(&fx.store, "call_refused", args).unwrap_err()
}

fn sales(action: &str, place: Option<&str>) -> Value {
    match place {
        Some(place) => json!({ "app": "Sales", "action": action, "place": place }),
        None => json!({ "app": "Sales", "action": action }),
    }
}

/// Where ada's pin of a page is: its dashboard's id and whether it is in the sidebar.
fn at(store: &SqliteWorkflowStore, page_id: &str) -> Option<(Option<String>, bool)> {
    let pins = store.list_pins("ada").unwrap();
    pins.into_iter()
        .find(|pin| pin.page_id.as_deref() == Some(page_id))
        .map(|pin| (pin.dashboard_id, pin.sidebar_position.is_some()))
}

/// The `data` of the run's pin events, oldest first.
fn events(fx: &Fx) -> Vec<Value> {
    let rows = fx.store.read_outbox_for_run(&fx.run, 0).unwrap();
    rows.iter()
        .filter(|row| row.event_type == TYPE_OUTBOX_CARD)
        .map(|row| serde_json::from_str::<Value>(&row.payload).unwrap()["data"].take())
        .filter(|card| card["source"] == SOURCE)
        .collect()
}

// ---- who may call ----------------------------------------------------------------------------

#[test]
fn pin_app_needs_its_own_rule() {
    use PermissionDecision::{Allow, Ask, Deny};
    let offered = |fx: &Fx| {
        let mut tools = Vec::new();
        crate::session::gate_pin_app(&mut tools, &fx.store, SESSION);
        tools.iter().any(|tool| tool.tool_name == TOOL)
    };
    assert!(offered(&assistant()));
    for rules in [
        vec![],
        vec![("tools:*", Allow)],
        vec![("builtin:propose_change", Allow)],
        vec![(TARGET, Ask)],
        vec![(TARGET, Deny)],
    ] {
        let fx = run_of("ada", rules.clone(), "{}");
        assert!(!offered(&fx), "{rules:?}");
        assert_eq!(
            refusal(&fx, sales("pin", None)),
            format!("pin_app: {ONLY_OWN_ASSISTANT}"),
            "{rules:?}"
        );
    }
    let fx = assistant();
    fx.store.set_node_primary_agent(None).unwrap();
    assert!(!offered(&fx), "not the chosen assistant");
    // The rule for pins opens no chores.
    let standing = crate::chores::standing(
        &assistant().store,
        "builtin:propose_change",
        SESSION,
        &fx.run,
    );
    assert!(!matches!(standing, Ok(Standing::Chores(_))));
}

#[test]
fn a_pin_needs_a_person_and_their_assistant() {
    let says = |fx: &Fx, words: &str| {
        let work = space(fx, "ada", "Work");
        let id = page(fx, "ada", &work, "app", "Sales");
        assert_eq!(refusal(fx, sales("pin", None)), format!("pin_app: {words}"));
        assert_eq!(at(&fx.store, &id), None);
    };
    let schedule = RunSource::Trigger {
        broker_id: "vam.schedule".into(),
        grant_id: "g".into(),
        trigger_ref: "t".into(),
        fire_at: 1,
        fire_kind: "schedule".into(),
        surface: "system".into(),
    };
    let another_agent = RunSource::Delegate {
        parent_run_id: "urn:vam:run:local.vam.dev/acme/parent".into(),
    };
    for source in [schedule, another_agent] {
        let fx = assistant();
        let by = RunCaller {
            source,
            ..caller("ada", UserRole::Member)
        };
        started_by(&fx, &by);
        says(&fx, NEEDS_A_PERSON);
    }
    for change in [
        "UPDATE runs SET source = 'broker:b'",
        "UPDATE sessions SET origin = 'app'",
        "UPDATE runs SET spec_json = json_set(spec_json, '$.appId', 'app-1')",
    ] {
        let fx = assistant();
        sql(&fx, change);
        says(&fx, NEEDS_A_PERSON);
    }
    // The person picks another assistant while the run goes on.
    let fx = assistant();
    fx.store.set_node_primary_agent(None).unwrap();
    says(&fx, ONLY_OWN_ASSISTANT);
    // Who started the run can't be read.
    let fx = assistant();
    sql(&fx, "UPDATE run_requests SET caller_json = '{'");
    says(&fx, NOT_SAVED);
}

// ---- the app and the place -------------------------------------------------------------------

#[test]
fn someone_elses_app_is_not_found() {
    let fx = assistant();
    let theirs = space(&fx, "ben", "Bens work");
    let id = page(&fx, "ben", &theirs, "app", "Sales");
    let missing = refusal(&fx, json!({ "app": "pg_none", "action": "pin" }));
    assert_eq!(missing, format!("pin_app: {NO_APP}"));
    for (app, audience) in [
        ("Sales", "owner"),
        (&id, "owner"),
        ("Sales", "org"),
        (&id, "org"),
    ] {
        sql(&fx, &format!("UPDATE pages SET audience = '{audience}'"));
        for action in ["pin", "unpin"] {
            let got = refusal(&fx, json!({ "app": app, "action": action }));
            assert_eq!(got, missing, "{app} {audience}");
        }
    }
    // A dashboard of somebody else isn't one either.
    let work = space(&fx, "ada", "Work");
    page(&fx, "ada", &work, "app", "Costs");
    fx.store.create_dashboard("ben", "Bens board").unwrap();
    let call = json!({ "app": "Costs", "action": "pin", "place": "Bens board" });
    assert_eq!(
        refusal(&fx, call),
        format!("pin_app: {NO_DASHBOARD}\n- Main")
    );
}

#[test]
fn an_app_is_found_by_its_id_or_its_whole_title() {
    let (fx, sales_id) = with_sales();
    let home = space(&fx, "ada", "Home");
    let named_as_an_id = page(&fx, "ada", &home, "app", &sales_id);
    let street = page(&fx, "ada", &home, "app", "ΟΔΟΣ");
    for (app, id) in [
        ("  sALES ", &sales_id),
        (sales_id.as_str(), &sales_id),
        (named_as_an_id.as_str(), &named_as_an_id),
        ("οδοσ", &street),
    ] {
        done(&fx, json!({ "app": app, "action": "pin" }));
        assert_eq!(at(&fx.store, id), Some((None, true)), "{app}");
        done(&fx, json!({ "app": id, "action": "unpin" }));
    }
    let part = json!({ "app": "Sale", "action": "pin" });
    assert_eq!(refusal(&fx, part), format!("pin_app: {NO_APP}"));
}

#[test]
fn each_refusal_has_its_text() {
    let (fx, first) = with_sales();
    let says = |args: Value, words: &str| {
        assert_eq!(
            refusal(&fx, args.clone()),
            format!("pin_app: {words}"),
            "{args}"
        );
    };
    for (args, words) in [
        (
            json!({ "action": "pin" }),
            "app: give the app's title or its id",
        ),
        (
            json!({ "app": " ", "action": "pin" }),
            "app: give the app's title or its id",
        ),
        (json!({ "app": 3, "action": "pin" }), "app: must be a text"),
        (json!({ "app": "Sales" }), "action: must be pin or unpin"),
        (sales("move", None), "action: must be pin or unpin"),
        (
            json!({ "app": "Sales", "action": "pin", "position": 1 }),
            "unknown field \"position\"",
        ),
    ] {
        says(args, words);
    }

    let home = space(&fx, "ada", "Home\nsweet home");
    for kind in ["card", "document", "deck"] {
        let id = page(&fx, "ada", &home, kind, "Report");
        says(json!({ "app": id, "action": "pin" }), NOT_AN_APP);
        says(json!({ "app": "report", "action": "unpin" }), NOT_AN_APP);
    }
    says(json!({ "app": "Nothing", "action": "pin" }), NO_APP);

    // A document of the same name doesn't make the app unclear.
    page(&fx, "ada", &home, "document", "Sales");
    let budget = fx.store.create_dashboard("ada", "Budget").unwrap();
    let tools = fx.store.create_dashboard("ada", "Tools").unwrap();
    fx.store
        .set_dashboard_order("ada", &[tools.dashboard_id, budget.dashboard_id])
        .unwrap();
    for (action, place) in [("pin", "Fin"), ("unpin", "Fin"), ("pin", "")] {
        says(
            sales(action, Some(place)),
            "There is no dashboard with this name. There are:\n- Main\n- Tools\n- Budget",
        );
    }

    let second = page(&fx, "ada", &home, "app", "SALES");
    says(
        sales("pin", None),
        &format!(
            "More than one app has this name. Use the id:\n\
             - SALES, id {second}, in the workspace Home sweet home\n\
             - Sales, id {first}, in the workspace Work"
        ),
    );
    for n in 0..12 {
        let more = space(&fx, "ada", &format!("More {n}"));
        page(&fx, "ada", &more, "app", "Sales");
    }
    assert_eq!(refusal(&fx, sales("pin", None)).lines().count(), 11);

    assert!(events(&fx).is_empty());
    assert!(fx.store.list_pins("ada").unwrap().is_empty());
}

#[test]
fn each_call_changes_only_its_place() {
    // Where the app is before and after, as its dashboard and whether it is in the sidebar.
    type At = Option<(Option<&'static str>, bool)>;
    const MAIN: Option<&str> = Some("Main");
    const FINANCE: Option<&str> = Some("Finance");
    let table: [(At, &str, Option<&str>, At); 17] = [
        (None, "pin", Some("sidebar"), Some((None, true))),
        (
            Some((MAIN, false)),
            "pin",
            Some("SideBar "),
            Some((MAIN, true)),
        ),
        (None, "pin", Some("finance"), Some((FINANCE, false))),
        (None, "pin", Some("main"), Some((MAIN, false))),
        (
            Some((None, true)),
            "pin",
            Some("Finance"),
            Some((FINANCE, true)),
        ),
        (
            Some((MAIN, true)),
            "pin",
            Some("Finance"),
            Some((FINANCE, true)),
        ),
        (
            Some((FINANCE, false)),
            "pin",
            Some("Main"),
            Some((MAIN, false)),
        ),
        (None, "pin", None, Some((None, true))),
        (Some((FINANCE, false)), "pin", None, Some((FINANCE, true))),
        (Some((FINANCE, true)), "unpin", None, None),
        (Some((MAIN, false)), "unpin", None, None),
        (Some((None, true)), "unpin", None, None),
        (
            Some((MAIN, true)),
            "unpin",
            Some("sidebar"),
            Some((MAIN, false)),
        ),
        (
            Some((FINANCE, true)),
            "unpin",
            Some("Finance"),
            Some((None, true)),
        ),
        (Some((None, true)), "unpin", Some("sidebar"), None),
        (Some((FINANCE, false)), "unpin", Some("Finance"), None),
        (Some((MAIN, false)), "unpin", Some("Main"), None),
    ];
    for (before, action, place, after) in table {
        let what = format!("{before:?} {action} {place:?}");
        let (fx, id) = with_sales();
        let finance = fx.store.create_dashboard("ada", "Finance").unwrap();
        let id_of = |name: &str| match name {
            "Main" => pins::MAIN_DASHBOARD.to_string(),
            _ => finance.dashboard_id.clone(),
        };
        if let Some((dashboard, sidebar)) = before {
            let place = Place {
                dashboard: Some(dashboard.map(id_of)),
                sidebar: Some(sidebar),
                ..Place::default()
            };
            fx.store.place_page("ada", &id, &place, None).unwrap();
        }
        let other = page(&fx, "ada", &space(&fx, "ada", "Home"), "app", "Other");
        let everywhere = Place::default();
        fx.store
            .place_page("ada", &other, &everywhere, None)
            .unwrap();

        let answer = done(&fx, sales(action, place));
        let shown = |at: At| {
            at.map(|(dashboard, sidebar)| json!({ "dashboard": dashboard, "sidebar": sidebar }))
        };
        assert_eq!(
            answer,
            json!({ "outcome": "changed", "app": "Sales", "before": shown(before), "after": shown(after) }),
            "{what}"
        );
        let want = after.map(|(dashboard, sidebar)| (dashboard.map(id_of), sidebar));
        assert_eq!(at(&fx.store, &id), want, "{what}");
        let main = Some(pins::MAIN_DASHBOARD.to_string());
        assert_eq!(at(&fx.store, &other), Some((main, true)), "{what}");
        assert_eq!(events(&fx).len(), 1, "{what}");
    }
}

#[test]
fn a_new_pin_has_the_apps_size_and_stands_last() {
    let (fx, id) = with_sales();
    let other = page(&fx, "ada", &space(&fx, "ada", "Home"), "app", "Other");
    fx.store
        .place_page("ada", &other, &Place::default(), None)
        .unwrap();
    sql(
        &fx,
        "UPDATE pages SET size = 'l', cols = 4, rows = 2 WHERE title = 'Sales'",
    );
    done(&fx, sales("pin", Some("sidebar")));
    assert_eq!(
        events(&fx),
        [json!({
            "source": "pin",
            "callId": events(&fx)[0]["callId"],
            "pageId": id,
            "title": "Sales",
            "before": null,
            "after": { "dashboardId": null, "dashboardName": null, "sidebar": true, "position": 1,
                       "sidebarPosition": 1, "cols": 4, "rows": 2 },
        })]
    );
}

#[test]
fn nothing_to_change_writes_nothing() {
    let (fx, id) = with_sales();
    let unpinned = json!({ "outcome": "unchanged", "app": "Sales", "before": null, "after": null });
    for place in [None, Some("sidebar"), Some("Main")] {
        assert_eq!(done(&fx, sales("unpin", place)), unpinned, "{place:?}");
    }
    done(&fx, sales("pin", None));
    let in_sidebar = json!({ "dashboard": null, "sidebar": true });
    let stays = json!({ "outcome": "unchanged", "app": "Sales", "before": in_sidebar, "after": in_sidebar });
    // More often than the limit: such calls don't count.
    for _ in 0..12 {
        assert_eq!(done(&fx, sales("pin", None)), stays);
        assert_eq!(done(&fx, sales("pin", Some("sidebar"))), stays);
        assert_eq!(done(&fx, sales("unpin", Some("Main"))), stays);
    }
    assert_eq!(at(&fx.store, &id), Some((None, true)));
    assert_eq!(events(&fx).len(), 1);
    done(&fx, sales("pin", Some("Main")));
}

// ---- saving ----------------------------------------------------------------------------------

#[test]
fn a_change_without_its_event_is_not_saved() {
    let (fx, id) = with_sales();
    let bus = Arc::new(vam_telemetry::BroadcastEventBus::new());
    let mut live = bus.subscribe();
    fx.store.set_event_bus(bus.clone());
    sql(
        &fx,
        "CREATE TRIGGER no_events BEFORE INSERT ON workflow_outbox
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    assert_eq!(
        refusal(&fx, sales("pin", None)),
        "pin_app: VAM could not save this. Nothing was changed."
    );
    assert_eq!(at(&fx.store, &id), None);
    assert!(live.try_recv().is_err());

    sql(&fx, "DROP TRIGGER no_events");
    done(&fx, sales("pin", None));
    assert_eq!(live.try_recv().unwrap().r#type, TYPE_OUTBOX_CARD);

    // The other way round: no event without its change.
    sql(
        &fx,
        "CREATE TRIGGER no_pins BEFORE UPDATE ON pins
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    refusal(&fx, sales("pin", Some("Main")));
    assert_eq!(events(&fx).len(), 1);
    assert!(live.try_recv().is_err());
}

#[test]
fn a_repeated_call_changes_nothing() {
    let (fx, id) = with_sales();
    let first = call(&fx.store, "call_1", sales("pin", None)).unwrap();
    assert_eq!(first["outcome"], "changed");
    // The person presses Undo, and then the run goes on after a restart.
    let pin = &fx.store.list_pins("ada").unwrap()[0];
    fx.store.delete_pin("ada", &pin.pin_id).unwrap();
    let again = call(&fx.store, "call_1", sales("pin", None)).unwrap();
    assert_eq!(again, first);
    assert_eq!(at(&fx.store, &id), None);
    assert_eq!(events(&fx).len(), 1);
    // Also when the app is gone by then.
    fx.store.delete_page("ada", &id).unwrap();
    assert_eq!(
        call(&fx.store, "call_1", sales("pin", None)).unwrap(),
        first
    );

    // The name of a place counts as it did the first time, spaces aside.
    let (fx, id) = with_sales();
    fx.store.create_dashboard("ada", "Q3 plans").unwrap();
    let args = || sales("pin", Some(" q3   plans"));
    let first = call(&fx.store, "call_1", args()).unwrap();
    let pin = &fx.store.list_pins("ada").unwrap()[0];
    fx.store.delete_pin("ada", &pin.pin_id).unwrap();
    assert_eq!(call(&fx.store, "call_1", args()).unwrap(), first);
    assert_eq!(at(&fx.store, &id), None);

    // Some models give the calls of each answer the same ids again.
    let (fx, id) = with_sales();
    let work = space(&fx, "ada", "Home");
    let costs = page(&fx, "ada", &work, "app", "Costs");
    let same_id = |args: Value| call(&fx.store, "call_0", args).unwrap()["outcome"].clone();
    assert_eq!(same_id(sales("pin", None)), "changed");
    assert_eq!(
        same_id(json!({ "app": "Costs", "action": "pin" })),
        "changed"
    );
    assert_eq!(at(&fx.store, &costs), Some((None, true)));
    assert_eq!(same_id(sales("pin", Some("Main"))), "changed");
    assert_eq!(same_id(sales("unpin", Some("sidebar"))), "changed");
    let main = Some(pins::MAIN_DASHBOARD.to_string());
    assert_eq!(at(&fx.store, &id), Some((main, false)));
    assert_eq!(same_id(sales("unpin", None)), "changed");
    assert_eq!(same_id(sales("pin", None)), "changed");
    assert_eq!(at(&fx.store, &id), Some((None, true)));
    assert_eq!(events(&fx).len(), 6);

    // A call that changed nothing is looked at anew.
    let (fx, id) = with_sales();
    let nothing = call(&fx.store, "call_1", sales("unpin", None)).unwrap();
    assert_eq!(nothing["outcome"], "unchanged");
    fx.store
        .place_page("ada", &id, &Place::default(), None)
        .unwrap();
    let anew = call(&fx.store, "call_1", sales("unpin", None)).unwrap();
    assert_eq!(anew["outcome"], "changed");
    assert_eq!(at(&fx.store, &id), None);
}

#[test]
fn the_eleventh_change_is_refused() {
    let (fx, id) = with_sales();
    let turn = |n: usize| sales(if n.is_multiple_of(2) { "pin" } else { "unpin" }, None);
    for n in 0..9 {
        done(&fx, turn(n));
    }
    // Two at once for the last one: one gets it. They want different things, so neither finds
    // that there is nothing to do.
    let store = &fx.store;
    let (one, two) = std::thread::scope(|s| {
        let one = s.spawn(|| call(store, "call_a", sales("unpin", None)));
        let two = s.spawn(|| call(store, "call_b", sales("pin", Some("Main"))));
        (one.join().unwrap(), two.join().unwrap())
    });
    let refused = one.err().or(two.err()).expect("one of them is refused");
    let limit =
        "pin_app: 10 pin changes are the most for one task. The person can use Pin in the app.";
    assert_eq!(refused, limit);
    assert_eq!(events(&fx).len(), 10);

    // A person's Undo gives none back, and neither does a restart.
    for pin in store.list_pins("ada").unwrap() {
        store.delete_pin("ada", &pin.pin_id).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("vam.db");
    sql(&fx, &format!("VACUUM INTO '{}'", file.display()));
    let after_restart = SqliteWorkflowStore::open(&file).unwrap();
    for store in [&**store, &after_restart] {
        let got = call(store, "call_11", sales("pin", None)).unwrap_err();
        assert_eq!(got, limit);
        assert_eq!(at(store, &id), None);
        // What is as the call wants it still gets its answer.
        let same = call(store, "call_12", sales("unpin", None)).unwrap();
        assert_eq!(same["outcome"], "unchanged");
    }
}

// ---- records ---------------------------------------------------------------------------------

#[test]
fn a_receipt_names_a_pin_but_no_dashboard() {
    let (fx, id) = with_sales();
    let lines = || crate::chores::receipt_lines(&fx.store, &fx.run).unwrap();
    done(&fx, sales("unpin", None));
    assert!(lines().is_empty());
    fx.store.create_dashboard("ada", "Private plans").unwrap();
    let calls = [
        ("pin", Some("Private plans"), "PIN_APP"),
        ("pin", None, "PIN_APP"),
        ("pin", Some("Main"), "PIN_APP"),
        ("unpin", Some("Main"), "UNPIN_APP"),
        ("unpin", None, "UNPIN_APP"),
    ];
    let mut want = Vec::new();
    for (action, place, change) in calls {
        done(&fx, sales(action, place));
        want.push(json!({ "change": change, "target": id, "result": "applied" }));
    }
    assert_eq!(lines(), want);
}

#[test]
fn names_are_one_line() {
    let fx = assistant();
    let title = format!("Sales\u{202e}\n{}", "x".repeat(100));
    let id = page(&fx, "ada", &space(&fx, "ada", "Work"), "app", &title);
    let answer = done(&fx, json!({ "app": id, "action": "pin" }));
    assert_eq!(answer["app"], format!("Sales {}", "x".repeat(100)));
    assert_eq!(events(&fx)[0]["title"], answer["app"]);
}

/// Only so that the fixture's default can't open the tool by itself.
#[test]
fn a_wide_default_opens_nothing() {
    let permissions = |default| vam_spec::v1::AgentPermissions {
        tools: Some(vam_spec::v1::ToolPermissions {
            default: default as i32,
            rules: vec![],
        }),
        ..Default::default()
    };
    for default in [ToolDefault::Allow, ToolDefault::Ask] {
        assert!(!crate::chores::offers(Some(&permissions(default)), TARGET));
    }
}

/// A moved app is in no workspace of the person's, and the choice between two apps of one name
/// says none for it (team-apps TA-R21).
#[test]
fn a_moved_app_is_listed_with_no_workspace() {
    let (fx, moved) = with_sales();
    let kept = space(&fx, "ada", "Home");
    let kept = page(&fx, "ada", &kept, "app", "Sales");
    let place = {
        let conn = fx.store.connection.lock().unwrap();
        let place = crate::app_place::new_place_id();
        crate::app_place::make_place_in(&conn, &place, "ada", &moved).unwrap();
        conn.execute(
            "UPDATE pages SET space_id = ?2 WHERE page_id = ?1",
            [&moved, &place],
        )
        .unwrap();
        place
    };
    let words = refusal(&fx, sales("pin", None));
    assert!(words.contains(&format!("id {moved}")), "{words}");
    assert!(!words.contains(&format!("id {moved}, in")), "{words}");
    assert!(
        words.contains(&format!("id {kept}, in the workspace Home")),
        "{words}"
    );
    assert!(!words.contains(&place), "{words}");
    assert!(!words.contains("own place"), "{words}");
}
