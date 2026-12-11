//! The tool `choose_route` (TR1): the model picks one route and says why in one line.
//!
//! Read-only and answered in the guest once the PEP allows the call. The route list is built
//! once at run start from the offered tools; the arguments and the per-session count of 5 are
//! checked before the PEP with the typed errors of `vam_spec::triage`, so a refused pick never
//! reaches the host. The `why` is model text: it is checked here and never kept.

use serde_json::Value;
use vam_spec::call_check::CallError;
use vam_spec::triage::{check_pick, open_routes, tool_schema, CHOOSE_ROUTE_TOOL, TOOL_DESCRIPTION};
use vam_spec::v1::ToolSpec;

/// Whether `name` is the triage tool.
pub fn is_tool(name: &str) -> bool {
    name == CHOOSE_ROUTE_TOOL
}

/// The tool spec for these open routes. Read-only, a builtin of the guest.
pub fn tool_spec(open: &[&str]) -> ToolSpec {
    ToolSpec {
        name: CHOOSE_ROUTE_TOOL.to_string(),
        description: TOOL_DESCRIPTION.to_string(),
        input_schema_json: tool_schema(open),
        execution_provider: Some(vam_spec::v1::tool_spec::ExecutionProvider::Builtin(
            vam_spec::v1::BuiltinExecSpec {
                version: crate::primitives::BUILTIN_ABI_VERSION.to_string(),
            },
        )),
        required_secrets: vec![],
        side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
        output_schema_json: String::new(),
        timeout: None,
        ..Default::default()
    }
}

/// The routes of this run and the picks counted in this guest session.
#[derive(Debug, Clone, Default)]
pub struct RouteState {
    /// Empty when the tool is not offered.
    open: Vec<&'static str>,
    picks: usize,
}

impl RouteState {
    /// Built once at run start from the advertised tool names (after the switch filter).
    pub fn from_offered(offered: &[String]) -> Self {
        if offered.iter().any(|n| is_tool(n)) {
            Self {
                open: open_routes(offered),
                picks: 0,
            }
        } else {
            Self::default()
        }
    }

    /// The open routes (empty when the tool is not offered).
    pub fn open(&self) -> &[&'static str] {
        &self.open
    }

    /// Checks a `choose_route` call before the PEP. A tool that is not offered is left to the
    /// PEP, which refuses it. Other tools pass.
    pub fn check(&self, tool_name: &str, args: &Value) -> Result<(), CallError> {
        if !is_tool(tool_name) || self.open.is_empty() {
            return Ok(());
        }
        check_pick(args, &self.open, self.picks)
            .map_err(|detail| CallError::custom(tool_name, "", "a route and a why", "", &detail))
    }

    /// Counts a pick that passed the check and went to the PEP.
    pub fn note_pick(&mut self) {
        self.picks += 1;
    }

    /// The picks counted so far.
    #[cfg(test)]
    pub fn picks(&self) -> usize {
        self.picks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn choose_route_spec_is_under_400_bytes() {
        let spec = tool_spec(&vam_spec::triage::ROUTES);
        let bytes = spec.name.len() + spec.description.len() + spec.input_schema_json.len();
        assert!(bytes < 400, "{bytes} bytes");
        assert_eq!(
            spec.side_effect,
            vam_spec::v1::SideEffectClass::ReadOnly as i32
        );
    }

    #[test]
    fn route_list_follows_the_offered_tools() {
        let plain = RouteState::from_offered(&names(&["read_file", "choose_route", "ask_user"]));
        assert_eq!(plain.open(), ["do", "ask", "decline"]);
        // Narrowed as an App's switches narrow it: no page, no delegation, no proposals.
        let narrowed = RouteState::from_offered(&names(&["choose_route"]));
        assert_eq!(narrowed.open(), ["do", "decline"]);
        let all = RouteState::from_offered(&names(&[
            "choose_route",
            "page_publish",
            "ask_person",
            "delegate_run",
            "propose_change",
        ]));
        assert_eq!(all.open(), vam_spec::triage::ROUTES);
        // Not offered: nothing is open and nothing is checked here.
        let off = RouteState::from_offered(&names(&["ask_user", "page_publish"]));
        assert!(off.open().is_empty());
        assert!(off
            .check("choose_route", &json!({"route": "do", "why": "x"}))
            .is_ok());
    }

    #[test]
    fn choose_route_errors_name_the_open_routes() {
        let mut state = RouteState::from_offered(&names(&["choose_route"]));
        let hand = state
            .check("choose_route", &json!({"route": "hand", "why": "x"}))
            .unwrap_err();
        assert!(hand
            .message()
            .ends_with("route hand is not open here; open routes: do, decline"));
        let no_why = state
            .check("choose_route", &json!({"route": "do"}))
            .unwrap_err();
        assert!(no_why
            .message()
            .ends_with("why is required: one line, at most 160 characters"));
        let ok = json!({"route": "do", "why": "plain"});
        for _ in 0..5 {
            assert!(state.check("choose_route", &ok).is_ok());
            state.note_pick();
        }
        let sixth = state.check("choose_route", &ok).unwrap_err();
        assert!(sixth
            .message()
            .ends_with("route already chosen 5 times; carry on"));
        assert!(state.check("read_file", &json!({})).is_ok());
    }
}
