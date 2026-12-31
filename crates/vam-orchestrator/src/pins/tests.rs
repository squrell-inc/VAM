use super::*;
use serde_json::json;
use vam_storage::thread_log::Record;

fn store() -> SqliteWorkflowStore {
    SqliteWorkflowStore::in_memory().unwrap()
}

fn page_pin<'a>(page: &'a str) -> NewPin<'a> {
    NewPin {
        user_id: "local",
        kind: "page",
        size: WidgetSize::MEDIUM,
        page_id: Some(page),
        ..Default::default()
    }
}

fn inbox() -> NewPin<'static> {
    NewPin {
        user_id: "local",
        kind: "inbox",
        size: WidgetSize::SMALL,
        ..Default::default()
    }
}

fn new_version<'a>(space: &'a str, path: &'a str, hash: &'a str) -> crate::pages::NewVersion<'a> {
    crate::pages::NewVersion {
        owner_user_id: "local",
        space_id: space,
        path,
        kind: "document",
        title: "Report",
        size: None,
        refresh_note: None,
        agent_urn: "urn:vam:agent:x",
        agent_version: "1.0.0",
        thread_id: "th_1",
        manifest_hash: hash,
        source_manifest: None,
        run_id: "run-1",
        call_id: "call-1",
        bytes_total: 10,
        asset_count: 0,
        clean_report: "[]",
        published_by: None,
        made_from: None,
    }
}

fn resize(s: &SqliteWorkflowStore, user: &str, pin: &str, size: WidgetSize) -> Option<PinRow> {
    s.change_pin(user, pin, &Place::default(), Some(size))
        .unwrap()
}

fn columns(store: &SqliteWorkflowStore) -> Vec<String> {
    let conn = store.connection.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info('pins')")
        .unwrap();
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|c| c.unwrap())
        .collect();
    rows
}

#[test]
fn pins_table_exists_with_the_design_columns_and_checks() {
    let s = store();
    let cols = columns(&s);
    for want in [
        "pin_id",
        "user_id",
        "kind",
        "page_id",
        "run_id",
        "call_id",
        "tool",
        "skill",
        "args_json",
        "space_id",
        "size",
        "position",
        "refresh_state",
        "refresh_run_id",
        "refresh_error",
        "pinned_at",
        "refreshed_at",
        "cols",
        "rows",
        "dashboard_id",
        "sidebar_position",
    ] {
        assert!(cols.contains(&want.to_string()), "pins.{want}");
    }
    // No IR or data lives in `pins` (DB-R10).
    assert!(!cols.iter().any(|c| c == "ir" || c == "data" || c == "jig"));
    let conn = s.connection.lock().unwrap();
    let bad_kind = conn.execute(
        "INSERT INTO pins (pin_id, user_id, kind, size, position, pinned_at)
         VALUES ('pn_x', 'u', 'nope', 'm', 0, 0)",
        [],
    );
    assert!(bad_kind.is_err(), "kind CHECK");
    let bad_size = conn.execute(
        "INSERT INTO pins (pin_id, user_id, kind, size, position, pinned_at)
         VALUES ('pn_y', 'u', 'inbox', 'xl', 0, 0)",
        [],
    );
    assert!(bad_size.is_err(), "size CHECK");
    for (cols, rows) in [(0, 1), (5, 1), (1, 0), (1, 4)] {
        let bad = conn.execute(
            "INSERT INTO pins (pin_id, user_id, kind, size, position, pinned_at, cols, rows)
             VALUES ('pn_w', 'u', 'inbox', 's', 0, 0, ?1, ?2)",
            [cols, rows],
        );
        assert!(bad.is_err(), "cols and rows CHECK: {cols} by {rows}");
    }
    let bad_state = conn.execute(
        "INSERT INTO pins (pin_id, user_id, kind, size, position, pinned_at, refresh_state)
         VALUES ('pn_z', 'u', 'inbox', 's', 0, 0, 'stuck')",
        [],
    );
    assert!(bad_state.is_err(), "refresh_state CHECK");
}

