---
feature: page-actions
code: OA
lane: feat/page-actions
phase: 6c
title: Outside-effect actions
status: shipped
shipped_at: 2026-12-09
verified_at: 2026-12-09T07:30Z
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-actions.md on feat/page-actions (sections 2 button with an outside effect, 3 record kinds and confirms, 4 action routes and manifest entry, 5 actions, 6, 8 phase 3, 9 questions 2 and 3); https://claude.ai/artifact/Uk2CXrhYQPBGaozH8auB8P
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # page.json effects check, start and confirm routes, host-started intent, records
  - Squrell-App   # route bridge action to start, host-drawn confirm, result to the frame
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
new_routes:
  - POST /v1/pages/{page_id}/actions/{name}/start
  - POST /v1/pages/{page_id}/actions/confirm/{confirm_id}
changed_routes:
  - GET /v1/pages/{id}   # version.effects: [name] (names only) for app pages, so the app knows which action names are outside effects (OA-R6); class B, Roshan 2026-12-09 03:45Z via coordinator
# page.json `effects` (lane 4 manifest slot) is filled here
depends_on_specs:
  - 6a result = go (else fallback per spike note), lane 4
  - page-actions-1-policy-spike.md (6a, code PS): host-started call through a live session's intent path (PS-R6 to PS-R8).
  - page-apps-1-page-apps.md (lane 4, code AP): `page.json`, live app session lifecycle, call records.
  - page-apps-1-page-apps.md (lane 4, code AP): shared call-record table `page_app_calls` (AP-R7); this phase adds kind `outside_action` (OA-R30).
  - page-protocol-2-page-protocol.md (1b, code PP): bridge v1 `action` and `result`.
  - page-protocol-3-blocks-compiler.md (1c, code BK): action names must be in `page.json` `actions` or `effects` (BK-R55).
locked_decisions_relied_on:
  - Design question 2: the action routes, shapes as in design section 4.
  - Design question 3: every outside effect is confirmed, with no "do not ask again".
  - App pages are Blocks (`page.blocks` + `page.json`); lane 4 leaves `effects` in `page.json` as the slot for this lane (lane 4 design section 3).
  - Intent outcomes are AUTHORIZED with a capability token or SUSPENDED (`proto/vam/v1/vsock_rpc.proto:332-348`); write calls go through the effect journal.
  - Tool args are checked against the pinned tool snapshot (`host_tools.rs:3092`).
---

# 6c: Outside-effect actions

Notes: line numbers are VAM `193165b`. Errors use the body `{code, message, retryable}`, with lane 4's
`errorCode` (`owner_only`, `input_invalid`) where the meaning is the same. The design's
`outside_actions` entry lives in lane 4's `page.json` as the `effects` map, keyed by action name.

## Intent

A button in an app page can do something in an outside system, such as marking a Linear ticket done.
The agent declares it in `page.json` `effects`. The app always draws a confirm with vamd's wording;
on confirm vamd runs the tool in the Space's live session through the normal policy and approval
path, and records it on the receipt and the call records.

## Out of scope

- Own-data actions and handlers (lane 4). Stored-call refresh (6b).
- "Do not ask again" for chosen actions; actions in a host session with no VM (Later).
- Actions by shared viewers (owner only here; lane 3 frames are read-only).

## Requirements

**OA-R1** WHEN `page_publish` checks a `page.json` with a non-empty `effects` map THE SYSTEM SHALL accept it if every entry is valid, in place of lane 4's `effects_not_supported` (AP-R3).
Proves: an-outside-action-runs-after-the-owner-confirms
Status: met

**OA-R2** WHEN an `effects` entry lacks a `label`, has a `tool` other than `{connection, name}` or `{broker, name}`, or has a name outside `[a-z][a-z0-9_]{0,39}` THE SYSTEM SHALL refuse it with `manifest_invalid` and a JSON pointer.
Proves: a-page-with-a-bad-effects-entry-is-refused
Status: met

