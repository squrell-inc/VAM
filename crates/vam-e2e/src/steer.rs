//! The steps that talk to a running task: `send` (steer or queue a message), `stop` (end the
//! task through the run's stop route) and `answer` (answer the pending question). Also the steps
//! that send requests at the same moment: `decide-together` and `together`.
//!
//! This module is a child of `engine`, so it reads the engine's private state; the shared
//! runner files only register the three steps.

use super::{approval_kinds, conn, decide_body, is_terminal, Engine, Fail, Probe, RunRec};
use crate::api::seg;
use crate::scenario::Class;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// `send: { text, mode: steer|queue, refused, as }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    pub text: String,
    #[serde(default)]
    pub mode: SendMode,
    /// The step passes only when vamd answers 4xx.
    #[serde(default)]
    pub refused: bool,
    /// Alias of the `org` piece whose identity sends; the run's identity when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// People tagged in this message (see `chat.mentions`).
    #[serde(default)]
    pub mentions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendMode {
    /// Taken in by the running task at its next step.
    #[default]
    Steer,
    /// Held for the next task on the thread; it becomes a run prompt.
    Queue,
}

/// `stop: { refused }`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// The step passes only when vamd answers 4xx.
    #[serde(default)]
    pub refused: bool,
    /// Stop the run at this index (from 0, in the order the scenario saw its runs) instead of
    /// the latest one.
    pub of: Option<usize>,
}

/// `answer: { response, refused, as }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub response: serde_yaml::Value,
    /// The step passes only when vamd answers 4xx and the question stays pending.
    #[serde(default)]
    pub refused: bool,
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// `decide-together: { option, answer, as }`: decides the pending gate and answers the pending
/// question of the latest run at the same moment (two requests sent in parallel), so two
/// decisions race to resume one parked run.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideTogether {
    /// The option the pending gate takes.
    pub option: String,
    /// The response that answers the pending question.
    pub answer: serde_yaml::Value,
    /// Alias of the `org` piece whose identity decides; the run's identity when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// `together: { as, requests, oneOf }`: different requests sent at the same moment.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Together {
    /// Alias of the `org` piece whose key sends the requests; the bootstrap key when omitted.
    #[serde(rename = "as")]
    pub as_: Option<String>,
    /// 2 to 8 requests.
    pub requests: Vec<TogetherRequest>,
    /// Fields that exactly one of the answers has, whichever it is.
    #[serde(rename = "oneOf")]
    pub one_of: Option<BTreeMap<String, serde_yaml::Value>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TogetherRequest {
    /// `post` when omitted. A write goes out with a fresh `Idempotency-Key`.
    pub method: Option<String>,
    pub path: String,
    /// The JSON body; without it a POST sends `{}`.
    pub body: Option<serde_yaml::Value>,
    /// The exact status vamd must answer.
    pub status: u16,
    /// Dotted paths into the JSON answer, matched as in other `fields`.
    pub fields: Option<BTreeMap<String, serde_yaml::Value>>,
}

/// How long one request of `together` waits: a write may wait its turn in a queue, as in `flood`.
const TOGETHER_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// One line per answer that is not what its request wants, and one when `one_of` does not hold
/// for exactly one answer. `wants` and `replies` are in the same order.
fn together_problems(
    wants: &[TogetherRequest],
    one_of: Option<&BTreeMap<String, serde_yaml::Value>>,
    replies: &[(u16, String)],
) -> Vec<String> {
    let parsed: Vec<Value> = replies
        .iter()
        .map(|(_, body)| serde_json::from_str(body).unwrap_or(Value::Null))
        .collect();
    let mut bad = Vec::new();
    for (n, ((want, (status, body)), json)) in wants.iter().zip(replies).zip(&parsed).enumerate() {
        let at = format!("request {} ({})", n + 1, want.path);
        if *status != want.status {
            bad.push(format!(
                "{at}: {status} {body} (want status {})",
                want.status
            ));
        } else if let Some(fields) = &want.fields {
            let wrong = super::field_problems(json, fields);
            if !wrong.is_empty() {
                bad.push(format!("{at}: {}", wrong.join("; ")));
            }
        }
    }
    if let Some(one_of) = one_of {
        let have = parsed
            .iter()
            .filter(|json| super::field_problems(json, one_of).is_empty())
            .count();
        if have != 1 {
            let all: Vec<&str> = replies.iter().map(|(_, b)| b.as_str()).collect();
            bad.push(format!(
                "`oneOf`: {have} answers have its fields, want exactly 1: {}",
                all.join(" | ")
            ));
        }
    }
    bad
}

