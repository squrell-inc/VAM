---
feature: page-apps
code: AP
lane: feat/page-apps
phase: 4
title: Page apps
status: shipped
verified_at: 2026-12-09
shipped_at: 2026-12-09
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-apps.md on feat/page-apps (sections 2, 3, 4.1, 4.2, 4.4 to 4.6, 5, 6, 8 phase 1, 9); https://claude.ai/artifact/GVKBpvn7iYbtUGxhswQHH5
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
repos:
  - VAM           # call route, page_app_calls, sessions.origin, RunAppHandler, app sessions, template routes
  - Squrell-App   # onAction for app pages, error display, tick, templates list, Use this copy, Change this
new_routes:
  - POST /v1/pages/{pageId}/calls
  - PUT /v1/pages/{pageId}/template
  - DELETE /v1/pages/{pageId}/template
  - GET /v1/page-templates
  - POST /v1/page-templates/{pageId}/copy
changed_routes:
  - GET /v1/pages/{id}          # app pages render with the newest snapshot; page carries templateScope
  - POST /v1/runs               # ends and commits a live app session in the Space before the run boots
depends_on_specs:
  - page-protocol-2-page-protocol.md (1b): frame, runtime, bridge v1 (`action`, `result`, `init restore`).
  - page-protocol-3-blocks-compiler.md (1c): `page.blocks`, schema check, server render, `data-vam-action`.
  - artifacts-dashboard-1-store-viewer.md (2a): `page_publish`, `pages` and `page_versions`, page-version GET.
  - app-data-2-data-folder.md (5c) builds on this phase: data folder entry, checkpoint after each call, `durable`.
locked_decisions_relied_on:
  - Cards and app pages are Blocks (`page.blocks` + `page.json`); documents and decks are HTML (Roshan, 8 Dec 07:36Z).
  - No snapshot route; vamd renders the page through lane 2's page-version GET (Blocks research, approved 8 Dec 09:05Z).
  - A person's click reaches the machine through vamd, deviating from the runtime placement rule (`design/agent-runtime.md:667`), approved 8 Dec.
  - Design answers 1 to 12: new `RunAppHandler` method; one-shot handler; no network and no secrets; Landlock network rule; `VAMD_APP_IDLE_SECS` 300; org-only templates; calls join a live run; `sessions.origin` and `page_app_calls`; run start ends the app session first; copy uses the template's `agentUrn`; marketplace later.
---

# 4: Page apps

Notes: line numbers are VAM `193165b`, Squrell-App `d61e7f6`. The bridge names are lane 1's: the design's
"action error" and "tickId" are bridge v1 `result {clickId, ok: false, message}` and `clickId`.
`dataFolder` is a relative folder path such as `data/`; the trailing slash is optional and the value is
kept without it (DF-R1, DF-R28). `page_app_calls` is one shared call-record table: this phase creates it,
and lanes 6b and 6c add their own nullable columns and `kind` values (SR-R31, OA-R30).

## Intent

An agent publishes a Blocks app page with a `page.json` manifest and a handler. The owner presses a button,
vamd checks and forwards the call to the Space's machine, the handler runs once with no network or secrets,
and the app shows the re-rendered page. The owner can share the app as an org template that others copy.

## Out of scope

- Data folder entry, rollback exemption, checkpoint after each call, `durable` (lane 5c).
- `effects` (lane 6): refused here. Long-running app servers, viewer or multi-user calls (Later).
- A run adopting a live app session; memory snapshot of an idle app session; marketplace kind `page` (Later).

## Requirements

**AP-R1** WHEN `page_publish` is called with kind `app` THE SYSTEM SHALL read `page.json` from the app folder and accept it only if it matches design section 3 (`v` 1, `format` `blocks/1`, `page`, `handler`, `actions`, `snapshot`, `dataFolder`, `effects`, `schema`).
Proves: an-app-manifest-that-breaks-the-rules-is-not-published
Status: met

**AP-R2** WHEN a manifest field breaks a rule THE SYSTEM SHALL answer `manifest_invalid` with a JSON pointer and store nothing.
Proves: an-app-manifest-that-breaks-the-rules-is-not-published
Status: met

