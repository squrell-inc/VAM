//! The steps for work vamd starts on its own after a person's run: `wait-run` follows a child
//! that `delegate_run` started, or the report run that brings its result back; and the chat
//! placeholders `{{name:<piece>}}` and `{{urn:<piece>}}`, so a mock tool call can name a target.
//!
//! This module is a child of `engine`, so it reads the engine's private state. The step and its
//! contract are in `e2e/README.md` ("Delegation").

use super::{conn, parse_duration, Engine, Fail, RunRec};
use crate::scenario::Class;
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};

/// `wait-run: { agent, within, label }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitRun {
    /// Alias of the agent piece whose run to follow: the target of a delegation (its child run)
    /// or the asking agent (its report run).
    pub agent: String,
    /// How long to wait for the run to appear (default `30s`).
    pub within: Option<String>,
    /// The `e2e-step` label the run's message carries, so the mock rules for it match a step.
    /// A report run has no label of its own: leave it out and match `contains: "<vam:report"`.
    pub label: Option<String>,
    /// Alias of the `org` piece whose runs to list, when the run to follow belongs to someone
    /// other than the identity of the latest run (a report run that lands on the asker's thread
    /// after the colleague's run). The run found is then that identity's.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// The identity alias a followed run belongs to: the named one, else the one of the run before.
pub fn listing_identity(base: Option<&str>, named: Option<&str>) -> Option<String> {
    named.or(base).map(str::to_string)
}

fn product(expected: impl Into<String>, observed: impl Into<String>) -> Fail {
    Fail::new(Class::Product, expected, observed)
}

/// Replaces `{{urn:<piece>}}` and `{{name:<piece>}}` for each of the given pieces, whose
/// `(alias, urn, name)` are listed. Other text, and a placeholder of an unknown piece, is kept.
pub fn expand_words(text: &str, pieces: &[(&str, &str, &str)]) -> String {
    let mut out = text.to_string();
    for (alias, urn, name) in pieces {
        if !urn.is_empty() {
            out = out.replace(&format!("{{{{urn:{alias}}}}}"), urn);
        }
        if !name.is_empty() {
            out = out.replace(&format!("{{{{name:{alias}}}}}"), name);
        }
    }
    out
}

/// Replaces `{{run:<index>}}` in the strings of an expected value with the run id at that index
/// of `ids` (the runs in the order the scenario saw them). An index with no run is kept.
pub fn expand_run_ids(v: &mut serde_yaml::Value, ids: &[String]) {
    match v {
        serde_yaml::Value::String(s) if s.contains("{{run:") => {
            for (i, id) in ids.iter().enumerate() {
                *s = s.replace(&format!("{{{{run:{i}}}}}"), id);
            }
        }
        serde_yaml::Value::Mapping(m) => m.values_mut().for_each(|x| expand_run_ids(x, ids)),
        serde_yaml::Value::Sequence(q) => q.iter_mut().for_each(|x| expand_run_ids(x, ids)),
        _ => {}
    }
}

/// Replaces `{{urn:<piece>}}` and `{{name:<piece>}}` in the strings of an expected value.
pub fn expand_piece_words_in(v: &mut serde_yaml::Value, words: &[(String, String, String)]) {
    match v {
        serde_yaml::Value::String(s) if s.contains("{{urn:") || s.contains("{{name:") => {
            let borrowed: Vec<(&str, &str, &str)> = words
                .iter()
                .map(|(a, u, n)| (a.as_str(), u.as_str(), n.as_str()))
                .collect();
            *s = expand_words(s, &borrowed);
        }
        serde_yaml::Value::Mapping(m) => {
            m.values_mut().for_each(|x| expand_piece_words_in(x, words))
        }
        serde_yaml::Value::Sequence(q) => {
            q.iter_mut().for_each(|x| expand_piece_words_in(x, words))
        }
        _ => {}
    }
}

impl Engine {
    /// `(alias, urn, name)` of every piece of the scenario.
    pub(super) fn piece_words(&self) -> Vec<(String, String, String)> {
        self.ctx
            .pieces
            .iter()
            .map(|(a, r)| (a.clone(), r.urn.clone(), r.name.clone()))
            .collect()
    }

