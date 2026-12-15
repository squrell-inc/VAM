//! The host side of the token ceilings (harness hardening HH7).
//!
//! The session's inference broker asks, per request, for the bound run and its ceilings (read from
//! the run's stored harness) and for the run's total (`run_models`, embedding rows left out). On a
//! refusal this module writes, once per run and kind, a `vam.v1.policy.decided` event carrying the
//! `QUOTA` typed denial (HH-R78), records `budget.hit` on the run ceiling (HH-R80), and hands the
//! broker the denial for the error's details (HH-R73). The receipt reads `ceilingHit` from those
//! events (HH-R79), so it holds across sessions with no new table or column.

use std::sync::{Arc, Mutex};

use vam_inference::spend_limit::{CeilingKind, CeilingRefusal, SpendCeilings, SpendLimitHost};
use vam_spec::spend_limit::{RUN_CEILING_SUBJECT, STEP_CEILING_SUBJECT};

use crate::error::OutboxEvent;
use crate::workflow::SqliteWorkflowStore;

const EVENT_POLICY_DECIDED: &str = crate::trajectory::EVENT_POLICY_DECIDED;

/// One check-and-write at a time, so two refusals at once still leave one event per kind.
static WRITE: Mutex<()> = Mutex::new(());

/// The ceilings of a session's run, for its broker.
pub struct SessionSpendLimit {
    store: Arc<SqliteWorkflowStore>,
    session_id: String,
}

impl SessionSpendLimit {
    pub fn new(store: Arc<SqliteWorkflowStore>, session_id: String) -> Self {
        Self { store, session_id }
    }
}

impl SpendLimitHost for SessionSpendLimit {
    fn ceilings(&self) -> Result<Option<SpendCeilings>, String> {
        let Some(run_id) = self
            .store
            .find_run_id_for_session(&self.session_id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let (spec, _, _) = self
            .store
            .get_run_spec_context(&run_id)
            .map_err(|e| e.to_string())?;
        // A run whose stored harness cannot be read takes the profile defaults: never no ceiling.
        let harness = spec
            .and_then(|json| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json)
                    .ok()
            })
            .and_then(|spec| vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok())
            .unwrap_or_default();
        Ok(Some(SpendCeilings {
            run_id,
            run: u64::from(harness.loop_.max_run_tokens),
            step: u64::from(harness.loop_.max_step_tokens),
        }))
    }

    fn run_total(&self, run_id: &str) -> Result<u64, String> {
        self.store
            .run_ceiling_tokens(run_id)
            .map_err(|e| e.to_string())
    }

    fn refused(&self, refusal: &CeilingRefusal) -> Vec<prost_types::Any> {
        let step = refusal.kind == CeilingKind::Step;
        let denial = crate::denials::token_ceiling_denial(step);
        record_first_refusal(&self.store, &refusal.run_id, step, &denial);
        vec![crate::denials::pack_any(&denial)]
    }
}

/// HH-R78, HH-R80: the first refusal of a kind for the run writes its event (and, for the run
/// ceiling, `budget.hit`); later ones add nothing.
fn record_first_refusal(
    store: &SqliteWorkflowStore,
    run_id: &str,
    step: bool,
    denial: &vam_spec::v1::Denial,
) {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let hits = match store.read_outbox_for_run(run_id, 0) {
        Ok(events) => ceiling_hits(&events),
        Err(error) => {
            tracing::warn!(run_id, %error, "token ceiling events not read; nothing recorded");
            return;
        }
    };
    if (step && hits.step) || (!step && hits.run) {
        return;
    }
    let Some(json) = crate::denials::denial_json(denial) else {
        tracing::warn!(run_id, "token ceiling denial not encoded; nothing recorded");
        return;
    };
    let payload = serde_json::json!({ "disposition": "DENY", "denial": json });
    crate::trajectory::append_trajectory_event(store, run_id, EVENT_POLICY_DECIDED, &payload);
    if !step {
        if let Err(error) = store.record_token_budget_hit(run_id) {
            tracing::warn!(run_id, %error, "budget.hit not recorded");
        }
    }
}

/// Which ceilings refused a call of the run, read from its `policy.decided` events.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CeilingHits {
    pub run: bool,
    pub step: bool,
}

impl CeilingHits {
    /// The receipt's `metering.ceilingHit` (HH-R79): `run` when the run ceiling was hit, else
    /// `step`, else none.
    pub fn receipt_value(&self) -> Option<&'static str> {
        if self.run {
            Some("run")
        } else if self.step {
            Some("step")
        } else {
            None
        }
    }
}

/// The ceiling refusals among a run's events: `QUOTA` denials with a ceiling subject.
pub fn ceiling_hits(events: &[OutboxEvent]) -> CeilingHits {
    let mut hits = CeilingHits::default();
    for event in events
        .iter()
        .filter(|e| e.event_type == EVENT_POLICY_DECIDED)
    {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&event.payload) else {
            continue;
        };
        let payload = value
            .get("data")
            .filter(|d| d.is_object())
            .unwrap_or(&value);
        let Some(denial) = payload.get("denial") else {
            continue;
        };
        let quota = denial
            .get("reason")
            .is_some_and(|r| r == "QUOTA" || r == "DENIAL_REASON_QUOTA");
        if !quota {
            continue;
        }
        match denial.get("subject").and_then(|s| s.as_str()) {
            Some(RUN_CEILING_SUBJECT) => hits.run = true,
            Some(STEP_CEILING_SUBJECT) => hits.step = true,
            _ => {}
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(payload: serde_json::Value) -> OutboxEvent {
        OutboxEvent {
            sequence: 1,
            run_id: "r".into(),
            event_type: EVENT_POLICY_DECIDED.into(),
            payload: payload.to_string(),
        }
    }

    #[test]
    fn the_run_ceiling_wins_over_the_step_ceiling_on_the_receipt() {
        let run =
            crate::denials::denial_json(&crate::denials::token_ceiling_denial(false)).unwrap();
        let step =
            crate::denials::denial_json(&crate::denials::token_ceiling_denial(true)).unwrap();
        assert_eq!(ceiling_hits(&[]).receipt_value(), None);
        let only_step = [event(serde_json::json!({ "denial": step }))];
        assert_eq!(ceiling_hits(&only_step).receipt_value(), Some("step"));
        let both = [
            event(serde_json::json!({ "denial": step })),
            event(serde_json::json!({ "denial": run })),
        ];
        assert_eq!(ceiling_hits(&both).receipt_value(), Some("run"));
        // Another quota denial is not a ceiling.
        let other = crate::denials::denial_json(&crate::denials::inbox_full_denial("r")).unwrap();
        assert_eq!(
            ceiling_hits(&[event(serde_json::json!({ "denial": other }))]).receipt_value(),
            None
        );
    }
}