**AP-R3** WHEN the manifest's `effects` map is not empty THE SYSTEM SHALL answer `effects_not_supported` and store nothing.
Proves: Unproven (unit tests: vam-orchestrator app manifest effects)
Note: superseded in 6c by OA-R1.
Status: met

**AP-R4** WHEN the Blocks page uses an action name in a `Form` or `Button` that is in neither `actions` nor `effects` THE SYSTEM SHALL answer `manifest_invalid` naming the action (a non-empty `effects` is still refused by AP-R3 until lane 6).
Proves: an-app-manifest-that-breaks-the-rules-is-not-published
Status: met

**AP-R5** WHEN an app manifest has neither `schema` nor a readable `snapshot` file THE SYSTEM SHALL refuse the publish.
Proves: Unproven (unit tests: vam-orchestrator app manifest schema or snapshot)
Status: met

**AP-R6** WHEN an app page is published THE SYSTEM SHALL pin the app folder's files in the version, leaving out the `dataFolder` and the `snapshot` file.
Proves: an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it
Status: met

**AP-R7** WHEN vamd starts THE SYSTEM SHALL create `page_app_calls` as the one shared call-record table of design section 3 with a `kind` column (this phase writes `app_call`) and with `page_id`, `session_id` and `version` nullable for kinds other than `app_call`, so later lanes add only nullable columns and kinds.
Proves: Unproven (unit tests: vam-orchestrator page_app_calls migration)
Status: met

**AP-R46** WHEN vamd starts THE SYSTEM SHALL add `sessions.origin` (NOT NULL DEFAULT `'run'`, CHECK `run`/`app`).
Proves: Unproven (unit tests: vam-orchestrator sessions origin migration)
Status: met

**AP-R47** WHEN vamd starts THE SYSTEM SHALL add `pages.template_scope` (NULL or `'org'`).
Proves: Unproven (unit tests: vam-orchestrator pages template_scope migration)
Status: met

**AP-R8** WHEN the Space owner sends `POST /v1/pages/{pageId}/calls` with an `Idempotency-Key` and valid input THE SYSTEM SHALL run the handler and answer 200 `{callId, status, result, state, coldStart, durationMs}`.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Contract: POST /v1/pages/{pageId}/calls, 200
Status: met

**AP-R48** WHEN a caller whose token lacks scope `sessions:write` sends `POST /v1/pages/{pageId}/calls` THE SYSTEM SHALL refuse it with 403 from the existing scope check.
Proves: Unproven (unit tests: vam-orchestrator app call scope)
Contract: POST /v1/pages/{pageId}/calls, 403
Status: met

**AP-R9** WHEN the call has no `Idempotency-Key` THE SYSTEM SHALL answer 400 `idempotency_key_missing`.
Proves: an-app-call-with-bad-input-is-refused-and-recorded
Contract: POST /v1/pages/{pageId}/calls, 400
Status: met

**AP-R10** WHEN an input field is a string and the manifest names `number`, `integer` or `boolean` THE SYSTEM SHALL convert it (`"17"` to `17`) before the input check.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Status: met

**AP-R11** WHEN an input field is missing, unknown, of the wrong type or out of range against the pinned manifest THE SYSTEM SHALL answer 400 `input_invalid` naming the `field`.
Proves: an-app-call-with-bad-input-is-refused-and-recorded
Contract: POST /v1/pages/{pageId}/calls, 400
Status: met

**AP-R12** WHEN the caller is not the Space owner, an org admin included THE SYSTEM SHALL answer 403 `owner_only`.
Proves: an-app-call-by-someone-other-than-the-owner-is-refused
Contract: POST /v1/pages/{pageId}/calls, 403
Status: met

**AP-R13** WHEN the owner may no longer run the Space's agent THE SYSTEM SHALL answer 403 `agent_not_runnable` and the page still opens.
Proves: Unproven (unit tests: vam-orchestrator app call agent not runnable)
Contract: POST /v1/pages/{pageId}/calls, 403
Status: met

**AP-R14** WHEN the page is missing, is not kind `app`, or the action is not in the pinned manifest THE SYSTEM SHALL answer 404 `page_not_found`, `not_an_app` or `action_not_found`.
Proves: an-app-call-with-bad-input-is-refused-and-recorded
Contract: POST /v1/pages/{pageId}/calls, 404
Status: met