    /// `{{name:<piece>}}` and `{{urn:<piece>}}` of a given piece in a chat text, as `cli` does.
    pub(super) fn expand_piece_words(&self, text: &str) -> String {
        if !text.contains("{{urn:") && !text.contains("{{name:") {
            return text.to_string();
        }
        let words = self.piece_words();
        let pieces: Vec<(&str, &str, &str)> = words
            .iter()
            .map(|(a, u, n)| (a.as_str(), u.as_str(), n.as_str()))
            .collect();
        expand_words(text, &pieces)
    }

    pub(super) fn wait_run(&mut self, w: &WaitRun) -> Result<(), Fail> {
        let within = match w.within.as_deref() {
            None => Duration::from_secs(30),
            Some(t) => parse_duration(t).ok_or_else(|| {
                Fail::new(
                    Class::Scenario,
                    "a duration such as `30s`",
                    format!("`{t}`"),
                )
            })?,
        };
        let urn = self
            .ctx
            .pieces
            .get(&w.agent)
            .map(|p| p.urn.clone())
            .filter(|u| !u.is_empty())
            .ok_or_else(|| {
                Fail::new(
                    Class::Scenario,
                    format!(
                        "`wait-run.agent: {}` names an agent piece in `given`",
                        w.agent
                    ),
                    "none",
                )
            })?;
        let base = self.ctx.runs[self.last_run()?].clone();
        let key = match w.as_.as_deref() {
            Some(a) => self.key_of(Some(a))?,
            None => self.run_key(self.last_run()?),
        };
        let identity = listing_identity(base.identity.as_deref(), w.as_.as_deref());
        let start = Instant::now();
        loop {
            let r = self
                .api
                .get_as(key.as_deref(), "/v1/runs?pageSize=1000")
                .map_err(conn)?;
            if !r.ok() {
                return Err(product(
                    "the runs are listed",
                    format!("GET /v1/runs -> {} {}", r.status, r.body),
                ));
            }
            let seen: Vec<String> = self.ctx.runs.iter().map(|x| x.run_id.clone()).collect();
            let listed = r.json();
            let fresh = listed["statuses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["agentUrn"].as_str() == Some(urn.as_str()))
                .find(|s| {
                    s["runId"]["urn"]
                        .as_str()
                        .is_some_and(|id| !seen.iter().any(|x| x == id))
                });
            if let Some(s) = fresh {
                let mut rec = run_rec(s, &base);
                rec.agent = w.agent.clone();
                rec.identity = identity;
                self.ctx.runs.push(rec);
                return Ok(());
            }
            if start.elapsed() >= within {
                return Err(product(
                    format!(
                        "a run of `{}` that vamd started on its own within {}s",
                        w.agent,
                        within.as_secs()
                    ),
                    "none started",
                ));
            }
            std::thread::sleep(self.cfg.poll);
        }
    }
}

impl Engine {
    /// Cancels the runs of this scenario's agent pieces that the scenario never saw (a child that
    /// `delegate_run` started and no `wait-run` followed) and ends their sessions, as each
    /// identity that ran something. Piece URNs carry the run tag, so only this scenario's runs
    /// match.
    pub(super) fn cleanup_unseen_runs(&mut self) {
        let urns: Vec<String> = self
            .ctx
            .pieces
            .values()
            .map(|p| p.urn.clone())
            .filter(|u| !u.is_empty())
            .collect();
        if urns.is_empty() || self.ctx.runs.is_empty() {
            return;
        }
        let seen: Vec<String> = self.ctx.runs.iter().map(|r| r.run_id.clone()).collect();
        let mut keys: Vec<Option<String>> = Vec::new();
        for i in 0..self.ctx.runs.len() {
            let key = self.run_key(i);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        for key in keys {
            let Ok(r) = self.api.get_as(key.as_deref(), "/v1/runs?pageSize=1000") else {
                continue;
            };
            if !r.ok() {
                continue;
            }
            let listed = r.json();
            for st in listed["statuses"].as_array().into_iter().flatten() {
                let Some(id) = st["runId"]["urn"].as_str() else {
                    continue;
                };
                let ours = st["agentUrn"]
                    .as_str()
                    .is_some_and(|a| urns.iter().any(|u| u == a));
                if !ours || seen.iter().any(|x| x == id) {
                    continue;
                }
                let _ = self.api.post_as(
                    key.as_deref(),
                    &format!("/v1/runs/{}/cancel", super::seg(id)),
                    &serde_json::json!({}),
                );
                if let Some(session) = st["sessionId"].as_str().filter(|s| !s.is_empty()) {
                    let _ = self.api.post_as(
                        key.as_deref(),
                        &format!("/v1/sessions/{}/terminate", super::seg(session)),
                        &serde_json::json!({}),
                    );
                }
            }
        }
    }
}

/// The run record of a listed run, read as the identity of `base` (the run before it).
fn run_rec(s: &Value, base: &RunRec) -> RunRec {
    let text = |k: &str| s[k].as_str().unwrap_or_default().to_string();
    RunRec {
        identity: base.identity.clone(),
        run_id: s["runId"]["urn"].as_str().unwrap_or_default().to_string(),
        session_id: text("sessionId"),
        workspace_id: text("workspaceId"),
        thread_ref: text("threadRef"),
        space_id: text("spaceId"),
        thread_id: text("threadId"),
        agent_urn: text("agentUrn"),
        state: String::new(),
        steps: Vec::new(),
        error: String::new(),
        events: Vec::new(),
        // The event sequence is vamd-wide: a followed run's events start below the cursor of
        // the run it was found from, so the new record reads its events from the start.
        cursor: 0,
        terminal_at: None,
        ..base.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_urn_and_name_of_a_given_piece_only() {
        let pieces = [(
            "kid",
            "urn:vam:agent:local.vam.dev/e2e/kid-s-t1",
            "kid-s-t1",
        )];
        assert_eq!(
            expand_words(
                "ask {{name:kid}} or {{urn:kid}} not {{name:other}}",
                &pieces
            ),
            "ask kid-s-t1 or urn:vam:agent:local.vam.dev/e2e/kid-s-t1 not {{name:other}}"
        );
    }

    #[test]
    fn a_run_index_in_an_expected_value_is_the_run_id() {
        let ids = vec!["run_a".to_string(), "run_b".to_string()];
        let mut v: serde_yaml::Value =
            serde_yaml::from_str("{ contains: 'id {{run:1}} and {{run:0}} not {{run:5}}' }")
                .unwrap();
        expand_run_ids(&mut v, &ids);
        assert_eq!(v["contains"], "id run_b and run_a not {{run:5}}");
    }

    #[test]
    fn wait_run_lists_as_the_named_identity() {
        assert_eq!(
            listing_identity(Some("ada"), Some("asker")).as_deref(),
            Some("asker")
        );
        assert_eq!(listing_identity(Some("ada"), None).as_deref(), Some("ada"));
        assert_eq!(listing_identity(None, None), None);
        let w: WaitRun = serde_yaml::from_str("{ agent: asks, as: asker, within: 20s }").unwrap();
        assert_eq!(w.as_.as_deref(), Some("asker"));
    }

    #[test]
    fn a_listed_run_is_read_as_the_identity_of_the_run_before_it() {
        let base = RunRec {
            identity: Some("member".into()),
            agent: "boss".into(),
            ..Default::default()
        };
        let s: Value = serde_json::json!({
            "runId": { "urn": "run_1" }, "agentUrn": "urn:x", "spaceId": "sp_1", "threadId": "th_1"
        });
        let r = run_rec(&s, &base);
        assert_eq!(r.identity.as_deref(), Some("member"));
        assert_eq!((r.run_id.as_str(), r.thread_id.as_str()), ("run_1", "th_1"));
        assert!(r.state.is_empty() && r.events.is_empty());
    }
}
