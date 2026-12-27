---
feature: page-actions
code: SR
lane: feat/page-actions
phase: 6b
title: Stored-call refresh
status: shipped
shipped_at: 2026-12-09
verified_at: 2026-12-09T09:40Z
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-actions.md on feat/page-actions (sections 2 refresh, 3 pin_stored_calls and record kinds, 4 stored-call and refresh routes, 5, 6, 8 phase 2, 9 questions 1, 4 to 8, 10); https://claude.ai/artifact/Uk2CXrhYQPBGaozH8auB8P
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # pin_stored_calls, stored-call routes, refresh path, host session check, refresh records
  - Squrell-App   # consent on pin, timer while the dashboard is open, card says why
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
new_routes:
  - GET /v1/pins/{pin_id}/stored-call
  - PUT /v1/pins/{pin_id}/stored-call
  - DELETE /v1/pins/{pin_id}/stored-call
changed_routes:
  - POST /v1/pins/{pin_id}/refresh   # lane 2b route; one route chooses stored call (200) or agent run (2b, 202)
  - GET /v1/pins                     # a tool card pin with a stored call shows its last stored result; a data card pin's toolCard carries template, data, page (SR-R47)
changed_events:
  - outbox.card                      # additive: built-in data card for read host-tool results (SR-R43): template "vam.data", page; no jig or ir. Same event, same pin routes; no new route.
depends_on_specs:
  - 6a result = go (else fallback per spike note), 2b
  - page-actions-1-policy-spike.md (6a, code PS): host session policy check, or the fallback the spike note names.
  - artifacts-dashboard-2-dashboard.md (2b, code DB): pins, tool card pins with stored arguments, agent-run refresh on the same route.
  - page-apps-1-page-apps.md (lane 4, code AP): shared call-record table `page_app_calls` (AP-R7) that gains kind `stored_refresh` (SR-R31).
  - page-protocol-3-blocks-compiler.md (1c, code BK, shipped): `vam_spec::blocks::check` and `render` for the one built-in data card template (SR-R43); reaches this lane through `feat/artifacts-dashboard`. Squrell-App `PageFrame` (1b) shows its page.