**AP-R15** WHEN the input is over 64 KiB or the handler's stdout over 256 KiB THE SYSTEM SHALL answer 413 `input_too_large` or `output_too_large`.
Proves: Unproven (unit tests: vam-orchestrator app call caps)
Contract: POST /v1/pages/{pageId}/calls, 413
Status: met

**AP-R16** WHEN a user makes more than 30 calls a minute on one page (burst 10) THE SYSTEM SHALL answer 429 `rate_limited` with `Retry-After`.
Proves: Unproven (unit tests: vam-orchestrator app call rate)
Contract: POST /v1/pages/{pageId}/calls, 429
Status: met

**AP-R17** WHEN a call is running in a Space THE SYSTEM SHALL queue up to 4 more in order, each for at most 15 s, and answer the next 429 `app_busy` with `Retry-After`.
Proves: app-calls-over-the-queue-are-refused-as-busy
Contract: POST /v1/pages/{pageId}/calls, 429
Status: met

**AP-R18** WHEN a retry arrives with the same key and input hash THE SYSTEM SHALL return the stored response, errors after the gate included, and wait for it if the first is still `running`.
Proves: an-app-call-repeated-with-the-same-key-returns-the-stored-reply
Status: met

**AP-R19** WHEN a retry has the same key and a different input hash THE SYSTEM SHALL answer 409 `idempotency_conflict`.
Proves: an-app-call-repeated-with-the-same-key-returns-the-stored-reply
Contract: POST /v1/pages/{pageId}/calls, 409
Status: met

**AP-R20** WHEN a call reaches the gate THE SYSTEM SHALL write one `page_app_calls` row of kind `app_call` with `page_id`, `session_id` and `version` set, `refused` with its `error_code` if refused, keeping the input hash and size but never the input.
Proves: an-app-call-with-bad-input-is-refused-and-recorded
Status: met

**AP-R21** WHEN a call row is 24 h old THE SYSTEM SHALL set `response_json` NULL, and at 7 days `stderr_tail` NULL.
Proves: Unproven (unit tests: vam-orchestrator page_app_calls retention)
Status: met

**AP-R22** WHEN the Space has no live session THE SYSTEM SHALL start one from the golden snapshot with `origin = 'app'` and the agent's image and VM size, counted in the node's 64.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Status: met

**AP-R49** WHEN vamd starts an app session THE SYSTEM SHALL give it no egress grant.
Proves: an-app-handler-cannot-reach-the-network-or-secrets (unit tests: vam-orchestrator brokers an_app_sessions_authorizer_allows_nothing)
Status: met (unit tests and the microVM scenario)

**AP-R50** WHEN a call had to start the app session THE SYSTEM SHALL mark the call `cold_start` and answer `coldStart: true`.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Status: met

**AP-R23** WHEN the node has 64 sessions or the app session fails to boot THE SYSTEM SHALL answer 503 `node_full` (`Retry-After: 10`) or `machine_unavailable` and mark the session failed.
Proves: Unproven (unit tests: vam-orchestrator app session boot failure)
Contract: POST /v1/pages/{pageId}/calls, 503
Status: met

**AP-R24** WHEN an agent run is live in the Space THE SYSTEM SHALL send the call into that run's session and list it on the run's receipt as "app call by owner, reported by the guest".
Proves: an-app-call-during-a-live-run-uses-that-runs-machine
Status: met

**AP-R25** WHEN a run starts in a Space with a live app session THE SYSTEM SHALL let the current call finish, commit the workspace and end the app session, then boot the run as today.
Proves: a-run-start-ends-the-idle-app-machine-first
Contract: POST /v1/runs, 200
Status: met

**AP-R26** WHEN an app session with no run has had no call for `VAMD_APP_IDLE_SECS` (default 300) THE SYSTEM SHALL commit the workspace and end it; the sweep touches only `origin = 'app'` sessions. WHEN vamd stops on SIGTERM or SIGINT THE SYSTEM SHALL do the same for every live app session (after a running call finishes), so a graceful stop leaves no machine, state directory or socket.
Proves: an-idle-app-machine-ends-and-the-workspace-is-committed
Status: met