**OA-R3** WHEN an `effects` name equals an `actions` name THE SYSTEM SHALL refuse it with `manifest_invalid`.
Proves: a-page-with-a-bad-effects-entry-is-refused
Status: met

**OA-R4** WHEN an `args` string holds a `{value}` slot that is not the whole string, or names a value not declared in `values` THE SYSTEM SHALL refuse it with `manifest_invalid`.
Proves: a-page-with-a-bad-effects-entry-is-refused
Status: met

**OA-R5** WHEN `page_publish` compiles `page.blocks` THE SYSTEM SHALL accept a `Button` or `Form` action name found in `effects` as well as in `actions` (BK-R55), so it may name an outside action.
Proves: an-outside-action-runs-after-the-owner-confirms
Status: met

**OA-R6** WHEN the frame sends bridge `action` with a name in the pinned version's `effects` THE SYSTEM SHALL have the app send `POST /v1/pages/{page_id}/actions/{name}/start` with body `{values, idempotency_key}` and a new key, never lane 4's call route.
Proves: the-app-draws-the-outside-action-confirm-with-host-wording
Status: met

**OA-R7** WHEN the owner sends start for a name declared in the pinned version's `effects` with valid values THE SYSTEM SHALL write a call record of kind `outside_action`, status `awaiting_confirm`, `confirm_id` and `expires_at` 5 minutes on, send nothing to the tool, and answer 200 `{confirm_id, expires_at, confirm}`.
Proves: an-outside-action-runs-after-the-owner-confirms
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 200
Status: met

**OA-R8** WHEN vamd builds `confirm` THE SYSTEM SHALL fill `action_label` with the agent's label and `tool_label`, `connection_label`, `effect: "write"` and `args [{name, value}]` with vamd's own text from the built args.
Proves: the-app-draws-the-outside-action-confirm-with-host-wording
Status: met

**OA-R9** WHEN vamd builds the tool args THE SYSTEM SHALL take them only from the pinned manifest's `args`, putting each value into its whole-string slot, and nothing else from the frame.
Proves: Unproven (unit test: vam-orchestrator outside action args build)
Status: met

**OA-R10** WHEN a start repeats the body's `idempotency_key` for the same page and caller THE SYSTEM SHALL return the first confirm and write no second record.
Proves: Unproven (unit test: vam-orchestrator outside action start idempotency)
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 200
Status: met

**OA-R11** WHEN the caller of start is not the page owner THE SYSTEM SHALL answer 403 `owner_only`.
Proves: only-the-owner-can-start-confirm-or-cancel-an-outside-action
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 403
Status: met

**OA-R12** WHEN the page does not exist or the name is not in the pinned version's `effects` THE SYSTEM SHALL answer 404.
Proves: an-outside-action-not-in-the-pinned-version-or-with-bad-values-is-refused
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 404
Status: met

**OA-R13** WHEN the values fail the declared `values` shape or the tool's input schema in the pinned tool snapshot, or are over 16 KiB, THE SYSTEM SHALL answer 400 `input_invalid`.
Proves: an-outside-action-not-in-the-pinned-version-or-with-bad-values-is-refused
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 400
Status: met

**OA-R14** WHEN the connection is gone or `needs_reauth`, or the tool is not a host tool, THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `connection_gone`, `needs_reauth` or `not_host_tool`.
Proves: Unproven (unit test: vam-orchestrator outside action start preconditions)
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 409
Status: met

**OA-R15** WHEN the caller is over lane 4's call rate cap for the page (AP-R16, shared with own-data calls) THE SYSTEM SHALL answer 429 with `Retry-After`.
Proves: Unproven (unit test: vam-orchestrator outside action rate)
Contract: POST /v1/pages/{page_id}/actions/{name}/start, 429
Status: met

**OA-R16** WHEN start answers 200 THE SYSTEM SHALL have the app draw the confirm outside the frame, frame `inert`, the agent's label in quotes and every other line as given by vamd, with Confirm and Cancel only and no "do not ask again".
Proves: the-app-draws-the-outside-action-confirm-with-host-wording
Status: met

