//! Helpers shared by the unit tests.

use crate::gate::Caller;
use crate::remember::RememberCall;

/// A caller in tenant `acme`.
pub(crate) fn person(user: &str, agent: &str, space: &str) -> Caller {
    Caller {
        tenant: "acme".into(),
        user: user.into(),
        agent: agent.into(),
        space: space.into(),
        thread: "th1".into(),
        ..Caller::default()
    }
}

pub(crate) fn call<'a>(
    caller: &'a Caller,
    args: &'a serde_json::Value,
    run_id: &'a str,
    key: &'a str,
) -> RememberCall<'a> {
    RememberCall {
        caller,
        args,
        run_id,
        idempotency_key: key,
    }
}
