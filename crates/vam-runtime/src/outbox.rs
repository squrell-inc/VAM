//! The outbox tools `post_message` and `show` (AR-3.9).
//!
//! The model posts a short progress message or a built-in card. Each call goes
//! through the same gates as every builtin: the argument check, then the PEP
//! intent (which returns a capability token for exactly these arguments), then
//! the port-52 method `PostOutbox`. The host checks the lease, the token, the
//! jig and the data again and answers with the tool result, so a guest that
//! skips the intent, or sends other data than it was authorized for, is refused.
//!
//! `show` is offered only when the run's harness has `human.jig` on.

use crate::call_failure::Answer;
use prost_types::value::Kind;
use prost_types::Struct;
use vam_spec::outbox::{
    is_outbox_tool, parks_for_answer, AGENT_INPUT, ASK_USER_TOOL, CHORES_INPUT, CHORE_RULE_CHANGES,
    MAX_CARD_DATA_BYTES, MAX_PROPOSAL_REASON_CHARS, MAX_TEXT_BYTES, ONLY_OWN_ASSISTANT, POSTED,
    POST_MESSAGE_TOOL, PROPOSE_CHANGES, PROPOSE_CHANGE_TOOL, SECRET_INPUTS, SHOW_JIGS, SHOW_TOOL,
};
use vam_spec::v1::{ExecutionLease, OutboxKind, PostOutboxRequest, SignedEnvelope, ToolSpec};

use crate::pep::PostOutboxOutcome;

pub use vam_spec::outbox::tool_digest;

fn spec(name: &str, description: String, schema: &str) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description,
        input_schema_json: schema.to_string(),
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

/// A filled `vam.question` card for `ask_user`'s description.
const ASK_EXAMPLE: &str =
    r#"{"question":"Which folder should I tidy?","context":"Both hold old files."}"#;

/// The input schema of the built-in jig `jig`, compact.
fn jig_schema_text(jig: &str) -> String {
    vam_spec::jig::builtin(jig)
        .map(|b| b.input_schema().to_string())
        .unwrap_or_default()
}

/// The schema the guest checks a call against. The card inside `data` is left to vamd,
/// so the agent reads one wording for every wrong card (AA-R401).
pub(crate) fn call_schema(tool_name: &str) -> Option<String> {
    let spec = tool_specs().into_iter().find(|s| s.name == tool_name)?;
    let mut schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).ok()?;
    if let Some(data) = schema.pointer_mut("/properties/data") {
        *data = serde_json::json!({"type": "object"});
    }
    Some(schema.to_string())
}

/// Both outbox tool specs. `show` is dropped by [`allowed_for`] unless the run
/// turned `human.jig` on.
pub fn tool_specs() -> Vec<ToolSpec> {
    let jigs: Vec<String> = SHOW_JIGS
        .iter()
        .map(|jig| format!("{jig} with data {}", jig_schema_text(jig)))
        .collect();
    let enum_list = SHOW_JIGS
        .iter()
        .map(|j| format!("\"{j}\""))
        .collect::<Vec<_>>()
        .join(",");
    vec![
        spec(
            POST_MESSAGE_TOOL,
            crate::tool_words::full(POST_MESSAGE_TOOL, &[], &[]),
            r#"{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}"#,
        ),
        spec(
            SHOW_TOOL,
            format!(
                "Show the user a card. `jig` names a built-in card and `data` fills it; the host \
                 checks the data before anything is shown, and strings are shown as plain text. \
                 A later show with the same card_id in `data` updates that card in place. \
                 Cards: {}.",
                jigs.join("; ")
            ),
            &format!(
                r#"{{"type":"object","properties":{{"jig":{{"type":"string","enum":[{enum_list}]}},"data":{{"type":"object"}}}},"required":["jig","data"]}}"#
            ),
        ),
        spec(
            ASK_USER_TOOL,
            format!(
                "Ask the user a question and wait for the answer. Use jig \"vam.question\". `data` is \
                 the question itself, for example {ASK_EXAMPLE}. The task pauses until the user answers; the answer comes back as \
                 {{\"answer\": \"...\"}}. When `choices` is given the answer is one of them. \
                 Write short plain words, with enough `context` to decide without reading the \
                 chat. For a decision give 2 to 4 `options`, each with what happens; if you have \
                 a view, name it in `recommended` with `recommendedReason`. With `options` the \
                 user may answer in their own words: follow them. The user may also skip. \
                 Ask only when you cannot go on without the user, or before a risky step."
            ),
            &format!(
                r#"{{"type":"object","properties":{{"jig":{{"type":"string","enum":["vam.question"]}},"data":{}}},"required":["jig","data"]}}"#,
                jig_schema_text("vam.question")
            ),
        ),
        propose_change_spec(current_chores()),
    ]
}