/// AH-R300.
#[test]
fn an_old_database_gains_empty_cols_and_rows() {
    let s = store();
    s.insert_pin(&inbox()).unwrap();
    let version = crate::pages::NewVersion {
        kind: "card",
        size: Some(WidgetSize::LARGE),
        ..new_version("sp_1", "a", "h1")
    };
    s.publish_page_version(&version).unwrap();
    let conn = s.connection.lock().unwrap();
    // What a VAM before this change left: the same tables without the two columns.
    for table in ["pins", "pages"] {
        for column in ["cols", "rows"] {
            conn.execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), [])
                .unwrap();
        }
    }
    let changes = || -> i64 {
        conn.query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap()
    };
    let before = changes();
    // The second start finds them there.
    for _ in 0..2 {
        initialize_schema(&conn).unwrap();
        crate::pages::initialize_schema(&conn).unwrap();
    }
    assert_eq!(changes(), before, "no row is written");
    for (table, old) in [("pins", "s"), ("pages", "l")] {
        let row: (String, Option<i64>, Option<i64>) = conn
            .query_row(&format!("SELECT size, cols, rows FROM {table}"), [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(row, (old.to_string(), None, None), "{table}");
    }
    drop(conn);
    assert_eq!(s.list_pins("local").unwrap()[0].size, WidgetSize::SMALL);
    let page = s.page_at("sp_1", "a").unwrap().unwrap();
    assert_eq!(page.size, Some(WidgetSize::LARGE));
}

/// AH-R300: an older VAM writes the name alone, and what it wrote last counts.
#[test]
fn a_size_written_by_an_older_vam_counts() {
    let s = store();
    let large = WidgetSize::new(4, 2).unwrap();
    let pin = s
        .insert_pin(&NewPin {
            size: large,
            ..inbox()
        })
        .unwrap();
    assert_eq!(pin.size, large);
    let version = crate::pages::NewVersion {
        kind: "app",
        size: Some(large),
        ..new_version("sp_1", "a", "h1")
    };
    s.publish_page_version(&version).unwrap();
    let page = || s.page_at("sp_1", "a").unwrap().unwrap();
    assert_eq!(page().size, Some(large));
    let write = |sql: &str| s.connection.lock().unwrap().execute(sql, []).unwrap();
    write("UPDATE pins SET size = 's'");
    write("UPDATE pages SET size = NULL");
    let read = s.get_pin("local", &pin.pin_id).unwrap().unwrap();
    assert_eq!(read.size, WidgetSize::SMALL);
    assert_eq!(page().size, None);
    // The next size this VAM writes counts again.
    let wide = WidgetSize::new(3, 1).unwrap();
    let read = resize(&s, "local", &pin.pin_id, wide).unwrap();
    assert_eq!(read.size, wide);
}

/// Publishes `path` as a page of this kind and gives its id. The owner is `local`.
fn publish(s: &SqliteWorkflowStore, path: &str, kind: &str) -> String {
    let version = crate::pages::NewVersion {
        kind,
        ..new_version("sp_1", path, path)
    };
    s.publish_page_version(&version).unwrap().page_id
}

fn on(dashboard: Option<&str>) -> Place {
    Place {
        dashboard: Some(dashboard.map(str::to_string)),
        ..Default::default()
    }
}

fn in_sidebar(on: bool) -> Place {
    Place {
        sidebar: Some(on),
        ..Default::default()
    }
}

/// Dashboard and place in the sidebar of each pin, in the order of the line.
fn places(s: &SqliteWorkflowStore) -> Vec<(Option<String>, Option<i64>)> {
    s.list_pins("local")
        .unwrap()
        .into_iter()
        .map(|p| (p.dashboard_id, p.sidebar_position))
        .collect()
}

/// Two apps with a document between them, pinned on a VAM from before the places.
fn old_database() -> SqliteWorkflowStore {
    let s = store();
    for (path, kind) in [("a", "app"), ("b", "document"), ("c", "app")] {
        let page = publish(&s, path, kind);
        s.insert_pin(&page_pin(&page)).unwrap();
    }
    s.connection
        .lock()
        .unwrap()
        .execute_batch(
            "ALTER TABLE pins DROP COLUMN dashboard_id;
             ALTER TABLE pins DROP COLUMN sidebar_position;
             DROP TABLE dashboards;",
        )
        .unwrap();
    s
}

fn main_id() -> Option<String> {
    Some(MAIN_DASHBOARD.to_string())
}

/// AH-R400.
#[test]
fn an_old_database_keeps_apps_in_both_places() {
    let s = old_database();
    initialize_schema(&s.connection.lock().unwrap()).unwrap();
    let want = vec![
        (main_id(), Some(0)),
        (main_id(), None),
        (main_id(), Some(2)),
    ];
    assert_eq!(places(&s), want);
    assert!(s.list_dashboards("local").unwrap().is_empty());
}

/// AH-R400.
#[test]
fn a_second_start_moves_no_pin() {
    let s = old_database();
    initialize_schema(&s.connection.lock().unwrap()).unwrap();
    let pins = s.list_pins("local").unwrap();
    s.change_pin("local", &pins[0].pin_id, &in_sidebar(false), None)
        .unwrap();
    s.change_pin("local", &pins[2].pin_id, &on(None), None)
        .unwrap();
    let before = places(&s);
    assert_eq!(
        before,
        vec![(main_id(), None), (main_id(), None), (None, Some(2))]
    );
    {
        let conn = s.connection.lock().unwrap();
        let changes = || -> i64 {
            conn.query_row("SELECT total_changes()", [], |r| r.get(0))
                .unwrap()
        };
        let written = changes();
        initialize_schema(&conn).unwrap();
        assert_eq!(changes(), written, "no row is written");
    }
    assert_eq!(places(&s), before);
}

/// AH-R401.
#[test]
fn a_lost_place_reads_as_main() {
    let s = store();
    let app = publish(&s, "a", "app");
    let finance = s.create_dashboard("local", "Finance").unwrap().dashboard_id;
    let pin = s
        .pin_page("local", &app, &on(Some(&finance)), None)
        .unwrap();
    assert_eq!(
        (pin.dashboard_id.as_deref(), pin.sidebar_position),
        (Some(finance.as_str()), None)
    );
    let write = |sql: &str| s.connection.lock().unwrap().execute(sql, []).unwrap();
    let stored = || -> (Option<String>, Option<i64>) {
        let conn = s.connection.lock().unwrap();
        conn.query_row("SELECT dashboard_id, sidebar_position FROM pins", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    };
    write("DELETE FROM dashboards");
    assert_eq!(places(&s), vec![(main_id(), None)]);
    // Someone else's dashboard counts as lost too.
    write("INSERT INTO dashboards SELECT dashboard_id, 'bob', 'Theirs', 0 FROM pins");
    assert_eq!(places(&s), vec![(main_id(), None)]);
    assert_eq!(stored(), (Some(finance), None), "reading writes nothing");

    // An app that is only in the sidebar is published again as a document.
    s.change_pin("local", &pin.pin_id, &in_sidebar(true), None)
        .unwrap();
    s.change_pin("local", &pin.pin_id, &on(None), None).unwrap();
    assert_eq!(places(&s), vec![(None, Some(0))]);
    write("UPDATE pages SET kind = 'document'");
    assert_eq!(places(&s), vec![(main_id(), None)]);
    assert!(s.set_sidebar_order("local", &[]).unwrap());
    resize(&s, "local", &pin.pin_id, WidgetSize::LARGE).unwrap();
    assert_eq!(stored(), (None, Some(0)));
    write("UPDATE pages SET kind = 'app'");
    assert_eq!(places(&s), vec![(None, Some(0))]);
}

/// AH-R402: what each body asks for.
#[test]
fn a_new_place_is_read_from_the_body() {
    let place = |body: Value| parse_new_place(&body);
    assert_eq!(place(json!({})), Ok(Place::default()));
    assert_eq!(place(json!({"dashboardId": null})), Ok(on(None)));
    assert_eq!(place(json!({"dashboardId": "main"})), Ok(on(Some("main"))));
    assert_eq!(place(json!({"sidebar": true})), Ok(in_sidebar(true)));
    assert_eq!(place(json!({"sidebar": null})), Ok(Place::default()));
    let numbers = json!({"sidebar": true, "position": 3, "sidebarPosition": 1.0});
    let both = Place {
        position: Some(3),
        sidebar_position: Some(1),
        ..in_sidebar(true)
    };
    assert_eq!(place(numbers), Ok(both));
    let ends = json!({"position": null, "sidebarPosition": null});
    assert_eq!(place(ends), Ok(Place::default()));
    for bad in [
        json!({"dashboardId": 1}),
        json!({"dashboardId": " "}),
        json!({"sidebar": "yes"}),
        json!({"position": -1}),
        json!({"position": 1.5}),
        json!({"position": "1"}),
        json!({"sidebar": true, "sidebarPosition": -1}),
        json!({"sidebarPosition": 0}),
        json!({"sidebar": false, "sidebarPosition": 0}),
    ] {
        assert!(place(bad.clone()).is_err(), "{bad}");
    }
}

/// AH-R402.
#[test]
fn a_new_pin_goes_to_its_number_and_the_others_move_on() {
    let s = store();
    let pages: Vec<String> = ["a", "b", "c", "d"]
        .iter()
        .map(|p| publish(&s, p, "app"))
        .collect();
    let line = || -> Vec<(String, i64, Option<i64>)> {
        let pins = s.list_pins("local").unwrap();
        pins.into_iter()
            .map(|p| (p.page_id.unwrap(), p.position, p.sidebar_position))
            .collect()
    };
    let at = |position: i64, sidebar_position: i64| Place {
        position: Some(position),
        sidebar_position: Some(sidebar_position),
        ..Default::default()
    };
    for page in &pages[..3] {
        s.pin_page("local", page, &Place::default(), None).unwrap();
    }
    let gone = s.list_pins("local").unwrap()[1].clone();
    s.delete_pin("local", &gone.pin_id).unwrap();
    let back = Place {
        dashboard: Some(main_id()),
        sidebar: Some(true),
        ..at(gone.position, gone.sidebar_position.unwrap())
    };
    s.pin_page("local", &pages[1], &back, None).unwrap();
    let ids: Vec<String> = line().into_iter().map(|p| p.0).collect();
    assert_eq!(ids, pages[..3]);
    let far = Place {
        sidebar: Some(true),
        ..at(99, i64::MAX)
    };
    let last = s.pin_page("local", &pages[3], &far, None).unwrap();
    assert_eq!(last.dashboard_id, None);
    assert_eq!(line().last().unwrap().0, pages[3]);
    assert!(last.position < 99 && last.sidebar_position.unwrap() < 99);
    // A refusal moves nothing.
    let before = line();
    assert!(s.pin_page("local", &pages[0], &back, None).is_err());
    assert_eq!(line(), before);
}

/// AH-R403.
#[test]
fn naming_the_place_a_pin_has_does_not_move_it() {
    let s = store();
    let finance = s.create_dashboard("local", "Finance").unwrap().dashboard_id;
    let mut pins = Vec::new();
    for path in ["a", "b", "c"] {
        let page = publish(&s, path, "app");
        pins.push(s.insert_pin(&page_pin(&page)).unwrap());
    }
    let change = |i: usize, place: &Place| {
        s.change_pin("local", &pins[i].pin_id, place, None)
            .unwrap()
            .unwrap()
    };
    let same = Place {
        sidebar: Some(true),
        ..on(Some("main"))
    };
    assert_eq!(change(0, &same), pins[0]);
    let moved = change(0, &on(Some(&finance)));
    assert_eq!((moved.position, moved.sidebar_position), (3, Some(0)));
    let out = change(1, &in_sidebar(false));
    assert_eq!((out.position, out.sidebar_position), (1, None));
    let back = change(1, &in_sidebar(true));
    assert_eq!((back.position, back.sidebar_position), (1, Some(3)));
}

/// AH-R408.
#[test]
fn placing_a_page_returns_before_and_after() {
    let s = store();
    let version = crate::pages::NewVersion {
        kind: "app",
        size: Some(WidgetSize::LARGE),
        ..new_version("sp_1", "a", "h1")
    };
    let page = s.publish_page_version(&version).unwrap().page_id;
    let finance = s.create_dashboard("local", "Finance").unwrap().dashboard_id;
    let first = s
        .place_page("local", &page, &in_sidebar(true), None)
        .unwrap();
    assert_eq!(first.before, None);
    let pin = first.after.unwrap();
    assert_eq!((pin.size, &pin.dashboard_id), (WidgetSize::LARGE, &None));
    let small = Some(WidgetSize::SMALL);
    let second = s
        .place_page("local", &page, &on(Some(&finance)), small)
        .unwrap();
    assert_eq!(second.before, Some(pin.clone()));
    let after = second.after.unwrap();
    assert_eq!(after.pin_id, pin.pin_id);
    assert_eq!(after.dashboard_id, Some(finance));
    assert_eq!(after.sidebar_position, Some(0));
    assert_eq!(after.size, WidgetSize::SMALL);
}

/// AH-R408, and AH-R403 for the route, which never removes.
#[test]
fn no_place_left_removes_the_pin() {
    let s = store();
    let page = publish(&s, "a", "app");
    let nowhere = Place {
        sidebar: Some(false),
        ..on(None)
    };
    let nothing = Placed {
        before: None,
        after: None,
    };
    assert_eq!(
        s.place_page("local", &page, &nowhere, None).unwrap(),
        nothing
    );
    assert!(s.pin_page("local", &page, &nowhere, None).is_err());
    let pin = s.pin_page("local", &page, &Place::default(), None).unwrap();
    assert!(matches!(
        s.change_pin("local", &pin.pin_id, &nowhere, None),
        Err(OrchestratorError::InvalidContract(_))
    ));
    assert_eq!(s.list_pins("local").unwrap(), vec![pin.clone()]);
    let gone = s.place_page("local", &page, &nowhere, None).unwrap();
    assert_eq!((gone.before, gone.after), (Some(pin), None));
    assert!(s.list_pins("local").unwrap().is_empty());
}

/// AH-R408.
#[test]
fn placing_a_page_of_someone_else_is_not_found() {
    let s = store();
    let app = publish(&s, "a", "app");
    let report = publish(&s, "b", "document");
    let theirs = s.create_dashboard("bob", "Theirs").unwrap().dashboard_id;
    let place = |user: &str, page: &str, place: &Place| s.place_page(user, page, place, None);
    for refused in [
        place("bob", &app, &Place::default()),
        place("local", "pg_none", &Place::default()),
        place("local", &app, &on(Some(&theirs))),
        place("local", &app, &on(Some("db_none"))),
    ] {
        assert!(matches!(refused, Err(OrchestratorError::NotFound(_))));
    }
    assert!(matches!(
        place("local", &report, &in_sidebar(true)),
        Err(OrchestratorError::InvalidContract(_))
    ));
    assert!(s.list_pins("local").unwrap().is_empty());
}

/// AH-R407.
#[test]
fn a_deleted_dashboards_pins_go_to_the_end_of_main_in_their_order() {
    let s = store();
    let finance = s.create_dashboard("local", "Finance").unwrap().dashboard_id;
    let pages: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|p| publish(&s, p, "app"))
        .collect();
    s.pin_page("local", &pages[0], &on(Some(&finance)), None)
        .unwrap();
    let both = Place {
        sidebar: Some(true),
        ..on(Some(&finance))
    };
    s.pin_page("local", &pages[1], &both, None).unwrap();
    s.pin_page("local", &pages[2], &Place::default(), None)
        .unwrap();
    assert!(!s.delete_dashboard("bob", &finance).unwrap());
    assert!(s.delete_dashboard("local", &finance).unwrap());
    assert!(!s.delete_dashboard("local", &finance).unwrap());
    let left: Vec<_> = s
        .list_pins("local")
        .unwrap()
        .into_iter()
        .map(|p| (p.page_id.unwrap(), p.dashboard_id, p.sidebar_position))
        .collect();
    let want = vec![
        (pages[2].clone(), main_id(), Some(1)),
        (pages[0].clone(), main_id(), None),
        (pages[1].clone(), main_id(), Some(0)),
    ];
    assert_eq!(left, want);
}

/// AH-R303.
#[test]
fn one_of_cols_and_rows_alone_is_400() {
    let size = |body: Value| parse_size(&body);
    assert_eq!(
        size(json!({"cols": 2})).unwrap_err(),
        "cols and rows must be sent together"
    );
    assert!(size(json!({"rows": 1, "size": "s"})).is_err());
    assert!(size(json!({"cols": 2, "rows": null})).is_err());
    for bad in [
        json!({"cols": 5, "rows": 1}),
        json!({"cols": 1, "rows": 4}),
        json!({"cols": 0, "rows": 1}),
        json!({"cols": 1.5, "rows": 1}),
        json!({"cols": "2", "rows": 1}),
        json!({"cols": 2, "rows": 1, "size": "xl"}),
        json!({"size": 3}),
    ] {
        assert!(size(bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(size(json!({})), Ok(None));
    assert_eq!(size(json!({"size": "l"})), Ok(Some(WidgetSize::LARGE)));
    let both = json!({"cols": 3, "rows": 1, "size": "s"});
    assert_eq!(size(both), Ok(WidgetSize::new(3, 1)));
}

#[test]
fn create_validation_refuses_unknown_kind_bad_size_and_missing_fields() {
    for body in [
        json!({}),
        json!({"kind": "poster"}),
        json!({"kind": "page"}),
        json!({"kind": "page", "pageId": ""}),
        json!({"kind": "page", "pageId": "pg_1", "size": "xl"}),
        json!({"kind": "tool_card", "runId": "r"}),
        json!({"kind": "tool_card", "callId": "c"}),
        json!({"kind": "inbox", "size": 3}),
        json!([1]),
    ] {
        assert!(parse_create(&body).is_err(), "{body}");
    }
    assert_eq!(
        parse_create(&json!({"kind": "page", "pageId": "pg_1", "size": "l"})).unwrap(),
        CreatePin::Page {
            page_id: "pg_1".into(),
            size: Some(WidgetSize::LARGE)
        }
    );
    assert_eq!(
        parse_create(&json!({"kind": "tool_card", "runId": "r", "callId": "c"})).unwrap(),
        CreatePin::ToolCard {
            run_id: "r".into(),
            call_id: "c".into(),
            size: None
        }
    );
    assert_eq!(
        parse_create(&json!({"kind": "inbox"})).unwrap(),
        CreatePin::Inbox { size: None }
    );
}

#[test]
fn a_page_and_the_inbox_pin_once_per_user_and_positions_follow() {
    let s = store();
    let a = s.insert_pin(&page_pin("pg_1")).unwrap();
    let b = s.insert_pin(&inbox()).unwrap();
    assert!(a.pin_id.starts_with("pn_"));
    assert_eq!((a.position, b.position), (0, 1));
    for again in [page_pin("pg_1"), inbox()] {
        match s.insert_pin(&again) {
            Err(OrchestratorError::Conflict(m)) => assert!(m.contains("already_pinned")),
            other => panic!("{other:?}"),
        }
    }
    // Another user may pin the same page and has their own board from position 0.
    let other = NewPin {
        user_id: "bob",
        ..page_pin("pg_1")
    };
    assert_eq!(s.insert_pin(&other).unwrap().position, 0);
    assert_eq!(s.list_pins("local").unwrap().len(), 2);
}

#[test]
fn order_needs_every_pin_once_and_a_refusal_changes_nothing() {
    let s = store();
    let a = s.insert_pin(&page_pin("pg_1")).unwrap().pin_id;
    let b = s.insert_pin(&page_pin("pg_2")).unwrap().pin_id;
    let c = s.insert_pin(&inbox()).unwrap().pin_id;
    assert!(s
        .set_pin_order("local", &[c.clone(), b.clone(), a.clone()])
        .unwrap());
    let ids = |s: &SqliteWorkflowStore| -> Vec<String> {
        s.list_pins("local")
            .unwrap()
            .into_iter()
            .map(|p| p.pin_id)
            .collect()
    };
    assert_eq!(ids(&s), vec![c.clone(), b.clone(), a.clone()]);
    for bad in [
        vec![a.clone(), b.clone()],
        vec![a.clone(), a.clone(), b.clone()],
        vec![a.clone(), b.clone(), "pn_unknown".into()],
    ] {
        assert!(!s.set_pin_order("local", &bad).unwrap());
    }
    assert_eq!(ids(&s), vec![c, b, a]);
}

#[test]
fn size_and_delete_are_the_owners_only() {
    let s = store();
    let a = s.insert_pin(&page_pin("pg_1")).unwrap();
    assert!(resize(&s, "bob", &a.pin_id, WidgetSize::LARGE).is_none());
    let read = resize(&s, "local", &a.pin_id, WidgetSize::LARGE).unwrap();
    assert_eq!(read.size, WidgetSize::LARGE);
    assert!(!s.delete_pin("bob", &a.pin_id).unwrap());
    assert!(s.delete_pin("local", &a.pin_id).unwrap());
    assert!(!s.delete_pin("local", &a.pin_id).unwrap());
}

#[test]
fn deleting_a_page_drops_its_pins_and_only_those() {
    let s = store();
    let gone = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    let kept = s
        .publish_page_version(&new_version("sp_a", "s.html", "h2"))
        .unwrap();
    s.insert_pin(&page_pin(&gone.page_id)).unwrap();
    let keep = s.insert_pin(&page_pin(&kept.page_id)).unwrap();
    let inbox_pin = s.insert_pin(&inbox()).unwrap();
    s.delete_page("local", &gone.page_id).unwrap().unwrap();
    let left: Vec<String> = s
        .list_pins("local")
        .unwrap()
        .into_iter()
        .map(|p| p.pin_id)
        .collect();
    assert_eq!(left, vec![keep.pin_id, inbox_pin.pin_id]);
}

/// Team-apps TA-R73: two people pin one app, and what one of them does stays theirs.
#[test]
fn two_people_pin_one_app_and_each_change_touches_one_of_them() {
    let s = store();
    let app = publish(&s, "a", "app");
    let report = publish(&s, "b", "document");
    let mine = s.pin_page("local", &app, &Place::default(), None).unwrap();
    s.insert_pin(&inbox()).unwrap();
    let theirs = s
        .pin_shared_app("bob", &app, &Place::default(), None)
        .unwrap();
    assert_eq!(theirs.dashboard_id, main_id());
    assert_eq!((theirs.position, theirs.sidebar_position), (0, Some(0)));
    let tile = s
        .insert_pin(&NewPin {
            user_id: "bob",
            ..inbox()
        })
        .unwrap();
    for refused in [&report, "pg_none"] {
        assert!(matches!(
            s.pin_shared_app("bob", refused, &Place::default(), None),
            Err(OrchestratorError::NotFound(_))
        ));
    }
    assert!(matches!(
        s.pin_shared_app("bob", &app, &Place::default(), None),
        Err(OrchestratorError::Conflict(_))
    ));

    let my_pins = s.list_pins("local").unwrap();
    let their_pins = || s.list_pins("bob").unwrap();
    let board = s.create_dashboard("bob", "Theirs").unwrap().dashboard_id;
    let moved = s
        .change_pin("bob", &theirs.pin_id, &on(Some(&board)), None)
        .unwrap()
        .unwrap();
    assert_eq!(moved.dashboard_id.as_deref(), Some(board.as_str()));
    resize(&s, "bob", &theirs.pin_id, WidgetSize::LARGE).unwrap();
    let order = [tile.pin_id.clone(), theirs.pin_id.clone()];
    assert!(s.set_pin_order("bob", &order).unwrap());
    assert!(s
        .set_sidebar_order("bob", std::slice::from_ref(&theirs.pin_id))
        .unwrap());
    assert_eq!(s.list_pins("local").unwrap(), my_pins);
    assert!(s
        .change_pin("local", &theirs.pin_id, &on(None), None)
        .unwrap()
        .is_none());
    assert!(!s.delete_pin("local", &theirs.pin_id).unwrap());

    let before = their_pins();
    resize(&s, "local", &mine.pin_id, WidgetSize::SMALL).unwrap();
    s.change_pin("local", &mine.pin_id, &on(None), None)
        .unwrap()
        .unwrap();
    assert!(s.delete_pin("local", &mine.pin_id).unwrap());
    assert_eq!(their_pins(), before);
    assert!(s.delete_pin("bob", &theirs.pin_id).unwrap());
    assert_eq!(their_pins().len(), 1);

    s.pin_page("local", &app, &Place::default(), None).unwrap();
    s.pin_shared_app("bob", &app, &Place::default(), None)
        .unwrap();
    s.delete_page("local", &app).unwrap().unwrap();
    for user in ["local", "bob"] {
        let left = s.list_pins(user).unwrap();
        assert!(left.iter().all(|p| p.kind == "inbox"), "{user}: {left:?}");
    }
}

#[test]
fn app_erase_removes_pins_of_its_pages_and_tool_cards_in_it() {
    let s = store();
    let in_a = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    let in_b = s
        .publish_page_version(&new_version("sp_b", "r.html", "h2"))
        .unwrap();
    s.insert_pin(&page_pin(&in_a.page_id)).unwrap();
    let page_b = s.insert_pin(&page_pin(&in_b.page_id)).unwrap();
    let card = |space: &'static str, call: &'static str| NewPin {
        user_id: "local",
        kind: "tool_card",
        size: WidgetSize::MEDIUM,
        run_id: Some("run-1"),
        call_id: Some(call),
        tool: Some("mail_list"),
        skill: Some("mail"),
        space_id: Some(space),
        ..Default::default()
    };
    s.insert_pin(&card("sp_a", "c1")).unwrap();
    let card_b = s.insert_pin(&card("sp_b", "c2")).unwrap();
    let inbox_pin = s.insert_pin(&inbox()).unwrap();
    {
        let conn = s.connection.lock().unwrap();
        crate::app_retention::erase_space_rows(&conn, "sp_a").unwrap();
    }
    let left: Vec<String> = s
        .list_pins("local")
        .unwrap()
        .into_iter()
        .map(|p| p.pin_id)
        .collect();
    assert_eq!(left, vec![page_b.pin_id, card_b.pin_id, inbox_pin.pin_id]);
}

fn append_event(s: &SqliteWorkflowStore, run: &str, data: Value) {
    let raw = crate::events::outbox_event_json(crate::events::TYPE_OUTBOX_CARD, run, data).unwrap();
    s.append_outbox_event(run, crate::events::TYPE_OUTBOX_CARD, &raw)
        .unwrap();
}

#[test]
fn a_tool_card_reads_from_the_stored_event_and_is_none_once_it_is_gone() {
    let s = store();
    // No event at all: absent (DB-R11), so the list leaves `toolCard` out.
    assert!(s.find_tool_card_event("run-1", "call-1").unwrap().is_none());
    // A page card event and a tool card event of another call are not this call's card.
    append_event(&s, "run-1", json!({"source": "page", "callId": "call-1"}));
    append_event(
        &s,
        "run-1",
        json!({"source": "tool", "callId": "other", "jig": "j0", "ir": {}, "data": {}}),
    );
    assert!(s.find_tool_card_event("run-1", "call-1").unwrap().is_none());
    append_event(
        &s,
        "run-1",
        json!({"source": "tool", "callId": "call-1", "tool": "mail_list", "skill": "mail",
               "jig": "jig.list", "ir": {"t": 1}, "data": {"messages": [1]}}),
    );
    let ev = s.find_tool_card_event("run-1", "call-1").unwrap().unwrap();
    assert_eq!(ev.tool, "mail_list");
    assert_eq!(ev.jig, "jig.list");
    assert_eq!(ev.data, json!({"messages": [1]}));
    assert!(ev.created_at > 0);
    // Another run's id never finds it.
    assert!(s.find_tool_card_event("run-2", "call-1").unwrap().is_none());
}

fn record(seq: u64, body: Value) -> Record {
    Record {
        v: 1,
        seq,
        id: format!("r{seq}"),
        prev: String::new(),
        ts: "2026-12-09T00:00:00Z".into(),
        run: "run-1".into(),
        lane: "main".into(),
        agent: String::new(),
        parent_lane: None,
        round: 0,
        src: String::new(),
        kind: "message".into(),
        body_sha256: String::new(),
        origin: None,
        body: Some(body),
        digest: String::new(),
    }
}

#[test]
fn tool_arguments_are_copied_byte_exact_from_the_thread_log() {
    let exact = "{ \"messages\":[{\"subject\" : \"Quarterly plan\"}],  \"n\":1 }";
    let records = vec![
        record(
            1,
            json!({"msg": {"role": "user", "parts": [{"type": "text", "text": "hi"}]}}),
        ),
        record(
            2,
            json!({"msg": {"role": "assistant", "parts": [
                {"type": "tool_use", "id": "call-1", "name": "mail_list", "arguments": exact},
                {"type": "tool_use", "id": "call-2", "name": "x", "arguments": "{}"}]}}),
        ),
    ];
    assert_eq!(tool_arguments(&records, "call-1").as_deref(), Some(exact));
    assert_eq!(tool_arguments(&records, "call-2").as_deref(), Some("{}"));
    assert_eq!(tool_arguments(&records, "call-9"), None);
    // Over 16 KiB is stored as it is (design question 7).
    let big = format!("{{\"x\":\"{}\"}}", "a".repeat(20_000));
    let records = vec![record(
        1,
        json!({"msg": {"role": "assistant", "parts": [
            {"type": "tool_use", "id": "c", "name": "t", "arguments": big}]}}),
    )];
    assert_eq!(tool_arguments(&records, "c").unwrap().len(), big.len());
}

#[test]
fn a_tool_card_pin_stores_its_copy_and_no_ir() {
    let s = store();
    let row = s
        .insert_pin(&NewPin {
            user_id: "local",
            kind: "tool_card",
            size: WidgetSize::MEDIUM,
            run_id: Some("run-1"),
            call_id: Some("call-1"),
            tool: Some("mail_list"),
            skill: Some("mail"),
            args_json: Some("{ \"a\": 1 }"),
            space_id: Some("sp_a"),
            ..Default::default()
        })
        .unwrap();
    let got = s.get_pin("local", &row.pin_id).unwrap().unwrap();
    assert_eq!(got.args_json.as_deref(), Some("{ \"a\": 1 }"));
    assert_eq!(got.space_id.as_deref(), Some("sp_a"));
    assert_eq!(got.tool.as_deref(), Some("mail_list"));
}

// ---------------------------------------------------------------------------------------------
// Card refresh state (DB-R29 to DB-R33, DB-R49)
// ---------------------------------------------------------------------------------------------

/// A run row as the start path writes it: `source` and the idempotency key given, `RUNNING`.
fn add_run(s: &SqliteWorkflowStore, run: &str, source: Option<&str>) {
    s.persist_run_spec_with_origin(
        run,
        "{}",
        Some("sess-1"),
        "urn:vam:agent:x",
        Some(&format!("key-{run}")),
        "principal",
        "local",
        source,
        None,
    )
    .unwrap();
}

fn refresh_source(pin: &str) -> String {
    format!("{}{pin}", crate::card_refresh::SOURCE_PREFIX)
}

/// A page pin claimed by a running refresh run.
fn refreshing_page_pin(s: &SqliteWorkflowStore, run: &str) -> (PinRow, String) {
    let page = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    let pin = s.insert_pin(&page_pin(&page.page_id)).unwrap();
    add_run(s, run, Some(&refresh_source(&pin.pin_id)));
    s.claim_refresh("local", &pin.pin_id, run).unwrap().unwrap();
    (pin, page.page_id)
}

fn pin_now(s: &SqliteWorkflowStore, pin: &PinRow) -> PinRow {
    s.get_pin("local", &pin.pin_id).unwrap().unwrap()
}

#[test]
fn a_claim_takes_the_pin_once_and_a_release_puts_back_what_was_there() {
    // DB-R49 and DB-R21: the pin is `running` with the run's id; a second claim is refused.
    let s = store();
    let page = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    let pin = s.insert_pin(&page_pin(&page.page_id)).unwrap();
    let before = s
        .claim_refresh("local", &pin.pin_id, "run-1")
        .unwrap()
        .unwrap();
    assert_eq!(before.state, "idle");
    let got = pin_now(&s, &pin);
    assert_eq!(
        (got.refresh_state.as_str(), got.refresh_run_id.as_deref()),
        ("running", Some("run-1"))
    );
    assert!(s
        .claim_refresh("local", &pin.pin_id, "run-2")
        .unwrap()
        .is_none());
    // Another user's claim finds no pin.
    assert!(s
        .claim_refresh("other", &pin.pin_id, "run-3")
        .unwrap()
        .is_none());
    // A release by a run that does not hold the pin changes nothing; the holder's restores it.
    s.release_refresh(&pin.pin_id, "run-2", &before).unwrap();
    assert_eq!(pin_now(&s, &pin).refresh_state, "running");
    s.release_refresh(&pin.pin_id, "run-1", &before).unwrap();
    let got = pin_now(&s, &pin);
    assert_eq!(
        (got.refresh_state.as_str(), got.refresh_run_id),
        ("idle", None)
    );
}

#[test]
fn a_failed_pin_can_be_claimed_again_and_loses_its_error() {
    let s = store();
    let (pin, _) = refreshing_page_pin(&s, "run-1");
    assert!(s
        .fail_refresh(&pin.pin_id, "run-1", REASON_NO_AGENT, true)
        .unwrap());
    let got = pin_now(&s, &pin);
    assert_eq!(got.refresh_state, "failed");
    assert_eq!(
        got.refresh_error.as_deref(),
        Some("agent no longer available")
    );
    assert_eq!(got.refresh_run_id, None);
    let before = s
        .claim_refresh("local", &pin.pin_id, "run-2")
        .unwrap()
        .unwrap();
    assert_eq!(before.state, "failed");
    let got = pin_now(&s, &pin);
    assert_eq!(
        (got.refresh_state.as_str(), got.refresh_error),
        ("running", None)
    );
}

#[test]
fn a_publish_by_the_refresh_run_settles_the_pin_and_a_later_failure_leaves_it_idle() {
    // DB-R29, and "publish then fail stays idle".
    let s = store();
    let (pin, page) = refreshing_page_pin(&s, "run-1");
    assert!(s.mark_pin_refreshed("run-1", &page).unwrap());
    let got = pin_now(&s, &pin);
    assert_eq!(got.refresh_state, "idle");
    assert!(got.refreshed_at.is_some());
    assert_eq!(got.refresh_run_id.as_deref(), Some("run-1"));
    on_run_state(&s, "run-1", "FAILED");
    let got = pin_now(&s, &pin);
    assert_eq!(
        (got.refresh_state.as_str(), got.refresh_error),
        ("idle", None)
    );
    // A second publish of the same run is not a second settle.
    assert!(!s.mark_pin_refreshed("run-1", &page).unwrap());
}

#[test]
fn a_publish_only_settles_the_pin_of_its_own_run_page_and_source() {
    let s = store();
    let (pin, page) = refreshing_page_pin(&s, "run-1");
    // A person's run, a schedule's run and a run of another card's source publish the page.
    add_run(&s, "run-person", None);
    add_run(&s, "run-sched", Some("broker:sched-1"));
    add_run(&s, "run-other", Some(&refresh_source("pn_other")));
    for run in ["run-person", "run-sched", "run-other", "run-unknown"] {
        assert!(!s.mark_pin_refreshed(run, &page).unwrap(), "{run}");
    }
    // The holder, on another page, settles nothing.
    assert!(!s.mark_pin_refreshed("run-1", "pg_elsewhere").unwrap());
    assert_eq!(pin_now(&s, &pin).refresh_state, "running");
}

#[test]
fn a_stale_run_never_flips_a_newer_refresh() {
    // The first run ended `failed` (pin failed), a second refresh began; the first run's late
    // publish or end finds the pin is not its own.
    let s = store();
    let (pin, page) = refreshing_page_pin(&s, "run-1");
    add_run(&s, "run-2", Some(&refresh_source(&pin.pin_id)));
    on_run_state(&s, "run-1", "FAILED");
    assert_eq!(pin_now(&s, &pin).refresh_state, "failed");
    s.claim_refresh("local", &pin.pin_id, "run-2")
        .unwrap()
        .unwrap();
    assert!(!s.mark_pin_refreshed("run-1", &page).unwrap());
    on_run_state(&s, "run-1", "SUCCEEDED");
    on_run_state(&s, "run-1", "CANCELLED");
    assert!(!s.fail_refresh(&pin.pin_id, "run-1", "x", false).unwrap());
    assert!(!s
        .move_tool_card_pin(&pin.pin_id, "run-1", "c", "s", None)
        .unwrap());
    let got = pin_now(&s, &pin);
    assert_eq!(
        (got.refresh_state.as_str(), got.refresh_run_id.as_deref()),
        ("running", Some("run-2"))
    );
    // The right run's end still settles it.
    on_run_state(&s, "run-2", "SUCCEEDED");
    assert_eq!(
        pin_now(&s, &pin).refresh_error.as_deref(),
        Some(REASON_NO_PUBLISH)
    );
}

#[test]
fn each_way_a_refresh_run_ends_without_a_publish_has_its_host_reason() {
    // DB-R31: the page keeps its version, the pin is failed with a short host reason.
    let cases = [
        ("FAILED", REASON_FAILED),
        ("REJECTED", REASON_FAILED),
        ("TIMED_OUT", REASON_FAILED),
        ("EXPIRED", REASON_FAILED),
        ("CANCELLED", REASON_STOPPED),
        ("SUCCEEDED", REASON_NO_PUBLISH),
    ];
    for (state, want) in cases {
        let s = store();
        let (pin, page) = refreshing_page_pin(&s, "run-1");
        on_run_state(&s, "run-1", state);
        let got = pin_now(&s, &pin);
        assert_eq!(got.refresh_state, "failed", "{state}");
        assert_eq!(got.refresh_error.as_deref(), Some(want), "{state}");
        assert_eq!(got.refreshed_at, None, "{state}");
        assert_eq!(
            s.get_page("local", &page).unwrap().unwrap().current_version,
            1
        );
    }
}

#[test]
fn a_run_stopped_by_its_owner_reads_as_stopped_even_when_it_ends_failed() {
    let s = store();
    let (pin, _) = refreshing_page_pin(&s, "run-1");
    s.complete_run_with_result("run-1", "FAILED", r#"{"reason":"stopped"}"#)
        .unwrap();
    assert_eq!(
        pin_now(&s, &pin).refresh_error.as_deref(),
        Some(REASON_STOPPED)
    );
}

#[test]
fn a_run_state_that_is_not_an_end_changes_nothing() {
    let s = store();
    let (pin, _) = refreshing_page_pin(&s, "run-1");
    for state in ["RUNNING", "PAUSED", "PENDING"] {
        on_run_state(&s, "run-1", state);
    }
    assert_eq!(pin_now(&s, &pin).refresh_state, "running");
}

fn tool_pin(s: &SqliteWorkflowStore, refresh_run: &str) -> PinRow {
    let pin = s
        .insert_pin(&NewPin {
            user_id: "local",
            kind: "tool_card",
            size: WidgetSize::MEDIUM,
            run_id: Some("run-old"),
            call_id: Some("call-old"),
            tool: Some("mail_list"),
            skill: Some("mail"),
            args_json: Some(r#"{"folder":"inbox"}"#),
            space_id: Some("sp_a"),
            ..Default::default()
        })
        .unwrap();
    add_run(s, refresh_run, Some(&refresh_source(&pin.pin_id)));
    s.claim_refresh("local", &pin.pin_id, refresh_run)
        .unwrap()
        .unwrap();
    pin
}

#[test]
fn a_tool_card_refresh_moves_the_pin_to_the_newest_card_of_the_same_tool() {
    // DB-R30: newest runId and callId, idle, refreshed_at; a card of another tool is not it.
    let s = store();
    let pin = tool_pin(&s, "run-new");
    for (call, tool) in [
        ("c1", "mail_list"),
        ("c2", "calendar_list"),
        ("c3", "mail_list"),
    ] {
        append_event(
            &s,
            "run-new",
            json!({"source": "tool", "callId": call, "tool": tool, "skill": "mail",
                   "jig": "j", "ir": {}, "data": {}}),
        );
    }
    on_run_state(&s, "run-new", "SUCCEEDED");
    let got = pin_now(&s, &pin);
    assert_eq!(got.refresh_state, "idle");
    assert_eq!(got.run_id.as_deref(), Some("run-new"));
    assert_eq!(got.call_id.as_deref(), Some("c3"));
    assert!(got.refreshed_at.is_some());
    // No thread log in this store: the old arguments stay (nothing is invented).
    assert_eq!(got.args_json.as_deref(), Some(r#"{"folder":"inbox"}"#));
}

#[test]
fn a_tool_card_refresh_without_a_new_card_from_the_tool_fails_the_pin() {
    let s = store();
    let pin = tool_pin(&s, "run-new");
    append_event(
        &s,
        "run-new",
        json!({"source": "tool", "callId": "c1", "tool": "calendar_list", "skill": "cal",
               "jig": "j", "ir": {}, "data": {}}),
    );
    // A page-source card of the run is not a tool card either.
    append_event(
        &s,
        "run-new",
        json!({"source": "page", "callId": "c2", "tool": "mail_list"}),
    );
    on_run_state(&s, "run-new", "SUCCEEDED");
    let got = pin_now(&s, &pin);
    assert_eq!(got.refresh_state, "failed");
    assert_eq!(got.refresh_error.as_deref(), Some(REASON_NO_CARD));
    assert_eq!(got.call_id.as_deref(), Some("call-old"));
}

#[test]
fn the_card_cap_counts_only_this_pins_card_refresh_runs() {
    // DB-R23 and DB-R33: a schedule's `broker:` runs, a person's and another pin's do not count.
    let s = store();
    let page = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    let pin = s.insert_pin(&page_pin(&page.page_id)).unwrap();
    add_run(&s, "r-b1", Some("broker:sched"));
    add_run(&s, "r-b2", Some("broker:sched"));
    add_run(&s, "r-p", None);
    add_run(&s, "r-o", Some(&refresh_source("pn_other")));
    assert!(s
        .refresh_run_times_since(&pin.pin_id, 0)
        .unwrap()
        .is_empty());
    add_run(&s, "r-1", Some(&refresh_source(&pin.pin_id)));
    add_run(&s, "r-2", Some(&refresh_source(&pin.pin_id)));
    assert_eq!(s.refresh_run_times_since(&pin.pin_id, 0).unwrap().len(), 2);
    // Only runs inside the window count.
    let future = crate::catalog::unix_timestamp() + 10;
    assert!(s
        .refresh_run_times_since(&pin.pin_id, future)
        .unwrap()
        .is_empty());
}

#[test]
fn a_schedule_run_that_republishes_keeps_its_source_and_never_settles_a_pin() {
    // DB-R33: its source stays `broker:<id>`, and no refresh run id holds the pin for it.
    let s = store();
    let (pin, page) = refreshing_page_pin(&s, "run-1");
    add_run(&s, "run-sched", Some("broker:sched-1"));
    assert_eq!(
        s.run_source("run-sched").unwrap().as_deref(),
        Some("broker:sched-1")
    );
    assert!(!s.mark_pin_refreshed("run-sched", &page).unwrap());
    assert_eq!(pin_now(&s, &pin).refresh_state, "running");
}

#[test]
fn a_page_remembers_its_refresh_thread_once_the_first_refresh_made_it() {
    // DB-R24: created and stored on the first refresh, then reused.
    let s = store();
    let page = s
        .publish_page_version(&new_version("sp_a", "r.html", "h1"))
        .unwrap();
    assert_eq!(s.page_refresh_thread(&page.page_id).unwrap(), None);
    s.set_page_refresh_thread(&page.page_id, "th_refresh")
        .unwrap();
    assert_eq!(
        s.page_refresh_thread(&page.page_id).unwrap().as_deref(),
        Some("th_refresh")
    );
    // A republish (a refresh run's own) keeps it.
    s.publish_page_version(&new_version("sp_a", "r.html", "h2"))
        .unwrap();
    assert_eq!(
        s.page_refresh_thread(&page.page_id).unwrap().as_deref(),
        Some("th_refresh")
    );
}

#[test]
fn the_startup_sweep_fails_a_pin_whose_refresh_run_is_missing_and_keeps_a_live_one() {
    let s = store();
    // Claimed, then vamd died before the run row was written.
    let page = s
        .publish_page_version(&new_version("sp_a", "orphan.html", "h9"))
        .unwrap();
    let orphan = s.insert_pin(&page_pin(&page.page_id)).unwrap();
    s.claim_refresh("local", &orphan.pin_id, "run-gone")
        .unwrap()
        .unwrap();
    // A refresh whose run is still live.
    let (live, _) = refreshing_page_pin(&s, "run-live");
    assert_eq!(s.fail_orphan_refreshes().unwrap(), 1);
    let got = pin_now(&s, &orphan);
    assert_eq!(got.refresh_state, "failed");
    assert_eq!(got.refresh_error.as_deref(), Some(REASON_FAILED));
    assert_eq!(pin_now(&s, &live).refresh_state, "running");
    // A failed pin can be refreshed again.
    assert!(s
        .claim_refresh("local", &orphan.pin_id, "run-next")
        .unwrap()
        .is_some());
}
