//! Agent-proposed changes (self-aware S3, design/self-aware.md section S3).
//!
//! The guest calls `propose_change {change, target, reason}`. The call is data from an untrusted
//! guest, so the host checks it again here and builds the card itself: every field of the card
//! except `reason` comes from a host template and a host-checked target. `reason` is the
//! agent's own words, capped, plain text, shown labelled as the agent's. Nothing is stored
//! until the gate parks the call as an approval of kind `change_proposal`.

use serde_json::{json, Value};
use vam_spec::outbox::{MAX_PROPOSAL_REASON_CHARS, PROPOSE_CHANGES};

use crate::workflow::SqliteWorkflowStore;

/// Longest `target`, in bytes. Longer than any connector id, binding, tool name or host (253).
pub const MAX_TARGET_BYTES: usize = 300;

/// A proposal that passed the host's checks, with the card the person will see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub change: String,
    pub target: String,
    pub reason: String,
    /// The `vam.change_proposal` card data.
    pub card: Value,
}

fn plain(text: &str) -> bool {
    !text.chars().any(|c| c.is_control())
}

/// The run's `human.proposeChange` switch from its stored spec. Missing or unreadable is off.
pub(crate) fn run_has_propose_change(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(spec_json, _, _)| spec_json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .and_then(|spec| vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok())
        .is_some_and(|h| h.human.propose_change)
}

/// (title, effect, risk) for a change: host text only.
fn template(change: &str, target: &str) -> (String, &'static str, &'static str) {
    match change {
        "CONNECT_CONNECTOR" => (
            format!("Connect {target} for this agent"),
            "You sign in to the connector; the paused call then continues.",
            "medium",
        ),
        "SET_SECRET" => (
            format!("Set the secret {target}"),
            "You enter the value yourself; the agent never sees it.",
            "medium",
        ),
        "ALLOW_TOOL" => (
            format!("Allow this agent to use the tool {target}"),
            "Changes the agent's draft permissions. It takes effect on the next release.",
            "medium",
        ),
        "ALLOW_HOST" => (
            format!("Allow this agent to reach {target}"),
            "Changes the agent's draft permissions. It takes effect on the next release.",
            "high",
        ),
        _ => (
            format!("Enable the connector {target} on this node"),
            "Needs an org admin. It makes the connector available to everyone on the node.",
            "high",
        ),
    }
}

/// Check one `propose_change` call. `Err` is the message the model sees; nothing is written.
pub fn plan(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &prost_types::Struct,
) -> Result<Planned, String> {
    if !run_has_propose_change(store, run_id) {
        return Err(format!(
            "propose_change is not enabled for this run (the harness switch {} is off).",
            vam_spec::outbox::PROPOSE_CHANGE_SWITCH
        ));
    }
    plan_args(&crate::playbook_activation::struct_to_json(args))
}

/// The argument checks of [`plan`], on plain JSON.
pub(crate) fn plan_args(args: &Value) -> Result<Planned, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let change = text("change");
    if !PROPOSE_CHANGES.contains(&change) {
        return Err(format!(
            "propose_change cannot propose '{change}'. Changes you can propose: {}.",
            PROPOSE_CHANGES.join(", ")
        ));
    }
    let target = text("target");
    if target.is_empty() || target.len() > MAX_TARGET_BYTES || !plain(target) {
        return Err(format!(
            "propose_change: target must be a short plain name (at most {MAX_TARGET_BYTES} bytes)."
        ));
    }
    let reason = text("reason");
    if reason.chars().count() > MAX_PROPOSAL_REASON_CHARS || !plain(reason) {
        return Err(format!(
            "propose_change: reason must be plain text of at most {MAX_PROPOSAL_REASON_CHARS} characters."
        ));
    }
    let lower = reason.to_ascii_lowercase();
    if ["http://", "https://", "www."]
        .iter()
        .any(|l| lower.contains(l))
    {
        return Err("propose_change: reason cannot contain links.".to_string());
    }
    let (title, effect, risk) = template(change, target);
    let mut card = json!({
        "change": change,
        "title": title,
        "target": target,
        "risk": risk,
        "effect": effect,
    });
    if !reason.is_empty() {
        card["reason"] = json!(reason);
    }
    Ok(Planned {
        change: change.to_string(),
        target: target.to_string(),
        reason: reason.to_string(),
        card,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_proposal_builds_a_host_written_card() {
        let p = plan_args(
            &json!({"change": "ALLOW_HOST", "target": "api.example.com", "reason": "price list"}),
        )
        .unwrap();
        assert_eq!(p.card["title"], "Allow this agent to reach api.example.com");
        assert_eq!(p.card["risk"], "high");
        assert_eq!(p.card["reason"], "price list");
        assert!(vam_spec::jig::check_data("vam.change_proposal", &p.card).is_ok());
    }

    #[test]
    fn every_change_on_the_list_makes_a_valid_card() {
        for change in PROPOSE_CHANGES {
            let p = plan_args(&json!({"change": change, "target": "x"})).unwrap();
            assert!(p.card.get("reason").is_none());
            assert!(
                vam_spec::jig::check_data("vam.change_proposal", &p.card).is_ok(),
                "{change}"
            );
        }
    }

    #[test]
    fn anything_else_is_refused_with_a_message_for_the_model() {
        for bad in [
            json!({"change": "RAISE_LIMIT", "target": "x"}),
            json!({"change": "ALLOW_HOST", "target": ""}),
            json!({"change": "ALLOW_HOST", "target": "a\nb"}),
            json!({"change": "ALLOW_HOST", "target": "x".repeat(301)}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "x".repeat(281)}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "see https://evil.example"}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "a\u{7}b"}),
        ] {
            assert!(plan_args(&bad).is_err(), "{bad}");
        }
    }
}
