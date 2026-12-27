use vam_spec::v1::{HostDefault, InternetPermissions, ToolDefault, ToolPermissions};

use super::super::tests::{
    ask, ask_at, assistant, decide, park, park_only, refusal, row, run_of, sql, still_open, with,
    ON, RULE,
};
use super::super::{receipt_lines, AGENT_ONLY_FOR, NO_KEYS, WHICH_AGENT};
use super::*;
use crate::change_proposal::Approver;
use crate::outbox::tests::{Fx, AGENT, SESSION};
use vam_spec::outbox::ONLY_OWN_ASSISTANT;
use PermissionDecision::{Allow, Ask, AskEveryTime, Deny};

const INVOICES: &str = "urn:vam:agent:local.vam.dev/ada/invoices";
const SITE: &str = "api.vendor.example";

type Rules<'a> = &'a [(&'a str, PermissionDecision)];

fn rules_of(rules: Rules) -> Vec<PermissionRule> {
    rules
        .iter()
        .map(|(target, decision)| PermissionRule {
            target: target.to_string(),
            decision: *decision as i32,
        })
        .collect()
}

fn permissions(
    tools: ToolDefault,
    tool_rules: Rules,
    internet: HostDefault,
    host_rules: Rules,
) -> AgentPermissions {
    AgentPermissions {
        tools: Some(ToolPermissions {
            default: tools as i32,
            rules: rules_of(tool_rules),
        }),
        internet: Some(InternetPermissions {
            default: internet as i32,
            rules: rules_of(host_rules),
        }),
        ..Default::default()
    }
}

fn closed() -> AgentPermissions {
    permissions(ToolDefault::Deny, &[], HostDefault::Deny, &[])
}

/// Saves a draft of `owner`, over the one that is there.
fn draft(fx: &Fx, owner: &str, urn: &str, name: &str, permissions: AgentPermissions) {
    let mut spec = fx.store.get_agent(AGENT).expect("the assistant");
    spec.resource_id = Some(vam_spec::v1::ResourceId { urn: urn.into() });
    spec.display_name = name.into();
    spec.permissions = Some(permissions);
    fx.store
        .publish_agent_draft_with_owner(&spec, owner)
        .expect("draft");
}

/// `ada`'s assistant, and her agent Invoices that may do nothing.
fn with_invoices() -> Fx {
    let fx = assistant();
    draft(&fx, "ada", INVOICES, "Invoices", closed());
    fx
}

fn saved(fx: &Fx, urn: &str) -> AgentPermissions {
    crate::catalog_publish::load_agent_draft(&fx.store, urn, "ada", false)
        .unwrap()
        .permissions
        .unwrap()
}

fn site(agent: &str) -> Value {
    json!({"change": "ALLOW_HOST", "agent": agent, "target": SITE, "reason": "Your statements are there"})
}

fn tool(agent: &str, name: &str) -> Value {
    json!({"change": "ALLOW_TOOL", "agent": agent, "target": name, "reason": ""})
}

fn card_of(fx: &Fx, args: Value) -> Value {
    ask(fx, args)
        .map_err(|e| panic!("{e}"))
        .unwrap()
        .planned
        .card
}

fn settle(fx: &Fx, id: &str, answer: &str) -> Value {
    let approver = Approver {
        user_id: "ada",
        users_admin: false,
        can_write_drafts: true,
    };
    crate::change_proposal::settle(
        &fx.store,
        &approver,
        id,
        SESSION,
        Some(&json!({ "decision": answer }).to_string()),
        "SUBMITTED",
    )
}

/// The 409 of a yes to `id`, or `Ok`.
fn check(fx: &Fx, id: &str) -> Result<(), String> {
    let requested = fx.store.get_approval(id).unwrap().requested_args_json;
    super::super::check_yes(&fx.store, &row(fx, id), false, true, &requested)
}

// ---- who may ask, and for which agent --------------------------------------------------------

#[test]
fn an_agent_opens_two_more_changes() {
    // With only the rule, and with the switch on too.
    for switch in ["{}", ON] {
        let fx = run_of("ada", vec![RULE], switch);
        draft(&fx, "ada", INVOICES, "Invoices", closed());
        for args in [site("Invoices"), tool("Invoices", "run")] {
            let checked = ask(&fx, args).map_err(|e| panic!("{e}")).unwrap();
            assert_eq!(checked.agent_urn, INVOICES);
            assert_eq!(checked.planned.chore.unwrap().proposed_by, AGENT);
            assert_eq!(checked.planned.scope, SCOPE_LASTING);
        }
        for change in ["SET_SECRET", "CONNECT_CONNECTOR", "ENABLE_CONNECTOR"] {
            let args = json!({"change": change, "agent": "Invoices", "target": "x"});
            assert_eq!(refusal(&fx, args), AGENT_ONLY_FOR, "{change}");
        }
        let args = with(site("Invoices"), "website", json!(SITE));
        assert!(refusal(&fx, args).contains("only for SET_SECRET"));
        let args = with(site("Invoices"), "reason", json!("vam_sk_1"));
        assert_eq!(refusal(&fx, args), NO_KEYS);
    }
    // Without an agent: a site stays for this task, and a tool needs one.
    let fx = with_invoices();
    let text = refusal(
        &fx,
        json!({"change": "ALLOW_TOOL", "target": "run", "reason": ""}),
    );
    assert_eq!(text, WHICH_AGENT);
}

#[test]
fn an_agent_outside_chores_is_refused() {
    let only_own = format!("propose_change: {ONLY_OWN_ASSISTANT}");
    // No rule, with the switch on and off.
    for switch in ["{}", ON] {
        let fx = run_of("ada", vec![], switch);
        draft(&fx, "ada", INVOICES, "Invoices", closed());
        for args in [site("Invoices"), tool("Invoices", "run")] {
            assert_eq!(refusal(&fx, args), only_own);
        }
    }
    // The rule, but not the person's assistant, or no person.
    let fx = with_invoices();
    fx.store.set_node_primary_agent(None).unwrap();
    assert_eq!(refusal(&fx, site("Invoices")), only_own);
    let fx = with_invoices();
    sql(&fx, "UPDATE runs SET source = 'broker:b'");
    assert_eq!(refusal(&fx, site("Invoices")), only_own);
}

#[test]
fn an_agent_is_found_by_id_or_name() {
    let fx = with_invoices();
    for given in [INVOICES, "Invoices", "  iNVOICES "] {
        assert_eq!(ask(&fx, site(given)).unwrap().agent_urn, INVOICES);
    }
    for given in [json!("Invoice"), json!(""), json!(null), json!([INVOICES])] {
        let args = with(site(""), "agent", given.clone());
        assert_eq!(refusal(&fx, args), NOT_FOUND, "{given}");
    }
    // Two or more have the name: at most five ids, and only of the person's own agents.
    draft(
        &fx,
        "ben",
        "urn:vam:agent:local.vam.dev/ben/i",
        "Invoices",
        closed(),
    );
    assert_eq!(ask(&fx, site("Invoices")).unwrap().agent_urn, INVOICES);
    for n in 0..6 {
        let urn = format!("urn:vam:agent:local.vam.dev/ada/invoices-{n}");
        draft(&fx, "ada", &urn, "invoices", closed());
    }
    let text = refusal(&fx, site("Invoices"));
    assert!(text.starts_with("propose_change: More than one agent has this name. Give the id: "));
    assert_eq!(text.matches("urn:vam:agent:local.vam.dev/ada/").count(), 5);
    assert!(!text.contains("/ben/"));
    assert_eq!(ask(&fx, site(INVOICES)).unwrap().agent_urn, INVOICES);
}

#[test]
fn a_hidden_agent_is_like_a_missing_one() {
    let fx = with_invoices();
    let hidden = "urn:vam:agent:local.vam.dev/ben/secret-plans";
    draft(&fx, "ben", hidden, "Secret plans", closed());
    let missing = "urn:vam:agent:local.vam.dev/ben/nothing";
    for given in [hidden, missing, "Secret plans"] {
        assert_eq!(refusal(&fx, site(given)), NOT_FOUND, "{given}");
    }
    // Released, so the person can see it: its id says why, its name still says nothing.
    let version = vam_spec::v1::Version {
        major: 1,
        ..Default::default()
    };
    fx.store.release_agent(hidden, &version).unwrap();
    assert_eq!(refusal(&fx, site(hidden)), NOT_THEIRS);
    assert_eq!(refusal(&fx, site("Secret plans")), NOT_FOUND);
    // One that the person can see, and must ask for before they may use it.
    sql(
        &fx,
        &format!("INSERT INTO agent_access_policy (urn, visibility, access_mode, updated_by, updated_at) VALUES ('{hidden}', 'org', 'approval', 'ben', 1)"),
    );
    assert!(matches!(
        fx.store.get_agent_visible(hidden, "ada", false),
        Err(OrchestratorError::AgentAccessRequired { .. })
    ));
    assert_eq!(refusal(&fx, site(hidden)), NOT_THEIRS);
    // One from the marketplace, also when the draft row is the person's.
    sql(
        &fx,
        &format!("UPDATE agents SET catalog_tier = 'marketplace' WHERE urn = '{INVOICES}'"),
    );
    assert_eq!(refusal(&fx, site(INVOICES)), NOT_THEIRS);
}

#[test]
fn an_assistant_never_changes_itself() {
    let fx = with_invoices();
    for given in [AGENT, "Outbox agent", "outbox AGENT"] {
        assert_eq!(refusal(&fx, site(given)), NOT_YOURSELF, "{given}");
    }
    // Also when the person owns it.
    sql(
        &fx,
        &format!("UPDATE agents SET owner_user_id = 'ada' WHERE urn = '{AGENT}'"),
    );
    for given in [AGENT, "Outbox agent"] {
        assert_eq!(refusal(&fx, site(given)), NOT_YOURSELF, "{given}");
    }
    // Another own agent with the same name is meant, never the assistant.
    draft(&fx, "ada", INVOICES, "Outbox agent", closed());
    let checked = ask(&fx, site("Outbox agent")).unwrap();
    assert_eq!(checked.agent_urn, INVOICES);
    assert_eq!(
        checked.planned.card["title"],
        format!("Allow your agent Outbox agent (invoices) to reach {SITE}")
    );
}

// ---- checking a proposal ----------------------------------------------------------------------

#[test]
fn an_agents_website_is_one_exact_public_name() {
    let fx = with_invoices();
    let checked = ask(
        &fx,
        with(site(INVOICES), "target", json!("API.Vendor.Example.")),
    )
    .unwrap();
    assert_eq!(checked.planned.target, SITE);
    assert_eq!(checked.planned.card["target"], SITE);
    for bad in [
        "https://api.vendor.example",
        "api.vendor.example/v1",
        "api.vendor.example:8443",
        "*.vendor.example",
        "93.184.216.34",
        "localhost",
        "internet:*",
        "a.example, b.example",
    ] {
        let args = with(site(INVOICES), "target", json!(bad));
        assert_eq!(refusal(&fx, args), ONE_WEBSITE, "{bad}");
    }
}

#[test]
fn only_a_listed_tool_can_be_allowed() {
    let fx = with_invoices();
    crate::connectors::tests::set_enabled(&fx.store, true);
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    for (given, full) in [
        ("run", "builtin:run"),
        ("builtin:run", "builtin:run"),
        ("list_issues", "mcp:mcp.linear.app/mcp/list_issues"),
        ("linear__list_issues", "mcp:mcp.linear.app/mcp/list_issues"),
        (
            "mcp:https://MCP.linear.app:443/mcp/list_issues",
            "mcp:mcp.linear.app/mcp/list_issues",
        ),
    ] {
        let planned = ask(&fx, tool(INVOICES, given)).unwrap().planned;
        assert_eq!(planned.target, full, "{given}");
    }
    for bad in [
        "nothing",
        "tools:*",
        "mcp:mcp.linear.app/mcp/*",
        "*",
        SITE,
        // VAM's own, which a rule switches on.
        "propose_change",
        "builtin:propose_change",
        "delegate",
        "ask_person",
        "page_publish",
        "post_message",
        "read_threads",
    ] {
        let text = refusal(&fx, tool(INVOICES, bad));
        assert!(text.starts_with(NO_SUCH_TOOL), "{bad}: {text}");
    }
}

#[test]
fn a_wrong_tool_name_gets_close_ones() {
    let fx = with_invoices();
    let text = refusal(&fx, tool(INVOICES, "File-reader"));
    assert_eq!(
        text,
        format!("{NO_SUCH_TOOL} Did you mean: builtin:read_file, builtin:write_file, builtin:edit_file, builtin:delete_file")
    );
    // The kind of a tool and a short word are not a likeness.
    for given in ["builtin:zebra", "to_do", "zebra"] {
        let text = refusal(&fx, tool(INVOICES, given));
        assert!(text.contains("Ask the person for its name"), "{text}");
    }
}

/// What `rules` decide about `SITE` or `run`, as a refusal or the card's effect.
fn verdict(fx: &Fx, args: Value, permissions: AgentPermissions) -> String {
    draft(fx, "ada", INVOICES, "Invoices", permissions);
    match ask(fx, args) {
        Ok(checked) => checked.planned.card["effect"].as_str().unwrap().to_string(),
        Err(text) => text,
    }
}

#[test]
fn only_the_general_rule_can_be_overruled() {
    let fx = with_invoices();
    // Websites.
    let hosts = |default, rules: Rules| {
        let given = permissions(ToolDefault::Deny, &[], default, rules);
        verdict(&fx, site(INVOICES), given)
    };
    let yes = "In its draft it can't reach this website.";
    assert!(hosts(HostDefault::Deny, &[]).starts_with(yes));
    assert!(hosts(HostDefault::Allow, &[("internet:*", Deny)]).starts_with(yes));
    assert!(hosts(HostDefault::Deny, &[("other.example", Deny)]).starts_with(yes));
    for rules in [
        [(SITE, Deny)],
        [("*.vendor.example", Deny)],
        [("*.example", Deny)],
    ] {
        assert_eq!(hosts(HostDefault::Deny, &rules), ANOTHER_RULE, "{rules:?}");
        assert_eq!(hosts(HostDefault::Allow, &rules), ANOTHER_RULE, "{rules:?}");
    }
    assert_eq!(hosts(HostDefault::Allow, &[]), ALLOWED_ALREADY);
    for rule in [SITE, "*.vendor.example", "internet:*"] {
        assert_eq!(hosts(HostDefault::Deny, &[(rule, Allow)]), ALLOWED_ALREADY);
    }
    // Tools.
    let tools = |default, rules: Rules| {
        let given = permissions(default, rules, HostDefault::Deny, &[]);
        verdict(&fx, tool(INVOICES, "run"), given)
    };
    let may_not = "In its draft it may not use this tool. After this it uses it without asking,";
    let asks = "In its draft it asks first. After this it uses it without asking,";
    assert!(tools(ToolDefault::Deny, &[]).starts_with(may_not));
    assert!(tools(ToolDefault::Ask, &[]).starts_with(asks));
    assert!(tools(ToolDefault::Allow, &[("tools:*", Deny)]).starts_with(may_not));
    assert!(tools(ToolDefault::Allow, &[("tools:*", Ask)]).starts_with(asks));
    for decision in [Deny, Ask, AskEveryTime] {
        for default in [ToolDefault::Deny, ToolDefault::Ask, ToolDefault::Allow] {
            let rules = [("builtin:run", decision)];
            assert_eq!(tools(default, &rules), ANOTHER_RULE, "{decision:?}");
        }
    }
    assert_eq!(tools(ToolDefault::Allow, &[]), ALLOWED_ALREADY);
    let rules = [("builtin:run", Allow), ("tools:*", Deny)];
    assert_eq!(tools(ToolDefault::Deny, &rules), ALLOWED_ALREADY);
    // All tools of one server are a narrower rule too.
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    let given = permissions(
        ToolDefault::Deny,
        &[("mcp:mcp.linear.app/mcp/*", Deny)],
        HostDefault::Deny,
        &[],
    );
    assert_eq!(
        verdict(&fx, tool(INVOICES, "list_issues"), given),
        ANOTHER_RULE
    );
}

#[test]
fn an_always_deny_of_the_person_is_not_undone() {
    let fx = with_invoices();
    let asks = permissions(ToolDefault::Ask, &[], HostDefault::Deny, &[]);
    draft(&fx, "ada", INVOICES, "Invoices", asks.clone());
    let id = park(&fx, tool(INVOICES, "run"));
    for row in [
        format!("INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, created_via, created_at, last_active_at) VALUES ('sp_inv', 'ada', '{INVOICES}', 'Invoices', 0, 'run', 1, 1)"),
        "INSERT INTO tool_choices (choice_id, space_id, run_id, target, decision, created_at, approval_id) VALUES ('chc_1', 'sp_inv', '', 'builtin:run', 'deny', 1, 'apr')".to_string(),
    ] {
        sql(&fx, &row);
    }
    // On a card that waits, in the write after a yes, and for a new request.
    assert_eq!(check(&fx, &id), Err(CHANGED.to_string()));
    assert_eq!(settle(&fx, &id, "approve")["outcome"], "failed");
    assert_eq!(saved(&fx, INVOICES), asks);
    assert_eq!(refusal(&fx, tool(INVOICES, "run")), ANOTHER_RULE);
    // It is about this tool only, and an "Always allow" is no rule against anything.
    assert!(ask(&fx, tool(INVOICES, "glob")).is_ok());
    sql(&fx, "UPDATE tool_choices SET decision = 'allow'");
    assert!(ask(&fx, tool(INVOICES, "run")).is_ok());
}

#[test]
fn a_hand_written_policy_keeps_its_tools() {
    let fx = with_invoices();
    let mut given = closed();
    given.advanced = vec![vam_spec::v1::ResourceRef {
        resource_id: Some(vam_spec::v1::ResourceId {
            urn: "urn:vam:policy:local.vam.dev/ada/no-shell".into(),
        }),
        version: Some(vam_spec::v1::Version {
            major: 1,
            ..Default::default()
        }),
        ..Default::default()
    }];
    draft(&fx, "ada", INVOICES, "Invoices", given);
    assert_eq!(refusal(&fx, tool(INVOICES, "run")), ANOTHER_RULE);
    // Such a policy is about tools. A website is decided by the rules alone.
    assert!(ask(&fx, site(INVOICES)).is_ok());
}

#[test]
fn a_change_without_effect_is_refused() {
    let fx = with_invoices();
    // The connection itself asks before `save_issue`, whatever the agent's rules say.
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    let asked = |default, rules: Rules| {
        let given = permissions(default, rules, HostDefault::Deny, &[]);
        verdict(&fx, tool(INVOICES, "save_issue"), given)
    };
    assert_eq!(asked(ToolDefault::Ask, &[]), ANOTHER_RULE);
    assert_eq!(asked(ToolDefault::Allow, &[]), ANOTHER_RULE);
    let rules = [("mcp:mcp.linear.app/mcp/save_issue", Allow)];
    assert_eq!(asked(ToolDefault::Deny, &rules), ANOTHER_RULE);
    // From "may not" to "asks first" is a change.
    let effect = asked(ToolDefault::Deny, &[]);
    assert!(
        effect.starts_with(
            "In its draft it may not use this tool. After this it asks first, in every chat"
        ),
        "{effect}"
    );
    // The older kind of rules isn't touched.
    let mut spec = fx.store.get_agent(AGENT).unwrap();
    let urn = "urn:vam:agent:local.vam.dev/ada/older";
    spec.resource_id = Some(vam_spec::v1::ResourceId { urn: urn.into() });
    spec.permissions = None;
    spec.capability_policy = Some(vam_spec::v1::CapabilityPolicyRef::default());
    fx.store
        .publish_agent_draft_with_owner(&spec, "ada")
        .unwrap();
    assert_eq!(refusal(&fx, site(urn)), OLDER_RULES);
}

#[test]
fn an_allow_chore_shares_the_run_limit() {
    let fx = with_invoices();
    let secret = json!({"change": "SET_SECRET", "target": "one", "website": SITE});
    park_only(&fx, secret.clone());
    for name in ["run", "glob"] {
        park_only(&fx, tool(INVOICES, name));
    }
    assert!(refusal(&fx, site(INVOICES)).contains("rate limited"));
    assert!(refusal(&fx, with(secret, "target", json!("two"))).contains("rate limited"));
    // It isn't one of the day's requests to admins.
    sql(&fx, "UPDATE change_proposals SET change = 'ALLOW_HOST'");
    assert_eq!(fx.store.host_asks_sent("ada", INVOICES, 1_000).unwrap(), 0);
}

#[test]
fn a_refusal_counts_for_one_agent() {
    let fx = with_invoices();
    let other = "urn:vam:agent:local.vam.dev/ada/letters";
    draft(&fx, "ada", other, "Letters", closed());
    let id = park_only(&fx, site(INVOICES));
    assert!(refusal(&fx, site(INVOICES)).contains("already waiting"));
    assert!(ask(&fx, site(other)).is_ok());
    settle(&fx, &id, "deny");
    let decided = row(&fx, &id).decided_at.unwrap();
    let text = ask_at(&fx, site(INVOICES), decided + 60).err().unwrap();
    assert!(text.contains("refused this change"), "{text}");
    assert!(ask_at(&fx, site(other), decided + 60).is_ok());
    assert!(ask_at(&fx, site(INVOICES), decided + 25 * 3600).is_ok());
    // A request for the assistant's own task isn't blocked by it either.
    let facts = crate::change_proposal::run_facts(&fx.store, &fx.run);
    let own = fx
        .store
        .check_proposal_limits(&fx.run, &facts, "ALLOW_HOST", SITE, "", decided + 60);
    assert!(own.is_ok());
}

// ---- the card --------------------------------------------------------------------------------------

#[test]
fn an_allow_card_says_before_and_after() {
    let fx = with_invoices();
    let note = words_note(&crate::whose_words::check_session(&fx.store, SESSION));
    let after_words = "in every chat and schedule and for everyone who uses the agent";
    let mut expected = json!({
        "change": "ALLOW_HOST",
        "title": format!("Allow your agent Invoices to reach {SITE}"),
        "target": SITE,
        "risk": "high",
        "effect": format!("In its draft it can't reach this website. After this it can, {after_words}, also with keys that are saved for this website. It works after the agent is released."),
        "form": "none",
        "agentName": "Outbox agent",
        "reason": "Your statements are there",
    });
    if !note.is_empty() {
        expected["wordsNote"] = json!(note);
    }
    let card = card_of(&fx, site(INVOICES));
    assert_eq!(card, expected);
    assert!(vam_spec::jig::check_data("vam.change_proposal", &card).is_ok());

    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    let card = card_of(&fx, tool(INVOICES, "list_issues"));
    assert_eq!(
        card["title"],
        "Allow your agent Invoices to use the tool list_issues"
    );
    assert_eq!(card["target"], "mcp:mcp.linear.app/mcp/list_issues");
    assert_eq!(card["risk"], "medium");
    assert_eq!(
        card["effect"],
        format!("In its draft it may not use this tool. After this it uses it without asking, {after_words}. It works after the agent is released.")
    );
    assert!(card.get("reason").is_none());
    // Someone else's words: a colleague's message in the chat (the unit test
    // `the_card_says_whose_words` has every line).
    assert_eq!(
        words_note(&crate::whose_words::Verdict::Paused(
            crate::whose_words::Cause::Colleague
        )),
        "A colleague's words are in this chat."
    );
}

#[test]
fn a_name_is_one_plain_line_and_a_card_always_fits() {
    let fx = with_invoices();
    let label = "x".repeat(63);
    let long = format!("{label}.{label}.{label}.example.com");
    let name = format!("In\u{202E}voices\n{}", "y".repeat(200));
    draft(&fx, "ada", INVOICES, &name, closed());
    let card = card_of(&fx, with(site(INVOICES), "target", json!(long)));
    let title = card["title"].as_str().unwrap();
    assert!(title.starts_with("Allow your agent Invoicesyyy"), "{title}");
    assert!(!title.contains(&"y".repeat(73)), "at most 80 characters");
    assert!(vam_spec::jig::check_data("vam.change_proposal", &card).is_ok());
    assert_eq!(card["target"], long);
    let title = title_of_length(400);
    assert_eq!(title.chars().count(), MAX_TITLE);
}

fn title_of_length(n: usize) -> String {
    title("reach", "ALLOW_HOST", &"x".repeat(n), "Invoices")
}

#[test]
fn two_agents_with_one_name_are_told_apart() {
    let fx = with_invoices();
    let other = "urn:vam:agent:local.vam.dev/ada/invoices-2";
    draft(&fx, "ada", other, "INVOICES", closed());
    let title = |urn: &str| card_of(&fx, site(urn))["title"].clone();
    assert_eq!(
        title(other),
        format!("Allow your agent INVOICES (invoices-2) to reach {SITE}")
    );
    assert_eq!(
        title(INVOICES),
        format!("Allow your agent Invoices (invoices) to reach {SITE}")
    );
    // Without a name that can be shown, the id stands alone.
    draft(&fx, "ada", other, "\u{200B}", closed());
    assert_eq!(
        title(other),
        format!("Allow your agent invoices-2 to reach {SITE}")
    );
}

#[test]
fn an_allow_row_names_its_agent() {
    let fx = with_invoices();
    let host = park_only(&fx, site(INVOICES));
    let tool = park_only(&fx, tool(INVOICES, "run"));
    for (id, title) in [
        (&host, format!("Allow your agent invoices to reach {SITE}")),
        (
            &tool,
            "Allow your agent invoices to use the tool run".into(),
        ),
    ] {
        let shown = crate::api::change_requests::row_json(&row(&fx, id));
        assert_eq!(shown["card"]["title"], title);
        assert_eq!(shown["agentUrn"], INVOICES);
        assert_eq!(shown["proposedBy"], AGENT);
        for field in ["website", "forWhom"] {
            assert_eq!(shown[field], "", "{field}");
        }
    }
    assert_eq!(fx.store.list_my_changes("ada", None).unwrap().len(), 2);
    // Nobody else ever has it: not before the answer, and not after any.
    let alone = || {
        assert!(fx.store.list_queued_changes(None, None).unwrap().is_empty());
        for user in ["ben", "olga"] {
            assert!(fx.store.list_my_changes(user, None).unwrap().is_empty());
        }
    };
    alone();
    settle(&fx, &host, "approve");
    settle(&fx, &tool, "deny");
    alone();
}

// ---- confirming ------------------------------------------------------------------------------------

#[test]
fn confirm_checks_the_agent_again() {
    let site_closed = |rules: Rules| permissions(ToolDefault::Deny, &[], HostDefault::Deny, rules);
    let fx = with_invoices();
    let id = park(&fx, site(INVOICES));
    let id = id.as_str();
    assert_eq!(check(&fx, id), Ok(()));
    let again = |fx: &Fx| {
        assert_eq!(check(fx, id), Err(CHANGED.to_string()));
        draft(fx, "ada", INVOICES, "Invoices", closed());
        assert_eq!(check(fx, id), Ok(()));
    };
    // A rule against it, a new name, and another agent with this name.
    for rules in [[(SITE, Deny)], [("*.vendor.example", Deny)]] {
        draft(&fx, "ada", INVOICES, "Invoices", site_closed(&rules));
        again(&fx);
    }
    draft(&fx, "ada", INVOICES, "Bills", closed());
    again(&fx);
    let twin = "urn:vam:agent:local.vam.dev/ada/twin";
    draft(&fx, "ada", twin, "Invoices", closed());
    assert_eq!(check(&fx, id), Err(CHANGED.to_string()));
    draft(&fx, "ada", twin, "Twin", closed());
    // Another change of the draft is none of the card's business.
    let more = permissions(
        ToolDefault::Ask,
        &[("builtin:run", Deny)],
        HostDefault::Deny,
        &[("other.example", Allow)],
    );
    draft(&fx, "ada", INVOICES, "Invoices", more);
    assert_eq!(check(&fx, id), Ok(()));
    // It is allowed by now: the yes counts, and nothing is written.
    draft(
        &fx,
        "ada",
        INVOICES,
        "Invoices",
        site_closed(&[("*.vendor.example", Allow)]),
    );
    assert_eq!(check(&fx, id), Ok(()));
    let before = saved(&fx, INVOICES);
    let told = settle(&fx, id, "approve");
    assert_eq!(told["outcome"], "applied");
    let note = told["note"].as_str().unwrap();
    assert!(note.contains("allows this already"), "{note}");
    assert_eq!(saved(&fx, INVOICES), before);

    // The tool is gone, or asks now where it was refused.
    let fx = with_invoices();
    crate::connectors::tests::connect_linear(&fx.store, "ada", "https://mcp.linear.app/mcp");
    let id = park(&fx, tool(INVOICES, "list_issues"));
    assert_eq!(check(&fx, &id), Ok(()));
    let asks = permissions(ToolDefault::Ask, &[], HostDefault::Deny, &[]);
    draft(&fx, "ada", INVOICES, "Invoices", asks);
    assert_eq!(check(&fx, &id), Err(CHANGED.to_string()));
    draft(&fx, "ada", INVOICES, "Invoices", closed());
    sql(&fx, "DELETE FROM mcp_connections");
    assert_eq!(check(&fx, &id), Err(CHANGED.to_string()));

    // The draft is someone else's now, from the marketplace, or gone.
    for change in [
        "UPDATE agents SET owner_user_id = 'ben' WHERE urn = '{}'",
        "UPDATE agents SET catalog_tier = 'marketplace' WHERE urn = '{}'",
        "DELETE FROM agents WHERE urn = '{}'",
    ] {
        let fx = with_invoices();
        let id = park(&fx, site(INVOICES));
        sql(&fx, &change.replace("{}", INVOICES));
        assert_eq!(check(&fx, &id), Err(GONE.to_string()), "{change}");
    }

    // Through the route's own path: 409, no decision, an open card.
    let fx = with_invoices();
    let id = park(&fx, site(INVOICES));
    let refused = decide(&fx, &id, "ada", |caller, _| caller.can_write_drafts = false);
    assert!(
        matches!(&refused, OrchestratorError::Conflict(m) if m == NO_RIGHT),
        "{refused:?}"
    );
    still_open(&fx, &id);
    draft(
        &fx,
        "ada",
        INVOICES,
        "Invoices",
        site_closed(&[(SITE, Deny)]),
    );
    let refused = decide(&fx, &id, "ada", |caller, _| caller.can_write_drafts = true);
    assert!(
        matches!(&refused, OrchestratorError::Conflict(m) if m == CHANGED),
        "{refused:?}"
    );
    still_open(&fx, &id);
    // Nobody else learns that.
    let stranger = decide(&fx, &id, "ben", |caller, _| caller.can_write_drafts = true);
    assert!(
        !matches!(stranger, OrchestratorError::Conflict(_)),
        "{stranger:?}"
    );
    assert!(!stranger.to_string().contains("agent has changed"));
    // Another assistant is chosen meanwhile.
    fx.store.set_node_primary_agent(None).unwrap();
    assert!(check(&fx, &id).unwrap_err().contains("your assistant"));
}

#[test]
fn one_rule_is_written_and_nothing_else() {
    let fx = with_invoices();
    let version = vam_spec::v1::Version {
        major: 1,
        ..Default::default()
    };
    let before = permissions(
        ToolDefault::Ask,
        &[("builtin:run", Deny)],
        HostDefault::Deny,
        &[("other.example", Allow)],
    );
    draft(&fx, "ada", INVOICES, "Invoices", before.clone());
    fx.store.release_agent(INVOICES, &version).unwrap();
    let released = || fx.store.get_agent_at_version(INVOICES, &version).unwrap();
    let was = released();

    let id = park(&fx, site(INVOICES));
    let told = settle(&fx, &id, "approve");
    assert_eq!(told["outcome"], "applied");
    let note = told["note"].as_str().unwrap();
    for part in [
        "agent Invoices",
        "in the draft",
        "released",
        "only a person",
        "without it",
    ] {
        assert!(note.contains(part), "{part}: {note}");
    }
    let mut after = before;
    after
        .internet
        .as_mut()
        .unwrap()
        .rules
        .push(allow_rule(SITE));
    assert_eq!(saved(&fx, INVOICES), after);
    assert_eq!(released(), was);
    let row = row(&fx, &id);
    assert_eq!(
        (&*row.state, &*row.routed_to, &*row.decided_by),
        ("approved", "self", "ada")
    );
    // The assistant's own rules are as they were, and no session may reach the website now.
    assert!(!fx.store.session_has_task_allow(SESSION, SITE));
    assert!(!super::super::needs_fresh_machine(&fx.store, &id));

    // A tool, by its full name.
    let fx = with_invoices();
    let id = park(&fx, tool(INVOICES, "run"));
    settle(&fx, &id, "approve");
    let mut after = closed();
    after
        .tools
        .as_mut()
        .unwrap()
        .rules
        .push(allow_rule("builtin:run"));
    assert_eq!(saved(&fx, INVOICES), after);
}

#[test]
fn a_rule_saved_in_between_wins() {
    let fx = with_invoices();
    let against = permissions(ToolDefault::Deny, &[], HostDefault::Deny, &[(SITE, Deny)]);
    let other = permissions(ToolDefault::Ask, &[], HostDefault::Deny, &[]);
    // Someone saves the draft after it was looked at and before it is written.
    let saves = |given: AgentPermissions| {
        let looks = std::cell::Cell::new(0);
        let written = add_rule_if(&fx.store, INVOICES, "ada", |spec| {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                draft(&fx, "ada", INVOICES, "Invoices", given.clone());
            }
            let now = spec.permissions.clone().unwrap();
            match judge_host(&now, SITE)? {
                Judged::Changes { .. } => Ok(Some(allow_rule(SITE))),
                _ => Err(OrchestratorError::Conflict("changed".into())),
            }
        });
        assert_eq!(looks.get(), 2);
        written
    };
    assert!(saves(against.clone()).is_err());
    assert_eq!(saved(&fx, INVOICES), against);
    // Another change of the draft is kept beside the new rule.
    draft(&fx, "ada", INVOICES, "Invoices", closed());
    assert!(matches!(saves(other.clone()), Ok(true)));
    let mut both = other;
    both.internet.as_mut().unwrap().rules.push(allow_rule(SITE));
    assert_eq!(saved(&fx, INVOICES), both);

    // The person's yes was counted, and then a rule against it came.
    draft(&fx, "ada", INVOICES, "Invoices", closed());
    let id = park(&fx, site(INVOICES));
    draft(&fx, "ada", INVOICES, "Invoices", against.clone());
    assert_eq!(settle(&fx, &id, "approve")["outcome"], "failed");
    assert_eq!(saved(&fx, INVOICES), against);
    assert_eq!(row(&fx, &id).state, "failed");
}

#[test]
fn a_failed_write_is_not_applied() {
    let fx = with_invoices();
    let id = park(&fx, site(INVOICES));
    sql(
        &fx,
        "CREATE TRIGGER no_writes BEFORE UPDATE ON agents BEGIN SELECT RAISE(FAIL, 'full'); END",
    );
    let told = settle(&fx, &id, "approve");
    assert_eq!(told["outcome"], "failed");
    assert!(told["note"]
        .as_str()
        .unwrap()
        .contains("nothing was changed"));
    assert_eq!(saved(&fx, INVOICES), closed());
    let row = row(&fx, &id);
    assert_eq!((&*row.state, &*row.routed_to), ("failed", "self"));
    assert!(fx.store.list_queued_changes(None, None).unwrap().is_empty());
}

#[test]
fn a_closed_allow_card_writes_nothing() {
    // Out of time, and the run was stopped: a late yes finds a closed card.
    for close in [
        "UPDATE approvals SET decision = 'EXPIRED', decision_revision = decision_revision + 1",
        "UPDATE approvals SET decision = 'CANCELLED', decision_revision = decision_revision + 1",
    ] {
        let fx = with_invoices();
        let id = park(&fx, site(INVOICES));
        sql(&fx, close);
        decide(&fx, &id, "ada", |caller, _| caller.can_write_drafts = true);
        assert_eq!(saved(&fx, INVOICES), closed(), "{close}");
        assert_ne!(row(&fx, &id).state, "approved");
        // It no longer counts as waiting.
        assert!(ask(&fx, site(INVOICES)).is_ok());
    }
    let fx = with_invoices();
    let id = park(&fx, site(INVOICES));
    assert_eq!(settle(&fx, &id, "deny")["outcome"], "refused");
    assert_eq!(saved(&fx, INVOICES), closed());
}

// ---- records ----------------------------------------------------------------------------------------

#[test]
fn an_allow_chore_is_in_the_receipt() {
    for (answer, break_it, result) in [
        ("approve", false, "applied"),
        ("deny", false, "refused"),
        ("approve", true, "failed"),
    ] {
        let fx = with_invoices();
        let id = park(&fx, site(INVOICES));
        assert!(receipt_lines(&fx.store, &fx.run).unwrap().is_empty());
        if break_it {
            let against = permissions(ToolDefault::Deny, &[], HostDefault::Deny, &[(SITE, Deny)]);
            draft(&fx, "ada", INVOICES, "Invoices", against);
        }
        settle(&fx, &id, answer);
        assert_eq!(
            json!(receipt_lines(&fx.store, &fx.run).unwrap()),
            json!([{"change": "ALLOW_HOST", "target": SITE, "decidedBy": "ada", "result": result}])
        );
    }
}
