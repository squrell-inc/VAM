use crate::path_rules::{
    by_form, reaches_closed, short_path_forbids, ByForm, FolderSearch, FILE_TOOLS,
};
use crate::pdp::{DecisionOutcome, EvaluationRequest, PolicyDecisionPoint, PolicyMode, NO_PERMIT};
use crate::SecurityError;
use arc_swap::ArcSwap;
use cedar_policy::{
    Authorizer, Context, Decision, Entities, EntityUid, PolicySet, Request, Schema, ValidationMode,
    Validator,
};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;
use vam_spec::workspace_path::WORKSPACE_MOUNT;

pub const DEFAULT_CEDAR_SCHEMA: &str = include_str!("../schema/vam.cedarschema");

#[derive(Clone)]
pub struct CedarPolicyEngine {
    policy_set: PolicySet,
    /// The `forbid` rules that are written with short paths, asked about the short form too.
    short_forbids: PolicySet,
    /// The rules as the check on a file tool asks them, where some are written with short paths.
    by_form: Option<ByForm>,
    schema: Schema,
    authorizer: Authorizer,
    mode: PolicyMode,
    generation: u64,
    bundle_digest: String,
}

impl CedarPolicyEngine {
    pub fn new(
        schema_src: &str,
        policy_src: &str,
        mode: PolicyMode,
        generation: u64,
    ) -> Result<Self, SecurityError> {
        let (schema, _) = Schema::from_cedarschema_str(schema_src)
            .map_err(|e| SecurityError::SchemaValidation(format!("Schema parse error: {}", e)))?;

        let policy_set = PolicySet::from_str(policy_src)
            .map_err(|e| SecurityError::PolicySyntax(format!("Policy set parse error: {}", e)))?;

        let validator = Validator::new(schema.clone());
        let validation_result = validator.validate(&policy_set, ValidationMode::Strict);
        if !validation_result.validation_passed() {
            let errors: Vec<String> = validation_result
                .validation_errors()
                .map(|e| e.to_string())
                .collect();
            return Err(SecurityError::SchemaValidation(format!(
                "Strict schema validation failed: {:?}",
                errors
            )));
        }

        let mut hasher = Sha256::new();
        hasher.update(policy_src.as_bytes());
        let bundle_digest = format!("{:x}", hasher.finalize());

        Ok(Self {
            short_forbids: short_path_forbids(&policy_set),
            by_form: by_form(&policy_set),
            policy_set,
            schema,
            authorizer: Authorizer::new(),
            mode,
            generation,
            bundle_digest,
        })
    }

    pub fn from_default_schema(
        policy_src: &str,
        mode: PolicyMode,
        generation: u64,
    ) -> Result<Self, SecurityError> {
        Self::new(DEFAULT_CEDAR_SCHEMA, policy_src, mode, generation)
    }

    pub fn empty(mode: PolicyMode, generation: u64) -> Result<Self, SecurityError> {
        Self::from_default_schema("", mode, generation)
    }
}

impl CedarPolicyEngine {
    /// Evaluate `req` with the Agent principal placed inside `App::"<app_id>"`.
    ///
    /// App limits are written `forbid (principal in App::"<id>", ...)`, never
    /// `principal == App::...` (the strict validator rejects it). Fail-closed Deny,
    /// in every mode (also Shadow), when the principal is not an `Agent` or `app_id`
    /// is not `app_` + 26 characters of `[a-z2-7]`.
    ///
    /// The PEP reaches it through the defaulted [`PolicyDecisionPoint::evaluate_in_app`].
    pub fn evaluate_in_app(&self, req: &EvaluationRequest, app_id: &str) -> DecisionOutcome {
        self.judge(req, Some(app_id))
    }

    /// The check on a file tool reads each rule on the form of the path that it names. Any other
    /// request gets the rules as written, then the `forbid` rules with short paths asked about the
    /// short form of a workspace path: the request carries the full address, and either form
    /// refuses.
    fn judge(&self, req: &EvaluationRequest, app_id: Option<&str>) -> DecisionOutcome {
        if self.mode != PolicyMode::Shadow {
            if let (Some(rules), Some(short)) = (&self.by_form, file_tool_short_form(req)) {
                return self.judge_by_form(rules, req, &short, app_id);
            }
        }
        let outcome = self.evaluate_with(&self.policy_set, req, app_id);
        // What a rule already refused keeps its reason.
        if self.mode == PolicyMode::Shadow || !(outcome.is_allowed() || outcome.nothing_permits()) {
            return outcome;
        }
        let Some(short) = short_form(req) else {
            return outcome;
        };
        if self.short_forbids.policies().next().is_none() {
            return outcome;
        }
        // Forbids alone: "nothing permits" says that none of them matched. This pass only ever
        // turns an answer into a refusal.
        let again = self.evaluate_with(&self.short_forbids, &short, app_id);
        if again.is_denied() && !again.nothing_permits() {
            again
        } else {
            outcome
        }
    }