locked_decisions_relied_on:
  - Design question 1: vamd re-runs a stored read-only call with no session, agreed once at pin.
  - Design question 4: floor 5 minutes between vendor calls per pin, a node setting, for every trigger.
  - Design question 5: a tool that turns from read to write stops refresh and the card says so.
  - Design question 6: `last_result_json` is stored in vamd (deviates from lane 2's "no card contents in vamd").
  - Design question 7: consent routes `GET/PUT/DELETE /v1/pins/{pin_id}/stored-call`.
  - Design question 8: the timer runs in the app while the dashboard is open, not in vamd.
  - Design question 10: lane 2's `POST /v1/pins/{pin_id}/refresh` is shared; one route chooses stored call or agent run.
  - MCP tools are write (class 3) until the connection owner confirms `readOnlyHint` (`mcp_registry.rs:1714`, `:2030-2035`); broker exports carry `side_effect`.
  - Owner decision 2026-12-09 03:50Z: read host-tool results get one built-in generic data card written as a Blocks template; Jig cards stay exactly as they are, none moves to Blocks.
  - The call is host-side: `invoke_mcp_tool` (`host_tools.rs:2221-2257`) and `invoke_admitted` (`hsp_registry.rs:324`, refuses web-labelled brokers).
---

# 6b: Stored-call refresh

Notes: line numbers are VAM `193165b`. Errors use the body `{code, message, retryable}`. "Host tool"
means an MCP connector tool or a broker export; guest REST connectors and builtins are not host tools.

## Intent

A pinned tool card made from a read-only host tool call can be kept fresh. The pinning person agrees
once; then vamd re-runs that one stored call as them, with their own connection, no machine and no
model, under a 5-minute floor and an hourly cap. Every refresh leaves a record.

## Out of scope

- Agent-run refresh, its caps and page pins (2b; it stays the fallback on the same route).
- Outside-effect actions (6c). Guest REST connectors (Microsoft 365 style) (Later).
- A server-side timer or push channel; viewer refresh with the viewer's own connection; a refresh history route (Later).
- What shared viewers see (lane 3: the owner's last data).
- Data card extras (Later, follow-ups): per-tool or connection-owner card choice, charts or column picking, cards for guest REST connectors and builtins, moving Jig cards to Blocks.

## Requirements

**SR-R1** WHEN vamd starts THE SYSTEM SHALL create `pin_stored_calls` with the columns of design section 3, keyed by `pin_id`.
Proves: Unproven (unit test: vam-orchestrator pin_stored_calls table)
Status: met

**SR-R2** WHEN the pinning person sends `GET /v1/pins/{pin_id}/stored-call` THE SYSTEM SHALL answer `{state, reason?, tool_label, connection_label, timer_minutes, floor_minutes, last_ok_at}`, `state` one of `eligible`, `active`, `stopped`, `not_eligible`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Contract: GET /v1/pins/{pin_id}/stored-call, 200
Status: met

**SR-R3** WHEN anyone but the pinning person sends a stored-call route or the stored-call refresh for a pin THE SYSTEM SHALL answer 404 `NotFound`.
Proves: Unproven (unit test: vam-orchestrator stored call owner only)
Contract: GET, PUT, DELETE /v1/pins/{pin_id}/stored-call, 404
Status: met

**SR-R4** WHEN the pinning person sends `PUT /v1/pins/{pin_id}/stored-call` `{consent: true, timer_minutes}` for an eligible or stopped pin THE SYSTEM SHALL store the row from the pin (agent, source `mcp` or `broker`, connection or broker, tool, `args_json`, SHA-256 `args_digest`, `timer_minutes`).
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Status: met

**SR-R38** WHEN that PUT has stored the row THE SYSTEM SHALL set `state` `active` and `consented_at`, clear `stopped_reason`, and answer 200 in the GET shape.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine; a-stopped-card-says-why-and-asks-for-consent-again
Contract: PUT /v1/pins/{pin_id}/stored-call, 200
Status: met

**SR-R5** WHEN `timer_minutes` is not null and is below the floor THE SYSTEM SHALL answer 400 `InvalidArgument` and store nothing.
Proves: Unproven (unit test: vam-orchestrator stored call timer floor)
Contract: PUT /v1/pins/{pin_id}/stored-call, 400
Status: met

**SR-R6** WHEN the pinned tool is not read class (MCP not owner-confirmed class 1, or broker `side_effect` not read) THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `not_read_only`.
Proves: a-stored-call-whose-tool-turns-to-write-stops-and-says-why
Contract: PUT /v1/pins/{pin_id}/stored-call, 409
Status: met

**SR-R7** WHEN the pinned tool is not a host tool (a guest REST connector or a builtin) THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `not_host_tool`.
Proves: a-card-from-a-guest-rest-connector-cannot-keep-fresh
Contract: PUT /v1/pins/{pin_id}/stored-call, 409
Status: met

**SR-R8** WHEN the pinned call's connection is not the caller's own THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `connection_not_yours`.
Proves: a-card-on-someone-elses-connection-cannot-keep-fresh
Contract: PUT /v1/pins/{pin_id}/stored-call, 409
Status: met

**SR-R9** WHEN the connection is `needs_reauth` THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `needs_reauth`.
Proves: Unproven (unit test: vam-orchestrator stored call consent needs reauth)
Contract: PUT /v1/pins/{pin_id}/stored-call, 409
Status: met

**SR-R10** WHEN the pin carries no tool call (a page or inbox pin) THE SYSTEM SHALL answer 409 `FailedPrecondition` reason `no_tool_call`.
Proves: Unproven (unit test: vam-orchestrator stored call no tool call)
Contract: PUT /v1/pins/{pin_id}/stored-call, 409
Status: met

**SR-R11** WHEN the pinning person sends `DELETE /v1/pins/{pin_id}/stored-call` THE SYSTEM SHALL delete the row and answer 204, and later refreshes of that pin SHALL take 2b's agent-run path.
Proves: a-pin-with-no-stored-call-refreshes-by-an-agent-run
Contract: DELETE /v1/pins/{pin_id}/stored-call, 204
Status: met

**SR-R12** WHEN the pin's stored-call state is `eligible` THE SYSTEM SHALL have the app show host-worded consent built from the labels, e.g. "Keep this card fresh by reading *list_issues* from **your** Linear.", with a timer choice no shorter than `floor_minutes`, and send PUT only on agree.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Status: met

**SR-R13** WHEN `POST /v1/pins/{pin_id}/refresh` names a pin with no stored-call row THE SYSTEM SHALL run 2b's agent-run refresh unchanged, never 409 `no_stored_call`.
Proves: a-pin-with-no-stored-call-refreshes-by-an-agent-run
Contract: POST /v1/pins/{pin_id}/refresh, 202
Note: design section 4 lists 409 `no_stored_call`; it is replaced because, per design question 10, the route is shared and falls back to an agent run.
Status: met

**SR-R14** WHEN the refresh route takes the stored-call path THE SYSTEM SHALL accept an optional body `{trigger: "open"|"click"|"timer"}`, default `click`, and answer 200 `{status, reason?, data, data_at, next_allowed_at}`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Contract: POST /v1/pins/{pin_id}/refresh, 200
Status: met

**SR-R15** WHEN a stored-call refresh starts THE SYSTEM SHALL run the checks of design section 5 in that order and make no vendor call if any fails.
Proves: Unproven (unit test: vam-orchestrator stored call check order)
Status: met

**SR-R16** WHEN the last vendor call for the pin is under `VAMD_PIN_REFRESH_FLOOR_SECS` (default 300) ago, for any trigger, THE SYSTEM SHALL answer `fresh` with `last_result_json` as `data` and make no vendor call.
Proves: a-refresh-inside-the-floor-returns-the-cached-data
Contract: POST /v1/pins/{pin_id}/refresh, 200
Status: met

**SR-R17** WHEN the person has made 120 vendor calls in the last hour across all their stored calls (a node setting) THE SYSTEM SHALL answer 429 `ResourceExhausted` with `Retry-After` and make no vendor call.
Proves: a-person-over-the-hourly-refresh-cap-is-told-to-wait
Contract: POST /v1/pins/{pin_id}/refresh, 429
Status: met

**SR-R18** WHEN every check passes THE SYSTEM SHALL call `invoke_mcp_tool` or the broker export through `invoke_admitted` as the pinning person on their own connection with the stored args, and count the call in `calls_this_hour`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Status: met

**SR-R19** WHEN the call succeeds within 256 KiB THE SYSTEM SHALL store the redacted result in `last_result_json`, set `last_call_at` and `last_ok_at`, and answer `refreshed` with that data.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Contract: POST /v1/pins/{pin_id}/refresh, 200
Status: met

**SR-R20** WHEN a stored-call result is stored or returned THE SYSTEM SHALL apply the same secret redaction as `invoke_mcp_tool` and never give it to a model or write it to a workspace or thread log.
Proves: Unproven (unit test: vam-orchestrator stored call redaction and no model)
Status: met

**SR-R21** WHEN the tool is no longer read class THE SYSTEM SHALL set the row `stopped` with `stopped_reason` `tool_not_read` and answer `kept` with that reason and the old data.
Proves: a-stored-call-whose-tool-turns-to-write-stops-and-says-why
Status: met

**SR-R22** WHEN the connection is deleted or no longer visible to the caller THE SYSTEM SHALL set the row `stopped` and answer `kept` reason `connection_gone`.
Proves: Unproven (unit test: vam-orchestrator stored call connection gone)
Status: met

**SR-R23** WHEN the connection is `needs_reauth` THE SYSTEM SHALL answer `kept` reason `needs_reauth` and leave the row `active`.
Proves: Unproven (unit test: vam-orchestrator stored call needs reauth)
Status: met

**SR-R24** WHEN the broker is not approved, disabled, web-labelled or `host_only` THE SYSTEM SHALL answer `kept` reason `broker_disabled`.
Proves: Unproven (unit test: vam-orchestrator stored call broker disabled)
Status: met

**SR-R25** WHEN the caller may no longer use the agent THE SYSTEM SHALL answer `kept` reason `agent_access_revoked`.
Proves: a-refresh-the-agent-may-no-longer-make-keeps-the-old-data
Status: met

**SR-R26** WHEN the host session check from 6a (or the spike's fallback rule) does not allow the tool with no ask THE SYSTEM SHALL answer `kept` reason `agent_lost_tool`.
Proves: a-refresh-the-agent-may-no-longer-make-keeps-the-old-data
Status: met

**SR-R39** WHEN the connection's `ask_tools` names the stored tool THE SYSTEM SHALL answer `kept` reason `agent_lost_tool` and make no vendor call.
Proves: Unproven (unit test: vam-orchestrator stored call ask_tools)
Status: met

**SR-R27** WHEN the stored `args_json` no longer matches `args_digest` THE SYSTEM SHALL set the row `stopped` with reason `args_changed` and answer `kept`.
Proves: Unproven (unit test: vam-orchestrator stored call digest)
Status: met

**SR-R28** WHEN the vendor call errors, passes the connection's timeout, or returns over 256 KiB THE SYSTEM SHALL answer `kept` reason `tool_error`, keep the old `last_result_json`, and count the call toward the cap.
Proves: Unproven (unit test: vam-orchestrator stored call tool error)
Status: met

**SR-R29** WHEN vamd restarts during a stored-call refresh THE SYSTEM SHALL resume nothing and let the next trigger try again.
Proves: Unproven (unit test: vam-orchestrator stored call restart)
Status: met

**SR-R30** WHEN a stored-call refresh is answered (`refreshed`, `fresh`, `kept` or 429) THE SYSTEM SHALL write a call record of kind `stored_refresh` with pin, tool, connection or broker, args digest, trigger, status, reason, bytes and time.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Status: met

**SR-R31** WHEN vamd starts THE SYSTEM SHALL add kind `stored_refresh` and the nullable columns for the fields of SR-R30 to lane 4's shared `page_app_calls` (AP-R7), with rows keyed by pin and `page_id`, `session_id` and `version` null.
Proves: Unproven (unit test: vam-orchestrator stored_refresh call record kind)
Status: met

**SR-R40** WHEN a vendor call is counted and `hour_started_at` is null or more than an hour old THE SYSTEM SHALL set `calls_this_hour` to 0 and `hour_started_at` to now before counting it.
Proves: a-person-over-the-hourly-refresh-cap-is-told-to-wait
Status: met

**SR-R41** WHEN `GET /v1/pins/{pin_id}/stored-call` answers `stopped` THE SYSTEM SHALL return the row's `stopped_reason` as `reason`, one of `tool_not_read`, `connection_gone` or `args_changed`.
Proves: a-stopped-card-says-why-and-asks-for-consent-again
Contract: GET /v1/pins/{pin_id}/stored-call, 200
Status: met

**SR-R42** WHEN `GET /v1/pins/{pin_id}/stored-call` answers `not_eligible` THE SYSTEM SHALL return as `reason` the value PUT would refuse with: `not_read_only`, `not_host_tool`, `connection_not_yours`, `needs_reauth` or `no_tool_call`.
Proves: a-card-from-a-guest-rest-connector-cannot-keep-fresh
Contract: GET /v1/pins/{pin_id}/stored-call, 200
Status: met

**SR-R32** WHEN `GET /v1/pins` builds a tool card pin with a stored call that has `last_ok_at` THE SYSTEM SHALL return `last_result_json` as the card's data and `last_ok_at` as its time.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Contract: GET /v1/pins, 200
Status: met

**SR-R33** WHEN a pin or its page or Space is deleted THE SYSTEM SHALL delete its stored-call row with 2b's delete.
Proves: Unproven (unit test: vam-orchestrator stored call follows pin delete)
Status: met

**SR-R34** WHEN the dashboard opens THE SYSTEM SHALL have the app send `trigger: "open"` for each mounted tile with an active stored call, and `click` when Refresh is pressed.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Status: met

**SR-R35** WHEN a tile's stored call is active with `timer_minutes` set and the dashboard is open THE SYSTEM SHALL have the app send `trigger: "timer"` every `timer_minutes`, and stop when the dashboard closes.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Status: met

**SR-R36** WHEN the answer is `refreshed` or `fresh` THE SYSTEM SHALL have the app redraw the tool card with `data` and show its age from `data_at`.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Status: met

**SR-R37** WHEN the answer is `kept` THE SYSTEM SHALL have the app keep the old data and say why in host words, "reconnect" for `needs_reauth` and `connection_gone`, and for a stopped call offer consent again.
Proves: a-stopped-card-says-why-and-asks-for-consent-again
Status: met

**SR-R43** WHEN a call of a read host tool (an MCP tool whose connection owner confirmed `readOnlyHint`, class 1, or a broker export whose `side_effect` is read) succeeds in a run and the tool declares no skill `show` card THE SYSTEM SHALL append, where `attach_show_card` runs (`host_tools.rs:624`, `thread_recorder.rs:943`), one `outbox.card` event `{source: "tool", template: "vam.data", tool, callId, skill, data, page}` with no `jig` or `ir`, where `page` is the one built-in Blocks template `spec/page/blocks/builtin/data-card.blocks` rendered by `vam_spec::blocks::render` from `data` with the node theme, under the same first-sight and rate rules as skill cards and not gated on `human.jig`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine (MCP tool); a-refresh-inside-the-floor-returns-the-cached-data (broker export); unit test vam-orchestrator data card template passes blocks check
Status: met

**SR-R44** WHEN a data card is built from a JSON result THE SYSTEM SHALL shape `data` as `{title, fields, columns, rows, total}`: `title` the tool label; `fields` up to 20 top-level scalar fields as label and text value; `rows` the result itself if it is a list, else its first list of objects, at most 50 rows; `columns` the first 6 keys of the first row; every value as text of at most 200 characters (nested values as compact JSON); `total` the row count before the cut; and keep shaped `data` within 16 KiB by dropping rows, setting `trimmed {path, total, kept}` as for skill cards.
Proves: Unproven (unit test: vam-orchestrator data card shape and caps)
Status: met

**SR-R45** WHEN the result is not JSON, or is JSON with no scalar field and no list of objects, THE SYSTEM SHALL put its first 2000 characters in `data.text` and render that text alone; WHEN the result text is over the skill card source cap (`MAX_TRIM_SOURCE_BYTES`) THE SYSTEM SHALL emit `card.skipped` reason `result_too_large` instead.
Proves: Unproven (unit test: vam-orchestrator data card text fallback and too large)
Status: met

**SR-R46** WHEN the host tool is not read class, is a guest REST connector or builtin, or declares a skill `show` card THE SYSTEM SHALL emit no data card; a `show` card SHALL be attached exactly as today, and no Jig card changes.
Proves: a-stored-call-whose-tool-turns-to-write-stops-and-says-why (a call after the turn to write shows no new card); unit test vam-orchestrator data card not for write tools and skill cards unchanged
Status: met

**SR-R47** WHEN the owner pins a data card (`{kind: "tool_card", runId, callId}`) THE SYSTEM SHALL store it as DB-R6 does, and `GET /v1/pins` SHALL return its `toolCard` with `template`, `data` and `page` read from the stored event instead of `jig` and `ir`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine
Contract: GET /v1/pins, 200
Status: met

**SR-R48** WHEN a stored-call refresh answers with data (SR-R14), or `GET /v1/pins` returns a stored result (SR-R32), for a data card pin THE SYSTEM SHALL shape `last_result_json` by SR-R44 and SR-R45 and return the template rendered from it as `page` beside `data`.
Proves: a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine; a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Contract: POST /v1/pins/{pin_id}/refresh, 200; GET /v1/pins, 200
Status: met

**SR-R49** WHEN a tool card in chat or on a tile has `template: "vam.data"` THE SYSTEM SHALL have the app show its `page` in the locked page frame (`PageFrame`, 1b) under the usual tool card host strip, and redraw it from the answer's `page` on `refreshed` or `fresh`.
Proves: a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process, connector and broker mocked). Data card proofs folded in: scenario 1 pins a data card from a read MCP tool, scenario 2's card comes from a read broker export, scenario 3 checks no new card after the turn to write; the app test's tile is a data card.
- `a-pinned-read-card-refreshes-from-its-stored-call-with-no-machine`
- `a-refresh-inside-the-floor-returns-the-cached-data`
- `a-stored-call-whose-tool-turns-to-write-stops-and-says-why`
- `a-card-from-a-guest-rest-connector-cannot-keep-fresh`
- `a-card-on-someone-elses-connection-cannot-keep-fresh`
- `a-person-over-the-hourly-refresh-cap-is-told-to-wait`
- `a-refresh-the-agent-may-no-longer-make-keeps-the-old-data`
- `a-pin-with-no-stored-call-refreshes-by-an-agent-run`

Squrell-App `e2e/stored-call-refresh.spec.ts`, Desktop Web, vamd mocked:
- `a-person-agrees-to-keep-a-card-fresh-and-the-timer-refreshes-it`
- `a-stopped-card-says-why-and-asks-for-consent-again`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-09 | SR-R43 to SR-R49 (new) | B | Roshan 2026-12-09 03:50Z (via coordinator) | (none, docs) | Host tools made no tool cards, so no host-tool result could be pinned and 6b had nothing to refresh. Added one built-in generic data card for read host-tool results, a Blocks template on the existing `outbox.card` event and pin routes (no new route); Jig cards unchanged. Extras listed as follow-ups in Out of scope. |
| 2026-12-26 | SR-R12 | B | coordinator for Roshan, 2026-12-26 (AH2 spec, `spec/features/app-home/2-clean-dashboard.md` in Squrell-App) | AH2 | The offer to keep a card fresh stands in the widget's menu ("Keep fresh"). |
