---
feature: judge-advisor
code: JA
lane: feat/judge-advisor
phase: JA1
title: Model roles
status: shipped
shipped: 2026-12-11
verified_at: 2026-12-10  # VAM #430 (W0 + build folded, merge 4560218); 10 scenarios active, CI green; spec review passed with notes
approved_by: coordinator (Roshan's harness delegation, 2026-12-09 20:00Z); the three new proto fields approved by Roshan 2026-12-10 18:07Z (decision card)
approved_at: 2026-12-10
design: design/judge-advisor.md (sections 2, 3, 4, 5, 6, 7, 8 row JA1)
tracker: .cursor/workstreams/judge-advisor.md (made at /build)
depends_on: main at 0117f33 (model records, allowed models, reliability.fallback, compaction summary lane)
new_routes: []
changed_routes:
  - Agent JSON on POST /v1/agents, PUT /v1/agents/{urn} and release accepts and returns `modelRoles` (openapi AgentSpec).
new_protocol:
  - AgentSpec.model_roles (field 25), message ModelRoles { helper = 1; advisor = 2 }: approved as choice M1 (Roshan 2026-12-09).
  - ReceiptModel.role (field 5) and RunReceipt.review (field 14, message ReceiptReview, only role_notes in JA1; JA2 and JA3 add the advisor and judge fields): approved as M1 ("every call shows on the receipt").
  - None that waits on design question 5. JA1 uses the existing ContextHint LANE_SUMMARY only.
locked_decisions_relied_on:
  - M1: helper and advisor named per agent from the allowed list; the person's pick stays main; no roles = one model, as today.
  - Allowed models: an agent's model preferences never block a run (allowed_models.rs module doc).
  - Model records decide what a model is (enabled, makes text) (design/model-registry.md).
  - The guest is untrusted; the host checks every lane hint it is sent (inference.proto ContextHint).
  - Harness decision 6: the harness never loosens security (Cedar, egress, secrets unchanged).
---

# JA1: Model roles

Notes: line numbers are VAM `main` at `0117f33`; cite by function name in waves.

## Intent

An agent can name a cheap helper and a strong advisor. vamd resolves them at run start against
the node's allowlist and model records, and picks the model for every model call itself: the
helper writes compaction summaries, everything else goes to the run's own model, and the guest can
no longer ask for any other model. The receipt shows each model with its role.

## Out of scope

- Advisor and judge calls, `loop.escalate`, `loop.verifyBeforeFinish`, new ContextHint lanes (JA2, JA3).
- Document reader and `documentReaderModel` (JA4).
- Org-level default roles, App switch to turn roles off, Squrell App picker or labels (later list).
- Fallback for role models: `reliability.fallback` stays main-only.
- New routes, tables, events or built-in tools.

## Requirements

**JA-R1** WHEN agent JSON carries `modelRoles` with a `helper` and/or `advisor` string THE SYSTEM
SHALL store them on `AgentSpec.model_roles` and return them unchanged when the agent or version is read.
Proves: an-agent-names-helper-and-advisor-models
Contract: openapi AgentSpec `modelRoles`
Status: met

**JA-R2** WHEN a `modelRoles` value is not a string, is empty after trimming, is over 256 bytes, or
names a role other than `helper` or `advisor` THE SYSTEM SHALL refuse the create, update or release
with 400 and a message naming `modelRoles.<role>`, and save nothing.
Proves: a-bad-model-role-is-refused-at-release
Contract: openapi AgentSpec `modelRoles`
Status: met

**JA-R3** WHEN an agent that `extends` a parent sets no `modelRoles` THE SYSTEM SHALL use the
parent's; WHEN it sets `modelRoles` THE SYSTEM SHALL use its own in full (no per-role merge).
Proves: an-extending-agent-inherits-model-roles
Status: met

**JA-R4** WHEN a run starts for an agent version with model roles THE SYSTEM SHALL resolve each
role by model name or record id with one new function beside `resolve_run_model`
(`resolve_model_roles` in `allowed_models.rs`) that applies the run model's rule (record found,
enabled, makes text, on the allowlist by exact model name when one is published) plus, for the
helper, `supports_tools`, and write the resolved model names (never ids) as host-written
`inputs.model_roles`, replacing any value the caller sent. The broker reads roles only from
`inputs.model_roles`, so a running session keeps the roles it started with.
Proves: a-run-resolves-its-agents-model-roles, a-caller-cannot-set-model-roles
Status: met

**JA-R5** WHEN a role's model fails that rule, or equals the run's resolved model THE SYSTEM SHALL
leave that role out of `inputs.model_roles`, still start the run, and add one fixed line to the
receipt's `review.role_notes` (`helper <name> is not allowed on this node; not used`, or
`... is the run's model; not used`).
Proves: a-role-model-off-the-allowlist-is-dropped-and-the-run-goes-on
Status: met

**JA-R6** WHEN a request carries a `LANE_SUMMARY` hint, the thread recorder's check of that hint
(`check_summary_request`) passes, and the run has a helper THE SYSTEM SHALL send the same request
(messages and tool definitions unchanged) to the helper model, priced from the helper's record and
checked against the run's spend budget like any call. The broker routes to the helper only after
the check passes.
Proves: the-helper-writes-the-compaction-summary
Status: met