/// How often a parked run's approvals are read, 250 ms apart, before giving up.
const PARKED_READS: u32 = 20;

fn refusal(r: &crate::api::Reply, what: &str) -> Result<(), Fail> {
    if (400..500).contains(&r.status) {
        Ok(())
    } else {
        Err(Fail::new(
            Class::Product,
            format!("{what} is refused (a 4xx answer)"),
            format!("{} {}", r.status, r.body),
        ))
    }
}

/// The answer to a run post that queued the message (another thread on a busy workspace is
/// queued, not refused) names the run the message will start in `inbox.runId`. The runner
/// follows that run instead of retrying.
pub(super) fn queued_run_id(reply: &Value) -> Option<String> {
    if reply["inbox"]["mode"].as_str()? != "QUEUE" {
        return None;
    }
    reply["inbox"]["runId"]["urn"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(String::from)
}

impl Engine {
    pub(super) fn send(&mut self, m: &Send, scenario_id: &str) -> Result<(), Fail> {
        let i = self.last_run()?;
        let (alias, identity, thread, space_id, thread_id, app_run) = {
            let r = &self.ctx.runs[i];
            (
                r.agent.clone(),
                r.identity.clone(),
                r.thread_ref.clone(),
                r.space_id.clone(),
                r.thread_id.clone(),
                r.app_run,
            )
        };
        // An App's run names no agent or workspace: the host resolves them from its Space.
        let urn = if app_run {
            String::new()
        } else {
            self.agent_of(Some(&alias))?.1
        };
        let key = match m.as_.as_deref() {
            Some(a) => self.key_of(Some(a))?,
            // The person is the App's own caller in its Space: its key, not the owner's.
            None if app_run => self.key_of(identity.as_deref())?,
            None => self.run_key(i),
        };
        let slug = if app_run {
            String::new()
        } else {
            self.workspace_slug(&urn, identity.as_deref(), None)
        };
        // A queued message becomes a run prompt, so it carries the mock marker; a steer is
        // plain text for the task that is running.
        let text = self.expand_chat_text(&m.text)?;
        let (prompt, mode) = match m.mode {
            SendMode::Steer => (text, "STEER"),
            SendMode::Queue => (format!("{text} mock-script:{scenario_id}"), "QUEUE"),
        };
        let mut body = self.run_body(&urn, &slug, &thread, &prompt, None, None);
        self.put_mentions(&mut body, &m.mentions)?;
        if app_run {
            if let Some(spec) = body["spec"].as_object_mut() {
                spec.remove("agentRef");
                spec.remove("workspaceRefUri");
            }
        }
        body["spec"]["inboxMode"] = json!(mode);
        // The message goes to the run's Space and thread by id.
        body["spec"]["spaceId"] = json!(space_id);
        body["spec"]["threadId"] = json!(thread_id);
        // One post: the busy retry of a new run would hide the answer this step checks.
        let r = self
            .api
            .post_as(key.as_deref(), "/v1/runs", &body)
            .map_err(conn)?;
        if m.refused {
            return refusal(&r, "the message");
        }
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "the message is accepted",
                format!("POST /v1/runs ({mode}) -> {} {}", r.status, r.body),
            ));
        }
        if m.mode == SendMode::Queue {
            // The message starts its own run later: follow it.
            let v = r.json();
            let run_id = [&v["inbox"]["runId"], &v["status"]["runId"]]
                .iter()
                .find_map(|x| x["urn"].as_str().or(x.as_str()))
                .unwrap_or_default()
                .to_string();
            if run_id.is_empty() || run_id == self.ctx.runs[i].run_id {
                return Err(Fail::new(
                    Class::Product,
                    "the queued message names the run it will start",
                    r.body,
                ));
            }
            let workspace_id = self.ctx.runs[i].workspace_id.clone();
            self.ctx.runs.push(RunRec {
                agent: alias,
                identity,
                run_id,
                workspace_id,
                thread_ref: thread,
                space_id,
                thread_id,
                app_run,
                ..Default::default()
            });
        }
        Ok(())
    }

    pub(super) fn stop(&mut self, s: &Stop) -> Result<(), Fail> {
        let i = match s.of {
            Some(k) if k < self.ctx.runs.len() => k,
            Some(k) => {
                return Err(Fail::new(
                    Class::Scenario,
                    format!("`of: {k}` names a run the scenario has seen"),
                    format!("{} run(s) so far", self.ctx.runs.len()),
                ))
            }
            None => self.last_run()?,
        };
        self.refresh(i)?;
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = self.run_key(i);
        let r = self
            .api
            .post_as(
                key.as_deref(),
                &format!("/v1/runs/{}/stop", seg(&run_id)),
                &json!({}),
            )
            .map_err(conn)?;
        if s.refused {
            return refusal(&r, "the stop");
        }
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "the run stops",
                format!("POST /v1/runs/{{id}}/stop -> {} {}", r.status, r.body),
            ));
        }
        let budget = self.cfg.step_budget;
        self.wait_for(budget, Some(i), |e| {
            Ok(if is_terminal(&e.ctx.runs[i].state) {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| self.wait_fail(e, "the run ends after the stop", Some(i)))
    }

    /// The kinds of the approvals the latest run is parked on; empty when it is not parked. An
    /// error when a parked run lists none: what it waits on is then unknown, not "nothing".
    pub fn last_run_parked_on(&mut self) -> Result<Vec<String>, Fail> {
        let Ok(i) = self.last_run() else {
            return Ok(Vec::new());
        };
        if self.ctx.runs[i].state != "RUN_STATE_PAUSED" {
            return Ok(Vec::new());
        }
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = self.run_key(i);
        for _ in 0..PARKED_READS {
            let kinds = approval_kinds(&self.listed_approvals(&run_id, key.as_deref())?);
            if !kinds.is_empty() {
                return Ok(kinds);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        Err(Fail::new(
            Class::Harness,
            "the parked run lists its approval",
            "the run is parked, but no approval is listed for it",
        ))
    }

    /// Stops the latest run through its stop route and waits for its end.
    pub fn stop_last_run(&mut self) -> Result<(), Fail> {
        self.stop(&Stop::default())
    }

    /// Watches the latest run until it ends or parks (`false`), or until `done(its thread's
    /// messages, its events)` says so while it is still going (`true`). A thread that can't be
    /// read yet is asked for again.
    pub fn watch_last_run(
        &mut self,
        budget: std::time::Duration,
        mut done: impl FnMut(&Value, &[Value]) -> bool,
    ) -> Result<bool, Fail> {
        let i = self.last_run()?;
        let mut hit = false;
        self.wait_for(budget, Some(i), |e| {
            let r = &e.ctx.runs[i];
            if is_terminal(&r.state) || r.state == "RUN_STATE_PAUSED" {
                return Ok(Probe::Met);
            }
            if r.workspace_id.is_empty() || r.thread_id.is_empty() {
                return Ok(Probe::Pending);
            }
            let path = format!(
                "/v1/workspaces/{}/threads/{}/messages?view=all&limit=500",
                seg(&r.workspace_id),
                seg(&r.thread_id)
            );
            let key = e.run_key(i);
            let read = e.api.get_as(key.as_deref(), &path).map_err(conn)?;
            hit = read.ok() && done(&read.json(), &e.ctx.runs[i].events);
            Ok(if hit { Probe::Met } else { Probe::Pending })
        })
        .map_err(|e| self.wait_fail(e, "the run is terminal or parked", Some(i)))?;
        Ok(hit)
    }

    /// Whether the latest run has ended, read now.
    pub fn last_run_ended(&mut self) -> Result<bool, Fail> {
        let i = self.last_run()?;
        self.refresh(i)?;
        Ok(is_terminal(&self.ctx.runs[i].state))
    }

    pub(super) fn answer(&mut self, a: &Answer) -> Result<(), Fail> {
        let i = self.last_run()?;
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = match a.as_.as_deref() {
            Some(x) => self.key_of(Some(x))?,
            None => self.run_key(i),
        };
        let budget = self.cfg.step_budget;
        let mut found: Option<Value> = None;
        self.wait_for(budget, Some(i), |e| {
            let q = e
                .listed_approvals(&run_id, key.as_deref())?
                .into_iter()
                .rfind(|c| {
                    matches!(
                        c["kind"].as_str(),
                        Some("APPROVAL_KIND_QUESTION" | "APPROVAL_KIND_CHANGE_PROPOSAL")
                    )
                });
            Ok(match q {
                Some(c) => {
                    found = Some(c);
                    Probe::Met
                }
                None => Probe::Pending,
            })
        })
        .map_err(|e| self.wait_fail(e, "a pending question for the run", Some(i)))?;
        let req_id = found.expect("probe met")["requestId"]["urn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let response = serde_json::to_value(&a.response).unwrap_or(Value::Null);
        let body = decide_body(&req_id, "HITL_DECISION_SUBMITTED", Some(response), false);
        let r = self
            .api
            .post_as(
                key.as_deref(),
                &format!("/v1/approvals/{}/decide", seg(&req_id)),
                &body,
            )
            .map_err(conn)?;
        if a.refused {
            refusal(&r, "the answer")?;
            let still = self
                .listed_approvals(&run_id, key.as_deref())?
                .iter()
                .any(|c| c["requestId"]["urn"].as_str() == Some(req_id.as_str()));
            return if still {
                Ok(())
            } else {
                Err(Fail::new(
                    Class::Product,
                    "the refused question stays pending",
                    format!("refused with {} but no longer pending", r.status),
                ))
            };
        }
        if !r.ok() {
            return Err(Fail::new(
                Class::Product,
                "the answer is accepted",
                format!("{} {}", r.status, r.body),
            ));
        }
        self.wait_for(budget, Some(i), |e| {
            Ok(if e.ctx.runs[i].state != "RUN_STATE_PAUSED" {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| self.wait_fail(e, "the run resumes after the answer", Some(i)))
    }

    /// `decide-together`: both pending decisions are posted in parallel; each must be accepted and
    /// the run must leave PAUSED.
    pub(super) fn decide_together(&mut self, d: &DecideTogether) -> Result<(), Fail> {
        let i = self.last_run()?;
        let run_id = self.ctx.runs[i].run_id.clone();
        let key = match d.as_.as_deref() {
            Some(x) => self.key_of(Some(x))?,
            None => self.run_key(i),
        };
        let budget = self.cfg.step_budget;
        let mut found: Option<(String, String)> = None;
        self.wait_for(budget, Some(i), |e| {
            let all = e.listed_approvals(&run_id, key.as_deref())?;
            let id_of = |kind: &str| {
                all.iter()
                    .rfind(|c| c["kind"].as_str() == Some(kind))
                    .and_then(|c| c["requestId"]["urn"].as_str().map(String::from))
            };
            Ok(
                match (id_of("APPROVAL_KIND_GATE"), id_of("APPROVAL_KIND_QUESTION")) {
                    (Some(g), Some(q)) => {
                        found = Some((g, q));
                        Probe::Met
                    }
                    _ => Probe::Pending,
                },
            )
        })
        .map_err(|e| {
            self.wait_fail(
                e,
                "a pending gate and a pending question for the run",
                Some(i),
            )
        })?;
        let (gate_id, question_id) = found.expect("probe met");
        let response = serde_json::to_value(&d.answer).unwrap_or(Value::Null);
        let gate_body = decide_body(
            &gate_id,
            "HITL_DECISION_SUBMITTED",
            Some(json!({ "option": d.option })),
            false,
        );
        let question_body = decide_body(
            &question_id,
            "HITL_DECISION_SUBMITTED",
            Some(response),
            false,
        );
        // One client per request: a client is not shared between threads.
        let (base, boot_key, ca) = (
            self.api.base().to_string(),
            self.api.key().to_string(),
            self.api.ca_path().map(std::path::Path::to_path_buf),
        );
        let uniq: String = run_id
            .chars()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let post = |tag: String, path: String, body: Value| {
            let (base, boot_key, ca, key) =
                (base.clone(), boot_key.clone(), ca.clone(), key.clone());
            move || {
                crate::api::Api::with_ca_path(&base, &boot_key, &tag, ca).post_as(
                    key.as_deref(),
                    &path,
                    &body,
                )
            }
        };
        let gate_call = post(
            format!("together-gate-{uniq}"),
            format!("/v1/approvals/{}/decide", seg(&gate_id)),
            gate_body,
        );
        let question_call = post(
            format!("together-question-{uniq}"),
            format!("/v1/approvals/{}/decide", seg(&question_id)),
            question_body,
        );
        let (gate_reply, question_reply) = std::thread::scope(|scope| {
            let gate = scope.spawn(gate_call);
            let question = scope.spawn(question_call);
            (gate.join(), question.join())
        });
        for (what, reply) in [
            ("the gate decision", gate_reply),
            ("the answer", question_reply),
        ] {
            let reply = reply
                .map_err(|_| Fail::new(Class::Env, what, "the request thread panicked"))?
                .map_err(conn)?;
            if !reply.ok() {
                return Err(Fail::new(
                    Class::Product,
                    format!("{what} is accepted"),
                    format!("{} {}", reply.status, reply.body),
                ));
            }
        }
        self.wait_for(budget, Some(i), |e| {
            Ok(if e.ctx.runs[i].state != "RUN_STATE_PAUSED" {
                Probe::Met
            } else {
                Probe::Pending
            })
        })
        .map_err(|e| self.wait_fail(e, "the run resumes after both decisions", Some(i)))
    }

    /// `together`: every request leaves at the same moment, then each answer is judged.
    pub(super) fn together(&mut self, t: &Together) -> Result<(), Fail> {
        let key = self.key_of(t.as_.as_deref())?;
        let bearer = key.unwrap_or_else(|| self.api.key().to_string());
        let mut wants = Vec::new();
        let mut calls = Vec::new();
        for r in &t.requests {
            let method = r.method.as_deref().unwrap_or("post").to_ascii_uppercase();
            let method = reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|e| Fail::new(Class::Scenario, "a `together` method", e.to_string()))?;
            let path = self.expand_draft_urns(&self.expand(&r.path, true)?, true)?;
            let body = match &r.body {
                Some(b) => Some(serde_json::to_value(self.expand_value(b)?).map_err(|e| {
                    Fail::new(Class::Scenario, "together body", format!("not JSON: {e}"))
                })?),
                None => (method == reqwest::Method::POST).then(|| json!({})),
            };
            let fields = match &r.fields {
                Some(f) => Some(self.expand_fields(f)?),
                None => None,
            };
            // Drawn here, in order, so the runner's counter stays on one thread.
            let idem = (method != reqwest::Method::GET).then(|| self.api.fresh_key());
            wants.push(TogetherRequest {
                path: path.clone(),
                fields,
                ..r.clone()
            });
            calls.push((method, path, body, idem));
        }
        let one_of = match &t.one_of {
            Some(f) => Some(self.expand_fields(f)?),
            None => None,
        };
        let (base, boot_key, ca) = (
            self.api.base().to_string(),
            self.api.key().to_string(),
            self.api.ca_path().map(std::path::Path::to_path_buf),
        );
        // One client per request: a client is not shared between threads.
        let replies = std::thread::scope(|scope| {
            let sent: Vec<_> = calls
                .iter()
                .map(|(method, path, body, idem)| {
                    let (base, boot_key, ca, bearer) = (&base, &boot_key, &ca, &bearer);
                    scope.spawn(move || {
                        crate::api::Api::with_ca_path(base, boot_key, "together", ca.clone())
                            .call_within(
                                method.clone(),
                                path,
                                body.as_ref(),
                                Some(bearer),
                                idem.as_deref(),
                                Some(TOGETHER_WAIT),
                            )
                    })
                })
                .collect();
            sent.into_iter().map(|h| h.join()).collect::<Vec<_>>()
        });
        let mut answers = Vec::new();
        for reply in replies {
            let reply = reply
                .map_err(|_| Fail::new(Class::Env, "together", "a request thread panicked"))?
                .map_err(conn)?;
            answers.push((reply.status, reply.body));
        }
        let bad = together_problems(&wants, one_of.as_ref(), &answers);
        if bad.is_empty() {
            return Ok(());
        }
        Err(Fail::new(
            Class::Product,
            "every request sent together is answered as expected",
            bad.join("; "),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Step;

    fn step(yaml: &str) -> Together {
        let Step::Together(t) = serde_yaml::from_str::<Step>(yaml).unwrap() else {
            panic!("a together step");
        };
        t
    }

    #[test]
    fn together_parses_and_takes_no_unknown_field() {
        let t = step(
            "together: { as: a, requests: [{ path: /x, body: {}, status: 200 }, { method: get, path: /y, status: 204 }], oneOf: { coldStart: true } }",
        );
        assert_eq!(t.as_.as_deref(), Some("a"));
        assert_eq!(t.requests.len(), 2);
        assert_eq!(t.requests[0].method, None);
        assert!(t.one_of.is_some());
        for bad in [
            "together: { requests: [], oneof: {} }",
            "together: { requests: [{ path: /x, status: 200, field: {} }] }",
            "together: { requests: [{ path: /x }] }",
        ] {
            assert!(serde_yaml::from_str::<Step>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn together_judges_each_answer_and_one_of_wants_exactly_one() {
        let t = step(
            "together: { requests: [{ path: /x, status: 200, fields: { status: ok } }, { path: /y, status: 200 }], oneOf: { coldStart: true } }",
        );
        let judge = |a: (u16, &str), b: (u16, &str)| {
            let replies = [(a.0, a.1.to_string()), (b.0, b.1.to_string())];
            together_problems(&t.requests, t.one_of.as_ref(), &replies)
        };
        let cold = r#"{"status":"ok","coldStart":true}"#;
        let warm = r#"{"status":"ok","coldStart":false}"#;
        assert!(judge((200, cold), (200, warm)).is_empty());
        assert!(judge((200, warm), (200, cold)).is_empty());
        assert!(judge((200, warm), (200, warm))[0].contains("0 answers"));
        assert!(judge((200, cold), (200, cold))[0].contains("2 answers"));
        assert!(judge((429, cold), (200, warm))[0].contains("want status 200"));
        let wrong = judge((200, r#"{"status":"no","coldStart":true}"#), (200, warm));
        assert!(wrong[0].contains("status"), "{wrong:?}");
    }
}
