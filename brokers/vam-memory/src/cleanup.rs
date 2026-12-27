//! The work the service does on its own (ME-R107, ME-R108, ME-R112): at start it finishes what each
//! tenant's file still owes, then it removes expired facts of every scope, and that again once a
//! day.
//!
//! A file is cleaned on a connection of its own while the service answers the other tenants; calls
//! for that tenant get `memory_unavailable:` until it is done. A file that fails is left to the next
//! call for its tenant and to the next start.

use std::sync::Mutex;
use std::time::Duration;

use crate::broker::MemoryBroker;
use crate::error::MemoryError;
use crate::store::{finish, open_tenant_db, owes_work, tenant_db_path, tenants};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Find the files that owe work, so that no call gets at them, then do the work on a thread of its
/// own. Call it before the first request is served.
pub fn start(broker: &MemoryBroker) -> Result<(), MemoryError> {
    let owing = find(broker)?;
    let broker = broker.clone();
    std::thread::Builder::new()
        .name("memory-cleanup".into())
        .spawn(move || {
            clean(&broker, &owing);
            loop {
                remove_expired(&broker);
                std::thread::sleep(DAY);
            }
        })
        .map_err(|e| MemoryError::Internal(e.to_string()))?;
    Ok(())
}

/// The tenants whose file owes work, now closed to calls. A file that cannot be read counts: the
/// attempt to clean it says why in the log.
pub(crate) fn find(broker: &MemoryBroker) -> Result<Vec<String>, MemoryError> {
    let dir = broker.store().state_dir();
    let mut owing = tenants(dir)?;
    owing.retain(|tenant| owes_work(&tenant_db_path(dir, tenant)).unwrap_or(true));
    broker.at_work().extend(owing.iter().cloned());
    Ok(owing)
}

pub(crate) fn clean(broker: &MemoryBroker, owing: &[String]) {
    let ids = Mutex::new(ulid::Generator::new());
    for tenant in owing {
        let store = broker.store();
        let done = open_tenant_db(&tenant_db_path(store.state_dir(), tenant))
            .and_then(|mut conn| finish(&mut conn, tenant, store.clock().now(), &ids));
        if let Err(e) = done {
            tracing::error!(tenant, error = %e, "a memory file could not be cleaned; the next call tries again");
        }
        broker.at_work().remove(tenant);
    }
}