**JA-R7** WHEN the helper's summary call fails at the provider THE SYSTEM SHALL retry that summary
once on the run's model and record both calls on their roles; if that call fails too, the
compaction fails as it does today. The scenario uses a mock script step that errors for the helper
model only.
Proves: a-failing-helper-summary-falls-back-to-the-main-model
Status: met

**JA-R8** WHEN any other request (no hint, a main or note hint, or a summary hint that fails the
check) names a model other than the run's resolved model THE SYSTEM SHALL refuse it with
`PERMISSION_DENIED` and call no provider. The broker reads the run's model per run (as
`fallback_plan_for_session` does), checks the name, then applies today's fallback swap (step 3c).
A request that names no model SHALL go to the run's resolved model (today it gets the catalog
default: a deliberate change, shown in the scenario).
Proves: broker unit tests `a_request_naming_another_model_is_refused_and_no_provider_is_called` and `a_request_naming_no_model_gets_the_runs_model` (Spec-Change 2026-12-10)
Status: met

**JA-R9** WHEN a run has no model roles THE SYSTEM SHALL send every request to the run's model,
exactly as before this phase.
Proves: a-run-without-model-roles-uses-one-model
Status: met

**JA-R10** WHEN the broker records a call THE SYSTEM SHALL write it to `run_models` keyed by run,
model, provider, endpoint host and `role` (`main` or `helper` in JA1); rows that exist before the
upgrade SHALL read as `main`, and `GET /v1/node/model-usage` totals SHALL be unchanged in shape.
The migration rebuilds `run_models` with the new key (SQLite cannot alter a key) and keeps every row.
Proves: the-helper-writes-the-compaction-summary, node-model-usage-sums-across-roles; unit test of the migration and the `main` default
Status: met

**JA-R11** WHEN a receipt is built THE SYSTEM SHALL give each `ReceiptModel` row its `role`, one row
per (model, role), and carry `review.role_notes` (empty when no role was dropped).
Proves: the-helper-writes-the-compaction-summary, a-role-model-off-the-allowlist-is-dropped-and-the-run-goes-on
Contract: proto vam.v1.RunReceipt
Status: met

**JA-R12** WHEN a process-guest test node runs an agent with model roles THE SYSTEM SHALL serve the
run's resolved role models from the scripted mock, each under its own model id (as fallback models
are), let mock scripts pick replies by model name, and refuse every other model as today.
Proves: the-helper-writes-the-compaction-summary
Status: met

**JA-R13** WHEN the broker chooses a role's model for a request THE SYSTEM SHALL use only the
host's own classification of the exchange (the thread recorder's verified summary) and the run's
resolved roles; a request whose summary label fails the check, or that is served with no recorder,
SHALL never reach the helper.
Proves: unit tests `a_summary_label_the_host_did_not_verify_stays_on_the_runs_model`,
`a_summary_no_observer_checked_stays_on_the_runs_model`,
`a_checked_summary_goes_to_the_helper_and_an_ordinary_request_does_not` (broker.rs) and
`the_recorder_classifies_only_a_verified_summary_as_a_summary` (thread_recorder/tests.rs)
Status: met

## New scenarios (W0)

`an-agent-names-helper-and-advisor-models`, `an-extending-agent-inherits-model-roles`, `a-bad-model-role-is-refused-at-release`,
`a-run-resolves-its-agents-model-roles`, `a-caller-cannot-set-model-roles`,
`a-role-model-off-the-allowlist-is-dropped-and-the-run-goes-on`,
`the-helper-writes-the-compaction-summary`, `a-failing-helper-summary-falls-back-to-the-main-model`,
`a-run-without-model-roles-uses-one-model`,
`node-model-usage-sums-across-roles`.

## Notes for the build

- Owner answers (coordinator, 2026-12-10): refuse unknown role names, yes; a call naming no model gets the run's model, yes.
- Rejecting role names other than `helper` and `advisor` (JA-R2) is stricter than the design's
  shape list; taken so a typo is never silently ignored.
- `a-guest-cannot-pick-another-model` was dropped: the guest chooses the model it names, and no
  mock script step can make it name another one. JA-R8 is proved by broker unit tests instead.
- A helper call that fails at the provider is recorded as a 0-token `run_models` row under `helper`.
- Memory embeddings go through the memory broker and `view_page` makes no model call, so JA-R8
  does not touch them. Re-check `run_models` readers (`memory_ingest.rs`, `memory_embedding.rs`)
  after the migration.

## Spec changes

| Date | Requirement | Class | Approved by | PR | Note |
|---|---|---|---|---|---|
| 2026-12-10 | JA-R8 | A | coordinator (harness delegation), 2026-12-10 | #430 | Proving scenario `a-guest-cannot-pick-another-model` replaced by broker unit tests; a scenario cannot make the guest name another model. |
| 2026-12-10 | JA-R12 | A | coordinator (harness delegation), 2026-12-10 | #430 | Role models on a process-guest node are any allowed catalog models served as mock under their own ids (as fallback models are), not fixed `mock-helper` / `mock-advisor` names. |
| 2026-12-10 | JA-R13 | B (security tightening, security review F7) | coordinator (harness delegation) | #430 | Helper lane decided by vamd, not the guest's hint. |