/// Whether this task may ask for a secret or an account (CH-R100). The host writes it and checks
/// every call again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Chores {
    pub offered: bool,
    /// `human.proposeChange` is on too, so every change may be named.
    pub switch_on: bool,
}

static CHORES: std::sync::RwLock<Chores> = std::sync::RwLock::new(Chores {
    offered: false,
    switch_on: false,
});

/// Reads the host's input. Anything but `"true"` is no.
pub fn chores_from_inputs(inputs: Option<&Struct>, switch_on: bool) -> Chores {
    let offered = inputs.and_then(|s| string_arg(s, CHORES_INPUT)).as_deref() == Some("true");
    Chores { offered, switch_on }
}

/// Remember for the task's tool schema and argument check.
pub fn set_chores(chores: Chores) {
    if let Ok(mut slot) = CHORES.write() {
        *slot = chores;
    }
}

fn current_chores() -> Chores {
    CHORES.read().map(|c| *c).unwrap_or_default()
}

fn quoted(names: &[&str]) -> String {
    names
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(",")
}

fn propose_change_spec(chores: Chores) -> ToolSpec {
    if chores.offered {
        return chores_spec(chores.switch_on);
    }
    spec(
        PROPOSE_CHANGE_TOOL,
        format!(
            "Propose one change that would let you finish, and wait for a person to decide. \
             `change` is one of {}; `target` is the connector id, secret binding, tool or \
             host the change is about; `reason` is at most {MAX_PROPOSAL_REASON_CHARS} \
             characters of plain text that the person sees labelled as your words. Nothing \
             changes unless a person approves, and the answer says what happened. Use it \
             for a tool, site, secret or connection that you need and don't have, or that \
             a refusal named, once per target.",
            PROPOSE_CHANGES.join(", ")
        ),
        &format!(
            r#"{{"type":"object","properties":{{"change":{{"type":"string","enum":[{}]}},"target":{{"type":"string"}},"reason":{{"type":"string"}}}},"required":["change","target"]}}"#,
            PROPOSE_CHANGES
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(",")
        ),
    )
}

/// The tool of a person's own assistant: it may fill in the form of a secret.
fn chores_spec(switch_on: bool) -> ToolSpec {
    let changes = if switch_on {
        PROPOSE_CHANGES
    } else {
        CHORE_RULE_CHANGES
    };
    spec(
        PROPOSE_CHANGE_TOOL,
        format!(
            "Ask the person for one thing you need, and wait until they have done it. `change` is \
             one of {}. SET_SECRET asks for a secret: `target` is a new short name such as \
             bank/api, `website` the one website it is for, such as api.bank.com, `forWhom` is \
             \"me\" (the person, the default) or \"everyone\" (their company), and `auth` says how \
             the website takes the key, when you know it. Never put a key in this call: the person \
             types it on the card. CONNECT_CONNECTOR asks for an account: `target` is the \
             connector's id. ALLOW_HOST asks to reach a website: `target` is its name. For \
             another agent of the person, ALLOW_HOST and ALLOW_TOOL take `agent`, its name or id: \
             `target` is then the website or the tool that this agent may use after its next \
             release. `reason` is at most {MAX_PROPOSAL_REASON_CHARS} characters of plain \
             text that the person sees labelled as your words. The answer says what happened, and \
             for a secret which header line to write.",
            changes.join(", ")
        ),
        &format!(
            r#"{{"type":"object","properties":{{"change":{{"type":"string","enum":[{}]}},"target":{{"type":"string"}},"reason":{{"type":"string"}},"website":{{"type":"string"}},"forWhom":{{"type":"string","enum":["me","everyone"]}},"auth":{{"type":"object","description":"{{type: bearer}}, {{type: header, headerName, prefix}} or {{type: basic, username}}"}},"agent":{{"type":"string","description":"only with ALLOW_HOST or ALLOW_TOOL: another agent of the person, by name or id"}}}},"required":["change","target"]}}"#,
            quoted(changes)
        ),
    )
}

