//! The capability map (gap notes GN3): a short, true list of what the agent can make, hand over
//! or get fixed in this task, and what is not here, built once by `start_run` from host facts it
//! already holds, and stored on the run spec as the host-only input `capability_map`.
//!
//! Every line is a fixed sentence, a count or a fixed family name: no agent label, person data,
//! skill or tool text, and no model or guest text (GN-R36). The map is presentation only: it
//! grants nothing, and no host code but this builder and the guest section reads it (GN-R39).
//! A line whose fact is not on hand at run start is left out; under-claiming is safe.

use prost_types::{value::Kind, Struct, Value};

/// The host-only run input the guest reads the map from.
pub const FIELD: &str = "capability_map";
/// The most bytes a map may hold (GN-R35).
pub const MAX_BYTES: usize = 1536;

const PAGE_PUBLISH_TARGET: &str = "builtin:page_publish";

/// A shared App's narrowed switches, as far as the map reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppSwitches {
    pub make: bool,
    pub delegate: bool,
    pub ask_person: bool,
    pub approvals_deny: bool,
}

impl AppSwitches {
    pub fn from_surface(surface: &crate::app_surface::Surface) -> Self {
        Self {
            make: surface.make,
            delegate: surface.delegate,
            ask_person: surface.ask_person,
            approvals_deny: surface.approvals_deny,
        }
    }
}

/// What the "Make" line says (GN-R30, full-apps FA-R131).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Make {
    No,
    /// `page_publish` is offered only for apps made of files.
    Apps,
    All,
}

/// The facts the map is built from, all on hand at run start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// `human.proposeChange` in the resolved harness.
    pub propose_change: bool,
    /// What the agent can make with `page_publish`.
    pub make: Make,
    /// `delegate_run` is offered (an allow or ask rule).
    pub delegate_offered: bool,
    /// The run may hand off (`delegation::may_hand_off`).
    pub may_hand_off: bool,
    /// The number of agents in `delegate_agents`.
    pub agents: usize,
    /// The `agents` memory kind is offered.
    pub agents_kind: bool,
    /// `ask_person` is offered.
    pub ask_person_offered: bool,
    /// Web is on for the agent.
    pub web: bool,
    /// The App's switches; `None` for a run that is not a shared App's.
    pub app: Option<AppSwitches>,
}

/// True when the agent's tool rules name `builtin:page_publish` with allow or ask.
pub fn page_publish_rule(permissions: Option<&vam_spec::v1::AgentPermissions>) -> bool {
    let Ok(want) = vam_spec::permissions::Target::parse(PAGE_PUBLISH_TARGET) else {
        return false;
    };
    let allow = vam_spec::v1::PermissionDecision::Allow as i32;
    let ask = vam_spec::v1::PermissionDecision::Ask as i32;
    let every_time = vam_spec::v1::PermissionDecision::AskEveryTime as i32;
    permissions
        .and_then(|p| p.tools.as_ref())
        .is_some_and(|tools| {
            tools.rules.iter().any(|rule| {
                [allow, ask, every_time].contains(&rule.decision)
                    && vam_spec::permissions::Target::parse(&rule.target).is_ok_and(|t| t == want)
            })
        })
}

/// The map's lines, in order: make, hand over, fix, not here (GN-R30 to R34), fitted (GN-R35).
pub fn lines(facts: &Facts) -> Vec<String> {
    let make_on = facts.app.is_none_or(|a| a.make);
    let delegate_on = facts.app.is_none_or(|a| a.delegate);
    let ask_on = facts.app.is_none_or(|a| a.ask_person);
    let approvals_on = facts.app.is_none_or(|a| !a.approvals_deny);
    let can_delegate = facts.delegate_offered && facts.may_hand_off && delegate_on;
    let can_ask = facts.ask_person_offered && ask_on;

    let mut out = Vec::new();
    match facts.make {
        Make::All if make_on => {
            out.push("Make: cards, documents, decks and apps with page_publish.".to_string());
        }
        Make::Apps if make_on => out.push("Make: apps with page_publish.".to_string()),
        _ => {}
    }
    if can_delegate {
        let mut line = format!("Hand over: Agents you can hand work to: {}.", facts.agents);
        if facts.agents_kind {
            line.push_str(" Ask memory kind agents for the list.");
        }
        out.push(line);
    }
    if can_ask {
        out.push(
            "Hand over: You can ask a person in your organisation with ask_person.".to_string(),
        );
    }
    if facts.propose_change && approvals_on {
        out.push("Can do with a fix: propose_change asks for a change.".to_string());
    }
    let mut absent = Vec::new();
    if !facts.web {
        absent.push("web");
    }
    if !make_on {
        absent.push("pages");
    }
    if !can_delegate {
        absent.push("hand-over");
    }
    if !can_ask {
        absent.push("ask a person");
    }
    if !absent.is_empty() {
        out.push(format!("Not here: {}.", absent.join(", ")));
    }
    fit(out)
}