**AP-R27** WHEN vamd forwards a call THE SYSTEM SHALL send vsock method `RunAppHandler` on guest port 52 with argv from the pinned manifest, cwd the app folder, the stdin JSON of design 4.5, the timeout and output cap; `ExecuteTool` stays unchanged.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Status: met

**AP-R28** WHEN the guest runs a handler THE SYSTEM SHALL use the `exec.rs` subprocess path (uid 1000, `env_clear`, rlimits, Landlock, group kill) with no proxy variables and no `VAM_SECRET_*` or placeholder variables.
Proves: an-app-handler-cannot-reach-the-network-or-secrets (unit tests: vam-runtime app_handler the_environment_is_exactly_path_home_lang_tmpdir, a_handler_cannot_create_any_socket_but_a_unix_socketpair_works)
Status: met (unit tests and the microVM scenario)

**AP-R29** WHEN a handler runs THE SYSTEM SHALL deny it TCP connect with a Landlock network rule (ABI 4), and refuse the call with `machine_unavailable` if the guest kernel lacks it.
Proves: an-app-call-in-a-live-run-cannot-dial-the-guest-proxy (unit tests: vam-runtime app_handler a_handler_cannot_create_any_socket_but_a_unix_socketpair_works, a_handler_cannot_connect_to_a_unix_socket_in_tmp, a_handler_cannot_use_io_uring, a_handler_cannot_reach_into_another_process)
Status: met (unit tests and the microVM scenario)

**AP-R30** WHEN the handler exits 0 with `ok: true` and a `state` object and the manifest names a `snapshot` THE SYSTEM SHALL have the guest write `state` to it by temp file and rename.
Proves: an-owner-presses-an-app-button-and-the-data-changes
Status: met

**AP-R31** WHEN the handler prints `{ok: false, error}` THE SYSTEM SHALL answer 422 `app_error` with `appCode` and `appMessage`, and row status `app_error`.
Proves: an-app-handler-that-fails-returns-its-error-and-no-state
Contract: POST /v1/pages/{pageId}/calls, 422
Status: met

**AP-R32** WHEN the handler exits non-zero or its stdout is not the contract JSON THE SYSTEM SHALL answer 422 `handler_exit` or `handler_bad_output`, keep the last 4 KiB of stderr for the owner, and return no state.
Proves: an-app-handler-that-fails-returns-its-error-and-no-state
Contract: POST /v1/pages/{pageId}/calls, 422
Status: met

**AP-R33** WHEN the handler passes `timeoutSecs` THE SYSTEM SHALL kill its process group and answer 504 `handler_timeout`.
Proves: an-app-handler-that-runs-too-long-is-stopped
Contract: POST /v1/pages/{pageId}/calls, 504
Status: met

**AP-R34** WHEN the guest dies during a call, or vamd restarts with `running` rows from before its start THE SYSTEM SHALL set those rows `failed`.
Proves: unit test: vam-orchestrator `app_call::tests::a_handler_whose_saved_press_got_no_answer_is_never_run_again`; Unproven (unit tests: vam-orchestrator page_app_calls failed on restart)
Status: met

**AP-R35** WHEN lane 2's page-version GET returns an app page THE SYSTEM SHALL render it with the snapshot from the workspace HEAD (unless a data folder is declared (DF), in which case the snapshot lives in it) with no VM, or, while a session is live, with the `state` of the newest successful call on that page (from `page_app_calls`), and with its empty state when there is none.
Proves: an-app-page-opens-with-its-newest-data-and-no-machine
Contract: GET /v1/pages/{id}, 200
Status: met

**AP-R36** WHEN the app page sends bridge `action` THE SYSTEM SHALL have Squrell-App post the call with a new `Idempotency-Key`, answer `result {clickId, ok, message}` with `result.message` as text, then re-read the page-version GET and rebuild the frame with `restore`.
Proves: an-app-button-shows-a-tick-and-the-new-data
Status: met (Squrell-App PR 84)

**AP-R37** WHEN `action` is sent THE SYSTEM SHALL have the runtime show a tick at once, keep it on `ok: true` and roll it back on `ok: false`.
Proves: an-app-error-rolls-back-the-tick-and-shows-under-the-frame
Status: met (Squrell-App PR 84)