**OA-R17** WHEN the same outside action is pressed again THE SYSTEM SHALL start and confirm it anew, with no remembered consent.
Proves: the-app-draws-the-outside-action-confirm-with-host-wording
Status: met

**OA-R18** WHEN the owner sends `POST /v1/pages/{page_id}/actions/confirm/{confirm_id}` `{decision: "cancel"}` THE SYSTEM SHALL set the record `cancelled`, send nothing, and answer 200 `{status: "cancelled", record_id}`.
Proves: an-outside-action-that-is-cancelled-or-left-unanswered-sends-nothing
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R19** WHEN the decision is `confirm` THE SYSTEM SHALL use the Space's live session, starting one as lane 4 does if none is live, and send a host-started `ToolIntentRequest` with caller the owner through that session's intent path.
Proves: an-outside-action-runs-after-the-owner-confirms
Status: met

**OA-R20** WHEN the policy answers AUTHORIZED THE SYSTEM SHALL run the tool with the capability token through the effect journal, idempotency key from `confirm_id`, and answer 200 `{status: "done", result_summary, record_id}`.
Proves: an-outside-action-runs-after-the-owner-confirms
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R21** WHEN the policy answers SUSPENDED THE SYSTEM SHALL raise a normal approval request, answer 200 `{status: "pending_approval", approval_request_id, record_id}`, and run the tool only on approve.
Proves: an-outside-action-the-policy-asks-about-waits-for-approval
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R22** WHEN the policy denies the call THE SYSTEM SHALL set the record `denied`, send nothing, and answer 200 `{status: "denied", record_id}`.
Proves: an-outside-action-the-policy-denies-is-shown-as-denied
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R31** WHEN the approval raised by OA-R21 is denied or times out THE SYSTEM SHALL set the record `denied` and send nothing.
Proves: Unproven (unit test: vam-orchestrator outside action approval denied or timed out)
Status: met

**OA-R23** WHEN the session cannot start THE SYSTEM SHALL set the record `failed`, send nothing, and answer 200 `{status: "failed", record_id}`.
Proves: Unproven (unit test: vam-orchestrator outside action session start fails)
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R32** WHEN the authorized tool call fails THE SYSTEM SHALL set the record `failed` and answer 200 `{status: "failed", record_id}`.
Proves: Unproven (unit test: vam-orchestrator outside action tool call fails)
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 200
Status: met

**OA-R24** WHEN a confirm is not answered within 5 minutes THE SYSTEM SHALL set it `expired`, send nothing, and answer a later decision with 410 `Gone`.
Proves: an-outside-action-that-is-cancelled-or-left-unanswered-sends-nothing
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 410
Status: met

**OA-R25** WHEN the `confirm_id` is unknown, or its page or Space was deleted, THE SYSTEM SHALL answer 404.
Proves: Unproven (unit test: vam-orchestrator outside action confirm unknown)
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 404
Status: met

**OA-R33** WHEN anyone other than the Space owner sends a confirm or cancel decision THE SYSTEM SHALL answer 404 with the same body as an unknown `confirm_id` and change nothing.
Proves: only-the-owner-can-start-confirm-or-cancel-an-outside-action
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 404
Status: met

**OA-R26** WHEN a decision is sent for a confirm already decided THE SYSTEM SHALL answer 409 and send nothing more.
Proves: a-retried-outside-action-confirm-never-sends-twice
Contract: POST /v1/pages/{page_id}/actions/confirm/{confirm_id}, 409
Status: met

**OA-R27** WHEN the session or VM ends after the journal row is `sent` THE SYSTEM SHALL reconcile the outcome as for any write and never send it again blindly.
Proves: a-retried-outside-action-confirm-never-sends-twice
Status: met