    /// A `forbid` that holds refuses. Then one `permit` that holds allows: on the full address,
    /// on the short form, or, where it names both, on each.
    fn judge_by_form(
        &self,
        rules: &ByForm,
        req: &EvaluationRequest,
        short: &EvaluationRequest,
        app_id: Option<&str>,
    ) -> DecisionOutcome {
        // A forbid that matched, or a rule that failed to be asked.
        let refused = |out: &DecisionOutcome| out.is_denied() && !out.nothing_permits();
        let full = self.evaluate_with(&rules.long, req, app_id);
        if refused(&full) {
            return full;
        }
        let other = self.evaluate_with(&rules.short, short, app_id);
        if refused(&other) || (other.is_allowed() && !full.is_allowed()) {
            return other;
        }
        if full.is_allowed() {
            return full;
        }
        let on_full = self.evaluate_with(&rules.both_long, req, app_id);
        let on_short = self.evaluate_with(&rules.both_short, short, app_id);
        if on_full.is_allowed() && on_short.is_allowed() {
            let matching_policies: Vec<String> = on_full
                .matching_policies()
                .iter()
                .filter(|id| on_short.matching_policies().contains(id))
                .cloned()
                .collect();
            if !matching_policies.is_empty() {
                return DecisionOutcome::Allow { matching_policies };
            }
        }
        full
    }

    /// Whether the rules keep something below the searched folder from being read (BA-R150).
    pub(crate) fn closes_below(&self, search: &FolderSearch, app_id: Option<&str>) -> bool {
        self.mode == PolicyMode::Enforce && reaches_closed(&self.policy_set, search, app_id)
    }

    fn evaluate_with(
        &self,
        policies: &PolicySet,
        req: &EvaluationRequest,
        app_id: Option<&str>,
    ) -> DecisionOutcome {
        let principal = match EntityUid::from_str(&req.principal) {
            Ok(uid) => uid,
            Err(e) => {
                return DecisionOutcome::Deny {
                    diagnostic_message: format!(
                        "Malformed principal EntityUid '{}': {}",
                        req.principal, e
                    ),
                    matching_policies: Vec::new(),
                };
            }
        };

        let app = match app_id {
            None => None,
            Some(id) => {
                let type_name = principal.type_name().to_string();
                if type_name != "Agent" {
                    return DecisionOutcome::Deny {
                        diagnostic_message: format!(
                            "evaluate_in_app requires an Agent principal, got '{type_name}'"
                        ),
                        matching_policies: Vec::new(),
                    };
                }
                if !is_app_id(id) {
                    let shown: String = id.chars().take(64).collect();
                    return DecisionOutcome::Deny {
                        diagnostic_message: format!(
                            "invalid App id {shown:?}: expected app_ + 26 characters of a-z2-7"
                        ),
                        matching_policies: Vec::new(),
                    };
                }
                Some((&principal, id))
            }
        };

        let action = match EntityUid::from_str(&req.action) {
            Ok(uid) => uid,
            Err(e) => {
                return DecisionOutcome::Deny {
                    diagnostic_message: format!(
                        "Malformed action EntityUid '{}': {}",
                        req.action, e
                    ),
                    matching_policies: Vec::new(),
                };
            }
        };

        let resource = match EntityUid::from_str(&req.resource) {
            Ok(uid) => uid,
            Err(e) => {
                return DecisionOutcome::Deny {
                    diagnostic_message: format!(
                        "Malformed resource EntityUid '{}': {}",
                        req.resource, e
                    ),
                    matching_policies: Vec::new(),
                };
            }
        };

        let context_json = req.context.to_cedar_json_value();
        let context = match Context::from_json_value(context_json, Some((&self.schema, &action))) {
            Ok(ctx) => ctx,
            Err(e) => {
                // Fail-closed on context errors (Decision S9)
                return DecisionOutcome::Deny {
                    diagnostic_message: format!(
                        "Failed to parse evaluation context into Cedar schema: {}",
                        e
                    ),
                    matching_policies: Vec::new(),
                };
            }
        };

        let cedar_request = match Request::new(principal.clone(), action, resource, context, None) {
            Ok(r) => r,
            Err(e) => {
                return DecisionOutcome::Deny {
                    diagnostic_message: format!("Failed to construct Cedar Request: {}", e),
                    matching_policies: Vec::new(),
                };
            }
        };

        let entities = match request_entities(&self.schema, &req.entities, app) {
            Ok(entities) => entities,
            Err(err) => {
                return DecisionOutcome::Deny {
                    diagnostic_message: err,
                    matching_policies: Vec::new(),
                };
            }
        };
        let response = self
            .authorizer
            .is_authorized(&cedar_request, policies, &entities);

        let matching_policies: Vec<String> = response
            .diagnostics()
            .reason()
            .map(|p| p.to_string())
            .collect();

        let errors: Vec<String> = response
            .diagnostics()
            .errors()
            .map(|e| e.to_string())
            .collect();

        if !errors.is_empty() {
            return DecisionOutcome::Deny {
                diagnostic_message: format!("Cedar evaluation errors encountered: {:?}", errors),
                matching_policies,
            };
        }

        match response.decision() {
            Decision::Allow => DecisionOutcome::Allow { matching_policies },
            Decision::Deny => {
                if self.mode == PolicyMode::Shadow {
                    // Shadow mode: log would_deny, but allow execution
                    DecisionOutcome::Allow {
                        matching_policies: vec![format!(
                            "SHADOW_PERMIT(would_deny_by: {:?})",
                            matching_policies
                        )],
                    }
                } else {
                    DecisionOutcome::Deny {
                        diagnostic_message: NO_PERMIT.to_string(),
                        matching_policies,
                    }
                }
            }
        }
    }
}