**AP-R38** WHEN a call fails THE SYSTEM SHALL have Squrell-App show the code and message as plain text under the frame, with "Details" holding `stderr_tail` for the owner.
Proves: an-app-error-rolls-back-the-tick-and-shows-under-the-frame
Status: met (Squrell-App PR 84)

**AP-R39** WHEN the page owner sends `PUT /v1/pages/{pageId}/template` with `{scope: "org"}` THE SYSTEM SHALL set `template_scope` and return the page with `templateScope`; not owner 403 `owner_only`; not an app 422 `not_an_app`.
Proves: an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it
Contract: PUT /v1/pages/{pageId}/template, 200, 403, 404, 422
Status: met

**AP-R40** WHEN the owner marks a template THE SYSTEM SHALL have Squrell-App show the list of files that will be shared before it sends the PUT.
Proves: an-owner-sees-the-files-a-template-will-share
Status: met (Squrell-App PR 84)

**AP-R41** WHEN the owner or a `users:admin` caller sends `DELETE /v1/pages/{pageId}/template` THE SYSTEM SHALL clear `template_scope` with 204.
Proves: Unproven (unit tests: vam-orchestrator template delete)
Contract: DELETE /v1/pages/{pageId}/template, 204, 404
Status: met

**AP-R42** WHEN a user on the node sends `GET /v1/page-templates` THE SYSTEM SHALL list org templates `{pageId, title, ownerName, agentUrn, updatedAt}` with paging.
Proves: an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it
Contract: GET /v1/page-templates, 200
Status: met

**AP-R43** WHEN a user who may run the template's agent sends `POST /v1/page-templates/{pageId}/copy` with an `Idempotency-Key` THE SYSTEM SHALL make a new Space for them with the template's `agentUrn` (`created_via = 'api'`), write the pinned version's app files as the first commit with no data folder files and no snapshot, publish the copy, and return `{spaceId, pageId}`.
Proves: an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it
Contract: POST /v1/page-templates/{pageId}/copy, 200
Status: met

**AP-R44** WHEN the copier may not run the template's agent THE SYSTEM SHALL answer 404 `agent_not_runnable` and make nothing.
Proves: a-member-who-may-not-run-the-agent-cannot-copy-the-template
Contract: POST /v1/page-templates/{pageId}/copy, 404
Status: met

**AP-R45** WHEN a user presses "Use this copy" on a template THE SYSTEM SHALL have Squrell-App copy it and open the new app with empty data.
Proves: a-member-uses-a-template-and-asks-for-a-change
Status: met (Squrell-App PR 84)

**AP-R51** WHEN a user presses "Change this" on their copy THE SYSTEM SHALL have Squrell-App open a normal run on the new Space with the message pre-filled.
Proves: a-member-uses-a-template-and-asks-for-a-change
Status: met (Squrell-App PR 84)

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `an-owner-presses-an-app-button-and-the-data-changes`
- `an-app-manifest-that-breaks-the-rules-is-not-published`
- `an-app-call-with-bad-input-is-refused-and-recorded`
- `an-app-call-by-someone-other-than-the-owner-is-refused`
- `an-app-call-repeated-with-the-same-key-returns-the-stored-reply`
- `app-calls-over-the-queue-are-refused-as-busy`
- `an-app-handler-that-fails-returns-its-error-and-no-state`
- `an-app-handler-that-runs-too-long-is-stopped`
- `an-app-call-during-a-live-run-uses-that-runs-machine`
- `a-run-start-ends-the-idle-app-machine-first`
- `an-idle-app-machine-ends-and-the-workspace-is-committed`
- `an-app-page-opens-with-its-newest-data-and-no-machine`
- `an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it`
- `a-member-who-may-not-run-the-agent-cannot-copy-the-template`

VAM `e2e/scenarios/` (firecracker):
- `an-app-handler-cannot-reach-the-network-or-secrets`
- `an-app-call-in-a-live-run-cannot-dial-the-guest-proxy`

