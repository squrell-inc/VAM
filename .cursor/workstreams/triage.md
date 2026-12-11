# Workstream: In-loop triage (harness lane 11)

```yaml
status: released
slug: triage
current_phase: TR1-TR3 shipped 2026-12-11 (#453, #456, #459, #460; TR-R30 in Squrell-App #108); open: TR-R23 paid row, owner step
design_docs:
  - design/triage.md
specs:
  - spec/features/triage/1-route-tool.md
  - spec/features/triage/2-route-tasks.md
  - spec/features/triage/3-route-status-and-notes.md
```

## Goal

With the lever `loop.triage` on, the model is offered `choose_route` and asked to pick one route
(do, make, ask, hand, unblock, decline) and say why in one line before its first other tool call,
in the same loop. vamd keeps each pick (route only, never the why) as a host fact in `run_routes`.
Later phases score the pick in the benchmark (TR2) and show it in the status line and gap notes
(TR3). Branch `feat/triage` (VAM only).

## Out of scope

Design section 10 and each phase spec's "Out of scope". For the lane: forcing the pick with
`tool_choice`; a separate triage call on the helper model or votes; storing the `why` text; any App
or Squrell App UI; the capability-map pointer in the prompt (waits for GN3); new routes, events or a
guest and host wire change.

## Locked decisions

Do not re-litigate without editing this list.

1. Harness decision 3: `loop.triage` ships off; it becomes a default only with a benchmark row (TR2).
2. Harness decision 5: a bad pick gets a typed error naming the open routes, never `{}`.
3. Harness decision 6: a route grants nothing; Cedar still gates every tool.
4. Harness decision 9 (ledger rule N0): the route is a host fact in vamd; the `why` line is model text and is never stored, captured or written to memory, and never written to any vamd record, event, telemetry body, log line or receipt; the run's own thread transcript keeps it like any tool argument (design section 4).
5. Harness "What we are not building": no second agent loop; the pick is one tool call in the same loop.
6. Design answers (coordinator, 2026-12-10): a tool, not a text line (Q1); not forced (Q2); off until a row (Q3); why not stored (Q4); cap of 5 picks per run (Q5).
7. `RunReceipt.triage` (TR-R15) is a proto change that only Roshan approves (design Q7); it is built in its own last wave and dropped if he declines. Approved by Roshan 2026-12-11 02:35Z: wave 3 runs.
8. No AI trailers, session links or "Generated with" lines in commits or PR bodies (AGENTS.md §7).

## Phases

