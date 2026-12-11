---
feature: triage
code: TR
lane: feat/triage
phase: TR1
title: Route tool and record
status: shipped
shipped: 2026-12-11
approved_by: coordinator on Roshan's behalf under the harness drive, 2026-12-10 21:07Z; TR-R15 (receipt field) approved by Roshan 2026-12-11 02:35Z on a decision card
design: design/triage.md (sections 2, 4, 5 "Built-in tool `choose_route`" and "Prompt section", 6, 7, 10 row TR1; questions 1 to 5 and 7)
design_page: https://claude.ai/artifact/RFGcoZ1iu1p8o46TaiLyFF
tracker: .cursor/workstreams/triage.md (made at /build)
depends_on: main after lanes 9 (gap notes) and 10 (judge and advisor, JA1) release
new_routes: []
changed_routes: []
new_protocol:
  - RunReceipt.triage (field 15, after JA1's field 14), message ReceiptTriage { first_route = 1; last_route = 2; picks = 3; first_prior_calls = 4; }: approved by Roshan 2026-12-11 (design Q7). No guest and host wire change.
locked_decisions_relied_on:
  - Harness decision 3, a lever becomes a default only with a row: `loop.triage` ships off; TR2 brings the row.
  - Harness decision 5, errors are honest: a bad pick gets a typed error naming the open routes, never `{}`.
  - Harness decision 6, the harness never loosens security: a route grants nothing; Cedar still gates every tool.
  - Harness decision 9, ledger and memory rule (N0): the route is a host fact in vamd; the `why` line is model text and is never stored or written to memory.
  - Harness "What we are not building": no second agent loop. The pick is one tool call in the same loop.
---

# TR1: Route tool and record

Notes: line numbers are VAM `feat/triage` at `f3c0025` (main `cf9d10f` plus the design). TR1 copies the
`todo_write` path through the PEP: the host call check after Cedar (`security.rs:1874-1884`), the
mirror on allow (`:2085-2087`, `mirror_todo_write` at `:2652`, which logs a failed write and allows the
call). The lever copies `context.recallFromLog` (`crates/vam-spec/src/harness.rs:197`, left out of the record at
its default, put back for overrides in `resolve` at `:538-543`, rule list `rule_for` at `:385`, `Loop` at
`:252`). The tool is offered like `propose_change`: the guest filters it by the switch
(`crates/vam-runtime/src/outbox.rs:121` `allowed_for`, called at `agent.rs:139`) and the host re-checks the switch
(`change_proposal.rs:877` `run_has_propose_change`). The static prompt part is built in
`instruction.rs:689` `build_system_parts_with` (tool-dependent sections in `environment_guidance_with`,
`:231`). Run facts live in `run_facts.rs` (`run_decisions` at `:282`).

## Intent

With the lever `loop.triage` on, the model is offered `choose_route` and asked, in the static prompt,
to pick one route and say why in one line before its first other tool call. vamd records each pick
(route only, never the why) as a host fact in `run_routes`. With the lever off nothing changes.

## Out of scope

- Route tasks in the benchmark and the paid row that decides the default (TR2).
- The status first line and the `declined` gap-note kind (TR3).
- Forcing the pick with `tool_choice` (design question 2: no).
- A separate triage call on the helper model, or three votes (later, tracked).
- Storing the `why` text anywhere in vamd (design question 4: no).
- Any app or Squrell App UI for the route.
- The prompt section pointing to the capability map: waits for GN3.
- New routes, events, or a guest and host wire change.

## Requirements

### The lever

**TR-R1** WHEN a run's `inputs.harness` sets `loop.triage` THE SYSTEM SHALL accept `true` or `false`
(default `false`, no profile sets it), refuse any other value with `harness switch 'loop.triage' must
be true or false`, leave `triage` out of the stored switch record while it is `false` (so the `base`
digest and older guests' reading of the record do not change), and show it on the receipt only through
the existing `receipt.harness.overrides.loop.triage: true` (a new `is_false` skip helper beside
`is_true`, `harness.rs:201`).
Proves: `a-run-with-triage-on-records-its-route` (its `harness.overrides` check only),
`the-triage-lever-is-off-by-default-and-changes-nothing`; unit tests `loop_triage_is_recorded_only_when_on` (new), `base_digest_is_the_published_one` (existing, unchanged)
Status: met

**TR-R2** WHEN a run's `loop.triage` is off THE SYSTEM SHALL behave exactly as before TR1: no
`choose_route` in the tool list, the system prompt byte for byte the same, no `run_routes` row, the same
harness record and digest, and no `triage` on the receipt.
Proves: `the-triage-lever-is-off-by-default-and-changes-nothing`; unit test
`prompt_is_unchanged_without_choose_route` (new)
Status: met

### The tool

**TR-R3** WHEN a run's `loop.triage` is on THE SYSTEM SHALL have vamd put `choose_route` in the
run's advertised built-in tools (never when the lever is off) and the guest add it to its tool list, side-effect class read-only, with a tool spec (name,
description and schema) under 400 bytes.
Proves: `a-run-with-triage-on-records-its-route` (mock `offersTool: choose_route`); unit test
`choose_route_spec_is_under_400_bytes` (new)
Status: met

**TR-R4** WHEN the guest builds its tool list at run start THE SYSTEM SHALL build the `route` enum of
`choose_route` from that list, in the fixed order `do`, `make`, `ask`, `hand`, `unblock`, `decline`:
`do` and `decline` always, `make` only with `page_publish`, `ask` only with `ask_user` or `ask_person`,
`hand` only with `delegate_run`, `unblock` only with `propose_change`, and keep that list for the run.
Proves: `a-route-that-is-not-open-is-refused-with-the-open-routes`; unit test
`route_list_follows_the_offered_tools` (new; includes a list narrowed as App switches narrow it)
Status: met

**TR-R5** WHEN the model calls `choose_route` with `route` from this run's list and `why` of 1 to 160
Unicode characters (guest and host count the same way; other keys are ignored), and the PEP allows the call, THE SYSTEM SHALL return
`{"route": "<route>", "ok": true}` and carry on in the same loop.
Proves: `a-run-with-triage-on-records-its-route`
Status: met

**TR-R6** WHEN the route is not in this run's list, `why` is missing, empty or over 160 characters, or
the guest has already counted 5 picks the PEP allowed in this session THE SYSTEM SHALL return a typed tool error from the guest, checked before the PEP, and
not call the PEP, and SHALL carry on in the same loop (a refused pick never counts toward `calls.repairBudget`, never ends the run and is never resampled): `route <route> is not open here; open routes: <list>`, `why is required: one line, at
most 160 characters`, or `route already chosen 5 times; carry on`.
Proves: `a-route-that-is-not-open-is-refused-with-the-open-routes`, `a-sixth-route-pick-is-refused`;
unit tests `choose_route_errors_name_the_open_routes`, `refused_picks_never_end_the_run_through_the_repair_budget` (new)
Status: met

### The prompt

**TR-R7** WHEN `choose_route` is in the run's tool list THE SYSTEM SHALL add to the static system part
(never the per-run part) a section `## Choosing how to help` of about 80 tokens: call `choose_route` once
before your first other tool call on a new request, with the best route and one line why; the open
routes, one fixed line each in the TR-R4 order, and no others; call it again only if you change course,
for example after a refusal. The section is the same bytes for the same tool list.
Proves: unit tests `choosing_how_to_help_lists_only_open_routes`, `choosing_how_to_help_is_in_the_static_part` (new)
Status: met

### The permission check and the record

**TR-R8** THE SYSTEM SHALL list `choose_route` in `app_surface.rs` `OWN_TOOLS` (so the `tools` switch
never forbids it) and permit it by default as the outbox tools are (a host built-in entry kept under a
default deny, `session_targets.rs:385` `keep_outbox_tool`, and a Cedar permit beside `OUTBOX_OVERLAY`,
`security.rs:174`), while an agent's own explicit forbid still wins.
Proves: `a-run-with-triage-on-records-its-route`; unit tests `choose_route_is_an_own_tool`,
`choose_route_is_allowed_under_a_default_deny`, `an_agent_forbid_on_choose_route_wins` (new)
Status: met

**TR-R9** WHEN Cedar allows a `choose_route` call THE SYSTEM SHALL refuse it as a gate refusal (with the
normal audit and denial records, as `todo_write`'s host check) if the run's `loop.triage` is off, the
route is not one of `do`, `make`, `ask`, `hand`, `unblock`, `decline`, `why` is missing or over 160
characters, or the run already has 5 `run_routes` rows, using the TR-R6 messages. This host check is a backstop
behind the guest check of TR-R6; the count and insert for the cap run in one transaction, so parallel
picks cannot pass 5.
Proves: `the-triage-lever-is-off-by-default-and-changes-nothing` (unoffered call gets an error);
unit tests `choose_route_is_refused_when_triage_is_off`, `a_route_outside_the_closed_list_is_a_gate_refusal`,
`a_sixth_row_is_a_gate_refusal`, `parallel_picks_stop_at_five` (new, `security.rs`)
Status: met

**TR-R10** WHEN vamd starts on a fresh or existing database THE SYSTEM SHALL have table `run_routes`
in `run_facts.rs` with `run_id TEXT`, `seq INTEGER`, `route TEXT`, `prior_calls INTEGER`, `picked_at INTEGER`
and `PRIMARY KEY (run_id, seq)`, and no column for `why` or any other model text.
Proves: unit test `run_routes_table_created` (new)
Status: met

**TR-R11** WHEN a `choose_route` call is allowed (Cedar, every gate and guard, and the host check passed)
THE SYSTEM SHALL insert one `run_routes` row with the next `seq` for the run (1 to 5), the route, `prior_calls`
(the number of this run's `run_decisions` rows for other tools decided before this pick, allowed or
refused, replays not counted; 0 means it came first), and `picked_at` in seconds; and SHALL never write `why` to any vamd record, event, telemetry body, log line, receipt, gap note or memory, except the run's own thread transcript, which keeps tool-call arguments as for any tool (design section 4) (the
tool-invoked event never carries `choose_route` arguments, even with body capture on,
`security.rs:1412-1420`), nor read a route row when deciding any later call, except to count rows for
the cap of 5.
Proves: `a-run-with-triage-on-records-its-route` (receipt lacks the why marker); unit tests
`an_allowed_choose_route_writes_one_row_without_why`, `a_route_row_decides_nothing`,
`body_capture_skips_choose_route_args` (new)
Status: met

**TR-R12** WHEN writing the `run_routes` row fails THE SYSTEM SHALL log it and still allow the call, as
`mirror_todo_write` does, so the receipt may show fewer picks.
Proves: unit test `a_failed_route_write_still_allows_the_call` (new; drops the table)
Status: met

**TR-R13** WHEN a run resumes after a guest crash or park THE SYSTEM SHALL keep its `run_routes` rows,
go on with the next `seq`, and count them toward the cap of 5, even though the new guest's own count
starts at 0.
Unproven: process mode does not reliably start a fresh guest mid-run; unit test
`host_cap_counts_rows_already_written` (new).
Status: met

**TR-R14** WHEN a Space is erased (`app_retention.rs:324` `erase_space_rows`) THE SYSTEM SHALL delete
the `run_routes` rows of the Space's runs in the same erase, and WHEN vamd drops a run's rows (host
session purge, `host_session.rs:237` `drop_rows_on`) the run's `run_routes` rows SHALL go with them.
Proves: unit tests `erase_space_rows_removes_run_routes`, `dropped_host_session_takes_its_routes` (new;
the purge half needs no code, since `drop_rows_on` deletes from every table with a `run_id` column,
`host_session.rs:262-270`, and the test guards the schema)
Status: met

### The receipt

**TR-R15** WHEN a receipt is built for a run whose `loop.triage`
was on THE SYSTEM SHALL fill `RunReceipt.triage` (new message `ReceiptTriage`, the next free field: 15 once JA1's `review` = 14 is on main) from
`run_routes` with `first_route`, `last_route` (`""` when none), `picks` and `first_prior_calls` (0 when none),
host facts only, and leave `triage` absent when the lever was off.
Proves: `a-run-with-triage-on-records-its-route`, `a-sixth-route-pick-is-refused`,
`the-triage-lever-is-off-by-default-and-changes-nothing`
Status: met

### Docs

**TR-R16** WHEN TR1 ships THE SYSTEM SHALL describe `loop.triage` in `docs/src/content/docs/runtime/agent.md`
and `choose_route` (routes, limits, errors, no why stored) in `docs/src/content/docs/runtime/tools.md`,
and, if TR-R15 is approved, `receipt.triage` with the receipt fields.
Unproven: docs; checked by `vam-e2e check` and the spec review.
Status: met

## Scenarios (new, `e2e/scenarios/`, all `needs: process`, mock model)

| Scenario | Shape |
|---|---|
| `the-triage-lever-is-off-by-default-and-changes-nothing` | `agent-plain`, no harness: control step answers "absent" only when `choose_route` is not offered; receipt has no `harness.overrides` and no `triage`; a probe step calls `choose_route` unoffered and gets a tool error |
| `a-run-with-triage-on-records-its-route` | `harness: {loop: {triage: true}}`: `choose_route` is offered; picks `do` then `ask` with why `why-marker-7`; results hold `"ok": true`; receipt has `harness.overrides.loop.triage: true`, `triage.firstRoute` `do`, `lastRoute` `ask`, `picks` 2, `firstPriorCalls` 0, and no `why-marker-7` |
| `a-route-that-is-not-open-is-refused-with-the-open-routes` | Agent without `delegate_run`: `hand` gets `route hand is not open here; open routes:`; a call without `why` gets the why error; then a `do` pick; receipt `picks` 1 |
| `a-sixth-route-pick-is-refused` | Six picks; the sixth gets `route already chosen 5 times; carry on`; the run finishes; receipt `picks` 5 |

The receipt assertions on `triage` stay out of the scenarios if the owner declines Q7; the
scenarios then prove the tool, the prompt and the errors, and unit tests prove the rows.

## Notes for the build

- Shared constants (routes, the cap 5, 160 characters, error texts) in one `vam-spec` module, as
  `crates/vam-spec/src/outbox.rs` holds the outbox contract, so the guest and the host use the same text.
- `resolve` must put `loop.triage` back into the profile tree before overrides, as it does for
  `recallFromLog`, or an override of a field left out of the record is refused as unknown.
- App keys cannot send `inputs.harness` (`api/app_runs.rs:223`), so in TR1 no shared App run has the
  lever on. Switch narrowing works through the tool list and is proved by unit test (TR-R4).
- `prior_calls` replaces the design's `turn`: the PEP request carries no turn (`vsock_rpc.proto:257`), while `run_decisions` already holds every decided call, so "was the pick first?" needs no new counting.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-10 | TR-R9 | A | coordinator | spec | Beyond the design: the host also refuses a pick when the run's lever is off, and re-checks `why` (presence and length) besides the closed list. It does not rebuild the per-run list; a route grants nothing either way. |
| 2026-12-10 | TR-R10, R11, R15 | A | coordinator | spec | Design's `turn` becomes `prior_calls` (other tool calls decided before the pick), read from `run_decisions`; same question answered (was it first?) without counting model calls. |
| 2026-12-10 | TR-R15 | A | coordinator | spec | `triage` is absent from the receipt when the lever was off (design gives only `""` for no route), so receipts of lever-off runs do not change. |
| 2026-12-10 | TR-R14 | A | coordinator | spec | Space erase deletes `run_routes`, while today's erase keeps `run_models` and `run_decisions` (metering); follows design section 4 "with Space erase". |
| 2026-12-10 | TR-R7 | A | coordinator | spec | The section's pointer to the capability map (design section 5) waits for GN3, which is not built; listed in Out of scope. |
| 2026-12-10 | TR-R11 | A | coordinator | spec | `choose_route` arguments are never captured in tool-invoked event bodies, so the why line cannot reach vamd's store through telemetry. |
| 2026-12-11 | TR-R15 | B | Roshan (decision card, 02:35Z) | spec | New receipt proto field `RunReceipt.triage` approved; TR-R15 is no longer pending the owner. |
| 2026-12-11 | TR-R6 | A | coordinator (review fix of #453) | #456 | The guest counts a pick when the PEP allows it, not when its arguments pass the guest check, so a pick the host refuses does not use up one of the five. The count and the typed errors are otherwise as before. |
| 2026-12-11 | TR-R6 | A | coordinator (review fix of #453) | #456 | "Carry on" made explicit: a refused `choose_route` never counts toward `calls.repairBudget` or `adapter.resampleOnInvalid` and so never ends the run (before, a profile with a repair budget of 2 or 3 failed the run after that many refused picks in a row). Only the new tool is exempt; no existing run's outcome changes. |
| 2026-12-11 | TR-R9, R11 | A | coordinator | #456 | The host check and the row are written together after every other gate and guard have allowed the call (one transaction counts the rows and inserts), not as a separate mirror after the decision: a parallel sixth pick is then a real gate refusal, not an allowed call with no row, and a call a guard denies keeps no row. A row that cannot be written is still logged and the call allowed (R12). A lever that is off or a route outside the six has the same refusal path. The row is written before the audit record and token mint; a later failure there could leave a row for an unminted call, which is accepted for a read-only, unjournaled tool. |
| 2026-12-11 | TR-R15 | A | coordinator | #456 | The count's field is `first_prior_calls` (`firstPriorCalls` in the receipt JSON), as the requirement text says (tracker open question 5; the design's older name was `prior_calls`). Field 15 follows JA1's `review` = 14. `triage` is read only from `run_routes` and is present, with zeros and empty routes, for a lever-on run that made no pick. |
| 2026-12-11 | TR-R11 | A | coordinator (review fix of #456) | #456 | Wording aligned with design section 4: `why` is never written to any vamd record, event, telemetry body, log line, receipt, gap note or memory, but the run's own thread transcript keeps `choose_route` arguments as it does for any tool. No behaviour change. |