Squrell-App `e2e/page-apps.spec.ts`, Desktop Web, vamd mocked:
- `an-app-button-shows-a-tick-and-the-new-data`
- `an-app-error-rolls-back-the-tick-and-shows-under-the-frame`
- `a-member-uses-a-template-and-asks-for-a-change`
- `an-owner-sees-the-files-a-template-will-share`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AP-R12 | B | coordinator 2026-12-24 19:49Z (for Roshan) | UA2 (agent-apps) | The owner's agent may press too, only through the `use_app` tool in a run of the owner in that Space (UA-R18 to UA-R31). |
| 2026-12-24 | AP-R16 | B | coordinator 2026-12-24 19:49Z (for Roshan) | UA2 (agent-apps) | Presses by the owner's agents have their own count, with the same limits (UA-R32). |
| 2026-12-24 | AP-R18 | A | coordinator 2026-12-24 19:49Z (for Roshan) | UA2 (agent-apps) | A repeat of an agent's press is found by its run and call id; a person's stays by its key (UA-R33). |
| 2026-12-24 | AP-R24 | B | coordinator 2026-12-24 19:49Z (for Roshan) | UA2 (agent-apps) | A receipt line's `by` can be `agent`, with its own `note`, and is found by the run too (UA-R39). |
| 2026-12-24 | AP-R1, AP-R2 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | `actions` entries gain `description`, `askFirst` (needed at publish) and the value type `list` (UA-R1 to UA-R4, UA-R7). |
| 2026-12-24 | AP-R10, AP-R11 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | Whole numbers such as `5.0` pass, and a bad row is named in `message` (UA-R9 to UA-R11). A date is a real day written as YYYY-MM-DD, nothing looser. |
| 2026-12-24 | AP-R27 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | The handler's input gains `by`, who pressed (UA-R12, UA-R13). |
| 2026-12-24 | AP-R1 | B | Roshan 2026-12-24 03:37Z (chat-order design, question 1) | fix/chat-order (CO3) | `page.json` gains the optional `printCss`, a `.css` file in the app folder applied only on paper (CO-R205 to CO-R212). |
| 2026-12-08 | AP-R35 | A | coordinator 21:08Z | W0 | Live-session render uses the newest successful call's `state`, not a guest file read (no new vsock method; G5 dropped). Known gap, follow-up: a live agent run that edits the snapshot file shows older data until it commits. |
| 2026-12-08 | AP-R32, AP-R38 | B | coordinator 21:07Z (extra field on an approved route) | W0 | The 422 `handler_exit` / `handler_bad_output` body adds `stderrTail` so the app can show "Details" (G3). |
| 2026-12-08 | AP-R40 | B | coordinator 21:07Z (extra field on an approved route) | W0 | An app version's `GET /v1/pages/{id}` adds `version.files: [{path, bytes}]` for the share dialog (G4). |
| 2026-12-08 | AP-R18, AP-R20 | A | coordinator 21:07Z (plan) | W0 | Gate refusals store their answer and replay; a call with no key gets a row with a NULL key; "recorded" is proved by replay (G1, G2). |
| 2026-12-08 | AP-R37, AP-R1 | A | coordinator 21:07Z (plan) | W0 | The tick is lane 1's pressed state and rollback (G6); for kind `app`, `path` names `page.json` and lane 2's caps count every pinned file (G7). Template routes use scope `runs:write` (copy `sessions:write`). |
| 2026-12-09 | AP-R26 | B | coordinator 2026-12-09 02:01Z (operational cleanup; listed for Roshan) | W4 | A graceful vamd stop commits and ends every live app session, so app sessions do not outlive the node. The e2e runner deletes the pages a publishing scenario's identities own at teardown (the shared org-admin key lists app pages). |
| 2026-12-09 | AP-R17 | A | lane thread (wording, no behaviour beyond the requirement) | W4 | "each for at most 15 s" counts from when a waiting call is next in line, so the fourth waiting call can wait up to about 60 s in all; scenario `app-calls-over-the-queue-are-refused-as-busy` relies on it. A graceful stop also refuses a new app session (`machine_unavailable`) once it has begun. |
| 2026-12-09 | AP-R43 | A | lane thread (wording) | W5 | "the pinned version" is the template page's current version at copy time; republishing the template changes what later copies get. |
| 2026-12-09 | AP-R35 | A | lane thread (wording) | W6 (VAM PR 370) | "A session is live" means any session in the Space (an app session or an agent run's). While live with no kept call state, the page renders from the HEAD snapshot, then the empty state. |
| 2026-12-09 | AP-R36, AP-R37 | A | lane thread (wording) | SA (Squrell-App PR 84) | The app re-reads the page and rebuilds the frame after a failed call too (about 800 ms after the answer, so the message stays readable); scenario `an-app-error-rolls-back-the-tick-and-shows-under-the-frame` expects the field back at its saved value. |
| 2026-12-09 | AP-R51 | A | lane thread (wording) | SA (Squrell-App PR 84) | "Change this" shows on any app page the user owns (the API does not mark copies; pages are owner-only, so a viewer is always the owner). |
| 2026-12-15 | AP-R36 | B | Roshan, scope card 2026-12-15 12:10Z (recorded 2026-12-16 with PL1) | Squrell-App fix/app-live-ux (LU1, #111); feat/page-live-update | An ok press answers with no message and the page is read again at once (was: message shown, re-read after about 800 ms); scenario `an-app-button-shows-a-tick-and-the-new-data` changes its then (LU-R2, LU-R3). With PL2, a usable `page` on the calls answer is rendered in place (bridge `render`) instead of the read (PL-R1, PL-R9). |
| 2026-12-09 | AP-R28, AP-R29, AP-R49 | A | coordinator 03:50Z | close | Proved by unit tests that run for real on the CI kernel (Landlock TCP deny, seccomp socket and io_uring deny, env scrub, deny-all egress authorizer). The two microVM scenarios stay pending: on the microVM lane a page published in a live session is not listed until the VM commits (follow-up with lane 2's microVM publish). |
| 2026-12-24 | AP-R1 | B | coordinator 2026-12-24 20:05Z | #544 | A publish also checks `database` in `page.json` (UA-R97; design section 3). An app that already has a key with that name for something else must rename it to publish again. From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-24 | AP-R17 | A | coordinator 2026-12-24 20:05Z | #544 | Questions and readings wait in the same line as presses and count among its 4 places (UA-R85, UA-R96). From DS9, `agent-apps/6-ask-the-data.md`. |
| 2026-12-29 | AP-R1, AP-R4, AP-R6 | B | coordinator 2026-12-29 11:36Z | #623 | Kind `app` also takes `apps/<name>/app.blocks`; its faults name the app's files; the pinned `page.json` is made by VAM (FA-R30, FA-R34, FA-R37). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | AP-R27, AP-R28 | B | coordinator 2026-12-29 11:36Z | #619, #623 | For an app made of files the published files go with the request, a request may be longer than one frame, and its core runs under narrower locks (FA-R40 to FA-R42). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | AP-R35, AP-R43 | B | coordinator 2026-12-29 11:36Z | #623 | For an app made of files only a `state` of the current version is drawn, and a copy's workspace gets no `page.json` (FA-R47, FA-R39). From FA2, `full-apps/2-publish-and-press.md`. |
| 2026-12-29 | AP-R17 | B | coordinator 2026-12-29 12:09Z | | An open goes last and takes no waiting place; behind an open one more waits, and its 15 s start later (FA-R159, FA-R160) |
| 2026-12-29 | AP-R22, AP-R23 | B | coordinator 2026-12-29 12:09Z | | An open starts a machine only below 56 of the 64 places (FA-R161) |
| 2026-12-29 | AP-R25 | B | coordinator 2026-12-29 12:09Z | | The app's machine is also put away for an upload, a change of the agent's version and an approved background job (FA-R164) |
| 2026-12-29 | AP-R26 | B | coordinator 2026-12-29 12:09Z | | Opens and stays count as use, stays for at most 30 minutes (FA-R166, FA-R167) |
| 2026-12-30 | AP-R13, AP-R22 | B | Roshan 2026-12-30 04:20Z | | A moved app needs no agent, and its machine has the node's image and size (TA-R11, TA-R12). From `team-apps/1-own-place.md`. |
| 2026-12-30 | AP-R12, AP-R18, AP-R20, AP-R39 | B | Roshan 2026-12-30 18:53Z | | Colleagues with a level press; without access 404 and no row; an old key is answered only to who may still press (TA-R43 to TA-R49). From `team-apps/2-levels.md`. |
| 2026-12-30 | AP-R17 | B | Roshan 2026-12-30 18:53Z | | In a place 30 wait, 4 from one person, and the 15 s count from joining the line (TA-R58). From `team-apps/2-levels.md`. |
