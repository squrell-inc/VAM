use super::*;

fn store() -> SqliteWorkflowStore {
    SqliteWorkflowStore::in_memory().unwrap()
}

fn code(result: Result<Dashboard, OrchestratorError>) -> String {
    match result {
        Err(OrchestratorError::Conflict(m)) => m.split(':').next().unwrap().to_string(),
        Err(OrchestratorError::InvalidContract(_)) => "400".into(),
        other => panic!("{other:?}"),
    }
}

/// AH-R406.
#[test]
fn names_are_compared_without_capitals_in_every_script() {
    let s = store();
    let summer = s.create_dashboard("local", "  ÉTÉ \u{a0} 2027 ").unwrap();
    assert_eq!(summer.name, "ÉTÉ 2027");
    assert!(summer.dashboard_id.starts_with("db_") && summer.dashboard_id.len() == 29);
    for taken in ["été 2027", "Été  2027", "main", "MAIN", " Sidebar "] {
        assert_eq!(
            code(s.create_dashboard("local", taken)),
            "name_taken",
            "{taken}"
        );
        if !taken.starts_with(['é', 'É']) {
            let renamed = s.rename_dashboard("local", &summer.dashboard_id, taken);
            assert_eq!(code(renamed.map(Option::unwrap)), "name_taken", "{taken}");
        }
    }
    s.create_dashboard("local", "οδοσ").unwrap();
    for taken in ["ΟΔΟΣ", "οδος"] {
        assert_eq!(code(s.create_dashboard("local", taken)), "name_taken");
    }
    // Its own name in other letters is no clash, and another person's dashboards don't count.
    let id = &summer.dashboard_id;
    let renamed = s
        .rename_dashboard("local", id, "été 2027")
        .unwrap()
        .unwrap();
    assert_eq!(
        (renamed.name.as_str(), &renamed.dashboard_id),
        ("été 2027", id)
    );
    assert!(s.create_dashboard("bob", "ÉTÉ 2027").is_ok());
    assert!(s.rename_dashboard("bob", id, "Mine").unwrap().is_none());
    let long = "é".repeat(60);
    assert!(s.create_dashboard("local", &long).is_ok());
    for bad in ["", "   ", "a\tb", "a\u{7}", &format!("{long}é")] {
        assert_eq!(code(s.create_dashboard("local", bad)), "400", "{bad:?}");
    }
}

/// AH-R406.
#[test]
fn the_21st_dashboard_is_refused() {
    let s = store();
    for n in 0..MAX_DASHBOARDS {
        s.create_dashboard("local", &format!("Board {n}")).unwrap();
    }
    assert_eq!(code(s.create_dashboard("local", "One more")), "too_many");
    let all = s.list_dashboards("local").unwrap();
    assert_eq!(all.len(), 20);
    assert!(s.delete_dashboard("local", &all[3].dashboard_id).unwrap());
    let last = s.create_dashboard("local", "One more").unwrap();
    assert_eq!(s.list_dashboards("local").unwrap().last(), Some(&last));
}

/// AH-R406: the check and the write are one step.
#[test]
fn two_creates_at_once_make_one() {
    let s = store();
    for n in 0..MAX_DASHBOARDS - 1 {
        s.create_dashboard("local", &format!("Board {n}")).unwrap();
    }
    let made = |name: fn(usize) -> String| {
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|i| {
                    let s = &s;
                    scope.spawn(move || s.create_dashboard("local", &name(i)).is_ok())
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|ok| *ok)
                .count()
        })
    };
    // Eight names that all differ, with one place left.
    assert_eq!(made(|i| format!("Last {i}")), 1);
    let all = s.list_dashboards("local").unwrap();
    s.delete_dashboard("local", &all[0].dashboard_id).unwrap();
    s.delete_dashboard("local", &all[1].dashboard_id).unwrap();
    // The same name eight times, with two places left.
    assert_eq!(made(|_| "Finance".into()), 1);
}

/// AH-R408.
#[test]
fn a_dashboard_is_found_by_its_name() {
    let s = store();
    let finance = s.create_dashboard("local", "Finance").unwrap();
    let find = |user: &str, name: &str| s.dashboard_by_name(user, name).unwrap();
    assert_eq!(find("local", " FINANCE "), Some(finance.dashboard_id));
    assert_eq!(find("local", "main"), Some("main".into()));
    assert_eq!(find("local", "Sidebar"), None);
    assert_eq!(find("local", ""), None);
    assert_eq!(find("bob", "Finance"), None);
}