/// The advertised allowlist for a run: `show` stays only with `human.jig` on, and
/// `propose_change` only with `human.proposeChange` on or for chores, `note_gap` only with `tools.noteGap` on,
/// and `choose_route` only with `loop.triage` on.
pub fn allowed_for(
    allowed: Vec<String>,
    human_jig: bool,
    propose_change: bool,
    triage: bool,
    note_gap: bool,
) -> Vec<String> {
    allowed
        .into_iter()
        .filter(|n| {
            (human_jig || n != SHOW_TOOL)
                && (propose_change || n != PROPOSE_CHANGE_TOOL)
                && (triage || n != vam_spec::triage::CHOOSE_ROUTE_TOOL)
                && (note_gap || n != crate::skills::NOTE_GAP_TOOL_NAME)
        })
        .collect()
}

fn custom(
    tool: &str,
    field: &str,
    expected: &str,
    got: &str,
    detail: &str,
) -> vam_spec::call_check::CallError {
    vam_spec::call_check::CallError::custom(tool, field, expected, got, detail)
}

/// The rules the schema subset cannot state: exactly the fields the host will
/// rebuild the intent's arguments from, and the size caps. A call that passes
/// here carries nothing the host would not recompute.
pub fn validate_args(
    tool: &str,
    args: &serde_json::Value,
) -> Result<(), vam_spec::call_check::CallError> {
    check_args(tool, args, current_chores())
}

