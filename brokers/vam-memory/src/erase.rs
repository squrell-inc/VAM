//! `erase`: remove the facts of a Space that is no more (ME-R115). The host alone calls it (the
//! manifest's `vam.host_only` label hides it from the model). The Space comes from the stamp, never
//! from the arguments.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::error::{MemoryError, ToolError};
use crate::gate::Caller;
use crate::store::{tenants, valid_tenant, Scope, Store};

/// Remove every fact of the stamped Space saved up to `before` (Unix milliseconds) and answer
/// `Erased <n>`. It answers only when their words are off the disk; asked again, `Erased 0`.
/// Messages people sent in the Space are in their own memory and stay.
pub fn erase(store: &Store, caller: &Caller, args: &Value) -> Result<String, ToolError> {
    let before = before_arg(args)?;
    if !valid_tenant(&caller.tenant) {
        return Err(MemoryError::BadTenant.into());
    }
    if caller.space.is_empty() {
        return Err(ToolError::scope_refused("the caller has no Space"));
    }
    // A node that never saved anything has no file, and this makes none.
    if !tenants(store.state_dir())?.contains(&caller.tenant) {
        return Ok("Erased 0".into());
    }
    if !store.finish_removals(&caller.tenant)? {
        return Err(MemoryError::Unfinished.into());
    }
    let scope = Scope::Space {
        space_id: caller.space.clone(),
    };
    let erased = store.erase(&caller.tenant, &scope, before)?;
    Ok(format!("Erased {erased}"))
}

fn before_arg(args: &Value) -> Result<DateTime<Utc>, ToolError> {
    args.get("before")
        .and_then(Value::as_f64)
        .filter(|ms| ms.fract() == 0.0 && *ms >= 0.0)
        .and_then(|ms| DateTime::from_timestamp_millis(ms as i64))
        .ok_or_else(|| ToolError::bad_request("`before` must be a time in milliseconds"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::clock::Clock;
    use crate::ingest::{ingest, IngestCall};
    use crate::remember::remember;
    use crate::rules::Rules;
    use crate::store::removal_tests::files_with;
    use crate::store::tests_support::{gone_why, store};
    use crate::testkit::{call, capture_logs, person};

    fn save(s: &Store, who: &Caller, text: &str, scope: &str) -> String {
        let args =
            json!({"text": text, "category": "preference", "scope": scope, "keep_both": true});
        let answer = remember(s, &Rules::default(), &call(who, &args, "run1", "")).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    fn live(s: &Store, id: &str) -> bool {
        s.get("acme", id).unwrap().is_some()
    }

    /// The call as vamd sends it: a Space, and values that name no person and no agent.
    fn host(space: &str) -> Caller {
        person("host", "host", space)
    }

    #[test]
    fn only_the_stamped_space_is_erased() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let (ana, ben) = (person("u1", "a1", "sp1"), person("u2", "a2", "sp1"));
        let gone = [
            save(&s, &ana, "Berth at Otterriver", "space"),
            save(&s, &ben, "Desk at Ibisfloor", "space"),
        ];
        let pin = json!({ "pin": gone[0] });
        remember(&s, &Rules::default(), &call(&ana, &pin, "run1", "")).unwrap();
        let personal = save(&s, &ana, "Lunch at noon", "personal");
        let elsewhere = save(&s, &person("u1", "a1", "sp2"), "Tea at four", "space");
        let said = json!({"text": "My boat is red", "said_at": "2025-12-31T23:00:00Z"});
        let message = IngestCall {
            caller: &ana,
            args: &said,
            run_id: "run1",
            idempotency_key: "",
        };
        let message = ingest(&s, &Rules::default(), &message)
            .unwrap()
            .replace("Ingested ", "");
        // The arguments name another Space; the stamp decides.
        let args = json!({"before": clock.now().timestamp_millis(), "space_id": "sp2"});
        let (answer, log) = capture_logs(|| erase(&s, &host("sp1"), &args).unwrap());
        assert_eq!(answer, "Erased 2");
        for id in &gone {
            assert!(!live(&s, id));
            assert_eq!(gone_why(&s, "acme", id).as_deref(), Some("erased"));
        }
        for word in ["Otterriver", "otterriver", "Ibisfloor", "ibisfloor"] {
            assert!(files_with(d.path(), word).is_empty(), "{word}");
            assert!(!log.contains(word), "{word} leaked into the log: {log}");
        }
        for id in [&personal, &elsewhere, &message] {
            assert!(live(&s, id));
        }
    }

    #[test]
    fn a_later_fact_stays() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let who = person("u1", "a1", "sp1");
        let old = save(&s, &who, "Berth at Otterriver", "space");
        let before = clock.now().timestamp_millis();
        clock.advance(chrono::Duration::milliseconds(1));
        let new = save(&s, &who, "Desk at Ibisfloor", "space");
        let answer = erase(&s, &host("sp1"), &json!({ "before": before })).unwrap();
        assert_eq!(answer, "Erased 1");
        assert!(!live(&s, &old) && live(&s, &new));
    }

    #[test]
    fn twice_is_the_same_as_once() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        save(
            &s,
            &person("u1", "a1", "sp1"),
            "Berth at Otterriver",
            "space",
        );
        let args = json!({"before": clock.now().timestamp_millis()});
        // Words that are still on the disk are not erased yet.
        let fail = &s.fail_rewrite;
        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..2 {
            let err = erase(&s, &host("sp1"), &args).unwrap_err();
            assert!(err.message.starts_with("memory_unavailable:"), "{err:?}");
        }
        fail.store(false, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..2 {
            assert_eq!(erase(&s, &host("sp1"), &args).unwrap(), "Erased 0");
            assert!(files_with(d.path(), "Otterriver").is_empty());
        }
        let n = s.events("acme").unwrap().len();
        erase(&s, &host("sp1"), &args).unwrap();
        assert_eq!(s.events("acme").unwrap().len(), n);
    }

    #[test]
    fn a_call_without_a_space_or_a_time_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let refused = |who: &Caller, args: Value, code: &str| {
            let err = erase(&s, who, &args).unwrap_err();
            assert!(err.message.starts_with(code), "{args}: {err:?}");
        };
        refused(&host(""), json!({"before": 1}), "memory_scope_refused:");
        for args in [
            json!({}),
            json!({"before": "1"}),
            json!({"before": -1}),
            json!({"before": 1.5}),
            json!({"before": 1e300}),
        ] {
            refused(&host("sp1"), args, "memory_bad_request:");
        }
        // No file is made for a tenant that has none.
        let answer = erase(&s, &host("sp1"), &json!({"before": 1})).unwrap();
        assert_eq!(answer, "Erased 0");
        assert!(tenants(d.path()).unwrap().is_empty());
    }
}