/// The request about the short form of its workspace path, `None` without one. The workspace
/// itself is `.`.
fn short_form(req: &EvaluationRequest) -> Option<EvaluationRequest> {
    let path = req.context.path.as_deref()?;
    let below = path.strip_prefix(WORKSPACE_MOUNT)?;
    let short = match below.strip_prefix('/') {
        Some("") => ".",
        Some(rest) => rest,
        None if below.is_empty() => ".",
        None => return None,
    };
    let mut again = req.clone();
    if again.resource == format!("Path::\"{path}\"") {
        again.resource = format!("Path::\"{short}\"");
    }
    again.context.path = Some(short.to_string());
    Some(again)
}

/// The short form that the rules of a file tool's call are asked about too, `None` for any other
/// request. `page_publish` is asked about the short path that it reads.
fn file_tool_short_form(req: &EvaluationRequest) -> Option<EvaluationRequest> {
    if req.action != "Action::\"ExecuteTool\"" {
        return None;
    }
    let tool = req.resource.strip_prefix("Tool::\"")?.strip_suffix('"')?;
    if tool == "page_publish" {
        let path = req.context.path.as_deref()?;
        return (!path.starts_with('/')).then(|| req.clone());
    }
    FILE_TOOLS.contains(&tool).then(|| short_form(req))?
}

impl PolicyDecisionPoint for CedarPolicyEngine {
    fn evaluate(&self, req: &EvaluationRequest) -> DecisionOutcome {
        self.judge(req, None)
    }

    fn evaluate_in_app(&self, req: &EvaluationRequest, app_id: &str) -> DecisionOutcome {
        self.judge(req, Some(app_id))
    }

    fn search_reaches_closed(&self, search: &FolderSearch) -> bool {
        self.closes_below(search, None)
    }

    fn mode(&self) -> PolicyMode {
        self.mode
    }

    fn generation(&self) -> u64 {
        self.generation
    }

    fn policy_bundle_digest(&self) -> String {
        self.bundle_digest.clone()
    }
}

/// Thread-safe, atomically-swappable PDP container with monotonic generation fencing.
pub struct ArcSwapPolicyEngine {
    inner: ArcSwap<CedarPolicyEngine>,
}

impl ArcSwapPolicyEngine {
    pub fn new(engine: CedarPolicyEngine) -> Self {
        Self {
            inner: ArcSwap::from_pointee(engine),
        }
    }

