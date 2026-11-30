//! Keeping a schedule row true to its grant (design `schedule-lifecycle`, issue A).
//!
//! `vamd` knows whether a run grant is live; the broker's row only learns it when a fire is
//! denied. [`GrantSync`] asks `CheckRunGrants` and ends the rows whose grant was revoked or has
//! expired, from the fire loop's sweep and on `schedule_list` / `schedule_get`. An older `vamd`
//! answers `UNIMPLEMENTED`: the check then stays off until the broker restarts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use vam_spec::v1::DenyReason;

use crate::fire::Gateway;
use crate::gateway::{GrantCheck, MAX_CHECK_GRANTS};
use crate::store::{GrantRef, Store};

/// The longest a read waits for the gateway before it answers from the store as it is.
pub const READ_BUDGET: Duration = Duration::from_secs(2);

/// Shared switch and logic of the grant check. Clones share the switch.
#[derive(Debug, Clone, Default)]
pub struct GrantSync {
    off: Arc<AtomicBool>,
}

/// The state and reason a gateway denial ends a row with; `None` when the denial says nothing
/// about the grant being gone (it is left to the fire to decide).
fn ended(reason: DenyReason) -> Option<(&'static str, &'static str)> {
    match reason {
        DenyReason::Revoked => Some(("revoked", "revoked")),
        DenyReason::Expired => Some(("expired", "expired")),
        // A grant revoked because its user was deactivated.
        DenyReason::OwnerDisabled => Some(("revoked", "owner_disabled")),
        _ => None,
    }
}

impl GrantSync {
    /// Whether an older `vamd` turned the check off.
    pub fn is_off(&self) -> bool {
        self.off.load(Ordering::Relaxed)
    }

    /// Check `rows` and end those whose grant is gone. Returns how many rows ended. Never fails:
    /// an unreachable gateway leaves the rows as they are.
    pub async fn reconcile(
        &self,
        store: &Store,
        gateway: &dyn Gateway,
        now: i64,
        rows: &[GrantRef],
    ) -> usize {
        let mut count = 0;
        for chunk in rows.chunks(MAX_CHECK_GRANTS) {
            if self.is_off() {
                break;
            }
            let tokens: Vec<_> = chunk.iter().map(|r| r.token.clone()).collect();
            let answers = match gateway.check_grants(&tokens).await {
                Ok(a) if a.len() == chunk.len() => a,
                Ok(_) => break,
                Err(e) if e.is_unimplemented() => {
                    if !self.off.swap(true, Ordering::Relaxed) {
                        tracing::warn!(
                            "vamd does not serve CheckRunGrants: revoked schedules will read \
                             as active until a fire is denied (upgrade vamd; restart the broker \
                             to check again)"
                        );
                    }
                    break;
                }
                Err(_) => break,
            };
            for (row, answer) in chunk.iter().zip(answers) {
                let GrantCheck::Denied(reason) = answer else {
                    continue;
                };
                let Some((state, why)) = ended(reason) else {
                    continue;
                };
                match store.mark_grant_ended(&row.schedule_id, &row.grant_id, state, why, now) {
                    Ok(true) => count += 1,
                    Ok(false) => {}
                    Err(e) => tracing::warn!(
                        schedule_id = %row.schedule_id, error = %e, "ending a schedule failed"
                    ),
                }
            }
        }
        count
    }
}
