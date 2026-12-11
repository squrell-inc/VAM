//! In-loop triage (TR1): the tool `choose_route`, its routes, caps and error texts.
//!
//! With the lever `loop.triage` on, the model picks one route before its first other tool call
//! and says why in one line. The guest checks the pick before the PEP; vamd checks it again and
//! keeps the route (never the why) as a host fact. These constants are the shared contract, so
//! the guest and the host use the same text. Nothing here depends on the jig catalog.

use serde_json::Value;

/// The tool the model calls to pick a route.
pub const CHOOSE_ROUTE_TOOL: &str = "choose_route";
/// The harness switch that offers the tool; off by default.
pub const TRIAGE_SWITCH: &str = "loop.triage";
/// The routes, in the order the tool and the prompt list them.
pub const ROUTES: [&str; 6] = ["do", "make", "ask", "hand", "unblock", "decline"];
/// Picks one run may make.
pub const MAX_PICKS: usize = 5;
/// Longest `why`, in Unicode characters.
pub const MAX_WHY_CHARS: usize = 160;

/// Tool description (the whole tool spec stays under 400 bytes).
pub const TOOL_DESCRIPTION: &str = "Pick how you will help with this request: one route and one line why. Call it before your first other tool call.";

/// One fixed line per route for the prompt section, in [`ROUTES`] order.
pub fn route_line(route: &str) -> &'static str {
    match route {
        "do" => "- `do`: do it yourself with your tools.",
        "make" => "- `make`: make a page for the person.",
        "ask" => "- `ask`: ask the person first.",
        "hand" => "- `hand`: hand it to another agent.",
        "unblock" => "- `unblock`: propose the change that unblocks you.",
        "decline" => "- `decline`: say you will not do it, and why.",
        _ => "",
    }
}

/// The fixed status line for a run's last route (TR-R25); empty for a name outside [`ROUTES`].
pub fn status_line(route: &str) -> &'static str {
    match route {
        "do" => "Chose to do it itself",
        "make" => "Chose to make something to look at",
        "ask" => "Chose to ask first",
        "hand" => "Chose to hand it to another agent",
        "unblock" => "Chose to propose a change that unblocks it",
        "decline" => "Chose to decline this request",
        _ => "",
    }
}

/// The routes a run may pick, from the names of the tools it is offered, in [`ROUTES`] order:
/// `do` and `decline` always, `make` with `page_publish`, `ask` with `ask_user` or `ask_person`,
/// `hand` with `delegate_run`, `unblock` with `propose_change`.
pub fn open_routes<S: AsRef<str>>(offered: &[S]) -> Vec<&'static str> {
    let has = |name: &str| offered.iter().any(|n| n.as_ref() == name);
    ROUTES
        .iter()
        .copied()
        .filter(|route| match *route {
            "make" => has("page_publish"),
            "ask" => has("ask_user") || has("ask_person"),
            "hand" => has("delegate_run"),
            "unblock" => has("propose_change"),
            _ => true,
        })
        .collect()
}

/// The input schema of `choose_route` for these open routes.
pub fn tool_schema(open: &[&str]) -> String {
    let routes: Vec<String> = open.iter().map(|r| format!("\"{r}\"")).collect();
    format!(
        r#"{{"type":"object","properties":{{"route":{{"type":"string","enum":[{}]}},"why":{{"type":"string"}}}},"required":["route","why"]}}"#,
        routes.join(",")
    )
}

/// Error text for a route this run does not have.
pub fn not_open_error(route: &str, open: &[&str]) -> String {
    format!(
        "route {route} is not open here; open routes: {}",
        open.join(", ")
    )
}

/// Error text for a missing, empty or over-long `why`.
pub fn why_required_error() -> String {
    format!("why is required: one line, at most {MAX_WHY_CHARS} characters")
}

/// Error text once the run has made [`MAX_PICKS`] picks.
pub fn cap_error() -> String {
    format!("route already chosen {MAX_PICKS} times; carry on")
}

/// Whether `why` is 1 to [`MAX_WHY_CHARS`] Unicode characters.
pub fn why_ok(why: &str) -> bool {
    let chars = why.chars().count();
    (1..=MAX_WHY_CHARS).contains(&chars)
}

/// Checks one pick against the open routes and the picks counted so far. Other keys of `args`
/// are ignored. The error is the text of the tool error (and of the host's gate refusal).
pub fn check_pick(args: &Value, open: &[&str], picks: usize) -> Result<(), String> {
    let route = args.get("route").and_then(Value::as_str).unwrap_or("");
    if !open.contains(&route) {
        return Err(not_open_error(route, open));
    }
    let why_fits = args.get("why").and_then(Value::as_str).is_some_and(why_ok);
    if !why_fits {
        return Err(why_required_error());
    }
    if picks >= MAX_PICKS {
        return Err(cap_error());
    }
    Ok(())
}

/// The tool result of an allowed pick (`route` is one of [`ROUTES`], so it needs no escaping).
pub fn picked_result(route: &str) -> String {
    format!(r#"{{"route": "{route}", "ok": true}}"#)
}

/// Catalog digest of `choose_route` (the host catalog entry and the digest the guest sends with
/// the intent must agree).
pub fn tool_digest() -> String {
    crate::validation::builtin_tool_digest(CHOOSE_ROUTE_TOOL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_route_has_a_status_line() {
        let lines: Vec<&str> = ROUTES.iter().map(|r| status_line(r)).collect();
        assert!(lines.iter().all(|l| l.starts_with("Chose to ")));
        let mut unique = lines.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ROUTES.len());
        assert_eq!(status_line("do"), "Chose to do it itself");
        assert_eq!(status_line("decline"), "Chose to decline this request");
        assert_eq!(status_line("other"), "");
    }

    #[test]
    fn routes_open_follow_the_offered_tools_in_fixed_order() {
        assert_eq!(open_routes(&names(&["read_file"])), ["do", "decline"]);
        let all = names(&[
            "propose_change",
            "delegate_run",
            "ask_person",
            "page_publish",
        ]);
        assert_eq!(open_routes(&all), ROUTES);
        assert_eq!(open_routes(&names(&["ask_user"])), ["do", "ask", "decline"]);
    }

    #[test]
    fn a_pick_is_checked_route_then_why_then_count() {
        let open = ["do", "decline"];
        let ok = json!({"route": "do", "why": "easy", "extra": 1});
        assert!(check_pick(&ok, &open, 0).is_ok());
        assert_eq!(
            check_pick(&json!({"route": "hand", "why": "x"}), &open, 0).unwrap_err(),
            "route hand is not open here; open routes: do, decline"
        );
        for bad in [
            json!({"route": "do"}),
            json!({"route": "do", "why": ""}),
            json!({"route": "do", "why": "x".repeat(161)}),
        ] {
            assert_eq!(
                check_pick(&bad, &open, 0).unwrap_err(),
                "why is required: one line, at most 160 characters"
            );
        }
        assert!(check_pick(&json!({"route": "do", "why": "é".repeat(160)}), &open, 0).is_ok());
        assert_eq!(
            check_pick(&ok, &open, 5).unwrap_err(),
            "route already chosen 5 times; carry on"
        );
        assert_eq!(picked_result("do"), r#"{"route": "do", "ok": true}"#);
    }
}