/// Drops whole lines from the end until the map is within [`MAX_BYTES`] (GN-R35).
pub fn fit(mut lines: Vec<String>) -> Vec<String> {
    while !lines.is_empty() && lines.join("\n").len() > MAX_BYTES {
        lines.pop();
    }
    lines
}

/// The map text, or `None` when no line is true.
pub fn build(facts: &Facts) -> Option<String> {
    let lines = lines(facts);
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Removes a caller-supplied `capability_map` from the run request's inputs, before anything else
/// reads them (GN-R28).
pub fn remove_caller_value(inputs: &mut Option<Struct>) {
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(FIELD);
    }
}

/// Writes the map into run inputs as [`FIELD`], dropping any earlier value first. No map leaves
/// no field (GN-R29).
pub fn insert(inputs: Option<Struct>, map: Option<&str>) -> Option<Struct> {
    let mut inputs = inputs;
    remove_caller_value(&mut inputs);
    let Some(text) = map.filter(|t| !t.is_empty()) else {
        return inputs;
    };
    let mut merged = inputs.unwrap_or_default();
    merged.fields.insert(
        FIELD.to_string(),
        Value {
            kind: Some(Kind::StringValue(text.to_string())),
        },
    );
    Some(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> Facts {
        Facts {
            propose_change: false,
            make: Make::No,
            delegate_offered: false,
            may_hand_off: true,
            agents: 0,
            agents_kind: false,
            ask_person_offered: false,
            web: true,
            app: None,
        }
    }

    fn all_on() -> Facts {
        Facts {
            propose_change: true,
            make: Make::All,
            delegate_offered: true,
            may_hand_off: true,
            agents: 3,
            agents_kind: true,
            ask_person_offered: true,
            web: true,
            app: None,
        }
    }

    fn rule(
        target: &str,
        decision: vam_spec::v1::PermissionDecision,
    ) -> vam_spec::v1::AgentPermissions {
        vam_spec::v1::AgentPermissions {
            tools: Some(vam_spec::v1::ToolPermissions {
                rules: vec![vam_spec::v1::PermissionRule {
                    target: target.to_string(),
                    decision: decision as i32,
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn an_empty_map_writes_no_input() {
        assert!(fit(Vec::new()).is_empty());
        let mut forged = Struct::default();
        forged.fields.insert(
            FIELD.into(),
            Value {
                kind: Some(Kind::StringValue("FORGED".into())),
            },
        );
        let out = insert(Some(forged), None).unwrap();
        assert!(!out.fields.contains_key(FIELD));
        assert!(insert(None, None).is_none());
        let with = insert(None, Some("Make: x.")).unwrap();
        assert!(with.fields.contains_key(FIELD));
    }

    #[test]
    fn make_needs_an_explicit_rule_and_make_on() {
        let allow = rule(PAGE_PUBLISH_TARGET, vam_spec::v1::PermissionDecision::Allow);
        let ask = rule(PAGE_PUBLISH_TARGET, vam_spec::v1::PermissionDecision::Ask);
        let deny = rule(PAGE_PUBLISH_TARGET, vam_spec::v1::PermissionDecision::Deny);
        let other = rule(
            "builtin:delegate_run",
            vam_spec::v1::PermissionDecision::Allow,
        );
        assert!(page_publish_rule(Some(&allow)));
        assert!(page_publish_rule(Some(&ask)));
        assert!(!page_publish_rule(Some(&deny)));
        assert!(!page_publish_rule(Some(&other)));
        assert!(!page_publish_rule(None));
        let make = "Make: cards, documents, decks and apps with page_publish.";
        let mut facts = quiet();
        facts.make = Make::All;
        assert!(lines(&facts).contains(&make.to_string()));
        facts.make = Make::No;
        assert!(!lines(&facts).iter().any(|l| l.starts_with("Make:")));
        facts.make = Make::All;
        facts.app = Some(AppSwitches {
            make: false,
            delegate: true,
            ask_person: true,
            approvals_deny: false,
        });
        assert!(!lines(&facts).iter().any(|l| l.starts_with("Make:")));
    }

    #[test]
    fn hand_over_lines_follow_the_offers() {
        let mut facts = quiet();
        facts.delegate_offered = true;
        facts.agents = 2;
        assert_eq!(
            lines(&facts)[0],
            "Hand over: Agents you can hand work to: 2."
        );
        facts.agents_kind = true;
        assert_eq!(
            lines(&facts)[0],
            "Hand over: Agents you can hand work to: 2. Ask memory kind agents for the list."
        );
        facts.may_hand_off = false;
        assert!(!lines(&facts).iter().any(|l| l.contains("hand work to")));
        let mut ask = quiet();
        ask.ask_person_offered = true;
        assert_eq!(
            lines(&ask)[0],
            "Hand over: You can ask a person in your organisation with ask_person."
        );
        ask.app = Some(AppSwitches {
            make: true,
            delegate: true,
            ask_person: false,
            approvals_deny: false,
        });
        assert!(!lines(&ask).iter().any(|l| l.contains("ask_person")));
    }

    #[test]
    fn fix_line_only_with_propose_change() {
        let mut facts = quiet();
        assert!(!lines(&facts).iter().any(|l| l.starts_with("Can do")));
        facts.propose_change = true;
        assert!(lines(&facts)
            .contains(&"Can do with a fix: propose_change asks for a change.".to_string()));
        facts.app = Some(AppSwitches {
            make: true,
            delegate: true,
            ask_person: true,
            approvals_deny: true,
        });
        assert!(!lines(&facts).iter().any(|l| l.starts_with("Can do")));
    }

    #[test]
    fn not_here_lists_only_certain_families() {
        let plain = Facts {
            web: false,
            ..quiet()
        };
        assert_eq!(
            lines(&plain).last().unwrap(),
            "Not here: web, hand-over, ask a person."
        );
        assert!(!lines(&all_on()).iter().any(|l| l.starts_with("Not here")));
        let mut web_only = all_on();
        web_only.web = false;
        assert_eq!(lines(&web_only).last().unwrap(), "Not here: web.");
    }

    /// FA-R131: the line without a rule, for apps only.
    #[test]
    fn make_says_apps_where_only_apps_give_the_tool() {
        let mut facts = quiet();
        facts.make = Make::Apps;
        assert_eq!(lines(&facts)[0], "Make: apps with page_publish.");
        facts.app = Some(AppSwitches {
            make: false,
            delegate: true,
            ask_person: true,
            approvals_deny: false,
        });
        assert!(!lines(&facts).iter().any(|l| l.starts_with("Make")));
    }

    #[test]
    fn app_switches_narrow_the_map() {
        let mut facts = all_on();
        facts.app = Some(AppSwitches {
            make: false,
            delegate: false,
            ask_person: false,
            approvals_deny: true,
        });
        let out = lines(&facts);
        assert_eq!(out, vec!["Not here: pages, hand-over, ask a person."]);
        facts.app = Some(AppSwitches {
            make: true,
            delegate: true,
            ask_person: true,
            approvals_deny: false,
        });
        assert_eq!(lines(&facts).len(), 4);
        assert!(!out.iter().any(|l| l.contains("This chat")));
    }

    #[test]
    fn an_oversized_map_drops_whole_lines_from_the_end() {
        let long = "x".repeat(600);
        let kept = fit(vec![
            format!("Make: {long}"),
            format!("Hand over: {long}"),
            format!("Can do with a fix: {long}"),
            "Not here: web.".into(),
        ]);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|l| l.ends_with(&long)));
        assert!(kept.join("\n").len() <= MAX_BYTES);
        let small = vec!["a".to_string(), "b".to_string()];
        assert_eq!(fit(small.clone()), small);
    }

    #[test]
    fn the_map_holds_no_names_or_free_text() {
        let mut facts = all_on();
        facts.web = false;
        let text = build(&facts).unwrap();
        for line in text.lines() {
            assert!(
                ["Make: ", "Hand over: ", "Can do with a fix: ", "Not here: "]
                    .iter()
                    .any(|p| line.starts_with(p)),
                "{line}"
            );
        }
        assert_eq!(
            text,
            "Make: cards, documents, decks and apps with page_publish.\n\
             Hand over: Agents you can hand work to: 3. Ask memory kind agents for the list.\n\
             Hand over: You can ask a person in your organisation with ask_person.\n\
             Can do with a fix: propose_change asks for a change.\n\
             Not here: web."
        );
    }

    #[test]
    fn a_resumed_task_keeps_the_stored_map() {
        let run = "urn:vam:run:local.vam.dev/acme/run-a";
        let store = crate::SqliteWorkflowStore::in_memory().unwrap();
        store
            .persist_run_spec(
                run,
                r#"{"inputs":{"prompt":"go","capability_map":"Not here: web."}}"#,
                None,
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .unwrap();
        let resumed = crate::api::stored_resume_inputs(&store, run);
        match resumed.fields.get(FIELD).and_then(|v| v.kind.clone()) {
            Some(Kind::StringValue(s)) => assert_eq!(s, "Not here: web."),
            other => panic!("{other:?}"),
        }
        let hitl = crate::api::build_hitl_resume_inputs(&store, run, "tool", "{}").unwrap();
        assert!(hitl.fields.contains_key(FIELD));
    }
}
