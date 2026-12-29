//! `vam-memory-broker rebuild` (MB-R5, ME-R111): drop and replay each tenant's derived tables from
//! the log. What is gone stays gone: removals an earlier run left are finished first.

use std::path::Path;

use chrono::{DateTime, Utc};

use crate::error::MemoryError;
use crate::state::StateLock;
use crate::store::{finish, open_tenant_db, replay, rewrite_all, tenant_db_path, tenants};

/// Rebuild every tenant database under `state_dir`. Refused (`MemoryError::Locked`) while the
/// broker holds the state lock. `last_used` becomes the later of `now` and the fact's newest event
/// time, so no fact retires because of a rebuild. Returns the tenant files rebuilt.
pub fn rebuild(state_dir: &Path, now: DateTime<Utc>) -> Result<usize, MemoryError> {
    let _lock = StateLock::open(state_dir)?;
    let ids = std::sync::Mutex::new(ulid::Generator::new());
    let tenants = tenants(state_dir)?;
    for tenant in &tenants {
        let path = tenant_db_path(state_dir, tenant);
        let mut conn = open_tenant_db(&path)?;
        finish(&mut conn, tenant, now, &ids)?;
        replay(&mut conn, now)?;
        // Rows the replay dropped had words too.
        rewrite_all(&mut conn)?;
        tracing::info!(file = %path.display(), "tenant tables rebuilt");
    }
    Ok(tenants.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clock;
    use crate::store::tests_support::*;
    use crate::store::{PinOutcome, Scope};
    use chrono::Duration;

    type Rows = (Vec<Vec<String>>, Vec<(String, String)>);

    // Every `facts` column except last_used, and the FTS contents.
    fn snapshot(s: &crate::store::Store) -> Rows {
        s.with_conn("acme", |c| {
            let mut st = c.prepare(
                "SELECT id, tenant, scope_key, scope, IFNULL(user_id,''), IFNULL(agent_urn,''), \
                 IFNULL(space_id,''), text, category, lobe, pinned, source, IFNULL(run_id,''), \
                 IFNULL(thread_id,''), valid_from, recorded, IFNULL(strength,''), \
                 IFNULL(retired_at,''), IFNULL(retired_why,'') FROM facts ORDER BY id",
            )?;
            let n = st.column_count();
            let facts = st
                .query_map([], |r| {
                    (0..n)
                        .map(|i| {
                            r.get::<_, rusqlite::types::Value>(i).map(|v| match v {
                                rusqlite::types::Value::Text(t) => t,
                                rusqlite::types::Value::Integer(i) => i.to_string(),
                                other => format!("{other:?}"),
                            })
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })?
                .collect::<Result<_, _>>()?;
            let mut st = c.prepare("SELECT fact_id, text FROM facts_fts ORDER BY fact_id")?;
            let fts = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            Ok((facts, fts))
        })
        .unwrap()
    }

    #[test]
    fn replay_equals_the_live_tables() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let a = s.save_fact("acme", &new_fact("alpha tea", true)).unwrap();
        clock.advance(Duration::hours(1));
        let b = s
            .save_fact("acme", &new_fact("beta coffee", false))
            .unwrap();
        s.save_fact(
            "acme",
            &crate::store::NewFact {
                scope: Scope::Space {
                    space_id: "sp1".into(),
                },
                ..new_fact("space gamma", false)
            },
        )
        .unwrap();
        clock.advance(Duration::hours(1));
        assert_eq!(
            s.set_pinned("acme", &a.id, false).unwrap(),
            PinOutcome::Changed
        );
        assert_eq!(
            s.set_pinned("acme", &b.id, true).unwrap(),
            PinOutcome::Changed
        );
        s.retire("acme", &a.id).unwrap();
        let before = snapshot(&s);
        let search_before = s.search("acme", &personal(), "beta alpha", 5).unwrap();
        drop(s);
        assert_eq!(rebuild(d.path(), clock.now()).unwrap(), 1);
        let (s, _) = store(d.path());
        assert_eq!(snapshot(&s), before);
        let strip = |v: Vec<crate::store::Fact>| {
            v.into_iter()
                .map(|mut f| {
                    f.last_used = None;
                    f
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            strip(s.search("acme", &personal(), "beta alpha", 5).unwrap()),
            strip(search_before)
        );
    }

    fn episode(s: &crate::store::Store, text: &str, said_at: &str) -> String {
        s.insert_episode(
            "acme",
            &personal(),
            text,
            said_at.parse().unwrap(),
            Some("run1"),
            Some("th1"),
            Some("ingest:run1"),
        )
        .unwrap()
    }

    #[test]
    fn replay_restores_episodes() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let a = episode(&s, "My sister Mia paints", "2025-06-01T08:00:00Z");
        clock.advance(Duration::hours(1));
        let b = episode(&s, "I moved to Lisbon", "2025-12-30T08:00:00+02:00");
        s.save_fact("acme", &new_fact("likes tea", false)).unwrap();
        s.retire("acme", &b).unwrap();
        let before = snapshot(&s);
        drop(s);
        assert_eq!(rebuild(d.path(), clock.now()).unwrap(), 1);
        let (s, _) = store(d.path());
        assert_eq!(snapshot(&s), before);
        let f = s.get("acme", &a).unwrap().unwrap();
        assert_eq!(
            (f.category.as_str(), f.lobe.as_str(), f.source.as_str()),
            ("episode", "episode", "said")
        );
        assert_eq!(f.valid_from, "2025-06-01T08:00:00.000Z");
        assert_eq!(f.run_id.as_deref(), Some("run1"));
        assert_eq!(s.count_live_episodes("acme", &personal()).unwrap(), 1);
        assert_eq!(s.search("acme", &personal(), "Mia", 5).unwrap()[0].id, a);
        assert!(s
            .search("acme", &personal(), "Lisbon", 5)
            .unwrap()
            .is_empty());
        // The idempotency row is not derived: a retry still answers.
        assert_eq!(
            s.idempotent_result("acme", &personal().key(), "ingest:run1")
                .unwrap()
                .unwrap(),
            format!("Ingested {a}")
        );
    }

    #[cfg(feature = "bench")]
    #[test]
    fn replay_restores_imported_episodes() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let id = s
            .import_turn(
                "acme",
                "u1",
                "vam:agent:a1",
                "Caroline: I adopted a dog",
                "2023-05-08T13:56:00.000Z",
            )
            .unwrap();
        let before = snapshot(&s);
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = store(d.path());
        assert_eq!(snapshot(&s), before);
        let f = s.get("acme", &id).unwrap().unwrap();
        assert_eq!(
            (f.lobe.as_str(), f.category.as_str(), f.source.as_str()),
            ("episode", "episode", "import")
        );
        assert_eq!(f.valid_from, "2023-05-08T13:56:00.000Z");
        assert_eq!(s.search("acme", &personal(), "dog", 5).unwrap().len(), 1);
    }

    #[test]
    fn an_episode_without_its_text_row_is_purged() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let gone = episode(&s, "quokka marmalade", "2025-12-30T08:00:00Z");
        let kept = s
            .insert_episode(
                "acme",
                &personal(),
                "wombat jam",
                "2025-12-30T09:00:00Z".parse().unwrap(),
                None,
                None,
                None,
            )
            .unwrap();
        s.with_conn("acme", |c| {
            c.execute("DELETE FROM fact_texts WHERE fact_id = ?1", [&gone])?;
            Ok(())
        })
        .unwrap();
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = store(d.path());
        assert!(s.get("acme", &gone).unwrap().is_none());
        assert!(s
            .search("acme", &personal(), "quokka", 5)
            .unwrap()
            .is_empty());
        assert_eq!(s.get("acme", &kept).unwrap().unwrap().text, "wombat jam");
        // The event stays: the log is append-only, only the words are gone.
        assert_eq!(s.events("acme").unwrap().len(), 2);
    }

    #[test]
    fn refused_while_the_broker_runs() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        s.save_fact("acme", &new_fact("a fact", false)).unwrap();
        let held = StateLock::open(d.path()).unwrap();
        let err = rebuild(d.path(), t0()).unwrap_err();
        assert!(matches!(err, MemoryError::Locked { .. }), "{err}");
        drop(held);
        assert_eq!(rebuild(d.path(), t0()).unwrap(), 1);
    }

    #[test]
    fn rebuild_does_not_retire_a_recently_used_fact() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let f = s
            .save_fact("acme", &new_fact("old but kept", false))
            .unwrap();
        clock.advance(Duration::days(100));
        drop(s);
        // Without the rebuild this fact (never used, 100 days old) would retire on touch.
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = {
            let s = crate::store::Store::open(d.path(), std::sync::Arc::new(clock.clone()), 90)
                .unwrap();
            (s, ())
        };
        assert!(s.retire_unused("acme", &personal()).unwrap().is_empty());
        let got = s.get("acme", &f.id).unwrap().unwrap();
        assert!(got.retired_at.is_none());
        assert_eq!(got.last_used.as_deref(), Some("2026-04-11T00:00:00.000Z"));
    }

    #[test]
    fn rebuild_keeps_m4_facts_said() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        // A fact saved now, and one logged by an M4 to M6 broker: its `added` detail has no `source`.
        let new = s.save_fact("acme", &new_fact("saved now", false)).unwrap();
        s.with_conn("acme", |c| {
            c.execute(
                "INSERT INTO events (id, tenant, scope_key, kind, fact_id, text_sha256, detail, \
                 valid_from, recorded) VALUES ('e_old','acme',?1,'added','f_old','x', ?2, \
                 '2025-01-01T00:00:00.000Z','2025-01-01T00:00:00.000Z')",
                rusqlite::params![
                    personal().key(),
                    r#"{"scope":"personal","user_id":"u1","agent_urn":"vam:agent:a1","space_id":null,"category":"preference","lobe":"personal","run_id":null,"thread_id":null}"#
                ],
            )?;
            c.execute(
                "INSERT INTO fact_texts (fact_id, text) VALUES ('f_old', 'logged before M7')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = store(d.path());
        let sources = |id: &str| s.get("acme", id).unwrap().unwrap().source;
        assert_eq!(sources(&new.id), "said");
        assert_eq!(sources("f_old"), "said");
        let events = s.events("acme").unwrap();
        let detail: serde_json::Value =
            serde_json::from_str(events[0].detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["source"], "said");
    }

    #[test]
    fn rebuild_keeps_matching_vectors_and_never_embeds() {
        use crate::store::{VectorIndex, VectorRow};
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let live = s.save_fact("acme", &new_fact("alpha tea", false)).unwrap();
        let changed = s
            .save_fact("acme", &new_fact("beta coffee", false))
            .unwrap();
        let purged = s.save_fact("acme", &new_fact("gamma milk", false)).unwrap();
        let gone = s
            .save_fact("acme", &new_fact("delta juice", false))
            .unwrap();
        let row = |f: &crate::store::Fact, sha: &str| VectorRow {
            fact_id: f.id.clone(),
            scope_key: f.scope_key.clone(),
            record_id: "m1".into(),
            dims: 2,
            text_sha256: sha.into(),
            at: "2026-01-01T00:00:00.000Z".into(),
            vector: vec![0.6, 0.8],
        };
        let sha = |t: &str| crate::store::sha256_hex(t);
        s.upsert(
            "acme",
            &[
                row(&live, &sha("alpha tea")),
                row(&changed, "not-the-hash-of-its-text"),
                row(&purged, &sha("gamma milk")),
                row(&gone, &sha("delta juice")),
            ],
        )
        .unwrap();
        // One fact is forgotten (its vectors went with it); one is purged (its text row is gone).
        s.retire("acme", &gone.id).unwrap();
        s.with_conn("acme", |c| {
            c.execute("DELETE FROM fact_texts WHERE fact_id = ?1", [&purged.id])?;
            Ok(())
        })
        .unwrap();
        drop(s);
        // `rebuild` takes no embedder: nothing can be sent.
        assert_eq!(rebuild(d.path(), clock.now()).unwrap(), 1);
        let (s, _) = store(d.path());
        assert_eq!(
            s.vector_count("acme", &live.id),
            1,
            "a live fact with a matching hash stays"
        );
        assert_eq!(
            s.vector_count("acme", &changed.id),
            0,
            "a changed text drops its vector"
        );
        assert_eq!(
            s.vector_count("acme", &purged.id),
            0,
            "a purged fact drops its vector"
        );
        assert_eq!(s.vector_count("acme", &gone.id), 0);
        // The vector that stayed is still found; the dropped fact is pending again.
        let near = s
            .nearest("acme", &live.scope_key, "m1", 2, &[0.6, 0.8], 10, 0.3)
            .unwrap();
        assert_eq!(near.len(), 1);
        let pending: Vec<String> = s
            .pending("acme", &live.scope_key, "m1", 2, 32)
            .unwrap()
            .into_iter()
            .map(|p| p.fact_id)
            .collect();
        assert_eq!(pending, vec![changed.id.clone()]);
    }

    #[test]
    fn a_rebuild_brings_nothing_back() {
        use crate::store::removal_tests::files_with;
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let gone = s
            .save_fact("acme", &new_fact("quokka marmalade", true))
            .unwrap();
        let kept = s.save_fact("acme", &new_fact("wombat jam", false)).unwrap();
        // The words are still on the disk when the service stops.
        s.fail_rewrite
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(s.retire("acme", &gone.id).is_err());
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        assert!(files_with(d.path(), "quokka").is_empty());
        let (s, _) = store(d.path());
        assert!(s.get("acme", &gone.id).unwrap().is_none());
        assert!(s.get("acme", &kept.id).unwrap().is_some());
        let found = s.search("acme", &personal(), "quokka wombat", 5).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn a_rebuild_keeps_the_marks() {
        use crate::store::Asker;
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let f = s.save_fact("acme", &new_fact("likes tea", false)).unwrap();
        let asker = |run| Asker { user: "u1", run };
        s.forget("acme", &f.id, asker("run7"), None).unwrap();
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = store(d.path());
        for run in ["run1", "run7"] {
            assert!(s.keeps_no_message("acme", asker(run)).unwrap(), "{run}");
        }
        assert!(!s.keeps_no_message("acme", asker("run2")).unwrap());
    }

    #[test]
    fn about_you_facts_replay_the_same() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let shared = |text: &str, pin: bool| crate::store::NewFact {
            scope: Scope::AboutYou {
                user_id: "u1".into(),
                agent_urn: "vam:agent:a1".into(),
            },
            ..new_fact(text, pin)
        };
        s.save_fact("acme", &shared("alpha tea", true)).unwrap();
        let gone = s.save_fact("acme", &shared("beta coffee", false)).unwrap();
        s.save_fact("acme", &new_fact("own gamma", false)).unwrap();
        s.retire("acme", &gone.id).unwrap();
        let before = snapshot(&s);
        drop(s);
        rebuild(d.path(), clock.now()).unwrap();
        let (s, _) = store(d.path());
        assert_eq!(snapshot(&s), before);
    }
}