fn check_args(
    tool: &str,
    args: &serde_json::Value,
    chores: Chores,
) -> Result<(), vam_spec::call_check::CallError> {
    let Some(map) = args.as_object() else {
        return Ok(());
    };
    if tool == PROPOSE_CHANGE_TOOL && !chores.offered {
        if let Some(input) = map
            .keys()
            .find(|k| SECRET_INPUTS.contains(&k.as_str()) || *k == AGENT_INPUT)
        {
            return Err(custom(
                tool,
                input,
                "only change and target and reason",
                "an unexpected field",
                ONLY_OWN_ASSISTANT,
            ));
        }
    }
    let allowed: &[&str] = if tool == SHOW_TOOL || tool == ASK_USER_TOOL {
        &["jig", "data"]
    } else if tool == PROPOSE_CHANGE_TOOL && chores.offered {
        &[
            "change",
            "target",
            "reason",
            "website",
            "forWhom",
            "auth",
            AGENT_INPUT,
        ]
    } else if tool == PROPOSE_CHANGE_TOOL {
        &["change", "target", "reason"]
    } else {
        &["text"]
    };
    if let Some(extra) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(custom(
            tool,
            extra,
            &format!("only {}", allowed.join(" and ")),
            "an unexpected field",
            &format!(
                "unexpected field '{extra}'. {tool} takes only {}.",
                allowed.join(" and ")
            ),
        ));
    }
    if tool == POST_MESSAGE_TOOL {
        if let Some(text) = map.get("text").and_then(|t| t.as_str()) {
            if text.len() > MAX_TEXT_BYTES {
                return Err(custom(
                    tool,
                    "text",
                    &format!("at most {MAX_TEXT_BYTES} bytes"),
                    &format!("{} bytes", text.len()),
                    &format!(
                        "text is {} bytes; the limit is {MAX_TEXT_BYTES}. Shorten it.",
                        text.len()
                    ),
                ));
            }
        }
    }
    if tool == PROPOSE_CHANGE_TOOL {
        let change = map.get("change").and_then(|c| c.as_str()).unwrap_or("");
        if !PROPOSE_CHANGES.contains(&change) {
            return Err(custom(
                tool,
                "change",
                &format!("one of {}", PROPOSE_CHANGES.join(", ")),
                change,
                &format!("change must be one of {}.", PROPOSE_CHANGES.join(", ")),
            ));
        }
        if map
            .get("target")
            .and_then(|t| t.as_str())
            .is_none_or(str::is_empty)
        {
            return Err(custom(
                tool,
                "target",
                "a non-empty string",
                "none",
                "target must name what the change is about.",
            ));
        }
        if let Some(reason) = map.get("reason").and_then(|r| r.as_str()) {
            let chars = reason.chars().count();
            if chars > MAX_PROPOSAL_REASON_CHARS {
                return Err(custom(
                    tool,
                    "reason",
                    &format!("at most {MAX_PROPOSAL_REASON_CHARS} characters"),
                    &format!("{chars} characters"),
                    &format!("reason is {chars} characters; the limit is {MAX_PROPOSAL_REASON_CHARS}. Shorten it."),
                ));
            }
        }
    }
    if tool == SHOW_TOOL || tool == ASK_USER_TOOL {
        if let Some(data) = map.get("data") {
            let size = data.to_string().len();
            if size > MAX_CARD_DATA_BYTES {
                return Err(custom(
                    tool,
                    "data",
                    &format!("at most {MAX_CARD_DATA_BYTES} bytes"),
                    &format!("{size} bytes"),
                    &format!(
                        "data is {size} bytes; the limit is {MAX_CARD_DATA_BYTES}. Send less."
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn string_arg(args: &Struct, key: &str) -> Option<String> {
    match args.fields.get(key).and_then(|v| v.kind.as_ref()) {
        Some(Kind::StringValue(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Build the `PostOutbox` request for an authorized call, or the typed tool
/// result when the arguments cannot be posted.
pub fn build_request(
    tool: &str,
    args: &Struct,
    token: &SignedEnvelope,
) -> Result<PostOutboxRequest, String> {
    let mut request = PostOutboxRequest {
        capability_token: Some(token.clone()),
        ..Default::default()
    };
    if tool == POST_MESSAGE_TOOL {
        let Some(text) = string_arg(args, "text") else {
            return Err(format!(
                "{}{tool}: text must be a string",
                vam_spec::call_check::INVALID_ARGS_PREFIX
            ));
        };
        request.kind = OutboxKind::Message as i32;
        request.text = text;
        return Ok(request);
    }
    let Some(jig) = string_arg(args, "jig") else {
        return Err(format!(
            "{}{tool}: jig must be a string",
            vam_spec::call_check::INVALID_ARGS_PREFIX
        ));
    };
    let Some(Kind::StructValue(data)) = args.fields.get("data").and_then(|v| v.kind.clone()) else {
        return Err(format!(
            "{}{tool}: data must be an object",
            vam_spec::call_check::INVALID_ARGS_PREFIX
        ));
    };
    request.kind = OutboxKind::Card as i32;
    request.jig = jig;
    request.data_json = vam_spec::harness::struct_to_json(&data).to_string();
    Ok(request)
}

/// Run an authorized outbox call and return the tool result for the model.
pub(crate) async fn execute(
    lease: &ExecutionLease,
    tool: &str,
    args: &Struct,
    token: Option<&SignedEnvelope>,
) -> Answer {
    if parks_for_answer(tool) {
        // The host turns the call into an approval and suspends the task; only a
        // resume carries the answer. Reaching here means nothing was asked.
        return format!("tool_error: {tool} could not ask the user").into();
    }
    let Some(token) = token else {
        return format!("tool_error: {tool} requires an authorized capability token").into();
    };
    let request = match build_request(tool, args, token) {
        Ok(request) => request,
        Err(message) => return message.into(),
    };
    answer(tool, crate::pep::post_outbox(lease, request).await)
}

/// What the model reads about its post (TU-R333).
fn answer(tool: &str, outcome: Result<PostOutboxOutcome, crate::RuntimeError>) -> Answer {
    match outcome {
        Ok(PostOutboxOutcome::Posted) => POSTED.to_string().into(),
        Ok(PostOutboxOutcome::Refused(message)) => message.into(),
        Ok(PostOutboxOutcome::Failed(error)) => {
            tracing::warn!(
                tool,
                code = error.code,
                "the post failed: {}",
                error.message
            );
            crate::call_failure::maybe_sent(tool)
        }
        Ok(PostOutboxOutcome::Unavailable) => {
            format!("tool_error: this host cannot post to the user yet; {tool} did nothing").into()
        }
        Err(err) => {
            tracing::warn!(tool, "the host did not answer the post: {err}");
            crate::call_failure::lost(tool)
        }
    }
}

pub fn is_tool(name: &str) -> bool {
    is_outbox_tool(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pep::test_support::{connect, shared_host};
    use serde_json::json;

    fn args(v: serde_json::Value) -> Struct {
        vam_spec::harness::json_to_struct(&v).unwrap()
    }

    #[test]
    fn specs_name_both_tools_and_list_the_jig_schema() {
        let specs = tool_specs();
        let names: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["post_message", "show", "ask_user", "propose_change"]
        );
        let show = &specs[1];
        assert!(show.description.contains("vam.progress"));
        assert!(
            show.description.contains("\"done\""),
            "{}",
            show.description
        );
        let schema: serde_json::Value = serde_json::from_str(&show.input_schema_json).unwrap();
        assert_eq!(schema["properties"]["jig"]["enum"], json!(["vam.progress"]));
        for spec in &specs {
            serde_json::from_str::<serde_json::Value>(&spec.input_schema_json).unwrap();
            assert_eq!(
                spec.side_effect,
                vam_spec::v1::SideEffectClass::ReadOnly as i32
            );
        }
    }

    #[test]
    fn show_is_dropped_unless_the_jig_switch_is_on() {
        let all = vec!["run".to_string(), "post_message".into(), "show".into()];
        assert_eq!(
            allowed_for(all.clone(), false, false, false, false),
            ["run", "post_message"]
        );
        assert_eq!(allowed_for(all.clone(), true, true, false, false), all);
    }

    #[test]
    fn extra_fields_and_oversize_values_are_typed_errors() {
        assert!(validate_args("post_message", &json!({"text": "hi"})).is_ok());
        let err = validate_args("post_message", &json!({"text": "hi", "x": 1})).unwrap_err();
        assert!(
            err.message()
                .starts_with("invalid arguments for post_message"),
            "{err}"
        );
        assert!(err.message().contains("'x'"));
        let long = "a".repeat(MAX_TEXT_BYTES + 1);
        let err = validate_args("post_message", &json!({"text": long})).unwrap_err();
        assert!(err.message().contains("4096"), "{err}");
        assert!(
            validate_args("post_message", &json!({"text": "a".repeat(MAX_TEXT_BYTES)})).is_ok()
        );
        assert!(validate_args("show", &json!({"jig": "vam.progress", "data": {}})).is_ok());
        let err = validate_args(
            "show",
            &json!({"jig": "vam.progress", "data": {}, "card": 1}),
        )
        .unwrap_err();
        assert!(err.message().contains("'card'"));
        let big =
            json!({"jig": "vam.progress", "data": {"label": "x".repeat(MAX_CARD_DATA_BYTES)}});
        assert!(validate_args("show", &big)
            .unwrap_err()
            .message()
            .contains("16384"));
    }

    #[test]
    fn requests_carry_the_token_and_the_data_the_intent_signed() {
        let token = SignedEnvelope {
            domain: "d".into(),
            ..Default::default()
        };
        let msg =
            build_request("post_message", &args(json!({"text": "Starting"})), &token).unwrap();
        assert_eq!(msg.kind, OutboxKind::Message as i32);
        assert_eq!(msg.text, "Starting");
        assert_eq!(msg.capability_token.as_ref().unwrap().domain, "d");

        let card_args =
            args(json!({"jig": "vam.progress", "data": {"label": "x", "done": 1, "total": 2.5}}));
        let card = build_request("show", &card_args, &token).unwrap();
        assert_eq!(card.kind, OutboxKind::Card as i32);
        assert_eq!(card.jig, "vam.progress");
        let sent: serde_json::Value = serde_json::from_str(&card.data_json).unwrap();
        assert_eq!(sent, json!({"label": "x", "done": 1, "total": 2.5}));
        // What the host rebuilds equals what was authorized.
        let host = vam_spec::outbox::card_args(&card.jig, &sent).unwrap();
        assert_eq!(
            vam_spec::canonical_args_digest(Some(&host)).unwrap(),
            vam_spec::canonical_args_digest(Some(&card_args)).unwrap()
        );
        assert!(build_request("post_message", &args(json!({"text": 3})), &token).is_err());
        assert!(build_request(
            "show",
            &args(json!({"jig": "vam.progress", "data": 3})),
            &token
        )
        .is_err());
    }

    #[tokio::test]
    async fn outcomes_become_tool_results() {
        let token = SignedEnvelope::default();
        let host = shared_host(None);
        let mut stream = connect(&host);
        let request = build_request("post_message", &args(json!({"text": "hi"})), &token).unwrap();
        assert_eq!(
            crate::pep::post_outbox_on(&mut stream, request.clone())
                .await
                .unwrap(),
            PostOutboxOutcome::Posted
        );
        assert_eq!(host.lock().unwrap().posts_seen.len(), 1);

        host.lock().unwrap().post_outbox_error = Some((
            3,
            "invalid data for vam.progress: /done: expected integer".into(),
        ));
        assert_eq!(
            crate::pep::post_outbox_on(&mut stream, request.clone())
                .await
                .unwrap(),
            PostOutboxOutcome::Refused(
                "invalid data for vam.progress: /done: expected integer".into()
            )
        );
        host.lock().unwrap().post_outbox_error = Some((12, "unknown method".into()));
        assert_eq!(
            crate::pep::post_outbox_on(&mut stream, request)
                .await
                .unwrap(),
            PostOutboxOutcome::Unavailable
        );
    }

    #[tokio::test]
    async fn a_failed_post_says_check_first() {
        use crate::call_failure::{lost, maybe_sent};
        let token = SignedEnvelope::default();
        let host = shared_host(None);
        let mut stream = connect(&host);
        for tool in ["post_message", "show"] {
            let request =
                build_request("post_message", &args(json!({"text": "hi"})), &token).unwrap();
            for (code, expected) in [
                (9, maybe_sent(tool).text),
                (13, maybe_sent(tool).text),
                (14, maybe_sent(tool).text),
                (3, "vamd's words".to_string()),
                (7, "vamd's words".to_string()),
                (8, "vamd's words".to_string()),
            ] {
                host.lock().unwrap().post_outbox_error = Some((code, "vamd's words".into()));
                let outcome = crate::pep::post_outbox_on(&mut stream, request.clone()).await;
                assert_eq!(answer(tool, outcome).text, expected, "{tool}, code {code}");
            }
            let gone = Err(crate::RuntimeError::Handler("closed".into()));
            assert_eq!(answer(tool, gone), lost(tool));
        }
    }

    #[tokio::test]
    async fn no_token_means_no_post() {
        let out = execute(
            &ExecutionLease::default(),
            "post_message",
            &args(json!({"text": "hi"})),
            None,
        )
        .await
        .text;
        assert!(
            out.starts_with("tool_error:") && out.contains("capability token"),
            "{out}"
        );
    }

    #[test]
    fn ask_user_is_always_offered_and_takes_only_jig_and_data() {
        let advertised = vec![
            "read_file".to_string(),
            "ask_user".to_string(),
            "show".to_string(),
        ];
        let off = allowed_for(advertised.clone(), false, false, false, false);
        assert!(off.contains(&"ask_user".to_string()) && !off.contains(&"show".to_string()));
        assert!(
            allowed_for(advertised, true, false, false, false).contains(&"ask_user".to_string())
        );
        assert!(validate_args(
            "ask_user",
            &json!({"jig": "vam.question", "data": {"question": "q"}})
        )
        .is_ok());
        assert!(validate_args(
            "ask_user",
            &json!({"jig": "vam.question", "data": {}, "x": 1})
        )
        .is_err());
        let big = json!({"jig": "vam.question", "data": {"question": "x".repeat(20_000)}});
        assert!(validate_args("ask_user", &big).is_err());
    }

    #[test]
    fn ask_user_says_how_to_fill_the_card() {
        let spec = tool_specs()
            .into_iter()
            .find(|s| s.name == ASK_USER_TOOL)
            .unwrap();
        for part in [
            "short plain words",
            "without reading the chat",
            "2 to 4 `options`",
            "what happens",
            "`recommendedReason`",
            "own words: follow them",
            "may also skip",
        ] {
            assert!(spec.description.contains(part), "{part}");
        }
        assert!(spec
            .description
            .ends_with("Ask only when you cannot go on without the user, or before a risky step."));
    }

    #[test]
    fn ask_user_declares_the_card_on_data_and_shows_a_filled_one() {
        let spec = tool_specs()
            .into_iter()
            .find(|s| s.name == ASK_USER_TOOL)
            .unwrap();
        // A schema pasted next to "data" was sent back as the data.
        for word in ["\"properties\"", "\"maxLength\"", "additionalProperties"] {
            assert!(!spec.description.contains(word), "{word}");
        }
        let input: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        let card = vam_spec::jig::builtin("vam.question").unwrap();
        assert_eq!(&input["properties"]["data"], card.input_schema());
        assert_eq!(input["required"], json!(["jig", "data"]));

        let (_, rest) = spec.description.split_once("for example ").unwrap();
        let example = serde_json::Deserializer::from_str(rest)
            .into_iter::<serde_json::Value>()
            .next()
            .unwrap()
            .unwrap();
        assert!(vam_spec::jig::check_data("vam.question", &example).is_ok());
        let call = json!({"jig": "vam.question", "data": example});
        assert!(vam_spec::call_check::check_args(
            ASK_USER_TOOL,
            &call,
            &spec.input_schema_json,
            false
        )
        .is_ok());
    }

    #[test]
    fn propose_change_is_offered_only_with_its_switch_and_checks_its_arguments() {
        let all: Vec<String> = ["post_message", "propose_change"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            allowed_for(all.clone(), true, false, false, false),
            ["post_message"]
        );
        assert_eq!(allowed_for(all.clone(), false, true, false, false), all);
        let ok =
            json!({"change": "ALLOW_HOST", "target": "api.example.com", "reason": "price list"});
        assert!(validate_args("propose_change", &ok).is_ok());
        let bad = json!({"change": "RAISE_LIMIT", "target": "x"});
        assert!(validate_args("propose_change", &bad).is_err());
        let long = json!({"change": "ALLOW_HOST", "target": "h", "reason": "é".repeat(281)});
        assert!(validate_args("propose_change", &long).is_err());
        let extra = json!({"change": "ALLOW_HOST", "target": "h", "path": "/x"});
        assert!(validate_args("propose_change", &extra).is_err());
        assert!(validate_args(
            "propose_change",
            &json!({"change": "ALLOW_HOST", "target": ""})
        )
        .is_err());
    }

    /// BA-R120: a missing thing is reason enough, without a refusal first.
    #[test]
    fn propose_change_covers_a_missing_tool() {
        let text = propose_change_spec(Chores::default()).description;
        assert!(
            text.contains(
                "Use it for a tool, site, secret or connection that you need and don't \
                 have, or that a refusal named, once per target."
            ),
            "{text}"
        );
        assert!(!text.contains("only what a refusal"), "{text}");
    }

    /// CH-R100, CH-R102: the host's input opens the new inputs, and nothing else does.
    #[test]
    fn the_new_inputs_are_offered_only_for_chores() {
        let input = |value: &str| {
            let mut s = Struct::default();
            s.fields.insert(
                CHORES_INPUT.to_string(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(value.to_string())),
                },
            );
            s
        };
        assert!(!chores_from_inputs(None, true).offered);
        assert!(!chores_from_inputs(Some(&input("yes")), true).offered);
        let chores = chores_from_inputs(Some(&input("true")), false);
        assert!(chores.offered && !chores.switch_on);

        let schema = |chores| -> serde_json::Value {
            serde_json::from_str(&propose_change_spec(chores).input_schema_json).unwrap()
        };
        let today = schema(Chores::default());
        assert_eq!(today["properties"].as_object().unwrap().len(), 3);
        assert_eq!(
            today["properties"]["change"]["enum"],
            json!(PROPOSE_CHANGES)
        );
        let own = schema(chores);
        assert_eq!(own["properties"].as_object().unwrap().len(), 7);
        assert_eq!(
            own["properties"]["change"]["enum"],
            json!(CHORE_RULE_CHANGES)
        );
        let both = schema(Chores {
            switch_on: true,
            ..chores
        });
        assert_eq!(both["properties"]["change"]["enum"], json!(PROPOSE_CHANGES));

        let call = json!({"change": "SET_SECRET", "target": "bank/api", "website": "api.bank.example", "forWhom": "me", "auth": {"type": "bearer"}});
        assert!(check_args(PROPOSE_CHANGE_TOOL, &call, chores).is_ok());
        let refused = check_args(PROPOSE_CHANGE_TOOL, &call, Chores::default()).unwrap_err();
        assert!(format!("{refused:?}").contains(ONLY_OWN_ASSISTANT));
        let odd = json!({"change": "SET_SECRET", "target": "bank/api", "other": "x"});
        assert!(check_args(PROPOSE_CHANGE_TOOL, &odd, chores).is_err());
    }

    /// CH-R400: `agent` comes and goes with the other inputs of chores.
    #[test]
    fn the_agent_input_is_offered_only_for_chores() {
        let chores = |switch_on| Chores {
            offered: true,
            switch_on,
        };
        let schema = |chores| -> serde_json::Value {
            serde_json::from_str(&propose_change_spec(chores).input_schema_json).unwrap()
        };
        assert!(schema(Chores::default())["properties"]
            .get("agent")
            .is_none());
        for switch_on in [false, true] {
            let schema = schema(chores(switch_on));
            assert_eq!(schema["properties"]["agent"]["type"], "string");
            assert_eq!(schema["required"], json!(["change", "target"]));
            let changes = schema["properties"]["change"]["enum"].to_string();
            for change in ["ALLOW_HOST", "ALLOW_TOOL"] {
                assert!(changes.contains(change), "{changes}");
                let call = json!({"change": change, "target": "x", "agent": "Invoices"});
                assert!(check_args(PROPOSE_CHANGE_TOOL, &call, chores(switch_on)).is_ok());
                let refused = check_args(PROPOSE_CHANGE_TOOL, &call, Chores::default());
                assert!(format!("{refused:?}").contains(ONLY_OWN_ASSISTANT));
            }
        }
    }
}