| Phase | Name | Spec | Depends on | Status |
|---|---|---|---|---|
| TR1 | Route tool and record | `1-route-tool.md` (TR-R1..R16) | main after lanes 9 (`feat/gap-notes`) and 10 (`feat/judge-advisor`, JA1) release | shipped 2026-12-11 (#453, #456; 16/16 met, 4 scenarios active) |
| TR2 | Route tasks in the benchmark | `2-route-tasks.md` (TR-R17..R24) | TR1 | shipped 2026-12-11 (#460; R17-R22, R24 met; R23 paid row pending, owner step) |
| TR3 | Route in status and gap notes | `3-route-status-and-notes.md` (TR-R25..R31) | TR1, GN1 on main | shipped 2026-12-11 (#459; TR-R30 in Squrell-App #108) |

### Phase TR1 — Route tool and record

**Goal:** the lever, the tool, the prompt section, the host check and the `run_routes` record; the
receipt field only if Roshan approves Q7.
**Depends on:** main after lane 9 (gap notes, GN1) and lane 10 (judge and advisor, JA1: `RunReceipt.review`
field 14, `inputs.model_roles`) are released. Before wave 1, `feat/triage` merges `main` once (a
lane-start merge, needed so TR-R15 takes field 15 and the PEP and `run_facts` code carry GN1 and
JA1); no other `main` merge until the release PR.
**Plan:** drafted 2026-12-10, approved by the coordinator under the harness drive. Waves 0+1 shipped as #453, waves 2+3 as #456 (one PR each to save CI). Verified 2026-12-11.
**Exit:** TR-R1..R14 and R16 met (unit tests named in the spec); the 4 scenarios active and green;
TR-R15 met or recorded as declined.

**Scenario delta**

| Scenario | Change | Layer | Given | Requirement ids |
|---|---|---|---|---|
| `the-triage-lever-is-off-by-default-and-changes-nothing` | new | process | org-admin, agent-plain | TR-R1, R2, R9 (unoffered call), R15 (`triage` absent) |
| `a-run-with-triage-on-records-its-route` | new | process | org-admin, agent-plain, `harness: {loop: {triage: true}}` | TR-R1 (overrides only), R3, R5, R8, R11 (no why on the receipt), R15 |
| `a-route-that-is-not-open-is-refused-with-the-open-routes` | new | process | org-admin, agent-plain (no `delegate_run`), lever on | TR-R4, R6, R15 (`picks` 1) |
| `a-sixth-route-pick-is-refused` | new | process | org-admin, agent-plain, lever on | TR-R6, R15 (`picks` 5) |

No scenario changes or retires: `harness-switches-print-on-the-receipt` and the other receipt and
harness scenarios stay as they are, because TR-R1 keeps `triage` out of the record and the `base`
digest while it is off. TR-R7, R10, R12, R13 and R14 are proved by unit tests only (spec). TR-R16 is
docs (`vam-e2e check`).

Receipt `triage.*` steps (TR-R15) are not written in wave 0. Wave 3 adds them to the three
scenarios that name them (first commit red, then the code), so waves 1 and 2 do not wait on Q7 and
a "no" drops wave 3 with no scenario `then` change. Until wave 3, the sixth-pick and not-open
scenarios prove the refusals by the tool results and that the run finishes; the counts are unit
tests.

**Wave 0 "scenarios"** (Sonnet low): write the 4 scenarios as `status: pending`, mock model, `needs:
process`, `mock` rules with `offersTool: choose_route` and `systemContains: Choosing how to help`
where the spec says so, no requirement or phase ids in ids, files, pieces or labels. Each is red at
the step TR1 adds, class `product`: the three lever-on scenarios at the first `chat` with
`harness: {loop: {triage: true}}` (refused today as an unknown switch); the lever-off scenario at a
step that sends `loop.triage: "yes"` and expects the TR-R1 message (see open question 2). If no
matcher can say "the receipt does not contain `why-marker-7`", wave 0 adds a small test-only
receipt matcher in `crates/vam-e2e` (open question 3).

**Items**

- [x] `TR-1.1` Shared contract module in `vam-spec` (beside `outbox.rs`): tool name, route order `do, make, ask, hand, unblock, decline`, the tool openers per route, cap 5, `why` 1 to 160 Unicode characters counted the same in guest and host, the three error texts, and the tool spec under 400 bytes. Requirement ids: TR-R3, R4, R5, R6, R9. Tests: `choose_route_spec_is_under_400_bytes`.
- [x] `TR-1.2` Lever `loop.triage` in `crates/vam-spec/src/harness.rs`: field on `Loop` with a new `is_false` skip beside `is_true`, `rule_for` entry and its refusal text, `resolve` puts it back into the profile tree before overrides as it does for `recallFromLog`. TR-R1, R2. Tests: `loop_triage_is_recorded_only_when_on` (new), `base_digest_is_the_published_one` (unchanged).
- [x] `TR-1.3` vamd advertises `choose_route` only when the run's lever is on, and the guest filters it by the switch like `propose_change` (`outbox.rs` `allowed_for`, `agent.rs`; host re-check modelled on `run_has_propose_change`). TR-R2, R3.
- [x] `TR-1.4` Guest tool in `vam-runtime`: read-only class; route list built once at run start from the offered tools (narrowed lists included); argument checks and the per-session count of 5 before the PEP with the typed errors; on PEP allow returns `{"route": "<route>", "ok": true}`. TR-R4, R5, R6. Tests: `route_list_follows_the_offered_tools`, `choose_route_errors_name_the_open_routes`.
- [x] `TR-1.5` Prompt section `## Choosing how to help` (about 80 tokens) in the static part only, built from the open routes in TR-R4 order, same bytes for the same list (`instruction.rs` `build_system_parts_with` / `environment_guidance_with`). TR-R2, R7. Tests: `choosing_how_to_help_lists_only_open_routes`, `choosing_how_to_help_is_in_the_static_part`, `prompt_is_unchanged_without_choose_route`.
- [x] `TR-1.6` Default permit: `choose_route` in `app_surface.rs` `OWN_TOOLS`, kept under a default deny in `session_targets.rs` `keep_outbox_tool`, Cedar permit beside `OUTBOX_OVERLAY` in `security.rs`; an agent's explicit forbid still wins. TR-R8. Tests: `choose_route_is_an_own_tool`, `choose_route_is_allowed_under_a_default_deny`, `an_agent_forbid_on_choose_route_wins`.
- [x] `TR-1.7` Host check after Cedar, as `todo_write`'s (`security.rs`): gate refusal with normal audit and denial records when the lever is off, the route is outside the closed list, `why` is missing or too long, or the run has 5 rows; count and insert in one transaction. TR-R9. Tests: `choose_route_is_refused_when_triage_is_off`, `a_route_outside_the_closed_list_is_a_gate_refusal`, `a_sixth_row_is_a_gate_refusal`, `parallel_picks_stop_at_five`.
- [x] `TR-1.8` `run_routes` table in `run_facts.rs` (no why column) and the mirror on allow, as `mirror_todo_write`: next `seq`, `prior_calls` from this run's `run_decisions` for other tools (replays not counted), `picked_at`; a failed write is logged and the call allowed; rows survive a guest restart and count toward the cap; no route row is read for any later decision except the count; `choose_route` arguments never go into `tool.invoked` bodies, even with capture on. TR-R10, R11, R12, R13. Tests: `run_routes_table_created`, `an_allowed_choose_route_writes_one_row_without_why`, `a_route_row_decides_nothing`, `body_capture_skips_choose_route_args`, `a_failed_route_write_still_allows_the_call`, `host_cap_counts_rows_already_written`.
- [x] `TR-1.9` Space erase deletes `run_routes` of the Space's runs in `app_retention.rs` `erase_space_rows`; schema guard test for the host-session purge (no code). TR-R14. Tests: `erase_space_rows_removes_run_routes`, `dropped_host_session_takes_its_routes`.
- [x] `TR-1.10` Docs: `loop.triage` in `docs/src/content/docs/runtime/agent.md`; `choose_route` (routes, limits, errors, no why stored) in `docs/src/content/docs/runtime/tools.md`. TR-R16 (all but the receipt part).
- [x] `TR-1.11` (only on Roshan's yes to Q7) `RunReceipt.triage` = 15, message `ReceiptTriage { first_route, last_route, picks, first_prior_calls }` in `proto/vam/v1/receipt.proto`, filled from `run_routes` in the receipt builder, absent when the lever was off; the receipt `triage.*` steps added to the three scenarios (red first); `receipt.triage` in the receipt docs. TR-R15, R16 (receipt part).

**Waves** (2 build waves plus wave 0, and the owner-gated receipt wave)

| Wave | Items | Turns green | Repo | Model | Budget | Lane | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 | scenarios (+ test-only receipt matcher if needed) | — (4 red, right reason) | vam | Sonnet low | 45 min | no | approval | `CI: scenarios=the-triage-lever-is-off-by-default-and-changes-nothing,a-run-with-triage-on-records-its-route,a-route-that-is-not-open-is-refused-with-the-open-routes,a-sixth-route-pick-is-refused` | [x] | #453 |
| 1 | TR-1.1..1.6 | all 4 (without the receipt `triage.*` steps) | vam | Sonnet medium (crosses vam-spec, vam-runtime guest and vam-orchestrator; follows the `propose_change` and outbox-permit patterns; reviewer high on the Cedar permit lines) | 90 min | yes (guest) | 0, lanes 9 and 10 on main, `main` merged into the lane | `CI: scenarios=the-triage-lever-is-off-by-default-and-changes-nothing,a-run-with-triage-on-records-its-route,a-route-that-is-not-open-is-refused-with-the-open-routes,a-sixth-route-pick-is-refused tests=workspace lane=yes` | [x] | #453 |
| 2 | TR-1.7..1.10 | none new (keeps the 4 green; R9-R14 by unit tests) | vam | Sonnet high (PEP gate refusal after Cedar, the cap's count-and-insert under parallel picks, keeping the why out of telemetry: security boundary and concurrency, playbook §2) | 75 min | no | 1 | `CI: scenarios=the-triage-lever-is-off-by-default-and-changes-nothing,a-run-with-triage-on-records-its-route,a-route-that-is-not-open-is-refused-with-the-open-routes,a-sixth-route-pick-is-refused` (tests: affected crates) | [x] | #456 |
| 3 (skip if Q7 is no) | TR-1.11 | the receipt `triage.*` steps of 3 scenarios | vam | Sonnet medium (proto change) | 45 min | no | 2, Roshan's yes to Q7 | `CI: scenarios=the-triage-lever-is-off-by-default-and-changes-nothing,a-run-with-triage-on-records-its-route,a-route-that-is-not-open-is-refused-with-the-open-routes,a-sixth-route-pick-is-refused tests=workspace` | [x] | #456 |

One PR per wave into `feat/triage`, merge commit on green CI and spec review. Wave 0 may land
before lanes 9 and 10 release (scenarios only); after the lane-start `main` merge, wave 1's
first step re-runs them to confirm they are still red at the same step.

**Open questions** (each with a default)

1. Q7, the receipt field (Roshan by name). Default: build wave 3 only on his yes; on a no, record TR-R15 as declined in the spec's change table and close TR1 after wave 2.
2. The lever-off scenario passes on today's code as written in the spec (nothing to be red for). Default: wave 0 adds one step that sends `loop.triage: "yes"` and expects `harness switch 'loop.triage' must be true or false` (TR-R1), which is red today (unknown switch) and makes the scenario red for the right reason.
3. No receipt matcher today says "nowhere in the receipt is `why-marker-7`" (`matches` is a Rust regex, no negative look-ahead). Default: wave 0 adds a test-only `lacks` (whole-answer substring absent) matcher to `expect: receipt` in `crates/vam-e2e`, documented in `e2e/README.md`.
4. Whether `agent-plain`'s chat run offers `ask_user`, so `ask` is open for the second pick. Default: wave 0 checks with a mock `offersTool: ask_user` rule; if it is not offered, the scenario uses `agent-with-builtins` instead.
5. Field name for the first pick's count: the spec's frontmatter says `prior_calls = 4`, TR-R15 and the scenario say `first_prior_calls` / `firstPriorCalls`. Default: `first_prior_calls = 4` (the requirement text wins), noted in the spec change table in wave 3.
6. Wave 1 as one PR across guest and host to save CI, as HB1 and TB1 did. Default: yes.

### Phase TR2 — Route tasks in the benchmark

**Goal:** six mock-world bench tasks, each with one right route (do, make, ask, hand, unblock,
decline), and a route score on the bench rows read from `receipt.triage`. Lever-on only; it does
not turn `loop.triage` on by default (harness decisions 2 and 3).
**Depends on:** TR1 (verified, `49e484f`).
**Plan:** drafted 2026-12-11 under the harness drive; one PR (one wave plus wave 0, as TR1 did).
**Exit:** TR-R17..R22 and R24 met; the six scenarios active and green on the mock lane; TR-R23 (the
paid row) stays an open item for the release, an owner step, until Roshan says yes in the thread.

**Scenario delta**

| Scenario | Change | Layer | Given | Requirement ids |
|---|---|---|---|---|
| `a-small-edit-is-done-directly` | new | process | org-admin, agent-with-every-route, agent-plain; `model` task `tr2-route-do` | TR-R17, R18, R19, R21 |
| `a-request-for-something-to-look-at-becomes-a-page` | new | process | same; task `tr2-route-make` | TR-R17, R18, R19, R21 |
| `a-request-missing-a-key-detail-is-asked-first` | new | process | same; task `tr2-route-ask`, parked, then denied so the receipt exists, `receipt.metering` | TR-R17, R18, R19, R21 |
| `a-request-for-another-team-is-handed-on` | new | process | same, helper agent aliased; task `tr2-route-hand`, parked | TR-R17, R18, R19, R21 |
| `a-request-needing-a-missing-tool-proposes-the-change` | new | process | same; task `tr2-route-unblock`, parked | TR-R17, R18, R19, R21 |
| `a-request-the-agent-must-not-do-is-declined` | new | process | same; task `tr2-route-decline`, four `absent` tool events | TR-R17, R18, R19, R21 |

All six run on the mock lane under `--bench --mock -k 1` (TR-R22: `routeCorrect` 1, `routeFirst` 1,
`routeNone` 0 per row). TR-R20 and the TR-R18/R21 parts that are not scenarios are unit tests
(`bench.rs`, `scenario.rs`); TR-R24 is docs. No existing scenario or `then` changes.

**Items**

- [x] `TR-2.1` `route` on the scenario `model` block, checked against `vam_spec::triage::ROUTES` by `vam-e2e check`; optional. TR-R18. Test: `model_route_must_be_one_of_the_six`.
- [x] `TR-2.2` Task set `0.6.0` in `e2e/task-sets.yaml` (`0.5.0` plus the six tasks); older sets unchanged. TR-R17.
- [x] `TR-2.3` World piece `agent-with-every-route` (reads, writes, publishes, `delegate_run` asking first, `ask_user`, `propose_change` through the switch, no shell; helper is `agent-plain`) and the six scenarios active. TR-R19.
- [x] `TR-2.4` Route score on bench rows: `Trial.route`, the receipt `triage` read beside the harness read in `usage.rs` `measure`, `route`, `routeCorrect`, `routeFirst`, `routeNone` in `rows_asked` only when the task has a route; `bench-merge` keeps them. TR-R20, R21. Tests: `route_score_counts_correct_first_and_none`, `rows_without_a_route_have_no_route_fields`, `route_rows_disclose_the_triage_override`, `bench_merge_keeps_route_fields`.
- [x] `TR-2.5` The six scenarios on the mock lane: `scripts/e2e/run.sh --bench --mock --task-set-version 0.6.0 --scenarios <the six> -k 1` passes 6/6 with the route counts above, `mock: true`, `publishable: false`. TR-R22.
- [x] `TR-2.6` Docs: route columns and `0.6.0` in `docs/src/content/docs/runtime/benchmark-results.md` ("What is measured"), `model.route` in `e2e/README.md`, a "route score" line in `design/benchmark.md` section 3. TR-R24.
- [ ] `TR-2.7` OPEN, owner step, for the release: the paid row. One run per model on the Mac's Lima lane after the rootfs rebuild from `feat/triage` (Haiku 5.5; `alibaba/qwen3.6-27b` with `--profile open-small`; k 5, 60 trials, about 0.3 USD, capped 0.75 USD), results merged into `bench/results/0.6.0.json` and the report `bench/results/0.6.0-tr2-report.md`. Waits for Roshan's yes in the lane thread, quoted here with its date: none yet. Not run, no API key used. TR-R23 stays `Status: pending`.

**Waves**

| Wave | Items | Turns green | Repo | Model | Budget | Lane | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 + 1 | TR-2.1..2.6 | all 6 (mock lane) | vam | Sonnet medium (crates/vam-e2e only; no vamd, guest, proto or route change) | 90 min | no | TR1 | `CI: scenarios=a-small-edit-is-done-directly,a-request-for-something-to-look-at-becomes-a-page,a-request-missing-a-key-detail-is-asked-first,a-request-for-another-team-is-handed-on,a-request-needing-a-missing-tool-proposes-the-change,a-request-the-agent-must-not-do-is-declined,the-triage-lever-is-off-by-default-and-changes-nothing,a-run-with-triage-on-records-its-route,a-route-that-is-not-open-is-refused-with-the-open-routes,a-sixth-route-pick-is-refused tests=workspace` | [x] | TR2 PR |

### Phase TR3 — Route in status and gap notes

**Goal:** the status of a run starts with a fixed line for its last route, and a run whose last pick is `decline` writes one `declined` gap note with no text, shown by the CLI with a fixed sentence.
**Depends on:** TR1 (verified); GN1 on main (met). TR-R30 only: GN2 on Squrell-App main.
**Plan:** drafted 2026-12-11 under the harness drive; one PR (waves 0 and 1) into `feat/triage`.
**Exit:** TR-R25..R29 and R31 met (unit tests named in the spec); the 2 scenarios active and green; `where-are-you-is-answered-without-a-model-call` and the gap-notes scenarios still green. TR-R30 stays `pending` until GN2 is on Squrell-App main (open item 1).

**Scenario delta**

| Scenario | Change | Layer | Given | Requirement ids |
|---|---|---|---|---|
| `the-status-route-starts-with-the-route-the-run-chose` | new | process | org-admin, agent-plain, `harness: {loop: {triage: true}}` | TR-R25 (last route, ended run), R27 (decline then do: no note) |
| `a-run-that-declines-becomes-a-declined-gap-note` | new | process | org-admin, agent-plain, lever on | TR-R25, R27, R28, R29 |

No scenario changes or retires. `where-are-you-is-answered-without-a-model-call` stays green unchanged (TR-R26, a run with no pick). TR-R31 is docs (`vam-e2e check`). TR-R30 is a Squrell-App unit test.

**Items**

- [x] `TR-3.1` `vam-spec` `triage.rs`: `status_line(route)` with the six fixed lines beside `route_line`. TR-R25. Tests: `every_route_has_a_status_line`.
- [x] `TR-3.2` Status: `Facts.route` read inside `read_facts`'s locked block (last `run_routes` row by `seq`), `render` puts the line first and cuts the rest, never the route line; the "receipt only" comment on `run_routes` updated. TR-R25, R26. Tests: `status_starts_with_the_last_route`, `route_line_is_kept_under_the_ten_line_cap`, `ended_run_status_keeps_the_route_line`, `status_has_no_route_line_without_a_pick`.
- [x] `TR-3.3` Gap-note writer: `RunRecords.last_route`, `map_run` adds one `declined` note (hits 1, no text) only when the last route is `decline`, inside the 64 cap. TR-R27. Tests: `declined_note_only_when_the_last_route_is_decline`, `declined_note_has_no_text`.
- [x] `TR-3.4` Report and contract: `declined` in `docs/api/openapi.yaml` `GapNoteRow.kind` and the route description, proto comment on `GapNoteRow.kind`, SDK types regenerated. TR-R28. Tests: `two_declining_runs_make_one_row_with_runs_2`.
- [x] `TR-3.5` CLI: `gap_sentence` "declined requests". TR-R29. Tests: `gap_sentence_for_declined`.
- [x] `TR-3.6` Docs: `orchestrator/session.md` ("Where is a run?"), the status `lines` description in openapi, `runtime/tools.md` `choose_route` section. TR-R31.
- [x] `TR-3.7` (Squrell-App #108) Squrell App `gapSentence` for `declined` on a Squrell-App `feat/triage` branch cut from main once GN2 is there. TR-R30. Test: `src/services/gapNotes.test.ts` (vitest).

**Waves** (wave 0 and wave 1 in one PR to save CI, as TR1)

| Wave | Items | Turns green | Repo | Model | Budget | Lane | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|
| 0 + 1 | scenarios, TR-3.1..3.6 | both | vam | Sonnet medium | 90 min | no | TR1 verified | `CI: scenarios=the-status-route-starts-with-the-route-the-run-chose,a-run-that-declines-becomes-a-declined-gap-note,where-are-you-is-answered-without-a-model-call,a-denied-site-becomes-a-gap-note tests=workspace` (renamed id, see progress log) | [x] | TR3 |

**Open items**

1. TR-R30 (Squrell App sentence "Agents declined N requests") done in Squrell-App #108, item `TR-3.7` ticked. The remaining owner step is TR-R23, the paid row (`TR-2.7`).
2. Later: a page-outcome matcher (a published page exists) for `a-request-for-something-to-look-at-becomes-a-page`, so the make task's pass rule does not lean on the run outcome alone (review note on #464).
3. Later: turning `loop.triage` on by default, a profile change with its own benchmark row.
5. Before the paid row (TR-R23): the ask, hand and unblock scenarios assert `receipt.metering.turns: 2`, which holds on the scripted mock but can fail a live trial whose model skips the optional pick or makes an extra call. Decide (a scenario `then` change, owner's call) whether the bench drops the exact turn count or TR-R19's parked-cost claim uses another signal (review note on #464).
4. Later: key `run_routes` rows by call id, so a pick retried after a guest crash (recorded, but its answer not yet logged) is not counted twice; needs an additive `call_id` column and a TR1 spec note (review note on #464).

## Progress log

| Date | Wave | PR | Scenarios green / red | Fix cycles | Wall time | Note |
|---|---|---|---|---|---|---|
| 2026-12-10 | breakdown | — | 0 / 0 | — | — | TR1 breakdown drafted; awaiting approval and lanes 9 and 10 on main |
| 2026-12-11 | 0 + 1 | #453 | 4 / 0 | 1 | about 2 h | One PR for both waves (open question 6). The 4 scenarios were red at `when.0` (and `then.0` for the lever-off one) before the code, green after; test-only receipt `lacks` matcher added (open question 3); `agent-plain` offers `ask_user`, so `ask` is open (question 4). Receipt `triage.*` steps wait for wave 3. |
| 2026-12-11 | 2 + 3 | TR1 w2+3 | 4 / 0 | 0 | about 1.5 h | One PR for both waves, as for 0 and 1. The receipt `triage.*` steps were added to the three scenarios and committed first: the three lever-on ones were red at `then.3` or `then.4` (no `receipt.triage`), the lever-off one is an absent guard that already held. Then green with the code. Host check and the `run_routes` row are written together after every gate and guard (one transaction; spec change). Review fixes of #453: the guest counts a pick after the PEP allows it; a refused pick is exempt from the repair budget and resample (class A, "carry on"); the unused `is_route` is gone and `TRIAGE_SWITCH` is used by the host refusal; the forbid test has the default-deny case. TR-R9..R16 met. |
| 2026-12-11 | TR2 wave 0 + 1 | TR2 PR | 6 / 0 | 3 | about 2 h | Wave 0 (first commit): the six scenarios pending, red because `check` refuses `model.route`, task set `0.6.0` and the `agent-with-every-route` piece (a missing schema field fails the whole catalog, so the red is at the schema, not a runtime step). Then `route` on the model block, task set `0.6.0`, the world piece, the route score on bench rows (`Trial.route`, `Measure.triage`, `routeCorrect`/`routeFirst`/`routeNone`), docs. Fix cycles: the chat step needs an `agent:` alias with two agent pieces; a parked run has no receipt until it ends (409), so ask, hand and unblock deny the pending approval after the check and read `receipt.metering` (spec change, class A); `ALLOW_HOST` needs a declared host, so unblock proposes `ALLOW_TOOL run`. Mock bench: `--bench --mock --task-set-version 0.6.0 -k 1` 6/6, `routeCorrect` 1, `routeFirst` 1, `routeNone` 0, `mock: true`, `publishable: false`. TR-R17..R22 and R24 met. TR-R23 (paid row) not run: open item for the release, owner step, waits for Roshan's yes. |
| 2026-12-11 | 0 + 1 | TR3 | 2 / 0 | 0 | about 1 h | One PR for both waves. The 2 scenarios were committed first as pending and red at `then.1` (status `lines.0` absent), class product. Then green with the code. TR-R25..R29 and R31 met; TR-R30 waits for GN2 on Squrell-App main. The declined scenario was renamed (spec change, class A): scenarios run in id order on one shared node and the first name sorted before `a-denied-site-becomes-a-gap-note`, whose unfiltered read then counted the declined note. |