**OA-R30** WHEN vamd starts THE SYSTEM SHALL add to lane 4's shared `page_app_calls` (AP-R7) kind `outside_action`, nullable columns `confirm_id` and `expires_at`, and statuses `awaiting_confirm`, `cancelled`, `expired`, `denied`, `pending_approval` and `done`.
Proves: Unproven (unit test: vam-orchestrator outside_action call record kind)
Status: met

**OA-R28** WHEN an outside action ends THE SYSTEM SHALL update its call record with page, tool, connection or broker, args digest, status, reason, bytes and time, and leave the normal decision row and journal row so it shows on the session's receipt.
Proves: an-outside-action-runs-after-the-owner-confirms
Status: met

**OA-R29** WHEN the confirm route answers or the confirm is cancelled THE SYSTEM SHALL have the app send bridge `result {clickId, ok, message}` to the frame, `ok` true only for `done`, with host text for the other statuses.
Proves: the-app-draws-the-outside-action-confirm-with-host-wording
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process, connector mocked; 8 scenarios, merged from the first 11 listed):
- `an-outside-action-runs-after-the-owner-confirms`
- `a-page-with-a-bad-effects-entry-is-refused`
- `an-outside-action-not-in-the-pinned-version-or-with-bad-values-is-refused`
- `only-the-owner-can-start-confirm-or-cancel-an-outside-action`
- `an-outside-action-that-is-cancelled-or-left-unanswered-sends-nothing`
- `an-outside-action-the-policy-asks-about-waits-for-approval`
- `an-outside-action-the-policy-denies-is-shown-as-denied`
- `a-retried-outside-action-confirm-never-sends-twice`

Squrell-App `e2e/outside-actions.spec.ts`, Desktop Web, vamd mocked:
- `the-app-draws-the-outside-action-confirm-with-host-wording`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | OA-R7 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | `effects` `values` also take `5.0` (UA-R11). |
| 2026-12-09 | OA-R11, OA-R12, OA-R13, OA-R18, OA-R24, OA-R33 (`Proves:` lines) | A | coordinator, under Roshan's standing approval | | 11 scenarios merged into 8, proof only |
| 2026-12-09 | `GET /v1/pages/{id}` `version.effects` | B | Roshan 2026-12-09 03:45Z (via coordinator) | | App pages return `version.effects: [name]` (names only), so the app knows which action names are outside effects (OA-R6) |
| 2026-12-09 | playbook step id `outside-action` reserved | A | release review (CodeRabbit on VAM #385) | | A playbook step may not be named `outside-action`, so an approval with that step id is always an outside action's (OA-R21) |
| 2026-12-09 | `POST /v1/pages/{page_id}/actions/{name}/start` idempotency | A | coordinator, under Roshan's standing approval | | Idempotency of the start route mirrors lane 4's call route: a key reused with other values is 409 `idempotency_conflict`; a missing or invalid key is 400 `idempotency_key_missing` / `idempotency_key_invalid`; a replay is answered from the record and skips the rate limit |
| 2026-12-09 | OA-R20, OA-R21, OA-R26 (`then` of an-outside-action-runs-after-the-owner-confirms, an-outside-action-the-policy-asks-about-waits-for-approval, a-retried-outside-action-confirm-never-sends-twice) | A | coordinator, under Roshan's standing approval (05:48Z) | | `mock-requests` on `/mcp` counts only requests `with: tool=save_issue` (one MCP call is several requests at that path), proof only |
| 2026-12-09 | OA-R1, OA-R5, OA-R7, OA-R19, OA-R20, OA-R26, OA-R27, OA-R28 (`then` of an-outside-action-runs-after-the-owner-confirms, a-retried-outside-action-confirm-never-sends-twice) | B | coordinator, under Roshan's standing approval (05:48Z) | | approve step added; Linear save_issue is connector-ask; behaviour unchanged (the confirm answers `pending_approval`, the owner approves, then the call is sent once; page confirm and connector ask stay two gates) |
| 2026-12-30 | OA-R11 | B | Roshan 2026-12-30 18:53Z | | 404 without access (TA-R46). From `team-apps/2-levels.md`. |