pub(crate) fn remove_expired(broker: &MemoryBroker) {
    let store = broker.store();
    let tenants = tenants(store.state_dir()).unwrap_or_default();
    for tenant in &tenants {
        let _one_at_a_time = broker.one_at_a_time();
        if let Err(e) = store.retire_unused_everywhere(tenant) {
            tracing::error!(tenant, error = %e, "expired facts could not be removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Rules;
    use crate::store::removal_tests::files_with;
    use crate::store::tests_support::{gone_why, store, t0};
    use crate::store::{sha256_hex, Scope, MIGRATIONS};
    use rusqlite::{params, Connection};
    use std::path::Path;

    /// One fact as a version before ME1 left it: with its rows even when it is gone.
    struct Old {
        id: &'static str,
        text: &'static str,
        lobe: &'static str,
        run: &'static str,
        gone: Option<&'static str>,
    }

    const fn old(
        id: &'static str,
        text: &'static str,
        lobe: &'static str,
        run: &'static str,
        gone: Option<&'static str>,
    ) -> Old {
        Old {
            id,
            text,
            lobe,
            run,
            gone,
        }
    }

    const FACTS: &[Old] = &[
        old(
            "f_boat",
            "Berth at Otterriver",
            "profile",
            "run1",
            Some("forgotten"),
        ),
        old(
            "f_boat_said",
            "My boat is the Heronlake",
            "episode",
            "run1",
            None,
        ),
        old("f_other", "Lunch at Egretcorner", "profile", "run1", None),
        old(
            "f_desk",
            "Desk at Ibisfloor",
            "profile",
            "run2",
            Some("unused"),
        ),
        old(
            "f_desk_said",
            "My desk is up at Craneroof",
            "episode",
            "run2",
            None,
        ),
        old(
            "f_said",
            "I like Plovership",
            "episode",
            "run3",
            Some("forgotten"),
        ),
        old("f_said_too", "And I like Ternboat", "episode", "run3", None),
    ];

    fn mine() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "a1".into(),
        }
    }

    /// A tenant file with [`FACTS`] and one Space fact that is gone, at schema version 4.
    fn earlier_file(state: &Path, tenant: &str) {
        std::fs::create_dir_all(state.join("tenants")).unwrap();
        let conn = Connection::open(tenant_db_path(state, tenant)).unwrap();
        for sql in &MIGRATIONS[..4] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch("PRAGMA user_version = 4").unwrap();
        // Free space that still holds what stood there: that version did not overwrite it.
        conn.execute_batch(
            "PRAGMA secure_delete = OFF; \
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300) \
             INSERT INTO fact_texts SELECT 'f_free' || i, 'Berth at Otterriver ' || i FROM n; \
             DELETE FROM fact_texts;",
        )
        .unwrap();
        assert!(!files_with(state, "Berth at Otterriver 299").is_empty());
        let at = "2025-12-01T00:00:00.000Z";
        let space = old(
            "f_space",
            "Standup at Wrenroom",
            "profile",
            "run4",
            Some("forgotten"),
        );
        let space_said = old(
            "f_space_said",
            "Our standup is in Robinhall",
            "episode",
            "run4",
            None,
        );
        for f in FACTS.iter().chain([&space, &space_said]) {
            let shared = f.id == "f_space";
            let (scope, key, user) = match shared {
                true => ("space", "space:sp1".to_string(), None),
                false => ("personal", mine().key(), Some("u1")),
            };
            let detail = serde_json::json!({"scope": scope, "user_id": user, "agent_urn": "a1",
                "space_id": null, "category": "preference", "lobe": f.lobe, "source": "said",
                "run_id": f.run, "thread_id": "th1"});
            conn.execute(
                "INSERT INTO events (id, tenant, scope_key, kind, fact_id, text_sha256, detail, \
                 valid_from, recorded) VALUES ('a-' || ?1, ?2, ?3, 'added', ?1, ?4, ?5, ?6, ?6)",
                params![
                    f.id,
                    tenant,
                    key,
                    sha256_hex(f.text),
                    detail.to_string(),
                    at
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO facts (id, tenant, scope_key, scope, user_id, agent_urn, text, \
                 category, lobe, source, run_id, thread_id, valid_from, recorded, retired_at, \
                 retired_why) VALUES (?1, ?2, ?3, ?4, ?5, 'a1', ?6, 'preference', ?7, 'said', ?8, \
                 'th1', ?9, ?9, iif(?10 IS NULL, NULL, ?9), ?10)",
                params![f.id, tenant, key, scope, user, f.text, f.lobe, f.run, at, f.gone],
            )
            .unwrap();
            conn.execute("INSERT INTO fact_texts VALUES (?1, ?2)", [f.id, f.text])
                .unwrap();
            conn.execute(
                "INSERT INTO facts_fts (text, fact_id) VALUES (?1, ?2)",
                [f.text, f.id],
            )
            .unwrap();
            if let Some(why) = f.gone {
                conn.execute(
                    "INSERT INTO events (id, tenant, scope_key, kind, fact_id, why, valid_from, \
                     recorded) VALUES ('r-' || ?1, ?2, ?3, 'retired', ?1, ?4, ?5, ?5)",
                    params![f.id, tenant, key, why, at],
                )
                .unwrap();
                conn.execute("DELETE FROM facts_fts WHERE fact_id = ?1", [f.id])
                    .unwrap();
            }
        }
    }

    fn broker(state: &Path) -> MemoryBroker {
        let (s, clock) = store(state);
        clock.set(t0());
        MemoryBroker::new(s, Rules::default())
    }

    fn assert_clean(state: &Path) {
        for word in [
            "Otterriver",
            "Heronlake",
            "Ibisfloor",
            "Plovership",
            "Wrenroom",
        ] {
            assert!(files_with(state, word).is_empty(), "{word}");
            assert!(files_with(state, &word.to_lowercase()).is_empty(), "{word}");
        }
        for text in ["Berth at Otterriver", "My boat is the Heronlake"] {
            assert!(files_with(state, &sha256_hex(text)).is_empty(), "{text}");
        }
    }

    #[test]
    fn an_earlier_file_is_cleaned_once() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "acme");
        let b = broker(d.path());
        let owing = find(&b).unwrap();
        assert_eq!(owing, ["acme"]);
        // Until it is done the tenant's calls are turned away.
        let req = vam_spec::v1::InvokeRequest {
            tool_name: "recall".into(),
            caller_context: Some(vam_spec::v1::CallerContext {
                tenant_id: "acme".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let err = b.run(&req).unwrap_err();
        assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
        let ((), log) = crate::testkit::capture_logs(|| clean(&b, &owing));
        assert!(!b
            .run(&req)
            .unwrap_err()
            .message
            .starts_with("memory_unavailable:"));
        assert_clean(d.path());
        assert!(!log.contains("f_boat") && !log.contains("Heron"), "{log}");
        // The message of the forgotten fact went along, and one that arrives late is refused.
        let s = b.store();
        let why = gone_why(s, "acme", "f_boat_said");
        assert_eq!(why.as_deref(), Some("forgotten"));
        let asker = |run| crate::store::Asker { user: "u1", run };
        assert!(s.keeps_no_message("acme", asker("run1")).unwrap());
        for run in ["run2", "run3", "run4"] {
            assert!(!s.keeps_no_message("acme", asker(run)).unwrap(), "{run}");
        }
        // Once: the next start finds nothing to do.
        assert!(find(&b).unwrap().is_empty());
    }

    fn invoke(b: &MemoryBroker, tool: &str, args: serde_json::Value, run: &str) -> String {
        let fields = args.as_object().unwrap().iter().map(|(k, v)| {
            let text = v.as_str().unwrap().to_string();
            let kind = Some(prost_types::value::Kind::StringValue(text));
            (k.clone(), prost_types::Value { kind })
        });
        let req = vam_spec::v1::InvokeRequest {
            tool_name: tool.into(),
            run_id: run.into(),
            args: Some(prost_types::Struct {
                fields: fields.collect(),
            }),
            caller_context: Some(vam_spec::v1::CallerContext {
                tenant_id: "acme".into(),
                user_id: "u1".into(),
                agent_urn: "a1".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        match b.run(&req) {
            Ok(v) => v.to_string(),
            Err(e) => e.message,
        }
    }

    #[test]
    fn a_forget_that_comes_too_early_still_marks_its_run() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "acme");
        let b = broker(d.path());
        let owing = find(&b).unwrap();
        let answer = invoke(
            &b,
            "remember",
            serde_json::json!({"forget": "f_other"}),
            "run8",
        );
        assert!(answer.starts_with("memory_unavailable:"), "{answer}");
        clean(&b, &owing);
        for (run, start) in [
            ("run8", "memory_refused:"),
            ("run9", r#"{"result":"Ingested"#),
        ] {
            let message = serde_json::json!({"text": "hello", "said_at": "2025-12-31T23:00:00Z"});
            let answer = invoke(&b, "ingest", message, run);
            assert!(answer.starts_with(start), "{run}: {answer}");
        }
    }

    #[test]
    fn the_start_cleans_and_removes_expired_facts_on_its_own() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "acme");
        let (s, clock) = store(d.path());
        clock.set(t0() + chrono::Duration::days(400));
        let b = MemoryBroker::new(s, Rules::default());
        start(&b).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !files_with(d.path(), "Egretcorner").is_empty() {
            assert!(std::time::Instant::now() < until, "nothing was removed");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_clean(d.path());
        let why = gone_why(b.store(), "acme", "f_other");
        assert_eq!(why.as_deref(), Some("unused"));
    }

    #[test]
    fn live_facts_are_unchanged() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "acme");
        let b = broker(d.path());
        clean(&b, &find(&b).unwrap());
        let s = b.store();
        // Only a forgotten personal fact takes messages along: not an expired one, not a message,
        // not a Space fact, whose writer the file does not name.
        for id in ["f_other", "f_desk_said", "f_said_too", "f_space_said"] {
            let was = FACTS.iter().find(|f| f.id == id).map(|f| f.text);
            let f = s.get("acme", id).unwrap().unwrap();
            assert_eq!(f.text, was.unwrap_or("Our standup is in Robinhall"));
            assert_eq!(f.recorded, "2025-12-01T00:00:00.000Z");
            assert_eq!(f.category, "preference");
        }
        assert_eq!(
            s.search("acme", &mine(), "Egretcorner", 5).unwrap().len(),
            1
        );
        let events = s.events("acme").unwrap();
        let other = events.iter().find(|e| e.fact_id == "f_other").unwrap();
        assert!(other.text_sha256.is_some());
    }

    #[test]
    fn a_crash_midway_is_finished_at_the_next_start() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "acme");
        {
            // The first step was committed, then the process ended.
            let b = broker(d.path());
            let fail = &b.store().fail_rewrite;
            fail.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(!b.store().finish_removals("acme").unwrap());
        }
        let b = broker(d.path());
        let owing = find(&b).unwrap();
        assert_eq!(owing, ["acme"]);
        clean(&b, &owing);
        assert_clean(d.path());
    }

    #[test]
    fn one_broken_file_does_not_stop_the_others() {
        let d = tempfile::tempdir().unwrap();
        earlier_file(d.path(), "beta");
        std::fs::write(d.path().join("tenants/acme.db"), "not a database at all").unwrap();
        let b = broker(d.path());
        let owing = find(&b).unwrap();
        assert_eq!(owing, ["acme", "beta"]);
        clean(&b, &owing);
        assert!(b.at_work().is_empty());
        assert_clean(d.path());
        assert!(b.store().finish_removals("acme").is_err());
        assert!(b.store().finish_removals("beta").unwrap());
        // The pass over expired facts goes on past it too.
        remove_expired(&b);
    }
}