    pub fn load(&self) -> arc_swap::Guard<Arc<CedarPolicyEngine>> {
        self.inner.load()
    }

    /// See [`CedarPolicyEngine::evaluate_in_app`].
    pub fn evaluate_in_app(&self, req: &EvaluationRequest, app_id: &str) -> DecisionOutcome {
        self.inner.load().evaluate_in_app(req, app_id)
    }

    pub fn hot_reload(&self, new_engine: CedarPolicyEngine) -> Result<(), SecurityError> {
        let current = self.inner.load();
        if new_engine.generation <= current.generation {
            return Err(SecurityError::StaleGeneration {
                current: current.generation,
                attempted: new_engine.generation,
            });
        }
        self.inner.store(Arc::new(new_engine));
        Ok(())
    }
}

/// Empty `tools` with no App uses `Entities::empty`, the same store legacy requests use.
/// With an App, the store is `tools ++ [agent, app]`, built from JSON values (never Cedar
/// text) so an id with quotes or backslashes stays data.
fn request_entities(
    schema: &Schema,
    tools: &[crate::pdp::ToolEntity],
    app: Option<(&EntityUid, &str)>,
) -> Result<Entities, String> {
    if tools.is_empty() && app.is_none() {
        return Ok(Entities::empty());
    }
    let mut items: Vec<serde_json::Value> =
        tools.iter().map(|tool| tool.cedar_entity_json()).collect();
    if let Some((agent, app_id)) = app {
        items.push(serde_json::json!({
            "uid": {"type": "Agent", "id": agent.id().unescaped()},
            "attrs": {},
            "parents": [{"type": "App", "id": app_id}],
        }));
        items.push(serde_json::json!({
            "uid": {"type": "App", "id": app_id},
            "attrs": {},
            "parents": [],
        }));
    }
    Entities::from_json_value(serde_json::Value::Array(items), Some(schema))
        .map_err(|err| format!("Failed to load request entities: {err}"))
}

/// `app_` + 26 characters of `[a-z2-7]`. Mirrors `spaces::BASE32` and `mint_id` in
/// `vam-orchestrator/src/spaces.rs` (26 chars from 16 bytes); `vam-security` cannot
/// depend on that crate.
fn is_app_id(id: &str) -> bool {
    match id.strip_prefix("app_") {
        Some(rest) => {
            rest.len() == 26 && rest.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
        }
        None => false,
    }
}

impl PolicyDecisionPoint for ArcSwapPolicyEngine {
    fn evaluate(&self, req: &EvaluationRequest) -> DecisionOutcome {
        self.inner.load().evaluate(req)
    }

    fn search_reaches_closed(&self, search: &FolderSearch) -> bool {
        self.inner.load().closes_below(search, None)
    }

    fn mode(&self) -> PolicyMode {
        self.inner.load().mode()
    }

    fn generation(&self) -> u64 {
        self.inner.load().generation()
    }

    fn policy_bundle_digest(&self) -> String {
        self.inner.load().policy_bundle_digest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdp::EvaluationContext;

    const WS: &str = "/mnt/drive9/workspace";

    /// Whether `rules` let `tool` run on the path, as the node asks: the full address.
    fn runs(rules: &str, tool: &str, path: &str) -> bool {
        let engine =
            CedarPolicyEngine::from_default_schema(rules, PolicyMode::Enforce, 1).expect("policy");
        engine
            .evaluate(&EvaluationRequest {
                principal: "Agent::\"a\"".to_string(),
                action: "Action::\"ExecuteTool\"".to_string(),
                resource: format!("Tool::\"{tool}\""),
                context: EvaluationContext {
                    path: Some(path.to_string()),
                    ..Default::default()
                },
                entities: Vec::new(),
            })
            .is_allowed()
    }

    fn reads(rules: &str, short: &str) -> bool {
        runs(rules, "read_file", &format!("{WS}/{short}"))
    }

    fn rule(effect: &str, clauses: &str) -> String {
        format!("{effect} (principal, action == Action::\"ExecuteTool\", resource) {clauses};")
    }

    const ALL: &str = "permit (principal, action, resource);";

    /// BA-R102: a rule that names only short paths means what it did when the call sent them.
    #[test]
    fn ba_r102_a_permit_with_a_short_path_reads_the_short_form() {
        let less = rule(
            "permit",
            "when { context has path } unless { context.path like \"secret/*\" }",
        );
        assert!(!reads(&less, "secret/k"));
        assert!(reads(&less, "notes/k"));
        let only = rule(
            "permit",
            "when { context has path && context.path like \"apps/*\" }",
        );
        assert!(reads(&only, "apps/a"));
        assert!(!reads(&only, "notes/a"));
        // Beside a permit of another kind, each holds by itself.
        let both = format!("{less}\n{only}");
        assert!(reads(&both, "apps/a") && reads(&both, "notes/a") && !reads(&both, "secret/k"));
    }

    #[test]
    fn ba_r102_a_forbid_with_a_short_path_reads_the_short_form() {
        let outside = format!(
            "{ALL} {}",
            rule(
                "forbid",
                "when { context has path } unless { context.path like \"apps/*\" }",
            )
        );
        assert!(reads(&outside, "apps/a"));
        assert!(!reads(&outside, "notes/a"));
    }

    /// BA-R102: with both forms named, a `forbid` refuses on either and a `permit` holds on both.
    #[test]
    fn ba_r102_a_rule_with_both_forms() {
        let forbid = format!(
            "{ALL} {}",
            rule(
                "forbid",
                "when { context has path && (context.path like \"a/*\" || \
                 context.path like \"/mnt/drive9/workspace/b/*\") }",
            )
        );
        assert!(!reads(&forbid, "a/k") && !reads(&forbid, "b/k") && reads(&forbid, "c/k"));
        // Written both ways: it holds on each form.
        let either = rule(
            "permit",
            "when { context has path && (context.path like \"apps/*\" || \
             context.path like \"/mnt/drive9/workspace/apps/*\") }",
        );
        assert!(reads(&either, "apps/a"));
        assert!(!reads(&either, "notes/a"));
        // What one form leaves out stays out.
        let cut = rule(
            "permit",
            "when { context has path && context.path like \"/mnt/drive9/workspace/*\" } \
             unless { context.path like \"secret/*\" }",
        );
        assert!(!reads(&cut, "secret/k"));
        assert!(
            !reads(&cut, "notes/k"),
            "the short form is not under the mount"
        );
        // A pattern over a folder at any depth counts as a full one for a `forbid`.
        let deep = format!(
            "{ALL} {}",
            rule(
                "forbid",
                "when { context has path && (context.path like \"a/*\" || \
                 context.path like \"*/private/*\") }",
            )
        );
        assert!(!reads(&deep, "private/k") && !reads(&deep, "a/k") && reads(&deep, "c/k"));
    }

    /// BA-R102: `./` in a rule's path stands for nothing, as it does in a call's.
    #[test]
    fn ba_r102_a_rule_with_a_dot_in_front_still_matches() {
        for test in [
            "context.path like \"./secret/*\"",
            "context.path == \"./secret/k\"",
            "[\".//./secret/k\"].contains(context.path)",
        ] {
            let forbid = format!(
                "{ALL} {}",
                rule("forbid", &format!("when {{ context has path && {test} }}"))
            );
            assert!(!reads(&forbid, "secret/k"), "{test}");
            assert!(reads(&forbid, "notes/k"), "{test}");
            // The check on the file.
            let file = format!(
                "{ALL} forbid (principal, action == Action::\"ReadFile\", resource) \
                 when {{ context has path && {test} }};"
            );
            let engine = CedarPolicyEngine::from_default_schema(&file, PolicyMode::Enforce, 1)
                .expect("policy");
            let full = format!("{WS}/secret/k");
            let asked = EvaluationRequest {
                principal: "Agent::\"a\"".to_string(),
                action: "Action::\"ReadFile\"".to_string(),
                resource: format!("Path::\"{full}\""),
                context: EvaluationContext {
                    path: Some(full),
                    ..Default::default()
                },
                entities: Vec::new(),
            };
            assert!(engine.evaluate(&asked).is_denied(), "{test}");
        }
        let only = rule(
            "permit",
            "when { context has path && context.path like \"./apps/*\" }",
        );
        assert!(reads(&only, "apps/a") && !reads(&only, "notes/a"));
    }

    /// Another tool's `path` is judged as it is sent.
    #[test]
    fn another_tools_path_is_not_read_as_a_short_one() {
        let only = rule(
            "permit",
            "when { context has path && context.path like \"apps/*\" }",
        );
        assert!(!runs(&only, "load_skill", &format!("{WS}/apps/a")));
        assert!(runs(&only, "load_skill", "apps/a"));
    }
}
